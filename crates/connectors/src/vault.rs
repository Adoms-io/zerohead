//! Credentials at rest: sealed with a key that lives beside the install database, never in a
//! company folder.
//!
//! The sealed text is what the server stores in a company's database. `context` names where
//! it is stored (the company and the connector), and a sealed credential only opens with the
//! same context, so one cannot be copied onto another connector or company. The context is a
//! list of parts, each bound in with its length, so no two different lists mean the same
//! thing whatever characters an ID has.

use std::fmt;
use std::io::Write as _;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chacha20poly1305::aead::{Aead, Generate, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use thiserror::Error;
use zeroize::Zeroizing;

use crate::secret::Secret;

const KEY_LEN: usize = 32;
const NONCE_LEN: usize = 24;
/// Marks the sealing scheme, so a later one can be told apart.
const PREFIX: &str = "v1.";

#[derive(Debug, Error)]
pub enum VaultError {
    #[error("a connector key is 32 bytes, base64url encoded")]
    BadKey,
    #[error("this is not a sealed credential")]
    Malformed,
    #[error("the credential could not be opened: wrong key, wrong place, or damaged")]
    CannotOpen,
    #[error("the credential could not be sealed")]
    CannotSeal,
    #[error("the connector key file could not be read or written: {0}")]
    Io(#[from] std::io::Error),
}

/// The key that seals every connector credential of one install.
#[derive(Clone)]
pub struct SecretKey(Zeroizing<[u8; KEY_LEN]>);

impl SecretKey {
    pub fn generate() -> Self {
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        key.copy_from_slice(&chacha20poly1305::Key::generate());
        Self(key)
    }

    /// Reads a key from its text form, for a server that keeps the key somewhere of its own.
    pub fn decode(text: &str) -> Result<Self, VaultError> {
        let bytes = Zeroizing::new(
            URL_SAFE_NO_PAD
                .decode(text.trim())
                .map_err(|_| VaultError::BadKey)?,
        );
        let mut key = Zeroizing::new([0u8; KEY_LEN]);
        if bytes.len() != KEY_LEN {
            return Err(VaultError::BadKey);
        }
        key.copy_from_slice(&bytes);
        Ok(Self(key))
    }

    /// The key's text form. Whoever holds this can open every sealed credential.
    pub fn encode(&self) -> Zeroizing<String> {
        Zeroizing::new(URL_SAFE_NO_PAD.encode(self.0.as_slice()))
    }

    /// Reads the key file at `path`, creating it with a new key when it does not exist.
    ///
    /// The file is created private to the current user (mode 0600 on Unix; on Windows an access
    /// list for this user alone, set before the key is written) and is never overwritten.
    pub fn load_or_create(path: &Path) -> Result<Self, VaultError> {
        match read_key_text(path) {
            Ok(text) => {
                // A key file that came back from a restore or a copy may be open to others:
                // it is made private again, and the owner is told.
                make_private(path)?;
                return Self::decode(&text);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        let folder = folder.unwrap_or(Path::new("."));
        #[cfg(not(windows))]
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        // Windows: created with an access list for this user alone, before the key is written.
        #[cfg(windows)]
        let mut file = tempfile::Builder::new()
            .make_in(folder, zerohead_runner::platform::private::create_private)?;
        let key = Self::generate();
        file.write_all(key.encode().as_bytes())?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(path) {
            Ok(_) => Ok(key),
            // Someone else created it first: theirs is the key.
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                make_private(path)?;
                Self::decode(&read_key_text(path)?)
            }
            Err(error) => Err(error.error.into()),
        }
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&*self.0).into())
    }
}

/// On Unix, an existing key file that anyone but its owner can read or write is made
/// owner-only (0600), with a warning. On Windows it is given its access list for this user alone
/// again each time it is read. A failure refuses the key.
#[cfg(unix)]
fn make_private(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(path)?.permissions().mode();
    if mode & 0o077 != 0 {
        tracing::warn!(
            mode = format_args!("{:o}", mode & 0o777),
            "the connector key file was open to other users; it is now private to its owner"
        );
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_private(path: &Path) -> std::io::Result<()> {
    zerohead_runner::platform::private::make_private(path).map(drop)
}

/// The key file's text, wiped from memory when dropped.
fn read_key_text(path: &Path) -> std::io::Result<Zeroizing<String>> {
    std::fs::read_to_string(path).map(Zeroizing::new)
}

/// What a sealed credential is bound to: every part with its length in front, so that
/// `["a/b", "c"]` and `["a", "b/c"]` are different places.
fn bind(context: &[&str]) -> Vec<u8> {
    let mut bound = Vec::new();
    for part in context {
        bound.extend_from_slice(&(part.len() as u64).to_be_bytes());
        bound.extend_from_slice(part.as_bytes());
    }
    bound
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([redacted])")
    }
}

/// Seals `secret` for storage. `context` says where it will be stored, for example
/// `&[company_id, connector_id]`.
pub fn seal(key: &SecretKey, context: &[&str], secret: &Secret) -> Result<String, VaultError> {
    let nonce = XNonce::generate();
    let sealed = key
        .cipher()
        .encrypt(
            &nonce,
            Payload {
                msg: secret.expose().as_bytes(),
                aad: &bind(context),
            },
        )
        .map_err(|_| VaultError::CannotSeal)?;
    let mut bytes = nonce.to_vec();
    bytes.extend_from_slice(&sealed);
    Ok(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// Opens what [`seal`] produced with the same key and the same `context`.
pub fn open(key: &SecretKey, context: &[&str], sealed: &str) -> Result<Secret, VaultError> {
    let text = open_zeroizing(key, context, sealed)?;
    Ok(Secret::new(text.as_str()))
}

/// Opens what [`seal`] produced into a [`Zeroizing<String>`] for outbound callers outside this
/// crate (such as the chat bridge).
pub fn open_zeroizing(
    key: &SecretKey,
    context: &[&str],
    sealed: &str,
) -> Result<Zeroizing<String>, VaultError> {
    let bytes = sealed
        .strip_prefix(PREFIX)
        .and_then(|text| URL_SAFE_NO_PAD.decode(text).ok())
        .filter(|bytes| bytes.len() > NONCE_LEN)
        .ok_or(VaultError::Malformed)?;
    let (nonce, sealed) = bytes.split_at(NONCE_LEN);
    let nonce = XNonce::try_from(nonce).map_err(|_| VaultError::Malformed)?;
    let plain = Zeroizing::new(
        key.cipher()
            .decrypt(
                &nonce,
                Payload {
                    msg: sealed,
                    aad: &bind(context),
                },
            )
            .map_err(|_| VaultError::CannotOpen)?,
    );
    let text = std::str::from_utf8(&plain).map_err(|_| VaultError::CannotOpen)?;
    Ok(Zeroizing::new(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "tok_ABCDEFGHIJKLMNOP";

    #[cfg(unix)]
    #[test]
    fn an_existing_key_file_open_to_others_is_made_private_and_still_works() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connector.key");
        let key = SecretKey::load_or_create(&path).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600, "created private");
        for open_mode in [0o644, 0o666, 0o640, 0o604] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(open_mode)).unwrap();
            let again = SecretKey::load_or_create(&path).unwrap();
            assert_eq!(mode(&path), 0o600, "{open_mode:o} was tightened");
            // Same key: what was sealed before still opens.
            let sealed = seal(&key, &["c"], &Secret::new(TOKEN)).unwrap();
            assert_eq!(open(&again, &["c"], &sealed).unwrap(), Secret::new(TOKEN));
        }
        // Read-only for its owner is left as it is.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
        SecretKey::load_or_create(&path).unwrap();
        assert_eq!(mode(&path), 0o400);
    }

    #[test]
    fn a_sealed_credential_opens_with_the_same_key_and_place() {
        let key = SecretKey::generate();
        let sealed = seal(&key, &["company-1", "connector-1"], &Secret::new(TOKEN)).unwrap();
        let opened = open(&key, &["company-1", "connector-1"], &sealed).unwrap();
        assert_eq!(opened, Secret::new(TOKEN));
        // Sealing twice gives different text, so equal credentials cannot be spotted.
        let again = seal(&key, &["company-1", "connector-1"], &Secret::new(TOKEN)).unwrap();
        assert_ne!(sealed, again);
    }

    #[test]
    fn the_stored_form_does_not_contain_the_credential() {
        let key = SecretKey::generate();
        let sealed = seal(&key, &["c"], &Secret::new(TOKEN)).unwrap();
        assert!(sealed.starts_with("v1."));
        assert!(!sealed.contains(TOKEN));
        let raw = URL_SAFE_NO_PAD.decode(&sealed[3..]).unwrap();
        assert!(
            !raw.windows(8)
                .any(|window| TOKEN.as_bytes().windows(8).any(|w| w == window))
        );
        assert!(!sealed.contains(&URL_SAFE_NO_PAD.encode(TOKEN)));
    }

    #[test]
    fn a_wrong_key_a_wrong_place_and_damage_all_fail_cleanly() {
        let key = SecretKey::generate();
        let sealed = seal(&key, &["company-1", "connector-1"], &Secret::new(TOKEN)).unwrap();
        let fails = |result: Result<Secret, VaultError>| {
            let error = result.unwrap_err();
            assert!(matches!(error, VaultError::CannotOpen), "{error:?}");
            assert!(!error.to_string().contains(TOKEN));
        };
        fails(open(
            &SecretKey::generate(),
            &["company-1", "connector-1"],
            &sealed,
        ));
        // Copied onto another connector, or another company.
        fails(open(&key, &["company-1", "connector-2"], &sealed));
        fails(open(&key, &["company-2", "connector-1"], &sealed));
        // One character changed.
        let mut damaged = sealed.clone().into_bytes();
        let last = damaged.len() - 1;
        damaged[last] = if damaged[last] == b'A' { b'B' } else { b'A' };
        fails(open(
            &key,
            &["company-1", "connector-1"],
            &String::from_utf8(damaged).unwrap(),
        ));
        for malformed in [
            "",
            "v1.",
            "v2.AAAA",
            "plain text",
            "v1.not base64!",
            &sealed[..20],
        ] {
            let error = open(&key, &["company-1", "connector-1"], malformed).unwrap_err();
            assert!(
                matches!(error, VaultError::Malformed),
                "{malformed:?}: {error:?}"
            );
        }
    }

    #[test]
    fn a_place_is_its_parts_and_not_the_text_they_make_when_joined() {
        let key = SecretKey::generate();
        let sealed = seal(&key, &["a/b", "c"], &Secret::new(TOKEN)).unwrap();
        // The same characters, split differently, are another place.
        assert!(matches!(
            open(&key, &["a", "b/c"], &sealed),
            Err(VaultError::CannotOpen)
        ));
        assert!(matches!(
            open(&key, &["a/b/c"], &sealed),
            Err(VaultError::CannotOpen)
        ));
        assert_eq!(
            open(&key, &["a/b", "c"], &sealed).unwrap(),
            Secret::new(TOKEN)
        );
    }

    #[test]
    fn a_key_file_is_created_once_and_read_back() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("connector.key");
        let first = SecretKey::load_or_create(&path).unwrap();
        let second = SecretKey::load_or_create(&path).unwrap();
        assert_eq!(first.encode(), second.encode());
        // What one seals the other opens, and the file holds the key's text form.
        let sealed = seal(&first, &["c"], &Secret::new(TOKEN)).unwrap();
        assert_eq!(open(&second, &["c"], &sealed).unwrap(), Secret::new(TOKEN));
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, *first.encode());
        assert_eq!(
            SecretKey::decode(&format!("{text}\n")).unwrap().encode(),
            first.encode()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_damaged_key_file_is_an_error_and_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("connector.key");
        std::fs::write(&path, "not a key").unwrap();
        assert!(matches!(
            SecretKey::load_or_create(&path),
            Err(VaultError::BadKey)
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a key");
        assert!(matches!(SecretKey::decode("AAAA"), Err(VaultError::BadKey)));
    }

    #[test]
    fn a_key_never_prints() {
        let key = SecretKey::generate();
        assert_eq!(format!("{key:?}"), "SecretKey([redacted])");
    }
}
