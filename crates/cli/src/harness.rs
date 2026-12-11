//! `zerohead harness`: list, install, connect and disconnect the agent tools (the vendors'
//! command-line agents).
//!
//! These work on the data directory directly, not through a running server, so they work with no
//! server running and say the same as the app: a running server reads the same record on every
//! wake-up. Nothing here starts an agent run.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, bail};
use zerohead_core::{AdapterKind, HarnessInfo, SignIn};
use zerohead_server::harness::{HarnessOptions, Harnesses, state_words};
use zerohead_store::Store;

/// `claude_code`, `claude-code` and `claude` all mean Claude Code.
pub fn parse_name(name: &str) -> Result<AdapterKind, String> {
    match name.to_ascii_lowercase().replace('-', "_").as_str() {
        "claude_code" | "claude" => Ok(AdapterKind::ClaudeCode),
        "codex" => Ok(AdapterKind::Codex),
        "cursor" | "cursor_agent" => Ok(AdapterKind::Cursor),
        "opencode" => Ok(AdapterKind::Opencode),
        "pi" => Ok(AdapterKind::Pi),
        "antigravity" | "agy" => Ok(AdapterKind::Antigravity),
        other => Err(format!(
            "`{other}` is not an agent tool. They are claude_code, codex, cursor, opencode, pi and antigravity."
        )),
    }
}

fn harnesses(home: &Path) -> Result<Harnesses> {
    Ok(Harnesses::new(
        Arc::new(Store::open(home)?),
        HarnessOptions::default(),
    ))
}

/// For `status`, which only looks: nothing is migrated, made or written in the data folder.
fn harnesses_to_look_at(home: &Path) -> Result<Harnesses> {
    Ok(Harnesses::new(
        Arc::new(Store::open_read_only(home)?),
        HarnessOptions::default(),
    ))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Runtime::new()?)
}

fn fail<T>(error: zerohead_core::RpcError) -> Result<T> {
    bail!("{}", error.message)
}

pub fn status(home: &Path, only: Option<AdapterKind>) -> Result<()> {
    let tools = harnesses_to_look_at(home)?;
    let rows = match only {
        Some(kind) => vec![tools.info(kind).or_else(fail)?],
        None => tools.list().or_else(fail)?,
    };
    for info in &rows {
        show(info);
    }
    if rows
        .iter()
        .any(|info| info.state == zerohead_core::HarnessState::NotConnected)
    {
        println!(
            "\nOnly connected tools run agents. `zerohead harness connect <name>` connects one."
        );
    }
    Ok(())
}

fn show(info: &HarnessInfo) {
    println!("{:<12} {}", info.label, state_words(info));
    if let Some(path) = &info.path {
        println!("  where:   {path}");
    }
    if let Some(version) = &info.version {
        println!("  version: {version}");
    }
    if let Some(check) = &info.check {
        let sign_in = match check.sign_in {
            SignIn::SignedIn => "signed in",
            SignIn::NotSignedIn => "not signed in; open it once and sign in",
            SignIn::Unknown => "not known (it cannot say without a run)",
        };
        println!("  sign-in: {sign_in}");
        if let Some(problem) = &check.problem {
            println!("  problem: {problem}");
        }
    }
    if let Some(file) = &info.settings_file {
        println!("  settings: zerohead's entry is in {file}");
    }
}

pub fn connect(home: &Path, kind: AdapterKind, path: Option<&str>) -> Result<()> {
    let tools = harnesses(home)?;
    let info = runtime()?
        .block_on(tools.connect(kind, path))
        .or_else(fail)?;
    show(&info);
    println!("\n{} is connected. Agents that use it can run.", info.label);
    Ok(())
}

pub fn disconnect(home: &Path, kind: AdapterKind) -> Result<()> {
    let tools = harnesses(home)?;
    let (info, notice) = tools.disconnect(kind).or_else(fail)?;
    match notice {
        Some(notice) => println!("{notice}"),
        None => println!(
            "{} is disconnected. Agents that use it start no new run until you connect it again.",
            info.label
        ),
    }
    Ok(())
}

/// Whether a server that answers at `address` holds new runs and installs for an update (the
/// phase `waiting` or `restarting`, `plan/10` §5). The server refuses `harness.install` then; this
/// command, which does not go through it, says the same. A phase left behind by a server that is
/// not running holds nothing, so a server must answer.
pub fn held_for_update(home: &Path, address: std::net::SocketAddr) -> bool {
    use zerohead_core::UpdatePhase;
    let held = Store::open_read_only(home)
        .and_then(|store| store.update_state())
        .is_ok_and(|state| {
            matches!(
                state.phase,
                UpdatePhase::Waiting { .. } | UpdatePhase::Restarting { .. }
            )
        });
    held && super::health(address).is_some()
}

pub fn install(home: &Path, address: std::net::SocketAddr, kind: AdapterKind) -> Result<()> {
    let tools = harnesses_to_look_at(home).or_else(|_| harnesses(home))?;
    let info = tools.info(kind).or_else(fail)?;
    if held_for_update(home, address) {
        // The server's own words (`crates/server/src/harness.rs`).
        bail!(
            "zerohead is updating; install {} when it is done.",
            info.label
        );
    }
    let tools = harnesses(home)?;
    println!(
        "Installing {} with the vendor's own installer ({}).",
        info.label, info.install.vendor_url
    );
    runtime()?
        .block_on(tools.install_now(kind, |line| println!("{line}")))
        .or_else(fail)?;
    println!(
        "\nDone. `zerohead harness connect {}` connects it.",
        zerohead_core::enum_str(&kind)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_counts_only_while_a_server_answers() {
        use zerohead_core::UpdatePhase;
        let home = tempfile::tempdir().unwrap();
        let store = Store::open(home.path()).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let answer = std::thread::spawn(move || {
            use std::io::{Read, Write};
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                let mut buffer = [0; 1024];
                let _ = stream.read(&mut buffer);
                let body = r#"{"ok":true,"version":"0.1.4"}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let phase = |phase: UpdatePhase| store.set_update_phase(&phase).unwrap();
        let version = || "0.2.0".to_owned();
        assert!(!held_for_update(home.path(), address), "idle holds nothing");
        phase(UpdatePhase::Waiting { version: version() });
        assert!(held_for_update(home.path(), address));
        phase(UpdatePhase::Restarting { version: version() });
        assert!(held_for_update(home.path(), address));
        phase(UpdatePhase::Trial { version: version() });
        assert!(
            !held_for_update(home.path(), address),
            "a trial holds runs, not installs"
        );
        answer.join().unwrap();
        // Nothing answers any more: a phase left behind holds nothing.
        phase(UpdatePhase::Waiting { version: version() });
        assert!(!held_for_update(home.path(), address));
        // No database at all.
        let empty = tempfile::tempdir().unwrap();
        assert!(!held_for_update(empty.path(), address));
    }

    #[test]
    fn names_are_forgiving_and_only_harnesses_are_names() {
        assert_eq!(parse_name("claude"), Ok(AdapterKind::ClaudeCode));
        assert_eq!(parse_name("Claude-Code"), Ok(AdapterKind::ClaudeCode));
        assert_eq!(parse_name("cursor-agent"), Ok(AdapterKind::Cursor));
        for kind in ["codex", "opencode", "pi"] {
            assert!(parse_name(kind).is_ok());
        }
        for bad in ["http", "process", "gemini", ""] {
            assert!(parse_name(bad).is_err(), "{bad}");
        }
    }
}
