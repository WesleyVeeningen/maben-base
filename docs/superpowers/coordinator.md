# Windows port: coordinator handbook

This file is the coordinator's memory. The coordinator is the T3 thread that runs the waves of the Windows port. It
lives on the owner's server (srv1972087, Ubuntu, user `t3`, repo at `~/maben-base`). It must never depend on the
owner's laptop: everything it needs is in this file, the spec, the plan and GitHub. **Update the "State" and "Log"
sections every time something changes, then commit and push them**, so a fresh session can pick up from here.

- Spec: `docs/superpowers/specs/2026-12-10-windows-port-design.md`, approved by the owner.
- Plan: `docs/superpowers/plans/2026-12-11-windows-port.md`, approved. Waves 0–3, the thread briefs, Global
  Constraints and Review Focus are there.
- The working branch is `t3/windows-port-rust` on the owner's fork, `https://github.com/WesleyVeeningen/maben-base`
  (remote `origin` on the server). The upstream repo `maxbenschop/maben-base` is read-only for the owner: never push
  there, never open pull requests there.

## The owner

- Wesley follows along from a phone. Keep updates short and plain, lead with what changed, and link threads by their
  T3 `link`.
- Logins, tokens and passwords go only through `request_secret`, one field each, asked up front. Never write one into
  a message, a file in the repo, a commit or a log.
- Work headless and open no windows. Screenshots of the app come from a Docker container with Xvfb.
- Model routing (the owner's rule):
  - Engines and anything with auth, TLS or passwords: Opus, xhigh effort.
  - The App shell and other UI: Opus, medium effort (the `ui-builder` profile), using Emil Kowalski's design skills
    (`emil-design-eng`, `apple-design`, `animate`) where they apply.
  - Plain implementation: Sonnet, medium. Tests for existing code: Sonnet, low.
  - Code review: a different model from the one that wrote the code, at high effort.
- Ask the owner before anything irreversible or outward-facing that isn't covered here: releases, pushing anywhere
  but the fork, deleting branches, spending money.

## How a wave runs

1. **Start each thread** of the wave on this server, on a worktree from `origin/t3/windows-port-rust`, with a branch
   named `t3/<wave>-<topic>`. Its brief is the plan's row, plus:
   - this file's "Rules for every thread"
   - "write your own detailed plan with superpowers:writing-plans first, then build test-first"
   - "push your branch to origin when done and reply with the branch, last commit, test counts, rulings and anything
     another thread needs"
2. **Wait for the threads.** Your scheduled task wakes you every 30 minutes; read the threads then.
3. **For each finished branch:**
   - Check that CI on the fork is green for its last push. CI runs on every push to `t3/**`. "Build and test" is
     macOS and Swift, "Build and test (Windows)" is Rust on Windows, and "Rust core (macOS)" is the third. It's the
     only place the Swift app builds, since Swift can't build on Linux.
   - Merge the branch into `t3/windows-port-rust` (`git merge --no-ff`), resolve conflicts, and run
     `cd windows && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` here.
   - Push, and wait for CI on the merge commit.
4. **After the whole wave is merged:**
   - Run one review of the wave's range: a fresh agent on a different model, with the spec, the plan and the plan's
     Review Focus.
   - Fix every Critical and Important finding test-first, then run the suite.
   - Write the deferred Minors into the Log.
   - Mirror any change to `Sources/BaseCore` on upstream `main` since the last catch-up into Rust, with tests
     (`git fetch https://github.com/maxbenschop/maben-base main`).
5. **Report to the owner** in a few lines, then start the next wave.

After Wave 3, stop and ask the owner before opening any pull request or doing anything about releases.

## Rules for every thread

These go into each brief.

- **The Swift code is the behaviour reference.** Port tests use the Swift names in snake_case. User-facing text is
  short, plain and in sentence case.
- **Blocking I/O, no async runtime.** `Driver: Send`, and cancelling goes through a `Canceller`.
- **File paths of a connection** (database file, CA file, client certificate, SSH key) are read with
  `config.path(PathField::…)`, never with the shared fields directly. The shared ones may hold another computer's path.
- **Nothing a server sends may panic the app.** Read through `ByteReader`, check lengths, return `DatabaseError`.
- **The checks before every commit:** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`
  and `cargo xwin build --target x86_64-pc-windows-msvc` (install cargo-xwin with `cargo install cargo-xwin` if
  missing). Every commit ends with a Co-Authored-By line for the model.
- **Engine threads** start real servers with the Docker commands in `CONTRIBUTING.md` and run the `MB_TEST_*`
  tests. The report says which ran.
- **App threads:**
  - add `egui_kittest` snapshot tests for every window
  - take a screenshot of the running app in a Docker container with Xvfb
  - eframe is 0.38: `run_ui_native` and `App::ui(&mut Ui)`
- **Swift can't be built on this server.** A thread that changes Swift keeps it small and careful, and the macOS CI
  job is the proof.

## Decisions so far

- **Owner's decisions:** egui; translate BaseCore file by file; free Ed25519 signature for Windows updates; no
  Windows release until the owner decides; separate threads per part, on this server.
- **Wave 0:**
  - The version comes from `Info.plist` through `build.rs`.
  - eframe 0.38; rustfmt width 120.
  - `Insert.values` is a `BTreeMap`; ports are `i64`.
  - The Windows Hello title is "Windows Hello before writes".
- **Wave 1:**
  - TLS uses ring.
  - A self-signed server certificate in the CA file is trusted when the server presents exactly that certificate.
  - HTTP redirects stay on the same host. The Wave 3 updater needs its own download path, because GitHub release
    assets redirect elsewhere.
  - `paths.json` holds this computer's paths.
  - Credential Manager targets are `gg.maben.base/<account>`.
  - Core-B's Mongo/Redis dialect paths are `unimplemented!()` until the "Documents and keys" thread replaces them
    all. Wave 2 must leave none behind.
  - The Mac app has a bug: URL passwords are percent-decoded twice. It is reported to the owner and not fixed.
- **Review of Waves 0+1, fixed** (see the "Fixes from the review" commit):
  - a COMMIT that fails is rolled back
  - TLS reads this computer's paths
  - connections load one entry at a time, and a list that can't be read is never overwritten
  - Credential Manager handles null buffers, and a Windows-only test covers it
- **Deferred minors from that review:**
  - The `.insertOne(` exemption also applies to SQL.
  - The HTTP timeout covers the whole request, not idle time.
  - The release-notes parser has no depth or size limit.
  - `sqlite://C:/…` hosts aren't handled.
  - The data folder has no fallback without `APPDATA`.
  - TLS error text is wrong under Require.
  - Certificates are re-read on cancel.
  - `statements()` uses a lot of memory.
  - ZIP files over 4 GiB aren't handled.
  - A relative PATH is searched for `pg_dump`.
  - `COM0`/`LPT0` aren't refused as file names.
  - Proxies aren't supported.

## State (keep this current)

- **Branch:** `t3/windows-port-rust`. 189 Rust tests pass on macOS. CI now runs on `t3/**` pushes.
- **Waves 0 and 1:** done, merged and reviewed.
- **Running on this server since 2026-12-15:** the threads below, each meant to reply with a `git format-patch`
  (they were started before this server could push). To take one in:
  - apply its patch with `git am` on a branch named after the thread
  - push it and let CI test it, Swift included
  - merge it, and move its board issue to "In Review"

  | Thread | Branch | Board issue |
  |---|---|---|
  | Linux test run | `t3/vps-test-run` | none (no changes, report only) |
  | MB-26: SQLite rebuild keeps child rows and triggers | `t3/mb-26-sqlite-rebuild` | MB-26 |
  | MB-27: Swift quotes before a combining mark | `t3/mb-27-combining-quotes` | MB-27 |
  | MB-28: MySQL RSA key fetch leaks the password | `t3/mb-28-mysql-rsa` | MB-28 |
  | MB-29: updater hardening | `t3/mb-29-updater-hardening` | MB-29 |

  - The board belongs to the owner's laptop project (`f473e3e3-5255-4bcb-ad49-0450ec120360`), so it can only be
    updated while the laptop is online. When it can't be reached, note the move in the Log and do it later.
  - If one of these worktrees still has its commits when its thread ends, you can also push the branch straight
    from its worktree.
- **Next:** Wave 2 (six threads, see the plan), once the five above are in and CI is green.

## Log (newest last)

- 2026-12-15: the coordinator moved from the owner's laptop to this server.
