//! SQLTools.swift: the SQL lexer, the formatter, named parameters, table aliases and snippets.
//!
//! Offsets are byte offsets into the Rust string. The lexer reads bytes: Swift's reads UTF-16 units and takes every
//! unit from 128 up as part of a word, and every byte of a non-ASCII char is 128 or more, so the tokens are the same
//! and always start and end on a char boundary.

use std::collections::HashSet;

use crate::dialect::trim_spaces;
use crate::sql_text::KEYWORDS;

/// What a token is. Strings, quoted names, comments and dollar-quoted bodies are kept whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Word,
    Quoted,
    String,
    Number,
    Comment,
    Op,
    Open,
    Close,
    Comma,
    Semicolon,
    Dot,
    Param,
    Space,
}

/// A SQL token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqlToken {
    pub kind: TokenKind,
    pub text: String,
    /// Byte offset in the source.
    pub offset: usize,
}

fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 128
}

/// `SQLLexer.tokens`: the whole text as tokens, spaces included, so they join back into the source.
pub fn tokens(sql: &str) -> Vec<SqlToken> {
    let u = sql.as_bytes();
    let n = u.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let c = u[i];
        let start = i;
        let kind = match c {
            b' ' | b'\t' | b'\n' | b'\r' => {
                while i < n && matches!(u[i], b' ' | b'\t' | b'\n' | b'\r') {
                    i += 1;
                }
                TokenKind::Space
            }
            b'\'' => {
                i += 1;
                while i < n {
                    if u[i] == b'\'' {
                        if i + 1 < n && u[i + 1] == b'\'' {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    if u[i] == b'\\' && i + 1 < n {
                        i += 2;
                        continue;
                    }
                    i += 1;
                }
                TokenKind::String
            }
            b'"' | b'`' => {
                i += 1;
                while i < n {
                    if u[i] == c {
                        if i + 1 < n && u[i + 1] == c {
                            i += 2;
                            continue;
                        }
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                TokenKind::Quoted
            }
            // -- comment, # comment
            b'-' if i + 1 < n && u[i + 1] == b'-' => line_comment(u, &mut i),
            b'#' => line_comment(u, &mut i),
            b'/' if i + 1 < n && u[i + 1] == b'*' => {
                i += 2;
                while i + 1 < n && !(u[i] == b'*' && u[i + 1] == b'/') {
                    i += 1;
                }
                i = n.min(i + 2);
                TokenKind::Comment
            }
            // $tag$ … $tag$ or $1
            b'$' => {
                let mut j = i + 1;
                while j < n && is_word_byte(u[j]) && u[j] != b'$' {
                    j += 1;
                }
                if j < n && u[j] == b'$' {
                    let tag = &u[i..=j];
                    let mut k = j + 1;
                    while k + tag.len() <= n && &u[k..k + tag.len()] != tag {
                        k += 1;
                    }
                    i = n.min(k + tag.len());
                    TokenKind::String
                } else {
                    i = j;
                    TokenKind::Param
                }
            }
            // :name parameter, :: cast, := assignment
            b':' => {
                if i + 1 < n && (u[i + 1] == b':' || u[i + 1] == b'=') {
                    i += 2;
                    TokenKind::Op
                } else if i + 1 < n && is_word_byte(u[i + 1]) && !u[i + 1].is_ascii_digit() {
                    i += 1;
                    while i < n && is_word_byte(u[i]) {
                        i += 1;
                    }
                    TokenKind::Param
                } else {
                    i += 1;
                    TokenKind::Op
                }
            }
            b'(' => single(&mut i, TokenKind::Open),
            b')' => single(&mut i, TokenKind::Close),
            b',' => single(&mut i, TokenKind::Comma),
            b';' => single(&mut i, TokenKind::Semicolon),
            b'.' if !(i + 1 < n && u[i + 1].is_ascii_digit()) => single(&mut i, TokenKind::Dot),
            b'0'..=b'9' | b'.' => {
                while i < n
                    && (u[i].is_ascii_digit()
                        || matches!(u[i], b'.' | b'e' | b'E')
                        || (matches!(u[i], b'+' | b'-') && matches!(u[i - 1], b'e' | b'E')))
                {
                    i += 1;
                }
                TokenKind::Number
            }
            _ if is_word_byte(c) => {
                while i < n && is_word_byte(u[i]) {
                    i += 1;
                }
                TokenKind::Word
            }
            _ => {
                i += 1;
                // Two-character operators.
                if i < n {
                    let pair = [c, u[i]];
                    const PAIRS: [&[u8; 2]; 10] =
                        [b"<=", b">=", b"<>", b"!=", b"||", b"->", b"#>", b"@>", b"<@", b"&&"];
                    if PAIRS.contains(&&pair) {
                        i += 1;
                        // ->> #>>
                        if (&pair == b"->" || &pair == b"#>") && i < n && u[i] == b'>' {
                            i += 1;
                        }
                    }
                }
                TokenKind::Op
            }
        };
        out.push(SqlToken { kind, text: sql[start..i].to_string(), offset: start });
    }
    out
}

fn line_comment(u: &[u8], i: &mut usize) -> TokenKind {
    while *i < u.len() && u[*i] != b'\n' {
        *i += 1;
    }
    TokenKind::Comment
}

fn single(i: &mut usize, kind: TokenKind) -> TokenKind {
    *i += 1;
    kind
}

// MARK: - Formatting

const CLAUSES: &[&[&str]] = &[
    &["select"],
    &["from"],
    &["where"],
    &["group", "by"],
    &["order", "by"],
    &["having"],
    &["limit"],
    &["offset"],
    &["union", "all"],
    &["union"],
    &["except"],
    &["intersect"],
    &["values"],
    &["set"],
    &["returning"],
    &["window"],
    &["insert", "into"],
    &["update"],
    &["delete", "from"],
    &["with"],
    &["on", "conflict"],
    &["fetch"],
    &["for", "update"],
];
pub(crate) const JOIN_WORDS: &[&str] =
    &["join", "left", "right", "full", "inner", "outer", "cross", "natural", "lateral"];
const BREAKING_LIST: &[&str] = &["select", "set", "returning"];
const SPACE_BEFORE_PAREN: &[&str] = &[
    "in", "values", "as", "on", "using", "and", "or", "not", "exists", "from", "join", "into", "where", "any", "all",
    "some", "then", "else", "when", "over", "filter",
];

fn lower(t: &SqlToken) -> String {
    if t.kind == TokenKind::Word {
        t.text.to_lowercase()
    } else {
        String::new()
    }
}

struct Frame {
    indent: usize,
    opened_at: usize,
    subquery: bool,
    clause: String,
    break_list: bool,
}

impl Frame {
    fn new(indent: usize, opened_at: usize, subquery: bool) -> Self {
        Self { indent, opened_at, subquery, clause: String::new(), break_list: false }
    }
}

/// The text being built, a line at a time.
#[derive(Default)]
struct Lines {
    lines: Vec<String>,
    line: String,
    indent: usize,
}

impl Lines {
    fn newline(&mut self, level: usize) {
        if !trim_spaces(&self.line).is_empty() {
            self.lines.push(std::mem::take(&mut self.line));
        }
        self.indent = level;
        self.line = "  ".repeat(level);
    }

    fn append(&mut self, s: &str, space: bool) {
        let at_start = trim_spaces(&self.line).is_empty();
        if space && !at_start {
            self.line.push(' ');
        }
        self.line.push_str(s);
    }
}

/// Reformats SQL: keywords in capitals, one clause per line, select lists and AND/OR conditions on their own lines,
/// subqueries indented. Strings, names and comments stay exactly as they were.
pub fn format(sql: &str) -> String {
    let extra = [
        "into", "conflict", "do", "nothing", "by", "is", "between", "like", "ilike", "asc", "desc", "nulls", "last",
        "first",
    ];
    let keywords: HashSet<String> = KEYWORDS
        .iter()
        .map(|k| k.to_lowercase())
        .chain(JOIN_WORDS.iter().chain(extra.iter()).map(|w| w.to_string()))
        .collect();
    let tokens: Vec<SqlToken> = tokens(sql).into_iter().filter(|t| t.kind != TokenKind::Space).collect();
    let mut stack = vec![Frame::new(0, 0, false)];
    let mut out = Lines::default();
    let mut prev: Option<&SqlToken> = None;

    let clause_at = |i: usize| -> Option<&[&str]> {
        CLAUSES
            .iter()
            .copied()
            .find(|c| i + c.len() <= tokens.len() && c.iter().zip(&tokens[i..]).all(|(w, t)| *w == lower(t)))
    };
    // Whether the list starting at i has commas at its own depth before the clause ends.
    let list_has_commas = |from: usize| -> bool {
        let mut depth = 0;
        for (j, t) in tokens.iter().enumerate().skip(from) {
            match t.kind {
                TokenKind::Open => depth += 1,
                TokenKind::Close => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                TokenKind::Semicolon => return false,
                TokenKind::Comma if depth == 0 => return true,
                _ if depth == 0 && clause_at(j).is_some() => return false,
                _ => {}
            }
        }
        false
    };
    let space_before = |t: &SqlToken, prev: Option<&SqlToken>, clause: &str| -> bool {
        let Some(p) = prev else { return false };
        if p.kind == TokenKind::Dot || p.kind == TokenKind::Open || p.text == "::" {
            return false;
        }
        if matches!(t.kind, TokenKind::Comma | TokenKind::Semicolon | TokenKind::Close | TokenKind::Dot)
            || t.text == "::"
        {
            return false;
        }
        if t.kind == TokenKind::Open && clause == "insert into" && matches!(p.kind, TokenKind::Word | TokenKind::Quoted)
        {
            return true;
        }
        if t.kind == TokenKind::Open && p.kind == TokenKind::Word {
            let w = p.text.to_lowercase();
            return SPACE_BEFORE_PAREN.contains(&w.as_str()) || CLAUSES.iter().any(|c| c.last() == Some(&w.as_str()));
        }
        true
    };

    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        let top = stack.len() - 1;
        let base = stack[top].indent;
        if let Some(c) = clause_at(i) {
            let name = c.join(" ");
            out.newline(base);
            out.append(&c.iter().map(|w| w.to_uppercase()).collect::<Vec<_>>().join(" "), false);
            stack[top].clause = name.clone();
            stack[top].break_list = false;
            i += c.len();
            prev = Some(&tokens[i - 1]);
            if BREAKING_LIST.contains(&name.as_str()) {
                if i < tokens.len() && ["distinct", "all"].contains(&lower(&tokens[i]).as_str()) {
                    out.append(&tokens[i].text.to_uppercase(), true);
                    prev = Some(&tokens[i]);
                    i += 1;
                }
                if list_has_commas(i) {
                    stack[top].break_list = true;
                    out.newline(base + 1);
                    prev = None;
                }
            }
            continue;
        }
        let w = lower(t);
        let clause = stack[top].clause.clone();
        let after_join = prev.is_some_and(|p| JOIN_WORDS.contains(&lower(p).as_str()));
        match t.kind {
            TokenKind::Word if JOIN_WORDS.contains(&w.as_str()) && !after_join && w != "lateral" => {
                out.newline(base);
                out.append(&t.text.to_uppercase(), false);
            }
            TokenKind::Word
                if (w == "and" || w == "or")
                    && (clause == "where" || clause == "having")
                    && !in_between(&tokens, i) =>
            {
                out.newline(base + 1);
                out.append(&t.text.to_uppercase(), false);
            }
            TokenKind::Comma => {
                out.append(",", false);
                if stack[top].break_list {
                    out.newline(base + 1);
                    prev = None;
                    i += 1;
                    continue;
                }
            }
            TokenKind::Open => {
                let is_sub = i + 1 < tokens.len() && ["select", "with"].contains(&lower(&tokens[i + 1]).as_str());
                out.append("(", space_before(t, prev, &clause));
                stack.push(Frame::new(if is_sub { out.indent + 1 } else { base }, out.indent, is_sub));
            }
            TokenKind::Close => {
                // The outermost frame stays (Swift reads it again); it is never a subquery.
                if let Some(frame) = (stack.len() > 1).then(|| stack.pop()).flatten().filter(|f| f.subquery) {
                    out.newline(frame.opened_at);
                }
                out.append(")", false);
            }
            TokenKind::Semicolon => {
                out.append(";", false);
                out.lines.push(std::mem::take(&mut out.line));
                out.lines.push(String::new());
                out.indent = 0;
                stack = vec![Frame::new(0, 0, false)];
                prev = None;
                i += 1;
                continue;
            }
            TokenKind::Comment => {
                out.append(&t.text, space_before(t, prev, &clause));
                if t.text.starts_with("--") || t.text.starts_with('#') {
                    out.newline(out.indent);
                    prev = None;
                    i += 1;
                    continue;
                }
            }
            TokenKind::Word => {
                let text = if keywords.contains(&w) { t.text.to_uppercase() } else { t.text.clone() };
                out.append(&text, space_before(t, prev, &clause));
            }
            _ => out.append(&t.text, space_before(t, prev, &clause)),
        }
        prev = Some(t);
        i += 1;
    }
    let mut lines = out.lines;
    if !trim_spaces(&out.line).is_empty() {
        lines.push(out.line);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n") + "\n"
}

/// `x BETWEEN a AND b`: the AND two or three tokens after BETWEEN belongs to it.
fn in_between(tokens: &[SqlToken], i: usize) -> bool {
    for t in tokens[..i].iter().rev().take(6) {
        let w = lower(t);
        if w == "between" {
            return true;
        }
        if w == "and" || w == "or" {
            return false;
        }
    }
    false
}
