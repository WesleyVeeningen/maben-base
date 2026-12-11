//! Connection.swift: a saved connection. This file holds the settings and how they're stored; reading URLs,
//! near/far hosts and the other checks are translated in wave 1 (Core-A).
//!
//! The JSON is the Mac app's, field for field, so a connections file or the synced list moves between the two:
//! ids in capitals, dates in ISO 8601 without fractions of a second, and fields this version doesn't know kept
//! as they were.

use std::collections::BTreeMap;

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::model::DatabaseKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tls {
    /// Plain connection.
    Off,
    /// TLS if the server offers it, without checking the certificate. Falls back to a plain connection only for
    /// this computer and private networks. Engines reached over HTTPS check the certificate.
    #[default]
    Prefer,
    /// TLS required, certificate not checked (self-signed servers).
    Require,
    /// TLS required and the certificate must be valid for the host.
    Verify,
}

impl Tls {
    pub const ALL: [Tls; 4] = [Self::Off, Self::Prefer, Self::Require, Self::Verify];

    pub fn title(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Prefer => "Prefer",
            Self::Require => "Require",
            Self::Verify => "Verify",
        }
    }
}

/// The colour tag that says what you're connected to. Production asks before writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Environment {
    #[default]
    Local,
    Development,
    Staging,
    Production,
}

impl Environment {
    pub const ALL: [Environment; 4] = [Self::Local, Self::Development, Self::Staging, Self::Production];

    pub fn title(self) -> &'static str {
        match self {
            Self::Local => "Local",
            Self::Development => "Development",
            Self::Staging => "Staging",
            Self::Production => "Production",
        }
    }
}

/// How careful the app is with this connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SafeMode {
    /// Runs everything right away.
    #[default]
    Off,
    /// Asks before anything that changes data or structure.
    ConfirmWrites,
    /// Asks before every query, reads included.
    ConfirmAll,
    /// Asks for Windows Hello (Touch ID on the Mac) before anything that changes data or structure.
    Authenticate,
    /// Never writes.
    ReadOnly,
}

impl SafeMode {
    pub const ALL: [SafeMode; 5] =
        [Self::Off, Self::ConfirmWrites, Self::ConfirmAll, Self::Authenticate, Self::ReadOnly];

    pub fn title(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::ConfirmWrites => "Ask before writes",
            Self::ConfirmAll => "Ask before every query",
            Self::Authenticate => "Windows Hello before writes",
            Self::ReadOnly => "Read-only",
        }
    }
}

/// A saved connection. The password lives in Credential Manager, not here.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionConfig {
    #[serde(serialize_with = "mac_uuid")]
    pub id: Uuid,
    pub name: String,
    pub group: String,
    pub kind: DatabaseKind,
    pub environment: Environment,
    pub host: String,
    /// Kept as wide as the Mac's `Int`, so a file with a port out of range still loads; connecting refuses it.
    pub port: i64,
    pub user: String,
    pub database: String,
    pub tls: Tls,
    /// SQLite and DuckDB: the database file. BigQuery and Snowflake: the key file.
    pub file_path: String,
    pub safe_mode: SafeMode,
    /// Optional CA certificate (PEM or DER) the server's certificate must chain to, for TLS Verify.
    pub ca_file: String,
    /// Optional client certificate and key as a .p12 file (its password is in Credential Manager).
    pub client_cert_file: String,
    pub ssh_enabled: bool,
    pub ssh_host: String,
    pub ssh_port: i64,
    pub ssh_user: String,
    /// Optional private key; without it, ssh uses your agent and ~/.ssh/config.
    pub ssh_key_path: String,
    /// Sign in to the SSH server with a password (kept in Credential Manager) instead of a key.
    pub ssh_use_password: bool,
    /// The last time this connection was changed, for syncing between computers.
    #[serde(serialize_with = "mac_date")]
    pub modified: DateTime<Utc>,
    /// Engine-specific settings: warehouse and role (Snowflake), endpoint (BigQuery emulator), authSource and
    /// replicaSet (MongoDB), srv (mongodb+srv), strict (SQL Server).
    pub options: BTreeMap<String, String>,
    /// Where sqlplus or duckdb is, when it isn't in one of the usual places. This names a program the app runs,
    /// so it is set only in the editor on this computer and kept in this computer's own `tools.json`: it is
    /// never read from a URL, a connections file or the synced list, and never written to them.
    #[serde(skip)]
    pub local_tool_path: String,
    /// Fields written by a newer version of either app, kept so saving here doesn't lose them.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            group: String::new(),
            kind: DatabaseKind::Postgres,
            environment: Environment::Local,
            host: "127.0.0.1".into(),
            port: 5432,
            user: String::new(),
            database: String::new(),
            tls: Tls::Prefer,
            file_path: String::new(),
            safe_mode: SafeMode::Off,
            ca_file: String::new(),
            client_cert_file: String::new(),
            ssh_enabled: false,
            ssh_host: String::new(),
            ssh_port: 22,
            ssh_user: String::new(),
            ssh_key_path: String::new(),
            ssh_use_password: false,
            modified: DateTime::UNIX_EPOCH,
            options: BTreeMap::new(),
            local_tool_path: String::new(),
            extra: serde_json::Map::new(),
        }
    }
}

impl ConnectionConfig {
    pub fn read_only(&self) -> bool {
        self.safe_mode == SafeMode::ReadOnly
    }

    pub fn set_read_only(&mut self, on: bool) {
        self.safe_mode = if on {
            SafeMode::ReadOnly
        } else if self.safe_mode == SafeMode::ReadOnly {
            SafeMode::Off
        } else {
            self.safe_mode
        };
    }
}

fn mac_uuid<S: Serializer>(id: &Uuid, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(id.as_hyphenated().encode_upper(&mut Uuid::encode_buffer()))
}

fn mac_date<S: Serializer>(date: &DateTime<Utc>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&date.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// What a file may hold. Every field is optional: missing fields keep their defaults, so connections saved by an
/// older version still load.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    id: Option<Uuid>,
    name: Option<String>,
    group: Option<String>,
    kind: Option<DatabaseKind>,
    environment: Option<Environment>,
    host: Option<String>,
    port: Option<i64>,
    user: Option<String>,
    database: Option<String>,
    tls: Option<Tls>,
    file_path: Option<String>,
    safe_mode: Option<SafeMode>,
    /// Before safe modes there was a read-only switch.
    read_only: Option<bool>,
    ca_file: Option<String>,
    client_cert_file: Option<String>,
    ssh_enabled: Option<bool>,
    ssh_host: Option<String>,
    ssh_port: Option<i64>,
    ssh_user: Option<String>,
    ssh_key_path: Option<String>,
    ssh_use_password: Option<bool>,
    modified: Option<DateTime<Utc>>,
    options: Option<BTreeMap<String, String>>,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl<'de> Deserialize<'de> for ConnectionConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = Stored::deserialize(deserializer)?;
        let d = ConnectionConfig::default();
        let environment = s.environment.unwrap_or(d.environment);
        let safe_mode = s.safe_mode.unwrap_or(
            // Before safe modes: a read-only switch, and production always asked before writes.
            if s.read_only == Some(true) {
                SafeMode::ReadOnly
            } else if environment == Environment::Production {
                SafeMode::ConfirmWrites
            } else {
                SafeMode::Off
            },
        );
        let mut options = s.options.unwrap_or_default();
        // Older versions kept the tool's path here, where a file from someone else could set it.
        options.remove("tool");
        Ok(Self {
            id: s.id.unwrap_or(d.id),
            name: s.name.unwrap_or_default(),
            group: s.group.unwrap_or_default(),
            kind: s.kind.unwrap_or(d.kind),
            environment,
            host: s.host.unwrap_or(d.host),
            port: s.port.unwrap_or(d.port),
            user: s.user.unwrap_or_default(),
            database: s.database.unwrap_or_default(),
            tls: s.tls.unwrap_or(d.tls),
            file_path: s.file_path.unwrap_or_default(),
            safe_mode,
            ca_file: s.ca_file.unwrap_or_default(),
            client_cert_file: s.client_cert_file.unwrap_or_default(),
            ssh_enabled: s.ssh_enabled.unwrap_or_default(),
            ssh_host: s.ssh_host.unwrap_or_default(),
            ssh_port: s.ssh_port.unwrap_or(d.ssh_port),
            ssh_user: s.ssh_user.unwrap_or_default(),
            ssh_key_path: s.ssh_key_path.unwrap_or_default(),
            ssh_use_password: s.ssh_use_password.unwrap_or_default(),
            modified: s.modified.unwrap_or(d.modified),
            options,
            local_tool_path: String::new(),
            extra: s.extra,
        })
    }
}
