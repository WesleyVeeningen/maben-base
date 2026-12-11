//! Formats.swift: the ZIP writer the Excel export uses, comments in a SQL dump, and the engines' own backup tools.
//! The Markdown and Excel exports are in `export.rs`, with the rest of `Export`.
//!
//! `Dump::sql` (writing a whole database as SQL) needs `Dialect::qualified` and `Dialect::insert_statements`, which
//! Core-B translates; it is added when the two are merged.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::write::DeflateEncoder;
use flate2::Compression;

use crate::connection::{has_control, is_control, Tls};
use crate::folders::natural_cmp;
use crate::model::{DatabaseError, DatabaseKind, DbResult};

/// A ZIP file writer: deflate, with stored as the fallback.
pub struct Zip;

impl Zip {
    pub fn archive(files: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in files {
            let name = name.as_bytes();
            let crc = Self::crc32(data);
            let compressed = Self::deflate(data);
            let method: u16 = if compressed.is_some() { 8 } else { 0 };
            let body = compressed.as_deref().unwrap_or(data);
            let offset = out.len() as u32;
            // Local header: version 20, UTF-8 names, no time (the date field's lowest valid value).
            le32(&mut out, 0x0403_4b50);
            for v in [20, 0x0800, method, 0, 0x21] {
                le16(&mut out, v);
            }
            for v in [crc, body.len() as u32, data.len() as u32] {
                le32(&mut out, v);
            }
            le16(&mut out, name.len() as u16);
            le16(&mut out, 0);
            out.extend_from_slice(name);
            out.extend_from_slice(body);
            le32(&mut central, 0x0201_4b50);
            for v in [20, 20, 0x0800, method, 0, 0x21] {
                le16(&mut central, v);
            }
            for v in [crc, body.len() as u32, data.len() as u32] {
                le32(&mut central, v);
            }
            for v in [name.len() as u16, 0, 0, 0, 0] {
                le16(&mut central, v);
            }
            le32(&mut central, 0);
            le32(&mut central, offset);
            central.extend_from_slice(name);
        }
        let central_offset = out.len() as u32;
        out.extend_from_slice(&central);
        le32(&mut out, 0x0605_4b50);
        for v in [0, 0, files.len() as u16, files.len() as u16] {
            le16(&mut out, v);
        }
        le32(&mut out, central.len() as u32);
        le32(&mut out, central_offset);
        le16(&mut out, 0);
        out
    }

    /// Raw deflate, or None when it doesn't make the data smaller.
    fn deflate(data: &[u8]) -> Option<Vec<u8>> {
        if data.is_empty() {
            return None;
        }
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).ok()?;
        let compressed = encoder.finish().ok()?;
        (compressed.len() < data.len()).then_some(compressed)
    }

    pub fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc = CRC_TABLE[((crc ^ b as u32) & 0xFF) as usize] ^ (crc >> 8);
        }
        crc ^ 0xFFFF_FFFF
    }
}

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

fn le16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn le32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

// MARK: - Whole-database SQL dump

pub struct Dump;

impl Dump {
    /// Text for a `--` comment. The database's name, its version and table names come from the server; a line break
    /// in one would end the comment and put the rest in the file as SQL, to run on restore.
    pub fn comment(text: &str) -> String {
        text.chars().map(|c| if is_control(c) { ' ' } else { c }).collect()
    }
}

// MARK: - Backup tools

/// What a backup or restore connects to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupTarget {
    pub kind: DatabaseKind,
    pub host: String,
    pub port: i64,
    pub user: String,
    pub password: String,
    pub database: String,
    pub tls: Tls,
    /// The server's own version text: MariaDB gets MariaDB's tools.
    pub server_version: String,
}

/// A tool to run. Every argument is passed on its own, never through a shell, so a path with spaces stays whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub executable: PathBuf,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    /// Read the file into the tool's input (mysql restores).
    pub input_file: Option<String>,
    /// Write the tool's output to the file (mysqldump).
    pub output_file: Option<String>,
}

/// The engines' own dump and restore tools (pg_dump, mysqldump, …), found on this computer.
pub struct BackupTool;

impl BackupTool {
    /// Where the tools are looked for, in order.
    pub fn search_paths() -> Vec<PathBuf> {
        if cfg!(windows) {
            let mut roots: Vec<PathBuf> = Vec::new();
            for name in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
                if let Some(root) = std::env::var_os(name).map(PathBuf::from) {
                    if !roots.contains(&root) {
                        roots.push(root);
                    }
                }
            }
            Self::search_paths_in(&roots, std::env::var_os("PATH").as_deref())
        } else {
            Self::mac_search_paths()
        }
    }

    /// On Windows: what is on PATH first (a tool put there was chosen), then the installers' own folders, the newest
    /// version first: `PostgreSQL\<n>\bin`, pgAdmin's, `MySQL\MySQL Server <n>\bin` and `MariaDB <n>\bin`.
    pub fn search_paths_in(program_files: &[PathBuf], path_var: Option<&OsStr>) -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = path_var.map(|p| std::env::split_paths(p).collect()).unwrap_or_default();
        // The folders in `dir` whose names start with `prefix`, newest version first.
        let versions = |dir: &Path, prefix: &str| -> Vec<PathBuf> {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .map(|entries| {
                    entries
                        .filter_map(|e| e.ok())
                        .filter(|e| e.path().is_dir())
                        .filter_map(|e| e.file_name().into_string().ok())
                        .filter(|n| n.starts_with(prefix))
                        .collect()
                })
                .unwrap_or_default();
            names.sort_by(|a, b| natural_cmp(b, a));
            names.into_iter().map(|n| dir.join(n).join("bin")).collect()
        };
        for root in program_files {
            paths.extend(versions(&root.join("PostgreSQL"), ""));
            paths.push(root.join("pgAdmin 4").join("runtime"));
            paths.extend(versions(&root.join("MySQL"), "MySQL Server "));
            paths.extend(versions(root, "MariaDB "));
        }
        let mut seen = Vec::new();
        paths.retain(|p| {
            !p.as_os_str().is_empty() && !seen.contains(p) && {
                seen.push(p.clone());
                true
            }
        });
        paths
    }

    /// Homebrew's folders, for development on the Mac.
    fn mac_search_paths() -> Vec<PathBuf> {
        let mut paths: Vec<PathBuf> = [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/opt/homebrew/opt/libpq/bin",
            "/usr/local/opt/libpq/bin",
            "/opt/homebrew/opt/mysql-client/bin",
            "/usr/local/opt/mysql-client/bin",
            "/Applications/Postgres.app/Contents/Versions/latest/bin",
            "/usr/bin",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        // Versioned Homebrew formulas, newest first.
        for prefix in ["/opt/homebrew/opt", "/usr/local/opt"] {
            let mut names: Vec<String> = std::fs::read_dir(prefix)
                .map(|entries| entries.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect())
                .unwrap_or_default();
            names.retain(|n| n.starts_with("postgresql@") || n.starts_with("mysql@") || n.starts_with("mariadb"));
            names.sort_by(|a, b| natural_cmp(b, a));
            for name in names {
                paths.insert(0, Path::new(prefix).join(name).join("bin"));
            }
        }
        paths
    }

    pub fn find(name: &str) -> Option<PathBuf> {
        Self::find_in(&Self::search_paths(), name)
    }

    /// The first of `paths` with the program in it (`name.exe` on Windows).
    pub fn find_in(paths: &[PathBuf], name: &str) -> Option<PathBuf> {
        let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
        paths.iter().map(|p| p.join(&file)).find(|p| is_executable(p))
    }

    /// The database as the Postgres tools take it. On its own, a name with an = sign or one that starts with
    /// postgres:// is read as a whole connection string (another host, another user). Inside dbname='…' it is only
    /// ever a database name.
    pub fn pg_database(name: &str) -> String {
        format!("--dbname=dbname='{}'", name.replace('\\', "\\\\").replace('\'', "\\'"))
    }

    /// A name that starts with a hyphen would be read as an option by some tool down the line; no database, user or
    /// host needs one.
    pub fn check_names(database: &str, user: &str, host: &str) -> DbResult<()> {
        for (what, value) in [("database", database), ("user", user), ("host", host)] {
            if value.starts_with('-') || has_control(value) {
                let shown: String = value.chars().take(40).collect();
                return Err(DatabaseError::new(format!("The {what} name {shown} can't be given to the backup tool."))
                    .with_detail("Names that start with a hyphen, or hold a line break, aren't passed on."));
            }
        }
        Ok(())
    }

    pub fn pg_dump_arguments(
        host: &str,
        port: i64,
        user: &str,
        database: &str,
        file: &str,
        plain_sql: bool,
    ) -> Vec<String> {
        vec![
            format!("--host={host}"),
            format!("--port={port}"),
            format!("--username={user}"),
            Self::pg_database(database),
            "--no-password".into(),
            format!("--format={}", if plain_sql { "p" } else { "c" }),
            format!("--file={file}"),
        ]
    }

    pub fn psql_arguments(host: &str, port: i64, user: &str, database: &str, file: &str) -> Vec<String> {
        vec![
            format!("--host={host}"),
            format!("--port={port}"),
            format!("--username={user}"),
            Self::pg_database(database),
            "--no-password".into(),
            "--set=ON_ERROR_STOP=1".into(),
            "--quiet".into(),
            format!("--file={file}"),
        ]
    }

    pub fn pg_restore_arguments(host: &str, port: i64, user: &str, database: &str, file: &str) -> Vec<String> {
        vec![
            format!("--host={host}"),
            format!("--port={port}"),
            format!("--username={user}"),
            Self::pg_database(database),
            "--no-password".into(),
            "--no-owner".into(),
            "--exit-on-error".into(),
            "--".into(),
            file.into(),
        ]
    }

    /// The database comes last, after --, so it can only be read as a name.
    pub fn mysql_dump_arguments(
        host: &str,
        port: i64,
        user: &str,
        database: &str,
        file: &str,
        tls: Tls,
    ) -> Vec<String> {
        let mut args: Vec<String> = vec![
            format!("--host={host}"),
            format!("--port={port}"),
            format!("--user={user}"),
            "--protocol=TCP".into(),
            "--single-transaction".into(),
            "--routines".into(),
            "--triggers".into(),
            "--events".into(),
            "--hex-blob".into(),
            "--default-character-set=utf8mb4".into(),
            format!("--result-file={file}"),
        ];
        args.extend(Self::mysql_tls(tls));
        args.extend(["--".into(), database.into()]);
        args
    }

    pub fn mysql_arguments(host: &str, port: i64, user: &str, database: &str, tls: Tls) -> Vec<String> {
        let mut args: Vec<String> = vec![
            format!("--host={host}"),
            format!("--port={port}"),
            format!("--user={user}"),
            "--protocol=TCP".into(),
            "--default-character-set=utf8mb4".into(),
        ];
        args.extend(Self::mysql_tls(tls));
        args.extend(["--".into(), database.into()]);
        args
    }

    fn is_maria(target: &BackupTarget) -> bool {
        target.server_version.to_lowercase().contains("mariadb")
    }

    /// A backup command. Postgres writes its own compressed format (.dump) or plain SQL (.sql); MySQL writes SQL.
    pub fn backup(target: &BackupTarget, file: &str, plain_sql: bool) -> DbResult<Command> {
        let t = target;
        match t.kind {
            DatabaseKind::Postgres => {
                Self::check_names(&t.database, &t.user, &t.host)?;
                let exe = Self::find("pg_dump").ok_or_else(|| Self::missing("pg_dump", INSTALL_POSTGRES))?;
                Ok(Command {
                    executable: exe,
                    arguments: Self::pg_dump_arguments(&t.host, t.port, &t.user, &t.database, file, plain_sql),
                    environment: Self::pg_environment(&t.password, t.tls),
                    input_file: None,
                    output_file: None,
                })
            }
            DatabaseKind::Mysql => {
                Self::check_names(&t.database, &t.user, &t.host)?;
                // MySQL 9's tools can't sign in to MariaDB (no mysql_native_password), so MariaDB gets its own.
                let maria = Self::is_maria(t);
                let exe = if maria {
                    Self::find("mariadb-dump").or_else(|| Self::find("mysqldump"))
                } else {
                    Self::find("mysqldump").or_else(|| Self::find("mariadb-dump"))
                };
                let exe =
                    exe.ok_or_else(|| Self::missing("mysqldump", if maria { INSTALL_MARIADB } else { INSTALL_MYSQL }))?;
                Ok(Command {
                    executable: exe,
                    arguments: Self::mysql_dump_arguments(&t.host, t.port, &t.user, &t.database, file, t.tls),
                    environment: BTreeMap::from([("MYSQL_PWD".into(), t.password.clone())]),
                    input_file: None,
                    output_file: None,
                })
            }
            kind => Err(DatabaseError::new(format!(
                "Backups for {} are made with its own tools, or with Export Database.",
                kind.title()
            ))),
        }
    }

    pub fn restore(target: &BackupTarget, file: &str) -> DbResult<Command> {
        let t = target;
        match t.kind {
            DatabaseKind::Postgres => {
                Self::check_names(&t.database, &t.user, &t.host)?;
                let (tool, arguments) = if Self::is_plain_sql(file)? {
                    ("psql", Self::psql_arguments(&t.host, t.port, &t.user, &t.database, file))
                } else {
                    ("pg_restore", Self::pg_restore_arguments(&t.host, t.port, &t.user, &t.database, file))
                };
                let exe = Self::find(tool).ok_or_else(|| Self::missing(tool, INSTALL_POSTGRES))?;
                Ok(Command {
                    executable: exe,
                    arguments,
                    environment: Self::pg_environment(&t.password, t.tls),
                    input_file: None,
                    output_file: None,
                })
            }
            DatabaseKind::Mysql => {
                Self::check_names(&t.database, &t.user, &t.host)?;
                let maria = Self::is_maria(t);
                let exe = if maria {
                    Self::find("mariadb").or_else(|| Self::find("mysql"))
                } else {
                    Self::find("mysql").or_else(|| Self::find("mariadb"))
                };
                let exe =
                    exe.ok_or_else(|| Self::missing("mysql", if maria { INSTALL_MARIADB } else { INSTALL_MYSQL }))?;
                Ok(Command {
                    executable: exe,
                    arguments: Self::mysql_arguments(&t.host, t.port, &t.user, &t.database, t.tls),
                    environment: BTreeMap::from([("MYSQL_PWD".into(), t.password.clone())]),
                    input_file: Some(file.into()),
                    output_file: None,
                })
            }
            kind => Err(DatabaseError::new(format!(
                "Restores for {} run with its own tools, or with Import SQL File.",
                kind.title()
            ))),
        }
    }

    /// A plain-language hint for well-known tool errors.
    pub fn hint(output: &str) -> Option<&'static str> {
        if output.contains("mysql_native_password") {
            return Some("This MySQL client can't sign in to this server (MySQL 9 dropped the older sign-in method that MariaDB uses). Install MariaDB's tools from mariadb.org, or use Export database (SQL) instead.");
        }
        if output.contains("server version mismatch") {
            return Some(
                "pg_dump must be at least as new as the server. Install a newer PostgreSQL from postgresql.org.",
            );
        }
        if output.contains("password authentication failed") || output.contains("Access denied") {
            return Some("The server refused the user name or password.");
        }
        None
    }

    fn is_plain_sql(file: &str) -> DbResult<bool> {
        let mut head = Vec::new();
        std::fs::File::open(file)
            .and_then(|f| f.take(5).read_to_end(&mut head))
            .map_err(|e| DatabaseError::new("The backup file couldn't be read.").with_detail(e.to_string()))?;
        Ok(head != b"PGDMP")
    }

    fn pg_environment(password: &str, tls: Tls) -> BTreeMap<String, String> {
        let mode = match tls {
            Tls::Off => "disable",
            Tls::Prefer => "prefer",
            Tls::Require => "require",
            Tls::Verify => "verify-full",
        };
        BTreeMap::from([
            ("PGPASSWORD".into(), password.into()),
            ("PGSSLMODE".into(), mode.into()),
            ("PGAPPNAME".into(), "Maben Base".into()),
        ])
    }

    fn mysql_tls(tls: Tls) -> Vec<String> {
        match tls {
            Tls::Off => vec!["--ssl-mode=DISABLED".into()],
            Tls::Prefer => vec![],
            Tls::Require => vec!["--ssl-mode=REQUIRED".into()],
            Tls::Verify => vec!["--ssl-mode=VERIFY_IDENTITY".into()],
        }
    }

    /// The tool isn't there. `install` says where to get it.
    pub fn missing(tool: &str, install: &str) -> DatabaseError {
        DatabaseError::new(format!("{tool} isn't installed on this computer."))
            .with_detail(format!("{install}\nOr use Export database (SQL) instead, which needs nothing extra."))
    }
}

const INSTALL_POSTGRES: &str = "Install PostgreSQL from postgresql.org, with its command line tools.";
const INSTALL_MYSQL: &str = "Install MySQL from dev.mysql.com, or MariaDB from mariadb.org.";
const INSTALL_MARIADB: &str = "Install MariaDB from mariadb.org.";

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
