//! Socket.swift: the blocking connection every wire engine reads and writes through, TLS on top of it, and the
//! reader for what comes back.

mod byte_reader;
mod byte_stream;
mod socket;

pub use byte_reader::{ByteReader, BytesOut};
pub use byte_stream::ByteStream;
pub use socket::{ShutdownHandle, Socket, DEFAULT_TIMEOUT, MAX_MESSAGE};
pub mod tls;
