//! The settings half of `TLSOptions` (Socket.swift). Loading the CA and client certificate and the handshake
//! itself are translated in wave 1 (Core-C).

use std::path::PathBuf;

use crate::connection::Tls;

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

impl TlsOptions {
    pub fn new(mode: Tls) -> Self {
        Self { mode, ..Default::default() }
    }

    pub fn off() -> Self {
        Self::new(Tls::Off)
    }
}
