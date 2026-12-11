//! HTTPClient (HTTP.swift): the HTTPS test from WireTests.swift, the session move from SecurityTests.swift, and
//! the redirect, cancel and size rules.

mod support;

use std::thread;
use std::time::{Duration, Instant};

use base_core::http::{self, HttpClient, Response};
use base_core::{DbResult, Tls, TlsOptions};
use support::{http_answer, message, temp_file, within, FakeServer, HttpServer, Pki, Setup, TlsServer};
use url::Url;

const SECRET: &str = "S3CRET-pass-7a1e";

fn get(options: TlsOptions, url: &Url) -> DbResult<Response> {
    let mut client = HttpClient::new(options, "127.0.0.1");
    client.set_timeout(Duration::from_secs(10));
    let url = url.clone();
    within(30, move || client.send(&url, "GET", &[("Authorization", &format!("Bearer {SECRET}"))], None))
}

#[test]
fn https_checks_the_certificate_unless_require_was_chosen() {
    let pki = Pki::ca_and_leaf("localhost");
    let mut setup = Setup::new(pki.clone());
    setup.www = true;
    let server = TlsServer::start(setup);
    let url = Url::parse(&format!("https://127.0.0.1:{}/", server.port)).unwrap();
    // Prefer used to accept any certificate here; a token went to whoever answered.
    for mode in [Tls::Prefer, Tls::Verify, Tls::Off] {
        let result = get(TlsOptions::new(mode), &url);
        assert!(message(&result).contains("certificate isn't trusted"), "{mode:?}: {}", message(&result));
    }
    assert!(!server.text().contains(SECRET), "no token went to a server that wasn't checked");
    let response = get(TlsOptions::new(Tls::Require), &url).expect("Require accepts the certificate");
    assert_eq!(response.status, 200);
    assert_eq!(response.text(), "ok\n");
    assert_eq!(response.headers.get("content-type").map(String::as_str), Some("text/plain"));
    // Your own CA and the name the certificate is for.
    let ca_file = temp_file("ca.pem", pki.ca_pem.as_bytes());
    let mut options =
        TlsOptions { ca_file: Some(ca_file), peer_name: Some("localhost".into()), ..TlsOptions::new(Tls::Verify) };
    assert_eq!(get(options.clone(), &url).expect("your own CA is trusted for its name").status, 200);
    options.peer_name = Some("db.example.com".into());
    assert!(message(&get(options, &url)).contains("certificate isn't trusted"));
}

#[test]
fn a_server_can_only_move_a_session_within_its_own_domain() {
    let base = Url::parse("https://db-org.aws-eu-west-1.turso.io").unwrap();
    let may = |next: &str| Url::parse(next).map(|n| http::may_move(&base, &n)).unwrap_or(false);
    assert!(may("https://db-org.aws-eu-west-1.turso.io/v2"));
    assert!(may("https://node7.aws-eu-west-1.turso.io"));
    assert!(!may("https://collector.example.com"));
    assert!(!may("http://db-org.aws-eu-west-1.turso.io"), "not down to plain HTTP");
    assert!(!may("https://db-org.aws-eu-west-1.turso.io:8443"));
    assert!(!may("https://turso.io.example.com"));
    assert!(!may("https://user@node7.aws-eu-west-1.turso.io"));
    let local = Url::parse("http://127.0.0.1:8080").unwrap();
    assert!(http::may_move(&local, &Url::parse("http://127.0.0.1:8080/x").unwrap()));
    assert!(!http::may_move(&local, &Url::parse("https://127.0.0.2").unwrap()));
}

#[test]
fn redirects_stay_on_the_same_server() {
    let elsewhere = HttpServer::start(|_| http_answer("200 OK", &[], "stolen"));
    let target = format!("http://127.0.0.1:{}/collect", elsewhere.port);
    let server = HttpServer::start(move |request| {
        if request.starts_with("GET /away ") {
            http_answer("302 Found", &[("Location", &target)], "")
        } else if request.starts_with("POST /here ") {
            http_answer("303 See Other", &[("Location", "/final")], "")
        } else if request.starts_with("GET /final ") {
            http_answer("200 OK", &[], "final")
        } else {
            http_answer("404 Not Found", &[], "")
        }
    });
    let base = format!("http://127.0.0.1:{}", server.port);
    let client = HttpClient::new(TlsOptions::new(Tls::Off), "127.0.0.1");
    let token = [("Authorization", "Bearer moved-token")];

    // The token must not follow a redirect to another server: the 302 itself comes back.
    let away = client.send(&Url::parse(&format!("{base}/away")).unwrap(), "GET", &token, None).unwrap();
    assert_eq!(away.status, 302);
    assert!(elsewhere.requests().is_empty(), "nothing went to the other server");

    // On the same server it is followed, as a GET after a 303.
    let here = client.send(&Url::parse(&format!("{base}/here")).unwrap(), "POST", &token, Some(b"q=1")).unwrap();
    assert_eq!((here.status, here.text()), (200, "final".to_string()));
    let last = server.requests().into_iter().find(|r| r.starts_with("GET /final ")).unwrap();
    assert!(last.contains("moved-token"));
}

#[test]
fn cancel_stops_a_request_in_flight() {
    // A server that takes the request and never answers.
    let silent = FakeServer::start(|c| {
        c.read_available(Duration::from_secs(5));
    });
    let client = std::sync::Arc::new(HttpClient::new(TlsOptions::new(Tls::Off), "127.0.0.1"));
    let canceller = client.canceller();
    let stopper = thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        canceller();
    });
    let started = Instant::now();
    let url = Url::parse(&format!("http://127.0.0.1:{}/slow", silent.port)).unwrap();
    let worker = client.clone();
    let result = within(10, move || worker.send(&url, "GET", &[], None));
    stopper.join().unwrap();
    assert_eq!(result.unwrap_err().message, "Stopped.");
    assert!(started.elapsed() < Duration::from_secs(3));

    // The client still works afterwards.
    let server = HttpServer::start(|_| http_answer("200 OK", &[], "again"));
    let url = Url::parse(&format!("http://127.0.0.1:{}/", server.port)).unwrap();
    assert_eq!(client.send(&url, "GET", &[], None).unwrap().text(), "again");
}

#[test]
fn an_answer_too_large_is_refused() {
    let server = HttpServer::start(|_| http_answer("200 OK", &[], &"x".repeat(100)));
    let mut client = HttpClient::new(TlsOptions::new(Tls::Off), "127.0.0.1");
    client.set_max_body(10);
    let url = Url::parse(&format!("http://127.0.0.1:{}/", server.port)).unwrap();
    let e = client.send(&url, "GET", &[], None).unwrap_err();
    assert_eq!(e.detail.as_deref(), Some("An answer of more than 10 bytes."));
    assert_eq!(HttpClient::MAX_BODY, base_core::net::MAX_MESSAGE);
}

#[test]
fn json_goes_out_and_comes_back() {
    let server = HttpServer::start(|request| {
        let ok = request.contains("content-type: application/json") && request.contains(r#"{"sql":"select 1"}"#);
        http_answer("200 OK", &[("Content-Type", "application/json")], if ok { r#"{"rows":[[1]]}"# } else { "{}" })
    });
    let client = HttpClient::new(TlsOptions::new(Tls::Off), "127.0.0.1");
    let url = Url::parse(&format!("http://127.0.0.1:{}/query", server.port)).unwrap();
    let (status, json) = client.json(&url, "POST", &[], Some(&serde_json::json!({"sql": "select 1"}))).unwrap();
    assert_eq!(status, 200);
    assert_eq!(json, Some(serde_json::json!({"rows": [[1]]})));
    assert!(server.requests()[0].to_ascii_lowercase().contains("accept: application/json"));
}

#[test]
fn a_server_that_isnt_there_says_so() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let client = HttpClient::new(TlsOptions::new(Tls::Off), "127.0.0.1");
    let e = client.send(&Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap(), "GET", &[], None).unwrap_err();
    assert_eq!(e.message, "Couldn't reach 127.0.0.1.");
}

#[test]
fn endpoints_refuse_plain_http_to_far_servers() {
    let url = |host: &str, port: i64, tls: Tls| http::endpoint(host, port, tls).map(|u| u.to_string());
    assert_eq!(url("db.example.com", 8443, Tls::Require).unwrap(), "https://db.example.com:8443/");
    assert_eq!(url("db.example.com", 443, Tls::Verify).unwrap(), "https://db.example.com/");
    assert_eq!(url("db.example.com", 8123, Tls::Off).unwrap(), "http://db.example.com:8123/");
    assert_eq!(url("libsql://mydb.turso.io", 0, Tls::Verify).unwrap(), "https://mydb.turso.io/");
    assert_eq!(url("http://127.0.0.1:8123", 0, Tls::Require).unwrap(), "http://127.0.0.1:8123/");
    assert_eq!(url("http://db.example.com", 0, Tls::Off).unwrap(), "http://db.example.com/");
    let e = http::endpoint("http://db.example.com", 0, Tls::Require).unwrap_err();
    assert_eq!(
        e.message,
        "http://db.example.com is a plain HTTP address, so the sign-in would cross the network as plain text."
    );
    assert!(e.detail.unwrap_or_default().starts_with("Nothing was sent."));
    assert_eq!(
        http::endpoint("ftp://db.example.com", 0, Tls::Off).unwrap_err().message,
        "ftp://db.example.com isn't a valid address."
    );
    assert!(http::endpoint("", 0, Tls::Off).is_err());

    assert!(http::token_endpoint("https://oauth2.googleapis.com/token").is_ok());
    assert!(http::token_endpoint("http://10.0.0.5:9050/token").is_ok(), "an emulator on a private network");
    let e = http::token_endpoint("http://example.com/token").unwrap_err();
    assert_eq!(e.message, "http://example.com/token isn't an HTTPS address.");
    assert_eq!(http::token_endpoint("nonsense").unwrap_err().message, "nonsense isn't a valid address.");

    assert_eq!(http::base_url("h", 443, true).unwrap().as_str(), "https://h/");
    assert_eq!(http::base_url("h", 0, false).unwrap().as_str(), "http://h/");
    assert_eq!(http::base_url("HTTPS://h:9/p", 1, false).unwrap().as_str(), "https://h:9/p");
}
