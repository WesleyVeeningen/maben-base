//! WireTests.swift: what a server sends is never trusted to be well-formed.

mod support;

use std::thread;
use std::time::{Duration, Instant};

use base_core::der::{pkcs1_private_key, pkcs1_range};
use base_core::net::{ByteReader, ByteStream, BytesOut, Socket, MAX_MESSAGE};
use support::{within, FakeServer};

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

#[test]
fn reading_more_than_a_message_may_hold_is_refused() {
    let server = FakeServer::start(|c| {
        c.read_available(Duration::from_millis(300));
    });
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    // A negative length from a server, cast the way a driver casts it, is as absurd as a huge one.
    assert!(socket.read(-1i32 as usize).is_err());
    let e = socket.read(MAX_MESSAGE + 1).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some(format!("A message of {} bytes.", MAX_MESSAGE + 1).as_str()));
    socket.close();
    for port in [0, 70_000, -1] {
        let e = Socket::connect("127.0.0.1", port).unwrap_err();
        assert_eq!(e.message, format!("{port} isn't a port number."));
        assert_eq!(e.detail.as_deref(), Some("Ports go from 1 to 65535."));
    }
}

#[test]
fn reads_what_the_server_sent_across_several_packets() {
    let mut server = FakeServer::start(|c| {
        c.write(b"ab");
        thread::sleep(Duration::from_millis(50));
        c.write(b"cdef");
        c.read(3, Duration::from_secs(3));
    });
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    assert_eq!(socket.read(3).unwrap(), b"abc");
    assert_eq!(socket.read_byte().unwrap(), b'd');
    assert_eq!(socket.read(0).unwrap(), b"");
    assert_eq!(socket.read(2).unwrap(), b"ef");
    socket.write(b"xyz").unwrap();
    assert_eq!(server.received(), b"xyz");
    assert!(!socket.is_encrypted());
}

#[test]
fn a_shutdown_handle_stops_a_blocked_read() {
    let server = FakeServer::start(|c| {
        c.read_available(Duration::from_secs(5));
    });
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    let handle = socket.shutdown_handle().unwrap();
    let canceller = handle.clone().canceller();
    let started = Instant::now();
    let stopper = thread::spawn(move || {
        thread::sleep(Duration::from_millis(200));
        canceller();
    });
    let result = within(5, move || socket.read(10));
    stopper.join().unwrap();
    assert_eq!(result.unwrap_err().message, "The connection was closed.");
    assert!(started.elapsed() < Duration::from_secs(3));
    handle.shutdown(); // twice is fine
}

#[test]
fn a_server_that_hangs_up_loses_the_connection() {
    let server = FakeServer::start(|c| c.write(b"x"));
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    assert_eq!(socket.read_byte().unwrap(), b'x');
    assert_eq!(socket.read(1).unwrap_err().message, "The connection was lost.");
    socket.close();
    assert!(socket.is_closed());
    assert_eq!(socket.read(1).unwrap_err().message, "The connection was closed.");
    assert_eq!(socket.write(b"late").unwrap_err().message, "The connection was closed.");
}

#[test]
fn a_unix_socket_path_says_it_isnt_supported() {
    let e = Socket::connect("/tmp/.s.PGSQL.5432", 5432).unwrap_err();
    assert_eq!(e.message, "Unix socket connections aren't supported on Windows.");
}

#[test]
fn a_closed_port_says_so() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let e = Socket::connect("127.0.0.1", port as i64).unwrap_err();
    assert_eq!(e.message, format!("Couldn't connect to 127.0.0.1:{port}."));
    assert!(e.detail.is_some());
    let e = Socket::connect("no-such-host.invalid", 5432).unwrap_err();
    assert_eq!(e.message, "Couldn't connect to no-such-host.invalid:5432.");
}

#[test]
fn an_ipv6_address_in_brackets_connects() {
    let Ok(listener) = std::net::TcpListener::bind("[::1]:0") else { return }; // no IPv6 here
    let port = listener.local_addr().unwrap().port();
    let socket = Socket::connect("[::1]", port as i64).unwrap();
    assert_eq!(socket.host(), "[::1]");
}

#[test]
fn a_byte_stream_can_be_boxed_and_sent_to_another_thread() {
    let mut server = FakeServer::start(|c| {
        c.read(4, Duration::from_secs(3));
    });
    let socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    let mut stream: Box<dyn ByteStream> = Box::new(socket);
    thread::spawn(move || stream.write(b"ping").unwrap()).join().unwrap();
    assert_eq!(server.received(), b"ping");
}
