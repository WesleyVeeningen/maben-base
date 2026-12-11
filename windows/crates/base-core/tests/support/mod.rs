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
