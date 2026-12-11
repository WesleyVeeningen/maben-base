//! Connections files move between the Mac app and this one, so they read and write the same JSON.

use base_core::{ConnectionConfig, DatabaseKind, Environment, SafeMode, Tls};

fn load(json: &str) -> Vec<ConnectionConfig> {
    serde_json::from_str(json).unwrap()
}

#[test]
fn loads_a_connections_file_written_by_the_mac() {
    let list = load(include_str!("fixtures/mac-connections.json"));
    assert_eq!(list.len(), 2);
    let acme = &list[0];
    assert_eq!(acme.id.to_string().to_uppercase(), "6F9619FF-8B86-D011-B42D-00C04FC964FF");
    assert_eq!(acme.name, "Acme production");
    assert_eq!(acme.group, "Clients/Acme");
    assert_eq!(acme.kind, DatabaseKind::Postgres);
    assert_eq!(acme.environment, Environment::Production);
    assert_eq!(acme.tls, Tls::Verify);
    assert_eq!(acme.safe_mode, SafeMode::ConfirmWrites);
    assert!(acme.ssh_enabled);
    assert_eq!(acme.ssh_key_path, "~/.ssh/id_ed25519");
    assert_eq!(acme.modified.to_rfc3339(), "2026-11-02T09:30:00+00:00");
    assert!(list[1].read_only());
    assert_eq!(list[1].options.get("authSource").map(String::as_str), Some("admin"));

    let saved = serde_json::to_string_pretty(&list).unwrap();
    // The Mac reads ids in capitals and dates without fractions of a second.
    assert!(saved.contains("\"id\": \"6F9619FF-8B86-D011-B42D-00C04FC964FF\""));
    assert!(saved.contains("\"modified\": \"2026-11-02T09:30:00Z\""));
    assert!(saved.contains("\"safeMode\": \"confirmWrites\""));
    // A field from a newer Mac version comes back out unchanged.
    assert!(saved.contains("\"futureThing\": 1"));
    assert_eq!(load(&saved), list);
}

#[test]
fn old_saved_connections_still_load() {
    let list =
        load(r#"[{"id":"6F9619FF-8B86-D011-B42D-00C04FC964FF","name":"Old","kind":"mysql","host":"db","port":3307}]"#);
    let c = &list[0];
    assert_eq!(c.name, "Old");
    assert_eq!(c.kind, DatabaseKind::Mysql);
    assert_eq!(c.port, 3307);
    assert_eq!(c.tls, Tls::Prefer);
    assert!(!c.ssh_enabled);
    let again: ConnectionConfig = serde_json::from_str(&serde_json::to_string(c).unwrap()).unwrap();
    assert_eq!(&again, c);
}

#[test]
fn legacy_read_only_and_production_become_safe_modes() {
    let list = load(r#"[{"name":"A","readOnly":true},{"name":"B","environment":"production"},{"name":"C"}]"#);
    let modes: Vec<SafeMode> = list.iter().map(|c| c.safe_mode).collect();
    assert_eq!(modes, [SafeMode::ReadOnly, SafeMode::ConfirmWrites, SafeMode::Off]);
    // The old switch isn't written back once it has become a safe mode.
    assert!(!serde_json::to_string(&list[0]).unwrap().contains("\"readOnly\":"));
}

#[test]
fn a_tool_path_from_a_file_is_dropped() {
    // Older versions kept the tool's path in the options, where a file from someone else could set it.
    let list = load(r#"[{"name":"D","kind":"duckdb","options":{"tool":"C:\\evil.exe","x":"1"}}]"#);
    assert_eq!(list[0].options.get("tool"), None);
    assert_eq!(list[0].options.get("x").map(String::as_str), Some("1"));
    assert_eq!(list[0].local_tool_path, "");
}

#[test]
fn a_new_connection_has_the_swift_defaults() {
    let c = ConnectionConfig::default();
    assert_eq!(c.kind, DatabaseKind::Postgres);
    assert_eq!(c.host, "127.0.0.1");
    assert_eq!(c.port, 5432);
    assert_eq!(c.tls, Tls::Prefer);
    assert_eq!(c.ssh_port, 22);
    assert_eq!(c.modified.timestamp(), 0);
    assert_ne!(c.id, ConnectionConfig::default().id);
}
