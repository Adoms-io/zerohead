//! `zerohead update` and `zerohead status` as the real program runs them, in a temporary data
//! folder. No server, no network: a source build refuses before it asks for anything, and
//! `--mode` and `status` only read and write `update_state`.
use std::process::{Command, Output};

fn zerohead(home: &std::path::Path, args: &[&str]) -> Output {
    // A free port that nothing answers on, so `status` never meets a real server (4747 is the
    // owner's own).
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
        .to_string();
    Command::new(env!("CARGO_BIN_EXE_zerohead"))
        .args(["--home"])
        .arg(home)
        .args(["--port", &port])
        .args(args)
        // Never the owner's service, and never a real download address.
        .env("ZEROHEAD_SERVICE_NAME", "zerohead-clitest")
        .env("ZEROHEAD_SERVICE_RUNTIME", "1")
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(not(feature = "updater"))]
#[test]
fn a_build_from_source_refuses_every_form_and_changes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    for args in [
        &["update"][..],
        &["update", "--check"][..],
        &["update", "--mode", "off"][..],
    ] {
        let output = zerohead(&data, args);
        assert!(!output.status.success(), "{args:?}");
        assert!(
            text(&output.stderr).contains(
                "This zerohead was built from source. Update it with git pull and cargo build."
            ),
            "{args:?}: {}",
            text(&output.stderr)
        );
    }
    assert!(!data.exists(), "no data folder, no database");
}

#[cfg(not(feature = "updater"))]
#[test]
fn status_says_a_source_build_does_not_update_itself() {
    let home = tempfile::tempdir().unwrap();
    let output = zerohead(home.path(), &["status"]);
    assert!(output.status.success());
    assert!(
        text(&output.stdout)
            .contains("Updates: this zerohead was built from source and does not update itself."),
        "{}",
        text(&output.stdout)
    );
}

#[cfg(feature = "updater")]
#[test]
fn mode_is_kept_and_status_says_it() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path();
    let status = |expect: &str| {
        let output = zerohead(data, &["status"]);
        assert!(output.status.success());
        assert!(
            text(&output.stdout).contains(expect),
            "{}",
            text(&output.stdout)
        );
    };
    status("Updates: automatic.");
    let output = zerohead(data, &["update", "--mode", "off"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("Updates: off."));
    status("Updates: off.");
    zerohead(data, &["update", "--mode", "auto"]);
    status("Updates: automatic.");
    let output = zerohead(data, &["update", "--mode", "weekly"]);
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("off, notify or auto"));
}

/// `instance.sqlite` as an older zerohead left it: the first six migrations, schema 6, in the
/// default rollback-journal mode (so looking at it must leave no file beside it either).
fn database_at_schema_6(data: &std::path::Path) -> std::path::PathBuf {
    std::fs::create_dir_all(data).unwrap();
    let path = data.join("instance.sqlite");
    let conn = rusqlite::Connection::open(&path).unwrap();
    for migration in [
        include_str!("../../store/migrations/instance/0001_init.sql"),
        include_str!("../../store/migrations/instance/0002_push_and_usage.sql"),
        include_str!("../../store/migrations/instance/0003_connect.sql"),
        include_str!("../../store/migrations/instance/0004_connect_device_link.sql"),
        include_str!("../../store/migrations/instance/0005_harnesses.sql"),
        include_str!("../../store/migrations/instance/0006_harness_paths.sql"),
    ] {
        conn.execute_batch(migration).unwrap();
    }
    conn.pragma_update(None, "user_version", 6).unwrap();
    drop(conn);
    path
}

fn user_version(path: &std::path::Path) -> u32 {
    rusqlite::Connection::open(path)
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

fn files_under_without_sqlite_side_files(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|name| !name.ends_with("-shm") && !name.ends_with("-wal"))
        .cloned()
        .collect()
}

fn files_under(dir: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in std::fs::read_dir(next).unwrap() {
            let path = entry.unwrap().path();
            found.push(path.strip_prefix(dir).unwrap().display().to_string());
            if path.is_dir() {
                pending.push(path);
            }
        }
    }
    found.sort();
    found
}

/// The commands that only look: they must never migrate, make or write anything in a data
/// folder, whichever program is run on it (a contributor's build on the owner's real one).
#[test]
fn commands_that_only_look_leave_an_older_database_exactly_as_it_was() {
    for args in [
        &["status"][..],
        &["connect", "status"][..],
        &["harness", "status"][..],
    ] {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        let path = database_at_schema_6(&data);
        let before_bytes = std::fs::read(&path).unwrap();
        let before_files = files_under(&data);
        let output = zerohead(&data, args);
        assert_eq!(user_version(&path), 6, "{args:?}: still schema 6");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before_bytes,
            "{args:?}: the database file is the same bytes"
        );
        assert_eq!(files_under(&data), before_files, "{args:?}: nothing made");
        // It says so plainly instead of reading a database it does not know.
        let said = text(&output.stdout) + &text(&output.stderr);
        if args[0] == "status" {
            assert!(output.status.success(), "{args:?}: {said}");
        }
        assert!(
            said.contains("schema 6") && said.contains("older"),
            "{args:?}: {said}"
        );
    }
}

#[test]
fn status_says_plainly_when_the_database_is_from_a_newer_zerohead() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let path = database_at_schema_6(&data);
    rusqlite::Connection::open(&path)
        .unwrap()
        .pragma_update(None, "user_version", 99)
        .unwrap();
    let output = zerohead(&data, &["status"]);
    assert!(output.status.success());
    assert!(
        text(&output.stdout).contains("newer") && text(&output.stdout).contains("schema 99"),
        "{}",
        text(&output.stdout)
    );
    assert_eq!(user_version(&path), 99);
}

#[test]
fn harness_status_makes_nothing_in_a_data_folder_that_does_not_exist() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path().join("data");
    let output = zerohead(&data, &["harness", "status"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(!data.exists(), "no data folder, no database");
}

#[test]
fn status_reads_a_current_database_and_changes_nothing() {
    let home = tempfile::tempdir().unwrap();
    let data = home.path();
    // A real server's database, made the way a server makes it, then left alone.
    zerohead_store::Store::open(data).unwrap();
    let before = files_under(data);
    let bytes = std::fs::read(data.join("instance.sqlite")).unwrap();
    let output = zerohead(data, &["status"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("Companies: 0"));
    // Reading a database in WAL mode may leave SQLite's own empty `-shm` and `-wal` beside it
    // (a running server keeps them anyway); the database file and everything else stay as they were.
    assert_eq!(
        files_under_without_sqlite_side_files(&files_under(data)),
        files_under_without_sqlite_side_files(&before)
    );
    assert_eq!(std::fs::read(data.join("instance.sqlite")).unwrap(), bytes);
}
