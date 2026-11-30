//! Test support: finds the `zerohead-fake-agent` binary for tests in other crates.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Path of the built `zerohead-fake-agent` binary.
///
/// Cargo only tells a package's own tests where its binaries are, so other crates ask cargo to
/// build this one and read the path from cargo's own output. The first call may compile; later
/// calls in the same process are free.
pub fn binary_path() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(build).clone()
}

fn build() -> PathBuf {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["build", "--quiet", "--package", "zerohead-fake-agent"])
        .args(["--bin", "zerohead-fake-agent"])
        .arg("--message-format=json")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stderr(Stdio::inherit())
        .output()
        .expect("run cargo to build zerohead-fake-agent");
    assert!(
        output.status.success(),
        "building zerohead-fake-agent failed"
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|message| message["target"]["name"] == "zerohead-fake-agent")
        .find_map(|message| message["executable"].as_str().map(PathBuf::from))
        .expect("cargo reported no executable for zerohead-fake-agent")
}
