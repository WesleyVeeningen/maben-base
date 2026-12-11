# Maben Base for Windows

The Windows version of Maben Base, in Rust with [egui](https://github.com/emilk/egui). It is being built; the design
is in `docs/superpowers/specs/2026-12-10-windows-port-design.md` and the plan in
`docs/superpowers/plans/2026-12-11-windows-port.md`.

| Crate | What it is |
|---|---|
| `crates/base-core` | `Sources/BaseCore` translated to Rust: the drivers, SQL building, connections, files. No UI. Each module names the Swift file it follows. |
| `crates/base-app` | The app, `Maben Base.exe` |
| `crates/base-tool` | `base-tool`, the command-line tool (`Sources/BaseTool`) |

The version comes from the Mac app's `Info.plist`, so both apps always carry the same number.

## Build and test

Needs Rust (stable; `rust-toolchain.toml` installs the Windows target).

```sh
cd windows
cargo test                         # the core's tests; the ones against real servers are skipped without MB_TEST_* (see CONTRIBUTING.md)
cargo run -p base-app              # the app, on this computer (it runs on macOS too, for development)
cargo run -p base-tool -- --version
```

From a Mac, build the Windows exe with [cargo-xwin](https://github.com/rust-cross/cargo-xwin):

```sh
cargo xwin build --release --target x86_64-pc-windows-msvc
# target/x86_64-pc-windows-msvc/release/base-app.exe
```

Every pull request also builds it on Windows in GitHub Actions ("Build and test (Windows)"), and the run keeps
`Maben Base.exe` and `base-tool.exe` as a download named `maben-base-windows`.

## Rules

The same as for the Mac app (`CONTRIBUTING.md`), plus:

- A change to a Swift file in `Sources/BaseCore` is mirrored in its Rust module; the test that comes with it is
  ported with the same name in snake_case.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass.
