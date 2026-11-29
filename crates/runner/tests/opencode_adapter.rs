//! Integration tests for the `opencode` adapter against `zerohead-fake-agent`.

use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;
use zerohead_runner::{
    AdapterKind, McpEndpoint, RunEvent, RunHandle, RunOutcome, RunSpec, RunnerError, adapter,
};

const PATIENCE: Duration = Duration::from_secs(30);
const SENTINEL: &str = "sekret-token-should-not-leak";
const EXTRA: &str = "extra-secret-value-9f3c";

fn spec(scenario: &str, timeout: Duration) -> RunSpec {
    RunSpec {
        run_id: "run-opencode-1".into(),
        agent_id: "agent-1".into(),
        task_id: None,
        adapter: AdapterKind::Opencode,
        config: json!({
            "command": zerohead_fake_agent::binary_path(),
            "env": {"ZEROHEAD_FAKE_SCENARIO": scenario},
        }),
        cwd: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        prompt: "Say hello".into(),
        system_append: None,
        mcp: None,
        env: Vec::new(),
        resume_session: None,
        timeout,
    }
}

async fn start(spec: RunSpec) -> RunHandle {
    adapter(AdapterKind::Opencode)
        .expect("opencode adapter")
        .start(spec)
        .await
        .unwrap()
}

async fn next(run: &mut RunHandle) -> Option<RunEvent> {
    tokio::time::timeout(PATIENCE, run.events.recv())
        .await
        .expect("the run went quiet")
}

async fn all_events(mut run: RunHandle) -> Vec<RunEvent> {
    let mut events = Vec::new();
    while let Some(event) = next(&mut run).await {
        events.push(event);
    }
    events
}

async fn leaf_port(run: &mut RunHandle) -> u16 {
    loop {
        match next(run)
            .await
            .expect("the run ended before reporting its leaf")
        {
            RunEvent::Text { text } => {
                if let Some(port) = text.strip_prefix("leaf port ") {
                    return port.parse().unwrap();
                }
            }
            RunEvent::Finished { .. } => panic!("the run finished before reporting its leaf"),
            _ => {}
        }
    }
}

fn leaf_is_alive(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

async fn assert_leaf_dies(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while leaf_is_alive(port) {
        assert!(
            Instant::now() < deadline,
            "the leaf process survived the kill"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_for_report(path: &std::path::Path) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
            && !value.is_null()
        {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "the fake agent wrote no report at {}",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[cfg(target_os = "linux")]
fn process_cmdline(pid: u32) -> String {
    let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[tokio::test]
async fn successful_run_parses_events_and_finishes() {
    let events = all_events(start(spec("text_only", PATIENCE)).await).await;
    assert!(matches!(events[0], RunEvent::Started { pid } if pid > 0));
    assert_eq!(
        &events[1..],
        [
            RunEvent::Session {
                id: "fake-session".into(),
            },
            RunEvent::Text {
                text: "Hello from the fake agent.".into(),
            },
            RunEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
                cost_e7: Some(123_000),
            },
            RunEvent::Finished {
                outcome: RunOutcome::Succeeded,
                exit_code: Some(0),
                result_text: Some("Hello from the fake agent.".into()),
                error: None,
            },
        ]
    );
}

#[tokio::test]
async fn failing_exit_is_a_failed_run() {
    let events = all_events(start(spec("fail", PATIENCE)).await).await;
    assert!(events.contains(&RunEvent::Stderr {
        line: "zerohead-fake-agent: failing on purpose".into(),
    }));
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Failed,
            exit_code: Some(1),
            result_text: None,
            error: Some("exited with code 1: zerohead-fake-agent: failing on purpose".into()),
        }
    );
}

#[tokio::test]
async fn unknown_and_malformed_lines_survive_as_text_events() {
    let events = all_events(start(spec("opencode_unknown", PATIENCE)).await).await;
    assert!(events.iter().any(|event| {
        matches!(event, RunEvent::Text { text } if text.contains("future_v2_event"))
    }));
    assert!(events.iter().any(|event| {
        matches!(event, RunEvent::Text { text } if text == "not-json malformed {line")
    }));
    assert!(
        events.iter().any(|event| {
            matches!(event, RunEvent::Text { text } if text == "Recognized line.")
        })
    );
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Succeeded,
            exit_code: Some(0),
            result_text: Some("Recognized line.".into()),
            error: None,
        }
    );
}

#[tokio::test]
async fn an_error_event_fails_the_run_even_with_exit_code_zero() {
    let events = all_events(start(spec("opencode_zero_exit_error", PATIENCE)).await).await;
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Failed,
            exit_code: Some(0),
            result_text: Some("Started.".into()),
            error: Some("opencode reported an error despite exit 0".into()),
        }
    );
}

#[tokio::test]
async fn a_prompt_starting_with_a_dash_is_refused_before_anything_starts() {
    let mut refused = spec("text_only", PATIENCE);
    refused.prompt = "--model evil/model do it".into();
    let err = adapter(AdapterKind::Opencode)
        .unwrap()
        .start(refused)
        .await
        .err()
        .expect("a prompt that looks like an option must be refused");
    assert!(matches!(err, RunnerError::InvalidPrompt(_)), "{err}");
    assert!(err.to_string().contains("starts with `-`"), "{err}");
}

#[tokio::test]
async fn timeout_and_cancel_kill_the_whole_process_tree() {
    let started = Instant::now();
    let mut run = start(spec("hang", Duration::from_secs(2))).await;
    let port = leaf_port(&mut run).await;
    let events = all_events(run).await;
    assert!(started.elapsed() >= Duration::from_secs(2));
    assert!(matches!(
        events.last(),
        Some(RunEvent::Finished {
            outcome: RunOutcome::TimedOut,
            error: Some(error),
            ..
        }) if error == "timed out after 2 s"
    ));
    assert_leaf_dies(port).await;

    let mut run = start(spec("hang", PATIENCE)).await;
    let port = leaf_port(&mut run).await;
    assert!(leaf_is_alive(port));
    run.cancel.cancel();
    let events = all_events(run).await;
    assert!(matches!(
        events.last(),
        Some(RunEvent::Finished {
            outcome: RunOutcome::Cancelled,
            exit_code: None,
            error: Some(error),
            ..
        }) if error == "cancelled"
    ));
    assert_leaf_dies(port).await;
}

#[tokio::test]
async fn private_config_folder_is_created_without_literal_token_and_removed_after_run() {
    let endings = [
        ("text_only", PATIENCE, "success"),
        ("fail", PATIENCE, "failure"),
        ("hang", Duration::from_secs(2), "timeout"),
        ("hang", PATIENCE, "cancel"),
    ];
    for (scenario, timeout, ending) in endings {
        let report = std::env::temp_dir().join(format!(
            "zerohead-opencode-report-{}-{ending}",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&report);
        let mut spec = spec(scenario, timeout);
        spec.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:4747/mcp".into(),
            token: SENTINEL.into(),
        });
        spec.config["secrets"] = json!([EXTRA]);
        spec.config["env"]["ZEROHEAD_FAKE_EXTRA"] = json!(EXTRA);
        spec.config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);

        let mut run = start(spec).await;
        let info = wait_for_report(&report).await;
        let raw = std::fs::read_to_string(&report).unwrap();
        assert!(!raw.contains(SENTINEL), "{ending}: {raw}");
        assert_eq!(info["argv_has_token"], json!(false), "{ending}: {info}");
        assert_eq!(
            info["token_in_file"],
            json!(false),
            "{ending}: opencode.json must use env placeholder, not literal token: {info}"
        );
        assert_eq!(info["token_in_env"], json!(true), "{ending}: {info}");
        #[cfg(unix)]
        {
            assert_eq!(info["mode"], json!(0o600), "{ending}: {info}");
            assert_eq!(info["dir_mode"], json!(0o700), "{ending}: {info}");
        }

        let started = next(&mut run).await.expect("started");
        let RunEvent::Started { pid } = started else {
            panic!("{ending}: {started:?}");
        };
        if scenario == "hang" {
            #[cfg(target_os = "linux")]
            assert!(
                !process_cmdline(pid).contains(SENTINEL),
                "cmdline still contains the token"
            );
            #[cfg(not(target_os = "linux"))]
            let _ = pid;
        }

        let config_path = PathBuf::from(info["mcp_config_path"].as_str().unwrap());
        let dir = PathBuf::from(info["dir"].as_str().unwrap());
        if ending == "cancel" {
            run.cancel.cancel();
        }
        let events = all_events(run).await;
        let rendered = format!("{events:?}");
        assert!(!rendered.contains(SENTINEL), "{ending}: {rendered}");
        assert!(!config_path.exists(), "{ending}: opencode.json remains");
        assert!(!dir.exists(), "{ending}: config folder remains");
        if scenario == "hang"
            && let Some(port) = events.iter().find_map(|event| match event {
                RunEvent::Text { text } => text.strip_prefix("leaf port "),
                _ => None,
            })
        {
            assert_leaf_dies(port.parse().unwrap()).await;
        }
        let _ = std::fs::remove_file(&report);
    }
}

#[tokio::test]
async fn secrets_are_redacted_and_missing_command_is_clear() {
    for scenario in ["leak", "leak_fail"] {
        let mut spec = spec(scenario, PATIENCE);
        spec.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            token: SENTINEL.into(),
        });
        spec.config["secrets"] = json!([EXTRA]);
        spec.config["env"]["ZEROHEAD_FAKE_EXTRA"] = json!(EXTRA);
        let events = all_events(start(spec).await).await;
        let rendered = format!("{events:?}");
        assert!(!rendered.contains(SENTINEL), "{scenario}: {rendered}");
        assert!(!rendered.contains(EXTRA), "{scenario}: {rendered}");
    }

    let mut missing = spec("text_only", PATIENCE);
    missing.config = json!({"command": "no-such-dir/no-such-opencode"});
    let err = adapter(AdapterKind::Opencode)
        .unwrap()
        .start(missing)
        .await
        .err()
        .expect("missing command must fail");
    assert!(matches!(err, RunnerError::MissingCommand { .. }), "{err}");
}
