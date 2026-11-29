//! Credentials at rest: sealed with a key that lives beside the install database, never in a
//! company folder.
//!
//! The sealed text is what the server stores in a company's database. `context` names where
//! it is stored (the company and the connector), and a sealed credential only opens with the
//! same context, so one cannot be copied onto another connector or company.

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
    /// The file is created private to the current user (mode 0600 on Unix; on Windows it
    /// inherits the folder's permissions) and is never overwritten.
    pub fn load_or_create(path: &Path) -> Result<Self, VaultError> {
        match std::fs::read_to_string(path) {
            Ok(text) => return Self::decode(&text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        let mut file = tempfile::NamedTempFile::new_in(folder.unwrap_or(Path::new(".")))?;
        let key = Self::generate();
        file.write_all(key.encode().as_bytes())?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(path) {
            Ok(_) => Ok(key),
            // Someone else created it first: theirs is the key.
            Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                Self::decode(&std::fs::read_to_string(path)?)
            }
            Err(error) => Err(error.error.into()),
        }
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&*self.0).into())
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([redacted])")
    }
}

/// Seals `secret` for storage. `context` says where it will be stored, for example
/// `"<company id>/<connector id>"`.
pub fn seal(key: &SecretKey, context: &str, secret: &Secret) -> Result<String, VaultError> {
    let nonce = XNonce::generate();
    let sealed = key
        .cipher()
        .encrypt(
            &nonce,
            Payload {
                msg: secret.expose().as_bytes(),
                aad: context.as_bytes(),
            },
        )
        .map_err(|_| VaultError::CannotOpen)?;
    let mut bytes = nonce.to_vec();
    bytes.extend_from_slice(&sealed);
    Ok(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes)))
}

/// Opens what [`seal`] produced with the same key and the same `context`.
pub fn open(key: &SecretKey, context: &str, sealed: &str) -> Result<Secret, VaultError> {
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
                    aad: context.as_bytes(),
                },
            )
            .map_err(|_| VaultError::CannotOpen)?,
    );
    let text = std::str::from_utf8(&plain).map_err(|_| VaultError::CannotOpen)?;
    Ok(Secret::new(text))
}
