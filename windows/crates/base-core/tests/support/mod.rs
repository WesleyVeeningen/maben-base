//! Test servers on 127.0.0.1, as in WireTests.swift: for showing the code something no real server would send, and
//! for seeing exactly what it sends.
#![allow(dead_code)]

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use base_core::DatabaseError;

/// One accepted connection, as the server's script sees it.
pub struct Conn {
    pub stream: TcpStream,
    seen: Arc<Mutex<Vec<u8>>>,
}

impl Conn {
    /// Reads until `count` bytes have arrived, the client closes, or `timeout` passes.
    pub fn read(&mut self, count: usize, timeout: Duration) -> Vec<u8> {
        let mut out = Vec::new();
        let deadline = Instant::now() + timeout;
        while out.len() < count {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            self.stream.set_read_timeout(Some(left.min(Duration::from_millis(50)))).ok();
            let mut chunk = vec![0u8; (count - out.len()).min(64 * 1024)];
            match self.stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => out.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
                Err(_) => break,
            }
        }
        self.seen.lock().unwrap().extend_from_slice(&out);
        out
    }

    /// Whatever arrives within `timeout`.
    pub fn read_available(&mut self, timeout: Duration) -> Vec<u8> {
        self.read(1 << 20, timeout)
    }

    pub fn write(&mut self, bytes: &[u8]) {
        let _ = self.stream.write_all(bytes);
    }
}

/// A server that takes one connection and runs `script` on it.
pub struct FakeServer {
    pub port: u16,
    seen: Arc<Mutex<Vec<u8>>>,
    thread: Option<JoinHandle<()>>,
}

impl FakeServer {
    pub fn start(script: impl FnOnce(&mut Conn) + Send + 'static) -> FakeServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shared = seen.clone();
        let thread = thread::spawn(move || {
            if let Some(stream) = accept(&listener, Duration::from_secs(10)) {
                let mut conn = Conn { stream, seen: shared };
                script(&mut conn);
            }
        });
        FakeServer { port, seen, thread: Some(thread) }
    }

    /// What the client sent, once the script has run to its end.
    pub fn received(&mut self) -> Vec<u8> {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.seen.lock().unwrap().clone()
    }
}

/// Waits for one connection, at most `timeout`.
pub fn accept(listener: &TcpListener, timeout: Duration) -> Option<TcpStream> {
    listener.set_nonblocking(true).ok()?;
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).ok()?;
                return Some(stream);
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(5)),
            Err(_) => return None,
        }
    }
    None
}

/// Runs `work` off the test's thread and fails instead of hanging when the code waits for ever.
pub fn within<T: Send + 'static>(seconds: u64, work: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx.recv_timeout(Duration::from_secs(seconds)).unwrap_or_else(|_| panic!("still waiting after {seconds} seconds"))
}

/// The message and detail of an error, for checking what it says.
pub fn message<T>(result: &Result<T, DatabaseError>) -> String {
    match result {
        Ok(_) => String::new(),
        Err(e) => format!("{} {}", e.message, e.detail.clone().unwrap_or_default()),
    }
}

pub fn contains(haystack: &[u8], needle: &str) -> bool {
    let n = needle.as_bytes();
    !n.is_empty() && haystack.windows(n.len()).any(|w| w == n)
}

// MARK: TLS

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig, ServerConnection, StreamOwned};

/// Certificates for a test server.
#[derive(Clone)]
pub struct Pki {
    /// What a user would choose as the CA file.
    pub ca_pem: String,
    pub ca_der: CertificateDer<'static>,
    /// What the server presents, and its key (PKCS#8).
    pub chain: Vec<CertificateDer<'static>>,
    pub key: Vec<u8>,
}

fn params(name: &str, ca: bool) -> CertificateParams {
    let mut p = CertificateParams::new(vec![name.to_string()]).unwrap();
    p.distinguished_name.push(DnType::CommonName, name);
    if ca {
        p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyCertSign];
    }
    p
}

impl Pki {
    /// A certificate authority, and a server certificate for `name` that it signed.
    pub fn ca_and_leaf(name: &str) -> Pki {
        let ca =
            CertifiedIssuer::self_signed(params("Maben Base test CA", true), KeyPair::generate().unwrap()).unwrap();
        let key = KeyPair::generate().unwrap();
        let mut leaf = params(name, false);
        leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let cert = leaf.signed_by(&key, &ca).unwrap();
        Pki { ca_pem: ca.pem(), ca_der: ca.der().clone(), chain: vec![cert.der().clone()], key: key.serialize_der() }
    }

    /// One self-signed certificate for `name` that is also marked as a CA, as `openssl req -x509` makes and as
    /// WireTests.swift's server uses: the server presents the very certificate the user chose as the CA file.
    pub fn self_signed_ca(name: &str) -> Pki {
        Self::self_signed_ca_until(name, 2099)
    }

    /// The same, valid until the start of `year`.
    pub fn self_signed_ca_until(name: &str, year: i32) -> Pki {
        let key = KeyPair::generate().unwrap();
        let mut p = params(name, true);
        p.not_before = rcgen::date_time_ymd(2000, 1, 1);
        p.not_after = rcgen::date_time_ymd(year, 1, 1);
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let cert = p.self_signed(&key).unwrap();
        Pki {
            ca_pem: cert.pem(),
            ca_der: cert.der().clone(),
            chain: vec![cert.der().clone()],
            key: key.serialize_der(),
        }
    }

    /// A client certificate signed by its own CA: (the CA, the certificate, its key as PKCS#8).
    pub fn client() -> (CertificateDer<'static>, CertificateDer<'static>, Vec<u8>) {
        let ca =
            CertifiedIssuer::self_signed(params("Maben Base client CA", true), KeyPair::generate().unwrap()).unwrap();
        let key = KeyPair::generate().unwrap();
        let mut leaf = params("mb-client", false);
        leaf.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let cert = leaf.signed_by(&key, &ca).unwrap();
        (ca.der().clone(), cert.der().clone(), key.serialize_der())
    }
}

/// A file in a folder of its own under the system's temporary folder.
pub fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mb-tls-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// A .p12 holding a certificate and its key, as `openssl pkcs12 -export` makes.
pub fn p12(cert: &CertificateDer<'static>, key: &[u8], password: &str) -> Vec<u8> {
    use p12_keystore::{Certificate, KeyStore, KeyStoreEntry, PrivateKey, PrivateKeyChain};
    let chain = PrivateKeyChain::new(
        vec![1u8],
        PrivateKey::from_der(key).unwrap(),
        [Certificate::from_der(cert.as_ref()).unwrap()],
    );
    let mut store = KeyStore::new();
    store.add_entry("client", KeyStoreEntry::PrivateKeyChain(chain));
    store.writer(password).write().unwrap()
}

#[derive(Clone)]
pub struct Setup {
    pub pki: Pki,
    /// Answer each request with an HTTP page instead of collecting what arrives (`openssl s_server -www`).
    pub www: bool,
    /// Ask for a client certificate signed by this CA, and refuse the connection without one.
    pub client_ca: Option<CertificateDer<'static>>,
    pub alpn: Vec<Vec<u8>>,
}

impl Setup {
    pub fn new(pki: Pki) -> Setup {
        Setup { pki, www: false, client_ca: None, alpn: vec![] }
    }
}

/// A TLS server on rustls, standing in for WireTests.swift's `openssl s_server`: it collects what arrives through
/// TLS on every connection, which is how the tests see what reached it.
pub struct TlsServer {
    pub port: u16,
    output: Arc<Mutex<Vec<u8>>>,
    alpn: Arc<Mutex<Option<Vec<u8>>>>,
    stop: Arc<AtomicBool>,
}

impl TlsServer {
    pub fn start(setup: Setup) -> TlsServer {
        #[allow(deprecated)] // the same provider as the app's, see net::tls::provider
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let builder =
            ServerConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions().unwrap();
        let builder = match &setup.client_ca {
            Some(ca) => {
                let mut roots = RootCertStore::empty();
                roots.add(ca.clone()).unwrap();
                builder.with_client_cert_verifier(
                    WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider).build().unwrap(),
                )
            }
            None => builder.with_no_client_auth(),
        };
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(setup.pki.key.clone()));
        let mut config = builder.with_single_cert(setup.pki.chain.clone(), key).unwrap();
        config.alpn_protocols = setup.alpn.clone();
        let config = Arc::new(config);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server =
            TlsServer { port, output: Arc::default(), alpn: Arc::default(), stop: Arc::new(AtomicBool::new(false)) };
        let (output, alpn, stop, www) = (server.output.clone(), server.alpn.clone(), server.stop.clone(), setup.www);
        thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let Ok((stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let (config, output, alpn) = (config.clone(), output.clone(), alpn.clone());
                thread::spawn(move || serve(stream, config, www, output, alpn));
            }
        });
        server
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
    }

    /// Whether `text` reaches the server within `seconds`.
    pub fn arrives(&self, text: &str, seconds: f64) -> bool {
        let deadline = Instant::now() + Duration::from_secs_f64(seconds);
        while Instant::now() < deadline {
            if self.text().contains(text) {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    /// The application protocol the last handshake agreed on.
    pub fn alpn(&self) -> Option<Vec<u8>> {
        self.alpn.lock().unwrap().clone()
    }
}

impl Drop for TlsServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn serve(
    stream: TcpStream,
    config: Arc<ServerConfig>,
    www: bool,
    output: Arc<Mutex<Vec<u8>>>,
    alpn: Arc<Mutex<Option<Vec<u8>>>>,
) {
    stream.set_nonblocking(false).ok();
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), stream);
    let mut request = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        match tls.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                *alpn.lock().unwrap() = tls.conn.alpn_protocol().map(<[u8]>::to_vec);
                output.lock().unwrap().extend_from_slice(&chunk[..n]);
                request.extend_from_slice(&chunk[..n]);
                if www && request.windows(4).any(|w| w == b"\r\n\r\n") {
                    let page = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 3\r\nConnection: close\r\n\r\nok\n";
                    let _ = tls.write_all(page.as_bytes());
                    let _ = tls.flush();
                    tls.conn.send_close_notify();
                    let _ = tls.flush();
                    return;
                }
            }
        }
    }
}

/// A server that only speaks TLS 1.1: it answers the ClientHello with a TLS 1.1 ServerHello, or with the
/// protocol_version alert, as SQL Server 2008-2014 without its TLS 1.2 update does.
pub fn old_tls_server(alert: bool) -> FakeServer {
    FakeServer::start(move |c| {
        c.read_available(Duration::from_millis(300));
        if alert {
            c.write(&[0x15, 0x03, 0x02, 0x00, 0x02, 0x02, 0x46]);
        } else {
            // ServerHello: version 3.2 (TLS 1.1), a random, no session id, TLS_RSA_WITH_AES_128_CBC_SHA, no compression.
            let mut hello = vec![0x03, 0x02];
            hello.extend_from_slice(&[7u8; 32]);
            hello.extend_from_slice(&[0x00, 0x00, 0x2F, 0x00]);
            let mut handshake = vec![0x02, 0x00, 0x00, hello.len() as u8];
            handshake.extend_from_slice(&hello);
            let mut record = vec![0x16, 0x03, 0x02, 0x00, handshake.len() as u8];
            record.extend_from_slice(&handshake);
            c.write(&record);
        }
        c.read_available(Duration::from_millis(500));
    })
}

/// A server that carries the TLS handshake inside its own messages (2-byte length, then the bytes), as SQL Server
/// carries it inside PRELOGIN packets; after the handshake TLS records go straight on the wire. Each line that
/// arrives through TLS is collected and answered with `echo:<line>`. After a line `login`, it drops TLS as
/// SQL Server does with "login only" encryption: it answers `plain ok` in plain text and collects plain text.
pub fn framed_tls_server(pki: Pki) -> (u16, Arc<Mutex<Vec<u8>>>) {
    framed_tls_server_speaking(pki, &[&rustls::version::TLS13, &rustls::version::TLS12])
}

/// The same, limited to some TLS versions (SQL Server 2016 to 2019 speak TLS 1.2).
pub fn framed_tls_server_speaking(
    pki: Pki,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> (u16, Arc<Mutex<Vec<u8>>>) {
    #[allow(deprecated)] // the same provider as the app's, see net::tls::provider
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(pki.key.clone()));
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(pki.chain.clone(), key)
        .unwrap();
    config.send_tls13_tickets = 0;
    let config = Arc::new(config);
    let output: Arc<Mutex<Vec<u8>>> = Arc::default();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = output.clone();
    thread::spawn(move || {
        let Some(mut stream) = accept(&listener, Duration::from_secs(10)) else { return };
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut conn = ServerConnection::new(config).unwrap();
        loop {
            // The last flight (TLS 1.2's ChangeCipherSpec and Finished) still goes inside a message.
            if conn.wants_write() {
                let mut flight = Vec::new();
                while conn.wants_write() {
                    conn.write_tls(&mut flight).unwrap();
                }
                let mut message = (flight.len() as u16).to_be_bytes().to_vec();
                message.extend_from_slice(&flight);
                stream.write_all(&message).unwrap();
            }
            if !conn.is_handshaking() {
                break;
            }
            let mut length = [0u8; 2];
            if stream.read_exact(&mut length).is_err() {
                return;
            }
            let mut payload = vec![0u8; u16::from_be_bytes(length) as usize];
            if stream.read_exact(&mut payload).is_err() {
                return;
            }
            let mut slice = &payload[..];
            while !slice.is_empty() {
                conn.read_tls(&mut slice).unwrap();
                if conn.process_new_packets().is_err() {
                    return;
                }
            }
        }
        let mut tls = StreamOwned::new(conn, stream);
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            if tls.read(&mut byte).unwrap_or(0) == 0 {
                return;
            }
            line.push(byte[0]);
            if byte[0] != b'\n' {
                continue;
            }
            seen.lock().unwrap().extend_from_slice(&line);
            if line == b"login\n" {
                break;
            }
            let _ = tls.write_all(&[b"echo:", &line[..]].concat());
            let _ = tls.flush();
            line.clear();
        }
        let mut stream = tls.sock;
        let _ = stream.write_all(b"plain ok\n");
        let mut chunk = [0u8; 1024];
        while let Ok(n) = stream.read(&mut chunk) {
            if n == 0 {
                break;
            }
            seen.lock().unwrap().extend_from_slice(&chunk[..n]);
        }
    });
    (port, output)
}

// MARK: HTTP

/// A plain HTTP server: one request per connection, answered by `handler` (which gets the request's head and
/// body as text). Every request is kept, so a test can see what reached it.
pub struct HttpServer {
    pub port: u16,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
}

impl HttpServer {
    pub fn start(handler: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static) -> HttpServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = HttpServer { port, requests: Arc::default(), stop: Arc::new(AtomicBool::new(false)) };
        let (requests, stop, handler) = (server.requests.clone(), server.stop.clone(), Arc::new(handler));
        thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let (requests, handler) = (requests.clone(), handler.clone());
                thread::spawn(move || {
                    stream.set_nonblocking(false).ok();
                    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
                    let mut data = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let request = loop {
                        let text = String::from_utf8_lossy(&data).into_owned();
                        if let Some(end) = text.find("\r\n\r\n") {
                            let length = text[..end]
                                .lines()
                                .find_map(|l| {
                                    l.to_ascii_lowercase().strip_prefix("content-length:").map(str::to_string)
                                })
                                .and_then(|v| v.trim().parse::<usize>().ok())
                                .unwrap_or(0);
                            if data.len() >= end + 4 + length {
                                break text;
                            }
                        }
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => return,
                            Ok(n) => data.extend_from_slice(&chunk[..n]),
                        }
                    };
                    requests.lock().unwrap().push(request.clone());
                    let _ = stream.write_all(&handler(&request));
                });
            }
        });
        server
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// An HTTP/1.1 answer that closes the connection.
pub fn http_answer(status: &str, headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    out.push_str("\r\n");
    out.push_str(body);
    out.into_bytes()
}
