//! `plan/37` M2: signed `notes.json` + `notes.json.signed` verification, multi-version jump
//! filtering, size/line caps, and graceful fallback when notes are missing or untrusted.
mod common;
use common::*;
use zerohead_update::{Outcome, ReleaseNoteEntry};

fn entry(version: &str, date: Option<&str>, notes: &str) -> ReleaseNoteEntry {
    ReleaseNoteEntry {
        version: version.to_owned(),
        date: date.map(str::to_owned),
        notes: notes.to_owned(),
    }
}

#[test]
fn valid_multi_version_jump_filters_to_running_lt_v_le_target_reverse_chronological() {
    let bucket = Bucket::new();
    let mut release = Release::good("0.15.0");
    release.notes = Some(vec![
        entry("0.16.0", Some("2026-12-12"), "### Added\n- Future."),
        entry("0.14.0", Some("2026-12-09"), "### Added\n- Fourteenth."),
        entry("0.15.0", Some("2026-12-11"), "### Added\n- Fifteenth."),
        entry("0.13.0", Some("2026-12-08"), "### Fixed\n- Thirteenth."),
        entry(
            "0.12.0",
            Some("2026-12-07"),
            "### Added\n- Already installed.",
        ),
        entry("0.11.0", Some("2026-12-06"), "### Added\n- Older."),
    ]);
    bucket.publish(release);
    let server = Server::start(bucket.dir.path());
    let Outcome::Available(found) = server.updater("0.12.0", &[bucket.key.public]).check() else {
        panic!("expected available");
    };
    assert_eq!(
        found.notes(),
        &[
            entry("0.15.0", Some("2026-12-11"), "### Added\n- Fifteenth."),
            entry("0.14.0", Some("2026-12-09"), "### Added\n- Fourteenth."),
            entry("0.13.0", Some("2026-12-08"), "### Fixed\n- Thirteenth."),
        ]
    );
}

#[test]
fn missing_notes_404_still_returns_available_with_empty_notes() {
    let bucket = Bucket::new();
    bucket.publish(Release::good("0.15.0"));
    let server = Server::start(bucket.dir.path());
    let Outcome::Available(found) = server.updater("0.14.0", &[bucket.key.public]).check() else {
        panic!("expected available");
    };
    assert!(found.notes().is_empty());

    // notes.json.signed exists, notes.json 404s.
    let bucket2 = Bucket::new();
    let mut r2 = Release::good("0.15.0");
    r2.notes = Some(vec![entry("0.15.0", Some("2026-12-11"), "- New.")]);
    bucket2.publish(r2);
    std::fs::remove_file(bucket2.path("releases/0.15.0/notes.json")).unwrap();
    let server2 = Server::start(bucket2.dir.path());
    let Outcome::Available(found2) = server2.updater("0.14.0", &[bucket2.key.public]).check()
    else {
        panic!("expected available");
    };
    assert!(found2.notes().is_empty());
}

#[test]
fn tampered_notes_json_or_bad_signature_falls_back_gracefully() {
    // 1. Tampered notes.json (SHA-256 mismatch)
    let bucket = Bucket::new();
    let mut release = Release::good("0.15.0");
    release.notes = Some(vec![entry("0.15.0", Some("2026-12-11"), "- Legit.")]);
    bucket.publish(release);
    std::fs::write(
        bucket.path("releases/0.15.0/notes.json"),
        br#"[{"version":"0.15.0","date":"2026-12-11","notes":"- Tampered."}]"#,
    )
    .unwrap();
    let server = Server::start(bucket.dir.path());
    let Outcome::Available(found) = server.updater("0.14.0", &[bucket.key.public]).check() else {
        panic!("tampered notes must not block available release");
    };
    assert!(found.notes().is_empty());

    // 2. Unknown signing key on notes.json.signed
    let bucket2 = Bucket::new();
    bucket2.publish(Release::good("0.15.0"));
    let stranger = Key::new();
    bucket2.publish_notes(
        "0.15.0",
        &[entry("0.15.0", Some("2026-12-11"), "- Stranger.")],
        &stranger,
    );
    let server2 = Server::start(bucket2.dir.path());
    let Outcome::Available(found2) = server2.updater("0.14.0", &[bucket2.key.public]).check()
    else {
        panic!("bad notes signer must not block available release");
    };
    assert!(found2.notes().is_empty());

    // 3. Signed for another version
    let bucket3 = Bucket::new();
    bucket3.publish(Release::good("0.15.0"));
    let json = serde_json::to_vec(&[entry("0.15.0", None, "- Notes.")]).unwrap();
    let sum = sha256_hex(&json);
    let signed_part = format!(
        "zerohead release notes\nkey={}\nversion=0.14.0\nfile=notes.json\nsha256={sum}\n",
        bucket3.key.id()
    );
    let stmt = format!(
        "{signed_part}signature={}\n",
        bucket3.key.sign(signed_part.as_bytes())
    );
    std::fs::write(bucket3.path("releases/0.15.0/notes.json"), &json).unwrap();
    std::fs::write(bucket3.path("releases/0.15.0/notes.json.signed"), stmt).unwrap();
    let server3 = Server::start(bucket3.dir.path());
    let Outcome::Available(found3) = server3.updater("0.14.0", &[bucket3.key.public]).check()
    else {
        panic!("wrong version notes statement must not block available release");
    };
    assert!(found3.notes().is_empty());
}

#[test]
fn oversized_notes_body_and_line_caps_work() {
    // Oversized > 64 KiB notes.json is rejected gracefully without blocking release.
    let bucket = Bucket::new();
    bucket.publish(Release::good("0.15.0"));
    let big = "x".repeat(70 * 1024);
    bucket.publish_notes("0.15.0", &[entry("0.15.0", None, &big)], &bucket.key);
    let server = Server::start(bucket.dir.path());
    let Outcome::Available(found) = server.updater("0.14.0", &[bucket.key.public]).check() else {
        panic!("oversized notes must not block available release");
    };
    assert!(found.notes().is_empty());

    // Per-entry > 200 lines (within 64 KiB total) is truncated cleanly with trailing ellipsis.
    let bucket2 = Bucket::new();
    bucket2.publish(Release::good("0.15.0"));
    let many_lines = (1..=250)
        .map(|i| format!("- Line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    bucket2.publish_notes(
        "0.15.0",
        &[entry("0.15.0", None, &many_lines)],
        &bucket2.key,
    );
    let server2 = Server::start(bucket2.dir.path());
    let Outcome::Available(found2) = server2.updater("0.14.0", &[bucket2.key.public]).check()
    else {
        panic!("expected available");
    };
    assert_eq!(found2.notes().len(), 1);
    let lines: Vec<&str> = found2.notes()[0].notes.lines().collect();
    assert_eq!(lines.len(), 200);
    assert_eq!(lines.last().copied(), Some("…"));
}
