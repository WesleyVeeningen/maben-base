//! `DER` from Socket.swift, plus the two key unwrappers built on it (`MySQLDriver.pkcs1Range` and `JWT.pkcs1`).

use std::ops::Range;

/// Just enough DER to find a key inside its wrapper. Every length is checked against the data, so a
/// malformed key is refused instead of read past its end.
pub struct Der<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Der<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    /// The content of the element at the cursor, when it has this tag. Leaves the cursor at the content's start.
    fn content(&mut self, tag: u8) -> Option<Range<usize>> {
        let bytes = self.bytes;
        if self.pos + 1 >= bytes.len() || bytes[self.pos] != tag {
            return None;
        }
        let mut i = self.pos + 1;
        let mut length = bytes[i] as usize;
        i += 1;
        if length & 0x80 != 0 {
            let count = length & 0x7F;
            if !(1..=4).contains(&count) || i + count > bytes.len() {
                return None;
            }
            length = bytes[i..i + count].iter().fold(0, |n, &b| n << 8 | b as usize);
            i += count;
        }
        if length > bytes.len() - i {
            return None;
        }
        self.pos = i;
        Some(i..i + length)
    }

    /// Steps into a SEQUENCE (or any element that holds others).
    pub fn enter(&mut self, tag: u8) -> bool {
        self.content(tag).is_some()
    }

    /// Steps over an element and returns where its content is.
    pub fn element(&mut self, tag: u8) -> Option<Range<usize>> {
        let range = self.content(tag)?;
        self.pos = range.end;
        Some(range)
    }
}

/// Finds the RSAPublicKey inside a SubjectPublicKeyInfo: the content of its BIT STRING (`MySQLDriver.pkcs1Range`).
pub fn pkcs1_range(der: &[u8]) -> Option<Range<usize>> {
    let mut r = Der::new(der);
    if !r.enter(0x30) {
        return None;
    }
    r.element(0x30)?;
    let bits = r.element(0x03)?;
    if bits.len() <= 1 {
        return None;
    }
    // The first byte of a BIT STRING counts its unused bits.
    Some(bits.start + 1..bits.end)
}

/// A PKCS#8 PrivateKeyInfo's inner RSAPrivateKey (`JWT.pkcs1`). A key that is already PKCS#1, or isn't a key at
/// all, comes back as it is, for the RSA code to accept or refuse.
pub fn pkcs1_private_key(der: &[u8]) -> Vec<u8> {
    let mut r = Der::new(der);
    // SEQUENCE { INTEGER version, SEQUENCE algorithm, OCTET STRING { RSAPrivateKey } }
    // PKCS#1 has the modulus (an INTEGER) where PKCS#8 has the algorithm (a SEQUENCE).
    let key = (|| {
        if !r.enter(0x30) {
            return None;
        }
        r.element(0x02)?;
        r.element(0x30)?;
        r.element(0x04)
    })();
    match key {
        Some(range) => der[range].to_vec(),
        None => der.to_vec(),
    }
}
