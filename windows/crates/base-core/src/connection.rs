//! Connection.swift: a saved connection, how it's stored, reading connection URLs, which hosts count as near, and
//! the checks every field goes through. `ConnectionTree` is in `folders.rs`, next to the tree it builds on.
//!
//! The JSON is the Mac app's, field for field, so a connections file or the synced list moves between the two:
//! ids in capitals, dates in ISO 8601 without fractions of a second, and fields this version doesn't know kept
//! as they were.

use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::model::{DatabaseError, DatabaseKind};
use crate::paths::{MachinePaths, PathField};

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
    /// This computer's own paths, from `paths.json` (see `paths.rs`). Change them with `set_path`, which keeps only
    /// the ones that differ from the shared values; never written to a connections file or the synced list.
    #[serde(skip)]
    pub machine_paths: MachinePaths,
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
            machine_paths: MachinePaths::default(),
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

pub(crate) fn mac_uuid<S: Serializer>(id: &Uuid, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(id.as_hyphenated().encode_upper(&mut Uuid::encode_buffer()))
}

pub(crate) fn mac_date<S: Serializer>(date: &DateTime<Utc>, s: S) -> Result<S::Ok, S::Error> {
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
            machine_paths: MachinePaths::default(),
        })
    }
}

impl Tls {
    /// What the mode does, in one sentence, for the connection editor.
    pub fn help(self, kind: DatabaseKind) -> &'static str {
        match self {
            Self::Off => "No encryption: the password and your data cross the network as plain text.",
            Self::Prefer if kind.uses_http() => "Encrypts, and checks the server's certificate.",
            Self::Prefer if kind.starts_with_tls() => "Encrypts, without checking the server's certificate.",
            Self::Prefer => {
                "Encrypts when the server can, without checking its certificate. Stays plain only on this computer or a private network."
            }
            Self::Require => "Always encrypts, but accepts any certificate, so nothing proves the server is yours.",
            Self::Verify => "Always encrypts, and connects only when the server's certificate is valid for its name.",
        }
    }
}

// MARK: Names

impl ConnectionConfig {
    pub fn display_name(&self) -> String {
        if !self.name.is_empty() {
            return self.name.clone();
        }
        match self.kind {
            DatabaseKind::Sqlite => {
                let file = last_path_component(self.path(PathField::FilePath));
                if file.is_empty() {
                    "SQLite".into()
                } else {
                    file.into()
                }
            }
            _ if self.database.is_empty() => self.host.clone(),
            _ => format!("{} on {}", self.database, self.host),
        }
    }

    pub fn summary(&self) -> String {
        match self.kind {
            DatabaseKind::Sqlite => abbreviating_with_tilde(self.path(PathField::FilePath)),
            _ => {
                let mut s = if self.user.is_empty() { String::new() } else { format!("{}@", self.user) };
                s += &format!("{}:{}", self.host, self.port);
                if !self.database.is_empty() {
                    s += &format!("/{}", self.database);
                }
                if self.ssh_enabled {
                    s += &format!(" via {}", self.ssh_host);
                }
                s
            }
        }
    }
}

/// The last part of a path, with `/` or `\` between the parts.
fn last_path_component(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or("")
}

/// The file name without its extension (a name that starts with a dot keeps it).
fn deleting_path_extension(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

/// The path with the home folder written as `~`, as the Mac shows it.
fn abbreviating_with_tilde(path: &str) -> String {
    let home = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
    let home = home.trim_end_matches(['/', '\\']);
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with(['/', '\\'])) => format!("~{rest}"),
        _ => path.to_string(),
    }
}

// MARK: Checks

/// Line breaks, NULs, escapes and the other control characters. No field needs one, and fields end up in command
/// lines and in tools that read their input a line at a time.
pub fn is_control(c: char) -> bool {
    c.is_control() || c == '\u{2028}' || c == '\u{2029}'
}

pub fn has_control(text: &str) -> bool {
    text.chars().any(is_control)
}

fn without_control(text: &str) -> String {
    text.chars().filter(|c| !is_control(*c)).collect()
}

impl ConnectionConfig {
    fn text_fields(&self) -> Vec<&str> {
        let mut fields = vec![
            self.name.as_str(),
            &self.group,
            &self.host,
            &self.user,
            &self.database,
            &self.file_path,
            &self.ca_file,
            &self.client_cert_file,
            &self.ssh_host,
            &self.ssh_user,
            &self.ssh_key_path,
            &self.local_tool_path,
        ];
        fields.extend(self.options.iter().flat_map(|(k, v)| [k.as_str(), v.as_str()]));
        fields.extend(PathField::ALL.iter().filter_map(|f| self.machine_paths.get(*f).map(String::as_str)));
        fields
    }

    /// False when a field holds a control character. Connections from a URL, a file or the synced list are refused
    /// when it is false, and nothing connects with one.
    pub fn is_well_formed(&self) -> bool {
        !self.text_fields().into_iter().any(has_control)
    }

    /// Takes control characters out of every field (what was pasted into the editor, or saved by an older version).
    pub fn strip_control_characters(&mut self) {
        for field in [
            &mut self.name,
            &mut self.group,
            &mut self.host,
            &mut self.user,
            &mut self.database,
            &mut self.file_path,
            &mut self.ca_file,
            &mut self.client_cert_file,
            &mut self.ssh_host,
            &mut self.ssh_user,
            &mut self.ssh_key_path,
            &mut self.local_tool_path,
        ] {
            if has_control(field) {
                *field = without_control(field);
            }
        }
        for field in PathField::ALL {
            if let Some(own) = self.machine_paths.get_mut(field) {
                *own = without_control(own);
            }
        }
        if self.options.iter().any(|(k, v)| has_control(k) || has_control(v)) {
            let mut clean = BTreeMap::new();
            for (k, v) in &self.options {
                clean.entry(without_control(k)).or_insert_with(|| without_control(v));
            }
            self.options = clean;
        }
    }

    /// The TLS mode a new connection starts with: Verify for a server out on the internet, Prefer for this computer
    /// and private networks, where certificates are rarely set up.
    pub fn default_tls(kind: DatabaseKind, host: &str) -> Tls {
        if kind.is_file() {
            return Tls::Off;
        }
        if !HostScope::is_local(host) {
            return Tls::Verify;
        }
        // Postgres, MySQL and SQL Server are asked first and go on plain when they have no TLS. The others can't be
        // asked (HTTP, or TLS from the first byte), and nearby they are nearly always plain: a local Redis,
        // ClickHouse or sqld. An https:// address is still HTTPS, checked, whatever the mode.
        if kind.uses_http() || kind.starts_with_tls() {
            Tls::Off
        } else {
            Tls::Prefer
        }
    }

    /// Fills the fields from a URL like postgres://user:pass@host:5432/db?sslmode=require. Returns whether it could,
    /// and the password if the URL has one. A URL never chooses a program to run: `tool=` is ignored.
    pub fn apply_url(&mut self, url: &str) -> (bool, Option<String>) {
        let mut filled = self.clone();
        let result = filled.fill_url(url);
        // A URL with a line break or another control character in a field is refused whole.
        if !result.0 || !filled.is_well_formed() {
            return (false, None);
        }
        *self = filled;
        result
    }

    fn fill_url(&mut self, text: &str) -> (bool, Option<String>) {
        const REFUSED: (bool, Option<String>) = (false, None);
        let mut trimmed = text.trim().to_string();
        // MongoDB lists replica set members as host1:port,host2:port, which a URL can't hold as its host.
        let mut host_list = None;
        for prefix in ["mongodb://", "mongodb+srv://"] {
            let Some(rest) = trimmed.strip_prefix(prefix) else { continue };
            let end = rest.find(['/', '?']).unwrap_or(rest.len());
            let hosts = rest[..end].rsplit('@').next().unwrap_or("");
            if hosts.char_indices().any(|(i, c)| c == ',' && i > 0 && i + 1 < hosts.len()) {
                host_list = Some(hosts.to_string());
                let start = prefix.len() + end - hosts.len();
                trimmed.replace_range(start..prefix.len() + end, "placeholder");
            }
            break;
        }
        let Some(url) = UrlParts::parse(&trimmed) else { return REFUSED };
        let scheme = url.scheme.to_lowercase();
        let Some(k) = DatabaseKind::ALL.into_iter().find(|k| k.schemes().contains(&scheme.as_str())) else {
            return REFUSED;
        };
        if url.port.is_some_and(|p| !(1..=65535).contains(&p)) {
            return REFUSED;
        }
        self.kind = k;
        let mut query: BTreeMap<String, String> = BTreeMap::new();
        for (name, value) in &url.query {
            query.entry(name.clone()).or_insert_with(|| value.clone().unwrap_or_default());
        }
        if k.is_file() {
            self.file_path = without_leading_slash_before_drive(&url.path);
            self.tls = Tls::Off;
            if self.name.is_empty() {
                self.name = deleting_path_extension(last_path_component(&self.file_path)).to_string();
            }
            return (true, None);
        }
        self.host = host_list.or(url.host.clone()).unwrap_or_else(|| "127.0.0.1".into());
        self.port = url.port.unwrap_or(k.default_port() as i64);
        self.user = url.user.clone().unwrap_or_default();
        self.database = url.path.trim_start_matches('/').to_string();
        // true/false for a yes-or-no parameter, None when the URL doesn't have it.
        let flag = |names: &[&str]| -> Option<bool> {
            names
                .iter()
                .find_map(|n| query.get(*n))
                .map(|v| ["true", "1", "yes", "on", "require", "required"].contains(&v.to_lowercase().as_str()))
        };
        let checked = |on: bool| if on { Tls::Verify } else { Tls::Off };
        // What the URL says about TLS. A scheme or parameter that means "TLS" means it the way that engine's own
        // clients do, which is with the certificate checked, unless the URL itself says otherwise.
        let mut chosen: Option<Tls> = None;
        match k {
            DatabaseKind::Redis => {
                chosen = Some(if scheme == "rediss" {
                    Tls::Verify
                } else {
                    flag(&["ssl", "tls"]).map_or(Tls::Off, checked)
                });
            }
            DatabaseKind::Clickhouse => {
                chosen = Some(checked(scheme == "clickhouses" || flag(&["secure"]) == Some(true)));
                if chosen == Some(Tls::Verify) && url.port.is_none() {
                    self.port = 8443;
                }
            }
            DatabaseKind::Mongodb => {
                if scheme == "mongodb+srv" {
                    self.options.insert("srv".into(), "1".into());
                }
                chosen = Some(flag(&["tls", "ssl"]).map_or(checked(scheme == "mongodb+srv"), checked));
                if chosen == Some(Tls::Verify) && flag(&["tlsInsecure", "tlsAllowInvalidCertificates"]) == Some(true) {
                    chosen = Some(Tls::Require);
                }
                for key in ["authSource", "replicaSet", "authMechanism"] {
                    if let Some(v) = query.get(key) {
                        self.options.insert(key.into(), v.clone());
                    }
                }
            }
            DatabaseKind::Snowflake => {
                // snowflake://user@account/database/schema?warehouse=…&role=…
                let parts: Vec<String> = self.database.split('/').filter(|p| !p.is_empty()).map(String::from).collect();
                self.database = parts.first().cloned().unwrap_or_default();
                if let Some(schema) = parts.get(1) {
                    self.options.insert("schema".into(), schema.clone());
                }
                for key in ["warehouse", "role"] {
                    if let Some(v) = query.get(key) {
                        self.options.insert(key.into(), v.clone());
                    }
                }
            }
            DatabaseKind::Bigquery => {
                // bigquery://project/dataset
                if let Some(v) = query.get("endpoint") {
                    self.options.insert("endpoint".into(), v.clone());
                }
            }
            DatabaseKind::Libsql => {
                // turso:// and libsql:// are Turso's schemes: HTTPS on 443, as its own clients use them. A sqld on
                // this computer or a private network is plain HTTP on its own port.
                chosen = flag(&["tls", "ssl"]).map(checked).or(if HostScope::is_local(&self.host) {
                    None
                } else {
                    Some(Tls::Verify)
                });
                if chosen == Some(Tls::Verify) && url.port.is_none() {
                    self.port = 443;
                }
            }
            DatabaseKind::Sqlserver => match query.get("encrypt").map(|v| v.to_lowercase()).as_deref() {
                Some("strict") => {
                    self.options.insert("strict".into(), "1".into());
                    chosen = Some(Tls::Verify);
                }
                Some("true" | "yes" | "mandatory" | "1") => {
                    chosen =
                        Some(if flag(&["trustServerCertificate"]) == Some(true) { Tls::Require } else { Tls::Verify });
                }
                Some("false" | "no" | "optional" | "0") => chosen = Some(Tls::Off),
                _ => {}
            },
            DatabaseKind::Cassandra | DatabaseKind::Oracle => chosen = flag(&["ssl"]).map(checked),
            _ => {}
        }
        if let Some(mode) = query.get("sslmode").or(query.get("ssl-mode")) {
            match mode.to_lowercase().as_str() {
                "disable" | "disabled" => chosen = Some(Tls::Off),
                "prefer" | "preferred" | "allow" => chosen = Some(Tls::Prefer),
                // As in libpq: encrypted, certificate not checked.
                "require" | "required" => chosen = Some(Tls::Require),
                "verify" | "verify-ca" | "verify-full" | "verify_identity" | "verify_ca" => chosen = Some(Tls::Verify),
                _ => {}
            }
        }
        self.tls = chosen.unwrap_or_else(|| Self::default_tls(k, &self.host));
        // libpq's names: sslrootcert is the CA file, sslcert here is a .p12 with the client key.
        if let Some(v) = query.get("sslrootcert") {
            self.ca_file = v.clone();
        }
        if let Some(v) = query.get("sslcert") {
            self.client_cert_file = v.clone();
        }
        if self.name.is_empty() {
            self.name = if self.database.is_empty() || k == DatabaseKind::Redis {
                self.host.clone()
            } else {
                self.database.clone()
            };
        }
        (true, url.password)
    }
}

/// A file URL on Windows reads as `/C:/Users/…`; the drive is where the path starts.
fn without_leading_slash_before_drive(path: &str) -> String {
    let b = path.as_bytes();
    let drive = b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':';
    if drive && (b.len() == 3 || b[3] == b'/' || b[3] == b'\\') {
        path[1..].to_string()
    } else {
        path.to_string()
    }
}

/// The parts of a URL, read the way Foundation's `URLComponents` reads them (measured on macOS): lenient about the
/// characters in it, `[::1]` keeps its brackets, and a port that isn't a number makes it no URL at all. Each part
/// is percent-decoded once. (The Swift decodes the user, password and path a second time, so a password with
/// `%25` in it is lost there.)
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UrlParts {
    pub scheme: String,
    pub user: Option<String>,
    pub password: Option<String>,
    /// None without `//`; an empty string for `sqlite:///…`.
    pub host: Option<String>,
    pub port: Option<i64>,
    pub path: String,
    /// Name and value, in order; a value is None when the item has no `=`.
    pub query: Vec<(String, Option<String>)>,
}

impl UrlParts {
    pub fn parse(text: &str) -> Option<UrlParts> {
        let colon = text.find(':')?;
        let scheme = &text[..colon];
        let mut letters = scheme.chars();
        if !letters.next()?.is_ascii_alphabetic() || !letters.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
            return None;
        }
        let mut rest = &text[colon + 1..];
        // The fragment isn't anything a connection or a release uses.
        if let Some(hash) = rest.find('#') {
            rest = &rest[..hash];
        }
        let (before_query, query) = match rest.find('?') {
            Some(q) => (&rest[..q], Some(&rest[q + 1..])),
            None => (rest, None),
        };
        let mut url = UrlParts { scheme: scheme.to_string(), ..Default::default() };
        let mut path = before_query;
        if let Some(after) = before_query.strip_prefix("//") {
            let end = after.find('/').unwrap_or(after.len());
            let authority = &after[..end];
            path = &after[end..];
            let host_and_port = match authority.rfind('@') {
                Some(at) => {
                    let info = &authority[..at];
                    let (user, password) = match info.find(':') {
                        Some(c) => (&info[..c], Some(&info[c + 1..])),
                        None => (info, None),
                    };
                    url.user = Some(percent_decode(user));
                    url.password = password.map(percent_decode);
                    &authority[at + 1..]
                }
                None => authority,
            };
            let (host, port) = if host_and_port.starts_with('[') {
                let close = host_and_port.find(']')?;
                let after_close = &host_and_port[close + 1..];
                if !after_close.is_empty() && !after_close.starts_with(':') {
                    return None;
                }
                (&host_and_port[..=close], after_close.strip_prefix(':'))
            } else {
                match host_and_port.rfind(':') {
                    Some(c) => (&host_and_port[..c], Some(&host_and_port[c + 1..])),
                    None => (host_and_port, None),
                }
            };
            url.host = Some(percent_decode(host));
            url.port = match port {
                None | Some("") => None,
                Some(digits) if digits.bytes().all(|b| b.is_ascii_digit()) => Some(digits.parse().ok()?),
                Some(_) => return None,
            };
        }
        url.path = percent_decode(path);
        for item in query.unwrap_or("").split('&').filter(|i| !i.is_empty()) {
            url.query.push(match item.find('=') {
                Some(eq) => (percent_decode(&item[..eq]), Some(percent_decode(&item[eq + 1..]))),
                None => (percent_decode(item), None),
            });
        }
        Some(url)
    }

    /// `/a/b/../c` as its parts, without the empty ones.
    pub fn path_components(&self) -> Vec<&str> {
        self.path.split('/').filter(|p| !p.is_empty()).collect()
    }
}

/// `%41` becomes `A`. A `%` without two hex digits after it stays as it is, and text that doesn't decode to UTF-8
/// is kept as it was written.
fn percent_decode(text: &str) -> String {
    if !text.contains('%') {
        return text.to_string();
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

// MARK: Near and far

/// Which hosts count as near: this computer and private networks. A plain connection there is ordinary; anywhere
/// else it puts the password on the open internet.
pub struct HostScope;

impl HostScope {
    /// The host out of a field that may hold a URL (libSQL, ClickHouse) or a bracketed IPv6 address.
    pub fn name(field: &str) -> String {
        let mut h = field.trim().to_lowercase();
        if h.contains("://") {
            if let Some(host) = UrlParts::parse(&h).and_then(|u| u.host) {
                h = host;
            }
        }
        if h.starts_with('[') {
            if let Some(close) = h.find(']') {
                h = h[1..close].to_string();
            }
        }
        if let Some(zone) = h.find('%') {
            h.truncate(zone);
        }
        h
    }

    /// An IP address rather than a name.
    pub fn is_address(host: &str) -> bool {
        Self::name(host).parse::<IpAddr>().is_ok()
    }

    fn is_local_v4(a: Ipv4Addr) -> bool {
        let b = a.octets();
        b[0] == 127
            || b[0] == 10
            || (b[0] == 172 && (16..=31).contains(&b[1]))
            || (b[0] == 192 && b[1] == 168)
            || (b[0] == 169 && b[1] == 254)
    }

    /// localhost, 127.0.0.0/8, ::1, a .local name, a private address (10/8, 172.16/12, 192.168/16, fc00::/7), a
    /// link-local address, or a Unix socket. A list of hosts (MongoDB) is local when every one is.
    pub fn is_local(field: &str) -> bool {
        let trimmed = field.trim();
        if trimmed.is_empty() || trimmed.starts_with('/') {
            return true;
        }
        if trimmed.contains(',') && !trimmed.contains("://") {
            return trimmed.split(',').filter(|p| !p.is_empty()).all(|part| {
                // host:port, but not a bare IPv6 address.
                let host = if part.matches(':').count() == 1 { &part[..part.find(':').unwrap_or(0)] } else { part };
                Self::is_local(host)
            });
        }
        let h = Self::name(trimmed);
        if h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") {
            return true;
        }
        if let Ok(v4) = h.parse::<Ipv4Addr>() {
            return Self::is_local_v4(v4);
        }
        if let Ok(v6) = h.parse::<Ipv6Addr>() {
            let b = v6.octets();
            if v6 == Ipv6Addr::LOCALHOST {
                return true;
            }
            if b[0] == 0xFE && b[1] & 0xC0 == 0x80 {
                return true; // fe80::/10
            }
            if b[0] & 0xFE == 0xFC {
                return true; // fc00::/7
            }
            if let Some(v4) = v6.to_ipv4_mapped() {
                return Self::is_local_v4(v4); // ::ffff:a.b.c.d
            }
        }
        false
    }
}

/// When the app goes on without encryption, and when it sends a password the other end can read.
pub struct PlainText;

impl PlainText {
    /// TLS Prefer may fall back to a plain connection only to this computer or a private network.
    pub fn may_fall_back(host: &str, mode: Tls) -> bool {
        mode == Tls::Prefer && HostScope::is_local(host)
    }

    pub fn no_tls(host: &str, mode: Tls) -> DatabaseError {
        if mode == Tls::Prefer {
            return DatabaseError::new(format!("The server at {host} doesn't offer TLS, so nothing was sent."))
                .with_detail("TLS Prefer only goes on without encryption on this computer or a private network. If you really want a plain connection to this server, set TLS to Off.");
        }
        DatabaseError::new("The server doesn't accept TLS connections.")
            .with_detail("If you really want a plain connection to this server, set TLS to Off.")
    }

    /// A password in a form the server (or anyone on the path) can read goes out only over TLS, to this computer or
    /// a private network, or when you chose TLS Off yourself.
    pub fn may_send_password(encrypted: bool, host: &str, mode: Tls) -> bool {
        encrypted || HostScope::is_local(host) || mode == Tls::Off
    }

    pub fn password_refused(host: &str) -> DatabaseError {
        DatabaseError::new(format!(
            "The server at {host} asks for the password as plain text, and this connection isn't encrypted."
        ))
        .with_detail("Nothing was sent. Turn on TLS for this connection, or set TLS to Off if you really want to send it unencrypted.")
    }
}
