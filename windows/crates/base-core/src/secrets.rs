//! The secrets half of Store.swift: where a connection's passwords are kept, and what ties each one to the place it
//! is for. On Windows that is Credential Manager; tests use `MemoryVault`. The type keeps the Swift name `Keychain`
//! so the two files read side by side.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};

use crate::connection::ConnectionConfig;
use crate::model::{DatabaseError, DbResult};
use crate::paths::PathField;

/// A secret and its fingerprint (None when an older version saved it).
pub type SavedSecret = (String, Option<String>);

/// Where secrets are kept. The app uses Credential Manager; tests put a map in its place.
pub trait SecretVault: Send + Sync {
    /// The secret and its fingerprint, if one is saved under this name.
    fn read(&self, account: &str) -> Option<SavedSecret>;
    /// Saves a secret with its fingerprint, in place of whatever was saved under this name.
    fn write(&self, account: &str, password: &str, binding: &str) -> Result<(), String>;
    /// Sets the fingerprint of a secret that is already there. False when it couldn't be done.
    fn bind(&self, account: &str, binding: &str) -> bool;
    fn delete(&self, account: &str);
}

/// Secrets in memory: for tests, and for a development build off Windows, where they last as long as the app runs.
#[derive(Clone)]
pub struct MemoryVault {
    items: Arc<Mutex<BTreeMap<String, SavedSecret>>>,
    can_bind: Arc<AtomicBool>,
}

impl Default for MemoryVault {
    fn default() -> Self {
        Self { items: Arc::default(), can_bind: Arc::new(AtomicBool::new(true)) }
    }
}

impl MemoryVault {
    /// Everything saved, by name: (secret, fingerprint).
    pub fn items(&self) -> BTreeMap<String, SavedSecret> {
        self.items.lock().unwrap().clone()
    }

    /// Puts a secret in as it is, with or without a fingerprint (as older versions saved them).
    pub fn insert(&self, account: &str, password: &str, binding: Option<&str>) {
        self.items.lock().unwrap().insert(account.into(), (password.into(), binding.map(String::from)));
    }

    /// Whether `bind` works, to stand in for a store that can't change an item in place.
    pub fn set_can_bind(&self, on: bool) {
        self.can_bind.store(on, Ordering::Relaxed);
    }
}

impl SecretVault for MemoryVault {
    fn read(&self, account: &str) -> Option<SavedSecret> {
        self.items.lock().unwrap().get(account).cloned()
    }

    fn write(&self, account: &str, password: &str, binding: &str) -> Result<(), String> {
        self.insert(account, password, Some(binding));
        Ok(())
    }

    fn bind(&self, account: &str, binding: &str) -> bool {
        if !self.can_bind.load(Ordering::Relaxed) {
            return false;
        }
        match self.items.lock().unwrap().get_mut(account) {
            Some(item) => {
                item.1 = Some(binding.into());
                true
            }
            None => false,
        }
    }

    fn delete(&self, account: &str) {
        self.items.lock().unwrap().remove(account);
    }
}

/// A connection's secrets, one item each. Each is saved together with a fingerprint of where it is for (see
/// `ConnectionConfig::secret_binding`) and is only handed back for the same place: a connection that arrives from a
/// file or from sync with a known id but another server doesn't get the password that was saved for the first one.
#[derive(Clone)]
pub struct Keychain {
    vault: Arc<dyn SecretVault>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    None,
    Found(String),
    /// A secret is saved under this name, but for another server (or by an older version, for a connection this
    /// computer didn't have when it updated).
    Elsewhere,
}

impl Keychain {
    pub const SERVICE: &'static str = "gg.maben.base";

    pub fn new(vault: impl SecretVault + 'static) -> Self {
        Self { vault: Arc::new(vault) }
    }

    /// Where this build keeps secrets: Credential Manager on Windows; elsewhere (development) the Mac's login
    /// keychain with the `mac-keychain` feature, or memory.
    pub fn system() -> Self {
        #[cfg(windows)]
        return Self::new(credential_manager::CredentialVault);
        #[cfg(all(target_os = "macos", feature = "mac-keychain"))]
        return Self::new(mac_keychain::MacKeychainVault);
        #[allow(unreachable_code)]
        Self::new(MemoryVault::default())
    }

    pub fn lookup(&self, account: &str, binding: &str) -> Lookup {
        match self.vault.read(account) {
            None => Lookup::None,
            Some((password, Some(saved))) if saved == binding => Lookup::Found(password),
            Some(_) => Lookup::Elsewhere,
        }
    }

    pub fn password(&self, account: &str, binding: &str) -> Option<String> {
        match self.lookup(account, binding) {
            Lookup::Found(p) => Some(p),
            _ => None,
        }
    }

    /// Saves a secret for `binding`, in place of whatever was saved under this name. None or empty removes it.
    pub fn set(&self, password: Option<&str>, account: &str, binding: &str) -> DbResult<()> {
        match password {
            Some(p) if !p.is_empty() => self.vault.write(account, p, binding).map_err(|detail| {
                DatabaseError::new("The password couldn't be saved in Credential Manager.").with_detail(detail)
            }),
            _ => {
                self.vault.delete(account);
                Ok(())
            }
        }
    }

    /// For the one-time move from older versions, which saved passwords under the connection's id alone: gives a
    /// password that has no fingerprint yet the one for what its connection points at now. Passwords that already
    /// have one are left alone.
    pub fn adopt(&self, account: &str, binding: &str) {
        let Some((password, None)) = self.vault.read(account) else { return };
        if !self.vault.bind(account, binding) {
            let _ = self.vault.write(account, &password, binding);
        }
    }

    pub fn delete(&self, account: &str) {
        self.vault.delete(account);
    }
}

/// The three secrets a connection can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SecretSlot {
    Password,
    Ssh,
    Certificate,
}

impl SecretSlot {
    pub const ALL: [SecretSlot; 3] = [Self::Password, Self::Ssh, Self::Certificate];

    /// What follows the connection's id in the item's name.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Password => "",
            Self::Ssh => ".ssh",
            Self::Certificate => ".p12",
        }
    }
}

impl ConnectionConfig {
    /// The name of one of this connection's secrets.
    pub fn secret_account(&self, slot: SecretSlot) -> String {
        format!("{}{}", self.id.as_hyphenated().to_string().to_uppercase(), slot.suffix())
    }

    /// A fingerprint of where a secret goes: the database password to the engine, host, port and user (and the SSH
    /// server it is reached through, and a custom endpoint); the SSH secret to the SSH host, port and user; the
    /// certificate's password to the certificate file. Changing any of them by hand in the editor saves the password
    /// again under the new fingerprint; a change that arrives from elsewhere doesn't. Files are this computer's own
    /// (`paths.rs`), so a password saved here matches the file here.
    pub fn secret_binding(&self, slot: SecretSlot) -> String {
        let kind = serde_json::to_value(self.kind).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        let parts: Vec<String> = match slot {
            SecretSlot::Password => vec![
                "password".into(),
                kind,
                self.host.to_lowercase(),
                self.port.to_string(),
                self.user.clone(),
                if self.ssh_enabled {
                    format!("{}:{}:{}", self.ssh_host.to_lowercase(), self.ssh_port, self.ssh_user)
                } else {
                    String::new()
                },
                self.options.get("endpoint").cloned().unwrap_or_default(),
                if self.kind.is_cloud_api() || self.kind.is_file() {
                    self.path(PathField::FilePath).to_string()
                } else {
                    String::new()
                },
            ],
            SecretSlot::Ssh => {
                vec!["ssh".into(), self.ssh_host.to_lowercase(), self.ssh_port.to_string(), self.ssh_user.clone()]
            }
            SecretSlot::Certificate => vec!["certificate".into(), self.path(PathField::ClientCertFile).to_string()],
        };
        // Length-prefixed, so no two different sets of fields read the same.
        let text: String = parts.iter().map(|p| format!("{}:{p}", p.len())).collect();
        let mut out = String::from("v1:");
        for byte in Sha256::digest(text.as_bytes()) {
            let _ = write!(out, "{byte:02x}");
        }
        out
    }
}

/// Generic credentials named `gg.maben.base/<account>`, kept on this computer (not roaming). The fingerprint is an
/// attribute of the credential.
#[cfg(windows)]
mod credential_manager {
    use windows_sys::Win32::Foundation::GetLastError;
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CREDENTIAL_ATTRIBUTEW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    use super::{Keychain, SavedSecret, SecretVault};

    /// Credential Manager doesn't keep a secret longer than this.
    const MAX_BLOB: usize = 5 * 512;
    const BINDING: &str = "binding";

    pub struct CredentialVault;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn target(account: &str) -> Vec<u16> {
        wide(&format!("{}/{account}", Keychain::SERVICE))
    }

    /// The bytes at `p`, or none when Windows gave no buffer (an empty secret or attribute has a null pointer).
    unsafe fn bytes<'a>(p: *const u8, len: u32) -> &'a [u8] {
        if p.is_null() || len == 0 {
            return &[];
        }
        std::slice::from_raw_parts(p, len as usize)
    }

    /// The text of a null-terminated wide string.
    unsafe fn read_wide(p: *const u16) -> String {
        if p.is_null() {
            return String::new();
        }
        let mut len = 0;
        while *p.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }

    impl SecretVault for CredentialVault {
        fn read(&self, account: &str) -> Option<SavedSecret> {
            let name = target(account);
            let mut found: *mut CREDENTIALW = std::ptr::null_mut();
            // SAFETY: `name` is null-terminated and lives through the call; the credential is freed below.
            unsafe {
                if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 || found.is_null() {
                    return None;
                }
                let c = &*found;
                let blob = bytes(c.CredentialBlob, c.CredentialBlobSize);
                let password = String::from_utf8(blob.to_vec()).ok();
                let mut binding = None;
                let attributes = if c.Attributes.is_null() { 0 } else { c.AttributeCount as usize };
                for i in 0..attributes {
                    let a = &*c.Attributes.add(i);
                    if read_wide(a.Keyword) == BINDING {
                        let value = bytes(a.Value, a.ValueSize);
                        binding = String::from_utf8(value.to_vec()).ok().filter(|b| !b.is_empty());
                    }
                }
                CredFree(found as *const _);
                password.map(|p| (p, binding))
            }
        }

        fn write(&self, account: &str, password: &str, binding: &str) -> Result<(), String> {
            if password.len() > MAX_BLOB {
                return Err(format!("Credential Manager keeps secrets of up to {MAX_BLOB} bytes."));
            }
            let mut name = target(account);
            let mut user = wide(account);
            let mut keyword = wide(BINDING);
            let mut blob = password.as_bytes().to_vec();
            let mut value = binding.as_bytes().to_vec();
            let mut attribute = CREDENTIAL_ATTRIBUTEW {
                Keyword: keyword.as_mut_ptr(),
                Flags: 0,
                ValueSize: value.len() as u32,
                Value: value.as_mut_ptr(),
            };
            let credential = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: name.as_mut_ptr(),
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                AttributeCount: 1,
                Attributes: &mut attribute,
                UserName: user.as_mut_ptr(),
                ..Default::default()
            };
            // SAFETY: every pointer in `credential` points at a buffer above that outlives the call.
            if unsafe { CredWriteW(&credential, 0) } == 0 {
                return Err(format!("Windows error {}.", unsafe { GetLastError() }));
            }
            Ok(())
        }

        fn bind(&self, account: &str, binding: &str) -> bool {
            match self.read(account) {
                Some((password, _)) => self.write(account, &password, binding).is_ok(),
                None => false,
            }
        }

        fn delete(&self, account: &str) {
            let name = target(account);
            // SAFETY: `name` is null-terminated and lives through the call. Not found is fine.
            unsafe {
                CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0);
            }
        }
    }
}

#[cfg(windows)]
pub use credential_manager::CredentialVault;

/// For development on the Mac: the login keychain, under a service of its own so the Mac app's own items are never
/// read or changed. The fingerprint is kept with the secret.
#[cfg(all(target_os = "macos", feature = "mac-keychain"))]
mod mac_keychain {
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};
    use serde::{Deserialize, Serialize};

    use super::{SavedSecret, SecretVault};

    const SERVICE: &str = "gg.maben.base.windows-dev";

    pub struct MacKeychainVault;

    #[derive(Serialize, Deserialize)]
    struct Item {
        password: String,
        binding: Option<String>,
    }

    impl SecretVault for MacKeychainVault {
        fn read(&self, account: &str) -> Option<SavedSecret> {
            let data = get_generic_password(SERVICE, account).ok()?;
            let item: Item = serde_json::from_slice(&data).ok()?;
            Some((item.password, item.binding))
        }

        fn write(&self, account: &str, password: &str, binding: &str) -> Result<(), String> {
            let item = Item { password: password.into(), binding: Some(binding.into()) };
            let data = serde_json::to_vec(&item).map_err(|e| e.to_string())?;
            set_generic_password(SERVICE, account, &data).map_err(|e| e.to_string())
        }

        fn bind(&self, account: &str, binding: &str) -> bool {
            match self.read(account) {
                Some((password, _)) => self.write(account, &password, binding).is_ok(),
                None => false,
            }
        }

        fn delete(&self, account: &str) {
            let _ = delete_generic_password(SERVICE, account);
        }
    }
}

#[cfg(all(target_os = "macos", feature = "mac-keychain"))]
pub use mac_keychain::MacKeychainVault;
