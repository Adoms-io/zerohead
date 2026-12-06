//! The public keys a release's statement may be signed with (`plan/10` §3).
//!
//! Ed25519 public keys, raw 32 bytes each, at most two so that a key can be rotated: ship a
//! release that carries the old and the new key, sign later releases with the new one, and drop
//! the old key a few releases on.
//!
//! **The list is empty for now.** The owner has not made the signing key yet, and until the key
//! is added here every statement is "not signed by zerohead", so nothing is ever installed. The
//! owner's public key (it is public) is added in a later change.

/// The built-in keys. There is no other way to add one at run time (`Updater::for_test` exists
/// only with the `test-support` feature, which a release build never turns on).
pub const BUILT_IN: &[[u8; 32]] = &[];

/// Most keys the program carries at once.
pub const MOST_KEYS: usize = 2;

const _: () = assert!(BUILT_IN.len() <= MOST_KEYS);

/// What a statement's `key=` line says: the first 16 lowercase hex characters of the SHA-256 of
/// the raw public key.
pub fn key_id(key: &[u8; 32]) -> String {
    use sha2::{Digest, Sha256};
    let mut id = crate::hex(&Sha256::digest(key));
    id.truncate(16);
    id
}
