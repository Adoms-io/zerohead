//! The statement's format against OpenSSL, as `scripts/release-sign.sh` (milestone 1) will make
//! it: an Ed25519 key from `openssl genpkey`, the statement signed with
//! `openssl pkeyutl -sign -rawin`, the signature base64 with padding, `key=` the first 16 hex
//! characters of the SHA-256 of the raw 32-byte public key.
#![cfg(unix)] // the stand-in releases hold shell scripts
mod common;
use common::*;
use std::process::Command;

fn openssl(args: &[&str], dir: &std::path::Path) -> Option<Vec<u8>> {
    let out = Command::new("openssl")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

#[test]
fn a_statement_signed_with_openssl_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let Some(version_text) = openssl(&["version"], dir.path()) else {
        eprintln!("skipped: openssl is not on the PATH");
        return;
    };
    let version_text = String::from_utf8_lossy(&version_text).into_owned();
    if !version_text.starts_with("OpenSSL 3") {
        eprintln!("skipped: needs OpenSSL 3.x, found {version_text:?}");
        return;
    }

    openssl(
        &["genpkey", "-algorithm", "ed25519", "-out", "key.pem"],
        dir.path(),
    )
    .expect("genpkey");
    // The raw 32-byte public key is the last 32 bytes of its DER encoding.
    let der = openssl(
        &["pkey", "-in", "key.pem", "-pubout", "-outform", "DER"],
        dir.path(),
    )
    .unwrap();
    let public: [u8; 32] = der[der.len() - 32..].try_into().unwrap();

    let key_id = zerohead_update::keys::key_id(&public);
    assert_eq!(key_id.len(), 16);
    // The same id from the command line: sha256 of the raw key bytes.
    std::fs::write(dir.path().join("raw.pub"), public).unwrap();
    let sum = openssl(&["dgst", "-sha256", "-r", "raw.pub"], dir.path()).unwrap();
    assert!(String::from_utf8_lossy(&sum).starts_with(&key_id));

    let archive = archive("0.2.0", &program_saying("0.2.0"));
    let fields = Fields {
        key_id,
        platform: PLATFORM.to_owned(),
        version: "0.2.0".to_owned(),
        file: file_name("0.2.0"),
        sha256: sha256_hex(&archive),
    };
    std::fs::write(dir.path().join("statement.txt"), fields.signed_part()).unwrap();
    openssl(
        &[
            "pkeyutl",
            "-sign",
            "-inkey",
            "key.pem",
            "-rawin",
            "-in",
            "statement.txt",
            "-out",
            "statement.sig",
        ],
        dir.path(),
    )
    .expect("pkeyutl -sign");
    let sig = std::fs::read(dir.path().join("statement.sig")).unwrap();
    assert_eq!(sig.len(), 64);
    use base64::Engine as _;
    let statement = format!(
        "{}signature={}\n",
        fields.signed_part(),
        base64::engine::general_purpose::STANDARD.encode(sig)
    );

    let bucket = Bucket::new();
    let file = file_name("0.2.0");
    let put = |key: &str, bytes: &[u8]| {
        let path = bucket.path(key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    put(
        &format!("releases/0.2.0/{file}.signed"),
        statement.as_bytes(),
    );
    put(&format!("releases/0.2.0/{file}"), &archive);
    put(
        &format!("latest/{PLATFORM}"),
        format!("version=0.2.0\nfile={file}\nsha256={}\n", fields.sha256).as_bytes(),
    );
    let server = Server::start(bucket.dir.path());

    let outcome = server.updater("0.1.4", &[public]).check();
    assert!(
        matches!(outcome, zerohead_update::Outcome::Available(_)),
        "{outcome:?}"
    );
    // And another key does not.
    let other = Key::new();
    assert!(matches!(
        server.updater("0.1.4", &[other.public]).check(),
        zerohead_update::Outcome::NotSigned { .. }
    ));
}

/// Milestone 1's own script, run on a stand-in release folder: what it signs, this crate trusts.
#[test]
fn a_statement_from_release_sign_sh_verifies() {
    let dir = tempfile::tempdir().unwrap();
    let Some(version_text) = openssl(&["version"], dir.path()) else {
        eprintln!("skipped: openssl is not on the PATH");
        return;
    };
    if !String::from_utf8_lossy(&version_text).starts_with("OpenSSL 3") {
        eprintln!("skipped: needs OpenSSL 3.x");
        return;
    }
    openssl(
        &["genpkey", "-algorithm", "ed25519", "-out", "key.pem"],
        dir.path(),
    )
    .expect("genpkey");
    let der = openssl(
        &["pkey", "-in", "key.pem", "-pubout", "-outform", "DER"],
        dir.path(),
    )
    .unwrap();
    let public: [u8; 32] = der[der.len() - 32..].try_into().unwrap();

    // The release folder as `scripts/release-linux.sh` lays it out, served as the bucket.
    let bucket = Bucket::new();
    let file = file_name("0.2.0");
    let archive = archive("0.2.0", &program_saying("0.2.0"));
    let sum = sha256_hex(&archive);
    let put = |key: &str, bytes: &[u8]| {
        let path = bucket.path(key);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    put(&format!("releases/0.2.0/{file}"), &archive);
    put(
        &format!("releases/0.2.0/{file}.sha256"),
        format!("{sum}  {file}\n").as_bytes(),
    );
    put(
        &format!("latest/{PLATFORM}"),
        format!("version=0.2.0\nfile={file}\nsha256={sum}\n").as_bytes(),
    );

    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/release-sign.sh");
    let key = std::fs::read_to_string(dir.path().join("key.pem")).unwrap();
    let out = Command::new("sh")
        .arg(&script)
        .arg(bucket.dir.path())
        .env("RELEASE_SIGNING_KEY", key)
        .env("TMPDIR", dir.path())
        .output()
        .expect("release-sign.sh runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let server = Server::start(bucket.dir.path());
    assert!(matches!(
        server.updater("0.1.4", &[public]).check(),
        zerohead_update::Outcome::Available(_)
    ));
    assert!(matches!(
        server.updater("0.1.4", &[Key::new().public]).check(),
        zerohead_update::Outcome::NotSigned { .. }
    ));
}
