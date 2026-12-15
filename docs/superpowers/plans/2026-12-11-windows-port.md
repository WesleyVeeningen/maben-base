# Maben Base for Windows: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A Windows 10/11 x64 build of Maben Base in Rust and egui, with all 14 engines, translated from the Swift BaseCore.

**Architecture:** A Cargo workspace in `windows/` with `base-core` (the translated BaseCore, blocking drivers, no UI),
`base-app` (eframe/egui) and `base-tool` (CLI). Work runs in waves. Wave 0 is done in this thread and fixes the
types every later piece uses. Each later wave is a set of separate T3 threads, each on its own branch from
`t3/windows-port-rust`, merged back before the next wave starts.

**Tech Stack:** Rust 1.100 (stable), eframe/egui, rustls + rustls-platform-verifier, RustCrypto crates, ureq, rusqlite
(bundled), serde/serde_json, flate2, rfd, egui_plot, windows crate. Cross-compiling from macOS with
`cargo xwin build --target x86_64-pc-windows-msvc`.

**Spec:** `docs/superpowers/specs/2026-12-10-windows-port-design.md`. The Swift source at commit `53a582b`
(Maben Base 0.4) is the behaviour reference: every Rust module names the Swift file it translates.

## Global Constraints

- Swift files are translated one per module, with the same function names in snake_case and the same why-comments.
  Behaviour matches the Swift code; where a test exists in `Tests/BaseCoreTests`, it is ported with the same name in
  snake_case (`testParsesURLs` → `parses_urls`).
- Drivers are hand-written as in Swift; crates only stand in for Apple libraries (table in the spec).
- Blocking I/O, no async runtime. `Driver: Send`; cancelling goes through a `Canceller` taken before a call starts.
- JSON written to disk uses the Swift field names exactly (camelCase, ISO-8601 dates, `Data` as base64), so files
  move between the Mac and Windows apps.
- Data folder: `%APPDATA%\Maben Base\` (on macOS during development: the Mac's own folder is never touched; dev
  builds default to `MABEN_BASE_DATA` or a `target/dev-data` folder).
- Secrets: Windows Credential Manager, target `gg.maben.base/<account>`.
- User-facing text: short plain sentences, sentence case, copied from the Swift strings where one exists.
- Every rule under "Rules that keep data safe" in `CONTRIBUTING.md` has a Rust test.
- Nothing opens a window on the owner's screen during tests or development runs; app screenshots are taken headless.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass on every commit that ends a task.
- Every commit ends with `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` (or the model that wrote it).

## Review Focus

1. **A server that sends garbage or lies about lengths** must give a `DatabaseError`, never a panic. Every driver gets
   a fuzz-style test feeding truncated and oversized messages through its reader (as `WireTests.swift` does).
2. **A save where a row changed underneath** must stop and roll back with "A row wasn't found any more, so nothing was
   saved." Test: `run_as_unit_stops_when_an_update_finds_no_row` (Task 0.2).
3. **A Mac-written `connections.json` or export file** with fields this version doesn't know must load, keep unknown
   options, and save back without losing them. Test: `loads_a_connections_file_written_by_the_mac` (wave 1, Core-A).
4. **Non-ASCII and very long values** (emoji, RTL text, 1 MB JSON cells) must round-trip through edits and display
   without slicing a UTF-8 char. Test: `round_trip_through_staged_edits` uses `"😀 ünï 'q' \\ x"` (wave 2, SQL wire).
5. **Windows paths with spaces and backslashes** (`C:\Users\Jan de Vries\shop.sqlite`) must work as SQLite/DuckDB files,
   tool paths and SSH keys, and never be split into arguments. Test: `paths_with_spaces_reach_the_tool_whole`
   (wave 2, tool engines).

---

## Wave 0 (this thread)

### Task 0.1: Workspace, CI job and the model types

**Files:**
- Create: `windows/Cargo.toml` (workspace: `crates/base-core`, `crates/base-app`, `crates/base-tool`; `resolver = "2"`,
  shared `[workspace.package] edition = "2021"`, `rust-version = "1.85"`)
- Create: `windows/crates/base-core/Cargo.toml`, `src/lib.rs`, `src/model.rs` (translates `Model.swift` up to `Driver`)
- Create: `windows/crates/base-app/Cargo.toml`, `src/main.rs` (an eframe window that says "Maben Base"; `--version`
  prints the version and exits without opening a window)
- Create: `windows/crates/base-tool/Cargo.toml`, `src/main.rs` (`base-tool --version`; commands arrive in wave 2)
- Create: `windows/README.md` (build, test, cross-compile commands)
- Create: `windows/rust-toolchain.toml` (`channel = "stable"`, targets `x86_64-pc-windows-msvc`)
- Modify: `.github/workflows/ci.yml`: add job `build-and-test-windows`, name "Build and test (Windows)", on
  `windows-latest`, working directory `windows`: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo build`, `cargo build --release`, `cargo test`, then upload `target/release/base-app.exe` renamed
  `Maben Base.exe` plus `base-tool.exe` as artifact `maben-base-windows`. Add a `rust` job on `macos-15` running
  `cargo test` in `windows/` too, so the core is tested where it's developed.
- Modify: `.gitignore`: `windows/target/`
- Test: `windows/crates/base-core/tests/model.rs`

**Interfaces — Produces** (in `base_core::model`, re-exported from the crate root):
- `enum DatabaseKind { Postgres, Mysql, Sqlite, Sqlserver, Oracle, Clickhouse, Duckdb, Libsql, D1, Snowflake, Bigquery, Cassandra, Mongodb, Redis }`
  with serde lowercase names matching Swift raw values, `ALL: [DatabaseKind; 14]` in Swift order, and methods
  `family() -> Family`, `title() -> &'static str`, `short_title()`, `default_port() -> u16`, `schemes() -> &'static [&'static str]`,
  `has_schemas()`, `is_file()`, `is_cloud_api()`, `supports_ssh()`, `uses_http()`, `starts_with_tls()`, `is_sql()`,
  `tool() -> Option<&'static str>`; values exactly as `Model.swift`.
- `enum Family { Postgres, Mysql, Sqlite, Tsql, Oracle, Clickhouse, Duckdb, Snowflake, Bigquery, Cql, Mongo, Redis }`
- `struct ResultColumn { name: String, type_name: String, is_binary: bool }`
- `struct QueryResult { columns: Vec<ResultColumn>, rows: Vec<Vec<Option<String>>>, affected_rows: Option<u64>, message: Option<String>, truncated: bool }`
  with `has_rows()`, `square_up(&mut self)`; `Default`.
- `struct Row(Vec<Option<String>>)` with `get(i) -> Option<&str>` returning `None` past the end.
- `struct DatabaseError { message: String, detail: Option<String>, code: Option<String>, completed: Vec<QueryResult> }`,
  `DatabaseError::new(msg)`, `.with_detail(d)`, `.with_code(c)`, `malformed_reply(detail: Option<String>)`,
  `impl Display` (message and detail joined by `\n`, empties skipped), `impl std::error::Error`.
  `type DbResult<T> = Result<T, DatabaseError>`.
- `struct DbObject { schema: Option<String>, name: String, kind: ObjectKind }`, `id()`, `table() -> TableRef`;
  `enum ObjectKind { Table, View, MaterializedView, ForeignTable, Function }` with `title()`, `is_relation()`.
- `struct TableRef { schema: Option<String>, name: String }`
- `struct ColumnInfo { name, type_: String, nullable: bool, default_value: Option<String>, is_primary_key: bool, comment: Option<String>, extra: Option<String>, enum_values: Option<Vec<String>> }`, `editor_kind()`
- `struct IndexInfo { name, columns: Vec<String>, unique, primary, definition: Option<String>, is_constraint: bool }`
- `struct ForeignKeyInfo { name, columns, ref_schema: Option<String>, ref_table, ref_columns, on_update: String, on_delete: String }`, `target()`, `ACTIONS`
- `enum EditorKind { Text, Json, Date, DateTime, Time, Boolean, Number, Binary, Choice(Vec<String>) }`, `EditorKind::for_type(raw: &str, enum_values: Option<&[String]>)`

- [ ] **Step 1: Write the failing tests** in `tests/model.rs`:
  `editor_kind_follows_the_type` (`"jsonb"`→Json, `"date"`→Date, `"timestamp with time zone"`→DateTime,
  `"time"`→Time, `"tinyint(1)"`→Boolean, `"bytea"`→Binary, `"numeric(10,2)"`→Number, `"double precision"`→Number,
  `"text"`→Text, `("text", Some(["a","b"]))`→Choice), `square_up_makes_a_rectangle` (columns 3, rows `[["a"],["a","b","c","d"]]`
  → each row length 3, missing values `None`), `row_reads_none_past_the_end`, `kinds_keep_their_swift_names`
  (serde of `Sqlserver` is `"sqlserver"`, `Mongodb` is `"mongodb"`; `ALL.len() == 14`), `error_text_skips_empty_detail`.
- [ ] **Step 2:** `cd windows && cargo test -p base-core` → fails to compile (types missing).
- [ ] **Step 3:** Implement `model.rs` as above.
- [ ] **Step 4:** `cargo test -p base-core` → PASS; `cargo xwin build --target x86_64-pc-windows-msvc` → builds
  `base-app.exe`; `cargo run -p base-app -- --version` prints `Maben Base 0.4` without a window.
- [ ] **Step 5:** Commit `Rust workspace for the Windows version, with the model types`.

### Task 0.2: The `Driver` trait, `Dialect` shell, `ChangeSet`, `Filter`, `ConnectionConfig`, `TlsOptions` and `Connector`

These are the shapes every wave-1 and wave-2 thread builds on, so they're fixed here; their logic is filled in by
the threads named below.

**Files:**
- Create: `windows/crates/base-core/src/driver.rs` (the `Driver` protocol and `runAsUnit` from `Model.swift`)
- Create: `src/dialect.rs` (from `Dialect.swift`: the struct, `Transactions`, `begin()`, `Filter`, `FilterOp`, `ChangeSet`;
  SQL building is Core-B's)
- Create: `src/connection.rs` (from `Connection.swift`: `ConnectionConfig` with serde, `Tls`, `Environment`, `SafeMode`;
  URL parsing, `HostScope`, `PlainText` are Core-A's)
- Create: `src/tls_options.rs` (the data half of `TLSOptions` from `Socket.swift`; loading and the handshake are Core-C's)
- Create: `src/connector.rs` (from `Connector` in `Connection.swift`)
- Test: `windows/crates/base-core/tests/driver.rs`, `tests/connection_json.rs`, fixture `tests/fixtures/mac-connections.json`

**Interfaces — Produces:**
- `pub type Canceller = std::sync::Arc<dyn Fn() + Send + Sync>;`
- ```rust
  pub trait Driver: Send {
      fn kind(&self) -> DatabaseKind;
      fn server_version(&self) -> String;
      fn dialect(&self) -> &Dialect;
      fn execute(&mut self, sql: &str, row_limit: usize) -> DbResult<Vec<QueryResult>>;
      fn execute_typed(&mut self, sql: &str, row_limit: usize) -> DbResult<Vec<QueryResult>> { self.execute(sql, row_limit) }
      fn apply(&mut self, changes: &ChangeSet, table: &TableRef, columns: &[ResultColumn], primary_key: &[String]) -> DbResult<()>
      { let s = self.dialect().statements(changes, table, columns, primary_key)?; run_as_unit(self, &s, true) }
      fn canceller(&self) -> Canceller;
      fn close(&mut self);
      fn databases(&mut self) -> DbResult<Vec<String>>;
      fn current_database(&self) -> Option<String>;
      fn use_database(&mut self, name: &str) -> DbResult<()>;
      fn schemas(&mut self) -> DbResult<Vec<String>>;
      fn objects(&mut self, schema: Option<&str>) -> DbResult<Vec<DbObject>>;
      fn columns(&mut self, table: &TableRef) -> DbResult<Vec<ColumnInfo>>;
      fn indexes(&mut self, table: &TableRef) -> DbResult<Vec<IndexInfo>>;
      fn definition(&mut self, object: &DbObject) -> DbResult<Option<String>>;
      fn foreign_keys(&mut self, table: &TableRef) -> DbResult<Vec<ForeignKeyInfo>>;
      fn estimated_count(&mut self, table: &TableRef) -> DbResult<Option<u64>>;
  }
  pub fn run_as_unit(driver: &mut (impl Driver + ?Sized), statements: &[String], check_found: bool) -> DbResult<()>;
  pub fn rows(driver: &mut (impl Driver + ?Sized), sql: &str) -> DbResult<Vec<Row>>;
  ```
  `run_as_unit` follows `runAsUnit` in `Model.swift` exactly, including the "A row wasn't found any more" error text
  and detail, and the `INSERT` / `.insertOne(` exceptions.
- `pub struct Dialect { pub kind: DatabaseKind }`, `Dialect::new(kind)`, `family()`, `transactions() -> Transactions`,
  `begin() -> &'static str`, `supports_design()`, and
  `statements(&self, changes: &ChangeSet, table: &TableRef, columns: &[ResultColumn], primary_key: &[String]) -> DbResult<Vec<String>>`
  which in this task returns `Err(DatabaseError::new("Saving edits isn't built yet."))`; Core-B replaces the body.
- `pub enum Transactions { Statements { begin: &'static str }, Script { begin: &'static str, commit: &'static str }, None }`,
  values per `Dialect.swift:220-240`.
- `pub struct Filter { pub id: u64, pub enabled: bool, pub column: String, pub op: FilterOp, pub value: String }`,
  `Filter::ANY_COLUMN = "\u{1}any"`, `enum FilterOp` with the Swift cases and raw values.
- `pub struct ChangeSet { pub updates: BTreeMap<usize, BTreeMap<usize, Option<String>>>, pub deletes: BTreeSet<usize>, pub inserts: Vec<Insert>, pub originals: BTreeMap<usize, Vec<Option<String>>> }`
  with `is_empty()`, `count()`, `set(row, column, value, original)`, `delete(row, original)`, `undelete(row)`,
  `value(row, column) -> Option<&Option<String>>`, per `Dialect.swift:349-385`; `Insert { id: u64, values: Vec<Option<String>> }`.
- `pub struct ConnectionConfig` with every field of the Swift struct (`id: Uuid`, `name`, `group`, `kind`,
  `environment`, `host`, `port: u16`, `user`, `database`, `tls`, `file_path`, `safe_mode`, `ca_file`,
  `client_cert_file`, `ssh_enabled`, `ssh_host`, `ssh_port`, `ssh_user`, `ssh_key_path`, `ssh_use_password`,
  `modified: DateTime<Utc>`, `options: BTreeMap<String, String>`, `local_tool_path`), serde `rename_all = "camelCase"`,
  `#[serde(default)]` on every field so older files load, `local_tool_path` `#[serde(skip)]` (it lives in `tools.json`),
  and `#[serde(flatten)] extra: serde_json::Map` so unknown Mac fields survive a load and save. `read_only()`.
  Enums `Tls { Off, Prefer, Require, Verify }`, `Environment { Local, Development, Staging, Production }`,
  `SafeMode { Off, ConfirmWrites, ConfirmAll, Authenticate, ReadOnly }` with Swift raw values and `title()`.
- `pub struct TlsOptions { pub mode: Tls, pub ca_file: Option<PathBuf>, pub client_cert: Option<PathBuf>, pub certificate_password: Option<String>, pub peer_name: Option<String> }`, `TlsOptions::off()`.
- `pub struct Secrets { pub password: Option<String>, pub certificate_password: Option<String> }`
- `pub fn open(config: &ConnectionConfig, secrets: &Secrets, host: Option<&str>, port: Option<u16>, database: Option<&str>) -> DbResult<Box<dyn Driver>>`
  in `connector.rs`, one `match config.kind` arm per engine in Swift order, each returning
  `Err(DatabaseError::new(format!("{} isn't in the Windows version yet.", kind.title())))` until its wave-2 thread
  replaces that one arm with the real call (one arm per engine keeps merges apart).

- [ ] **Step 1: Write the failing tests.** `tests/driver.rs` with a `FakeDriver` that records statements and returns
  a scripted `affected_rows`: `run_as_unit_wraps_statements_in_a_transaction` (Postgres kind: `["BEGIN", s1, s2, "COMMIT"]`),
  `run_as_unit_stops_when_an_update_finds_no_row` (second statement returns `affected_rows: Some(0)` → error message
  `"A row wasn't found any more, so nothing was saved."`, recorded list ends with `"ROLLBACK"`),
  `an_insert_that_affects_no_row_is_not_an_error`, `script_engines_send_one_script` (BigQuery kind: one statement
  joined with `";\n"`). `tests/connection_json.rs`: `loads_a_connections_file_written_by_the_mac` (fixture with two
  connections written by the Swift `Store`, one with an unknown field `"futureThing": 1`; load, save, reload: equal,
  and `futureThing` still present), `an_old_file_without_safe_mode_still_loads`.
- [ ] **Step 2:** `cargo test -p base-core` → fails to compile.
- [ ] **Step 3:** Implement the files above. For the fixture, write it by hand from `Store.save` in `Store.swift`
  (pretty-printed, sorted keys, ISO-8601 `modified`, `id` as an upper-case UUID string).
- [ ] **Step 4:** `cargo test -p base-core` → PASS; clippy clean.
- [ ] **Step 5:** Commit `Driver trait, connection settings and the connector the engines plug into`, push the branch
  so wave-1 threads can start from it.

---

## Wave 1 (three threads, in parallel, from the end of wave 0)

Each thread starts by writing its own detailed plan with superpowers:writing-plans from its brief below, the spec
and the Swift files named, then builds it task by task, ports every listed test, and finishes with
`cargo test`, clippy, fmt and a merge into `t3/windows-port-rust`. The brief's file list is the thread's territory;
touching another thread's files needs a note in the merge.

### Core-A: connections, files and secrets
- **Swift:** the rest of `Connection.swift` (URL `apply`, `HostScope`, `PlainText`, `ConnectionTree`, secret binding),
  `Store.swift`, `Portability.swift`, `Folders.swift`, `ReleaseFeed.swift`, `Formats.swift` (Export CSV/TSV/JSON/
  Markdown/xlsx, `Zip`, `Dump`, `BackupTool` with Windows install folders).
- **Rust files:** `connection.rs` (adds), `store.rs`, `secrets.rs` (`SecretVault` trait, `MemoryVault` for tests,
  `CredentialVault` for Windows under `cfg(windows)`, and the macOS keychain only behind a dev feature), `paths.rs`
  (the per-machine paths from the spec: `paths.json`), `portability.rs`, `folders.rs`, `release_feed.rs`
  (asset `Maben-Base-Windows.zip`, `isOnGitHub` unchanged), `formats.rs`, `export.rs`.
- **Tests to port:** from BaseCoreTests: parses_urls, old_saved_connections_still_load, store_round_trips_connections,
  legacy_read_only_and_production_become_safe_modes, secret_box, merge_keeps_newest_and_honours_deletes, the five folder
  tests, csv. From SecurityTests: near_and_far_hosts through forgetting_a_connection_removes_its_secrets except the SSH
  three. From InjectionTests: the backup-tool, file-name, dump and CSV-formula tests, the three release-feed tests.
  From ToolsTests: excel_file_opens, markdown, parses_a_published_release, ignores_drafts…, version_order.
- **Plus:** `secret_box_opens_what_the_mac_sealed` (a fixture sealed by the Swift `SecretBox`: AES-GCM combined =
  12-byte nonce ‖ ciphertext ‖ 16-byte tag, PBKDF2-SHA256 210,000 rounds), and the Review Focus 3 test.

### Core-B: SQL text, dialects and table design
- **Swift:** `Dialect.swift` (quoting, literals, pages, counts, filters, staged-edit SQL), `SQLText.swift`,
  `SQLTools.swift` (lexer, formatter, parameters, aliases, snippets), `Design.swift`.
- **Rust files:** `dialect.rs` (replaces the `statements` stub), `sql_text.rs`, `sql_tools.rs`, `design.rs`.
- **Tests to port:** from BaseCoreTests: the split/statement/write tests, quoting_and_literals, change_set_statements,
  editing_back_to_original_clears_the_change, refuses_updates_without_primary_key, filters, page_query. From
  InjectionTests: backslash, backtick, like escape, only_known_reads_are_reads, a_quote_cant_hide_a_second_statement,
  engines_with_their_own_ways_of_writing, my_sql_accounts_are_quoted_part_by_part. From ToolsTests: postgres_alter,
  my_sql_alter_and_primary_key, nothing_changed_means_no_statements, create_table, problems_stop_the_build,
  enums_from_checks, formatter, parameters, aliases.
- **Plus:** a test that `statements` output for one fixed `ChangeSet` equals, byte for byte, the Swift output for
  each SQL family (expected strings copied from running `swift test` style cases by hand from `Dialect.swift`).

### Core-C: network, TLS and crypto
- **Swift:** `Socket.swift` (stream, TLS switch part-way, `TLSTrust`, `ByteReader`, `Crypto`, `DER`, `TLSOptions.load`,
  `ByteStream`), `HTTP.swift` (the client half; `SQLiteSchema` goes to wave 2), the TDS-7 TLS adapter shape from
  `SQLServer.swift:657+` as a generic "TLS over a framed stream" so the SQL Server thread only frames packets.
- **Rust files:** `net/socket.rs`, `net/tls.rs` (rustls, `rustls-platform-verifier`, own CA, `.p12` client
  certificate, `Require` = no verification), `net/byte_reader.rs`, `net/byte_stream.rs` (trait `ByteStream: Read + Write + Send`),
  `crypto.rs` (sha1, sha256, hmac, pbkdf2, md5, random, RSA-OAEP/PKCS1 for MySQL, RS256 signing), `der.rs`, `http.rs`
  (ureq, blocking, rustls with the same verify rules, redirects only within the same domain).
- **Tests to port:** from WireTests: reading_past_the_end_of_a_message_gives_zeros, reading_more_than_a_message_may_hold_is_refused,
  a_server_cant_keep_the_app_hashing, keys_with_lengths_that_dont_fit_are_refused, verify_sends_nothing_to_a_server_whose_certificate_isnt_trusted,
  the_handshake_checks_the_certificate_before_the_first_write, require_encrypts_without_checking,
  verify_with_your_own_ca_checks_the_name_too, https_checks_the_certificate_unless_require_was_chosen. From
  SecurityTests: a_server_can_only_move_a_session_within_its_own_domain. From ToolsTests: signs_with_pkcs8_key.
  Local TLS servers in tests use rustls with `rcgen` certificates on `127.0.0.1`.
- **Plus:** `an_old_tls_server_gets_a_clear_error` (a server offering only TLS 1.1 → message saying the server
  only speaks an old TLS version that this app doesn't use).

---

**Between waves:** after a wave is merged, this thread mirrors any changes to `Sources/BaseCore` on `main` since the
last catch-up (`git diff <last>..origin/main -- Sources/BaseCore`) into the Rust modules, with tests, before the next
wave starts. The commit names the Swift commit it caught up to.

## Wave 2 (six threads, in parallel, after wave 1 is merged)

Each engine thread replaces its arms in `connector.rs`, adds its module, ports its tests, and adds its engine to
`base-tool`'s smoke list. Server tests read the same `MB_TEST_*` variables as the Swift ones and are skipped without
them; each thread runs them against the Docker commands in `CONTRIBUTING.md` and says which ran in its merge note.

| Thread | Swift | Rust | Tests to port |
|---|---|---|---|
| **SQL wire** | `Postgres.swift`, `MySQL.swift`, `SQLite.swift`, `SQLiteSchema` from `HTTP.swift`, `Admin.swift`, `BaseTool/main.swift` | `postgres.rs`, `mysql.rs`, `sqlite.rs`, `sqlite_schema.rs`, `admin.rs`, `base-tool` (query, schema, format) and the CI SQLite step | round_trip_through_staged_edits (with the Review Focus 4 value), error_keeps_earlier_results, row_limit, a_read_only_sqlite_connection_refuses_writes_itself, sqlite_rebuild_keeps_data, sqlite_simple_changes_dont_rebuild, sql_dump_restores; WireTests' Postgres and MySQL ones; SecurityTests' MySQL clear-password; ServerTests (all six) |
| **Binary wire** | `SQLServer.swift`, `Cassandra.swift` | `sql_server.rs`, `cassandra.rs` | EngineTests test_sql_server, test_cassandra; sql_server_require_and_verify_insist_on_the_whole_session; the noise and rectangle tests for both |
| **Documents and keys** | `Mongo.swift`, `Redis.swift` | `mongo.rs` (BSON, mongosh syntax, SRV), `redis.rs` | EngineTests test_mongo, test_redis; the Mongo and Redis InjectionTests; BSON and Redis WireTests |
| **HTTP and cloud** | `HTTPEngines.swift`, `CloudEngines.swift` | `clickhouse.rs`, `libsql.rs`, `d1.rs`, `snowflake.rs`, `bigquery.rs`, `jwt.rs` | EngineTests test_click_house, test_lib_sql, test_big_query; http_engines_* and a_token_only_goes_to_https_or_nearby |
| **Tools and SSH** | `ToolEngines.swift`, `SSHTunnel.swift` | `tool_process.rs` (`CREATE_NO_WINDOW`), `duckdb.rs`, `oracle.rs`, `tool_finder.rs` (Windows folders), `ssh_tunnel.rs` (Windows OpenSSH, `SSH_ASKPASS_REQUIRE=force`, version check ≥ 8.4) | EngineTests test_duck_db, test_oracle; the sqlplus and DuckDB InjectionTests; the three SSH SecurityTests; Review Focus 5 |
| **App shell** | `main.swift`, `Session.swift`, `Connections.swift`, `Style.swift`, the frame of `Workspace.swift` | `base-app`: `theme.rs` (palette from `Style.swift`), `session.rs` (worker thread, channels, reconnect, canceller), `connections_window.rs`, `workspace.rs` (sidebar, tabs, split view, palette shell), `menus.rs`, `shortcuts.rs` (the table, no Ctrl+Alt), `demo.rs` (the seeded shop database), `install.rs` (offer to install in `%LOCALAPPDATA%\Programs`) | ConnectionListTests, WorkspaceFolderTests (ported against the egui state, not pixels); a headless screenshot test with `egui_kittest` for the Connections window and an empty workspace |

**Testing on the owner's server (srv1972087, Linux, linked in T3).** Wave 2 and 3 threads run there. Engine threads
start their servers with the Docker commands in `CONTRIBUTING.md` and run the `MB_TEST_*` tests for real; the merge
note lists which ran. The app is tested headless: `egui_kittest` snapshot tests for each window, plus a screenshot
of the running app taken inside a Docker container with Xvfb (the `t3` user has Docker but no root), attached to
the thread's report. Every push to a `t3/**` branch on the owner's fork also runs "Build and test (Windows)" on a
real Windows machine; a thread isn't done until that job is green.

The App shell thread works against SQLite (from the SQL wire thread, or `rusqlite` directly until that lands) and
the demo database; its tables open in a placeholder grid that wave 3 replaces.

---

## Wave 3 (five threads, in parallel, after wave 2 is merged)

| Thread | Swift | Rust (in `base-app`) | Proof |
|---|---|---|---|
| **Grid and table tab** | `DataGrid.swift`, `TableTab.swift`, `GridBench.swift` | `grid/` (custom painter, selection, keys, copy/paste, FK arrows, menus, layouts in `layouts.json`), `table_tab.rs` (paging, filters, staged edits, review SQL, counts), `--bench` | DataGridTests ported; `--bench` on a 200-column table under 16.7 ms per frame |
| **SQL editor and query tab** | `SQLEditor.swift`, `QueryTab.swift` | `editor/` (buffer, layout per visible line, highlighting, cursors, completion, snippets, find, undo, IME), `query_tab.rs` (results tabs, parameters, explain, format, load all, pop-out window) | unit tests for buffer edits with several cursors, snippet expansion, statement at cursor; headless screenshot |
| **Structure, values, safety** | `StructureEditor.swift`, `ValueEditors.swift`, `Safety.swift` | `structure.rs`, `value_editors.rs`, `safety.rs` (the single `allow(sql, write)` gate; Windows Hello through `UserConsentVerifier`) | safe-mode tests for every mode, including read-only refusing an unknown statement |
| **Data tools and server** | `DataTools.swift`, `AdminWindow.swift`, palette parts of `Workspace.swift` | `data_tools.rs` (export, import CSV in 500-row chunks, backup and restore, SQL file import), `server_window.rs` (`egui_plot`), `palette.rs` | export round trips; backup through a fake tool on PATH |
| **Settings, sync, updates** | `Daily.swift`, `Updater.swift`, `LiveUpdateTests` | `settings.rs` (`settings.json`), `session_memory.rs` (`open-windows.json`), `sync.rs` (iCloud for Windows folder or a chosen one), `connection_file.rs`, `updater.rs` (Ed25519 public key built in, `Maben-Base-Windows.zip`, rename-aside swap, relaunch), icon in the exe (`winres`), CI artifact zip | UpdaterTests ported (a bad signature, a wrong version and a non-GitHub URL are each refused); sync merge with a file written by the Mac |

**After wave 3:** a whole-branch review by a different model (`code-reviewer`), the catch-up with any Swift changes
since `53a582b`, and the owner's go to open the pull request into `main`. Releasing Windows builds is a later,
separate decision (spec: "Decided by the owner", 2).
