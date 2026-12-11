# Maben Base for Windows: design

Date: 2026-12-10 · Status: approved by the owner

## Intent

Maben Base is a macOS-only database client: 22,500 lines of Swift, of which `Sources/BaseCore` (about 10,000 lines,
no UI) holds the 14 engine drivers and everything around them, and `Sources/Base` (about 8,000 lines, AppKit and
SwiftUI) is the app. The owner wants a native Windows version, written in Rust, with **all 14 engines**, reusing as
much of BaseCore as possible. The UI toolkit is **egui** (picked by the owner over Tauri and Slint, to keep the whole
app in Rust and keep the grid fast).

## Goals

- A Windows 10/11 (x64) app, `Maben Base.exe`, that does what the Mac app does: the same 14 engines, connections,
  browse and edit, structure editor, query editor, data tools, server window, safety, settings, self-update.
- BaseCore translated file by file into a Rust library with the same behaviour, held to it by the same tests.
- Files the two apps exchange stay compatible: a connections export from the Mac imports on Windows and back, and
  both can share one sync file.
- The same data-safety rules as `CONTRIBUTING.md` ("Rules that keep data safe"), each with a test.

## Non-goals (this project)

- Changing the Mac app or its release. `Sources/`, `ship.sh`, `release.sh`, `publish.sh` stay as they are, except
  where the Windows download is added to a release (last phase, see Release).
- Linux, and Windows on ARM64. egui and the core would allow both later; nothing here should make them harder.
- Unix-socket connections (a host starting with `/`). On Windows these give a clear error.
- New features the Mac app doesn't have.

## Anti-goals (a failure even if it works)

- A Windows app that writes differently from the Mac app: other SQL for the same edit, a skipped "row not found"
  check, a read-only connection that can write. The core is a translation, not a reinterpretation.
- A grid with a widget per cell or row, or one that misses the 16.7 ms frame on a wide table.
- A generic "egui demo" look. It uses the Maben Base palette and type from `Style.swift`.
- Taking over the screen while developing or testing (the owner works headless; see their global instructions).

## Approaches considered

| | Approach | Trade-off | |
|---|---|---|---|
| UI | **egui (eframe)** | All Rust, one exe, the grid paints its own cells like the Mac one; the SQL editor (several cursors, completion, snippets) must be written by hand; looks custom, not native | **Chosen** |
| UI | Tauri + web UI | Best-looking, a code editor for free; half the app in TypeScript, depends on WebView2 | Rejected: not "Rust if possible" |
| UI | Slint | Closer to native; weaker big tables and rich text editing | Rejected |
| Core | **Translate BaseCore to Rust, keep the hand-written wire protocols** | Same behaviour and tests as the Mac app; more code to write than using crates | **Chosen** ("reuse what you can from BaseCore") |
| Core | Replace drivers with crates (tokio-postgres, tiberius, mongodb, …) | Less code; different behaviour, async everywhere, no shared tests | Rejected |
| Core | Run the Swift BaseCore on Windows and call it from Rust | Literal reuse; BaseCore depends on Security, CryptoKit, Network, CommonCrypto, and Swift-on-Windows plus FFI is fragile | Rejected |

## Layout in the repo

A Cargo workspace in `windows/`, next to the Swift package:

```
windows/
  Cargo.toml              workspace
  crates/base-core/       the translated BaseCore (library, no UI), builds and tests on macOS and Windows
  crates/base-app/        the egui app, "Maben Base.exe" (builds on macOS too, for development)
  crates/base-tool/       the command-line tool: query, schema, ssh, format (same as Sources/BaseTool)
  README.md               how to build, test, run, cross-compile
```

Development happens on the owner's Mac: `cargo test` runs the core tests natively, `cargo xwin build --target
x86_64-pc-windows-msvc` cross-compiles the exe (cargo-xwin and the Windows targets are installed). A Windows CI job
is the proof that it builds and passes tests on Windows.

## The core (`base-core`)

**One Rust module per Swift file**, same names (`postgres.rs`, `my_sql.rs` → `mysql.rs`, `sql_server.rs`, `mongo.rs`,
`dialect.rs`, `design.rs`, `sql_text.rs`, `sql_tools.rs`, `formats.rs`, `folders.rs`, `portability.rs`, …). Functions
keep their names in snake_case and their comments, so a reader can put the two side by side. When the Swift code
changes later, the Rust module is the place to mirror it.

**Same shapes:** `Driver` becomes a trait with the same methods (`execute`, `execute_typed`, `apply`, `cancel`,
`close`, `databases`, `use_database`, `schemas`, `objects`, `columns`, `indexes`, `definition`, `foreign_keys`,
`estimated_count`, plus `run_as_unit`). `QueryResult`, `ResultColumn`, `Row`, `DatabaseError` (message + detail),
`DBObject`, `TableRef`, `ColumnInfo`, `IndexInfo`, `ForeignKeyInfo`, `EditorKind`, `ConnectionConfig`, `Dialect`,
`Filter`, `ChangeSet`, `TableDesign` carry over. Values stay text both ways, binary as `0x…` hex.

**Blocking, not async.** The Swift drivers are blocking and used from one thread at a time, with `cancel()` callable
from another. The Rust ones are the same: `Driver: Send`, `cancel(&self)` safe from any thread (a cancel handle, as
each engine does it today: a second connection for Postgres/MySQL `KILL QUERY`, an attention packet for TDS, …). No
tokio.

**Where the Mac used Apple libraries, a crate stands in** (a deliberate exception to "no dependencies"; the drivers
themselves stay hand-written):

| Swift | Rust |
|---|---|
| `Socket` (InputStream/OutputStream) + `TLSSession` (SecureTransport) + `NWStream` (Network.framework) | `std::net::TcpStream` + `rustls`, verification through `rustls-platform-verifier` (the Windows certificate store) or the user's CA file; one stream type that can switch to TLS part-way, and TDS 7's TLS-inside-packets |
| CryptoKit / CommonCrypto (SHA-1/256, HMAC, PBKDF2, MD5, AES-GCM, RSA for MySQL `caching_sha2` and JWT RS256) | RustCrypto crates (`sha1`, `sha2`, `hmac`, `pbkdf2`, `md-5`, `aes-gcm`, `rsa`), `getrandom` |
| Client certificate `.p12` | a PKCS#12 reader (`p12-keystore` or equivalent) into rustls |
| URLSession (`HTTP.swift`, ClickHouse, libSQL, D1, Snowflake, BigQuery, update feed) | `ureq` with rustls, blocking |
| System SQLite | `rusqlite` with the `bundled` feature |
| `Compression` (Excel's ZIP) | `flate2` (the small ZIP writer itself is ported) |
| JSON (Codable) | `serde`/`serde_json`, with field names matching the Swift JSON exactly |
| Keychain (`Store.swift` `SystemKeychain`) | Windows Credential Manager through the `windows` crate (or `keyring`), behind the same `SecretVault` trait; target names `gg.maben.base/<account>` with the same host/port/user binding |
| `Process` (ssh, sqlplus, duckdb, pg_dump, mysqldump) | `std::process::Command`, `CREATE_NO_WINDOW`, so no console window flashes |

**Windows specifics inside the core:**
- SSH: Windows' own OpenSSH (`%SystemRoot%\System32\OpenSSH\ssh.exe`, or `ssh` on PATH), so `~/.ssh/config`, the
  agent and jump hosts work as in a terminal. The password or passphrase reaches ssh through `SSH_ASKPASS` with
  `SSH_ASKPASS_REQUIRE=force`, pointing at the app's own exe in an askpass mode. Never on the command line, never in
  a file another user can read.
- `ToolFinder` / `BackupTool`: look for `sqlplus.exe`, `duckdb.exe`, `pg_dump.exe`, `mysqldump.exe`,
  `mariadb-dump.exe` on PATH and in their usual install folders (`C:\Program Files\PostgreSQL\<n>\bin`,
  `C:\Program Files\MySQL\MySQL Server <n>\bin`, `C:\Program Files\MariaDB <n>\bin`, Instant Client folders).
- `Store`: data in `%APPDATA%\Maben Base\` (same file names: `connections.json`, `tools.json`, `history-<id>.json`,
  `queries-<id>.json`, `folders-<id>.json`, `snippets.json`, `open-windows.json`, `collapsed-groups.json`).
  `MABEN_BASE_DATA` works in debug builds only, as on the Mac. What the Mac keeps in `UserDefaults` goes into
  `settings.json` (same key names) and grid layouts into `layouts.json`.

**Tests.** `Tests/BaseCoreTests` is ported test by test into `crates/base-core/tests/` (BaseCore, Engine, Injection,
Security, Tools, Wire, Server). Server tests read the same `MB_TEST_*` variables and are skipped without them. A test
fixture that is JSON written by the Mac app (a connections export, a sync file) checks compatibility both ways.

## The app (`base-app`)

eframe with the wgpu or glow backend. The app keeps the Mac app's structure and names, mapped to egui:

- **Threading** (`Session`): one worker thread per open connection, fed by a channel; every database call runs there
  and comes back to the UI through a result channel plus `ctx.request_repaint()`. `cancel()` goes straight to the
  driver's cancel handle from the UI thread. "Connection lost" reconnects on the next call, as on the Mac. The server
  window has its own Session.
- **Windows:** the Connections window, one workspace window per connection (egui deferred viewports), Settings, the
  server window, and pop-out result windows. The Mac's "connections as tabs in one window" setting becomes
  connections as tabs in the workspace window.
- **Menus:** a menu bar inside each window (File, Edit, Query, View, Help) with the same items as `main.swift`.
- **Shortcuts:** ⌘ becomes Ctrl and ⌥ becomes Alt, with these Windows conventions: Ctrl+Enter runs the statement at
  the cursor, Ctrl+Shift+Enter and F5 run everything, F5 elsewhere refreshes. **No Ctrl+Alt combinations**: on many
  European layouts (Dutch included) Ctrl+Alt is AltGr and types characters. Each Mac shortcut that used ⌥⌘ gets a
  Ctrl+Shift or function-key equivalent; the builder writes the full table and it goes in the README.
- **Workspace:** sidebar (Items / Queries / History, search, nested folders, context menu), tab strip, split view,
  row inspector, palette (Ctrl+P objects and saved queries, Ctrl+K databases), sheets (new table, new view, backup,
  export database, snippets) as modal panels.
- **Data grid:** custom painted with egui's painter, virtual rows and columns, no widget per cell or row, as
  `DataGrid.swift`: cell-range selection, keyboard movement, edit on Enter, copy/paste blocks, foreign-key arrows,
  cell and header menus, pink/red/green staged edits, column layout remembered per table. `--bench` prints the work
  per frame, like the Mac's.
- **SQL editor:** a custom egui widget, not `TextEdit`: highlighting from the ported `SQLLexer` (skipped above 400k
  characters), several cursors (Alt+click, Ctrl+D), completion popup (keywords, tables, columns, alias-aware),
  snippets with Tab placeholders, auto-indent, find, undo/redo, IME input.
- **Value editors:** text, JSON (format and check), date and date-time picker, time, boolean, number, binary (size,
  image preview, load and save), choice.
- **Server window:** processes, users and permissions, live metrics with charts from `egui_plot`.
- **File dialogs:** native Windows dialogs through `rfd`. Confirmations and prompts are modal egui dialogs.
- **Look:** the palette and components from `Style.swift` (Base pink `#FF5CA8`), light, dark or follow Windows. The
  app icon from `Resources/AppIcon.icon/Assets/mark.svg`, embedded in the exe.
- **Demo and flags:** `--demo` with the same flags as the Mac app (the seeded shop database, `--open=`, `--query=`,
  `--sheet=`, `--server=`, `--bench`, …); `--url=`/`--also=`/`--query=` in debug builds only.

**Mac features and their Windows version:**

| Mac | Windows |
|---|---|
| Keychain | Credential Manager |
| Touch ID / Mac password before writes (`authenticate` safe mode) | Windows Hello (`UserConsentVerifier`: face, fingerprint or PIN). Without Hello set up, it says so and doesn't write |
| iCloud Drive sync (`~/Library/Mobile Documents/.../Maben Base/connections.json`) | The same file in iCloud for Windows (`%USERPROFILE%\iCloudDrive\Maben Base\`), so a Mac and a PC share connections; Settings can point it at another synced folder (OneDrive, Dropbox) |
| Native window tabs | Tabs inside the workspace window |
| Swift Charts | `egui_plot` |
| `NSAlert`, open/save panels | egui modals, `rfd` |
| Updater (Developer ID, notarization, `ditto`, Trash, `osascript` for root) | See Updates |

## Updates

Same rhythm as the Mac (at start, every 6 hours, on wake; `updates.autoCheck` / `updates.autoInstall`), from the same
GitHub releases (`ReleaseFeed`), with a Windows asset name. The app installs per user in
`%LOCALAPPDATA%\Programs\Maben Base\`, so updating never needs an administrator. It downloads the zip, verifies it
(see open question 1), unpacks next to the running exe, renames the running exe aside (Windows allows that), moves
the new one in, and relaunches when no workspace is open or on quit, as on the Mac. The download only comes from this
repository's releases on github.com.

## Release

Last phase. The Windows build is made by a GitHub Actions `windows-latest` job (the Mac can cross-compile, but the
signed release build should come from CI). It is attached to the same GitHub release as the Mac download, with the
same version number. How that hooks into `ship.sh`/`publish.sh` is decided in that phase, with the owner; until
then nothing about releasing changes.

## CI

`.github/workflows/ci.yml` gets a second job, "Build and test (Windows)", on `windows-latest`: `cargo build`
(debug and release), `cargo test`, `cargo clippy -D warnings`, and `base-tool` against a SQLite file, mirroring the
Mac job. Whether it becomes a required check on `main` is the owner's call.

## Build order

Each step ends with tests passing and something runnable.

1. Workspace, CI job, core model types, `Dialect`, `SQLText`, `SQLTools`, `Design`, `Folders`, `Formats`,
   `Portability`, `ReleaseFeed`, with their tests.
2. Socket + TLS + crypto, then Postgres, MySQL, SQLite, `base-tool` (query, schema, format). First end-to-end: the
   tool runs SQL against Docker servers.
3. The other 11 engines, each with its tests: SQL Server, Mongo, Redis, Cassandra, ClickHouse, libSQL, DuckDB,
   Oracle, D1, Snowflake, BigQuery. SSH tunnel.
4. App shell: Store, secrets, Connections window, Session, workspace with sidebar and tabs, the grid (bench it), table
   tab with paging, filters, staged edits and save.
5. Query tab and the SQL editor, structure editor, value editors, safety (including Windows Hello).
6. Data tools (export, import, backup), server window, palette, split view, settings, session restore, sync.
7. Updater, icon, installer zip, release job.

## Calls made while reviewing the design (the owner can overrule)

- **Starting point and keeping up.** The port follows Maben Base 0.4 (commit `53a582b`). At the end of each build
  step, the changes to `Sources/BaseCore` since the last catch-up are mirrored in Rust before the next step starts.
  Mac pull requests don't have to touch the Rust code during the port. Once the Windows app is released,
  `CONTRIBUTING.md` asks core changes to update both.
- **TLS on old servers.** `rustls` only speaks TLS 1.2 and 1.3, so servers that only speak TLS 1.0/1.1 (unpatched
  SQL Server 2008–2014, very old MySQL) won't connect from Windows, while the Mac still reaches them. The error says
  exactly that and the README lists it. Adding Windows' own TLS (Schannel) for those servers is a later option.
- **Paths that belong to one machine.** `filePath`, `caFile`, `clientCertFile` and `sshKeyPath` are kept per machine
  on Windows, in `paths.json` next to `tools.json`, as the Mac already does with `localToolPath`. Synced and imported
  connections bring their paths only as a starting value. A path changed on Windows never syncs back, and never
  changes `modified`. The secret binding uses this machine's path, so a password saved on Windows matches the
  Windows file.
- **Where the app lives.** Started from anywhere else (a download folder, say), the app offers once to install itself
  in `%LOCALAPPDATA%\Programs\Maben Base\` with a Start menu entry. It updates itself only from there, as the Mac
  app only updates in `/Applications`.
- **SSH with a password or passphrase** needs OpenSSH 8.4 or later (`SSH_ASKPASS_REQUIRE`). Windows 11 ships that;
  on an older ssh the app says so and SSH keys through the agent still work. No ssh is bundled.
- **Supported:** Windows 10 (22H2) and Windows 11, x64.

## Decided by the owner

1. **Update signature: a free Ed25519 key.** Each Windows release zip is signed at release time with a private key
   only the owner holds (kept out of the repo; a GitHub Actions secret for the release job). The public key is built
   into the app, and the updater installs nothing whose signature doesn't check, on top of the version and
   github.com checks. No Authenticode for now, so Windows shows "unknown publisher" on first download; paid signing
   can be added later without changing this.
2. **Release: later, when ready.** Until the Windows app is done, every push builds a Windows zip as a GitHub Actions
   download for testing. Releases stay Mac-only and `ship.sh`/`publish.sh` stay untouched in this project. Shipping
   Windows with a release is a later change: `ship.sh` then waits for the Windows build, because both apps read
   GitHub's single "latest release" and releases can't be changed once published.
3. **Parallel work in separate T3 threads.** After the shared foundation (build step 1 and the socket/TLS/crypto
   layer of step 2) is merged into the `t3/windows-port-rust` branch, independent work runs in separate threads,
   each on its own branch from that one, and comes back by merge. The engines split into groups (for example: wire
   SQL engines, document and key-value engines, HTTP and cloud engines, tool engines plus SSH), and UI parts that
   don't touch the same files (grid, SQL editor, structure and value editors, server window) run side by side.

## Left to the builder

The exact shortcut table (within the rules above), crate versions, the egui backend, internal module layout of
`base-app`, how each engine's cancel handle is shaped, and the Windows installer format (portable zip unless the
owner asks for an installer).
