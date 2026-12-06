//! `plan/10` §8, "Trust" (the check): a good statement; an unknown key; a bad signature; a
//! version, platform or file that differs from `latest/`.
mod common;
use common::*;
use zerohead_update::{Outcome, Updater};

fn check(release: Release, trusted: impl FnOnce(&Bucket) -> Vec<[u8; 32]>) -> Outcome {
    let bucket = Bucket::new();
    bucket.publish(release);
    let server = Server::start(bucket.dir.path());
    server.updater("0.1.4", &trusted(&bucket)).check()
}

fn trusting_the_bucket_key(bucket: &Bucket) -> Vec<[u8; 32]> {
    vec![bucket.key.public]
}

fn not_signed(outcome: &Outcome) {
    let Outcome::NotSigned { version } = outcome else {
        panic!("expected not signed, got {outcome:?}");
    };
    assert_eq!(version.to_string(), "0.2.0");
    assert_eq!(outcome.skip_version(), Some(version));
    assert_eq!(
        outcome.to_string(),
        "The download of 0.2.0 is not signed by zerohead, so nothing was changed."
    );
}

#[test]
fn a_good_statement_is_accepted_and_the_signed_checksum_is_the_archives() {
    let release = Release::good("0.2.0");
    let sha = sha256_hex(&release.archive);
    let Outcome::Available(found) = check(release, trusting_the_bucket_key) else {
        panic!("not available");
    };
    assert_eq!(found.sha256(), sha);
}

#[test]
fn either_of_two_built_in_keys_may_have_signed() {
    let old = Key::new();
    let outcome = check(Release::good("0.2.0"), |bucket| {
        vec![old.public, bucket.key.public]
    });
    assert!(matches!(outcome, Outcome::Available(_)));
}

#[test]
fn with_no_keys_every_statement_is_not_signed_by_zerohead() {
    not_signed(&check(Release::good("0.2.0"), |_| vec![]));
}

#[test]
fn an_unknown_key_is_not_signed() {
    let release = Release {
        signer: Some(Key::new()),
        ..Release::good("0.2.0")
    };
    not_signed(&check(release, trusting_the_bucket_key));
}

#[test]
fn a_statement_that_names_the_trusted_key_but_is_signed_by_another_is_not_signed() {
    let release = Release {
        statement_fields: Some(Box::new(|fields| fields)),
        signer: Some(Key::new()),
        ..Release::good("0.2.0")
    };
    let bucket = Bucket::new();
    // Publish with the stranger's signature but the trusted key's id on the `key=` line.
    let stranger = release.signer.as_ref().unwrap();
    let archive = release.archive.clone();
    let fields = Fields {
        key_id: bucket.key.id(),
        platform: PLATFORM.to_owned(),
        version: "0.2.0".to_owned(),
        file: file_name("0.2.0"),
        sha256: sha256_hex(&archive),
    };
    let plain = Release {
        no_statement: true,
        ..Release::good("0.2.0")
    };
    bucket.publish(plain);
    std::fs::write(
        bucket.path(&format!("releases/0.2.0/{}.signed", file_name("0.2.0"))),
        fields.statement(stranger),
    )
    .unwrap();
    let server = Server::start(bucket.dir.path());
    not_signed(&server.updater("0.1.4", &[bucket.key.public]).check());
}

#[test]
fn a_bad_signature_is_not_signed() {
    let bucket = Bucket::new();
    bucket.publish(Release::good("0.2.0"));
    let path = bucket.path(&format!("releases/0.2.0/{}.signed", file_name("0.2.0")));
    // Change the checksum the statement signs, keeping the old signature.
    let text = std::fs::read_to_string(&path).unwrap();
    let sha = text
        .lines()
        .find_map(|line| line.strip_prefix("sha256="))
        .unwrap()
        .to_owned();
    let other = "b".repeat(64);
    std::fs::write(&path, text.replace(&sha, &other)).unwrap();
    let latest = bucket.path("latest/linux-x86_64");
    let latest_text = std::fs::read_to_string(&latest).unwrap();
    std::fs::write(&latest, latest_text.replace(&sha, &other)).unwrap();
    let server = Server::start(bucket.dir.path());
    not_signed(&server.updater("0.1.4", &[bucket.key.public]).check());
}

#[test]
fn a_garbled_signature_or_a_malformed_statement_is_not_signed() {
    for damage in [
        |text: String| text.replace("signature=", "signature=!!"),
        |text: String| text.replace("signature=", "signature=AAAA"),
        |text: String| text.replacen("zerohead release", "zerohead releaze", 1),
        |text: String| format!("{text}extra=1\n"),
        |text: String| {
            text.lines()
                .filter(|l| !l.starts_with("platform="))
                .collect::<Vec<_>>()
                .join("\n")
                + "\n"
        },
        |_: String| String::new(),
        |_: String| "\u{0}\u{1}".to_owned(),
    ] {
        let bucket = Bucket::new();
        bucket.publish(Release::good("0.2.0"));
        let path = bucket.path(&format!("releases/0.2.0/{}.signed", file_name("0.2.0")));
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, damage(text)).unwrap();
        let server = Server::start(bucket.dir.path());
        not_signed(&server.updater("0.1.4", &[bucket.key.public]).check());
    }
}

#[test]
fn a_release_with_no_statement_is_not_signed() {
    let release = Release {
        no_statement: true,
        ..Release::good("0.2.0")
    };
    not_signed(&check(release, trusting_the_bucket_key));
}

#[test]
fn a_statement_that_cannot_be_fetched_is_could_not_reach_and_not_a_verdict() {
    let bucket = Bucket::new();
    bucket.publish(Release::good("0.2.0"));
    let server = Server::start(bucket.dir.path());
    server.behave(
        &format!("releases/0.2.0/{}.signed", file_name("0.2.0")),
        Behaviour::Status(500),
    );
    let outcome = server.updater("0.1.4", &[bucket.key.public]).check();
    assert!(matches!(outcome, Outcome::CouldNotReach { .. }));
    assert!(outcome.skip_version().is_none());
}

fn signed_but_different(change: impl Fn(Fields) -> Fields + 'static) -> Outcome {
    // Properly signed by the trusted key, but not what `latest/` named.
    check(
        Release {
            statement_fields: Some(Box::new(change)),
            ..Release::good("0.2.0")
        },
        trusting_the_bucket_key,
    )
}

#[test]
fn a_signed_statement_for_another_version_is_not_signed() {
    // An older signed release passed off under the newer version.
    not_signed(&signed_but_different(|fields| Fields {
        version: "0.1.9".to_owned(),
        file: file_name("0.1.9"),
        ..fields
    }));
}

#[test]
fn a_signed_statement_whose_version_alone_differs_is_not_signed() {
    // Only `version=` differs; the file is still the one `latest/` named.
    not_signed(&signed_but_different(|fields| Fields {
        version: "0.1.9".to_owned(),
        ..fields
    }));
}

#[test]
fn a_statement_signed_by_the_trusted_key_but_naming_another_key_is_not_signed() {
    not_signed(&signed_but_different(|fields| Fields {
        key_id: "0".repeat(16),
        ..fields
    }));
}

#[test]
fn a_statement_whose_last_line_has_no_newline_is_not_signed() {
    let bucket = Bucket::new();
    bucket.publish(Release::good("0.2.0"));
    let path = bucket.path(&format!("releases/0.2.0/{}.signed", file_name("0.2.0")));
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.trim_end_matches('\n')).unwrap();
    let server = Server::start(bucket.dir.path());
    not_signed(&server.updater("0.1.4", &[bucket.key.public]).check());
}

#[test]
fn a_signed_statement_for_another_platform_is_not_signed() {
    not_signed(&signed_but_different(|fields| Fields {
        platform: "macos-aarch64".to_owned(),
        ..fields
    }));
}

#[test]
fn a_signed_statement_for_another_file_is_not_signed() {
    not_signed(&signed_but_different(|fields| Fields {
        file: "zerohead-0.2.0-linux-x86_64.zip".to_owned(),
        ..fields
    }));
}

#[test]
fn a_signed_checksum_that_latest_does_not_repeat_is_not_signed() {
    not_signed(&signed_but_different(|fields| Fields {
        sha256: "c".repeat(64),
        ..fields
    }));
}

#[test]
fn the_check_never_downloads_the_archive() {
    let bucket = Bucket::new();
    bucket.publish(Release::good("0.2.0"));
    let server = Server::start(bucket.dir.path());
    let updater: Updater = server.updater("0.1.4", &[bucket.key.public]);
    let _ = updater.check();
    assert!(
        !server
            .requests()
            .iter()
            .any(|path| path.ends_with(".tar.gz"))
    );
}
