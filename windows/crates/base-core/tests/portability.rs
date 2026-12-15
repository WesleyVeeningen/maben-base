//! Sealed exports and merging two copies of the connection list. Ported from ConnectionTests and
//! ConnectionSafetyTests, plus a box sealed by the Mac and this computer's paths.

use std::collections::HashMap;

use base_core::paths::PathField;
use base_core::portability::{ConnectionMerge, Sealed, SecretBox};
use base_core::ConnectionConfig;
use chrono::{DateTime, Utc};
use uuid::Uuid;

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(seconds, 0).unwrap()
}

#[test]
fn secret_box() {
    let sealed = SecretBox::seal("pässwörds".as_bytes(), "correct horse").unwrap();
    assert_eq!(SecretBox::open(&sealed, "correct horse").unwrap(), "pässwörds".as_bytes());
    assert_eq!(SecretBox::open(&sealed, "wrong").unwrap_err().message, "The passphrase is wrong.");
    assert_ne!(SecretBox::seal(b"x", "p").unwrap().salt, SecretBox::seal(b"x", "p").unwrap().salt);
}

#[test]
fn secret_box_opens_what_the_mac_sealed() {
    // Sealed by the Swift SecretBox: AES-GCM combined (nonce, ciphertext, tag), key from PBKDF2-SHA256.
    let sealed: Sealed = serde_json::from_str(include_str!("fixtures/mac-secret-box.json")).unwrap();
    assert_eq!(SecretBox::open(&sealed, "correct horse").unwrap(), "pässwörds".as_bytes());
    // And what is sealed here is written the way the Mac reads it.
    let json = serde_json::to_value(SecretBox::seal(b"x", "p").unwrap()).unwrap();
    assert!(json["salt"].is_string() && json["box"].is_string());
}

#[test]
fn a_box_that_was_tampered_with_or_cut_short_doesnt_open() {
    let mut sealed = SecretBox::seal(b"secret", "p").unwrap();
    sealed.sealed_box[13] ^= 1;
    assert!(SecretBox::open(&sealed, "p").is_err());
    sealed.sealed_box.truncate(10);
    assert!(SecretBox::open(&sealed, "p").is_err());
}

fn c(name: &str, t: i64, id: Uuid) -> ConnectionConfig {
    ConnectionConfig { id, name: name.into(), modified: at(t), ..Default::default() }
}

#[test]
fn merge_keeps_newest_and_honours_deletes() {
    let (shared, gone, revived) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let local = [
        c("mine old", 10, shared),
        c("local only", 5, Uuid::new_v4()),
        c("deleted elsewhere", 5, gone),
        c("edited after delete", 50, revived),
    ];
    let remote = [c("theirs new", 20, shared), c("remote only", 5, Uuid::new_v4())];
    let deleted = HashMap::from([(gone, at(30)), (revived, at(30))]);
    let merged = ConnectionMerge::merge(&local, &remote, &deleted);
    let names: Vec<&str> = merged.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["theirs new", "local only", "edited after delete", "remote only"]);
}

#[test]
fn sync_keeps_this_macs_tool_path() {
    let mut mine = c("db", 10, Uuid::new_v4());
    mine.local_tool_path = "C:\\oracle\\sqlplus.exe".into();
    let mut theirs = mine.clone();
    theirs.local_tool_path.clear();
    theirs.host = "other.example.com".into();
    theirs.modified = at(20);
    let merged = ConnectionMerge::merge(&[mine], &[theirs], &HashMap::new());
    assert_eq!(merged[0].host, "other.example.com");
    assert_eq!(merged[0].local_tool_path, "C:\\oracle\\sqlplus.exe");
}

#[test]
fn sync_keeps_this_computers_paths() {
    // The Mac moved its file; this PC keeps its own, and the shared value follows the Mac.
    let mut mine = c("shop", 10, Uuid::new_v4());
    mine.file_path = "/Users/jan/shop.sqlite".into();
    mine.ca_file = "/Users/jan/ca.pem".into();
    mine.set_path(PathField::FilePath, "C:\\Data\\shop.sqlite".into());
    let mut theirs = mine.clone();
    theirs.machine_paths = Default::default();
    theirs.file_path = "/Users/jan/Moved/shop.sqlite".into();
    theirs.ca_file = "/Users/jan/new-ca.pem".into();
    theirs.modified = at(20);
    let merged = &ConnectionMerge::merge(&[mine], &[theirs], &HashMap::new())[0];
    assert_eq!(merged.path(PathField::FilePath), "C:\\Data\\shop.sqlite");
    assert_eq!(merged.path(PathField::CaFile), "/Users/jan/ca.pem", "a path brought in once is a starting value");
    assert_eq!(merged.file_path, "/Users/jan/Moved/shop.sqlite");
    // A connection this computer didn't have brings its paths as they are.
    let new = c("new", 5, Uuid::new_v4());
    let new = ConnectionConfig { file_path: "/Users/jan/new.sqlite".into(), ..new };
    assert_eq!(
        ConnectionMerge::merge(&[], &[new], &HashMap::new())[0].path(PathField::FilePath),
        "/Users/jan/new.sqlite"
    );
}

#[test]
fn sync_leaves_out_a_connection_with_control_characters() {
    let mut bad = c("bad", 20, Uuid::new_v4());
    bad.host = "db.example.com\r\nx".into();
    let good = c("good", 0, Uuid::new_v4());
    let merged = ConnectionMerge::merge(&[], &[bad, good], &HashMap::new());
    assert_eq!(merged.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["good"]);
}
