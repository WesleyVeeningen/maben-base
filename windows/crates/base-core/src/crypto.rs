//! `Crypto` from Socket.swift, with the RSA parts of `MySQLDriver.rsaEncrypt` and `JWT` (CloudEngines.swift).
//! RustCrypto stands in for CryptoKit and CommonCrypto.

use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use md5::Md5;
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey, EncodeRsaPublicKey};
use rsa::pkcs8::DecodePublicKey;
use sha1::Sha1;
use sha2::{Digest, Sha256};

use crate::der;
use crate::model::{DatabaseError, DbResult};

pub fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

pub fn sha1(data: &[u8]) -> Vec<u8> {
    Sha1::digest(data).to_vec()
}

pub fn md5_hex(data: &[u8]) -> String {
    Md5::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// For MongoDB's SCRAM-SHA-1.
pub fn hmac_sha1(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = <Hmac<Sha1> as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// The most PBKDF2 rounds a server may ask for. Postgres and MongoDB use a few thousand; without a limit,
/// a server could keep the app hashing for hours.
pub const MAX_PBKDF2_ROUNDS: i64 = 10_000_000;

fn rounds(iterations: i64) -> DbResult<u32> {
    if !(1..=MAX_PBKDF2_ROUNDS).contains(&iterations) {
        return Err(DatabaseError::malformed_reply(Some(format!(
            "The sign-in asks for {iterations} rounds of password hashing."
        ))));
    }
    Ok(iterations as u32)
}

pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: i64) -> DbResult<Vec<u8>> {
    let mut out = vec![0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password, salt, rounds(iterations)?, &mut out);
    Ok(out)
}

/// MongoDB's SCRAM-SHA-1 key (`MongoDriver.pbkdf2SHA1`), with the same limit on rounds.
pub fn pbkdf2_sha1(password: &[u8], salt: &[u8], iterations: i64) -> DbResult<Vec<u8>> {
    let mut out = vec![0u8; 20];
    pbkdf2::pbkdf2_hmac::<Sha1>(password, salt, rounds(iterations)?, &mut out);
    Ok(out)
}

/// Byte by byte, as long as the shorter of the two.
pub fn xor(a: &[u8], b: &[u8]) -> Vec<u8> {
    a.iter().zip(b).map(|(x, y)| x ^ y).collect()
}

pub fn random_bytes(n: usize) -> Vec<u8> {
    let mut bytes = vec![0u8; n];
    getrandom::fill(&mut bytes).expect("the system's random numbers are available");
    bytes
}

/// Base64 with `-` and `_`, without padding (`JWT.base64url`).
pub fn base64url(data: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

/// The bytes inside a PEM block: every line that isn't a `-----` marker, as base64 (`JWT.der`).
pub fn pem_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem.lines().map(str::trim).filter(|l| !l.starts_with("-----")).collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// Encrypts with the server's RSA public key, OAEP with SHA-1, as MySQL's caching_sha2 sign-in wants. The key
/// is the PEM the server sends: a SubjectPublicKeyInfo, or a bare PKCS#1 key.
pub fn rsa_encrypt_oaep_sha1(public_key_pem: &str, data: &[u8]) -> DbResult<Vec<u8>> {
    let unreadable = || DatabaseError::new("The server's public key couldn't be read.");
    let der = pem_der(public_key_pem).ok_or_else(unreadable)?;
    let key = match der::pkcs1_range(&der) {
        Some(_) => rsa::PublicKey::from_public_key_der(&der).map_err(|e| unreadable().with_detail(e.to_string()))?,
        None => rsa::PublicKey::from_pkcs1_der(&der).map_err(|e| unreadable().with_detail(e.to_string()))?,
    };
    key.oaep_encrypt::<Sha1>(data)
        .map_err(|e| DatabaseError::new("Couldn't encrypt the password for the server.").with_detail(e.to_string()))
}

/// An RSA private key for signing in with a JWT (Snowflake key-pair sign-in, BigQuery service accounts).
pub struct RsaKey {
    key: rsa::PrivateKey,
}

/// Never prints the key.
impl std::fmt::Debug for RsaKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RsaKey(..)")
    }
}

impl RsaKey {
    /// An unencrypted PEM key, PKCS#8 (BEGIN PRIVATE KEY) or PKCS#1 (BEGIN RSA PRIVATE KEY).
    pub fn from_pem(pem: &str) -> DbResult<RsaKey> {
        let der = if pem.contains("ENCRYPTED") { None } else { pem_der(pem) };
        let Some(der) = der else {
            return Err(DatabaseError::new("The private key can't be read.")
                .with_detail("It must be an unencrypted PEM key (BEGIN PRIVATE KEY)."));
        };
        let key = rsa::PrivateKey::from_pkcs1_der(&der::pkcs1_private_key(&der))
            .map_err(|e| DatabaseError::new("The private key can't be used.").with_detail(e.to_string()))?;
        Ok(RsaKey { key })
    }

    /// An RS256 signature: PKCS#1 v1.5 over SHA-256.
    pub fn sign_rs256(&self, data: &[u8]) -> DbResult<Vec<u8>> {
        self.key
            .pkcs1v15_sign::<Sha256>(data)
            .map_err(|e| DatabaseError::new("Signing in failed.").with_detail(e.to_string()))
    }

    /// SHA256:base64 of the public key's DER (Snowflake's key fingerprint).
    pub fn fingerprint(&self) -> String {
        let pkcs1 = self.key.to_public_key().to_pkcs1_der().expect("an RSA public key encodes").into_vec();
        // SubjectPublicKeyInfo = SEQUENCE { rsaEncryption AlgorithmIdentifier, BIT STRING { RSAPublicKey } }
        fn len(n: usize) -> Vec<u8> {
            match n {
                0..128 => vec![n as u8],
                128..256 => vec![0x81, n as u8],
                _ => vec![0x82, (n >> 8) as u8, (n & 0xFF) as u8],
            }
        }
        let algorithm: [u8; 15] =
            [0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01, 0x05, 0x00];
        let bit_string = [&[0x03][..], &len(pkcs1.len() + 1), &[0x00], &pkcs1].concat();
        let spki = [&[0x30][..], &len(algorithm.len() + bit_string.len()), &algorithm, &bit_string].concat();
        format!("SHA256:{}", base64::engine::general_purpose::STANDARD.encode(sha256(&spki)))
    }
}
