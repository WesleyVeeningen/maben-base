//! Model.swift: the engines, results, errors and schema objects every driver speaks in.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The database engines Maben Base speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseKind {
    Postgres,
    Mysql,
    Sqlite,
    Sqlserver,
    Oracle,
    Clickhouse,
    Duckdb,
    Libsql,
    D1,
    Snowflake,
    Bigquery,
    Cassandra,
    Mongodb,
    Redis,
}

/// How an engine's SQL (or commands) look: quoting, literals, paging.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Postgres,
    Mysql,
    Sqlite,
    Tsql,
    Oracle,
    Clickhouse,
    Duckdb,
    Snowflake,
    Bigquery,
    Cql,
    Mongo,
    Redis,
}

impl DatabaseKind {
    /// Every engine, in the order the app lists them.
    pub const ALL: [DatabaseKind; 14] = [
        Self::Postgres,
        Self::Mysql,
        Self::Sqlite,
        Self::Sqlserver,
        Self::Oracle,
        Self::Clickhouse,
        Self::Duckdb,
        Self::Libsql,
        Self::D1,
        Self::Snowflake,
        Self::Bigquery,
        Self::Cassandra,
        Self::Mongodb,
        Self::Redis,
    ];

    pub fn family(self) -> Family {
        match self {
            Self::Postgres => Family::Postgres,
            Self::Mysql => Family::Mysql,
            Self::Sqlite | Self::Libsql | Self::D1 => Family::Sqlite,
            Self::Sqlserver => Family::Tsql,
            Self::Oracle => Family::Oracle,
            Self::Clickhouse => Family::Clickhouse,
            Self::Duckdb => Family::Duckdb,
            Self::Snowflake => Family::Snowflake,
            Self::Bigquery => Family::Bigquery,
            Self::Cassandra => Family::Cql,
            Self::Mongodb => Family::Mongo,
            Self::Redis => Family::Redis,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Postgres => "PostgreSQL",
            Self::Mysql => "MySQL / MariaDB",
            Self::Sqlite => "SQLite",
            Self::Sqlserver => "SQL Server",
            Self::Oracle => "Oracle",
            Self::Clickhouse => "ClickHouse",
            Self::Duckdb => "DuckDB",
            Self::Libsql => "libSQL / Turso",
            Self::D1 => "Cloudflare D1",
            Self::Snowflake => "Snowflake",
            Self::Bigquery => "BigQuery",
            Self::Cassandra => "Cassandra / ScyllaDB",
            Self::Mongodb => "MongoDB",
            Self::Redis => "Redis / Valkey",
        }
    }

    pub fn short_title(self) -> &'static str {
        match self {
            Self::Postgres => "Postgres",
            Self::Mysql => "MySQL",
            Self::Sqlite => "SQLite",
            Self::Sqlserver => "SQL Server",
            Self::Oracle => "Oracle",
            Self::Clickhouse => "ClickHouse",
            Self::Duckdb => "DuckDB",
            Self::Libsql => "libSQL",
            Self::D1 => "D1",
            Self::Snowflake => "Snowflake",
            Self::Bigquery => "BigQuery",
            Self::Cassandra => "Cassandra",
            Self::Mongodb => "MongoDB",
            Self::Redis => "Redis",
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Postgres => 5432,
            Self::Mysql => 3306,
            Self::Sqlserver => 1433,
            Self::Oracle => 1521,
            Self::Clickhouse => 8123,
            Self::Libsql => 8080,
            Self::Cassandra => 9042,
            Self::Mongodb => 27017,
            Self::Redis => 6379,
            Self::Sqlite | Self::Duckdb | Self::D1 | Self::Snowflake | Self::Bigquery => 0,
        }
    }

    /// URL schemes that fill in a connection of this kind.
    pub fn schemes(self) -> &'static [&'static str] {
        match self {
            Self::Postgres => &["postgres", "postgresql"],
            Self::Mysql => &["mysql", "mariadb"],
            Self::Sqlite => &["sqlite", "file"],
            Self::Sqlserver => &["sqlserver", "mssql"],
            Self::Oracle => &["oracle"],
            Self::Clickhouse => &["clickhouse", "clickhouses"],
            Self::Duckdb => &["duckdb"],
            Self::Libsql => &["libsql", "turso"],
            Self::D1 => &["d1"],
            Self::Snowflake => &["snowflake"],
            Self::Bigquery => &["bigquery"],
            Self::Cassandra => &["cassandra", "cql", "scylla"],
            Self::Mongodb => &["mongodb", "mongodb+srv"],
            Self::Redis => &["redis", "rediss", "valkey"],
        }
    }

    /// Postgres-style schemas inside a database.
    pub fn has_schemas(self) -> bool {
        matches!(self, Self::Postgres | Self::Sqlserver | Self::Duckdb | Self::Snowflake)
    }

    /// A file on this computer rather than a server.
    pub fn is_file(self) -> bool {
        matches!(self, Self::Sqlite | Self::Duckdb)
    }

    /// Reached over HTTPS with a token; no host/port/TLS settings and no SSH tunnel.
    pub fn is_cloud_api(self) -> bool {
        matches!(self, Self::D1 | Self::Snowflake | Self::Bigquery)
    }

    pub fn supports_ssh(self) -> bool {
        !self.is_file() && !self.is_cloud_api()
    }

    /// Reached over HTTP or HTTPS, where the certificate is checked unless you chose TLS Require.
    pub fn uses_http(self) -> bool {
        matches!(self, Self::Clickhouse | Self::Libsql)
    }

    /// TLS from the first byte: there's no asking the server first, so TLS Prefer can't fall back to plain.
    pub fn starts_with_tls(self) -> bool {
        matches!(self, Self::Redis | Self::Mongodb | Self::Cassandra)
    }

    /// Edits, filters and structure use SQL.
    pub fn is_sql(self) -> bool {
        !matches!(self, Self::Mongodb | Self::Redis)
    }

    /// The engine's own command-line tool, which these drivers run (Oracle: sqlplus; DuckDB: duckdb).
    pub fn tool(self) -> Option<&'static str> {
        match self {
            Self::Oracle => Some("sqlplus"),
            Self::Duckdb => Some("duckdb"),
            _ => None,
        }
    }
}

/// One column of a result.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ResultColumn {
    pub name: String,
    pub type_name: String,
    /// Binary data: shown as 0x… hex, written back as a hex literal.
    pub is_binary: bool,
}

impl ResultColumn {
    pub fn new(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self { name: name.into(), type_name: type_name.into(), is_binary: false }
    }

    pub fn binary(name: impl Into<String>, type_name: impl Into<String>) -> Self {
        Self { is_binary: true, ..Self::new(name, type_name) }
    }
}

/// What one statement returned. Values are text as the server sends them; `None` is NULL.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QueryResult {
    pub columns: Vec<ResultColumn>,
    pub rows: Vec<Vec<Option<String>>>,
    /// Rows changed by INSERT/UPDATE/DELETE, when the server says.
    pub affected_rows: Option<u64>,
    /// The server's tag or message, like "UPDATE 3".
    pub message: Option<String>,
    /// True when more rows came back than the row limit and the rest were dropped.
    pub truncated: bool,
}

impl QueryResult {
    pub fn has_rows(&self) -> bool {
        !self.columns.is_empty()
    }

    /// Makes every row as wide as the columns: short rows get NULLs, long ones lose the extra values.
    /// The grid reads rows by column, so a result that isn't a rectangle must never leave a driver.
    pub fn square_up(&mut self) {
        let width = self.columns.len();
        if width == 0 {
            return;
        }
        for row in &mut self.rows {
            row.resize(width, None);
        }
    }
}

/// One row of an answer to a query the app wrote itself. A column the server left out reads as NULL, so
/// an answer with fewer columns than the query asked for can't stop the app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row(pub Vec<Option<String>>);

impl Row {
    pub fn get(&self, i: usize) -> Option<&str> {
        self.0.get(i).and_then(|v| v.as_deref())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DatabaseError {
    pub message: String,
    pub detail: Option<String>,
    /// The SQLSTATE or error code, when the server sends one.
    pub code: Option<String>,
    /// Results of the statements that ran before the one that failed (MySQL and SQLite keep those).
    pub completed: Vec<QueryResult>,
}

pub type DbResult<T> = Result<T, DatabaseError>;

impl DatabaseError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), ..Default::default() }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    /// The server (or something answering in its place) sent bytes that don't follow its protocol.
    pub fn malformed_reply(detail: Option<String>) -> Self {
        Self { detail, ..Self::new("The server sent a reply this app doesn't understand.") }
    }
}

impl fmt::Display for DatabaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parts: Vec<&str> = [Some(self.message.as_str()), self.detail.as_deref()]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect();
        f.write_str(&parts.join("\n"))
    }
}

impl std::error::Error for DatabaseError {}

/// What kind of object a sidebar entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ObjectKind {
    Table,
    View,
    MaterializedView,
    ForeignTable,
    Function,
}

impl ObjectKind {
    pub const ALL: [ObjectKind; 5] =
        [Self::Table, Self::View, Self::MaterializedView, Self::ForeignTable, Self::Function];

    pub fn title(self) -> &'static str {
        match self {
            Self::Table => "Tables",
            Self::View => "Views",
            Self::MaterializedView => "Materialized views",
            Self::ForeignTable => "Foreign tables",
            Self::Function => "Functions",
        }
    }

    /// The Swift raw value, used in ids and saved folders.
    pub fn raw(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::View => "view",
            Self::MaterializedView => "materializedView",
            Self::ForeignTable => "foreignTable",
            Self::Function => "function",
        }
    }

    /// Can be opened as rows.
    pub fn is_relation(self) -> bool {
        self != Self::Function
    }
}

/// A table, view or function in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DbObject {
    pub schema: Option<String>,
    pub name: String,
    pub kind: ObjectKind,
}

impl DbObject {
    pub fn new(schema: Option<String>, name: impl Into<String>, kind: ObjectKind) -> Self {
        Self { schema, name: name.into(), kind }
    }

    pub fn id(&self) -> String {
        format!("{}\u{1}{}\u{1}{}", self.schema.as_deref().unwrap_or(""), self.name, self.kind.raw())
    }

    pub fn table(&self) -> TableRef {
        TableRef { schema: self.schema.clone(), name: self.name.clone() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct TableRef {
    pub schema: Option<String>,
    pub name: String,
}

impl TableRef {
    pub fn new(schema: Option<String>, name: impl Into<String>) -> Self {
        Self { schema, name: name.into() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ColumnInfo {
    pub name: String,
    pub type_: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub is_primary_key: bool,
    pub comment: Option<String>,
    pub extra: Option<String>,
    /// The allowed values, for enum types and CHECK (col IN (…)) constraints.
    pub enum_values: Option<Vec<String>>,
}

impl ColumnInfo {
    /// What kind of editor suits the column.
    pub fn editor_kind(&self) -> EditorKind {
        EditorKind::for_type(&self.type_, self.enum_values.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    pub primary: bool,
    pub definition: Option<String>,
    /// Postgres: the index belongs to a constraint (UNIQUE), so it's dropped through the constraint.
    pub is_constraint: bool,
}

/// A foreign key: `columns` of this table point at `ref_columns` of `ref_table`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ForeignKeyInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub ref_schema: Option<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_update: String,
    pub on_delete: String,
}

impl ForeignKeyInfo {
    pub const ACTIONS: [&'static str; 5] = ["NO ACTION", "RESTRICT", "CASCADE", "SET NULL", "SET DEFAULT"];

    pub fn id(&self) -> String {
        format!("{}{}", self.name, self.columns.join(","))
    }

    pub fn target(&self) -> TableRef {
        TableRef { schema: self.ref_schema.clone(), name: self.ref_table.clone() }
    }
}

/// The editor a value gets in the row details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorKind {
    Text,
    Json,
    Date,
    DateTime,
    Time,
    Boolean,
    Number,
    Binary,
    Choice(Vec<String>),
}

impl EditorKind {
    pub fn for_type(raw_type: &str, enum_values: Option<&[String]>) -> Self {
        if let Some(values) = enum_values.filter(|v| !v.is_empty()) {
            return Self::Choice(values.to_vec());
        }
        let t = raw_type.to_lowercase();
        const NUMBERS: [&str; 17] = [
            "int",
            "integer",
            "int2",
            "int4",
            "int8",
            "smallint",
            "bigint",
            "mediumint",
            "tinyint",
            "numeric",
            "decimal",
            "real",
            "double",
            "float",
            "float4",
            "float8",
            "money",
        ];
        let is_number = NUMBERS
            .iter()
            .chain(["double precision"].iter())
            .any(|n| t == *n || t.starts_with(&format!("{n}(")) || t.starts_with(&format!("{n} ")));
        if t.starts_with("json") {
            Self::Json
        } else if t == "date" {
            Self::Date
        } else if t.starts_with("timestamp") || t.starts_with("datetime") {
            Self::DateTime
        } else if t.starts_with("time") {
            Self::Time
        } else if t.starts_with("bool") || t == "tinyint(1)" {
            Self::Boolean
        } else if t.contains("blob") || t.contains("binary") || t == "bytea" {
            Self::Binary
        } else if is_number {
            Self::Number
        } else {
            Self::Text
        }
    }
}
