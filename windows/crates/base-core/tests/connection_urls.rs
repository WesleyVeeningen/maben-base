//! Reading connection URLs, which hosts count as near, and the checks every field goes through. Ported from
//! ConnectionTests and SecurityTests (TLSPolicyTests, ConnectionSafetyTests).

use base_core::connection::{HostScope, PlainText};
use base_core::paths::PathField;
use base_core::{connector, ConnectionConfig, DatabaseKind, Secrets, Tls};

fn parsed(url: &str) -> ConnectionConfig {
    let mut c = ConnectionConfig::default();
    assert!(c.apply_url(url).0, "{url}");
    c
}

#[test]
fn parses_urls() {
    let mut c = ConnectionConfig::default();
    let (ok, password) = c.apply_url("postgresql://me:p%40ss@db.example.com:6543/shop?sslmode=verify-full");
    assert!(ok);
    assert_eq!(password.as_deref(), Some("p@ss"));
    assert_eq!(c.kind, DatabaseKind::Postgres);
    assert_eq!(c.host, "db.example.com");
    assert_eq!(c.port, 6543);
    assert_eq!(c.user, "me");
    assert_eq!(c.database, "shop");
    assert_eq!(c.tls, Tls::Verify);

    let mut m = ConnectionConfig::default();
    assert!(m.apply_url("mysql://root@localhost/app").0);
    assert_eq!(m.kind, DatabaseKind::Mysql);
    assert_eq!(m.port, 3306);
    assert!(!ConnectionConfig::default().apply_url("http://x").0);
}

#[test]
fn a_percent_sign_in_a_password_survives() {
    // Decoded once: %25 is a percent sign, and the password isn't lost on the way.
    let mut c = ConnectionConfig::default();
    assert_eq!(c.apply_url("postgres://u:100%25@db.example.com/x").1.as_deref(), Some("100%"));
}

#[test]
fn a_windows_path_in_a_url_keeps_its_drive() {
    let c = parsed("sqlite:///C:/Users/Jan%20de%20Vries/shop.sqlite");
    assert_eq!(c.kind, DatabaseKind::Sqlite);
    assert_eq!(c.file_path, "C:/Users/Jan de Vries/shop.sqlite");
    assert_eq!(c.name, "shop");
    assert_eq!(c.tls, Tls::Off);
    assert_eq!(parsed("duckdb:///tmp/x.duckdb").file_path, "/tmp/x.duckdb");
}

#[test]
fn a_url_with_ports_out_of_range_or_not_numbers_is_refused() {
    for url in ["postgres://u@h:0/x", "postgres://u@h:65536/x", "postgres://u@h:abc/x", "no scheme here", ""] {
        assert!(!ConnectionConfig::default().apply_url(url).0, "{url}");
    }
}

#[test]
fn mongodb_replica_sets_keep_every_host() {
    let c = parsed("mongodb://u:p@a.example.com:27017,b.example.com:27018/shop?replicaSet=rs0&authSource=admin");
    assert_eq!(c.host, "a.example.com:27017,b.example.com:27018");
    assert_eq!(c.database, "shop");
    assert_eq!(c.options.get("replicaSet").map(String::as_str), Some("rs0"));
    assert_eq!(c.options.get("authSource").map(String::as_str), Some("admin"));
    let srv = parsed("mongodb+srv://u:p@cluster0.example.mongodb.net/shop");
    assert_eq!(srv.options.get("srv").map(String::as_str), Some("1"));
}

#[test]
fn near_and_far_hosts() {
    for host in [
        "localhost",
        "LOCALHOST",
        "127.0.0.1",
        "127.9.9.9",
        "::1",
        "[::1]",
        "mac.local",
        "10.1.2.3",
        "172.16.0.1",
        "172.31.255.255",
        "192.168.1.5",
        "169.254.10.10",
        "fe80::1%en0",
        "fd12:3456::1",
        "::ffff:192.168.1.1",
        "/tmp/.s.PGSQL.5432",
        "",
        "http://127.0.0.1:8080",
        "127.0.0.1:27017,localhost:27018",
    ] {
        assert!(HostScope::is_local(host), "{host}");
    }
    for host in [
        "db.example.com",
        "8.8.8.8",
        "172.32.0.1",
        "192.169.1.1",
        "2001:db8::1",
        "localhost.example.com",
        "example.local.com",
        "https://db.turso.io",
        "127.0.0.1:27017,db.example.com:27017",
        "::ffff:8.8.8.8",
    ] {
        assert!(!HostScope::is_local(host), "{host}");
    }
    assert!(HostScope::is_address("[::1]"));
    assert!(!HostScope::is_address("db.example.com"));
}

#[test]
fn new_connections_verify_servers_out_on_the_internet() {
    use DatabaseKind::*;
    assert_eq!(ConnectionConfig::default_tls(Postgres, "db.example.com"), Tls::Verify);
    assert_eq!(ConnectionConfig::default_tls(Redis, "cache.example.com"), Tls::Verify);
    assert_eq!(ConnectionConfig::default_tls(Clickhouse, "ch.example.com"), Tls::Verify);
    assert_eq!(ConnectionConfig::default_tls(Postgres, "127.0.0.1"), Tls::Prefer);
    assert_eq!(ConnectionConfig::default_tls(Mysql, "192.168.1.20"), Tls::Prefer);
    // No asking the server first: nearby these are plain.
    assert_eq!(ConnectionConfig::default_tls(Redis, "localhost"), Tls::Off);
    assert_eq!(ConnectionConfig::default_tls(Libsql, "127.0.0.1"), Tls::Off);
    assert_eq!(ConnectionConfig::default_tls(Sqlite, "db.example.com"), Tls::Off);
}

#[test]
fn a_saved_connection_keeps_its_mode() {
    let json = r#"[{"name":"Old","kind":"postgres","host":"db.example.com","tls":"prefer"},{"name":"Older","kind":"mysql","host":"db.example.com"}]"#;
    let list: Vec<ConnectionConfig> = serde_json::from_str(json).unwrap();
    assert_eq!(list.iter().map(|c| c.tls).collect::<Vec<_>>(), [Tls::Prefer, Tls::Prefer]);
}

#[test]
fn urls_that_mean_tls_mean_a_checked_certificate() {
    assert_eq!(parsed("rediss://:pw@cache.example.com:6380/0").tls, Tls::Verify);
    assert_eq!(parsed("mongodb+srv://u:p@cluster0.example.mongodb.net/shop").tls, Tls::Verify);
    assert_eq!(parsed("turso://db-org.turso.io").tls, Tls::Verify);
    assert_eq!(parsed("libsql://db-org.turso.io").tls, Tls::Verify);
    assert_eq!(parsed("libsql://db-org.turso.io").port, 443);
    assert_eq!(parsed("clickhouses://u:p@ch.example.com/default").tls, Tls::Verify);
    assert_eq!(parsed("postgres://u:p@db.example.com/x?sslmode=verify-full").tls, Tls::Verify);
    assert_eq!(parsed("postgres://u:p@db.example.com/x?sslmode=verify-ca").tls, Tls::Verify);
    assert_eq!(parsed("mongodb://u:p@db.example.com/x?tls=true").tls, Tls::Verify);
    assert_eq!(parsed("sqlserver://sa:p@db.example.com/master?encrypt=true").tls, Tls::Verify);
    // Said in so many words: encrypted, certificate not checked.
    assert_eq!(parsed("postgres://u:p@db.example.com/x?sslmode=require").tls, Tls::Require);
    assert_eq!(parsed("mysql://u:p@db.example.com/x?ssl-mode=REQUIRED").tls, Tls::Require);
    assert_eq!(parsed("mongodb://u:p@db.example.com/x?tls=true&tlsInsecure=true").tls, Tls::Require);
    assert_eq!(
        parsed("sqlserver://sa:p@db.example.com/master?encrypt=true&trustServerCertificate=true").tls,
        Tls::Require
    );
    assert_eq!(parsed("postgres://u:p@db.example.com/x?sslmode=disable").tls, Tls::Off);
    assert_eq!(parsed("sqlserver://sa:p@db.example.com/master?encrypt=false").tls, Tls::Off);
}

#[test]
fn a_url_that_says_nothing_about_tls_follows_the_host() {
    assert_eq!(parsed("postgres://u:p@db.example.com/x").tls, Tls::Verify);
    assert_eq!(parsed("mysql://root@localhost/app").tls, Tls::Prefer);
    assert_eq!(parsed("sqlserver://sa:p@db.example.com/master").tls, Tls::Verify);
    assert_eq!(parsed("sqlserver://sa:p@127.0.0.1:51433/master").tls, Tls::Prefer);
    assert_eq!(parsed("cassandra://db.example.com/ks").tls, Tls::Verify);
    assert_eq!(parsed("cassandra://127.0.0.1:59042/mb").tls, Tls::Off);
    // A sqld on this computer is plain HTTP on its own port.
    assert_eq!(parsed("libsql://127.0.0.1:58080").tls, Tls::Off);
    assert_eq!(parsed("libsql://127.0.0.1:58080").port, 58080);
    // These schemes are the plain ones of a pair.
    assert_eq!(parsed("redis://:pw@127.0.0.1:6379/1").tls, Tls::Off);
    assert_eq!(parsed("clickhouse://u:p@127.0.0.1:8123/default").tls, Tls::Off);
}

#[test]
fn prefer_only_goes_on_plain_nearby() {
    assert!(PlainText::may_fall_back("127.0.0.1", Tls::Prefer));
    assert!(PlainText::may_fall_back("db.local", Tls::Prefer));
    assert!(!PlainText::may_fall_back("db.example.com", Tls::Prefer));
    assert!(!PlainText::may_fall_back("127.0.0.1", Tls::Require));
    assert!(!PlainText::may_fall_back("127.0.0.1", Tls::Verify));
    let error = PlainText::no_tls("db.example.com", Tls::Prefer);
    assert!(error.message.contains("nothing was sent"));
    assert!(error.detail.unwrap().contains("set TLS to Off"), "says how to get a plain connection on purpose");
}

#[test]
fn a_readable_password_only_goes_out_encrypted_nearby_or_with_tls_off() {
    assert!(PlainText::may_send_password(true, "db.example.com", Tls::Require));
    assert!(PlainText::may_send_password(false, "localhost", Tls::Prefer));
    assert!(PlainText::may_send_password(false, "db.example.com", Tls::Off));
    assert!(!PlainText::may_send_password(false, "db.example.com", Tls::Prefer));
    assert!(!PlainText::may_send_password(false, "db.example.com", Tls::Verify));
    assert!(PlainText::password_refused("db.example.com").message.contains("isn't encrypted"));
}

#[test]
fn every_mode_says_what_it_does() {
    for kind in DatabaseKind::ALL {
        for mode in Tls::ALL {
            let help = mode.help(kind);
            assert!(help.ends_with('.') && help.chars().count() > 20, "{kind:?} {mode:?}");
        }
    }
    assert!(Tls::Prefer.help(DatabaseKind::Clickhouse).contains("checks the server's certificate"));
    assert!(Tls::Prefer.help(DatabaseKind::Postgres).contains("only on this computer or a private network"));
    assert!(Tls::Require.help(DatabaseKind::Postgres).contains("accepts any certificate"));
}

#[test]
fn a_url_never_chooses_a_program_to_run() {
    let c = parsed("oracle://u:p@db.example.com:1521/FREEPDB1?tool=/tmp/evil");
    assert_eq!(c.local_tool_path, "");
    assert_eq!(c.options.get("tool"), None);
    let d = parsed("duckdb:///tmp/x.duckdb?tool=/tmp/evil");
    assert_eq!(d.local_tool_path, "");
    assert_eq!(d.options.get("tool"), None);
}

#[test]
fn a_file_or_the_synced_list_never_chooses_a_program_to_run() {
    let json = r#"[{"id":"6F9619FF-8B86-D011-B42D-00C04FC964FF","kind":"oracle","host":"db","options":{"tool":"/tmp/evil","schema":"S"},"localToolPath":"/tmp/evil"}]"#;
    let list: Vec<ConnectionConfig> = serde_json::from_str(json).unwrap();
    assert_eq!(list[0].local_tool_path, "");
    assert_eq!(list[0].options.len(), 1);
    assert_eq!(list[0].options.get("schema").map(String::as_str), Some("S"));
    // An unknown field is kept for the Mac, but a program path never reads back as one.
    let mut mine = ConnectionConfig { kind: DatabaseKind::Oracle, ..Default::default() };
    mine.local_tool_path = "C:\\oracle\\sqlplus.exe".into();
    let written = serde_json::to_string(&mine).unwrap();
    assert!(!written.contains("sqlplus"), "the path isn't in what is exported or synced");
}

#[test]
fn control_characters_are_refused_in_every_field() {
    for url in [
        "postgres://u:p@db.example.com/x%0Ay",
        "postgres://u%0D:p@db.example.com/x",
        "oracle://u:p@db.example.com/svc%0AHOST%20id",
        "postgres://u:p@db.example.com/x?sslrootcert=a%0Ab",
        "sqlite:///tmp/a%00b.sqlite",
        "mongodb://u:p@db.example.com/x?authSource=a%E2%80%A8b",
    ] {
        let mut c = ConnectionConfig { name: "before".into(), ..Default::default() };
        assert!(!c.apply_url(url).0, "{url}");
        assert_eq!(c.name, "before", "a refused URL changes nothing");
        assert_eq!(c.host, "127.0.0.1");
    }
    let mut c = ConnectionConfig::default();
    assert!(c.is_well_formed());
    c.ssh_host = "bastion\n-oProxyCommand=id".into();
    assert!(!c.is_well_formed());
    let error = connector::open(&c, &Secrets::default(), None, None, None).err().unwrap();
    assert!(error.message.contains("characters that can't be used"));
    c.strip_control_characters();
    assert_eq!(c.ssh_host, "bastion-oProxyCommand=id");
    assert!(c.is_well_formed());
    c.options.insert("role".into(), "a\u{2028}b".into());
    assert!(!c.is_well_formed());
    c.strip_control_characters();
    assert_eq!(c.options.get("role").map(String::as_str), Some("ab"));
    c.set_path(PathField::CaFile, "C:\\certs\\ca\n.pem".into());
    assert!(!c.is_well_formed(), "this computer's paths are checked too");
}

#[test]
fn a_path_set_here_is_used_here_and_not_written() {
    let mut c = parsed("sqlite:///Users/jan/shop.sqlite");
    c.set_path(PathField::FilePath, "C:\\Users\\Jan de Vries\\shop.sqlite".into());
    assert_eq!(c.path(PathField::FilePath), "C:\\Users\\Jan de Vries\\shop.sqlite");
    assert_eq!(c.file_path, "/Users/jan/shop.sqlite", "the shared value stays what came in");
    let written = serde_json::to_string(&c).unwrap();
    assert!(written.contains("/Users/jan/shop.sqlite") && !written.contains("Vries"));
    assert_eq!(c.display_name(), "shop", "the name comes from the url");
    c.name.clear();
    assert_eq!(c.display_name(), "shop.sqlite", "and the file name from this computer's path");
    // Setting it back to the shared value leaves nothing of this computer's own.
    c.set_path(PathField::FilePath, "/Users/jan/shop.sqlite".into());
    assert_eq!(c.machine_paths().file_path, None);
}

#[test]
fn names_and_summaries_say_where_a_connection_goes() {
    let mut c = parsed("postgres://app@db.example.com:5433/shop");
    c.name.clear();
    assert_eq!(c.display_name(), "shop on db.example.com");
    c.ssh_enabled = true;
    c.ssh_host = "bastion".into();
    assert_eq!(c.summary(), "app@db.example.com:5433/shop via bastion");
}
