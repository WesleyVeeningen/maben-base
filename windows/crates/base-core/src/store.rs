//! Store.swift: saved connections, history and saved queries, as JSON in the data folder. Secrets go to
//! Credential Manager (`secrets.rs`); `Export` is in `export.rs`.
//!
//! The files are the Mac's, with the same names and fields, so a folder copied from the Mac reads here. What belongs
//! to this computer only is kept in files of its own: `tools.json` (the program a connection runs) and `paths.json`
//! (this computer's paths, see `paths.rs`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::connection::{mac_date, mac_uuid, ConnectionConfig};
use crate::folders::ObjectFolders;
use crate::paths::MachinePaths;
use crate::secrets::{Keychain, SecretSlot};

/// Where the data lives: `%APPDATA%\Maben Base\`. `MABEN_BASE_DATA` points a debug build at another folder (testing
/// without touching your connections); a release build doesn't read it, its data folder isn't something the
/// environment sets. Without `APPDATA` (developing on the Mac) it is a folder in the build output, so the Mac app's
/// own folder is never touched.
pub fn data_folder(debug_override: Option<OsString>, appdata: Option<OsString>) -> PathBuf {
    if cfg!(debug_assertions) {
        if let Some(folder) = debug_override.filter(|f| !f.is_empty()) {
            return PathBuf::from(folder);
        }
    }
    match appdata {
        Some(appdata) => PathBuf::from(appdata).join("Maben Base"),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/dev-data"),
    }
}

fn id_text(id: Uuid) -> String {
    id.as_hyphenated().to_string().to_uppercase()
}

/// The value with every object's keys in order, as the Mac's encoder writes them.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let ordered: BTreeMap<String, Value> = map.into_iter().map(|(k, v)| (k, sorted(v))).collect();
            Value::Object(ordered.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

pub struct Store {
    pub folder: PathBuf,
    pub keychain: Keychain,
}

impl Store {
    /// The store in `folder`, or in the data folder; secrets in Credential Manager.
    pub fn open(folder: Option<PathBuf>) -> io::Result<Store> {
        let folder = folder.unwrap_or_else(|| {
            let appdata = if cfg!(windows) { std::env::var_os("APPDATA") } else { None };
            data_folder(std::env::var_os("MABEN_BASE_DATA"), appdata)
        });
        Self::with_keychain(folder, Keychain::system())
    }

    pub fn with_keychain(folder: PathBuf, keychain: Keychain) -> io::Result<Store> {
        std::fs::create_dir_all(&folder)?;
        Ok(Store { folder, keychain })
    }

    /// A file's JSON: `None` when there's no file, an error when it is there but can't be read or isn't JSON. A
    /// byte order mark (Notepad writes one) is skipped.
    fn read_json(&self, name: &str) -> io::Result<Option<Value>> {
        let data = match std::fs::read(self.folder.join(name)) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io::Error::new(e.kind(), format!("{name} can't be read: {e}"))),
        };
        let text = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&data);
        serde_json::from_slice(text)
            .map(Some)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{name} isn't valid JSON: {e}")))
    }

    fn load<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_value(self.read_json(name).ok()??).ok()
    }

    /// Writes the whole file at once: to a file beside it, then moved in place, so a crash never leaves half a file.
    fn save<T: Serialize + ?Sized>(&self, value: &T, name: &str) -> io::Result<()> {
        let value = sorted(serde_json::to_value(value)?);
        let data = serde_json::to_vec_pretty(&value)?;
        let path = self.folder.join(name);
        let temporary = self.folder.join(format!(".{name}.{}.tmp", Uuid::new_v4().simple()));
        std::fs::write(&temporary, data)?;
        std::fs::rename(&temporary, &path).inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })
    }

    fn remove(&self, name: &str) {
        let _ = std::fs::remove_file(self.folder.join(name));
    }

    // MARK: Connections

    /// The saved connections, each with the tool path and the paths that were set for it on this computer. Control
    /// characters (pasted into a field, or saved by an older version) are taken out on the way in.
    pub fn connections(&self) -> Vec<ConnectionConfig> {
        let tools = self.tool_paths();
        let paths = self.machine_paths();
        // One by one: an entry this version can't read (a kind or setting from a newer version) doesn't hide the
        // others. `save_connections` writes it back untouched.
        let entries = match self.read_json("connections.json") {
            Ok(Some(Value::Array(entries))) => entries,
            _ => vec![],
        };
        entries
            .into_iter()
            .filter_map(|entry| serde_json::from_value::<ConnectionConfig>(entry).ok())
            .map(|mut c| {
                c.local_tool_path = tools.get(&c.id).cloned().unwrap_or_default();
                c.set_machine_paths(paths.get(&c.id).cloned().unwrap_or_default());
                c.strip_control_characters();
                c
            })
            .collect()
    }

    /// `connections.json` has the same shape as the files that are synced and exported; what belongs to this
    /// computer goes to `tools.json` and `paths.json`.
    ///
    /// Entries this version couldn't read are kept at the end, as they were. A list that is there but can't be read at
    /// all is never overwritten: that would lose every connection in it.
    pub fn save_connections(&self, connections: &[ConnectionConfig]) -> io::Result<()> {
        let unreadable: Vec<Value> = match self.read_json("connections.json") {
            Ok(None) => vec![],
            Ok(Some(Value::Array(entries))) => {
                entries.into_iter().filter(|e| serde_json::from_value::<ConnectionConfig>(e.clone()).is_err()).collect()
            }
            Ok(Some(_)) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "connections.json isn't a list of connections, so it wasn't overwritten.",
                ))
            }
            Err(e) => {
                return Err(io::Error::new(e.kind(), format!("{e}. It wasn't overwritten, so no connection is lost.")))
            }
        };
        let Value::Array(mut list) = serde_json::to_value(connections)? else {
            return Err(io::Error::other("The connections couldn't be written as a list."));
        };
        list.extend(unreadable);
        self.save(&list, "connections.json")?;
        let mut tools = BTreeMap::new();
        let mut paths = BTreeMap::new();
        for c in connections {
            if !c.local_tool_path.is_empty() {
                tools.entry(id_text(c.id)).or_insert_with(|| c.local_tool_path.clone());
            }
            if !c.machine_paths().is_empty() {
                paths.entry(id_text(c.id)).or_insert_with(|| c.machine_paths().clone());
            }
        }
        self.save(&tools, "tools.json")?;
        self.save(&paths, "paths.json")
    }

    /// The groups that are closed in the connections window (`FolderPath::key`). How the list looks on this
    /// computer: it isn't synced or exported.
    pub fn collapsed_groups(&self) -> BTreeSet<String> {
        self.load("collapsed-groups.json").unwrap_or_default()
    }

    pub fn save_collapsed_groups(&self, groups: &BTreeSet<String>) -> io::Result<()> {
        self.save(groups, "collapsed-groups.json")
    }

    /// Where sqlplus or duckdb is, per connection. A file of its own that stays on this computer: connections.json
    /// has the same shape as the files that are synced and exported, and a program to run must never ride along.
    pub fn tool_paths(&self) -> BTreeMap<Uuid, String> {
        let saved: BTreeMap<String, String> = self.load("tools.json").unwrap_or_default();
        saved.into_iter().filter_map(|(id, path)| Uuid::parse_str(&id).ok().map(|id| (id, path))).collect()
    }

    /// This computer's own paths, per connection.
    pub fn machine_paths(&self) -> BTreeMap<Uuid, MachinePaths> {
        let saved: BTreeMap<String, MachinePaths> = self.load("paths.json").unwrap_or_default();
        saved.into_iter().filter_map(|(id, paths)| Uuid::parse_str(&id).ok().map(|id| (id, paths))).collect()
    }

    /// Older versions saved each password under its connection's id alone. The first time this version opens this
    /// data folder, every password of a connection that is saved here gets tied to what that connection points at
    /// now, so unchanged connections go on working without asking again. It runs once: afterwards a password
    /// without a fingerprint belongs to no connection and is never handed out.
    pub fn adopt_saved_passwords(&self) {
        let marker = self.folder.join("keychain-bound");
        if marker.exists() {
            return;
        }
        for c in self.connections() {
            for slot in SecretSlot::ALL {
                self.keychain.adopt(&c.secret_account(slot), &c.secret_binding(slot));
            }
        }
        let _ = std::fs::write(marker, []);
    }

    // MARK: History and saved queries

    pub fn history(&self, connection: Uuid) -> Vec<HistoryItem> {
        self.load(&format!("history-{}.json", id_text(connection))).unwrap_or_default()
    }

    pub fn save_history(&self, history: &[HistoryItem], connection: Uuid) -> io::Result<()> {
        self.save(&history[..history.len().min(1000)], &format!("history-{}.json", id_text(connection)))
    }

    pub fn saved_queries(&self, connection: Uuid) -> Vec<SavedQuery> {
        self.load(&format!("queries-{}.json", id_text(connection))).unwrap_or_default()
    }

    pub fn save_queries(&self, queries: &[SavedQuery], connection: Uuid) -> io::Result<()> {
        self.save(queries, &format!("queries-{}.json", id_text(connection)))
    }

    /// The folders tables are shown in, in this connection's sidebar.
    pub fn folders(&self, connection: Uuid) -> ObjectFolders {
        self.load(&format!("folders-{}.json", id_text(connection))).unwrap_or_default()
    }

    pub fn save_folders(&self, folders: &ObjectFolders, connection: Uuid) -> io::Result<()> {
        let name = format!("folders-{}.json", id_text(connection));
        if folders.is_empty() {
            self.remove(&name);
            Ok(())
        } else {
            self.save(folders, &name)
        }
    }

    // MARK: Snippets (shared by all connections)

    /// None when there is no file yet, so the app can start with its own.
    pub fn snippets(&self) -> Option<Vec<Snippet>> {
        self.load("snippets.json")
    }

    pub fn save_snippets(&self, snippets: &[Snippet]) -> io::Result<()> {
        self.save(snippets, "snippets.json")
    }

    /// Takes away everything kept for a connection: its history, queries and folders, its secrets, and this
    /// computer's tool path and paths for it.
    pub fn forget(&self, connection: Uuid) {
        let id = id_text(connection);
        for name in [format!("history-{id}.json"), format!("queries-{id}.json"), format!("folders-{id}.json")] {
            self.remove(&name);
        }
        for slot in SecretSlot::ALL {
            self.keychain.delete(&format!("{id}{}", slot.suffix()));
        }
        let mut tools = self.tool_paths();
        if tools.remove(&connection).is_some() {
            let tools: BTreeMap<String, String> = tools.into_iter().map(|(k, v)| (id_text(k), v)).collect();
            let _ = self.save(&tools, "tools.json");
        }
        let mut paths = self.machine_paths();
        if paths.remove(&connection).is_some() {
            let paths: BTreeMap<String, MachinePaths> = paths.into_iter().map(|(k, v)| (id_text(k), v)).collect();
            let _ = self.save(&paths, "paths.json");
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct HistoryItem {
    #[serde(serialize_with = "mac_uuid")]
    pub id: Uuid,
    pub sql: String,
    #[serde(serialize_with = "mac_date")]
    pub date: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub milliseconds: Option<i64>,
    pub failed: bool,
}

impl HistoryItem {
    pub fn new(
        sql: String,
        date: DateTime<Utc>,
        database: Option<String>,
        milliseconds: Option<i64>,
        failed: bool,
    ) -> Self {
        Self { id: Uuid::new_v4(), sql, date, database, milliseconds, failed }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SavedQuery {
    #[serde(serialize_with = "mac_uuid")]
    pub id: Uuid,
    pub name: String,
    pub sql: String,
}

impl SavedQuery {
    pub fn new(name: String, sql: String) -> Self {
        Self { id: Uuid::new_v4(), name, sql }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Snippet {
    #[serde(serialize_with = "mac_uuid")]
    pub id: Uuid,
    /// Typed in the editor, then Tab expands it.
    pub trigger: String,
    pub name: String,
    /// ${1:placeholder}, ${2}, … are visited with Tab; $0 is where the cursor ends.
    pub body: String,
}

impl Snippet {
    pub fn new(trigger: String, name: String, body: String) -> Self {
        Self { id: Uuid::new_v4(), trigger, name, body }
    }
}
