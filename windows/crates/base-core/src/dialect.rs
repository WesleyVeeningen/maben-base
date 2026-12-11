//! Dialect.swift: how each engine's SQL looks. This file holds the shapes; the SQL building (quoting,
//! literals, pages, filters, the statements for staged edits) is translated in wave 1 (Core-B).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::{DatabaseError, DatabaseKind, DbResult, Family, ResultColumn, TableRef};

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

    /// Whether the structure editor can change tables on this engine.
    pub fn supports_design(&self) -> bool {
        use DatabaseKind::*;
        matches!(self.kind, Postgres | Mysql | Sqlite | Libsql | Duckdb)
    }

    /// The statements that write a set of staged changes, in order: deletes, updates, inserts.
    pub fn statements(
        &self,
        _changes: &ChangeSet,
        _table: &TableRef,
        _columns: &[ResultColumn],
        _primary_key: &[String],
    ) -> DbResult<Vec<String>> {
        // Translated from Dialect.swift in wave 1 (Core-B).
        Err(DatabaseError::new("Saving edits isn't built yet."))
    }
}

fn next_id() -> u64 {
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
