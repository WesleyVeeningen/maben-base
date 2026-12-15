# Core-C: network, TLS and crypto. Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The blocking socket, TLS, `ByteReader`, crypto and HTTP client that every Wave 2 engine reads and writes through, translated from `Socket.swift`, `HTTP.swift` and the TDS 7 TLS adapter.

**Architecture:** One plain `Socket` (std `TcpStream` + a read buffer) that can switch to rustls part-way or from the first
byte, a `FramedTls` that carries the handshake inside a protocol's own packets, `ByteReader` for parsing replies, a
`crypto` module over RustCrypto, a `der` walker, and an `HttpClient` on ureq 3 whose connector is ours, so it uses the
same certificate rules and can be cancelled. No async anywhere.

**Tech Stack:** rustls 0.23 (ring provider, TLS 1.2 + 1.3), rustls-platform-verifier 0.7, rustls-webpki 0.103,
p12-keystore 0.4, ureq 3 (no default features, own connector), url 2, sha1/sha2/hmac/pbkdf2/md-5 (digest 0.11 family),
rsa 0.10 (`pkcs1v15`), getrandom 0.4, base64. Tests: rcgen 0.14 and rustls' server side on `127.0.0.1`.

**Spec:** `docs/superpowers/specs/2026-12-10-windows-port-design.md` ("The core", "Calls made": old TLS servers), the
wave plan `docs/superpowers/plans/2026-12-11-windows-port.md` (section "Core-C"), and the Swift at `53a582b`:
`Sources/BaseCore/Socket.swift`, `HTTP.swift`, `SQLServer.swift:653-736`.

## Global Constraints

- Everything in the wave plan's Global Constraints: Swift names in snake_case, same why-comments, Swift test names in
  snake_case, blocking I/O, `Driver: Send`, `Canceller = Arc<dyn Fn() + Send + Sync>`.
- rustfmt `max_width = 120`. Every commit: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`, and `cargo xwin build --target x86_64-pc-windows-msvc` pass. Commits end with
  `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`.
- Territory: `src/net/`, `src/crypto.rs`, `src/der.rs`, `src/http.rs`, `src/tls_options.rs` (adds), `tests/`, own lines
  in `src/lib.rs` and the `Cargo.toml`s.
- User-facing text copied from the Swift strings; new ones are short plain sentences.
- TLS Verify: nothing of ours is written before the certificate is checked. Require (and Prefer, Off on a socket)
  never checks. HTTPS checks in every mode but Require.
- rustls only speaks TLS 1.2 and 1.3: a server that only offers 1.0/1.1 gets "The server only speaks an old TLS
  version that this app doesn't use."
- No crate pulls in aws-lc (it doesn't cross-compile with xwin without cmake and nasm): ring everywhere.

## Review Focus

1. **A user's "CA file" that is the server's own self-signed certificate** (made with `openssl req -x509`, which marks
   it CA:TRUE). The Mac accepts it; webpki refuses a CA certificate as a server certificate. Expected: accepted when the
   server presents exactly that certificate and it is valid for the name and date. Test:
   `verify_with_your_own_ca_checks_the_name_too` (Task 3) uses exactly such a certificate, as the Swift test does.
2. **Cancelling from another thread while a read is blocked** (socket and HTTP). Expected: the read returns an error at
   once, nothing panics. Tests: `a_shutdown_handle_stops_a_blocked_read` (Task 2), `cancel_stops_a_request_in_flight`
   (Task 5).
3. **A redirect to another server** carries the token. Expected: not followed, the 3xx comes back as it is. Test:
   `redirects_stay_on_the_same_server` (Task 5).
4. **A server that sends plain bytes right after agreeing to TLS.** Expected: "The server sent data before TLS
   started." and the socket is closed. Test: `plain_bytes_before_tls_end_the_connection` (Task 3).
5. **A server that only speaks TLS 1.0/1.1**, either answering with a TLS 1.1 ServerHello or with a protocol_version
   alert. Expected: the clear old-TLS error for both. Test: `an_old_tls_server_gets_a_clear_error` (Task 3).

---

### Task 1: Bytes, crypto and DER

**Files:**
- Create: `windows/crates/base-core/src/net/mod.rs`, `src/net/byte_reader.rs`, `src/crypto.rs`, `src/der.rs`
- Modify: `src/lib.rs` (`pub mod net; pub mod crypto; pub mod der;`), `crates/base-core/Cargo.toml`
- Test: `tests/wire.rs` (ParserTests part), `tests/crypto.rs`

**Interfaces — Produces:**
- `net::ByteReader` (owns `Vec<u8>`): `new(Vec<u8>)`, `pos() -> usize`, `set_pos(i64)` (clamped to `0..=len`),
  `at_end()`, `remaining()`, `byte() -> u8`, `int16_be() -> i16`, `int32_be() -> i32`, `int_le(n: i64) -> u64`,
  `c_string() -> String` (lossy UTF-8), `take(n: i64) -> &[u8]`, `rest() -> &[u8]`, `bytes() -> &[u8]`.
  Past the end: zeros and empty slices, exactly as Swift.
- `net::BytesOut` trait on `Vec<u8>`: `append_int32_be(i32)`, `append_int16_be(i16)`, `append_c_string(&str)`,
  `append_le(u32, bytes: usize)`.
- `crypto`: `sha1`, `sha256`, `md5_hex`, `hmac_sha1`, `hmac_sha256(key, data)`, `MAX_PBKDF2_ROUNDS = 10_000_000`,
  `pbkdf2_sha256(password, salt, iterations: i64) -> DbResult<Vec<u8>>` (32 bytes), `pbkdf2_sha1(..)` (20 bytes),
  `xor`, `random_bytes(n)`, `base64url(&[u8]) -> String`, `pem_der(&str) -> Option<Vec<u8>>`,
  `rsa_encrypt_oaep_sha1(public_key_pem: &str, data) -> DbResult<Vec<u8>>` (SPKI or PKCS#1 key),
  `RsaKey::from_pem(&str) -> DbResult<RsaKey>`, `RsaKey::sign_rs256(&[u8]) -> DbResult<Vec<u8>>`,
  `RsaKey::fingerprint() -> String` (`SHA256:` + base64 of the SPKI DER).
- `der::Der`: `new(&[u8])`, `enter(tag) -> bool`, `element(tag) -> Option<Range<usize>>`; `der::pkcs1_range(spki)`
  (MySQL's `pkcs1Range`), `der::pkcs1_private_key(der) -> Vec<u8>` (JWT's `pkcs1`).

- [ ] **Step 1: Write the failing tests**: `reading_past_the_end_of_a_message_gives_zeros` (the Swift assertions one for
  one), `a_server_cant_keep_the_app_hashing` (2e9, 0, -1 rounds refused for both PBKDF2s; `password`/`salt`/2 →
  `ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43`; empty password → 32 bytes),
  `keys_with_lengths_that_dont_fit_are_refused` (the six `pkcs1Range` cases, `[0x30,0x82,0xFF]` and `[]` handed back),
  `signs_with_pkcs8_key` (a 2048-bit key made with `rsa` in the test, written as PKCS#8 PEM; three parts; signature
  verifies with `PublicKey::pkcs1v15_verify::<Sha256>`; fingerprint equals SHA-256 of `rsa`'s own SPKI encoding),
  plus known-answer tests: `hashes_match_known_answers` (SHA-1/256 of "abc", MD5 hex, HMAC-SHA256 RFC 4231 case 2,
  PBKDF2-SHA1 RFC 6070 case 2), `oaep_round_trips_with_mysqls_key_format` (SPKI and PKCS#1 PEM both encrypt; the
  private key decrypts), `byte_writer_matches_swift`.
- [ ] **Step 2:** `cargo test -p base-core` → fails to compile.
- [ ] **Step 3:** Implement. PBKDF2 uses the `pbkdf2` crate (empty passwords are fine there, so Swift's fallback
  loop isn't needed). `RsaKey::from_pem`: refuse text containing `ENCRYPTED` or that isn't base64 with "The private
  key can't be read." / "It must be an unencrypted PEM key (BEGIN PRIVATE KEY)."; parse `pkcs1_private_key(der)` as
  PKCS#1, error "The private key can't be used.". Fingerprint builds the SPKI by hand as `JWT.fingerprint` does.
- [ ] **Step 4:** Tests pass; fmt, clippy, xwin build.
- [ ] **Step 5:** Commit `Bytes, crypto and DER for the Windows core`.

### Task 2: The plain socket

**Files:**
- Create: `src/net/socket.rs`, `src/net/byte_stream.rs`
- Test: `tests/wire.rs`, `tests/support/mod.rs` (`FakeServer`: one connection, a script, records what arrived;
  `within(secs, work)`)

**Interfaces — Produces:**
- `net::MAX_MESSAGE: usize = 1 << 30`, `net::DEFAULT_TIMEOUT = 10 s`.
- `Socket::connect(host: &str, port: i64) -> DbResult<Socket>`, `Socket::connect_with_timeout(host, port, Duration)`.
  Port outside 1…65535 → "\(port) isn't a port number." / "Ports go from 1 to 65535."; a host starting with `/` →
  "Unix socket connections aren't supported on Windows."; timeout → "Connecting to h:p timed out."; refused →
  "Couldn't connect to h:p." with the OS text. `[::1]` brackets are stripped. TCP_NODELAY on.
- `write(&mut self, &[u8])`, `read(&mut self, count: usize) -> DbResult<Vec<u8>>` (count > `MAX_MESSAGE` →
  `malformed_reply("A message of N bytes.")`), `read_byte()`, `close()`, `is_closed()`, `host()`.
- `ShutdownHandle` (`Clone + Send + Sync`): `shutdown(&self)`, `canceller(self) -> Canceller`;
  `Socket::shutdown_handle() -> DbResult<ShutdownHandle>` (a `try_clone` of the stream and a shared closed flag, so
  the blocked read says "The connection was closed." rather than "lost").
- `trait ByteStream: Send { write, read, read_byte, close, shutdown_handle }` with Swift's names; implemented by
  `Socket` (and `FramedTls` in Task 4). It does not extend `std::io::Read + Write` (ruling: the names would clash).

- [ ] **Step 1: Write the failing tests**: `reading_more_than_a_message_may_hold_is_refused` (`read(usize::MAX)`,
  `read(MAX_MESSAGE + 1)`, ports 0 and 70_000), `reads_what_the_server_sent_across_several_packets`,
  `a_shutdown_handle_stops_a_blocked_read` (read blocks, another thread calls `shutdown`, the read fails within 2 s
  with "The connection was closed."), `a_unix_socket_path_says_it_isnt_supported`, `a_closed_port_says_so`.
- [ ] **Step 2:** fails to compile. **Step 3:** implement. **Step 4:** pass; fmt, clippy, xwin.
- [ ] **Step 5:** Commit `A blocking socket the engines read through`.

### Task 3: TLS on the socket, and loading the CA and client certificate

**Files:**
- Create: `src/net/tls.rs`
- Modify: `src/tls_options.rs` (adds `load`, `certificates`, `identity`), `src/net/socket.rs`
- Test: `tests/tls.rs`, `tests/support/mod.rs` (`TlsServer` on rustls: a CA and leaf for `localhost` from rcgen, or a
  single self-signed CA:TRUE certificate as Swift's test makes; answers like `openssl s_server -quiet`, or `-www`;
  optional client-certificate requirement), `OldTlsServer` written by hand.

**Interfaces — Produces:**
- `TlsOptions::load(config: &ConnectionConfig, certificate_password: Option<&str>) -> DbResult<TlsOptions>`: mode,
  `~`-expanded paths, and the files read once so a bad file fails here ("The CA file can't be read.", "The CA file has
  no certificates in it.", "The client certificate can't be read.", "The client certificate couldn't be opened." with
  "The .p12 password is wrong." or the openssl hint).
- `tls_options::certificates(&[u8]) -> Vec<CertificateDer<'static>>` (PEM with one or more, or DER).
- `TlsOptions::identity(&self) -> DbResult<Option<(Vec<CertificateDer>, PrivateKeyDer)>>`.
- `net::tls::client_config(options: &TlsOptions, verify: bool, alpn: &[&[u8]]) -> DbResult<Arc<ClientConfig>>`:
  ring provider, TLS 1.2 + 1.3; verify with a CA file → webpki against those roots only, plus "pinned": the server's
  certificate is byte-for-byte one in the CA file and valid for the name and today; verify without → platform verifier;
  no verify → accepts any certificate but still checks the handshake signatures.
- `net::tls::trust_error(host, reason) -> DatabaseError` ("The server's TLS certificate isn't trusted for \(host)." +
  the Swift detail), `net::tls::old_tls_error()`.
- `Socket::start_tls(&mut self, options: &TlsOptions) -> DbResult<()>` and
  `start_tls_with_alpn(options, alpn: &[&[u8]])`: refuses buffered plain bytes, runs the whole handshake (certificate
  checked inside it when `mode == Verify`), closes the socket on any failure. `is_encrypted()`, `peer_verified()`.
- `Socket::connect_tls(host, port, options, alpn) -> DbResult<Socket>`: TLS from the first byte.

- [ ] **Step 1: Write the failing tests** (Swift names): `the_handshake_checks_the_certificate_before_the_first_write`,
  `require_encrypts_without_checking`, `verify_with_your_own_ca_checks_the_name_too` (self-signed CA:TRUE certificate
  for `localhost`, as Swift), `verify_sends_nothing_to_a_server_whose_certificate_isnt_trusted` (TLS from the first
  byte, then a driver-style `AUTH secret`: refused before anything is written, the server never sees the secret);
  and `an_old_tls_server_gets_a_clear_error` (TLS 1.1 ServerHello, and a protocol_version alert),
  `plain_bytes_before_tls_end_the_connection`, `verify_with_a_ca_and_a_server_certificate_it_signed`,
  `a_client_certificate_from_a_p12_is_presented` (server requires it), `a_wrong_p12_password_says_so`,
  `ca_files_hold_pem_or_der`, `alpn_is_offered_when_asked`.
- [ ] **Step 2:** fail. **Step 3:** implement. **Step 4:** pass; fmt, clippy, xwin.
- [ ] **Step 5:** Commit `TLS for the socket: verify, your own CA, client certificates`.

### Task 4: TLS over a framed stream (TDS 7)

**Files:**
- Create: `src/net/framed_tls.rs`
- Test: `tests/tls.rs` (a server that speaks a toy framing: 2-byte length + payload during the handshake only)

**Interfaces — Produces:**
- `trait Framing { fn send(&mut self, socket: &mut Socket, flight: &[u8]) -> DbResult<()>; fn receive(&mut self, socket: &mut Socket) -> DbResult<Vec<u8>>; }`
- `FramedTls::start(socket: Socket, host: &str, options: &TlsOptions, framing: &mut dyn Framing) -> DbResult<FramedTls>`:
  handshake flights go through `framing`, each of our flights as one message; afterwards TLS records go straight on
  the wire. `end_tls(&mut self)`: plain again from here (TDS "login only" encryption), no close_notify.
  `is_encrypted()`, `peer_verified()`, `socket(&mut self) -> &mut Socket`. Implements `ByteStream`.

- [ ] **Step 1:** tests `tls_over_a_framed_stream_wraps_only_the_handshake` (echo through TLS),
  `a_framed_handshake_checks_the_certificate_first` (Verify against an untrusted server: error, the login text never
  arrives), `end_tls_goes_back_to_plain_text`.
- [ ] **Step 2-4** as above. **Step 5:** Commit `TLS inside a protocol's own packets, for SQL Server`.

### Task 5: HTTP client

**Files:**
- Create: `src/http.rs`
- Test: `tests/http.rs` (TlsServer in `www` mode, plain HTTP fake servers)

**Interfaces — Produces:**
- `HttpClient::new(tls: TlsOptions, host: &str)`, `MAX_BODY = MAX_MESSAGE`, `set_timeout(Duration)` (600 s default),
  `send(&self, url: &Url, method: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> DbResult<Response>`,
  `json(&self, url, method, headers, body: Option<&serde_json::Value>) -> DbResult<(u16, Option<serde_json::Value>)>`,
  `cancel(&self)`, `canceller(&self) -> Canceller`, `close(&self)`.
- `Response { status: u16, headers: BTreeMap<String, String> (lower-case names), body: Vec<u8> }`, `text()`.
- `base_url(host, port: i64, secure) -> Option<Url>`, `endpoint(host, port, tls: Tls) -> DbResult<Url>`,
  `may_move(from: &Url, to: &Url) -> bool`, `token_endpoint(&str) -> DbResult<Url>`.
- Errors: "Stopped." on cancel, `trust_error` on a refused certificate, "Couldn't reach \(name)." otherwise, an
  oversized body → `malformed_reply("An answer of more than N bytes.")`.
- ureq 3 with our own `Connector` (TCP + rustls from `client_config(options, mode != Require, [])`, the server name
  is `peer_name` when set), redirects off in ureq and followed here only when Swift's rule allows (same host and port,
  and to https or from http), at most 10.

- [ ] **Step 1:** tests `https_checks_the_certificate_unless_require_was_chosen` (Swift's, Prefer/Verify/Off refused,
  Require 200, own CA with `localhost` accepted, `db.example.com` refused),
  `a_server_can_only_move_a_session_within_its_own_domain` (Swift's), `redirects_stay_on_the_same_server`,
  `cancel_stops_a_request_in_flight`, `an_answer_too_large_is_refused` (with a small test limit via `set_max_body`),
  `endpoints_refuse_plain_http_to_far_servers`.
- [ ] **Step 2-4** as above. **Step 5:** Commit `HTTP client with the same certificate rules`.

---

Rulings are listed in the thread's final report.
