//! `TDSTLS` from SQLServer.swift, made general: TLS whose handshake travels inside a protocol's own messages (TDS 7
//! carries it in PRELOGIN packets), after which TLS records go straight on the wire. The protocol only says how
//! its messages wrap and unwrap the handshake bytes (`Framing`); everything else is here.

use std::io::{self, Read, Write};

use rustls::ClientConnection;

use super::byte_stream::ByteStream;
use super::socket::{ShutdownHandle, Socket, MAX_MESSAGE};
use super::tls;
use crate::connection::Tls;
use crate::model::{DatabaseError, DbResult};
use crate::tls_options::TlsOptions;

/// How a protocol carries TLS handshake bytes in its own messages.
pub trait Framing {
    /// Sends one flight of our handshake bytes as one message of the protocol.
    fn send(&mut self, socket: &mut Socket, flight: &[u8]) -> DbResult<()>;
    /// Reads the protocol's next message and returns the handshake bytes inside it.
    fn receive(&mut self, socket: &mut Socket) -> DbResult<Vec<u8>>;
}

pub struct FramedTls {
    socket: Socket,
    /// None once `end_tls` dropped TLS.
    tls: Option<Box<ClientConnection>>,
    peer_verified: bool,
    /// Decrypted bytes not yet read by the caller.
    plain: Vec<u8>,
}

impl FramedTls {
    /// Runs the handshake through `framing`. With TLS Verify the certificate is checked during it, so the first
    /// thing written through the stream (SQL Server's login packet) never reaches a server that wasn't checked.
    /// Any failure closes the socket.
    pub fn start(
        mut socket: Socket,
        host: &str,
        options: &TlsOptions,
        framing: &mut dyn Framing,
    ) -> DbResult<FramedTls> {
        let verify = options.mode == Tls::Verify;
        let peer = options.peer_name.clone().unwrap_or_else(|| host.to_string());
        match Self::handshake(&mut socket, options, verify, &peer, framing) {
            Ok(connection) => {
                Ok(FramedTls { socket, tls: Some(Box::new(connection)), peer_verified: verify, plain: Vec::new() })
            }
            Err(e) => {
                socket.close();
                Err(e)
            }
        }
    }

    fn handshake(
        socket: &mut Socket,
        options: &TlsOptions,
        verify: bool,
        peer: &str,
        framing: &mut dyn Framing,
    ) -> DbResult<ClientConnection> {
        let config = tls::client_config(options, verify, &[])?;
        let mut connection = ClientConnection::new(config, tls::server_name(peer)?)
            .map_err(|e| DatabaseError::new("TLS couldn't start.").with_detail(e.to_string()))?;
        loop {
            // What TLS wrote during this flight goes out as one message.
            if connection.wants_write() {
                let mut flight = Vec::new();
                while connection.wants_write() {
                    connection.write_tls(&mut flight).map_err(|e| tls::handshake_error(&e, peer))?;
                }
                framing.send(socket, &flight)?;
            }
            if !connection.is_handshaking() {
                return Ok(connection);
            }
            let bytes = framing.receive(socket)?;
            let mut rest = &bytes[..];
            while !rest.is_empty() {
                connection.read_tls(&mut rest).map_err(|e| tls::handshake_error(&e, peer))?;
                connection.process_new_packets().map_err(|e| tls::tls_error(&e, peer))?;
            }
        }
    }

    pub fn is_encrypted(&self) -> bool {
        self.tls.is_some()
    }

    /// True when TLS is up and the server's certificate was checked (TLS Verify).
    pub fn peer_verified(&self) -> bool {
        self.tls.is_some() && self.peer_verified
    }

    /// Plain text from here on, for SQL Server's "login only" encryption (the server said ENCRYPT_OFF): call it
    /// right after writing the login packet. No close_notify is sent: the server expects its next packet in plain.
    pub fn end_tls(&mut self) {
        self.tls = None;
    }
}

/// The socket's own bytes, as the reads and writes TLS records go through.
struct Wire<'a>(&'a mut Socket);

impl Read for Wire<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read_some(buf).map_err(io::Error::other)
    }
}

impl Write for Wire<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf).map_err(io::Error::other)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The socket's own error when one is inside, otherwise what TLS said.
fn stream_error(error: io::Error) -> DatabaseError {
    if let Some(e) = error.get_ref().and_then(|e| e.downcast_ref::<DatabaseError>()) {
        return e.clone();
    }
    let e = DatabaseError::new("The connection was lost.");
    match error.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
        Some(tls) => e.with_detail(tls.to_string()),
        None => e.with_detail(error.to_string()),
    }
}

impl ByteStream for FramedTls {
    fn write(&mut self, bytes: &[u8]) -> DbResult<()> {
        let Some(tls) = self.tls.as_deref_mut() else { return self.socket.write(bytes) };
        let mut wire = Wire(&mut self.socket);
        let mut stream = rustls::Stream::new(tls, &mut wire);
        stream.write_all(bytes).and_then(|_| stream.flush()).map_err(stream_error)
    }

    fn read(&mut self, count: usize) -> DbResult<Vec<u8>> {
        if count > MAX_MESSAGE {
            return Err(DatabaseError::malformed_reply(Some(format!("A message of {count} bytes."))));
        }
        while self.plain.len() < count {
            let Some(tls) = self.tls.as_deref_mut() else {
                let mut out = std::mem::take(&mut self.plain);
                out.extend(self.socket.read(count - out.len())?);
                return Ok(out);
            };
            let mut chunk = vec![0u8; (count - self.plain.len()).clamp(1, 16 * 1024)];
            let n = rustls::Stream::new(tls, &mut Wire(&mut self.socket)).read(&mut chunk).map_err(stream_error)?;
            if n == 0 {
                return Err(DatabaseError::new("The connection was closed."));
            }
            self.plain.extend_from_slice(&chunk[..n]);
        }
        Ok(self.plain.drain(..count).collect())
    }

    fn read_byte(&mut self) -> DbResult<u8> {
        Ok(ByteStream::read(self, 1)?[0])
    }

    fn close(&mut self) {
        if let Some(tls) = self.tls.as_deref_mut() {
            tls.send_close_notify();
            let _ = tls.write_tls(&mut Wire(&mut self.socket));
        }
        self.socket.close();
    }

    fn shutdown_handle(&self) -> DbResult<ShutdownHandle> {
        self.socket.shutdown_handle()
    }
}
