//! TLSWireTests from WireTests.swift: TLS against a real TLS server (rustls here, `openssl s_server` on the Mac),
//! with certificates made for the test.

mod support;

use std::time::Duration;

use base_core::net::Socket;
use base_core::tls_options::certificates;
use base_core::{ConnectionConfig, DbResult, Tls, TlsOptions};
use support::{message, old_tls_server, p12, temp_file, within, FakeServer, Pki, Setup, TlsServer};

const SECRET: &str = "S3CRET-pass-7a1e";

fn own_ca(pki: &Pki, peer_name: Option<&str>) -> TlsOptions {
    let ca_file = temp_file("ca.pem", pki.ca_pem.as_bytes());
    TlsOptions { ca_file: Some(ca_file), peer_name: peer_name.map(str::to_string), ..TlsOptions::new(Tls::Verify) }
}

/// What a driver that starts with TLS does (Redis, Cassandra, Mongo): connect, then sign in.
fn sign_in_like_redis(port: u16, tls: TlsOptions) -> DbResult<Socket> {
    let mut socket = Socket::connect_tls("127.0.0.1", port as i64, &tls, &[])?;
    socket.write(format!("AUTH {SECRET}\r\n").as_bytes())?;
    Ok(socket)
}

/// The finding itself: with TLS Verify, Redis sent AUTH and the password before the certificate was looked at.
#[test]
fn verify_sends_nothing_to_a_server_whose_certificate_isnt_trusted() {
    let server = TlsServer::start(Setup::new(Pki::ca_and_leaf("localhost")));
    let port = server.port;
    let result = within(30, move || sign_in_like_redis(port, TlsOptions::new(Tls::Verify)));
    assert!(message(&result).contains("certificate isn't trusted"), "{}", message(&result));
    assert!(!server.arrives(SECRET, 1.0), "the password never reached the server");
    assert!(!server.text().contains("AUTH"));
}

#[test]
fn the_handshake_checks_the_certificate_before_the_first_write() {
    let server = TlsServer::start(Setup::new(Pki::ca_and_leaf("localhost")));
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    let e = socket.start_tls(&TlsOptions::new(Tls::Verify)).unwrap_err();
    assert!(e.message.contains("isn't trusted"), "{e}");
    assert!(!socket.is_encrypted());
    assert!(!socket.peer_verified());
    assert!(socket.is_closed(), "a refused server gets nothing more");
}

#[test]
fn require_encrypts_without_checking() {
    let server = TlsServer::start(Setup::new(Pki::ca_and_leaf("localhost")));
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    socket.start_tls(&TlsOptions::new(Tls::Require)).unwrap();
    assert!(socket.is_encrypted());
    assert!(!socket.peer_verified(), "encrypted, but nothing says who the server is");
    socket.write(b"hello through tls\n").unwrap();
    assert!(server.arrives("hello through tls", 3.0));
}

#[test]
fn verify_with_your_own_ca_checks_the_name_too() {
    // As in the Swift test: the server's certificate is self-signed, marked as a CA, and is the CA file itself.
    let pki = Pki::self_signed_ca("localhost");
    let server = TlsServer::start(Setup::new(pki.clone()));
    // The certificate is for "localhost"; the connection goes to 127.0.0.1, as it does through a tunnel.
    let mut good = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    good.start_tls(&own_ca(&pki, Some("localhost"))).unwrap();
    assert!(good.is_encrypted() && good.peer_verified());
    good.write(b"checked and sent\n").unwrap();
    assert!(server.arrives("checked and sent", 3.0));
    good.close();

    let mut wrong_name = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    let e = wrong_name.start_tls(&own_ca(&pki, Some("db.example.com"))).unwrap_err();
    assert!(
        e.message.contains("isn't trusted for db.example.com"),
        "the right CA, but a certificate for another name: {e}"
    );

    let mut by_address = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    assert!(by_address.start_tls(&own_ca(&pki, None)).is_err(), "the certificate doesn't name 127.0.0.1");

    // A CA file that holds some other certificate isn't a pass either.
    let other = Pki::self_signed_ca("localhost");
    let mut stranger = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    assert!(stranger.start_tls(&own_ca(&other, Some("localhost"))).is_err());
}

#[test]
fn a_certificate_you_chose_must_still_be_in_date() {
    let pki = Pki::self_signed_ca_until("localhost", 2020);
    let server = TlsServer::start(Setup::new(pki.clone()));
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    let e = socket.start_tls(&own_ca(&pki, Some("localhost"))).unwrap_err();
    assert_eq!(e.message, "The server's TLS certificate isn't trusted for localhost.");
    assert!(e.detail.unwrap_or_default().starts_with("It has expired."));
}

#[test]
fn verify_with_a_ca_and_a_server_certificate_it_signed() {
    let pki = Pki::ca_and_leaf("localhost");
    let server = TlsServer::start(Setup::new(pki.clone()));
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    socket.start_tls(&own_ca(&pki, Some("localhost"))).unwrap();
    assert!(socket.peer_verified());
    socket.write(b"signed by your own CA\n").unwrap();
    assert!(server.arrives("signed by your own CA", 3.0));

    let mut wrong_name = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    let e = wrong_name.start_tls(&own_ca(&pki, Some("db.example.com"))).unwrap_err();
    assert_eq!(e.message, "The server's TLS certificate isn't trusted for db.example.com.");
    let detail = e.detail.unwrap_or_default();
    assert!(detail.contains("If the server has its own certificate authority, choose its CA file."), "{detail}");
    assert!(detail.contains("set TLS to Require"));
}

#[test]
fn tls_from_the_first_byte_reads_and_writes_through_tls() {
    let server = TlsServer::start(Setup::new(Pki::ca_and_leaf("localhost")));
    let mut socket = Socket::connect_tls("127.0.0.1", server.port as i64, &TlsOptions::new(Tls::Require), &[]).unwrap();
    assert!(socket.is_encrypted());
    socket.write(b"PING\r\n").unwrap();
    assert!(server.arrives("PING", 3.0));
}

#[test]
fn an_old_tls_server_gets_a_clear_error() {
    for alert in [false, true] {
        let server = old_tls_server(alert);
        let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
        let e = socket.start_tls(&TlsOptions::new(Tls::Require)).unwrap_err();
        assert_eq!(
            e.message, "The server only speaks an old TLS version that this app doesn't use.",
            "alert {alert}: {e}"
        );
        assert!(e.detail.unwrap_or_default().contains("TLS 1.2"));
        assert!(socket.is_closed());
    }
}

#[test]
fn plain_bytes_before_tls_end_the_connection() {
    // A server that agrees to TLS ("S") and sends more in the clear right behind it.
    let server = FakeServer::start(|c| {
        c.write(b"Sinjected");
        c.read_available(Duration::from_millis(500));
    });
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    assert_eq!(socket.read_byte().unwrap(), b'S');
    std::thread::sleep(Duration::from_millis(100));
    let e = socket.start_tls(&TlsOptions::new(Tls::Require)).unwrap_err();
    assert_eq!(e.message, "The server sent data before TLS started.");
    assert_eq!(e.detail.as_deref(), Some("The connection was closed, because that data can't be trusted."));
    assert!(socket.is_closed());
}

#[test]
fn a_client_certificate_from_a_p12_is_presented() {
    let (client_ca, client_cert, client_key) = Pki::client();
    let mut setup = Setup::new(Pki::ca_and_leaf("localhost"));
    setup.client_ca = Some(client_ca);
    let server = TlsServer::start(setup);
    let p12_file = temp_file("client.p12", &p12(&client_cert, &client_key, "p12-pass"));

    let mut config = ConnectionConfig { tls: Tls::Require, ..Default::default() };
    config.client_cert_file = p12_file.to_string_lossy().into_owned();
    let options = TlsOptions::load(&config, Some("p12-pass")).unwrap();
    assert_eq!(options.client_cert.as_deref(), Some(p12_file.as_path()));
    let mut socket = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    socket.start_tls(&options).unwrap();
    socket.write(b"with a client certificate\n").unwrap();
    assert!(server.arrives("with a client certificate", 3.0));

    // Without it, the server turns the connection down and nothing arrives.
    let mut bare = Socket::connect("127.0.0.1", server.port as i64).unwrap();
    if bare.start_tls(&TlsOptions::new(Tls::Require)).is_ok() {
        let _ = bare.write(b"without a certificate\n");
    }
    assert!(!server.arrives("without a certificate", 0.5));
}

#[test]
fn a_wrong_p12_password_says_so() {
    let (_, client_cert, client_key) = Pki::client();
    let p12_file = temp_file("client.p12", &p12(&client_cert, &client_key, "right"));
    let mut config = ConnectionConfig { tls: Tls::Verify, ..Default::default() };
    config.client_cert_file = p12_file.to_string_lossy().into_owned();
    let e = TlsOptions::load(&config, Some("wrong")).unwrap_err();
    assert_eq!(e.message, "The client certificate couldn't be opened.");
    assert_eq!(e.detail.as_deref(), Some("The .p12 password is wrong."));

    config.client_cert_file = temp_file("not.p12", b"not a p12").to_string_lossy().into_owned();
    let e = TlsOptions::load(&config, None).unwrap_err();
    assert_eq!(e.message, "The client certificate couldn't be opened.");
    assert!(e.detail.unwrap_or_default().contains("openssl pkcs12 -export"));

    config.client_cert_file = "/no/such/client.p12".into();
    assert_eq!(TlsOptions::load(&config, None).unwrap_err().message, "The client certificate can't be read.");
}

#[test]
fn ca_files_hold_pem_or_der() {
    let a = Pki::ca_and_leaf("localhost");
    let b = Pki::self_signed_ca("localhost");
    assert_eq!(certificates(format!("{}\n{}", a.ca_pem, b.ca_pem).as_bytes()).len(), 2);
    assert_eq!(certificates(a.ca_der.as_ref()), vec![a.ca_der.clone()]);
    assert!(certificates(b"no certificate here").is_empty());
    assert!(certificates(b"-----BEGIN CERTIFICATE-----\n!!!\n-----END CERTIFICATE-----\n").is_empty());

    let mut config = ConnectionConfig { tls: Tls::Verify, ..Default::default() };
    config.ca_file = temp_file("ca.pem", a.ca_pem.as_bytes()).to_string_lossy().into_owned();
    let options = TlsOptions::load(&config, None).unwrap();
    assert_eq!(options.mode, Tls::Verify);
    assert!(options.ca_file.is_some());

    config.ca_file = temp_file("ca.pem", b"nothing").to_string_lossy().into_owned();
    let e = TlsOptions::load(&config, None).unwrap_err();
    assert_eq!(e.message, "The CA file has no certificates in it.");
    assert_eq!(e.detail.as_deref(), Some(config.ca_file.as_str()));
    config.ca_file = "/no/such/ca.pem".into();
    assert_eq!(TlsOptions::load(&config, None).unwrap_err().message, "The CA file can't be read.");

    // No files: only the mode.
    let plain = TlsOptions::load(&ConnectionConfig { tls: Tls::Prefer, ..Default::default() }, None).unwrap();
    assert_eq!(plain, TlsOptions::new(Tls::Prefer));
}

#[test]
fn a_tilde_means_the_home_folder() {
    let config = ConnectionConfig { ca_file: "~/no-such-folder-mb/ca.pem".into(), ..Default::default() };
    let e = TlsOptions::load(&config, None).unwrap_err();
    let detail = e.detail.unwrap_or_default();
    assert!(!detail.starts_with('~') && detail.ends_with("no-such-folder-mb/ca.pem"), "{detail}");
}

#[test]
fn alpn_is_offered_when_asked() {
    let mut setup = Setup::new(Pki::ca_and_leaf("localhost"));
    setup.alpn = vec![b"tds/8.0".to_vec()];
    let server = TlsServer::start(setup);
    let mut socket =
        Socket::connect_tls("127.0.0.1", server.port as i64, &TlsOptions::new(Tls::Require), &[b"tds/8.0"]).unwrap();
    assert_eq!(socket.alpn_protocol(), Some(b"tds/8.0".to_vec()));
    socket.write(b"prelogin").unwrap();
    assert!(server.arrives("prelogin", 3.0));
    assert_eq!(server.alpn(), Some(b"tds/8.0".to_vec()));
}
