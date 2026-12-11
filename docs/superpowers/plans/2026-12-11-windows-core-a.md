# Core-A (connections, files and secrets) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Translate the rest of `Connection.swift`, and `Store.swift`, `Portability.swift`, `Folders.swift`,
`ReleaseFeed.swift` and `Formats.swift` into `base-core`, with their tests, plus the Windows pieces: Credential
Manager, `%APPDATA%\Maben Base\` and `paths.json`.

**Architecture:** One Rust module per Swift file, as the wave plan says, with two splits the brief asks for:
`Export` (from `Store.swift` and `Formats.swift`) lives in `export.rs`, and the secrets half of `Store.swift` in
`secrets.rs`. Everything here is plain data and files; no networking. Secrets go through a `SecretVault` trait so
tests use `MemoryVault` and Windows uses Credential Manager.

**Tech Stack:** serde/serde_json, chrono, uuid (already there); sha2 0.11, pbkdf2 0.13, aes-gcm 0.11, getrandom 0.4,
base64 0.23, flate2, unicode-normalization; windows-sys (Windows only); security-framework (macOS, dev feature only);
dev: tempfile, zip, roxmltree.

**Spec:** `docs/superpowers/specs/2026-12-10-windows-port-design.md`, brief "Core-A" in
`docs/superpowers/plans/2026-12-11-windows-port.md`. Behaviour reference: the Swift files above at `53a582b`.

## Global Constraints

- Same function names as Swift in snake_case, same why-comments; tests keep their Swift names in snake_case.
- Don't change existing `ConnectionConfig` fields or their JSON; new fields are `#[serde(skip)]`.
- JSON on disk keeps the Swift field names, ISO-8601 dates without fractions, ids in capitals.
- Data folder `%APPDATA%\Maben Base\`; `MABEN_BASE_DATA` overrides it in debug builds only; off Windows (development)
  the default is `windows/target/dev-data`, never the Mac app's folder.
- Credential Manager target `gg.maben.base/<account>`, behind `cfg(windows)`.
- Release asset `Maben-Base-Windows.zip`; `is_on_github` unchanged.
- User-facing text from the Swift strings, with "this Mac" → "this computer" and Homebrew hints → Windows hints.
- Every commit: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`,
  `cargo xwin build --target x86_64-pc-windows-msvc`; message ends with the Co-Authored-By line.

## Review Focus

1. **A connections file from a newer Mac** (unknown fields) must survive a `Store` load and save, not only serde:
   `the_store_keeps_fields_a_newer_mac_wrote` (Task 4).
2. **A path changed on this PC** must never reach `connections.json` (so it never syncs back) and never change
   `modified`; a synced newer version keeps this PC's path: `a_path_set_here_stays_on_this_computer`,
   `sync_keeps_this_computers_paths` (Tasks 4, 5).
3. **Windows file names**: a table called `con` or `aux.log`, or one with `<>|?*"`, must not become a device name or
   an invalid file name: `windows_device_names_dont_become_file_names` (Task 6).
4. **Windows paths in URLs**: `sqlite:///C:/Users/Jan%20de%20Vries/shop.sqlite` must give `C:/Users/Jan de Vries/…`,
   not `/C:/…`: `a_windows_path_in_a_url_keeps_its_drive` (Task 1).
5. **A percent sign in a password** (`p%25`) must come through as `%`, not vanish:
   `a_percent_sign_in_a_password_survives` (Task 1).

---

### Task 1: URLs, near and far hosts, checks (`connection.rs`, `paths.rs`)

**Files:** Modify `windows/crates/base-core/src/connection.rs`, `src/connector.rs` (only the well-formed guard at the
top of `open`); create `src/paths.rs`; test `tests/connection_urls.rs`.

**Interfaces — Produces:**
- `UrlParts { scheme, user: Option<String>, password, host: Option<String>, port: Option<i64>, path: String, query: Vec<(String, Option<String>)> }`,
  `UrlParts::parse(&str) -> Option<UrlParts>`: Foundation `URLComponents` rules as measured (lenient characters,
  `[::1]` keeps brackets, a non-numeric port is no URL), decoded once.
- `HostScope::name(&str) -> String`, `HostScope::is_address(&str) -> bool`, `HostScope::is_local(&str) -> bool`.
- `PlainText::may_fall_back(host, Tls) -> bool`, `no_tls(host, Tls) -> DatabaseError`,
  `may_send_password(encrypted, host, Tls) -> bool`, `password_refused(host) -> DatabaseError`.
- `ConnectionConfig::{apply_url(&mut self, &str) -> (bool, Option<String>), default_tls(kind, host) -> Tls, is_well_formed(), strip_control_characters(), display_name(), summary(), group_path()}`,
  `is_control(char)`, `has_control(&str)`, `Tls::help(kind) -> &'static str`.
- `paths.rs`: `PathField { FilePath, CaFile, ClientCertFile, SshKeyPath }`, `MachinePaths` (four `Option<String>`, serde camelCase),
  and on `ConnectionConfig`: `path(PathField) -> &str` (this computer's value), `set_path(PathField, String)`,
  `machine_paths() -> &MachinePaths`, `set_machine_paths(MachinePaths)` (keeps only values that differ from the shared ones).

- [ ] Write the failing tests: `parses_urls`, `near_and_far_hosts`, `new_connections_verify_servers_out_on_the_internet`,
  `a_saved_connection_keeps_its_mode`, `urls_that_mean_tls_mean_a_checked_certificate`,
  `a_url_that_says_nothing_about_tls_follows_the_host`, `prefer_only_goes_on_plain_nearby`,
  `a_readable_password_only_goes_out_encrypted_nearby_or_with_tls_off`, `every_mode_says_what_it_does`,
  `a_url_never_chooses_a_program_to_run`, `a_file_or_the_synced_list_never_chooses_a_program_to_run`,
  `control_characters_are_refused_in_every_field` (incl. `connector::open` → "characters that can't be used"),
  Review Focus 4 and 5, and `a_path_set_here_is_used_here_and_not_written` (serde output keeps the shared path,
  `path()` gives this computer's).
- [ ] `cargo test -p base-core --test connection_urls` → fails to compile.
- [ ] Implement. Mongo host lists are cut out of the authority before parsing (only there, not in the path).
- [ ] Tests pass; the full check list; commit `Connection URLs, near and far hosts and the field checks`.

### Task 2: Folders and the connection tree (`folders.rs`, `connection.rs`)

**Interfaces — Produces:** `natural_cmp(&str, &str) -> Ordering` (Finder order: digits by value, case and accents
ignored first, lower case before capitals on a tie); `FolderPath::{MAX_DEPTH = 6, parts, tidy, key, is_inside, moved}`;
`FolderTree::rows(items: &[T], options: &TreeOptions, path: impl Fn(&T) -> Vec<String>, before: Option<&dyn Fn(&T, &T) -> Ordering>) -> Vec<Row<&T>>`,
`TreeOptions { folders: Vec<Vec<String>>, folders_first, collapsed: BTreeSet<String>, open_all }`,
`Row<T> { Folder(Folder), Item(T, usize) }`, `Folder { path, count, open }` with `name()`, `key()`, `depth()`;
`FolderList { folders(), items(), closed: BTreeSet<String> }` with `add`, `move_to` (Swift `move`), `rename`, `remove`,
`folder_of`, `paths`, `rows`, `is_empty`, serde as Swift (tidy on the way in);
`ObjectFolders` with `Scope::new(database: Option<&str>, schema: Option<&str>, kind: ObjectKind)`, `get(&Scope) -> FolderList`,
`set(Scope, FolderList)`, `is_empty`, serde as a sorted array of `{scope, list}`;
`ConnectionTree::{rows(&[ConnectionConfig], filter, &BTreeSet<String>), groups}`, `Row<&ConnectionConfig>::id()`.

- [ ] Failing tests in `tests/folders.rs`: `a_group_with_slashes_is_a_group_inside_a_group`,
  `the_connection_list_is_a_tree_of_groups`, `moving_a_group_takes_what_is_inside_along`,
  `tables_are_shown_in_the_folders_you_made`, `renaming_and_removing_a_folder_keeps_every_table`,
  `names_sort_the_way_explorer_does` (`["a9b","a10b","alpha","beta 2","Beta 10","Éclair","x","X","Zeta"]`, measured from Swift).
- [ ] Implement; check list; commit `Folders and the connection tree`.

### Task 3: Secrets (`secrets.rs`)

**Interfaces — Produces:** `trait SecretVault: Send + Sync { read(&self, account) -> Option<(String, Option<String>)>; write(&self, account, password, binding) -> Result<(), String>; bind(&self, account, binding) -> bool; delete(&self, account) }`;
`MemoryVault` (Clone, shared map; `items()`, `insert(account, password, Option<binding>)`, `set_can_bind(bool)`);
`CredentialVault` (`cfg(windows)`, target `gg.maben.base/<account>`, binding in a credential attribute, persisted per
machine); `MacKeychainVault` (`cfg(all(target_os = "macos", feature = "mac-keychain"))`, service
`gg.maben.base.windows-dev`, never the Mac app's items); `Keychain` (Clone; `new(Arc<dyn SecretVault>)`, `system()`,
`memory()`, `lookup`, `password`, `set(Option<&str>, account, binding) -> DbResult<()>`, `adopt`, `delete`);
`Lookup { None, Found(String), Elsewhere }`; `SecretSlot { Password, Ssh, Certificate }` with `ALL`, `suffix()`;
`ConnectionConfig::{secret_account(slot), secret_binding(slot)}` (binding uses this computer's paths).

- [ ] Failing tests in `tests/secrets.rs`: `a_password_is_only_handed_back_for_the_server_it_was_saved_for`,
  `each_secret_is_tied_to_its_own_destination`, `saving_again_moves_the_password_to_the_new_server`,
  `the_move_never_reties_a_password_that_already_has_a_fingerprint`, `the_binding_follows_this_computers_file`.
- [ ] Implement; `cargo xwin build` proves `CredentialVault`; `cargo clippy --features mac-keychain` too; commit
  `Secrets: Credential Manager, tied to where each one goes`.

### Task 4: Store and paths.json (`store.rs`, `paths.rs`)

**Interfaces — Produces:** `Store { folder: PathBuf, keychain: Keychain }`; `Store::open(Option<PathBuf>) -> io::Result<Store>`,
`Store::with_keychain(PathBuf, Keychain) -> io::Result<Store>`, `data_folder(debug_override: Option<OsString>, appdata: Option<OsString>) -> PathBuf`;
`connections()`, `shared_connections()` (as in `connections.json`, for sync and export), `save_connections(&[ConnectionConfig]) -> io::Result<()>`
(writes `connections.json`, `tools.json`, `paths.json`), `collapsed_groups()`, `save_collapsed_groups`, `tool_paths()`,
`adopt_saved_passwords()`, `HistoryItem`, `history(id)`, `save_history`, `SavedQuery`, `saved_queries`, `save_queries`,
`folders(id) -> ObjectFolders`, `save_folders`, `Snippet`, `snippets() -> Option<Vec<Snippet>>`, `save_snippets`, `forget(id)`.
Files are written whole and atomically (temp file, rename), pretty JSON with sorted keys.

- [ ] Failing tests in `tests/store.rs`: `store_round_trips_connections`, `the_tool_path_stays_in_this_macs_own_file`,
  `saved_connections_lose_control_characters_on_the_way_in`, `folders_are_kept_per_connection_database_schema_and_kind`,
  `passwords_from_an_older_version_keep_working_for_unchanged_connections`, `forgetting_a_connection_removes_its_secrets`,
  `the_store_keeps_fields_a_newer_mac_wrote`, `a_path_set_here_stays_on_this_computer`,
  `history_is_kept_to_the_last_thousand`, `the_data_folder_is_appdata_unless_a_debug_build_is_told_otherwise`.
- [ ] Implement; check list; commit `Store: connections, history, folders and this computer's paths`.

### Task 5: Portability (`portability.rs`)

**Interfaces — Produces:** `SecretBox::{seal(&[u8], passphrase) -> DbResult<Sealed>, open(&Sealed, passphrase) -> DbResult<Vec<u8>>}`,
`Sealed { salt: Vec<u8>, box_: Vec<u8> }` (JSON `salt`, `box`, base64); `ConnectionMerge::merge(local, remote, deleted: &HashMap<Uuid, DateTime<Utc>>) -> Vec<ConnectionConfig>`.

- [ ] Fixture `tests/fixtures/mac-secret-box.json`: sealed by the Swift `SecretBox` code (run with `swift`), passphrase
  `correct horse`, plaintext `pässwörds`.
- [ ] Failing tests in `tests/portability.rs`: `secret_box`, `secret_box_opens_what_the_mac_sealed`,
  `merge_keeps_newest_and_honours_deletes`, `sync_keeps_this_macs_tool_path`,
  `sync_leaves_out_a_connection_with_control_characters`, `sync_keeps_this_computers_paths`.
- [ ] Implement; check list; commit `Sealed exports and merging two connection lists`.

### Task 6: Export, ZIP, dump comments and backup tools (`export.rs`, `formats.rs`)

**Interfaces — Produces:** `Export::{csv(&[ResultColumn], &[Vec<Option<String>>], protect_formulas) -> String, looks_like_formula, file_name, destination(&Path, table, ext, &mut HashSet<String>) -> DbResult<PathBuf>, tsv(Option<&[ResultColumn]>, rows), json, markdown, xlsx(&[Sheet]) -> Vec<u8>, parse_csv(&str) -> Vec<Vec<String>>, xml}`,
`Sheet { name, columns, rows }`; `Zip::{archive(&[(String, Vec<u8>)]) -> Vec<u8>, crc32}`; `Dump::comment`;
`BackupTool::{search_paths(), search_paths_in(program_files: &[PathBuf], path_var: Option<&OsStr>) -> Vec<PathBuf>, find, Command, backup, restore, hint, …arguments}`.
`Dump::sql` needs `Dialect::qualified` and `Dialect::insert_statements` (Core-B) and its tests need the SQLite driver
(wave 2): it is left to the merge, see the hand-off notes.

- [ ] Failing tests: `tests/export.rs`: `csv`, `csv_formula_protection_is_a_choice_and_leaves_numbers_alone`,
  `table_names_become_file_names_that_stay_in_the_folder`, `windows_device_names_dont_become_file_names`, `excel_file_opens`
  (unzipped with the `zip` crate, XML checked with `roxmltree`), `markdown`, `json_and_tsv`. `tests/formats.rs`:
  `backup_tools_get_the_database_as_a_name_only`, `dump_comments_stay_comments`,
  `backup_tool_looks_in_windows_install_folders` (fake `PostgreSQL\9.6`, `\16`, `\17` → 17, 16, 9.6, after PATH).
- [ ] Implement; check list; commit `Export formats, the ZIP writer and the backup tools`.

### Task 7: Release feed (`release_feed.rs`)

**Interfaces — Produces:** `ReleaseFeed::{REPOSITORY, URL, ASSET_NAME = "Maben-Base-Windows.zip", RELEASES_PAGE, parse(&[u8]) -> Option<Release>, is_on_github(&str) -> bool, notes_text(&str) -> Vec<NoteRun>, is_newer}`,
`Release { version, notes, zip, page }`, `NoteRun { text, link: Option<String>, bold, italic, code }`.

- [ ] Failing tests in `tests/release_feed.rs`: `parses_a_published_release`,
  `ignores_drafts_prereleases_and_releases_without_the_zip`, `version_order`,
  `only_downloads_this_repositorys_release_from_github`, `only_opens_a_release_page_on_github`,
  `release_notes_only_link_over_https`.
- [ ] Implement; check list; commit `Reading the release feed`.
