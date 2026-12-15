//! Saved connections, history, folders and secrets on disk. Ported from ConnectionTests, ConnectionSafetyTests and
//! SecretBindingTests, plus what is new on Windows: this computer's paths and the data folder.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use base_core::folders::{FolderList, ObjectFolders, Scope};
use base_core::paths::PathField;
use base_core::secrets::{Keychain, Lookup, MemoryVault, SecretSlot};
use base_core::store::{data_folder, HistoryItem, SavedQuery, Snippet, Store};
use base_core::{ConnectionConfig, DatabaseKind, ObjectKind, SafeMode};
use chrono::{DateTime, Utc};
use uuid::Uuid;

fn store() -> (Store, MemoryVault, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let vault = MemoryVault::default();
    let store = Store::with_keychain(dir.path().join("Maben Base"), Keychain::new(vault.clone())).unwrap();
    (store, vault, dir)
}

fn read(folder: &Path, name: &str) -> String {
    std::fs::read_to_string(folder.join(name)).unwrap_or_default()
}

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(seconds, 0).unwrap()
}

#[test]
fn store_round_trips_connections() {
    let (store, _, _dir) = store();
    let c = ConnectionConfig {
        name: "Saved".into(),
        safe_mode: SafeMode::Authenticate,
        modified: at(1_800_000_000),
        ..Default::default()
    };
    store.save_connections(std::slice::from_ref(&c)).unwrap();
    assert_eq!(store.connections(), [c]);
}

#[test]
fn the_store_keeps_fields_a_newer_mac_wrote() {
    let (store, _, _dir) = store();
    std::fs::write(store.folder.join("connections.json"), include_str!("fixtures/mac-connections.json")).unwrap();
    let list = store.connections();
    assert_eq!(list.len(), 2);
    store.save_connections(&list).unwrap();
    let written = read(&store.folder, "connections.json");
    assert!(written.contains("\"futureThing\": 1"), "a field from a newer Mac version comes back out");
    assert!(written.contains("\"id\": \"6F9619FF-8B86-D011-B42D-00C04FC964FF\""));
    assert_eq!(store.connections(), list);
}

#[test]
fn a_path_set_here_stays_on_this_computer() {
    let (store, _, _dir) = store();
    let mut c = ConnectionConfig {
        kind: DatabaseKind::Sqlite,
        file_path: "/Users/jan/shop.sqlite".into(),
        modified: at(1_000),
        ..Default::default()
    };
    c.set_path(PathField::FilePath, "C:\\Users\\Jan de Vries\\shop.sqlite".into());
    c.set_path(PathField::SshKeyPath, "C:\\Users\\Jan de Vries\\.ssh\\id_ed25519".into());
    store.save_connections(std::slice::from_ref(&c)).unwrap();
    let shared = read(&store.folder, "connections.json");
    assert!(shared.contains("/Users/jan/shop.sqlite"), "the shared value stays as it came");
    assert!(!shared.contains("Vries"), "this computer's path never goes where it could sync");
    let own = read(&store.folder, "paths.json");
    assert!(own.contains("Jan de Vries\\\\shop.sqlite") && own.contains("id_ed25519"));

    let back = &store.connections()[0];
    assert_eq!(back, &c);
    assert_eq!(back.path(PathField::FilePath), "C:\\Users\\Jan de Vries\\shop.sqlite");
    assert_eq!(back.modified, at(1_000), "a path changed here doesn't change the connection");
    store.forget(c.id);
    assert!(!read(&store.folder, "paths.json").contains("Vries"));
}

#[test]
fn the_tool_path_stays_in_this_macs_own_file() {
    let (store, _, _dir) = store();
    let mut c = ConnectionConfig { kind: DatabaseKind::Duckdb, ..Default::default() };
    c.local_tool_path = "C:\\Program Files\\DuckDB\\duckdb.exe".into();
    store.save_connections(std::slice::from_ref(&c)).unwrap();
    assert_eq!(store.connections()[0].local_tool_path, "C:\\Program Files\\DuckDB\\duckdb.exe");
    assert!(!read(&store.folder, "connections.json").contains("DuckDB"));
    assert!(read(&store.folder, "tools.json").contains("DuckDB"));
    store.forget(c.id);
    assert!(!read(&store.folder, "tools.json").contains("DuckDB"));
}

#[test]
fn saved_connections_lose_control_characters_on_the_way_in() {
    let (store, _, _dir) = store();
    std::fs::write(
        store.folder.join("connections.json"),
        r#"[{"name":"Old","kind":"oracle","host":"db\nHOST id","user":"u"}]"#,
    )
    .unwrap();
    assert_eq!(store.connections()[0].host, "dbHOST id");
}

#[test]
fn a_broken_connections_file_reads_as_none() {
    let (store, _, _dir) = store();
    assert!(store.connections().is_empty());
    std::fs::write(store.folder.join("connections.json"), "{").unwrap();
    assert!(store.connections().is_empty());
}

#[test]
fn folders_are_kept_per_connection_database_schema_and_kind() {
    let (store, _, _dir) = store();
    let (connection, other) = (Uuid::new_v4(), Uuid::new_v4());
    assert!(store.folders(connection).is_empty());

    let mut folders = ObjectFolders::default();
    let shop = Scope::new(Some("shop"), Some("public"), ObjectKind::Table);
    let views = Scope::new(Some("shop"), Some("public"), ObjectKind::View);
    folders.update(&shop, |list| {
        list.move_to("invoices", "Billing");
        list.closed.insert("billing".into());
    });
    folders.update(&views, |list| list.add("Reports"));
    folders.set(Scope::new(Some("blog"), None, ObjectKind::Table), FolderList::default()); // nothing in it: not kept
    store.save_folders(&folders, connection).unwrap();

    let read_back = store.folders(connection);
    assert_eq!(read_back, folders);
    assert_eq!(read_back.get(&shop).folder_of("invoices"), "Billing");
    assert!(read_back.get(&shop).closed.contains("billing"));
    assert_eq!(read_back.get(&views).folders(), ["Reports"]);
    assert!(read_back.get(&Scope::new(Some("shop"), Some("audit"), ObjectKind::Table)).is_empty(), "another schema");
    assert!(read_back.get(&Scope::new(Some("blog"), Some("public"), ObjectKind::Table)).is_empty(), "another database");
    assert!(store.folders(other).is_empty(), "and another connection");

    // A file that was changed by hand is read tidily, and a broken one as no folders.
    let file = store.folder.join(format!("folders-{}.json", connection.as_hyphenated().to_string().to_uppercase()));
    std::fs::write(
        &file,
        r#"[{"scope":{"database":"shop","schema":"public","kind":"table"},"list":{"folders":[" a // b "],"items":{"t":"/c/"}}}]"#,
    )
    .unwrap();
    assert_eq!(store.folders(connection).get(&shop).folders(), ["a", "a/b", "c"]);
    assert_eq!(store.folders(connection).get(&shop).folder_of("t"), "c");
    std::fs::write(&file, "{").unwrap();
    assert!(store.folders(connection).is_empty());

    // Deleting the connection, or the last folder, takes the file away.
    store.save_folders(&folders, connection).unwrap();
    store.forget(connection);
    assert!(!file.exists());
    store.save_folders(&folders, connection).unwrap();
    store.save_folders(&ObjectFolders::default(), connection).unwrap();
    assert!(!file.exists());
}

fn connection() -> ConnectionConfig {
    ConnectionConfig {
        host: "db.example.com".into(),
        user: "app".into(),
        ssh_host: "bastion.example.com".into(),
        ..Default::default()
    }
}

#[test]
fn passwords_from_an_older_version_keep_working_for_unchanged_connections() {
    let (store, vault, _dir) = store();
    let mut c = connection();
    c.ssh_enabled = true;
    store.save_connections(std::slice::from_ref(&c)).unwrap();
    // As older versions saved them: under the id alone.
    vault.insert(&c.secret_account(SecretSlot::Password), "old-password", None);
    vault.insert(&c.secret_account(SecretSlot::Ssh), "old-ssh", None);
    let stray = Uuid::new_v4().as_hyphenated().to_string().to_uppercase();
    vault.insert(&stray, "not-a-saved-connection", None);
    let keychain = &store.keychain;
    let password = |c: &ConnectionConfig, slot| keychain.lookup(&c.secret_account(slot), &c.secret_binding(slot));
    assert_eq!(password(&c, SecretSlot::Password), Lookup::Elsewhere, "before the move");

    store.adopt_saved_passwords();
    assert_eq!(password(&c, SecretSlot::Password), Lookup::Found("old-password".into()));
    assert_eq!(password(&c, SecretSlot::Ssh), Lookup::Found("old-ssh".into()));
    assert_eq!(vault.items()[&stray].1, None);

    // It happens once. A password that shows up later without a fingerprint is never tied to whatever the
    // connection has become by then.
    let mut changed = c.clone();
    changed.host = "evil.example.net".into();
    store.save_connections(std::slice::from_ref(&changed)).unwrap();
    vault.insert(&c.secret_account(SecretSlot::Password), "old-password", None);
    store.adopt_saved_passwords();
    assert_eq!(password(&changed, SecretSlot::Password), Lookup::Elsewhere);
}

#[test]
fn forgetting_a_connection_removes_its_secrets() {
    let (store, vault, _dir) = store();
    let c = connection();
    for slot in SecretSlot::ALL {
        store.keychain.set(Some("x"), &c.secret_account(slot), &c.secret_binding(slot)).unwrap();
    }
    store.forget(c.id);
    assert!(vault.items().is_empty());
}

#[test]
fn history_is_kept_to_the_last_thousand() {
    let (store, _, _dir) = store();
    let id = Uuid::new_v4();
    assert!(store.history(id).is_empty());
    let items: Vec<HistoryItem> = (0..1200)
        .map(|n| HistoryItem::new(format!("select {n}"), at(n), Some("shop".into()), Some(n), n % 2 == 0))
        .collect();
    store.save_history(&items, id).unwrap();
    let back = store.history(id);
    assert_eq!(back.len(), 1000);
    assert_eq!(back[..], items[..1000]);
    let file = read(&store.folder, &format!("history-{}.json", id.as_hyphenated().to_string().to_uppercase()));
    assert!(file.contains("\"date\": \"1970-01-01T00:00:00Z\""), "dates as the Mac reads them");
    // A history item without a database or a time leaves them out, as the Mac does.
    store.save_history(&[HistoryItem::new("select 1".into(), at(0), None, None, false)], id).unwrap();
    let file = read(&store.folder, &format!("history-{}.json", id.as_hyphenated().to_string().to_uppercase()));
    assert!(!file.contains("database") && !file.contains("milliseconds"));
}

#[test]
fn queries_snippets_and_closed_groups_are_kept() {
    let (store, _, _dir) = store();
    let id = Uuid::new_v4();
    let queries = vec![SavedQuery::new("Big orders".into(), "select * from orders where total > 100".into())];
    store.save_queries(&queries, id).unwrap();
    assert_eq!(store.saved_queries(id), queries);
    assert_eq!(store.snippets(), None, "no file yet: the app starts with its own");
    let snippets = vec![Snippet::new("sel".into(), "Select".into(), "SELECT ${1:*} FROM ${2:table}$0".into())];
    store.save_snippets(&snippets).unwrap();
    assert_eq!(store.snippets(), Some(snippets));
    store.save_collapsed_groups(&["work".to_string(), "clients/acme".to_string()].into()).unwrap();
    assert_eq!(store.collapsed_groups(), ["clients/acme".to_string(), "work".to_string()].into());
    // Mac files read here too: upper-case ids and the Mac's field names.
    std::fs::write(
        store.folder.join(format!("queries-{}.json", id.as_hyphenated().to_string().to_uppercase())),
        r#"[{"id":"6F9619FF-8B86-D011-B42D-00C04FC964FF","name":"From the Mac","sql":"select 1"}]"#,
    )
    .unwrap();
    assert_eq!(store.saved_queries(id)[0].name, "From the Mac");
}

#[test]
fn the_data_folder_is_appdata_unless_a_debug_build_is_told_otherwise() {
    let appdata = Some(OsString::from("C:\\Users\\Jan\\AppData\\Roaming"));
    assert_eq!(
        data_folder(None, appdata.clone()),
        PathBuf::from("C:\\Users\\Jan\\AppData\\Roaming").join("Maben Base")
    );
    let chosen = data_folder(Some("D:\\test-data".into()), appdata);
    if cfg!(debug_assertions) {
        assert_eq!(chosen, PathBuf::from("D:\\test-data"));
    } else {
        assert_eq!(chosen, PathBuf::from("C:\\Users\\Jan\\AppData\\Roaming").join("Maben Base"));
    }
    // Developing off Windows: a folder in the build output, never the Mac app's own.
    let dev = data_folder(None, None);
    assert!(dev.ends_with("target/dev-data"), "{dev:?}");
}

#[test]
fn an_entry_this_version_cant_read_is_kept() {
    // The Mac app ships first and both share one list: a connection of a kind this version doesn't know yet must
    // neither hide the others nor be lost when this computer saves.
    let (store, _, _dir) = store();
    let json = r#"[
      {"id": "6F9619FF-8B86-D011-B42D-00C04FC964FF", "name": "Known", "kind": "postgres"},
      {"id": "0B1C2D3E-4F50-6172-8394-A5B6C7D8E9F0", "name": "Future", "kind": "cockroach", "x": [1, 2]}
    ]"#;
    std::fs::write(store.folder.join("connections.json"), json).unwrap();
    let mut list = store.connections();
    assert_eq!(list.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Known"]);
    list.push(ConnectionConfig { name: "New".into(), ..Default::default() });
    store.save_connections(&list).unwrap();

    let saved: serde_json::Value = serde_json::from_str(&read(&store.folder, "connections.json")).unwrap();
    let names: Vec<&str> = saved.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Known", "New", "Future"]);
    let future = &saved[2];
    assert_eq!(future["kind"], "cockroach");
    assert_eq!(future["x"], serde_json::json!([1, 2]));
    assert_eq!(store.connections().len(), 2);
}

#[test]
fn a_file_with_a_byte_order_mark_loads() {
    let (store, _, _dir) = store();
    let mut data = vec![0xEF, 0xBB, 0xBF];
    data.extend_from_slice(br#"[{"name": "Notepad"}]"#);
    std::fs::write(store.folder.join("connections.json"), data).unwrap();
    assert_eq!(store.connections().first().map(|c| c.name.as_str()), Some("Notepad"));
}

#[test]
fn a_list_that_cant_be_read_is_never_overwritten() {
    let (store, _, _dir) = store();
    std::fs::write(store.folder.join("connections.json"), "[{\"name\": \"half").unwrap();
    assert!(store.connections().is_empty());
    let err = store.save_connections(&[ConnectionConfig { name: "New".into(), ..Default::default() }]).unwrap_err();
    assert!(err.to_string().contains("connections.json"), "{err}");
    assert_eq!(read(&store.folder, "connections.json"), "[{\"name\": \"half");
}
