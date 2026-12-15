//! Folders.swift: a folder inside a folder, written with slashes. Connection groups and the folders tables are kept in
//! both work this way. `ConnectionTree` (from Connection.swift) is here too, next to the tree it builds on.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use crate::connection::{is_control, ConnectionConfig};
use crate::model::ObjectKind;

/// Names in the order Finder (and Explorer) shows them, like Swift's `localizedStandardCompare`: numbers by their
/// value ("Beta 2" before "Beta 10"), capitals and accents ignored first; on a tie, lower case before capitals.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let folded = |text: &str| -> Vec<char> {
        text.nfd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect()
    };
    let (x, y) = (folded(a), folded(b));
    let (mut i, mut j) = (0, 0);
    while i < x.len() && j < y.len() {
        if x[i].is_ascii_digit() && y[j].is_ascii_digit() {
            // A run of digits is one number: compare without leading zeros, shorter is smaller.
            let (start_i, start_j) = (i, j);
            while i < x.len() && x[i].is_ascii_digit() {
                i += 1;
            }
            while j < y.len() && y[j].is_ascii_digit() {
                j += 1;
            }
            let trim = |run: &[char]| -> Vec<char> { run.iter().copied().skip_while(|c| *c == '0').collect() };
            let (n, m) = (trim(&x[start_i..i]), trim(&y[start_j..j]));
            let order = n.len().cmp(&m.len()).then_with(|| n.cmp(&m));
            if order != Ordering::Equal {
                return order;
            }
        } else {
            let order = x[i].cmp(&y[j]);
            if order != Ordering::Equal {
                return order;
            }
            i += 1;
            j += 1;
        }
    }
    let order = (x.len() - i).cmp(&(y.len() - j));
    if order != Ordering::Equal {
        return order;
    }
    // The same name apart from capitals or accents.
    for (p, q) in a.chars().zip(b.chars()) {
        if p != q {
            return match (p.is_lowercase(), q.is_lowercase()) {
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                _ => p.cmp(&q),
            };
        }
    }
    a.len().cmp(&b.len())
}

/// Spaces and tabs, as Swift's `.whitespaces`: not line breaks.
fn is_blank(c: char) -> bool {
    c.is_whitespace() && c != '\n' && c != '\r'
}

/// A folder inside a folder is written with slashes: "Clients/Acme" is Acme inside Clients.
pub struct FolderPath;

impl FolderPath {
    /// How deep folders go. A name from a file or the synced list can have any number of parts; past this level the
    /// rest stays one name, so a list never steps in without end.
    pub const MAX_DEPTH: usize = 6;

    /// The parts, outermost first. Spaces around a part and empty parts don't count, so "Clients / Acme/" is the same
    /// folder.
    pub fn parts(text: &str) -> Vec<String> {
        let parts: Vec<String> =
            text.split('/').map(|p| p.trim_matches(is_blank)).filter(|p| !p.is_empty()).map(String::from).collect();
        if parts.len() <= Self::MAX_DEPTH {
            return parts;
        }
        let mut out = parts[..Self::MAX_DEPTH - 1].to_vec();
        out.push(parts[Self::MAX_DEPTH - 1..].join("/"));
        out
    }

    /// A folder as it is saved: "Clients/Acme", without control characters.
    pub fn tidy(text: &str) -> String {
        Self::parts(&text.chars().filter(|c| !is_control(*c)).collect::<String>()).join("/")
    }

    /// What tells folders apart. Capitals don't: "clients" and "Clients" are one.
    pub fn key(path: &[String]) -> String {
        path.iter().map(|p| p.to_lowercase()).collect::<Vec<_>>().join("/")
    }

    /// Whether `folder` is `path` or a folder inside it.
    pub fn is_inside(folder: &str, path: &[String]) -> bool {
        let own = Self::parts(folder);
        own.len() >= path.len() && Self::key(&own[..path.len()]) == Self::key(path)
    }

    /// A folder after `path` was renamed or moved to `to`: what was inside it stays inside it. None when the folder
    /// isn't `path` or inside it.
    pub fn moved(folder: &str, from: &[String], to: &[String]) -> Option<String> {
        if from.is_empty() || !Self::is_inside(folder, from) {
            return None;
        }
        let mut path = to.to_vec();
        path.extend(Self::parts(folder).into_iter().skip(from.len()));
        Some(Self::tidy(&path.join("/")))
    }
}

/// A folder in a list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Folder {
    /// Outermost first; the last part is the folder's own name.
    pub path: Vec<String>,
    /// What is in it and in the folders inside it.
    pub count: usize,
    pub open: bool,
}

impl Folder {
    pub fn name(&self) -> &str {
        self.path.last().map(String::as_str).unwrap_or("")
    }

    pub fn key(&self) -> String {
        FolderPath::key(&self.path)
    }

    pub fn depth(&self) -> usize {
        self.path.len().saturating_sub(1)
    }
}

/// One row of a list with folders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row<T> {
    Folder(Folder),
    /// The number is how many folders it is inside.
    Item(T, usize),
}

/// How a list with folders is laid out.
#[derive(Debug, Clone, Default)]
pub struct TreeOptions {
    /// Folders to show even when nothing is in them.
    pub folders: Vec<Vec<String>>,
    /// Folders above the items beside them, or below.
    pub folders_first: bool,
    /// The keys of the folders that are closed.
    pub collapsed: BTreeSet<String>,
    /// Every folder open, whatever `collapsed` says (a search, so what it finds is never hidden).
    pub open_all: bool,
}

struct Node<'a, T> {
    name: String,
    items: Vec<&'a T>,
    children: BTreeMap<String, Node<'a, T>>,
}

impl<'a, T> Node<'a, T> {
    fn new(name: &str) -> Self {
        Self { name: name.to_string(), items: Vec::new(), children: BTreeMap::new() }
    }

    fn count(&self) -> usize {
        self.children.values().fold(self.items.len(), |n, child| n + child.count())
    }

    fn at(&mut self, path: &[String]) -> &mut Node<'a, T> {
        let mut node = self;
        for part in path {
            let child = node.children.entry(part.to_lowercase()).or_insert_with(|| Node::new(part));
            // Two spellings of one folder: always show the same one.
            if *part < child.name {
                child.name = part.clone();
            }
            node = child;
        }
        node
    }
}

/// The order of items inside one folder.
pub type ItemOrder<'f, T> = &'f dyn Fn(&T, &T) -> Ordering;

/// A list with folders, as rows from top to bottom.
pub struct FolderTree;

impl FolderTree {
    /// `before` is the order of items in one folder; without it they stay in the order given.
    pub fn rows<'a, T: 'a>(
        items: impl IntoIterator<Item = &'a T>,
        options: &TreeOptions,
        path: impl Fn(&T) -> Vec<String>,
        before: Option<ItemOrder<T>>,
    ) -> Vec<Row<&'a T>> {
        let mut root = Node::new("");
        for folder in &options.folders {
            root.at(folder);
        }
        for item in items {
            root.at(&path(item)).items.push(item);
        }
        let mut rows = Vec::new();
        Self::add(&root, &[], options, before, &mut rows);
        rows
    }

    fn add<'a, T>(
        node: &Node<'a, T>,
        path: &[String],
        options: &TreeOptions,
        before: Option<ItemOrder<T>>,
        rows: &mut Vec<Row<&'a T>>,
    ) {
        let mut own = node.items.clone();
        if let Some(before) = before {
            own.sort_by(|a, b| before(a, b));
        }
        let own_rows = own.into_iter().map(|item| Row::Item(item, path.len()));
        let mut own_rows: Vec<Row<&'a T>> = own_rows.collect();
        if !options.folders_first {
            rows.append(&mut own_rows);
        }
        let mut keys: Vec<&String> = node.children.keys().collect();
        keys.sort_by(|a, b| natural_cmp(a, b).then_with(|| a.cmp(b)));
        for key in keys {
            let child = &node.children[key];
            let mut child_path = path.to_vec();
            child_path.push(child.name.clone());
            let open = options.open_all || !options.collapsed.contains(&FolderPath::key(&child_path));
            rows.push(Row::Folder(Folder { path: child_path.clone(), count: child.count(), open }));
            if open {
                Self::add(child, &child_path, options, before, rows);
            }
        }
        rows.append(&mut own_rows);
    }
}

// MARK: Connection groups

impl ConnectionConfig {
    /// A group can be inside another: "Clients/Acme" is Acme inside Clients (`FolderPath`).
    pub fn group_path(&self) -> Vec<String> {
        FolderPath::parts(&self.group)
    }
}

/// The connections window's list, top to bottom: connections without a group, then each group with its own
/// connections and the groups inside it. A group is there for as long as a connection is in it.
pub struct ConnectionTree;

impl ConnectionTree {
    /// `collapsed` holds the keys of the groups that are closed. A search opens every group, so what it finds is never
    /// hidden.
    pub fn rows<'a>(
        connections: &'a [ConnectionConfig],
        filter: &str,
        collapsed: &BTreeSet<String>,
    ) -> Vec<Row<&'a ConnectionConfig>> {
        let f = filter.to_lowercase();
        let shown = connections.iter().filter(|c| {
            f.is_empty()
                || c.display_name().to_lowercase().contains(&f)
                || c.summary().to_lowercase().contains(&f)
                || c.group.to_lowercase().contains(&f)
        });
        let options = TreeOptions { collapsed: collapsed.clone(), open_all: !f.is_empty(), ..Default::default() };
        let by_name = |a: &ConnectionConfig, b: &ConnectionConfig| {
            natural_cmp(&a.display_name(), &b.display_name()).then_with(|| {
                a.id.as_hyphenated().to_string().to_uppercase().cmp(&b.id.as_hyphenated().to_string().to_uppercase())
            })
        };
        FolderTree::rows(shown, &options, ConnectionConfig::group_path, Some(&by_name))
    }

    /// Every group there is, in the order of the list.
    pub fn groups(connections: &[ConnectionConfig]) -> Vec<Vec<String>> {
        Self::rows(connections, "", &BTreeSet::new())
            .into_iter()
            .filter_map(|row| if let Row::Folder(g) = row { Some(g.path) } else { None })
            .collect()
    }
}

impl Row<&ConnectionConfig> {
    /// Unique within one list.
    pub fn id(&self) -> String {
        match self {
            Row::Folder(f) => format!("folder:{}", f.key()),
            Row::Item(c, _) => format!("item:{}", c.id.as_hyphenated().to_string().to_uppercase()),
        }
    }
}

// MARK: Folders for tables

/// The folders of one list in a connection's sidebar, and what is in them. Unlike a connection's group, a folder here
/// is made by hand and stays when it is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredList", into = "StoredList")]
pub struct FolderList {
    /// Every folder, as "Billing" or "Billing/Archive", each after the folder it is inside.
    folders: Vec<String>,
    /// The folder a table (or view, or function) is in, by its name. One that isn't here is in no folder.
    items: BTreeMap<String, String>,
    /// The keys of the folders that are closed.
    pub closed: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
struct StoredList {
    #[serde(default)]
    folders: Vec<String>,
    #[serde(default)]
    items: BTreeMap<String, String>,
    #[serde(default)]
    closed: BTreeSet<String>,
}

impl From<StoredList> for FolderList {
    fn from(stored: StoredList) -> Self {
        // The file is on this computer, but nothing read from a file is trusted to be tidy.
        let mut list = FolderList::default();
        for folder in &stored.folders {
            list.add(folder);
        }
        for (name, folder) in &stored.items {
            list.move_to(name, folder);
        }
        list.closed = stored.closed;
        list
    }
}

impl From<FolderList> for StoredList {
    fn from(list: FolderList) -> Self {
        StoredList { folders: list.folders, items: list.items, closed: list.closed }
    }
}

impl FolderList {
    pub fn folders(&self) -> &[String] {
        &self.folders
    }

    pub fn items(&self) -> &BTreeMap<String, String> {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.items.is_empty()
    }

    pub fn folder_of(&self, name: &str) -> &str {
        self.items.get(name).map(String::as_str).unwrap_or("")
    }

    fn folder_options(&self) -> Vec<Vec<String>> {
        self.folders.iter().map(|f| FolderPath::parts(f)).collect()
    }

    /// Every folder and the folders they are inside, in the order of the list.
    pub fn paths(&self) -> Vec<Vec<String>> {
        let options = TreeOptions { folders: self.folder_options(), ..Default::default() };
        FolderTree::rows(&[] as &[()], &options, |_| Vec::new(), None)
            .into_iter()
            .filter_map(|row| if let Row::Folder(f) = row { Some(f.path) } else { None })
            .collect()
    }

    /// Makes a folder, unless it is there already (in any capitals). The folders it is inside are made with it, so
    /// they stay when it is renamed or removed.
    pub fn add(&mut self, folder: &str) {
        let path = FolderPath::parts(&FolderPath::tidy(folder));
        let mut known: BTreeSet<String> = self.folders.iter().map(|f| FolderPath::key(&FolderPath::parts(f))).collect();
        for i in 0..path.len() {
            let part = &path[..=i];
            if known.insert(FolderPath::key(part)) {
                self.folders.push(part.join("/"));
            }
        }
    }

    /// Puts a table in a folder, making the folder when it isn't there; "" takes it out of its folder. (Swift `move`,
    /// a keyword in Rust.)
    pub fn move_to(&mut self, name: &str, folder: &str) {
        let folder = FolderPath::tidy(folder);
        if folder.is_empty() {
            self.items.remove(name);
        } else {
            self.items.insert(name.to_string(), folder.clone());
        }
        self.add(&folder);
    }

    /// Renames a folder, or moves it when the new name has a slash. What is inside it goes along.
    pub fn rename(&mut self, path: &[String], name: &str) {
        let to = FolderPath::parts(&FolderPath::tidy(name));
        if path.is_empty() || to.is_empty() || to == path {
            return;
        }
        let old = std::mem::take(&mut self.folders);
        for folder in &old {
            self.add(&FolderPath::moved(folder, path, &to).unwrap_or_else(|| folder.clone()));
        }
        self.add(&to.join("/"));
        for folder in self.items.values_mut() {
            if let Some(moved) = FolderPath::moved(folder, path, &to) {
                *folder = moved;
            }
        }
        // Folders that were closed stay closed under the new name.
        let (from, new) = (FolderPath::key(path), FolderPath::key(&to));
        self.closed = self
            .closed
            .iter()
            .map(|key| {
                if *key == from {
                    new.clone()
                } else if let Some(rest) = key.strip_prefix(&format!("{from}/")) {
                    format!("{new}/{rest}")
                } else {
                    key.clone()
                }
            })
            .collect();
    }

    /// Takes a folder away, with the folders inside it. What was in them goes to the folder it was in (or to no
    /// folder): nothing but the folder is removed.
    pub fn remove(&mut self, path: &[String]) {
        if path.is_empty() {
            return;
        }
        let parent = path[..path.len() - 1].join("/");
        self.folders.retain(|f| !FolderPath::is_inside(f, path));
        let inside: Vec<String> =
            self.items.iter().filter(|(_, f)| FolderPath::is_inside(f, path)).map(|(n, _)| n.clone()).collect();
        for name in inside {
            if parent.is_empty() {
                self.items.remove(&name);
            } else {
                self.items.insert(name, parent.clone());
            }
        }
        let key = FolderPath::key(path);
        self.closed.retain(|k| *k != key && !k.starts_with(&format!("{key}/")));
    }

    /// The list as rows: folders first, then what is in no folder. `searching` leaves out empty folders and opens the
    /// others.
    pub fn rows<'a, T>(&self, items: &'a [T], name: impl Fn(&T) -> String, searching: bool) -> Vec<Row<&'a T>> {
        let options = TreeOptions {
            folders: if searching { Vec::new() } else { self.folder_options() },
            folders_first: true,
            collapsed: self.closed.clone(),
            open_all: searching,
        };
        FolderTree::rows(items, &options, |item| FolderPath::parts(self.folder_of(&name(item))), None)
    }
}

/// One kind of thing (tables, views, …) in one schema of one database.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Scope {
    pub database: String,
    pub schema: String,
    pub kind: String,
}

impl Scope {
    pub fn new(database: Option<&str>, schema: Option<&str>, kind: ObjectKind) -> Self {
        Self {
            database: database.unwrap_or("").to_string(),
            schema: schema.unwrap_or("").to_string(),
            kind: kind.raw().to_string(),
        }
    }
}

/// A connection's folders for tables, views and functions: one `FolderList` for each list the sidebar can show. This
/// is how the sidebar looks on this computer. Nothing about it is in the database, and nothing here is ever sent to
/// one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Vec<SavedList>", into = "Vec<SavedList>")]
pub struct ObjectFolders {
    lists: BTreeMap<Scope, FolderList>,
}

#[derive(Serialize, Deserialize)]
struct SavedList {
    scope: Scope,
    list: FolderList,
}

impl From<Vec<SavedList>> for ObjectFolders {
    fn from(saved: Vec<SavedList>) -> Self {
        let lists = saved.into_iter().filter(|s| !s.list.is_empty()).map(|s| (s.scope, s.list)).collect();
        ObjectFolders { lists }
    }
}

impl From<ObjectFolders> for Vec<SavedList> {
    fn from(folders: ObjectFolders) -> Self {
        // Sorted by database, schema and kind, as the Mac writes it.
        folders.lists.into_iter().map(|(scope, list)| SavedList { scope, list }).collect()
    }
}

impl ObjectFolders {
    pub fn is_empty(&self) -> bool {
        self.lists.is_empty()
    }

    pub fn get(&self, scope: &Scope) -> FolderList {
        self.lists.get(scope).cloned().unwrap_or_default()
    }

    /// An empty list isn't kept.
    pub fn set(&mut self, scope: Scope, list: FolderList) {
        if list.is_empty() {
            self.lists.remove(&scope);
        } else {
            self.lists.insert(scope, list);
        }
    }

    /// Changes one list in place, as Swift's `folders[scope].move(…)`.
    pub fn update(&mut self, scope: &Scope, change: impl FnOnce(&mut FolderList)) {
        let mut list = self.get(scope);
        change(&mut list);
        self.set(scope.clone(), list);
    }
}
