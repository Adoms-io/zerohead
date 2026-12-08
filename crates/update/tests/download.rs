//! `plan/10` §8, "Trust" (the download): an archive whose checksum differs; a body over the
//! limit; an unpacked program that says another version or does not run. In each bad case the
//! folder is left empty and the version is not tried again (or, for the network's faults, is).
#![cfg(unix)] // the stand-in releases hold shell scripts
mod common;
use common::*;
use zerohead_update::{Failure, Fetched, Release as Found, Tuning, Updater};

struct Fixture {
    bucket: Bucket,
    server: Server,
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new(release: Release) -> Fixture {
        let bucket = Bucket::new();
        bucket.publish(release);
        let server = Server::start(bucket.dir.path());
        Fixture {
            bucket,
            server,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn updater(&self) -> Updater {
        self.server
            .updater("0.1.4", &[self.bucket.key.public])
            .with_tuning(self.server.quick())
    }

    fn found(&self, updater: &Updater) -> Found {
        match updater.check() {
            zerohead_update::Outcome::Available(release) => release,
            other => panic!("expected an available release, got {other:?}"),
        }
    }

    fn download_with(&self, tuning: Tuning) -> Result<Fetched, Failure> {
        let updater = self.updater().with_tuning(tuning);
        let found = self.found(&updater);
        updater.download(&found, self.dir.path())
    }

    fn download(&self) -> Result<Fetched, Failure> {
        self.download_with(self.server.quick())
    }

    fn nothing_left(&self) {
        assert_eq!(listing(self.dir.path()), Vec::<String>::new());
    }
}

#[test]
fn a_good_release_leaves_one_checked_executable_program() {
    let fixture = Fixture::new(Release::good("0.2.0"));
    let fetched = fixture.download().unwrap();
    assert_eq!(fetched.version.to_string(), "0.2.0");
    assert_eq!(fetched.program, fixture.dir.path().join(".zerohead.new"));
    assert_eq!(listing(fixture.dir.path()), [".zerohead.new"]);
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&fetched.program)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(
        std::fs::read(&fetched.program).unwrap(),
        program_saying("0.2.0")
    );
}

#[test]
fn only_the_program_is_unpacked_not_the_other_files_of_the_archive() {
    let fixture = Fixture::new(Release::good("0.2.0"));
    fixture.download().unwrap();
    assert!(!fixture.dir.path().join("LICENSE").exists());
    assert!(
        !fixture
            .dir
            .path()
            .join("zerohead-0.2.0-linux-x86_64")
            .exists()
    );
}

#[test]
fn a_leftover_download_is_deleted_at_the_next_try() {
    let fixture = Fixture::new(Release::good("0.2.0"));
    std::fs::write(fixture.dir.path().join(".zerohead.download"), b"half").unwrap();
    std::fs::write(fixture.dir.path().join(".zerohead.new"), b"old").unwrap();
    fixture.download().unwrap();
    assert_eq!(listing(fixture.dir.path()), [".zerohead.new"]);
    assert_eq!(
        std::fs::read(fixture.dir.path().join(".zerohead.new")).unwrap(),
        program_saying("0.2.0")
    );
}

#[test]
fn files_beside_the_program_in_the_folder_are_never_touched() {
    let fixture = Fixture::new(Release::good("0.2.0"));
    std::fs::write(
        fixture.dir.path().join("zerohead"),
        b"the installed program",
    )
    .unwrap();
    fixture.download().unwrap();
    assert_eq!(
        std::fs::read(fixture.dir.path().join("zerohead")).unwrap(),
        b"the installed program"
    );
    let fixture = Fixture::new(Release {
        archive: archive("0.2.0", b"#!/bin/sh\nexit 1\n"),
        ..Release::good("0.2.0")
    });
    std::fs::write(
        fixture.dir.path().join("zerohead"),
        b"the installed program",
    )
    .unwrap();
    assert!(fixture.download().is_err());
    assert_eq!(listing(fixture.dir.path()), ["zerohead"]);
}

#[test]
fn an_archive_whose_checksum_differs_is_not_signed_and_is_deleted() {
    let other = archive("0.2.0", &program_saying("0.2.0"));
    let mut tampered = other.clone();
    tampered.extend_from_slice(b"extra");
    let fixture = Fixture::new(Release {
        swap_archive_after_signing: Some(tampered),
        ..Release::good("0.2.0")
    });
    let failure = fixture.download().unwrap_err();
    let Failure::NotSigned { version } = &failure else {
        panic!("{failure:?}")
    };
    assert_eq!(failure.skip_version(), Some(version));
    assert_eq!(
        failure.to_string(),
        "The download of 0.2.0 is not signed by zerohead, so nothing was changed."
    );
    fixture.nothing_left();
}

#[test]
fn a_body_over_the_limit_is_deleted_and_the_version_skipped() {
    // With a content length and without one (the body just goes on).
    for no_length in [false, true] {
        let fixture = Fixture::new(Release::good("0.2.0"));
        let archive_path = "releases/0.2.0/zerohead-0.2.0-linux-x86_64.tar.gz";
        if no_length {
            fixture.server.behave(archive_path, Behaviour::NoLength);
        }
        let size = std::fs::metadata(fixture.bucket.path(archive_path))
            .unwrap()
            .len();
        let tuning = Tuning {
            max_archive: size - 1,
            ..fixture.server.quick()
        };
        let failure = fixture.download_with(tuning).unwrap_err();
        assert!(matches!(failure, Failure::BadRelease { .. }), "{failure:?}");
        assert!(failure.skip_version().is_some());
        assert!(failure.to_string().contains("over the size limit"));
        fixture.nothing_left();
    }
}

#[test]
fn a_body_exactly_at_the_limit_is_fine() {
    let fixture = Fixture::new(Release::good("0.2.0"));
    let size = std::fs::metadata(
        fixture
            .bucket
            .path("releases/0.2.0/zerohead-0.2.0-linux-x86_64.tar.gz"),
    )
    .unwrap()
    .len();
    let tuning = Tuning {
        max_archive: size,
        ..fixture.server.quick()
    };
    assert!(fixture.download_with(tuning).is_ok());
}

#[test]
fn a_body_cut_short_a_500_and_a_slow_server_are_the_networks_and_leave_nothing() {
    for kind in ["cut", "500", "slow"] {
        let fixture = Fixture::new(Release::good("0.2.0"));
        let archive_path = "releases/0.2.0/zerohead-0.2.0-linux-x86_64.tar.gz";
        let mut tuning = fixture.server.quick();
        match kind {
            "cut" => fixture.server.behave(archive_path, Behaviour::CutShort),
            "500" => fixture.server.behave(archive_path, Behaviour::Status(500)),
            _ => {
                fixture.server.behave(
                    archive_path,
                    Behaviour::Slow(std::time::Duration::from_secs(3)),
                );
                tuning.archive_total = std::time::Duration::from_millis(500);
            }
        }
        let failure = fixture.download_with(tuning).unwrap_err();
        assert!(
            matches!(failure, Failure::CouldNotReach { .. }),
            "{kind}: {failure:?}"
        );
        assert!(
            failure.skip_version().is_none(),
            "{kind}: tried again later"
        );
        fixture.nothing_left();
    }
}

#[test]
fn no_server_for_the_archive_is_could_not_reach() {
    let fixture = Fixture::new(Release::good("0.2.0"));
    let updater = fixture.updater();
    let found = fixture.found(&updater);
    let gone = Server::start(fixture.bucket.dir.path());
    let port = gone.addr.port();
    drop(gone);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let elsewhere = Updater::for_test(
        "0.1.4",
        &format!("http://127.0.0.1:{port}/download"),
        &[fixture.bucket.key.public],
    );
    assert!(matches!(
        elsewhere.download(&found, fixture.dir.path()),
        Err(Failure::CouldNotReach { .. })
    ));
    fixture.nothing_left();
}

fn bad_release(release: Release, why: &str) {
    let fixture = Fixture::new(release);
    let failure = fixture.download().unwrap_err();
    let Failure::BadRelease { version, .. } = &failure else {
        panic!("{failure:?}")
    };
    assert_eq!(version.to_string(), "0.2.0");
    assert_eq!(failure.skip_version(), Some(version));
    assert!(failure.to_string().contains(why), "{failure}");
    assert!(failure.to_string().ends_with("so nothing was changed."));
    fixture.nothing_left();
}

#[test]
fn a_program_that_says_another_version_is_deleted() {
    bad_release(
        Release::with_program("0.2.0", &program_saying("0.3.0")),
        "another version",
    );
}

#[test]
fn a_program_that_says_nothing_useful_is_deleted() {
    bad_release(
        Release::with_program("0.2.0", b"#!/bin/sh\necho hello\n"),
        "another version",
    );
}

#[test]
fn a_program_that_exits_at_once_is_deleted() {
    bad_release(
        Release::with_program("0.2.0", b"#!/bin/sh\nexit 1\n"),
        "does not run",
    );
}

#[test]
fn a_program_that_is_not_a_program_is_deleted() {
    bad_release(
        Release::with_program("0.2.0", b"this is not an executable"),
        "does not run",
    );
}

#[test]
fn a_program_that_prints_the_right_words_but_fails_is_deleted() {
    bad_release(
        Release::with_program("0.2.0", b"#!/bin/sh\necho \"zerohead 0.2.0\"\nexit 3\n"),
        "does not run",
    );
}

#[test]
fn a_program_that_hangs_is_killed_and_deleted() {
    let fixture = Fixture::new(Release::with_program(
        "0.2.0",
        b"#!/bin/sh\nexec sleep 30\n",
    ));
    let tuning = Tuning {
        run_check: std::time::Duration::from_millis(300),
        ..fixture.server.quick()
    };
    let started = std::time::Instant::now();
    let failure = fixture.download_with(tuning).unwrap_err();
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(matches!(failure, Failure::BadRelease { .. }), "{failure:?}");
    fixture.nothing_left();
}

#[test]
fn an_archive_without_the_program_at_the_signed_path_is_deleted() {
    // Right name, wrong folder: only `zerohead-<version>-<platform>/zerohead` counts.
    bad_release(
        Release {
            archive: archive_with(
                "zerohead-9.9.9-linux-x86_64/zerohead",
                &program_saying("0.2.0"),
            ),
            ..Release::good("0.2.0")
        },
        "no program",
    );
    bad_release(
        Release {
            archive: archive_with("elsewhere/zerohead", &program_saying("0.2.0")),
            ..Release::good("0.2.0")
        },
        "no program",
    );
}

#[test]
fn an_archive_that_is_not_a_gzip_tar_is_deleted() {
    bad_release(
        Release {
            archive: b"not an archive at all".to_vec(),
            ..Release::good("0.2.0")
        },
        "could not be unpacked",
    );
}

/// A Windows release is a `.zip` holding `zerohead.exe` (`plan/19` §4): only that one file comes
/// out, as the checked program.
#[test]
fn a_windows_release_is_a_zip_and_only_its_program_comes_out() {
    use std::io::Write;
    let platform = "windows-x86_64";
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, body) in [
        ("zerohead-0.2.0-windows-x86_64/LICENSE", b"MIT\n".to_vec()),
        (
            "zerohead-0.2.0-windows-x86_64/zerohead.exe",
            program_saying("0.2.0"),
        ),
    ] {
        zip.start_file(name, options).unwrap();
        zip.write_all(&body).unwrap();
    }
    let archive = zip.finish().unwrap().into_inner();
    let bucket = Bucket::new();
    bucket.publish_on(platform, "0.2.0", &archive);
    let server = Server::start(bucket.dir.path());
    let updater = server
        .updater("0.1.4", &[bucket.key.public])
        .with_tuning(server.quick())
        .on_platform(platform);
    let found = match updater.check() {
        zerohead_update::Outcome::Available(release) => release,
        other => panic!("expected an available release, got {other:?}"),
    };
    assert_eq!(found.file(), "zerohead-0.2.0-windows-x86_64.zip");
    let dir = tempfile::tempdir().unwrap();
    let fetched = updater.download(&found, dir.path()).unwrap();
    assert_eq!(listing(dir.path()), [zerohead_update::NEW_FILE]);
    assert_eq!(
        std::fs::read(&fetched.program).unwrap(),
        program_saying("0.2.0")
    );
}
