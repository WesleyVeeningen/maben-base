//! Dump comments and the engines' own backup tools. Ported from FileSafetyTests, plus where the tools are found on
//! Windows.

use std::path::{Path, PathBuf};

use base_core::formats::{BackupTarget, BackupTool, Dump, Zip};
use base_core::{DatabaseKind, Tls};

fn target(kind: DatabaseKind, database: &str) -> BackupTarget {
    BackupTarget {
        kind,
        host: "h".into(),
        port: 1,
        user: "u".into(),
        password: "p".into(),
        database: database.into(),
        tls: Tls::Off,
        server_version: String::new(),
    }
}

#[test]
fn backup_tools_get_the_database_as_a_name_only() {
    let pg =
        BackupTool::pg_dump_arguments("h", 5432, "u", "host=evil.example.com user=postgres", "/tmp/out.dump", false);
    assert!(pg.contains(&"--dbname=dbname='host=evil.example.com user=postgres'".to_string()), "{pg:?}");
    assert!(pg.iter().all(|a| a.starts_with("--")), "every argument is an option with its value attached: {pg:?}");
    assert!(BackupTool::pg_dump_arguments("h", 1, "u", "postgres://evil/x", "f", true)
        .contains(&"--dbname=dbname='postgres://evil/x'".to_string()));
    assert_eq!(BackupTool::pg_database("o'br\\ien"), r"--dbname=dbname='o\'br\\ien'");
    assert!(BackupTool::psql_arguments("h", 1, "u", "d", "f").contains(&"--dbname=dbname='d'".to_string()));
    let restore = BackupTool::pg_restore_arguments("h", 1, "u", "d", "-f");
    assert_eq!(restore[restore.len() - 2..], ["--", "-f"], "a file can't be read as an option");

    let dump = BackupTool::mysql_dump_arguments("h", 3306, "u", "shop", "/tmp/out.sql", Tls::Off);
    assert_eq!(dump[dump.len() - 2..], ["--", "shop"], "the database comes last, after --");
    let mysql = BackupTool::mysql_arguments("h", 3306, "u", "shop", Tls::Verify);
    assert_eq!(mysql[mysql.len() - 2..], ["--", "shop"]);

    assert!(BackupTool::check_names("shop", "app", "db.example.com").is_ok());
    assert!(BackupTool::check_names("--result-file=/tmp/x", "app", "h").is_err());
    assert!(BackupTool::check_names("shop", "-u", "h").is_err());
    assert!(BackupTool::check_names("shop", "app", "-h").is_err());
    assert!(BackupTool::check_names("sh\nop", "app", "h").is_err());
    for kind in [DatabaseKind::Postgres, DatabaseKind::Mysql] {
        let error = BackupTool::backup(&target(kind, "-x"), "/tmp/f", true).err().unwrap();
        assert!(
            error.message.contains("can't be given to the backup tool"),
            "{kind:?}: refused for its name, before any tool is looked for"
        );
    }
    let error = BackupTool::backup(&target(DatabaseKind::Redis, "0"), "/tmp/f", true).err().unwrap();
    assert!(error.message.contains("Export Database"));
}

#[test]
fn dump_comments_stay_comments() {
    assert_eq!(Dump::comment("shop\nDROP TABLE users;"), "shop DROP TABLE users;");
    assert_eq!(Dump::comment("a\r\nb\u{2028}c\u{85}d"), "a  b c d");
    assert_eq!(Dump::comment("plain name"), "plain name");
}

fn make(dir: &Path, parts: &[&str]) -> PathBuf {
    let path = parts.iter().fold(dir.to_path_buf(), |p, part| p.join(part));
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn backup_tool_looks_in_windows_install_folders() {
    let root = tempfile::tempdir().unwrap();
    let program_files = make(root.path(), &["Program Files"]);
    let on_path = make(root.path(), &["tools"]);
    let pg9 = make(&program_files, &["PostgreSQL", "9.6", "bin"]);
    let pg16 = make(&program_files, &["PostgreSQL", "16", "bin"]);
    let pg17 = make(&program_files, &["PostgreSQL", "17", "bin"]);
    let mysql = make(&program_files, &["MySQL", "MySQL Server 8.4", "bin"]);
    let maria = make(&program_files, &["MariaDB 11.4", "bin"]);
    let path_var = std::env::join_paths([&on_path]).unwrap();

    let paths = BackupTool::search_paths_in(std::slice::from_ref(&program_files), Some(&path_var));
    // What you put on PATH first, then the newest installed version first.
    let position = |p: &Path| paths.iter().position(|x| x == p).unwrap_or_else(|| panic!("{p:?} in {paths:?}"));
    assert_eq!(position(&on_path), 0);
    assert!(position(&pg17) < position(&pg16) && position(&pg16) < position(&pg9));
    position(&mysql);
    position(&maria);

    // A folder with spaces in its name is one path, and the tool in it is found.
    let tool = pg16.join(if cfg!(windows) { "pg_dump.exe" } else { "pg_dump" });
    std::fs::write(&tool, "").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(BackupTool::find_in(&paths, "pg_dump"), Some(tool));
    assert_eq!(BackupTool::find_in(&paths, "mysqldump"), None);
}

#[test]
fn a_missing_tool_says_how_to_get_it_on_windows() {
    let error = BackupTool::missing("pg_dump", "Install PostgreSQL from postgresql.org.");
    assert_eq!(error.message, "pg_dump isn't installed on this computer.");
    assert!(!format!("{error}").contains("brew"));
    assert!(BackupTool::hint("FATAL: password authentication failed for user").unwrap().contains("refused"));
}

#[test]
fn the_zip_writer_checks_its_sums() {
    // The CRC-32 of "123456789" is the standard check value.
    assert_eq!(Zip::crc32(b"123456789"), 0xCBF4_3926);
    let archive = Zip::archive(&[("a.txt".into(), b"hello hello hello hello".to_vec()), ("empty".into(), Vec::new())]);
    assert_eq!(&archive[..4], &[0x50, 0x4b, 0x03, 0x04]);
}
