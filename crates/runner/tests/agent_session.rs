//! The zerohead CLI inside a run: every adapter that starts a program and has a tool endpoint
//! gives it `ZEROHEAD_AGENT_SESSION` (a private file with the endpoint and the token) and
//! `ZEROHEAD_BIN` (the zerohead program). The token is in neither variable nor any argument, the
//! file is private and outside the working folder, and it is gone however the run ends.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use zerohead_runner::{AdapterKind, McpEndpoint, RunEvent, RunHandle, RunSpec, adapter};

const PATIENCE: Duration = Duration::from_secs(30);

const KINDS: [AdapterKind; 7] = [
    AdapterKind::ClaudeCode,
    AdapterKind::Codex,
    AdapterKind::Opencode,
    AdapterKind::Pi,
    AdapterKind::Cursor,
    AdapterKind::Antigravity,
    AdapterKind::Process,
];

/// Made up when the test runs, so no line of this file looks like a token.
fn token() -> String {
    [
        "made",
        "up",
        "run",
        "token",
        &std::process::id().to_string(),
    ]
    .join("-")
}

struct Place {
    home: tempfile::TempDir,
    project: tempfile::TempDir,
}

impl Place {
    fn spec(&self, kind: AdapterKind, scenario: &str, timeout: Duration) -> RunSpec {
        let home = self.home.path().to_string_lossy().into_owned();
        RunSpec {
            run_id: "run-1".into(),
            agent_id: "agent-1".into(),
            task_id: None,
            adapter: kind,
            config: json!({
                "command": zerohead_fake_agent::binary_path(),
                // Cursor's settings go to this home folder, never the real one.
                "env": {
                    "ZEROHEAD_FAKE_SCENARIO": scenario,
                    "ZEROHEAD_FAKE_REPORT": self.home.path().join("report.json"),
                    "HOME": home,
                    "USERPROFILE": home,
                },
            }),
            cwd: self.project.path().to_path_buf(),
            prompt: "Say hello".into(),
            system_append: None,
            mcp: Some(McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                token: token(),
            }),
            env: Vec::new(),
            resume_session: None,
            timeout,
        }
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

async fn finish(mut run: RunHandle) -> Vec<RunEvent> {
    let mut events = Vec::new();
    while let Some(event) = tokio::time::timeout(PATIENCE, run.events.recv())
        .await
        .expect("the run went quiet")
    {
        events.push(event);
    }
    events
}

#[tokio::test]
async fn every_adapter_gives_the_run_a_private_session_file_and_removes_it_however_it_ends() {
    let endings = [
        ("text_only", PATIENCE, "success"),
        ("fail", PATIENCE, "failure"),
        ("hang", Duration::from_secs(2), "timeout"),
        ("hang", PATIENCE, "cancel"),
    ];
    for kind in KINDS {
        for (scenario, timeout, ending) in endings {
            let place = Place {
                home: tempfile::tempdir().unwrap(),
                project: tempfile::tempdir().unwrap(),
            };
            let spec = place.spec(kind, scenario, timeout);
            let run = adapter(kind).unwrap().start(spec).await.unwrap();
            let info = wait_for_report(&place.home.path().join("report.json")).await;
            let what = format!("{kind:?} {ending}: {info}");

            let session = PathBuf::from(info["session_path"].as_str().expect(&what));
            assert!(session.is_absolute(), "{what}");
            assert_eq!(info["session_has_token"], json!(true), "{what}");
            assert!(
                !session.starts_with(place.project.path()),
                "the session file is outside the working folder: {what}"
            );
            #[cfg(unix)]
            {
                assert_eq!(info["session_mode"], json!(0o600), "{what}");
                assert_eq!(info["session_dir_mode"], json!(0o700), "{what}");
            }
            let bin = info["bin"].as_str().expect(&what);
            assert!(Path::new(bin).is_absolute(), "{what}");
            assert_eq!(info["argv_has_token"], json!(false), "{what}");
            // Neither new variable holds the token. Claude Code and a program get it from a file
            // only; the others already took it from a variable of their own.
            let env_with_token: Vec<String> =
                serde_json::from_value(info["env_with_token"].clone()).unwrap();
            for name in ["ZEROHEAD_AGENT_SESSION", "ZEROHEAD_BIN"] {
                assert!(!env_with_token.iter().any(|n| n == name), "{what}");
            }
            if matches!(
                kind,
                AdapterKind::ClaudeCode | AdapterKind::Antigravity | AdapterKind::Process
            ) {
                assert!(env_with_token.is_empty(), "{what}");
            }

            // Nothing about the CLI goes into Cursor's settings (or any `.cursor`).
            let cursor = place.home.path().join(".cursor").join("mcp.json");
            if let Ok(text) = std::fs::read_to_string(&cursor) {
                for needle in ["ZEROHEAD_AGENT_SESSION", "ZEROHEAD_BIN", "session.json"] {
                    assert!(!text.contains(needle), "{what}: {text}");
                }
            }
            if ending == "cancel" {
                run.cancel.cancel();
            }
            let events = finish(run).await;
            assert!(
                matches!(events.last(), Some(RunEvent::Finished { .. })),
                "{what} {events:?}"
            );
            assert!(!session.exists(), "the session file remains: {what}");
            assert!(
                !session.parent().unwrap().exists(),
                "the session folder remains: {what}"
            );
        }
    }
}

#[tokio::test]
async fn a_run_with_no_tool_endpoint_gets_no_session() {
    let place = Place {
        home: tempfile::tempdir().unwrap(),
        project: tempfile::tempdir().unwrap(),
    };
    let mut spec = place.spec(AdapterKind::ClaudeCode, "text_only", PATIENCE);
    spec.mcp = None;
    let run = adapter(AdapterKind::ClaudeCode)
        .unwrap()
        .start(spec)
        .await
        .unwrap();
    let info = wait_for_report(&place.home.path().join("report.json")).await;
    finish(run).await;
    assert_eq!(info["session_path"], Value::Null, "{info}");
    assert_eq!(info["bin"], Value::Null, "{info}");
}

#[tokio::test]
async fn the_engine_can_name_the_program() {
    let place = Place {
        home: tempfile::tempdir().unwrap(),
        project: tempfile::tempdir().unwrap(),
    };
    let mut spec = place.spec(AdapterKind::Codex, "text_only", PATIENCE);
    let named = place.home.path().join("zerohead-named");
    spec.env
        .push(("ZEROHEAD_BIN".into(), named.to_string_lossy().into_owned()));
    spec.config["env"]["ZEROHEAD_BIN"] = json!("an agent setting never wins");
    let run = adapter(AdapterKind::Codex)
        .unwrap()
        .start(spec)
        .await
        .unwrap();
    let info = wait_for_report(&place.home.path().join("report.json")).await;
    finish(run).await;
    assert_eq!(info["bin"], json!(named.to_string_lossy()), "{info}");
}
