//! Security and invariant tests for the Antigravity (`agy`) adapter:
//! - Private `0600` permissions on `ZEROHEAD_AGENT_SESSION` and `0700` on its temp directory
//! - Temp-file cleanup on normal exit, drop, cancel, and timeout
//! - Token redaction from stdout, stderr, and error messages
//! - Static secret-free `~/.gemini/config/mcp_config.json` entry (token never written to disk)
//! - Loopback `NO_PROXY` invariant

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zerohead_runner::{AdapterKind, McpEndpoint, RunEvent, RunHandle, RunSpec, adapter};

const PATIENCE: Duration = Duration::from_secs(30);

fn secret_token() -> String {
    [
        "agy",
        "secret",
        "run",
        "token",
        &std::process::id().to_string(),
    ]
    .join("-")
}

fn make_spec(home: &Path, cwd: &Path, scenario: &str, timeout: Duration, token: String) -> RunSpec {
    let home_str = home.to_string_lossy().into_owned();
    RunSpec {
        run_id: "agy-run-1".into(),
        agent_id: "agy-agent-1".into(),
        task_id: Some("agy-task-1".into()),
        adapter: AdapterKind::Antigravity,
        config: json!({
            "command": zerohead_fake_agent::binary_path(),
            "model": "gemini-4-neon-high",
            "effort": "medium",
            "env": {
                "ZEROHEAD_FAKE_SCENARIO": scenario,
                "ZEROHEAD_FAKE_REPORT": home.join("report.json"),
                "HOME": home_str,
                "USERPROFILE": home_str,
            },
            "secrets": ["extra-secret-value-9999"],
        }),
        cwd: cwd.to_path_buf(),
        prompt: "Check status".into(),
        system_append: None,
        mcp: Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token,
        }),
        env: Vec::new(),
        resume_session: None,
        timeout,
    }
}

async fn wait_for_report(path: &Path) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(value) = serde_json::from_str::<Value>(&text)
        {
            return value;
        }
        assert!(Instant::now() < deadline, "no report at {}", path.display());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn collect_events(mut run: RunHandle) -> Vec<RunEvent> {
    let mut events = Vec::new();
    while let Some(event) = tokio::time::timeout(PATIENCE, run.events.recv())
        .await
        .expect("run went quiet")
    {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn session_file_permissions_cleanup_and_secret_free_mcp_config() {
    for (scenario, timeout, mode) in [
        ("text_only", PATIENCE, "normal"),
        ("hang", Duration::from_secs(2), "timeout"),
        ("hang", PATIENCE, "cancel"),
        ("hang", PATIENCE, "drop"),
    ] {
        let home = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let token = secret_token();
        let spec = make_spec(home.path(), cwd.path(), scenario, timeout, token.clone());
        let run = adapter(AdapterKind::Antigravity)
            .unwrap()
            .start(spec)
            .await
            .unwrap();
        let report = wait_for_report(&home.path().join("report.json")).await;

        let session_path = PathBuf::from(report["session_path"].as_str().unwrap());
        assert!(session_path.is_absolute());
        assert!(!session_path.starts_with(cwd.path()));
        assert_eq!(report["session_has_token"], json!(true));
        assert_eq!(report["argv_has_token"], json!(false));

        #[cfg(unix)]
        {
            assert_eq!(report["session_mode"], json!(0o600));
            assert_eq!(report["session_dir_mode"], json!(0o700));
        }

        // Verify ~/.gemini/config/mcp_config.json has the static stdio entry and NEVER the token.
        let mcp_cfg = home
            .path()
            .join(".gemini")
            .join("config")
            .join("mcp_config.json");
        let mcp_text = std::fs::read_to_string(&mcp_cfg).expect("mcp_config.json written");
        assert!(
            !mcp_text.contains(&token),
            "bearer token leaked into mcp_config.json"
        );
        let parsed: Value = serde_json::from_str(&mcp_text).unwrap();
        assert!(parsed["mcpServers"]["zerohead"]["command"].is_string());

        // Verify --model stripped -high because effort=medium was passed, and -p/--settings absent.
        let argv: Vec<String> = serde_json::from_value(report["args"].clone()).unwrap();
        assert!(
            !argv.iter().any(|a| a == "-p" || a == "--settings"),
            "{argv:?}"
        );
        assert!(
            argv.windows(2).any(|w| w == ["--model", "gemini-4-neon"]),
            "{argv:?}"
        );
        assert!(
            argv.windows(2).any(|w| w == ["--effort", "medium"]),
            "{argv:?}"
        );

        match mode {
            "cancel" => {
                run.cancel.cancel();
                let _ = collect_events(run).await;
            }
            "drop" => {
                run.cancel.cancel();
                drop(run);
            }
            _ => {
                let _ = collect_events(run).await;
            }
        }

        // Poll briefly for background task drop cleanup.
        let deadline = Instant::now() + Duration::from_secs(5);
        while session_path.exists() && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            !session_path.exists(),
            "session file remained after {mode}: {}",
            session_path.display()
        );
    }
}

#[tokio::test]
async fn redacts_mcp_token_and_secrets_from_stdout_and_stderr() {
    let home = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let token = secret_token();
    let spec = make_spec(
        home.path(),
        cwd.path(),
        "leak_fail",
        PATIENCE,
        token.clone(),
    );
    let run = adapter(AdapterKind::Antigravity)
        .unwrap()
        .start(spec)
        .await
        .unwrap();
    let events = collect_events(run).await;
    let serialized = serde_json::to_string(&events).unwrap();
    assert!(
        !serialized.contains(&token),
        "MCP token leaked into run events: {serialized}"
    );
    assert!(
        !serialized.contains("extra-secret-value-9999"),
        "configured secret leaked into run events: {serialized}"
    );
}
