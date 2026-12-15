//! `Socket` from Socket.swift: a blocking TCP connection that can switch to TLS part-way, which Postgres and MySQL
//! both need: they ask for TLS in plain text first and only then start the handshake.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::ClientConnection;

use super::tls;
use crate::connection::Tls;
use crate::driver::Canceller;
use crate::model::{DatabaseError, DbResult};
use crate::tls_options::TlsOptions;

/// The most one message may ask us to read: a server can't make the app set aside more than this.
pub const MAX_MESSAGE: usize = 1 << 30;

/// How long connecting may take before it gives up.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Socket {
    stream: TcpStream,
    /// Bytes received and not yet read by the caller (already decrypted once TLS is up).
    buffer: Vec<u8>,
    start: usize,
    end: usize,
    host: String,
    /// Shared with every `ShutdownHandle`, so a read that a cancel stopped says the connection was closed.
    closed: Arc<AtomicBool>,
    tls: Option<Box<ClientConnection>>,
    peer_verified: bool,
}

impl Socket {
    /// Connects to `host` (a name or an address, IPv6 in brackets or not) within `DEFAULT_TIMEOUT`.
    pub fn connect(host: &str, port: i64) -> DbResult<Socket> {
        Self::connect_with_timeout(host, port, DEFAULT_TIMEOUT)
    }

    pub fn connect_with_timeout(host: &str, port: i64, timeout: Duration) -> DbResult<Socket> {
        // On the Mac a host starting with / is a Unix socket path. Windows has no Postgres or MySQL sockets there.
        if host.starts_with('/') {
            return Err(DatabaseError::new("Unix socket connections aren't supported on Windows.")
                .with_detail("Connect through TCP: a host name or address and a port."));
        }
        if !(1..=65535).contains(&port) {
            return Err(
                DatabaseError::new(format!("{port} isn't a port number.")).with_detail("Ports go from 1 to 65535.")
            );
        }
        let name = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
        let failed =
            |e: io::Error| DatabaseError::new(format!("Couldn't connect to {host}:{port}.")).with_detail(e.to_string());
        let addresses: Vec<SocketAddr> = (name, port as u16).to_socket_addrs().map_err(failed)?.collect();
        let deadline = Instant::now() + timeout;
        let mut last = io::Error::new(ErrorKind::NotFound, "The name has no addresses.");
        for address in addresses {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                last = ErrorKind::TimedOut.into();
                break;
            }
            match TcpStream::connect_timeout(&address, left) {
                Ok(stream) => {
                    // Request and answer, one at a time: waiting to fill a packet only adds delay.
                    let _ = stream.set_nodelay(true);
                    return Ok(Socket {
                        stream,
                        buffer: vec![0; 64 * 1024],
                        start: 0,
                        end: 0,
                        host: host.to_string(),
                        closed: Arc::new(AtomicBool::new(false)),
                        tls: None,
                        peer_verified: false,
                    });
                }
                Err(e) => last = e,
            }
        }
        if last.kind() == ErrorKind::TimedOut {
            return Err(DatabaseError::new(format!("Connecting to {host}:{port} timed out.")));
        }
        Err(failed(last))
    }

    /// The host as it was given to `connect`.
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Connects and starts TLS straight away, for engines that speak TLS from the first byte (Redis, MongoDB,
    /// Cassandra, SQL Server's TDS 8 with `alpn` "tds/8.0").
    pub fn connect_tls(host: &str, port: i64, options: &TlsOptions, alpn: &[&[u8]]) -> DbResult<Socket> {
        let mut socket = Self::connect(host, port)?;
        socket.start_tls_with_alpn(options, alpn)?;
        Ok(socket)
    }

    /// True once TLS is up: everything read and written from here on is encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.tls.is_some()
    }

    /// True when TLS is up and the server's certificate was checked (TLS Verify).
    pub fn peer_verified(&self) -> bool {
        self.peer_verified
    }

    /// The application protocol the handshake agreed on, when `alpn` offered some.
    pub fn alpn_protocol(&self) -> Option<Vec<u8>> {
        self.tls.as_ref()?.alpn_protocol().map(<[u8]>::to_vec)
    }

    /// Switches the open connection to TLS. The handshake runs here, and with TLS Verify the server's
    /// certificate is checked here too, so nothing the caller writes afterwards can reach a server that
    /// wasn't checked. Any failure closes the connection.
    pub fn start_tls(&mut self, options: &TlsOptions) -> DbResult<()> {
        self.start_tls_with_alpn(options, &[])
    }

    pub fn start_tls_with_alpn(&mut self, options: &TlsOptions, alpn: &[&[u8]]) -> DbResult<()> {
        // Anything the server sent in the clear after agreeing to TLS would otherwise be read as if it had
        // arrived through TLS, which lets someone on the path put words in the server's mouth.
        if self.start != self.end || self.unread_on_the_wire() {
            self.close();
            return Err(DatabaseError::new("The server sent data before TLS started.")
                .with_detail("The connection was closed, because that data can't be trusted."));
        }
        let verify = options.mode == Tls::Verify;
        let peer = options.peer_name.clone().unwrap_or_else(|| self.host.clone());
        match self.handshake(options, verify, alpn, &peer) {
            Ok(connection) => {
                self.tls = Some(Box::new(connection));
                self.peer_verified = verify;
                Ok(())
            }
            Err(e) => {
                self.close();
                Err(e)
            }
        }
    }

    fn handshake(
        &mut self,
        options: &TlsOptions,
        verify: bool,
        alpn: &[&[u8]],
        peer: &str,
    ) -> DbResult<ClientConnection> {
        let config = tls::client_config(options, verify, alpn)?;
        let mut connection = ClientConnection::new(config, tls::server_name(peer)?)
            .map_err(|e| DatabaseError::new("TLS couldn't start.").with_detail(e.to_string()))?;
        while connection.is_handshaking() {
            connection.complete_io(&mut self.stream).map_err(|e| tls::handshake_error(&e, peer))?;
        }
        Ok(connection)
    }

    /// Whether the server already sent bytes we haven't read, without waiting for any.
    fn unread_on_the_wire(&self) -> bool {
        if self.stream.set_nonblocking(true).is_err() {
            return false;
        }
        let mut probe = [0u8; 1];
        let pending = matches!(self.stream.peek(&mut probe), Ok(n) if n > 0);
        let _ = self.stream.set_nonblocking(false);
        pending
    }

    /// A handle another thread can use to stop this connection, for a driver's `Canceller`.
    pub fn shutdown_handle(&self) -> DbResult<ShutdownHandle> {
        let stream = self.stream.try_clone().map_err(|e| {
            DatabaseError::new("The connection can't be stopped from elsewhere.").with_detail(e.to_string())
        })?;
        Ok(ShutdownHandle { stream: Arc::new(stream), closed: self.closed.clone() })
    }

    pub fn write(&mut self, bytes: &[u8]) -> DbResult<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        if self.is_closed() {
            return Err(self.connection_error(None));
        }
        let result = match self.tls.as_deref_mut() {
            Some(tls) => {
                let mut stream = rustls::Stream::new(tls, &mut self.stream);
                stream.write_all(bytes).and_then(|_| stream.flush())
            }
            None => self.stream.write_all(bytes),
        };
        result.map_err(|e| self.connection_error(Some(e)))
    }

    /// Reads more into the buffer: at least one byte, or an error.
    fn fill(&mut self) -> DbResult<()> {
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        }
        if self.is_closed() {
            return Err(self.connection_error(None));
        }
        loop {
            let free = &mut self.buffer[self.end..];
            let read = match self.tls.as_deref_mut() {
                Some(tls) => rustls::Stream::new(tls, &mut self.stream).read(free),
                None => self.stream.read(free),
            };
            match read {
                Ok(0) => return Err(self.connection_error(None)),
                Ok(n) => {
                    self.end += n;
                    return Ok(());
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(self.connection_error(Some(e))),
            }
        }
    }

    pub fn read_byte(&mut self) -> DbResult<u8> {
        while self.start == self.end {
            self.fill()?;
        }
        self.start += 1;
        Ok(self.buffer[self.start - 1])
    }

    /// Whatever has arrived, at least one byte and at most `buf.len()`: for TLS records that travel on this
    /// socket's plain bytes (`FramedTls`).
    pub(crate) fn read_some(&mut self, buf: &mut [u8]) -> DbResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        while self.start == self.end {
            self.fill()?;
        }
        let n = buf.len().min(self.end - self.start);
        buf[..n].copy_from_slice(&self.buffer[self.start..self.start + n]);
        self.start += n;
        Ok(n)
    }

    /// Exactly `count` bytes.
    pub fn read(&mut self, count: usize) -> DbResult<Vec<u8>> {
        // The count comes from the server: an absurd one is a broken reply, not a reason to crash.
        if count > MAX_MESSAGE {
            return Err(DatabaseError::malformed_reply(Some(format!("A message of {count} bytes."))));
        }
        let mut out = Vec::with_capacity(count.min(1 << 20));
        while out.len() < count {
            if self.start == self.end {
                self.fill()?;
            }
            let take = (count - out.len()).min(self.end - self.start);
            out.extend_from_slice(&self.buffer[self.start..self.start + take]);
            self.start += take;
        }
        Ok(out)
    }

    fn connection_error(&self, error: Option<io::Error>) -> DatabaseError {
        if self.is_closed() {
            return DatabaseError::new("The connection was closed.");
        }
        let e = DatabaseError::new("The connection was lost.");
        match error {
            Some(error) => match error.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
                Some(tls) => e.with_detail(tls.to_string()),
                None => e.with_detail(error.to_string()),
            },
            None => e,
        }
    }

    pub fn close(&mut self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(tls) = self.tls.as_deref_mut() {
            tls.send_close_notify();
            let _ = tls.write_tls(&mut self.stream);
        }
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

impl std::fmt::Debug for Socket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Socket")
            .field("host", &self.host)
            .field("encrypted", &self.is_encrypted())
            .field("closed", &self.is_closed())
            .finish()
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        self.close();
    }
}

/// Stops a connection from another thread: a blocked read or write on it returns at once with "The connection
/// was closed.". Drivers build their `Canceller` from it where cancelling means hanging up.
#[derive(Clone)]
pub struct ShutdownHandle {
    stream: Arc<TcpStream>,
    closed: Arc<AtomicBool>,
}

impl ShutdownHandle {
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let _ = self.stream.shutdown(Shutdown::Both);
    }

    pub fn canceller(self) -> Canceller {
        Arc::new(move || self.shutdown())
    }
}
