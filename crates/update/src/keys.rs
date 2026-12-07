//! The public keys a release's statement may be signed with (`plan/10` §3).
//!
//! Ed25519 public keys, raw 32 bytes each, at most two so that a key can be rotated: ship a
//! release that carries the old and the new key, sign later releases with the new one, and drop
//! the old key a few releases on.
//!
//! The list holds the owner's release key, added on 2026-12-07 (key id `a381ac202a077207`). Its
//! private half is the secret `RELEASE_SIGNING_KEY` of the GitHub environment `release`, read only
//! by the release workflow's `sign` job (`plan/10` §3). The PEM the owner gave is kept in the test
//! below, so the bytes here can always be checked against it.

/// The built-in keys. There is no other way to add one at run time (`Updater::for_test` exists
/// only with the `test-support` feature, which a release build never turns on).
pub const BUILT_IN: &[[u8; 32]] = &[OWNER_2026_12];

/// The owner's release key since 2026-12-07: the raw 32 bytes of its Ed25519 public key.
const OWNER_2026_12: [u8; 32] = [
    0xc9, 0x42, 0x05, 0x97, 0x3d, 0xec, 0x42, 0x8b, 0x75, 0x09, 0x52, 0x88, 0x70, 0x40, 0xcb, 0x2a,
    0x38, 0xf2, 0xcc, 0xc7, 0x08, 0xc4, 0x6c, 0x06, 0xee, 0x55, 0x73, 0x30, 0x34, 0x6d, 0x3b, 0xcc,
];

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

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    /// The public key exactly as the owner gave it (`openssl pkey -in <key> -pubout`).
    const OWNER_2026_12_PEM: &str = "-----BEGIN PUBLIC KEY-----
MCowBQYDK2VwAyEAyUIFlz3sQot1CVKIcEDLKjjyzMcIxGwG7lVzMDRtO8w=
-----END PUBLIC KEY-----
";

    #[test]
    fn the_built_in_key_is_the_one_in_the_owners_pem() {
        let body: String = OWNER_2026_12_PEM
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .collect();
        let der = base64::engine::general_purpose::STANDARD
            .decode(body)
            .unwrap();
        // An Ed25519 public key in DER: this fixed 12-byte prefix, then the 32 raw bytes, the
        // same split `scripts/release-sign.sh` makes with `tail -c 32`.
        let (prefix, raw) = der.split_at(12);
        assert_eq!(
            prefix,
            [
                0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00
            ]
        );
        assert_eq!(raw, OWNER_2026_12);
        assert_eq!(BUILT_IN, [OWNER_2026_12]);
    }

    #[test]
    fn the_owners_key_id_is_the_one_release_sign_sh_writes() {
        // `sha256sum` of the raw 32 bytes, first 16 characters, as `release-sign.sh` computes it.
        assert_eq!(key_id(&OWNER_2026_12), "a381ac202a077207");
    }
}
