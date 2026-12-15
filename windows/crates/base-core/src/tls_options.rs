//! `TLSOptions` from Socket.swift: the mode, an optional CA to trust, and an optional client certificate. The Mac
//! keeps the loaded certificates; here the options keep the paths, `load` checks the files the way Swift's `load`
//! does, and the handshake (`net::tls`) reads them when it builds its settings.

use std::path::{Path, PathBuf};

use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use crate::connection::{ConnectionConfig, Tls};
use crate::model::{DatabaseError, DbResult};
use crate::paths::PathField;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TlsOptions {
    pub mode: Tls,
    /// The CA certificate (PEM or DER) the server's certificate must chain to.
    pub ca_file: Option<PathBuf>,
    /// A client certificate and key as a .p12 file.
    pub client_cert: Option<PathBuf>,
    pub certificate_password: Option<String>,
    /// The name the certificate must be valid for, when it isn't the host connected to (through an SSH tunnel
    /// the connection goes to 127.0.0.1, but the certificate is still the server's).
    pub peer_name: Option<String>,
}

/// A client certificate chain and its key, ready for the handshake.
pub type Identity = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

impl TlsOptions {
    pub fn new(mode: Tls) -> Self {
        Self { mode, ..Default::default() }
    }

    pub fn off() -> Self {
        Self::new(Tls::Off)
    }

    /// The mode and files of a connection. The CA file (PEM with one or more certificates, or DER) and the client
    /// .p12 are read here, so a missing or broken file is reported before anything connects.
    pub fn load(config: &ConnectionConfig, certificate_password: Option<&str>) -> DbResult<TlsOptions> {
        // This computer's paths (paths.json), not the shared ones a synced connection brings from another computer.
        let ca_file = config.path(PathField::CaFile);
        let client_cert_file = config.path(PathField::ClientCertFile);
        let mut options = TlsOptions::new(config.tls);
        if !ca_file.is_empty() {
            options.ca_file = Some(expand_tilde(ca_file));
            options.anchors()?;
        }
        if !client_cert_file.is_empty() {
            options.client_cert = Some(expand_tilde(client_cert_file));
            options.certificate_password = certificate_password.map(str::to_string);
            options.identity()?;
        }
        Ok(options)
    }

    /// The certificates in the CA file; none when there is no CA file.
    pub fn anchors(&self) -> DbResult<Vec<CertificateDer<'static>>> {
        let Some(path) = &self.ca_file else { return Ok(vec![]) };
        let shown = path.display().to_string();
        let data =
            std::fs::read(path).map_err(|_| DatabaseError::new("The CA file can't be read.").with_detail(&shown))?;
        let anchors = certificates(&data);
        if anchors.is_empty() {
            return Err(DatabaseError::new("The CA file has no certificates in it.").with_detail(shown));
        }
        Ok(anchors)
    }

    /// The client certificate and its key from the .p12 file; none when there is no client certificate.
    pub fn identity(&self) -> DbResult<Option<Identity>> {
        let Some(path) = &self.client_cert else { return Ok(None) };
        let data = std::fs::read(path).map_err(|_| {
            DatabaseError::new("The client certificate can't be read.").with_detail(path.display().to_string())
        })?;
        let unopened =
            |detail: &str| DatabaseError::new("The client certificate couldn't be opened.").with_detail(detail);
        let hint = "Make one with: openssl pkcs12 -export -in client.crt -inkey client.key -out client.p12";
        let password = self.certificate_password.as_deref().unwrap_or("");
        let store = p12_keystore::KeyStore::from_pkcs12(&data, password, Default::default()).map_err(|e| match e {
            p12_keystore::error::Error::MacError(_) => unopened("The .p12 password is wrong."),
            _ => unopened(hint),
        })?;
        let Some((_, chain)) = store.private_key_chain() else { return Err(unopened(hint)) };
        let certs: Vec<CertificateDer<'static>> =
            chain.certs().iter().map(|c| CertificateDer::from(c.as_der().to_vec())).collect();
        if certs.is_empty() {
            return Err(unopened(hint));
        }
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(chain.key().as_der().to_vec()));
        Ok(Some((certs, key)))
    }
}

/// The certificates in a CA file: PEM with one or more, or a single DER certificate. Anything that isn't a
/// certificate is left out.
pub fn certificates(data: &[u8]) -> Vec<CertificateDer<'static>> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    let text = String::from_utf8_lossy(data);
    let found: Vec<CertificateDer<'static>> = if text.contains(BEGIN) {
        text.split(BEGIN)
            .skip(1)
            .filter_map(|part| {
                let body: String =
                    part.split("-----END CERTIFICATE-----").next()?.chars().filter(|c| !c.is_whitespace()).collect();
                use base64::Engine;
                base64::engine::general_purpose::STANDARD.decode(body).ok().map(CertificateDer::from)
            })
            .collect()
    } else {
        vec![CertificateDer::from(data.to_vec())]
    };
    found.into_iter().filter(|c| webpki::anchor_from_trusted_cert(c).is_ok()).collect()
}

/// `~/x` is `x` in the home folder (the user's profile folder on Windows), as on the Mac.
fn expand_tilde(path: &str) -> PathBuf {
    match (path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\")), std::env::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ if path == "~" => std::env::home_dir().unwrap_or_else(|| Path::new(path).to_path_buf()),
        _ => PathBuf::from(path),
    }
}
