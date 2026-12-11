//! Dialect.swift: how an engine spells identifiers and values, and the SQL (or commands, for MongoDB and Redis) the
//! app writes for it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::{DatabaseError, DatabaseKind, DbResult, EditorKind, Family, ResultColumn, TableRef};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Dialect {
    pub kind: DatabaseKind,
}

/// How staged edits are written as one unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transactions {
    /// BEGIN, the statements one by one (each checked), COMMIT.
    Statements { begin: &'static str },
    /// One request with everything inside BEGIN … COMMIT (stateless HTTP engines).
    Script { begin: &'static str, commit: &'static str },
    /// No transactions: one by one.
    None,
}

impl Dialect {
    pub fn new(kind: DatabaseKind) -> Self {
        Self { kind }
    }

    pub fn family(&self) -> Family {
        self.kind.family()
    }

    pub fn transactions(&self) -> Transactions {
        use DatabaseKind::*;
        match self.kind {
            Postgres | Sqlite | Libsql | Duckdb => Transactions::Statements { begin: "BEGIN" },
            Mysql => Transactions::Statements { begin: "START TRANSACTION" },
            Sqlserver => Transactions::Statements { begin: "BEGIN TRANSACTION" },
            Oracle => Transactions::Statements { begin: "SET TRANSACTION READ WRITE" },
            Snowflake => Transactions::Script { begin: "BEGIN", commit: "COMMIT" },
            Bigquery => Transactions::Script { begin: "BEGIN TRANSACTION", commit: "COMMIT TRANSACTION" },
            D1 | Clickhouse | Cassandra | Mongodb | Redis => Transactions::None,
        }
    }

    /// The statement that starts a transaction, where the engine has one per connection.
    pub fn begin(&self) -> &'static str {
        match self.transactions() {
            Transactions::Statements { begin } | Transactions::Script { begin, .. } => begin,
            Transactions::None => "",
        }
    }

    pub fn quote(&self, identifier: &str) -> String {
        match self.family() {
            Family::Mysql => format!("`{}`", identifier.replace('`', "``")),
            // Inside backticks, ClickHouse and BigQuery read a backslash as an escape, as they do in strings:
            // a name ending in one would otherwise swallow the closing backtick.
            Family::Bigquery | Family::Clickhouse => {
                format!("`{}`", identifier.replace('\\', "\\\\").replace('`', "\\`"))
            }
            Family::Tsql => format!("[{}]", identifier.replace(']', "]]")),
            Family::Mongo | Family::Redis => identifier.to_string(),
            _ => format!("\"{}\"", identifier.replace('"', "\"\"")),
        }
    }

    pub fn qualified(&self, table: &TableRef) -> String {
        match table.schema.as_deref() {
            Some(schema) if !schema.is_empty() => format!("{}.{}", self.quote(schema), self.quote(&table.name)),
            _ => self.quote(&table.name),
        }
    }

    /// Engines that won't compare a number column with a quoted string, so numbers go in bare.
    pub fn strict_types(&self) -> bool {
        matches!(self.family(), Family::Bigquery | Family::Clickhouse | Family::Cql)
    }

    /// A text value as a literal: `literal_typed(Some(value), false, None)`.
    pub fn literal(&self, value: &str) -> String {
        self.literal_typed(Some(value), false, None)
    }

    /// A value as a literal. Text the user typed is sent as a quoted string, which most engines cast to the
    /// column's type (numbers, dates, JSON, UUIDs, booleans). Strict engines get numbers and booleans bare,
    /// when `type_name` says the column is one. Binary columns take 0x… hex.
    pub fn literal_typed(&self, value: Option<&str>, binary: bool, type_name: Option<&str>) -> String {
        let Some(value) = value else { return "NULL".to_string() };
        let family = self.family();
        if binary {
            if let Some(hex) = Self::hex_digits(value) {
                return match family {
                    // E'' so the backslash means the same whatever standard_conforming_strings is.
                    Family::Postgres => format!("E'\\\\x{hex}'"),
                    Family::Tsql | Family::Cql => format!("0x{hex}"),
                    Family::Oracle => format!("HEXTORAW('{hex}')"),
                    Family::Snowflake => format!("TO_BINARY('{hex}', 'HEX')"),
                    Family::Bigquery => format!("FROM_HEX('{hex}')"),
                    Family::Clickhouse => format!("unhex('{hex}')"),
                    Family::Duckdb => format!("from_hex('{hex}')"),
                    _ => format!("X'{hex}'"),
                };
            }
        }
        if self.strict_types() || family == Family::Tsql {
            if let Some(type_name) = type_name {
                let t = type_name.to_lowercase();
                let trimmed = trim_spaces(value);
                let kind = EditorKind::for_type(&t, None);
                if kind == EditorKind::Number && parses_as_double(trimmed) {
                    return trimmed.to_string();
                }
                let lower = trimmed.to_lowercase();
                if kind == EditorKind::Boolean && (lower == "true" || lower == "false") {
                    return if family == Family::Tsql {
                        if lower == "true" { "1" } else { "0" }.to_string()
                    } else {
                        lower
                    };
                }
                if family == Family::Cql && t.contains("uuid") && is_uuid(trimmed) {
                    return trimmed.to_string();
                }
                // Collections, tuples and user types are written in CQL's own syntax, which is how the grid shows them.
                if family == Family::Cql
                    && ["list<", "set<", "map<", "tuple<", "frozen<", "udt"].iter().any(|p| t.starts_with(p))
                    && trimmed.starts_with(['[', '{', '('])
                {
                    return trimmed.to_string();
                }
            }
        }
        let doubled = value.replace('\'', "''");
        match family {
            // Backslash is an escape inside strings here: left alone, a value ending in one would take the
            // closing quote with it and the rest of the statement would be read as part of the value.
            Family::Mysql | Family::Clickhouse | Family::Snowflake => format!("'{}'", doubled.replace('\\', "\\\\")),
            // A plain '…' takes backslashes as they are only while standard_conforming_strings is on, which
            // a server or a session can turn off. E'…' reads the same either way, so it is used whenever
            // the value has a backslash.
            Family::Postgres if value.contains('\\') => format!("E'{}'", doubled.replace('\\', "\\\\")),
            Family::Postgres => format!("'{doubled}'"),
            Family::Bigquery => format!(
                "'{}'",
                value.replace('\\', "\\\\").replace('\'', "\\'").replace('\n', "\\n").replace('\r', "\\r")
            ),
            Family::Tsql => format!("N'{doubled}'"),
            Family::Oracle => Self::oracle_literal(value),
            Family::Mongo | Family::Redis => documents_and_keys_pending(self.kind),
            // SQLite, DuckDB, CQL: a backslash is only a backslash, so only quotes are doubled.
            _ => format!("'{doubled}'"),
        }
    }

    /// An Oracle string with its line breaks and other control characters written as CHR(n), joined with ||.
    /// Oracle statements go to SQL*Plus, which reads a line at a time and has commands of its own: a value
    /// with a line break in it must not put a line of its own in front of SQL*Plus.
    pub fn oracle_literal(value: &str) -> String {
        let mut parts: Vec<String> = Vec::new();
        let mut run = String::new();
        fn flush(run: &mut String, parts: &mut Vec<String>) {
            if !run.is_empty() {
                parts.push(format!("'{}'", run.replace('\'', "''")));
                run.clear();
            }
        }
        for c in value.chars() {
            if is_control(c) {
                flush(&mut run, &mut parts);
                let n = c as u32;
                parts.push(if n < 0x80 { format!("CHR({n})") } else { format!("UNISTR('\\{n:04X}')") });
            } else {
                run.push(c);
            }
        }
        flush(&mut run, &mut parts);
        if parts.is_empty() {
            "''".to_string()
        } else {
            parts.join(" || ")
        }
    }

    /// "0xABCD" or "\xabcd" → "ABCD", if the text is hex. Like Swift's `isHexDigit`, fullwidth digits count too.
    pub fn hex_digits(value: &str) -> Option<String> {
        let digits = ["0x", "\\x", "0X"].iter().find_map(|p| value.strip_prefix(p))?;
        let is_hex = |c: char| {
            c.is_ascii_hexdigit()
                || matches!(c, '\u{FF10}'..='\u{FF19}' | '\u{FF21}'..='\u{FF26}' | '\u{FF41}'..='\u{FF46}')
        };
        (digits.chars().count() % 2 == 0 && digits.chars().all(is_hex)).then(|| digits.to_string())
    }

    // MARK: Browsing

    pub fn select_page(
        &self,
        table: &TableRef,
        filter: Option<&str>,
        order: &[(String, bool)],
        limit: usize,
        offset: usize,
    ) -> String {
        let family = self.family();
        if matches!(family, Family::Mongo | Family::Redis) {
            documents_and_keys_pending(self.kind)
        }
        let filter = filter.filter(|f| !f.is_empty());
        let mut sql = format!("SELECT * FROM {}", self.qualified(table));
        if let Some(filter) = filter {
            sql += &format!(" WHERE {filter}");
        }
        // CQL sorts only on clustering columns, so it's left to the server's order.
        if !order.is_empty() && family != Family::Cql {
            let by: Vec<String> = order
                .iter()
                .map(|(column, ascending)| self.quote(column) + if *ascending { " ASC" } else { " DESC" })
                .collect();
            sql += &format!(" ORDER BY {}", by.join(", "));
        }
        match family {
            Family::Tsql => {
                if order.is_empty() {
                    sql += " ORDER BY (SELECT NULL)";
                }
                sql += &format!(" OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY");
            }
            Family::Oracle => sql += &format!(" OFFSET {offset} ROWS FETCH NEXT {limit} ROWS ONLY"),
            Family::Cql => {
                // No OFFSET in CQL: the driver reads offset + limit rows and drops the first ones.
                sql = format!("/* skip {offset} */ {sql} LIMIT {}", offset + limit);
                if filter.is_some() {
                    sql += " ALLOW FILTERING"; // after LIMIT, as CQL wants
                }
            }
            _ => {
                sql += &format!(" LIMIT {limit}");
                if offset > 0 {
                    sql += &format!(" OFFSET {offset}");
                }
            }
        }
        sql
    }

    pub fn count(&self, table: &TableRef, filter: Option<&str>) -> String {
        let family = self.family();
        if matches!(family, Family::Mongo | Family::Redis) {
            documents_and_keys_pending(self.kind)
        }
        let mut sql = format!("SELECT COUNT(*) FROM {}", self.qualified(table));
        if let Some(filter) = filter.filter(|f| !f.is_empty()) {
            sql += &format!(" WHERE {filter}{}", if family == Family::Cql { " ALLOW FILTERING" } else { "" });
        }
        sql
    }

    // MARK: Filters

    pub fn condition(&self, filter: &Filter, type_name: Option<&str>) -> Option<String> {
        if filter.column.is_empty() {
            return None;
        }
        let family = self.family();
        let column = (filter.column != Filter::ANY_COLUMN).then(|| self.quote(&filter.column));
        let value = filter.value.as_str();
        let like = |pattern: &str| pattern.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
        let text_of_raw = |col: &str| match family {
            Family::Postgres => format!("{col}::text"),
            Family::Mysql => format!("CAST({col} AS CHAR)"),
            Family::Tsql => format!("CAST({col} AS NVARCHAR(MAX))"),
            Family::Oracle => format!("TO_CHAR({col})"),
            Family::Bigquery => format!("CAST({col} AS STRING)"),
            Family::Clickhouse => format!("toString({col})"),
            Family::Duckdb | Family::Snowflake => format!("CAST({col} AS VARCHAR)"),
            Family::Cql => col.to_string(),
            _ => format!("CAST({col} AS TEXT)"),
        };
        let like_op = if matches!(family, Family::Postgres | Family::Duckdb | Family::Snowflake | Family::Clickhouse) {
            "ILIKE"
        } else {
            "LIKE"
        };
        // The one-backslash string, spelled the way this engine spells it.
        let escape_clause = if matches!(family, Family::Mysql | Family::Bigquery | Family::Clickhouse | Family::Cql) {
            String::new()
        } else {
            format!(" ESCAPE {}", self.literal("\\"))
        };
        let column = column?;
        let lit = |v: &str| self.literal_typed(Some(v), false, type_name);
        // "contains" ignores case everywhere: Oracle's and BigQuery's LIKE don't, so both sides go upper case.
        let case_fold = matches!(family, Family::Oracle | Family::Bigquery);
        let text_of = |col: &str| if case_fold { format!("UPPER({})", text_of_raw(col)) } else { text_of_raw(col) };
        let pattern = |p: &str| if case_fold { format!("UPPER({})", self.literal(p)) } else { self.literal(p) };
        let matching =
            |not: &str, p: String| format!("{} {not}{like_op} {}{escape_clause}", text_of(&column), pattern(&p));
        Some(match filter.op {
            FilterOp::Equals => format!("{column} = {}", lit(value)),
            FilterOp::NotEquals => format!("{column} <> {}", lit(value)),
            FilterOp::Less => format!("{column} < {}", lit(value)),
            FilterOp::Greater => format!("{column} > {}", lit(value)),
            FilterOp::LessOrEqual => format!("{column} <= {}", lit(value)),
            FilterOp::GreaterOrEqual => format!("{column} >= {}", lit(value)),
            FilterOp::Contains => matching("", format!("%{}%", like(value))),
            FilterOp::NotContains => matching("NOT ", format!("%{}%", like(value))),
            FilterOp::StartsWith => matching("", format!("{}%", like(value))),
            FilterOp::EndsWith => matching("", format!("%{}", like(value))),
            FilterOp::IsNull => format!("{column} IS NULL"),
            FilterOp::IsNotNull => format!("{column} IS NOT NULL"),
            FilterOp::In => {
                // Swift's split(separator:) leaves out empty pieces.
                let items: Vec<String> =
                    value.split(',').filter(|s| !s.is_empty()).map(|s| lit(trim_spaces(s))).collect();
                if items.is_empty() {
                    return None;
                }
                format!("{column} IN ({})", items.join(", "))
            }
            FilterOp::Sql => {
                if value.trim().is_empty() {
                    return None;
                }
                format!("({value})")
            }
        })
    }

    /// All enabled filters joined with AND. Free SQL filters are used as they are. `types` (column → type)
    /// lets strict engines get bare numbers.
    pub fn where_clause(&self, filters: &[Filter], types: &HashMap<String, String>) -> Option<String> {
        if matches!(self.family(), Family::Mongo | Family::Redis) {
            documents_and_keys_pending(self.kind)
        }
        let parts: Vec<String> = filters
            .iter()
            .filter(|f| f.enabled)
            .filter_map(|f| {
                if f.op == FilterOp::Sql {
                    return self.condition(&Filter::new("sql", FilterOp::Sql, f.value.clone()), None);
                }
                self.condition(f, types.get(&f.column).map(String::as_str))
            })
            .collect();
        (!parts.is_empty()).then(|| parts.join(" AND "))
    }

    /// Rows as INSERT statements, for copying and SQL export.
    pub fn insert_statements(
        &self,
        table: &TableRef,
        columns: &[ResultColumn],
        rows: &[Vec<Option<String>>],
    ) -> Vec<String> {
        let cols: Vec<String> = columns.iter().map(|c| self.quote(&c.name)).collect();
        let cols = cols.join(", ");
        let table = self.qualified(table);
        rows.iter()
            .map(|row| {
                let vals: Vec<String> = row
                    .iter()
                    .enumerate()
                    .map(|(i, v)| {
                        let column = columns.get(i);
                        self.literal_typed(
                            v.as_deref(),
                            column.is_some_and(|c| c.is_binary),
                            column.map(|c| c.type_name.as_str()),
                        )
                    })
                    .collect();
                format!("INSERT INTO {table} ({cols}) VALUES ({});", vals.join(", "))
            })
            .collect()
    }

    /// Whether the structure editor can change tables on this engine.
    pub fn supports_design(&self) -> bool {
        use DatabaseKind::*;
        matches!(self.kind, Postgres | Mysql | Sqlite | Libsql | Duckdb)
    }

    /// The statements that write a set of staged changes, in order: deletes, updates, inserts.
    pub fn statements(
        &self,
        changes: &ChangeSet,
        table: &TableRef,
        columns: &[ResultColumn],
        primary_key: &[String],
    ) -> DbResult<Vec<String>> {
        let family = self.family();
        if matches!(family, Family::Mongo | Family::Redis) {
            // MongoText.statements / RedisText.statements arrive in wave 2, thread "Documents and keys", which
            // replaces this arm.
            return Err(DatabaseError::new(format!(
                "Saving edits to {} isn't in the Windows version yet.",
                self.kind.short_title()
            )));
        }
        let pk_indexes: Vec<usize> =
            primary_key.iter().filter_map(|key| columns.iter().position(|c| &c.name == key)).collect();
        let needs_key = !changes.updates.is_empty() || !changes.deletes.is_empty();
        if needs_key && (primary_key.is_empty() || pk_indexes.len() != primary_key.len()) {
            return Err(DatabaseError::new(
                "This table has no primary key in the result, so rows can't be changed safely.",
            ));
        }
        // Swift trusts these indexes; here a row or edit that doesn't fit the result is refused instead.
        let column = |i: usize| {
            columns.get(i).ok_or_else(|| DatabaseError::new("An edit points at a column that isn't in the result."))
        };
        let value =
            |c: &ResultColumn, v: &Option<String>| self.literal_typed(v.as_deref(), c.is_binary, Some(&c.type_name));
        let where_key = |original: &[Option<String>]| -> DbResult<String> {
            let mut parts = Vec::with_capacity(pk_indexes.len());
            for &i in &pk_indexes {
                let c = &columns[i];
                let col = self.quote(&c.name);
                let Some(v) = original.get(i) else {
                    return Err(DatabaseError::new("A changed row is missing its key, so nothing was saved."));
                };
                parts.push(match v {
                    None => format!("{col} IS NULL"),
                    Some(_) => format!("{col} = {}", value(c, v)),
                });
            }
            Ok(parts.join(" AND "))
        };
        let t = self.qualified(table);
        let mut sql = Vec::new();
        for row in &changes.deletes {
            let Some(original) = changes.originals.get(row) else { continue };
            let key = where_key(original)?;
            // ClickHouse changes rows through mutations; mutations_sync waits for them.
            sql.push(if family == Family::Clickhouse {
                format!("ALTER TABLE {t} DELETE WHERE {key} SETTINGS mutations_sync = 2")
            } else {
                format!("DELETE FROM {t} WHERE {key}")
            });
        }
        for (row, edits) in &changes.updates {
            if changes.deletes.contains(row) || edits.is_empty() {
                continue;
            }
            let Some(original) = changes.originals.get(row) else { continue };
            let mut sets = Vec::with_capacity(edits.len());
            for (&i, v) in edits {
                let c = column(i)?;
                sets.push(format!("{} = {}", self.quote(&c.name), value(c, v)));
            }
            let (sets, key) = (sets.join(", "), where_key(original)?);
            sql.push(if family == Family::Clickhouse {
                format!("ALTER TABLE {t} UPDATE {sets} WHERE {key} SETTINGS mutations_sync = 2")
            } else {
                format!("UPDATE {t} SET {sets} WHERE {key}")
            });
        }
        for insert in &changes.inserts {
            if insert.values.is_empty() {
                sql.push(if self.kind == DatabaseKind::Mysql {
                    format!("INSERT INTO {t} () VALUES ()")
                } else {
                    format!("INSERT INTO {t} DEFAULT VALUES")
                });
            } else {
                let (mut cols, mut vals) = (Vec::new(), Vec::new());
                for (&i, v) in &insert.values {
                    let c = column(i)?;
                    cols.push(self.quote(&c.name));
                    vals.push(value(c, v));
                }
                sql.push(format!("INSERT INTO {t} ({}) VALUES ({})", cols.join(", "), vals.join(", ")));
            }
        }
        Ok(sql)
    }
}

/// Mongo and Redis write their own text (`MongoText`, `RedisText`), which arrives in wave 2, thread "Documents and
/// keys". Until then no connection of either kind can open (the connector refuses them), so nothing reaches here;
/// that thread replaces every call to this with the real one.
fn documents_and_keys_pending(kind: DatabaseKind) -> ! {
    unimplemented!("{} text arrives with wave 2 (Documents and keys)", kind.short_title())
}

/// `ConnectionConfig.isControl`: Unicode general category Cc, or a line or paragraph separator.
pub(crate) fn is_control(c: char) -> bool {
    c.is_control() || c == '\u{2028}' || c == '\u{2029}'
}

/// Swift's `.whitespaces` set (Zs and tab, no line breaks) trimmed from both ends.
pub(crate) fn trim_spaces(s: &str) -> &str {
    s.trim_matches(|c: char| {
        matches!(c, '\t' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}')
    })
}

/// Whether Swift's `Double(String)` reads the text: the whole text, no spaces, as decimal (`-1.5e3`, `.5`, `5.`),
/// hex with a lower-case `0x` (`0x1.8p1`), `inf`/`infinity`, or `nan`/`snan` with an optional `(payload)`.
pub(crate) fn parses_as_double(s: &str) -> bool {
    let s = s.strip_prefix(['+', '-']).unwrap_or(s);
    let lower = s.to_ascii_lowercase();
    if lower == "inf" || lower == "infinity" {
        return true;
    }
    let nan = ["nan", "snan"].iter().find(|p| lower.starts_with(*p));
    if let Some(rest) = nan.map(|p| &s[p.len()..]) {
        let payload = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')'));
        // The payload is a C integer: empty, 0x and hex digits, 0 and octal digits, or decimal.
        let integer = |p: &str| match p.strip_prefix("0x") {
            Some(hex) => hex.bytes().all(|b| b.is_ascii_hexdigit()),
            None if p.starts_with('0') => p.bytes().all(|b| (b'0'..=b'7').contains(&b)),
            None => p.bytes().all(|b| b.is_ascii_digit()),
        };
        return rest.is_empty() || payload.is_some_and(integer);
    }
    let (digits, exponent_mark, is_digit): (&str, [char; 2], fn(&u8) -> bool) = match s.strip_prefix("0x") {
        Some(hex) => (hex, ['p', 'P'], u8::is_ascii_hexdigit),
        None => (s, ['e', 'E'], u8::is_ascii_digit),
    };
    let (mantissa, exponent) = match digits.find(exponent_mark) {
        Some(i) => (&digits[..i], Some(&digits[i + 1..])),
        None => (digits, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let exponent_ok = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit())
    });
    !(whole.is_empty() && fraction.is_empty())
        && whole.as_bytes().iter().all(is_digit)
        && fraction.as_bytes().iter().all(is_digit)
        && exponent_ok
}

/// What Foundation's `UUID(uuidString:)` reads: 8-4-4-4-12 hex digits.
fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter()
            .enumerate()
            .all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { *c == b'-' } else { c.is_ascii_hexdigit() })
}

pub(crate) fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// One condition in the filter bar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Filter {
    pub id: u64,
    pub enabled: bool,
    pub column: String,
    pub op: FilterOp,
    pub value: String,
}

impl Filter {
    pub const ANY_COLUMN: &'static str = "\u{1}any";

    pub fn new(column: impl Into<String>, op: FilterOp, value: impl Into<String>) -> Self {
        Self { id: next_id(), enabled: true, column: column.into(), op, value: value.into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterOp {
    Equals,
    NotEquals,
    Less,
    Greater,
    LessOrEqual,
    GreaterOrEqual,
    Contains,
    NotContains,
    StartsWith,
    EndsWith,
    In,
    IsNull,
    IsNotNull,
    Sql,
}

impl FilterOp {
    pub const ALL: [FilterOp; 14] = [
        Self::Equals,
        Self::NotEquals,
        Self::Less,
        Self::Greater,
        Self::LessOrEqual,
        Self::GreaterOrEqual,
        Self::Contains,
        Self::NotContains,
        Self::StartsWith,
        Self::EndsWith,
        Self::In,
        Self::IsNull,
        Self::IsNotNull,
        Self::Sql,
    ];

    /// What the filter bar shows (the Swift raw value).
    pub fn title(self) -> &'static str {
        match self {
            Self::Equals => "=",
            Self::NotEquals => "≠",
            Self::Less => "<",
            Self::Greater => ">",
            Self::LessOrEqual => "≤",
            Self::GreaterOrEqual => "≥",
            Self::Contains => "contains",
            Self::NotContains => "doesn't contain",
            Self::StartsWith => "starts with",
            Self::EndsWith => "ends with",
            Self::In => "in list",
            Self::IsNull => "is NULL",
            Self::IsNotNull => "is not NULL",
            Self::Sql => "SQL",
        }
    }

    pub fn takes_value(self) -> bool {
        !matches!(self, Self::IsNull | Self::IsNotNull)
    }
}

/// A new row waiting to be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Insert {
    pub id: u64,
    /// Column index → value. Columns left out get their default.
    pub values: BTreeMap<usize, Option<String>>,
}

impl Insert {
    pub fn new(values: BTreeMap<usize, Option<String>>) -> Self {
        Self { id: next_id(), values }
    }
}

/// Edits waiting to be written. Rows are indexes into the page that was loaded; `originals` keeps each touched
/// row as it came from the server, so the WHERE clause finds it by its primary key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeSet {
    pub updates: BTreeMap<usize, BTreeMap<usize, Option<String>>>,
    pub deletes: BTreeSet<usize>,
    pub inserts: Vec<Insert>,
    pub originals: BTreeMap<usize, Vec<Option<String>>>,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.updates.is_empty() && self.deletes.is_empty() && self.inserts.is_empty()
    }

    pub fn count(&self) -> usize {
        self.updates.values().map(BTreeMap::len).sum::<usize>() + self.deletes.len() + self.inserts.len()
    }

    pub fn set(&mut self, row: usize, column: usize, value: Option<String>, original: &[Option<String>]) {
        let original = self.originals.entry(row).or_insert_with(|| original.to_vec());
        if original.get(column) == Some(&value) {
            if let Some(edits) = self.updates.get_mut(&row) {
                edits.remove(&column);
                if edits.is_empty() {
                    self.updates.remove(&row);
                }
            }
        } else {
            self.updates.entry(row).or_default().insert(column, value);
        }
    }

    pub fn delete(&mut self, row: usize, original: &[Option<String>]) {
        self.originals.entry(row).or_insert_with(|| original.to_vec());
        self.deletes.insert(row);
    }

    pub fn undelete(&mut self, row: usize) {
        self.deletes.remove(&row);
    }

    /// The staged value of a cell: `None` when the cell isn't changed, `Some(None)` when it's set to NULL.
    pub fn value(&self, row: usize, column: usize) -> Option<&Option<String>> {
        self.updates.get(&row).and_then(|edits| edits.get(&column))
    }
}
