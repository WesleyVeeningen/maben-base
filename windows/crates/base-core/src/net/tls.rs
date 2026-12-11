//! `TLSTrust` and the settings half of `TLSSession` from Socket.swift, on rustls. Checking a server's certificate
//! works the same way for every transport: the Windows certificate store (through rustls-platform-verifier), or
//! only your own CA when you chose a CA file. rustls speaks TLS 1.2 and 1.3 only; a server that offers nothing
//! newer than 1.1 gets an error that says so.

use std::io;
use std::sync::{Arc, OnceLock};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    AlertDescription, CertificateError, ClientConfig, DigitallySignedStruct, PeerIncompatible, RootCertStore,
    SignatureScheme,
};

use crate::der::Der;
use crate::model::{DatabaseError, DbResult};
use crate::tls_options::TlsOptions;

/// ring rather than aws-lc: it builds for Windows from a Mac without cmake and NASM. rustls marks it deprecated
/// because ring has no post-quantum key exchange; swapping in `aws_lc_rs::default_provider()` here is the whole
/// change once the build has those tools.
#[allow(deprecated)]
pub fn provider() -> Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls::crypto::ring::default_provider())).clone()
}

/// The handshake settings for `options`. With `verify`, the server's certificate must be valid for the name and
/// chain to a root Windows trusts, or only to your own CA when there is a CA file. Without it any certificate is
/// accepted (TLS Require, and Prefer on the engines that ask for TLS first), though the handshake's signatures are
/// still checked. A client certificate is offered when the options have one; `alpn` names the protocols to offer.
pub fn client_config(options: &TlsOptions, verify: bool, alpn: &[&[u8]]) -> DbResult<Arc<ClientConfig>> {
    let provider = provider();
    let failed = |e: rustls::Error| DatabaseError::new("TLS couldn't start.").with_detail(e.to_string());
    let verifier: Arc<dyn ServerCertVerifier> = if !verify {
        Arc::new(AnyCertificate { provider: provider.clone() })
    } else {
        let anchors = options.anchors()?;
        if anchors.is_empty() {
            Arc::new(rustls_platform_verifier::Verifier::new(provider.clone()).map_err(failed)?)
        } else {
            Arc::new(OwnCa::new(anchors, provider.clone())?)
        }
    };
    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(failed)?
        .dangerous()
        .with_custom_certificate_verifier(verifier);
    let mut config = match options.identity()? {
        Some((chain, key)) => builder
            .with_client_auth_cert(chain, key)
            .map_err(|e| DatabaseError::new("The client certificate couldn't be opened.").with_detail(e.to_string()))?,
        None => builder.with_no_client_auth(),
    };
    config.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(Arc::new(config))
}

/// The name the certificate must be valid for: an address goes in as an address (and so isn't sent as SNI,
/// which is for names only).
pub fn server_name(name: &str) -> DbResult<ServerName<'static>> {
    let bare = name.strip_prefix('[').and_then(|n| n.strip_suffix(']')).unwrap_or(name);
    ServerName::try_from(bare.to_string())
        .map_err(|_| DatabaseError::new(format!("{name} isn't a name a TLS certificate can be checked against.")))
}

/// The server's certificate wasn't accepted (`TLSTrust.error`).
pub fn trust_error(host: &str, reason: &str) -> DatabaseError {
    DatabaseError::new(format!("The server's TLS certificate isn't trusted for {host}.")).with_detail(format!(
        "{reason}\nIf the server has its own certificate authority, choose its CA file. To connect without checking \
         the certificate, set TLS to Require."
    ))
}

/// The server only offers TLS 1.0 or 1.1, which rustls doesn't speak (the spec's "Calls made").
pub fn old_tls_error() -> DatabaseError {
    DatabaseError::new("The server only speaks an old TLS version that this app doesn't use.").with_detail(
        "The Windows version needs TLS 1.2 or 1.3; this server offers TLS 1.0 or 1.1. Turn on TLS 1.2 on the server \
         (SQL Server 2008 to 2014 needs an update for it), or connect from the Mac app.",
    )
}

/// What a failed handshake becomes. `peer` is the name the certificate was checked against.
pub fn handshake_error(error: &io::Error, peer: &str) -> DatabaseError {
    match error.get_ref().and_then(|e| e.downcast_ref::<rustls::Error>()) {
        Some(e) => tls_error(e, peer),
        None => DatabaseError::new("The connection was lost.").with_detail(error.to_string()),
    }
}

pub fn tls_error(error: &rustls::Error, peer: &str) -> DatabaseError {
    match error {
        rustls::Error::InvalidCertificate(e) => trust_error(peer, &describe(e, peer)),
        rustls::Error::PeerIncompatible(PeerIncompatible::ServerDoesNotSupportTls12Or13)
        | rustls::Error::PeerIncompatible(PeerIncompatible::ServerTlsVersionIsDisabledByOurConfig)
        | rustls::Error::AlertReceived(AlertDescription::ProtocolVersion) => old_tls_error(),
        e => DatabaseError::new("The TLS handshake failed.").with_detail(e.to_string()),
    }
}

/// Why a certificate was refused, in words.
fn describe(error: &CertificateError, peer: &str) -> String {
    match error {
        CertificateError::UnknownIssuer => {
            "It isn't signed by a certificate authority this computer trusts (or the one in your CA file).".into()
        }
        CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => {
            format!("It isn't made out to {peer}.")
        }
        CertificateError::Expired | CertificateError::ExpiredContext { .. } => "It has expired.".into(),
        CertificateError::NotValidYet | CertificateError::NotValidYetContext { .. } => "It isn't valid yet.".into(),
        CertificateError::Revoked => "It has been revoked.".into(),
        e => format!("{e:?}"),
    }
}

/// TLS Require: encrypted, but nothing says who the server is.
#[derive(Debug)]
struct AnyCertificate {
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// TLS Verify with a CA file: only the certificates in it are trusted, and the name must match.
#[derive(Debug)]
struct OwnCa {
    webpki: Arc<WebPkiServerVerifier>,
    anchors: Vec<CertificateDer<'static>>,
    provider: Arc<CryptoProvider>,
}

impl OwnCa {
    fn new(anchors: Vec<CertificateDer<'static>>, provider: Arc<CryptoProvider>) -> DbResult<OwnCa> {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(anchors.iter().cloned());
        let webpki = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone())
            .build()
            .map_err(|e| DatabaseError::new("The CA file can't be used.").with_detail(e.to_string()))?;
        Ok(OwnCa { webpki, anchors, provider })
    }
}

impl ServerCertVerifier for OwnCa {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let error = match self.webpki.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now) {
            Ok(verified) => return Ok(verified),
            Err(e) => e,
        };
        // The CA file holds the server's own certificate, self-signed and often marked as a CA (`openssl req -x509`
        // does that). The Mac trusts it as it is; webpki won't take a CA certificate in the server's place. It is
        // still checked for the name and the dates.
        if self.anchors.iter().any(|a| a.as_ref() == end_entity.as_ref()) {
            return pinned(end_entity, server_name, now);
        }
        Err(error)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.webpki.supported_verify_schemes()
    }
}

/// A certificate you chose as it is: valid for the name, and for today.
fn pinned(
    cert: &CertificateDer<'_>,
    name: &ServerName<'_>,
    now: UnixTime,
) -> Result<ServerCertVerified, rustls::Error> {
    let parsed = webpki::EndEntityCert::try_from(cert).map_err(|_| CertificateError::BadEncoding)?;
    parsed.verify_is_valid_for_subject_name(name).map_err(|_| CertificateError::NotValidForName)?;
    let (not_before, not_after) = validity(cert.as_ref()).ok_or(CertificateError::BadEncoding)?;
    let now = now.as_secs() as i64;
    if now < not_before {
        return Err(CertificateError::NotValidYet.into());
    }
    if now > not_after {
        return Err(CertificateError::Expired.into());
    }
    Ok(ServerCertVerified::assertion())
}

/// notBefore and notAfter of an X.509 certificate, in seconds since 1970.
fn validity(cert: &[u8]) -> Option<(i64, i64)> {
    let mut r = Der::new(cert);
    // Certificate { TBSCertificate { [0] version, serial, signature, issuer, validity, … }, … }
    if !(r.enter(0x30) && r.enter(0x30)) {
        return None;
    }
    r.element(0xA0);
    r.element(0x02)?;
    r.element(0x30)?;
    r.element(0x30)?;
    if !r.enter(0x30) {
        return None;
    }
    let mut next = || {
        for tag in [0x17, 0x18] {
            if let Some(range) = r.element(tag) {
                return time(tag, &cert[range]);
            }
        }
        None
    };
    Some((next()?, next()?))
}

/// UTCTime (YYMMDDHHMMSSZ, years from 1950) or GeneralizedTime (YYYYMMDDHHMMSSZ).
fn time(tag: u8, text: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(text).ok()?.strip_suffix('Z')?;
    let (year, rest) = if tag == 0x17 {
        let y: i32 = s.get(..2)?.parse().ok()?;
        (if y < 50 { 2000 + y } else { 1900 + y }, s.get(2..)?)
    } else {
        (s.get(..4)?.parse().ok()?, s.get(4..)?)
    };
    if rest.len() != 10 {
        return None;
    }
    let n = |i: usize| -> Option<u32> { rest.get(i..i + 2)?.parse().ok() };
    let date = chrono::NaiveDate::from_ymd_opt(year, n(0)?, n(2)?)?.and_hms_opt(n(4)?, n(6)?, n(8)?)?;
    Some(date.and_utc().timestamp())
}
