//! The "Bytes" part of Socket.swift: `ByteReader` and the `[UInt8]` append helpers.

/// Reads values from a received message. Reading past the end gives zeros and empty slices instead of
/// stopping the app: what a server sends is never trusted to be well-formed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ByteReader {
    bytes: Vec<u8>,
    /// Always within the message, whatever it is set to.
    pos: usize,
}

impl ByteReader {
    pub fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Moves the cursor, kept within the message: a negative position is the start, one past the end is the end.
    pub fn set_pos(&mut self, pos: i64) {
        self.pos = pos.clamp(0, self.bytes.len() as i64) as usize;
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    pub fn byte(&mut self) -> u8 {
        let Some(&b) = self.bytes.get(self.pos) else { return 0 };
        self.pos += 1;
        b
    }

    pub fn int16_be(&mut self) -> i16 {
        match self.array::<2>() {
            Some(b) => i16::from_be_bytes(b),
            None => 0,
        }
    }

    pub fn int32_be(&mut self) -> i32 {
        match self.array::<4>() {
            Some(b) => i32::from_be_bytes(b),
            None => 0,
        }
    }

    /// The next `N` bytes, or nothing (and the cursor at the end) when fewer are left.
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        if self.remaining() < N {
            self.pos = self.bytes.len();
            return None;
        }
        let out = self.bytes[self.pos..self.pos + N].try_into().ok();
        self.pos += N;
        out
    }

    /// A little-endian number of `n` bytes (at most 8). Bytes past the end count as zero.
    pub fn int_le(&mut self, n: i64) -> u64 {
        let n = n.clamp(0, 8) as usize;
        let mut v = 0u64;
        for (i, &b) in self.bytes[self.pos..].iter().take(n).enumerate() {
            v |= (b as u64) << (8 * i);
        }
        self.pos += n.min(self.remaining());
        v
    }

    /// A string up to its ending zero, or up to the end of the message when the zero is missing.
    pub fn c_string(&mut self) -> String {
        let start = self.pos;
        let end = self.bytes[start..].iter().position(|&b| b == 0).map_or(self.bytes.len(), |i| start + i);
        self.pos = (end + 1).min(self.bytes.len());
        String::from_utf8_lossy(&self.bytes[start..end]).into_owned()
    }

    /// Up to `n` bytes: fewer when the message ends first, none for a negative count.
    pub fn take(&mut self, n: i64) -> &[u8] {
        let n = n.clamp(0, self.remaining() as i64) as usize;
        let start = self.pos;
        self.pos += n;
        &self.bytes[start..start + n]
    }

    pub fn rest(&mut self) -> &[u8] {
        self.take(self.remaining() as i64)
    }
}

/// Swift's `[UInt8]` append helpers, for building messages.
pub trait BytesOut {
    fn append_int32_be(&mut self, v: i32);
    fn append_int16_be(&mut self, v: i16);
    fn append_c_string(&mut self, s: &str);
    /// The low `bytes` bytes of `v`, least significant first.
    fn append_le(&mut self, v: u32, bytes: usize);
}

impl BytesOut for Vec<u8> {
    fn append_int32_be(&mut self, v: i32) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn append_int16_be(&mut self, v: i16) {
        self.extend_from_slice(&v.to_be_bytes());
    }

    fn append_c_string(&mut self, s: &str) {
        self.extend_from_slice(s.as_bytes());
        self.push(0);
    }

    fn append_le(&mut self, v: u32, bytes: usize) {
        for i in 0..bytes {
            self.push(v.checked_shr(8 * i as u32).unwrap_or(0) as u8);
        }
    }
}
