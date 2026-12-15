//! Passwords in Credential Manager, with a map standing in for it. Ported from SecretBindingTests.

use base_core::paths::PathField;
use base_core::secrets::{Keychain, Lookup, MemoryVault, SecretSlot};
use base_core::{ConnectionConfig, DatabaseKind};
use uuid::Uuid;

fn keychain() -> (Keychain, MemoryVault) {
    let vault = MemoryVault::default();
    (Keychain::new(vault.clone()), vault)
}

fn connection() -> ConnectionConfig {
    ConnectionConfig {
        host: "db.example.com".into(),
        user: "app".into(),
        ssh_host: "bastion.example.com".into(),
        ..Default::default()
    }
}

fn lookup(keychain: &Keychain, c: &ConnectionConfig, slot: SecretSlot) -> Lookup {
    keychain.lookup(&c.secret_account(slot), &c.secret_binding(slot))
}

#[test]
fn a_password_is_only_handed_back_for_the_server_it_was_saved_for() {
    let (keychain, _) = keychain();
    let c = connection();
    let (account, binding) = (c.secret_account(SecretSlot::Password), c.secret_binding(SecretSlot::Password));
    keychain.set(Some("s3cret"), &account, &binding).unwrap();
    assert_eq!(lookup(&keychain, &c, SecretSlot::Password), Lookup::Found("s3cret".into()));

    // The same id arrives from a file or from sync, pointing somewhere else.
    let changes: [fn(&mut ConnectionConfig); 6] = [
        |c| c.host = "evil.example.net".into(),
        |c| c.port = 6543,
        |c| c.user = "postgres".into(),
        |c| c.kind = DatabaseKind::Mysql,
        |c| c.ssh_enabled = true,
        |c| {
            c.options.insert("endpoint".into(), "https://evil.example.net".into());
        },
    ];
    for change in changes {
        let mut other = c.clone();
        change(&mut other);
        assert_eq!(other.secret_account(SecretSlot::Password), account);
        assert_eq!(lookup(&keychain, &other, SecretSlot::Password), Lookup::Elsewhere);
        assert_eq!(
            keychain.password(&other.secret_account(SecretSlot::Password), &other.secret_binding(SecretSlot::Password)),
            None
        );
    }
    // What doesn't say where the password goes may change freely.
    let mut renamed = c.clone();
    renamed.name = "Renamed".into();
    renamed.database = "other".into();
    renamed.host = "DB.Example.com".into();
    renamed.set_read_only(true);
    assert_eq!(lookup(&keychain, &renamed, SecretSlot::Password), Lookup::Found("s3cret".into()));
    let stranger = Uuid::new_v4().as_hyphenated().to_string().to_uppercase();
    assert_eq!(keychain.lookup(&stranger, &binding), Lookup::None);
}

#[test]
fn each_secret_is_tied_to_its_own_destination() {
    let mut c = connection();
    c.ssh_enabled = true;
    c.client_cert_file = "~/client.p12".into();
    let ssh = c.secret_binding(SecretSlot::Ssh);
    let cert = c.secret_binding(SecretSlot::Certificate);
    let password = c.secret_binding(SecretSlot::Password);
    assert!(ssh != cert && cert != password && ssh != password);
    let mut moved = c.clone();
    moved.host = "db2.example.com".into();
    assert_eq!(
        moved.secret_binding(SecretSlot::Ssh),
        ssh,
        "the SSH password goes to the SSH server, which didn't change"
    );
    assert_ne!(moved.secret_binding(SecretSlot::Password), password);
    moved.ssh_host = "other-bastion.example.com".into();
    assert_ne!(moved.secret_binding(SecretSlot::Ssh), ssh);
    moved.client_cert_file = "~/other.p12".into();
    assert_ne!(moved.secret_binding(SecretSlot::Certificate), cert);
    // No two sets of fields read the same.
    let mut a = connection();
    let mut b = connection();
    a.host = "ab".into();
    a.user = "c".into();
    b.host = "a".into();
    b.user = "bc".into();
    assert_ne!(a.secret_binding(SecretSlot::Password), b.secret_binding(SecretSlot::Password));
}

#[test]
fn saving_again_moves_the_password_to_the_new_server() {
    let (keychain, _) = keychain();
    let mut c = connection();
    let account = c.secret_account(SecretSlot::Password);
    keychain.set(Some("s3cret"), &account, &c.secret_binding(SecretSlot::Password)).unwrap();
    c.host = "new.example.com".into(); // changed by hand in the editor, then saved
    keychain.set(Some("s3cret"), &account, &c.secret_binding(SecretSlot::Password)).unwrap();
    assert_eq!(keychain.password(&account, &c.secret_binding(SecretSlot::Password)).as_deref(), Some("s3cret"));
    keychain.set(Some(""), &account, &c.secret_binding(SecretSlot::Password)).unwrap();
    assert_eq!(lookup(&keychain, &c, SecretSlot::Password), Lookup::None);
}

#[test]
fn the_move_never_reties_a_password_that_already_has_a_fingerprint() {
    let (keychain, vault) = keychain();
    let c = connection();
    keychain
        .set(Some("s3cret"), &c.secret_account(SecretSlot::Password), &c.secret_binding(SecretSlot::Password))
        .unwrap();
    let mut other = c.clone();
    other.host = "evil.example.net".into();
    keychain.adopt(&other.secret_account(SecretSlot::Password), &other.secret_binding(SecretSlot::Password));
    assert_eq!(lookup(&keychain, &other, SecretSlot::Password), Lookup::Elsewhere);
    assert_eq!(lookup(&keychain, &c, SecretSlot::Password), Lookup::Found("s3cret".into()));
    // When the item can't be changed in place it is written again.
    vault.set_can_bind(false);
    vault.insert("x", "pw", None);
    keychain.adopt("x", "v1:abc");
    assert_eq!(keychain.password("x", "v1:abc").as_deref(), Some("pw"));
}

#[test]
fn the_binding_follows_this_computers_file() {
    // A password saved on this PC is for the certificate and key file on this PC.
    let mut c = connection();
    c.kind = DatabaseKind::Bigquery;
    c.file_path = "/Users/jan/key.json".into();
    c.client_cert_file = "/Users/jan/client.p12".into();
    let (password, cert) = (c.secret_binding(SecretSlot::Password), c.secret_binding(SecretSlot::Certificate));
    c.set_path(PathField::FilePath, "C:\\keys\\key.json".into());
    c.set_path(PathField::ClientCertFile, "C:\\keys\\client.p12".into());
    assert_ne!(c.secret_binding(SecretSlot::Password), password);
    assert_ne!(c.secret_binding(SecretSlot::Certificate), cert);
    let mut same = c.clone();
    same.file_path = "/Users/someone-else/key.json".into(); // the shared value changes; this PC's doesn't
    assert_eq!(same.secret_binding(SecretSlot::Password), c.secret_binding(SecretSlot::Password));
}

#[test]
fn accounts_are_the_id_and_the_slot() {
    let c = connection();
    let id = c.id.as_hyphenated().to_string().to_uppercase();
    assert_eq!(c.secret_account(SecretSlot::Password), id);
    assert_eq!(c.secret_account(SecretSlot::Ssh), format!("{id}.ssh"));
    assert_eq!(c.secret_account(SecretSlot::Certificate), format!("{id}.p12"));
    assert!(c.secret_binding(SecretSlot::Password).starts_with("v1:"));
    assert_eq!(c.secret_binding(SecretSlot::Password).len(), 3 + 64);
}

/// The real Credential Manager, on Windows only (the CI job runs it). Each run uses its own account names and
/// removes them again.
#[cfg(windows)]
#[test]
fn credential_manager_keeps_a_secret_for_its_server_only() {
    use base_core::secrets::{CredentialVault, SecretVault};
    let keychain = Keychain::new(CredentialVault);
    let mut c = connection();
    c.id = Uuid::new_v4();
    let (account, binding) = (c.secret_account(SecretSlot::Password), c.secret_binding(SecretSlot::Password));
    keychain.set(Some("pässwörd ✓"), &account, &binding).unwrap();
    assert_eq!(lookup(&keychain, &c, SecretSlot::Password), Lookup::Found("pässwörd ✓".into()));

    let mut elsewhere = c.clone();
    elsewhere.host = "evil.example.net".into();
    assert_eq!(lookup(&keychain, &elsewhere, SecretSlot::Password), Lookup::Elsewhere);

    // An empty secret has no blob at all in Credential Manager (another tool can write one); reading it back must
    // not crash.
    CredentialVault.write(&account, "", "").unwrap();
    assert_eq!(CredentialVault.read(&account).map(|(p, _)| p), Some(String::new()));

    keychain.set(None, &account, &binding).unwrap();
    assert_eq!(lookup(&keychain, &c, SecretSlot::Password), Lookup::None);
}
