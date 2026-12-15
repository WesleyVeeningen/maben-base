//! `HTTPClient` from HTTP.swift: a blocking HTTPS client for the engines reached over HTTP (ClickHouse, libSQL, D1,
//! Snowflake, BigQuery), with a cancel that stops the request in flight. The server's certificate is always
//! checked, against Windows' trusted roots or your own CA, unless the connection is set to TLS Require: a token or
//! password never goes to a server that could be anyone by default.
//!
//! ureq does the HTTP; the TLS under it is ours (`net::tls`), so it follows the same certificate rules as every
//! other connection, and the name checked is the server's even through an SSH tunnel.

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::{ClientConfig, ClientConnection, StreamOwned};
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{
    Buffers, ConnectionDetails, Connector, Either, LazyBuffers, NextTimeout, TcpConnector, Transport, TransportAdapter,
};
use ureq::Agent;
use url::Url;

use crate::connection::Tls;
use crate::driver::Canceller;
use crate::model::{DatabaseError, DbResult};
use crate::net::{tls, MAX_MESSAGE};
use crate::tls_options::TlsOptions;

/// The most redirects followed for one request.
const MAX_REDIRECTS: usize = 10;

pub struct HttpClient {
    tls: TlsOptions,
    host: String,
    timeout: Duration,
    max_body: usize,
    /// Replaced by a fresh one on every cancel: stopping an agent stops its requests for good.
    agent: Arc<Mutex<Agent>>,
    stopped: Arc<AtomicBool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    /// Header names in lower case; a header sent more than once has its values joined with ", ".
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

impl HttpClient {
    /// The largest answer kept. A server can't make the app hold more than this.
    pub const MAX_BODY: usize = MAX_MESSAGE;

    /// `host` names the server in messages. The CA file and client certificate are read on the first request.
    pub fn new(tls: TlsOptions, host: &str) -> HttpClient {
        let timeout = Duration::from_secs(600);
        let agent = make_agent(&tls, timeout);
        HttpClient {
            tls,
            host: host.to_string(),
            timeout,
            max_body: Self::MAX_BODY,
            agent: Arc::new(Mutex::new(agent)),
            stopped: Arc::new(AtomicBool::new(false)),
        }
    }

    /// How long one request may take, from connecting to the last byte of the answer.
    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout;
        *self.agent.lock().unwrap() = make_agent(&self.tls, timeout);
    }

    /// A lower limit than `MAX_BODY` for the answers this client keeps.
    pub fn set_max_body(&mut self, bytes: usize) {
        self.max_body = bytes.min(Self::MAX_BODY);
    }

    pub fn send(&self, url: &Url, method: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> DbResult<Response> {
        self.stopped.store(false, Ordering::SeqCst);
        let agent = self.agent.lock().unwrap().clone();
        let name = url.host_str().unwrap_or(&self.host).to_string();
        let mut current = url.clone();
        let mut method = method.to_string();
        let mut body = body.map(<[u8]>::to_vec);
        for _ in 0..=MAX_REDIRECTS {
            let response = self.once(&agent, &current, &method, headers, body.as_deref(), &name)?;
            let location = response.headers.get("location").filter(|_| (300..400).contains(&response.status));
            let Some(next) = location.and_then(|l| current.join(l).ok()) else { return Ok(response) };
            // A redirect is followed only to the same server over HTTPS (or within this computer and private
            // networks): the request carries the password or token in its headers, and they must not follow a
            // redirect elsewhere.
            if !same_server(url, &next) || !(next.scheme() == "https" || url.scheme() == "http") {
                return Ok(response);
            }
            if response.status == 303 || (matches!(response.status, 301 | 302) && method == "POST") {
                method = "GET".into();
                body = None;
            }
            current = next;
        }
        Err(DatabaseError::new(format!("Couldn't reach {name}.")).with_detail("It redirected too many times."))
    }

    fn once(
        &self,
        agent: &Agent,
        url: &Url,
        method: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
        name: &str,
    ) -> DbResult<Response> {
        let mut request = ureq::http::Request::builder().method(method).uri(url.as_str());
        for (k, v) in headers {
            request = request.header(*k, *v);
        }
        let invalid =
            |e: ureq::http::Error| DatabaseError::new(format!("Couldn't reach {name}.")).with_detail(e.to_string());
        let result = match body {
            Some(body) => agent.run(request.body(body.to_vec()).map_err(invalid)?),
            None => agent.run(request.body(()).map_err(invalid)?),
        };
        let mut response = result.map_err(|e| self.failure(e, name))?;
        let mut out = Response { status: response.status().as_u16(), headers: BTreeMap::new(), body: Vec::new() };
        for (k, v) in response.headers() {
            let value = String::from_utf8_lossy(v.as_bytes()).into_owned();
            out.headers
                .entry(k.as_str().to_ascii_lowercase())
                .and_modify(|e| *e = format!("{e}, {value}"))
                .or_insert(value);
        }
        out.body = response
            .body_mut()
            .with_config()
            .limit(self.max_body as u64)
            .read_to_vec()
            .map_err(|e| self.failure(e, name))?;
        Ok(out)
    }

    fn failure(&self, error: ureq::Error, name: &str) -> DatabaseError {
        if self.stopped.load(Ordering::SeqCst) {
            return DatabaseError::new("Stopped.");
        }
        let unreachable = |detail: String| DatabaseError::new(format!("Couldn't reach {name}.")).with_detail(detail);
        match error {
            ureq::Error::BodyExceedsLimit(_) => {
                DatabaseError::malformed_reply(Some(format!("An answer of more than {} bytes.", self.max_body)))
            }
            ureq::Error::Io(e) => {
                if let Some(ours) = e.get_ref().and_then(|e| e.downcast_ref::<DatabaseError>()) {
                    return ours.clone();
                }
                if let Some(e) = e.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
                    return tls::tls_error(e, self.tls.peer_name.as_deref().unwrap_or(name));
                }
                unreachable(e.to_string())
            }
            ureq::Error::Timeout(_) => {
                unreachable(format!("It didn't answer within {} seconds.", self.timeout.as_secs()))
            }
            e => unreachable(e.to_string()),
        }
    }

    /// Sends JSON (when there's a body) and reads the answer as JSON: the status and the parsed answer, or None
    /// when it isn't JSON.
    pub fn json(
        &self,
        url: &Url,
        method: &str,
        headers: &[(&str, &str)],
        body: Option<&serde_json::Value>,
    ) -> DbResult<(u16, Option<serde_json::Value>)> {
        let mut h: Vec<(&str, &str)> = headers.to_vec();
        let data = body.map(|b| serde_json::to_vec(b).expect("a JSON value serializes"));
        if data.is_some() {
            h.push(("Content-Type", "application/json"));
        }
        h.push(("Accept", "application/json"));
        let r = self.send(url, method, &h, data.as_deref())?;
        Ok((r.status, serde_json::from_slice(&r.body).ok()))
    }

    /// Stops the request in flight; the client stays usable.
    pub fn cancel(&self) {
        cancel(&self.agent, &self.stopped, &self.tls, self.timeout);
    }

    pub fn canceller(&self) -> Canceller {
        let (agent, stopped, tls, timeout) = (self.agent.clone(), self.stopped.clone(), self.tls.clone(), self.timeout);
        Arc::new(move || cancel(&agent, &stopped, &tls, timeout))
    }

    pub fn close(&self) {
        self.agent.lock().unwrap().clone().shutdown();
    }
}

fn cancel(agent: &Mutex<Agent>, stopped: &AtomicBool, tls: &TlsOptions, timeout: Duration) {
    stopped.store(true, Ordering::SeqCst);
    let old = std::mem::replace(&mut *agent.lock().unwrap(), make_agent(tls, timeout));
    old.shutdown();
}

fn make_agent(options: &TlsOptions, timeout: Duration) -> Agent {
    let config = Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        // Proxies would go around our TLS: connections go straight to the server, as the other engines' do.
        .proxy(None)
        .timeout_global(Some(timeout))
        .build();
    // TLS Require accepts any certificate because you chose that; every other mode checks it, Off included,
    // since an https:// address still deserves the check.
    let settings = tls::client_config(options, options.mode != Tls::Require, &[]);
    let connector = TcpConnector::default().chain(TlsConnector { settings, peer_name: options.peer_name.clone() });
    Agent::with_parts(config, connector, DefaultResolver::default())
}

/// Same host and port.
fn same_server(a: &Url, b: &Url) -> bool {
    let host = |u: &Url| u.host_str().map(str::to_ascii_lowercase);
    host(a) == host(b) && a.port_or_known_default() == b.port_or_known_default()
}

// MARK: TLS under ureq

struct TlsConnector {
    /// The handshake settings, or why they couldn't be made (a CA file that can't be read, say).
    settings: DbResult<Arc<ClientConfig>>,
    peer_name: Option<String>,
}

impl fmt::Debug for TlsConnector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsConnector").field("peer_name", &self.peer_name).finish()
    }
}

fn io_error(e: DatabaseError) -> ureq::Error {
    ureq::Error::Io(io::Error::other(e))
}

impl<In: Transport> Connector<In> for TlsConnector {
    type Out = Either<In, TlsTransport>;

    fn connect(&self, details: &ConnectionDetails, chained: Option<In>) -> Result<Option<Self::Out>, ureq::Error> {
        let Some(transport) = chained else { return Ok(None) };
        if !details.needs_tls() || transport.is_tls() {
            return Ok(Some(Either::A(transport)));
        }
        let config = self.settings.clone().map_err(io_error)?;
        let host = details.uri.host().unwrap_or_default();
        // Through a tunnel the request goes to 127.0.0.1, but the certificate is still the server's.
        let peer = self.peer_name.clone().unwrap_or_else(|| host.to_string());
        let mut connection = ClientConnection::new(config, tls::server_name(&peer).map_err(io_error)?)
            .map_err(|e| io_error(DatabaseError::new("TLS couldn't start.").with_detail(e.to_string())))?;
        let mut wire = TransportAdapter::new(transport.boxed(), details.current_time.clone());
        wire.set_timeout(details.timeout);
        while connection.is_handshaking() {
            connection.complete_io(&mut wire).map_err(|e| io_error(tls::handshake_error(&e, &peer)))?;
        }
        let buffers = LazyBuffers::new(details.config.input_buffer_size(), details.config.output_buffer_size());
        Ok(Some(Either::B(TlsTransport { buffers, stream: StreamOwned::new(connection, wire) })))
    }
}

pub struct TlsTransport {
    buffers: LazyBuffers,
    stream: StreamOwned<ClientConnection, TransportAdapter>,
}

impl fmt::Debug for TlsTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TlsTransport").finish()
    }
}

impl Transport for TlsTransport {
    fn buffers(&mut self) -> &mut dyn Buffers {
        &mut self.buffers
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        use io::Write;
        self.stream.get_mut().set_timeout(timeout);
        let output = &self.buffers.output()[..amount];
        self.stream.write_all(output)?;
        Ok(())
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        use io::Read;
        self.stream.get_mut().set_timeout(timeout);
        let input = self.buffers.input_append_buf();
        let amount = self.stream.read(input)?;
        self.buffers.input_appended(amount);
        Ok(amount > 0)
    }

    fn is_open(&mut self) -> bool {
        self.stream.get_mut().get_mut().is_open()
    }

    fn is_tls(&self) -> bool {
        true
    }
}

// MARK: Addresses

/// http(s)://host[:port] from a host field that may already be a URL.
pub fn base_url(host: &str, port: i64, secure: bool) -> Option<Url> {
    let lower = host.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Url::parse(host).ok();
    }
    let default_port = if secure { 443 } else { 80 };
    let port_part = if port == 0 || port == default_port { String::new() } else { format!(":{port}") };
    Url::parse(&format!("{}://{host}{port_part}", if secure { "https" } else { "http" })).ok()
}

/// Where an engine reached over HTTP is: `base_url`, refused when it would send the password or token as plain
/// text to a server out on the internet without you having chosen TLS Off. An http:// address in the host field
/// doesn't count as that choice: it can come from a pasted URL or an imported file.
pub fn endpoint(host: &str, port: i64, tls: Tls) -> DbResult<Url> {
    let field = match host.get(..9) {
        Some(scheme) if scheme.eq_ignore_ascii_case("libsql://") => format!("https://{}", &host[9..]),
        _ => host.to_string(),
    };
    let lower = field.to_ascii_lowercase();
    let invalid = || DatabaseError::new(format!("{host} isn't a valid address."));
    // A field with another scheme in it is no address for HTTP.
    if lower.contains("://") && !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(invalid());
    }
    let url = base_url(&field, port, tls != Tls::Off).ok_or_else(invalid)?;
    let name = url.host_str().filter(|h| !h.is_empty()).ok_or_else(invalid)?;
    if url.scheme() == "http" && tls != Tls::Off && !host_scope::is_local(name) {
        return Err(DatabaseError::new(format!(
            "{host} is a plain HTTP address, so the sign-in would cross the network as plain text."
        ))
        .with_detail(
            "Nothing was sent. Use an https:// address, or set TLS to Off if you really want a plain connection to \
             this server.",
        ));
    }
    Ok(url)
}

/// Whether a server may move the rest of a session to `next` (libSQL's base_url): only to HTTPS on the same server
/// or one in the same domain, since every request carries the token. Without that, whoever answers once could send
/// the token anywhere.
pub fn may_move(current: &Url, next: &Url) -> bool {
    let (Some(a), Some(b)) = (current.host_str(), next.host_str()) else { return false };
    let (a, b) = (a.to_ascii_lowercase(), b.to_ascii_lowercase());
    if !next.username().is_empty() || next.password().is_some() {
        return false;
    }
    if a == b {
        return next.scheme() == current.scheme() && next.port() == current.port();
    }
    next.scheme() == "https" && !host_scope::is_address(&a) && host_scope::srv_target_allowed(&b, &a)
}

/// An address a token may be sent to: HTTPS, or plain HTTP only on this computer or a private network (an
/// emulator). Used where there's no TLS setting to turn off by hand.
pub fn token_endpoint(text: &str) -> DbResult<Url> {
    let url = Url::parse(text)
        .ok()
        .filter(|u| u.host_str().is_some_and(|h| !h.is_empty()))
        .ok_or_else(|| DatabaseError::new(format!("{text} isn't a valid address.")))?;
    let local_http = url.scheme() == "http" && host_scope::is_local(url.host_str().unwrap_or_default());
    if url.scheme() != "https" && !local_http {
        return Err(DatabaseError::new(format!("{text} isn't an HTTPS address.")).with_detail(
            "The sign-in would cross the network as plain text. Plain HTTP is only used on this computer or a private \
             network.",
        ));
    }
    Ok(url)
}

/// `HostScope.isLocal`/`isAddress` (Connection.swift) and `MongoDriver.srvTargetAllowed` (Mongo.swift), as far as
/// the HTTP rules need them. Core-A owns `HostScope` and the Mongo thread `srvTargetAllowed`: once those are merged,
/// these should call them instead.
mod host_scope {
    use super::*;

    /// The host out of a field that may be a bracketed IPv6 address or carry a zone.
    fn name(field: &str) -> String {
        let mut h = field.trim().to_ascii_lowercase();
        if let Some(inner) = h.strip_prefix('[').and_then(|r| r.split(']').next()) {
            h = inner.to_string();
        }
        if let Some(zone) = h.find('%') {
            h.truncate(zone);
        }
        h
    }

    /// An IP address rather than a name.
    pub fn is_address(host: &str) -> bool {
        let h = name(host);
        h.parse::<Ipv4Addr>().is_ok() || h.parse::<Ipv6Addr>().is_ok()
    }

    fn is_local_v4(b: [u8; 4]) -> bool {
        b[0] == 127
            || b[0] == 10
            || (b[0] == 172 && (16..=31).contains(&b[1]))
            || (b[0] == 192 && b[1] == 168)
            || (b[0] == 169 && b[1] == 254)
    }

    /// localhost, 127.0.0.0/8, ::1, a .local name, a private address (10/8, 172.16/12, 192.168/16, fc00::/7), or a
    /// link-local address.
    pub fn is_local(host: &str) -> bool {
        let h = name(host);
        if h.is_empty() || h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") {
            return true;
        }
        if let Ok(v4) = h.parse::<Ipv4Addr>() {
            return is_local_v4(v4.octets());
        }
        if let Ok(v6) = h.parse::<Ipv6Addr>() {
            let b = v6.octets();
            return v6 == Ipv6Addr::LOCALHOST
                || (b[0] == 0xFE && b[1] & 0xC0 == 0x80)
                || b[0] & 0xFE == 0xFC
                || v6.to_ipv4_mapped().is_some_and(|v4| is_local_v4(v4.octets()));
        }
        false
    }

    fn is_host_name(host: &str) -> bool {
        !host.is_empty()
            && host.len() <= 253
            && !host.starts_with('-')
            && !host.starts_with('.')
            && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    }

    /// A server another names must be in the same domain as the name you asked for (the name without its first
    /// label). A name of one or two labels must be the whole ending.
    pub fn srv_target_allowed(target: &str, host: &str) -> bool {
        let t = target.to_ascii_lowercase();
        let t = t.trim_matches('.');
        let h = host.to_ascii_lowercase();
        let h = h.trim_matches('.');
        let labels: Vec<&str> = h.split('.').collect();
        let parent = if labels.len() >= 3 { labels[1..].join(".") } else { h.to_string() };
        is_host_name(t) && t.ends_with(&format!(".{parent}"))
    }
}
