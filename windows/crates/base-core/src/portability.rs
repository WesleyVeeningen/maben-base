//! Portability.swift: sealing secrets with a passphrase (connections exported with their passwords), and merging
//! two copies of the connection list (this computer and the synced file).

use std::collections::HashMap;

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::Sha256;
use uuid::Uuid;

use crate::connection::ConnectionConfig;
use crate::model::{DatabaseError, DbResult};
use crate::paths::MachinePaths;

/// Encrypts data with a passphrase: AES-GCM under a key from PBKDF2-SHA256 (210,000 rounds, random salt).
pub struct SecretBox;

/// What the Mac's `Sealed` holds, as its JSON: both fields base64. `box` is the nonce, the ciphertext and the tag
/// in one (CryptoKit's "combined" form).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sealed {
    #[serde(serialize_with = "base64_out", deserialize_with = "base64_in")]
    pub salt: Vec<u8>,
    #[serde(rename = "box", serialize_with = "base64_out", deserialize_with = "base64_in")]
    pub sealed_box: Vec<u8>,
}

fn base64_out<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&STANDARD.encode(bytes))
}

fn base64_in<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
    let text = String::deserialize(d)?;
    STANDARD.decode(text).map_err(serde::de::Error::custom)
}

const NONCE: usize = 12;

impl SecretBox {
    fn key(passphrase: &str, salt: &[u8]) -> [u8; 32] {
        let mut out = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<Sha256>(passphrase.as_bytes(), salt, 210_000, &mut out);
        out
    }

    pub fn seal(data: &[u8], passphrase: &str) -> DbResult<Sealed> {
        let mut salt = [0u8; 16];
        let mut nonce = [0u8; NONCE];
        getrandom::fill(&mut salt).and_then(|_| getrandom::fill(&mut nonce)).map_err(|e| {
            DatabaseError::new("The export couldn't be encrypted.").with_detail(format!("No random numbers: {e}"))
        })?;
        let cipher = Aes256Gcm::new(&Self::key(passphrase, &salt).into());
        let sealed = cipher
            .encrypt(&Nonce::from(nonce), data)
            .map_err(|_| DatabaseError::new("The export couldn't be encrypted."))?;
        Ok(Sealed { salt: salt.to_vec(), sealed_box: [nonce.as_slice(), &sealed].concat() })
    }

    pub fn open(sealed: &Sealed, passphrase: &str) -> DbResult<Vec<u8>> {
        let wrong = || DatabaseError::new("The passphrase is wrong.");
        if sealed.sealed_box.len() < NONCE + 16 {
            return Err(wrong());
        }
        let (nonce, rest) = sealed.sealed_box.split_at(NONCE);
        let nonce: [u8; NONCE] = nonce.try_into().map_err(|_| wrong())?;
        let cipher = Aes256Gcm::new(&Self::key(passphrase, &sealed.salt).into());
        cipher.decrypt(&Nonce::from(nonce), rest).map_err(|_| wrong())
    }
}

/// Merging two copies of the connection list (this computer and the synced file).
pub struct ConnectionMerge;

impl ConnectionMerge {
    /// The newer version of each connection wins; a deletion wins over versions older than it.
    pub fn merge(
        local: &[ConnectionConfig],
        remote: &[ConnectionConfig],
        deleted: &HashMap<Uuid, DateTime<Utc>>,
    ) -> Vec<ConnectionConfig> {
        let mut by_id: HashMap<Uuid, ConnectionConfig> = local.iter().map(|c| (c.id, c.clone())).collect();
        // A connection with a line break or another control character in a field never comes in from the shared file.
        for theirs in remote.iter().filter(|c| c.is_well_formed()) {
            let mine = by_id.get(&theirs.id);
            if mine.is_some_and(|m| m.modified >= theirs.modified) {
                continue;
            }
            let mut c = theirs.clone();
            // The tool's path is this computer's own setting: the other copy never has one, and never sets it. Once
            // this computer has a connection, its paths are this computer's too: what comes in was only a starting
            // value.
            c.local_tool_path = mine.map(|m| m.local_tool_path.clone()).unwrap_or_default();
            match mine {
                Some(m) => c.set_machine_paths(m.pinned_paths()),
                None => c.machine_paths = MachinePaths::default(),
            }
            by_id.insert(c.id, c);
        }
        let order: Vec<Uuid> = local.iter().chain(remote).map(|c| c.id).collect();
        let place = |id: &Uuid| order.iter().position(|o| o == id).unwrap_or(usize::MAX);
        let mut kept: Vec<ConnectionConfig> =
            by_id.into_values().filter(|c| deleted.get(&c.id).is_none_or(|gone| *gone < c.modified)).collect();
        kept.sort_by(|a, b| place(&a.id).cmp(&place(&b.id)).then_with(|| a.display_name().cmp(&b.display_name())));
        kept
    }
}
