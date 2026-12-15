//! The Crypto parts of WireTests.swift and ToolsTests.swift, plus known answers for the sums the sign-ins use.

use base64::Engine;
use base_core::crypto::{self, RsaKey};
use rsa::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use rsa::sha2::Sha256;
use rsa::{Generate, PrivateKey};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn a_server_cant_keep_the_app_hashing() {
    assert!(crypto::pbkdf2_sha256(&[1], &[2], 2_000_000_000).is_err());
    assert!(crypto::pbkdf2_sha256(&[1], &[2], 0).is_err());
    assert!(crypto::pbkdf2_sha256(&[1], &[2], -1).is_err());
    assert!(crypto::pbkdf2_sha1(&[1], &[2], i64::MAX).is_err());
    let refused = crypto::pbkdf2_sha256(&[1], &[2], 2_000_000_000).unwrap_err();
    assert!(refused.detail.unwrap_or_default().contains("2000000000 rounds"));
    assert_eq!(
        hex(&crypto::pbkdf2_sha256(b"password", b"salt", 2).unwrap()),
        "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
    );
    assert_eq!(crypto::pbkdf2_sha256(&[], b"salt", 2).unwrap().len(), 32);
}

#[test]
fn hashes_match_known_answers() {
    assert_eq!(hex(&crypto::sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(hex(&crypto::sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    assert_eq!(crypto::md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    // RFC 4231, test case 2.
    assert_eq!(
        hex(&crypto::hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
    // RFC 2202, test case 2.
    assert_eq!(
        hex(&crypto::hmac_sha1(b"Jefe", b"what do ya want for nothing?")),
        "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
    );
    // RFC 6070, test case 2.
    assert_eq!(hex(&crypto::pbkdf2_sha1(b"password", b"salt", 2).unwrap()), "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957");
    assert_eq!(crypto::xor(&[0xF0, 0x0F, 0xAA], &[0xFF, 0xFF]), vec![0x0F, 0xF0]);
    let a = crypto::random_bytes(24);
    assert_eq!(a.len(), 24);
    assert_ne!(a, crypto::random_bytes(24));
    assert_eq!(crypto::base64url(&[0xFB, 0xFF, 0xBF]), "-_-_");
    assert_eq!(crypto::base64url(b"a"), "YQ");
}

#[test]
fn oaep_round_trips_with_mysqls_key_format() {
    let key = PrivateKey::generate();
    let spki = key.to_public_key().to_public_key_pem(LineEnding::LF).unwrap();
    let sealed = crypto::rsa_encrypt_oaep_sha1(&spki, b"password\0").unwrap();
    assert_eq!(key.oaep_decrypt::<sha1::Sha1>(&sealed).unwrap(), b"password\0");
    use rsa::pkcs1::EncodeRsaPublicKey;
    let pkcs1 = key.to_public_key().to_pkcs1_pem(LineEnding::LF).unwrap();
    let sealed = crypto::rsa_encrypt_oaep_sha1(&pkcs1, b"other").unwrap();
    assert_eq!(key.oaep_decrypt::<sha1::Sha1>(&sealed).unwrap(), b"other");
    let bad = crypto::rsa_encrypt_oaep_sha1("-----BEGIN PUBLIC KEY-----\nnot base64!\n-----END PUBLIC KEY-----", b"x");
    assert_eq!(bad.unwrap_err().message, "The server's public key couldn't be read.");
}

#[test]
fn signs_with_pkcs8_key() {
    let private = PrivateKey::generate();
    let pem = private.to_pkcs8_pem(LineEnding::LF).unwrap();
    let key = RsaKey::from_pem(&pem).unwrap();
    let header = crypto::base64url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let body = crypto::base64url(br#"{"iat":1,"iss":"me"}"#);
    let input = format!("{header}.{body}");
    let token = format!("{input}.{}", crypto::base64url(&key.sign_rs256(input.as_bytes()).unwrap()));
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(parts.len(), 3);
    let signature = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
    private.to_public_key().pkcs1v15_verify::<Sha256>(input.as_bytes(), &signature).unwrap();
    let fp = key.fingerprint();
    assert!(fp.starts_with("SHA256:"));
    // The same fingerprint as SHA-256 over the public key's DER, encoded by the rsa crate itself.
    let der = private.to_public_key().to_public_key_der().unwrap();
    let expected = base64::engine::general_purpose::STANDARD.encode(crypto::sha256(der.as_bytes()));
    assert_eq!(fp, format!("SHA256:{expected}"));
}

#[test]
fn a_key_that_cant_be_used_says_why() {
    let encrypted = "-----BEGIN ENCRYPTED PRIVATE KEY-----\nMIIB\n-----END ENCRYPTED PRIVATE KEY-----";
    let e = RsaKey::from_pem(encrypted).unwrap_err();
    assert_eq!(e.message, "The private key can't be read.");
    assert_eq!(e.detail.as_deref(), Some("It must be an unencrypted PEM key (BEGIN PRIVATE KEY)."));
    let garbage = "-----BEGIN PRIVATE KEY-----\nMAMCAQA=\n-----END PRIVATE KEY-----";
    assert_eq!(RsaKey::from_pem(garbage).unwrap_err().message, "The private key can't be used.");
}
