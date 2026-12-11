//! WireTests.swift: what a server sends is never trusted to be well-formed.

use base_core::der::{pkcs1_private_key, pkcs1_range};
use base_core::net::{ByteReader, BytesOut};

#[test]
fn reading_past_the_end_of_a_message_gives_zeros() {
    let mut r = ByteReader::new(vec![1, 2, 3]);
    assert_eq!(r.int16_be(), 0x0102);
    assert_eq!(r.int32_be(), 0);
    assert!(r.at_end());
    assert_eq!(r.byte(), 0);
    assert_eq!(r.int_le(8), 0);
    assert_eq!(r.take(10), &[] as &[u8]);
    assert_eq!(r.c_string(), "");
    r.set_pos(-5);
    assert_eq!(r.pos(), 0);
    assert_eq!(r.take(-1), &[] as &[u8]);
    assert_eq!(r.take(i64::MAX), &[1, 2, 3]);
    r.set_pos(99);
    assert_eq!(r.pos(), 3);
    let mut s = ByteReader::new(vec![0x41, 0x42]);
    assert_eq!(s.c_string(), "AB", "a string without its ending zero stops at the end of the message");
    assert_eq!(s.int_le(99), 0);
}

#[test]
fn byte_reader_reads_what_a_message_holds() {
    let mut r = ByteReader::new(vec![0xFF, 0xFE, 0x00, 0x00, 0x00, 0x2A, 0x34, 0x12, b'h', b'i', 0, 9, 8]);
    assert_eq!(r.int16_be(), -2);
    assert_eq!(r.int32_be(), 42);
    assert_eq!(r.int_le(2), 0x1234);
    assert_eq!(r.c_string(), "hi");
    assert_eq!(r.remaining(), 2);
    assert_eq!(r.rest(), &[9, 8]);
    assert!(r.at_end());
    let mut partial = ByteReader::new(vec![1, 2, 3]);
    partial.set_pos(1);
    assert_eq!(partial.int_le(4), 0x0302, "what is there is read, the rest counts as zero");
    assert!(partial.at_end());
}

#[test]
fn byte_writer_matches_swift() {
    let mut out: Vec<u8> = Vec::new();
    out.append_int32_be(-2);
    out.append_int16_be(0x0102);
    out.append_c_string("ab");
    out.append_le(0x0A0B0C0D, 3);
    assert_eq!(out, [0xFF, 0xFF, 0xFF, 0xFE, 0x01, 0x02, b'a', b'b', 0, 0x0D, 0x0C, 0x0B]);
}

#[test]
fn keys_with_lengths_that_dont_fit_are_refused() {
    assert_eq!(pkcs1_range(&[]), None);
    assert_eq!(pkcs1_range(&[0x30]), None);
    assert_eq!(pkcs1_range(&[0x30, 0x84, 0xFF, 0xFF, 0xFF, 0xFF, 0x30, 0x00]), None);
    assert_eq!(
        pkcs1_range(&[0x30, 0x06, 0x30, 0x00, 0x03, 0x7F, 0x00, 0x01]),
        None,
        "a BIT STRING longer than the key"
    );
    assert_eq!(pkcs1_range(&[0x30, 0x05, 0x30, 0x00, 0x03, 0x01, 0x00]), None, "nothing after the unused-bits byte");
    assert_eq!(pkcs1_range(&[0x30, 0x07, 0x30, 0x00, 0x03, 0x03, 0x00, 0xAA, 0xBB]), Some(7..9));
    // Not a PKCS#8 key: handed on as it is, for the RSA code to refuse.
    assert_eq!(pkcs1_private_key(&[0x30, 0x82, 0xFF]), vec![0x30, 0x82, 0xFF]);
    assert_eq!(pkcs1_private_key(&[]), Vec::<u8>::new());
}
