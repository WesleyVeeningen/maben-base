//! `Connector` from Connection.swift: opens a connection with the right driver. Each engine's arm is replaced by
//! the thread that translates it (wave 2); one arm per engine keeps those changes apart.

use crate::connection::ConnectionConfig;
use crate::driver::Driver;
use crate::model::{DatabaseError, DatabaseKind, DbResult};

/// The secrets a connection needs, read from Credential Manager by the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Secrets {
    pub password: Option<String>,
    pub certificate_password: Option<String>,
}

fn not_yet(kind: DatabaseKind) -> DbResult<Box<dyn Driver>> {
    Err(DatabaseError::new(format!("{} isn't in the Windows version yet.", kind.title())))
}

/// Opens a connection. SSH tunnels are set up by the caller and passed as `host`/`port`; `database` picks another
/// database than the saved one.
pub fn open(
    config: &ConnectionConfig,
    secrets: &Secrets,
    host: Option<&str>,
    port: Option<u16>,
    database: Option<&str>,
) -> DbResult<Box<dyn Driver>> {
    let _ = (secrets, host, port, database);
    if !config.is_well_formed() {
        return Err(DatabaseError::new("This connection's settings have characters that can't be used.").with_detail(
            "A field holds a line break or another control character. Type the settings again in the connection's editor.",
        ));
    }
    match config.kind {
        DatabaseKind::Sqlite => not_yet(config.kind),
        DatabaseKind::Postgres => not_yet(config.kind),
        DatabaseKind::Mysql => not_yet(config.kind),
        DatabaseKind::Redis => not_yet(config.kind),
        DatabaseKind::Mongodb => not_yet(config.kind),
        DatabaseKind::Clickhouse => not_yet(config.kind),
        DatabaseKind::Libsql => not_yet(config.kind),
        DatabaseKind::Duckdb => not_yet(config.kind),
        DatabaseKind::Oracle => not_yet(config.kind),
        DatabaseKind::Sqlserver => not_yet(config.kind),
        DatabaseKind::Cassandra => not_yet(config.kind),
        DatabaseKind::Bigquery => not_yet(config.kind),
        DatabaseKind::Snowflake => not_yet(config.kind),
        DatabaseKind::D1 => not_yet(config.kind),
    }
}
