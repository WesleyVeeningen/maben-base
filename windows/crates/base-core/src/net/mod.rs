//! Socket.swift: the blocking connection every wire engine reads and writes through, TLS on top of it, and the
//! reader for what comes back.

mod byte_reader;

pub use byte_reader::{ByteReader, BytesOut};
