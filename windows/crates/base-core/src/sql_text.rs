//! SQLText.swift: reading SQL text: where statements start and end, and what kind they are.
//!
//! Offsets are byte offsets into the Rust string (Swift used UTF-16 offsets for NSTextView).

use std::ops::Range;

use crate::model::{DatabaseKind, Family};

/// Swift keeps these in an extension of SQLText in SQLTools.swift; they live in `sql_tools` next to the lexer.
pub use crate::sql_tools::{bind, parameters, table_aliases};

/// One statement of a script: where it is (untrimmed, as a byte range) and its text (trimmed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub range: Range<usize>,
    pub sql: String,
}

/// The statements in a script with their ranges, split on semicolons outside strings, quoted names, comments and
/// Postgres dollar quotes.
pub fn statements(text: &str) -> Vec<Statement> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let n = chars.len();
    let at = |i: usize| chars.get(i).map(|&(_, c)| c);
    let offset = |i: usize| chars.get(i).map_or(text.len(), |&(o, _)| o);
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut emit = |start: usize, end: usize| {
        let range = offset(start)..offset(end);
        let sql = text[range.clone()].trim();
        if !sql.is_empty() && !is_only_comments(sql) {
            out.push(Statement { range, sql: sql.to_string() });
        }
    };
    while i < n {
        let c = chars[i].1;
        match c {
            '\'' | '"' | '`' => {
                i += 1;
                while i < n {
                    if chars[i].1 == c {
                        if at(i + 1) == Some(c) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    // backslash escape (MySQL)
                    if c == '\'' && chars[i].1 == '\\' && i + 1 < n {
                        i += 2;
                        continue;
                    }
                    i += 1;
                }
                i += 1;
            }
            '-' if at(i + 1) == Some('-') => {
                while i < n && chars[i].1 != '\n' {
                    i += 1;
                }
            }
            // # comment (MySQL)
            '#' => {
                while i < n && chars[i].1 != '\n' {
                    i += 1;
                }
            }
            '/' if at(i + 1) == Some('*') => {
                i += 2;
                while i + 1 < n && !(chars[i].1 == '*' && chars[i + 1].1 == '/') {
                    i += 1;
                }
                i += 2;
            }
            // $tag$ … $tag$
            '$' => {
                let mut j = i + 1;
                while j < n && (chars[j].1.is_alphanumeric() || chars[j].1 == '_') {
                    j += 1;
                }
                if at(j) == Some('$') {
                    let tag: Vec<char> = chars[i..=j].iter().map(|&(_, c)| c).collect();
                    let mut k = j + 1;
                    while k + tag.len() <= n && !chars[k..k + tag.len()].iter().map(|&(_, c)| c).eq(tag.iter().copied())
                    {
                        k += 1;
                    }
                    i = n.min(k + tag.len());
                } else {
                    i += 1;
                }
            }
            ';' => {
                emit(start, i);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    emit(start, n);
    out
}

/// The statement the cursor is in (or right after).
pub fn statement_at(location: usize, text: &str) -> Option<Statement> {
    let all = statements(text);
    if let Some(hit) = all.iter().find(|s| location >= s.range.start && location <= s.range.end) {
        return Some(hit.clone());
    }
    all.iter().rev().find(|s| s.range.start <= location).or(all.first()).cloned()
}

pub(crate) fn is_only_comments(sql: &str) -> bool {
    let mut rest = sql;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return true;
        }
        if rest.starts_with("--") || rest.starts_with('#') {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
        } else if let Some(after) = rest.strip_prefix("/*") {
            let Some(end) = after.find("*/") else { return true };
            rest = &after[end + 2..];
        } else {
            return false;
        }
    }
}

// MARK: Reading or writing

/// True unless everything in the text is known to only read. Read-only connections refuse what this calls a
/// write, and the other safe modes ask first, so the answer leans one way on purpose: a statement the app doesn't
/// recognise is a write. (The old check listed the writes it knew, and let through CALL, MERGE, COPY,
/// SELECT … INTO, and every Redis and MongoDB command.)
pub fn is_write(sql: &str, kind: DatabaseKind) -> bool {
    !is_read_only(sql, kind)
}

pub fn is_read_only(sql: &str, kind: DatabaseKind) -> bool {
    let family = kind.family();
    match family {
        // RedisText.isReadOnly and MongoText.isReadOnly arrive in wave 2, thread "Documents and keys", which
        // replaces this arm. Until then every command counts as a write, the side this check leans to.
        Family::Redis | Family::Mongo => false,
        // Engines disagree on where a string ends (is a backslash an escape?). A statement reads only when it
        // does under both readings, so a quote can't hide a second statement from this check.
        _ => {
            statements(sql).iter().all(|s| [true, false].iter().all(|&b| reads_only(&words(&s.sql, b, family), family)))
        }
    }
}

/// The words and the few signs that matter (; = ( .) of a statement, lower case, without what is inside strings,
/// quoted names and comments. What is left out is only what no engine could run: `--x`, `#` comments, `/*! … */`
/// and dollar-quoted text stay in, since some engine runs or doesn't skip each.
///
/// Swift walks Characters (grapheme clusters); this walks chars, so a quote followed by a combining mark is still
/// a quote, as the server reads it.
pub(crate) fn words(sql: &str, backslash_escapes: bool, family: Family) -> Vec<String> {
    let chars: Vec<char> = sql.chars().collect();
    let n = chars.len();
    let at = |i: usize| chars.get(i).copied();
    let mut out = Vec::new();
    let mut word = String::new();
    let mut i = 0;
    fn flush(word: &mut String, out: &mut Vec<String>) {
        if !word.is_empty() {
            out.push(word.to_lowercase());
            word.clear();
        }
    }
    let brackets = matches!(family, Family::Tsql | Family::Sqlite);
    while i < n {
        let c = chars[i];
        if c == '\'' || c == '"' || c == '`' {
            flush(&mut word, &mut out);
            i += 1;
            while i < n {
                if chars[i] == c {
                    if at(i + 1) == Some(c) {
                        i += 2;
                        continue;
                    }
                    break;
                }
                if backslash_escapes && c != '`' && chars[i] == '\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                i += 1;
            }
            i += 1;
        } else if c == '[' && brackets {
            flush(&mut word, &mut out);
            while i < n && chars[i] != ']' {
                i += 1;
            }
            i += 1;
        } else if c == '-' && i + 2 < n && chars[i + 1] == '-' && chars[i + 2].is_whitespace() {
            flush(&mut word, &mut out);
            while i < n && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '-' && i + 2 == n && chars[i + 1] == '-' {
            flush(&mut word, &mut out);
            i += 2;
        } else if c == '/'
            && i + 2 < n
            && chars[i + 1] == '*'
            && chars[i + 2] != '!'
            && !(chars[i + 2] == 'M' && at(i + 3) == Some('!'))
        {
            flush(&mut word, &mut out);
            i += 2;
            while i < n && !(chars[i] == '*' && at(i + 1) == Some('/')) {
                i += 1;
            }
            i += 2;
        } else if c.is_alphabetic() || c.is_numeric() || c == '_' {
            word.push(c);
            i += 1;
        } else {
            flush(&mut word, &mut out);
            if ";=(.".contains(c) {
                out.push(c.to_string());
            }
            i += 1;
        }
    }
    flush(&mut word, &mut out);
    out
}

/// Words that make a statement a write wherever they stand: inside a WITH, after a SELECT (SELECT … INTO,
/// FOR UPDATE), or as a second statement.
const WRITES_ANYWHERE: &[&str] = &["insert", "update", "delete", "merge", "into", "upsert"];
/// SQL Server needs no semicolon between statements, so any of its writing statements can follow a SELECT.
const WRITES_ANYWHERE_TSQL: &[&str] = &[
    "exec",
    "execute",
    "create",
    "drop",
    "alter",
    "truncate",
    "grant",
    "revoke",
    "deny",
    "backup",
    "restore",
    "dbcc",
    "kill",
    "shutdown",
    "bulk",
    "reconfigure",
    "sp_executesql",
];
/// With EXPLAIN ANALYZE the statement really runs, so it must not be any kind of write.
const WRITES_WHEN_RUN: &[&str] = &[
    "create", "drop", "alter", "truncate", "call", "exec", "execute", "do", "copy", "refresh", "vacuum", "reindex",
    "cluster", "grant", "revoke", "replace", "load", "lock", "comment", "set",
];
const TRANSACTION_WORDS: &[&str] = &[
    "transaction",
    "work",
    "isolation",
    "level",
    "read",
    "only",
    "committed",
    "uncommitted",
    "repeatable",
    "serializable",
    "snapshot",
    "deferrable",
    "not",
    "deferred",
    "and",
    "no",
    "chain",
];
/// PRAGMAs that only report.
const READING_PRAGMAS: &[&str] = &[
    "table_info",
    "table_xinfo",
    "table_list",
    "index_list",
    "index_info",
    "index_xinfo",
    "foreign_key_list",
    "database_list",
    "collation_list",
    "function_list",
    "module_list",
    "pragma_list",
    "compile_options",
    "database_size",
    "show_tables",
    "show_tables_expanded",
    "version",
    "storage_info",
    "integrity_check",
    "quick_check",
    "foreign_key_check",
    "freelist_count",
    "page_count",
    "data_version",
];

fn reads_only(all: &[String], family: Family) -> bool {
    let has = |list: &[&str], w: &String| list.contains(&w.as_str());
    let mut words = all;
    while words.last().is_some_and(|w| w == ";") {
        words = &words[..words.len() - 1];
    }
    // A semicolon in the middle means this is more than one statement after all.
    if words.iter().any(|w| w == ";") {
        return false;
    }
    let start: &[String] = &words[words.iter().position(|w| w != "(").unwrap_or(words.len())..];
    let Some(first) = start.first() else { return true };
    let rest = &start[1..];
    // EXPLAIN without ANALYZE only plans: the statement it explains doesn't run, whatever it is.
    let runs = rest.iter().any(|w| w == "analyze" || w == "analyse");
    if first == "explain" && !runs {
        return true;
    }
    if words.iter().any(|w| has(WRITES_ANYWHERE, w)) {
        return false;
    }
    if family == Family::Tsql && words.iter().any(|w| has(WRITES_ANYWHERE_TSQL, w)) {
        return false;
    }
    match first.as_str() {
        "select" | "with" | "values" | "table" | "from" | "show" | "describe" | "desc" | "use" | "summarize"
        | "pivot" | "unpivot" | "exists" | "list" => true,
        "explain" => !rest.iter().any(|w| has(WRITES_WHEN_RUN, w)),
        "pragma" => {
            if !matches!(family, Family::Sqlite | Family::Duckdb) || rest.iter().any(|w| w == "=") {
                return false;
            }
            let name = rest.iter().take_while(|w| *w != "(").last().map_or("", String::as_str);
            READING_PRAGMAS.contains(&name)
        }
        // BEGIN … END blocks, and BEGIN READ WRITE, are not just transaction control.
        "begin" | "start" | "commit" | "end" | "abort" => rest.iter().all(|w| has(TRANSACTION_WORDS, w)),
        "savepoint" | "release" => rest.len() <= 2,
        "rollback" => {
            rest.iter().filter(|w| !has(TRANSACTION_WORDS, w) && *w != "to" && *w != "savepoint").count() <= 1
        }
        _ => false,
    }
}

/// 'a', 'b''c' → ["a", "b'c"]
pub fn quoted_list(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut inside = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if inside {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    current.push('\'');
                    chars.next();
                } else {
                    inside = false;
                    out.push(std::mem::take(&mut current));
                }
            } else if c == '\\' && chars.peek().is_some() {
                current.extend(chars.next());
            } else {
                current.push(c);
            }
        } else if c == '\'' {
            inside = true;
        }
    }
    out
}

/// The values of a `CHECK (col IN ('a', 'b'))` for a column in a CREATE TABLE statement.
///
/// Swift matches `CHECK\s*\(\s*["`\[]?NAME["`\]]?\s+IN\s*\(([^)]*)\)` without case; this is that match by hand.
pub fn check_in_list(column: &str, create: &str) -> Option<Vec<String>> {
    let text: Vec<char> = create.chars().collect();
    let name: Vec<char> = column.chars().collect();
    let inside = (0..text.len()).find_map(|start| match_check(&text, start, &name))?;
    let values = quoted_list(&inside);
    (!values.is_empty()).then_some(values)
}

/// The text inside `IN (…)` when the CHECK pattern matches at `start`.
fn match_check(text: &[char], start: usize, name: &[char]) -> Option<String> {
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let word = |at: usize, w: &[char]| {
        (at + w.len() <= text.len() && text[at..at + w.len()].iter().zip(w).all(|(&a, &b)| same(a, b)))
            .then_some(at + w.len())
    };
    let spaces = |mut at: usize| {
        while at < text.len() && text[at].is_whitespace() {
            at += 1;
        }
        at
    };
    let mut at = word(start, &['c', 'h', 'e', 'c', 'k'])?;
    at = spaces(at);
    if text.get(at) != Some(&'(') {
        return None;
    }
    at = spaces(at + 1);
    // The optional quote before and after the name: taken when there, and tried without when that fails.
    let opens = if matches!(text.get(at), Some('"' | '`' | '[')) { vec![at + 1, at] } else { vec![at] };
    for open in opens {
        let Some(after_name) = word(open, name) else { continue };
        let closes = if matches!(text.get(after_name), Some('"' | '`' | ']')) {
            vec![after_name + 1, after_name]
        } else {
            vec![after_name]
        };
        for close in closes {
            let gap = spaces(close);
            if gap == close {
                continue;
            }
            let Some(mut at) = word(gap, &['i', 'n']) else { continue };
            at = spaces(at);
            if text.get(at) != Some(&'(') {
                continue;
            }
            let body_start = at + 1;
            let end = text[body_start..].iter().position(|&c| c == ')')?;
            return Some(text[body_start..body_start + end].iter().collect());
        }
    }
    None
}

pub const KEYWORDS: &[&str] = &[
    "SELECT",
    "FROM",
    "WHERE",
    "AND",
    "OR",
    "NOT",
    "IN",
    "IS",
    "NULL",
    "LIKE",
    "ILIKE",
    "BETWEEN",
    "EXISTS",
    "AS",
    "ON",
    "JOIN",
    "LEFT",
    "RIGHT",
    "INNER",
    "OUTER",
    "FULL",
    "CROSS",
    "NATURAL",
    "USING",
    "GROUP",
    "BY",
    "ORDER",
    "HAVING",
    "LIMIT",
    "OFFSET",
    "UNION",
    "ALL",
    "DISTINCT",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "CREATE",
    "TABLE",
    "VIEW",
    "INDEX",
    "UNIQUE",
    "PRIMARY",
    "KEY",
    "FOREIGN",
    "REFERENCES",
    "DROP",
    "ALTER",
    "ADD",
    "COLUMN",
    "RENAME",
    "TO",
    "TRUNCATE",
    "BEGIN",
    "COMMIT",
    "ROLLBACK",
    "TRANSACTION",
    "CASE",
    "WHEN",
    "THEN",
    "ELSE",
    "END",
    "ASC",
    "DESC",
    "DEFAULT",
    "CHECK",
    "CONSTRAINT",
    "WITH",
    "RECURSIVE",
    "RETURNING",
    "CAST",
    "TRUE",
    "FALSE",
    "IF",
    "REPLACE",
    "EXPLAIN",
    "ANALYZE",
    "SHOW",
    "USE",
    "GRANT",
    "REVOKE",
    "SCHEMA",
    "DATABASE",
    "TRIGGER",
    "FUNCTION",
    "PROCEDURE",
    "RETURNS",
    "LANGUAGE",
    "CASCADE",
    "RESTRICT",
    "COUNT",
    "SUM",
    "AVG",
    "MIN",
    "MAX",
    "COALESCE",
    "NULLIF",
    "NOW",
    "INTERVAL",
    "OVER",
    "PARTITION",
    "WINDOW",
    "FILTER",
    "LATERAL",
    "EXCEPT",
    "INTERSECT",
    "FETCH",
    "FIRST",
    "NEXT",
    "ROWS",
    "ONLY",
    "VACUUM",
];
