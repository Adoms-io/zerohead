//! The signed statement of one release (`plan/10` §3):
//!
//! ```text
//! zerohead release
//! key=<first 16 hex characters of the SHA-256 of the public key>
//! platform=linux-x86_64
//! version=0.2.0
//! file=zerohead-0.2.0-linux-x86_64.tar.gz
//! sha256=<the archive's SHA-256>
//! signature=<base64 of the Ed25519 signature of every line above, newlines included>
//! ```
//!
//! The bytes signed run from the first byte up to and including the `\n` that ends the `sha256=`
//! line: UTF-8, `\n` line ends. Parsing is strict: the lines come in this order and nothing else
//! is in the file.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, UnparsedPublicKey};

use crate::keys::key_id;

pub(crate) struct Statement {
    pub key: String,
    pub platform: String,
    pub version: String,
    pub file: String,
    pub sha256: String,
    signed: Vec<u8>,
    signature: Vec<u8>,
}

impl Statement {
    /// `None` for anything that is not exactly the format above.
    pub fn parse(bytes: &[u8]) -> Option<Statement> {
        let text = std::str::from_utf8(bytes).ok()?;
        // Every line ends with `\n`, the last one too.
        let body = text.strip_suffix('\n')?;
        let lines: Vec<&str> = body.split('\n').collect();
        let [head, key, platform, version, file, sha256, signature] = lines.as_slice() else {
            return None;
        };
        if *head != "zerohead release" {
            return None;
        }
        let value = |line: &str, name: &str| line.strip_prefix(name).map(str::to_owned);
        let (key, platform, version, file, sha256) = (
            value(key, "key=")?,
            value(platform, "platform=")?,
            value(version, "version=")?,
            value(file, "file=")?,
            value(sha256, "sha256=")?,
        );
        let signature = STANDARD
            .decode(signature.strip_prefix("signature=")?)
            .ok()?;
        // Everything up to and including the newline that ends the `sha256=` line.
        let signed_len = text.len() - signature_line_len(text)?;
        Some(Statement {
            key,
            platform,
            version,
            file,
            sha256,
            signed: text.as_bytes()[..signed_len].to_vec(),
            signature,
        })
    }

    /// Whether one of `keys` made this statement: its `key=` names that key and the signature is
    /// good.
    pub fn signed_by(&self, keys: &[[u8; 32]]) -> bool {
        signed_by_keys(&self.key, &self.signed, &self.signature, keys)
    }
}

/// The signed statement of one release's `notes.json` (`plan/37` §2.2):
///
/// ```text
/// zerohead release notes
/// key=<first 16 hex characters of the SHA-256 of the public key>
/// version=0.15.0
/// file=notes.json
/// sha256=<the notes.json SHA-256>
/// signature=<base64 of the Ed25519 signature of every line above, newlines included>
/// ```
pub(crate) struct NotesStatement {
    pub key: String,
    pub version: String,
    pub file: String,
    pub sha256: String,
    signed: Vec<u8>,
    signature: Vec<u8>,
}

impl NotesStatement {
    /// `None` for anything that is not exactly the format above.
    pub fn parse(bytes: &[u8]) -> Option<NotesStatement> {
        let text = std::str::from_utf8(bytes).ok()?;
        let body = text.strip_suffix('\n')?;
        let lines: Vec<&str> = body.split('\n').collect();
        let [head, key, version, file, sha256, signature] = lines.as_slice() else {
            return None;
        };
        if *head != "zerohead release notes" {
            return None;
        }
        let value = |line: &str, name: &str| line.strip_prefix(name).map(str::to_owned);
        let (key, version, file, sha256) = (
            value(key, "key=")?,
            value(version, "version=")?,
            value(file, "file=")?,
            value(sha256, "sha256=")?,
        );
        let signature = STANDARD
            .decode(signature.strip_prefix("signature=")?)
            .ok()?;
        let signed_len = text.len() - signature_line_len(text)?;
        Some(NotesStatement {
            key,
            version,
            file,
            sha256,
            signed: text.as_bytes()[..signed_len].to_vec(),
            signature,
        })
    }

    /// Whether one of `keys` made this statement: its `key=` names that key and the signature is
    /// good.
    pub fn signed_by(&self, keys: &[[u8; 32]]) -> bool {
        signed_by_keys(&self.key, &self.signed, &self.signature, keys)
    }
}

fn signed_by_keys(key_hex: &str, signed: &[u8], signature: &[u8], keys: &[[u8; 32]]) -> bool {
    keys.iter().any(|key| {
        key_id(key) == key_hex
            && UnparsedPublicKey::new(&ED25519, key)
                .verify(signed, signature)
                .is_ok()
    })
}

/// How many bytes the final `signature=` line takes at the end of `text`, newline included.
fn signature_line_len(text: &str) -> Option<usize> {
    let trimmed = text.strip_suffix('\n')?;
    let start = trimmed.rfind('\n')? + 1;
    Some(text.len() - start)
}
