//! SQLTools.swift: the SQL lexer, the formatter, named parameters, table aliases and snippets.
//!
//! Offsets are byte offsets into the Rust string. The lexer reads bytes: Swift's reads UTF-16 units and takes every
//! unit from 128 up as part of a word, and every byte of a non-ASCII char is 128 or more, so the tokens are the same
//! and always start and end on a char boundary.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::dialect::{parses_as_double, trim_spaces, Dialect};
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

// MARK: - Parameters and aliases (an extension of SQLText in Swift)

/// Named parameters like :customer_id, in order of first use. Casts (::int) and strings are skipped.
pub fn parameters(sql: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    tokens(sql)
        .into_iter()
        .filter(|t| t.kind == TokenKind::Param && t.text.starts_with(':'))
        .map(|t| t.text[1..].to_string())
        .filter(|name| seen.insert(name.clone()))
        .collect()
}

/// Puts values in for :name parameters. Numbers and NULL go in as they are, anything else as a quoted string.
/// A value starting with = is used as raw SQL (=now()).
pub fn bind(sql: &str, values: &HashMap<String, String>, dialect: &Dialect) -> String {
    let mut out = String::with_capacity(sql.len());
    for t in tokens(sql) {
        let value =
            (t.kind == TokenKind::Param).then(|| t.text.strip_prefix(':')).flatten().and_then(|n| values.get(n));
        let Some(v) = value else {
            out.push_str(&t.text);
            continue;
        };
        let trimmed = trim_spaces(v);
        if trimmed.to_uppercase() == "NULL" {
            out.push_str("NULL");
        } else if let Some(raw) = trimmed.strip_prefix('=') {
            out.push_str(raw);
        } else if parses_as_double(trimmed)
            && !trimmed.is_empty()
            && (!trimmed.starts_with('0') || trimmed == "0" || trimmed.starts_with("0."))
        {
            out.push_str(trimmed);
        } else {
            out.push_str(&dialect.literal(v));
        }
    }
    out
}

/// Tables named in FROM, JOIN, UPDATE and INTO, by alias and by name (both lowercased) → table name.
pub fn table_aliases(sql: &str) -> HashMap<String, String> {
    let tokens: Vec<SqlToken> =
        tokens(sql).into_iter().filter(|t| t.kind != TokenKind::Space && t.kind != TokenKind::Comment).collect();
    let reserved: HashSet<String> =
        KEYWORDS.iter().map(|k| k.to_lowercase()).chain(JOIN_WORDS.iter().map(|w| w.to_string())).collect();
    let is_name = |t: &SqlToken| matches!(t.kind, TokenKind::Word | TokenKind::Quoted);
    let is_reserved = |t: &SqlToken| t.kind == TokenKind::Word && reserved.contains(&t.text.to_lowercase());
    let unquote = |t: &SqlToken| {
        if t.kind != TokenKind::Quoted {
            return t.text.clone();
        }
        let mut chars = t.text.chars();
        chars.next();
        chars.next_back();
        chars.as_str().to_string()
    };
    let mut out = HashMap::new();
    let mut i = 0;
    let mut depth: i64 = 0;
    // Paren depth of the FROM list we're in.
    let mut from_depth: Option<i64> = None;
    while i < tokens.len() {
        let t = &tokens[i];
        let w = lower(t);
        if t.kind == TokenKind::Open {
            depth += 1;
        }
        if t.kind == TokenKind::Close {
            depth -= 1;
            if from_depth.is_some_and(|f| depth < f) {
                from_depth = None;
            }
        }
        let starts = ["from", "join", "update", "into"].contains(&w.as_str());
        let continues = from_depth == Some(depth) && t.kind == TokenKind::Comma;
        if w == "from" {
            from_depth = Some(depth);
        } else if from_depth == Some(depth)
            && (["where", "group", "order", "having", "limit", "union", "select", "returning"].contains(&w.as_str())
                || t.kind == TokenKind::Semicolon)
        {
            from_depth = None;
        }
        let next = tokens.get(i + 1);
        if (starts || continues)
            && next.is_some_and(|n| is_name(n) && !(is_reserved(n) && n.text.to_lowercase() != "lateral"))
        {
            let mut j = i + 1;
            let mut name = unquote(&tokens[j]);
            while j + 2 < tokens.len() && tokens[j + 1].kind == TokenKind::Dot && is_name(&tokens[j + 2]) {
                name = unquote(&tokens[j + 2]);
                j += 2;
            }
            out.insert(name.to_lowercase(), name.clone());
            let mut k = j + 1;
            if tokens.get(k).is_some_and(|t| t.kind == TokenKind::Word && t.text.to_lowercase() == "as") {
                k += 1;
            }
            if let Some(alias) = tokens.get(k).filter(|t| is_name(t) && !is_reserved(t)) {
                out.insert(unquote(alias).to_lowercase(), name);
            }
            i = j;
        }
        i += 1;
    }
    out
}

// MARK: - Snippets

/// A snippet body with its placeholders filled in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded {
    pub text: String,
    /// Placeholder ranges (bytes, relative to the start) in the order Tab visits them; the last is $0 or the end.
    pub stops: Vec<Range<usize>>,
}

/// `SnippetText.expand`: expands `${1:default}`, `${2}`, `$1` and `$0`. Indentation of the first line is repeated on
/// following lines.
pub fn expand_snippet(body: &str, indent: &str) -> Expanded {
    let source = body.replace('\n', &format!("\n{indent}"));
    let mut out = String::new();
    let mut stops: Vec<(i64, Range<usize>)> = Vec::new();
    let mut i = 0;
    while i < source.len() {
        let rest = &source[i..];
        if let Some(after) = rest.strip_prefix('$') {
            if let Some(inner_start) = after.strip_prefix('{') {
                if let Some(close) = inner_start.find('}') {
                    let inner = &inner_start[..close];
                    let (number, text) = inner.split_once(':').unwrap_or((inner, ""));
                    if let Ok(n) = number.parse::<i64>() {
                        let start = out.len();
                        out.push_str(text);
                        stops.push((n, start..out.len()));
                        i += 2 + close + 1;
                        continue;
                    }
                }
            } else if let Some(digit) = after.chars().next().and_then(|c| c.to_digit(10)) {
                stops.push((i64::from(digit), out.len()..out.len()));
                i += 2;
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or_default();
        out.push(c);
        i += c.len_utf8();
    }
    let mut ordered: Vec<(i64, Range<usize>)> = stops.iter().filter(|(n, _)| *n > 0).cloned().collect();
    ordered.sort_by_key(|(n, _)| *n);
    let mut ordered: Vec<Range<usize>> = ordered.into_iter().map(|(_, r)| r).collect();
    ordered.push(stops.iter().find(|(n, _)| *n == 0).map_or(out.len()..out.len(), |(_, r)| r.clone()));
    Expanded { text: out, stops: ordered }
}

/// A snippet that comes with the app. The store keeps snippets as its own type, made from these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltInSnippet {
    pub trigger: &'static str,
    pub name: &'static str,
    /// ${1:placeholder}, ${2}, … are visited with Tab; $0 is where the cursor ends.
    pub body: &'static str,
}

const fn snippet(trigger: &'static str, name: &'static str, body: &'static str) -> BuiltInSnippet {
    BuiltInSnippet { trigger, name, body }
}

pub const BUILT_IN_SNIPPETS: [BuiltInSnippet; 11] = [
    snippet("sel", "Select rows", "SELECT ${2:*}\nFROM ${1:table}\nWHERE ${3:true}\nLIMIT ${4:100};$0"),
    snippet("selc", "Count rows", "SELECT COUNT(*)\nFROM ${1:table}\nWHERE ${2:true};$0"),
    snippet("selg", "Group and count", "SELECT ${2:column}, COUNT(*)\nFROM ${1:table}\nGROUP BY 1\nORDER BY 2 DESC;$0"),
    snippet("join", "Join", "JOIN ${1:table} ON ${2:condition}$0"),
    snippet("ins", "Insert a row", "INSERT INTO ${1:table} (${2:columns})\nVALUES (${3:values});$0"),
    snippet("upd", "Update rows", "UPDATE ${1:table}\nSET ${2:column} = ${3:value}\nWHERE ${4:id = 1};$0"),
    snippet("del", "Delete rows", "DELETE FROM ${1:table}\nWHERE ${2:id = 1};$0"),
    snippet("cte", "WITH query", "WITH recent AS (\n  ${1:SELECT 1}\n)\nSELECT *\nFROM recent;$0"),
    snippet(
        "ct",
        "Create table",
        "CREATE TABLE ${1:name} (\n  id ${2:bigint} PRIMARY KEY,\n  ${3:column} ${4:text}$0\n);",
    ),
    snippet("idx", "Create index", "CREATE INDEX ${1:name} ON ${2:table} (${3:column});$0"),
    snippet("case", "CASE expression", "CASE WHEN ${1:condition} THEN ${2:value} ELSE ${3:other} END$0"),
];
