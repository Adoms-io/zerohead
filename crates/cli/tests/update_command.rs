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
