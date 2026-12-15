//! `ByteStream` from Socket.swift: what a driver reads and writes through, whichever way the bytes travel.

use super::socket::{ShutdownHandle, Socket};
use crate::model::DbResult;

/// What a driver reads and writes through: a `Socket` (plain or TLS), or TLS inside a protocol's own packets
/// (`FramedTls`). The names are Swift's; it doesn't extend `std::io::Read + Write`, whose `read` and `write`
/// mean something else.
pub trait ByteStream: Send {
    fn write(&mut self, bytes: &[u8]) -> DbResult<()>;
    /// Exactly `count` bytes; more than `MAX_MESSAGE` is refused as a broken reply.
    fn read(&mut self, count: usize) -> DbResult<Vec<u8>>;
    fn read_byte(&mut self) -> DbResult<u8>;
    fn close(&mut self);
    /// For the driver's `Canceller`: stops the connection from another thread.
    fn shutdown_handle(&self) -> DbResult<ShutdownHandle>;
}

impl ByteStream for Socket {
    fn write(&mut self, bytes: &[u8]) -> DbResult<()> {
        Socket::write(self, bytes)
    }

    fn read(&mut self, count: usize) -> DbResult<Vec<u8>> {
        Socket::read(self, count)
    }

    fn read_byte(&mut self) -> DbResult<u8> {
        Socket::read_byte(self)
    }

    fn close(&mut self) {
        Socket::close(self)
    }

    fn shutdown_handle(&self) -> DbResult<ShutdownHandle> {
        Socket::shutdown_handle(self)
    }
}
