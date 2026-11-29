//! Integration tests for the `process` adapter against `zerohead-fake-agent` in plain mode.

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
        run_id: "run-proc-1".into(),
        agent_id: "agent-1".into(),
        task_id: None,
        adapter: AdapterKind::Process,
        config: json!({
            "command": zerohead_fake_agent::binary_path(),
            "env": {"ZEROHEAD_FAKE_SCENARIO": scenario},
        }),
        cwd: PathBuf::from(env!("CARGO_MANIFEST_DIR")),
        prompt: "line one\nline two".into(),
        system_append: None,
        mcp: None,
        env: Vec::new(),
        resume_session: None,
        timeout,
    }
}

async fn start(spec: RunSpec) -> RunHandle {
    adapter(AdapterKind::Process)
        .expect("process adapter")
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
async fn stdin_carries_the_prompt_and_stdout_becomes_text_events() {
    let mut spec = spec("text_only", PATIENCE);
    spec.config["env"]["ZEROHEAD_FAKE_ECHO_PROMPT"] = json!("1");
    let events = all_events(start(spec).await).await;
    assert!(matches!(events[0], RunEvent::Started { pid } if pid > 0));
    assert_eq!(
        &events[1..],
        [
            RunEvent::Text {
                text: "line one".into()
            },
            RunEvent::Text {
                text: "line two".into()
            },
            RunEvent::Finished {
                outcome: RunOutcome::Succeeded,
                exit_code: Some(0),
                result_text: Some("line two".into()),
                error: None,
            },
        ]
    );
}

#[tokio::test]
async fn failing_exit_reports_stderr_in_finished_error() {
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
async fn timeout_kills_the_whole_process_tree() {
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
}

#[tokio::test]
async fn cancel_kills_the_whole_process_tree() {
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
async fn token_lives_only_in_private_file_never_in_args_or_events_and_is_removed() {
    let endings = [
        ("text_only", PATIENCE, "success"),
        ("fail", PATIENCE, "failure"),
        ("hang", Duration::from_secs(2), "timeout"),
        ("hang", PATIENCE, "cancel"),
    ];
    for (scenario, timeout, ending) in endings {
        let report = std::env::temp_dir().join(format!(
            "zerohead-proc-report-{}-{ending}",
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
        assert_eq!(info["token_in_file"], json!(true), "{ending}: {info}");
        // The token is not an environment value: only the path of its file is.
        assert_eq!(info["token_in_env"], json!(false), "{ending}: {info}");
        assert_eq!(info["run_id"], json!("run-proc-1"), "{ending}: {info}");
        assert_eq!(
            info["mcp_url"],
            json!("http://127.0.0.1:4747/mcp"),
            "{ending}: {info}"
        );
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
        let token_path = PathBuf::from(info["mcp_config_path"].as_str().unwrap());
        let dir = PathBuf::from(info["dir"].as_str().unwrap());
        if ending == "cancel" {
            run.cancel.cancel();
        }
        let events = all_events(run).await;
        let rendered = format!("{events:?}");
        assert!(!rendered.contains(SENTINEL), "{ending}: {rendered}");
        assert!(!token_path.exists(), "{ending}: token file remains");
        assert!(!dir.exists(), "{ending}: token dir remains");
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

async fn report_of(mut spec: RunSpec, name: &str) -> serde_json::Value {
    let report = std::env::temp_dir().join(format!(
        "zerohead-proc-report-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&report);
    spec.config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);
    let run = start(spec).await;
    let info = wait_for_report(&report).await;
    all_events(run).await;
    let _ = std::fs::remove_file(&report);
    info
}

#[tokio::test]
async fn the_program_gets_the_agent_id_and_the_task_id_when_there_is_one() {
    let mut with_task = spec("text_only", PATIENCE);
    with_task.agent_id = "agent-7".into();
    with_task.task_id = Some("task-42".into());
    let info = report_of(with_task, "with-task").await;
    assert_eq!(info["run_id"], json!("run-proc-1"), "{info}");
    assert_eq!(info["agent_id"], json!("agent-7"), "{info}");
    assert_eq!(info["task_id"], json!("task-42"), "{info}");

    // No task: the variable is absent, even if something upstream had set it.
    let mut without_task = spec("text_only", PATIENCE);
    without_task.agent_id = "agent-7".into();
    without_task.env = vec![("ZEROHEAD_TASK_ID".into(), "stale".into())];
    let info = report_of(without_task, "no-task").await;
    assert_eq!(info["agent_id"], json!("agent-7"), "{info}");
    assert_eq!(info["task_id"], json!(null), "{info}");
}

#[tokio::test]
async fn secrets_printed_by_the_process_are_redacted() {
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
        assert!(events.iter().any(|event| {
            matches!(event, RunEvent::Text { text } if text.contains("[redacted]"))
        }));
        assert!(events.iter().any(|event| {
            matches!(event, RunEvent::Stderr { line } if line.contains("[redacted]"))
        }));
    }
}

#[tokio::test]
async fn missing_command_returns_a_clear_error() {
    let mut spec = spec("text_only", PATIENCE);
    spec.config = json!({"command": "no-such-dir/no-such-script"});
    let err = adapter(AdapterKind::Process)
        .unwrap()
        .start(spec)
        .await
        .err()
        .expect("missing command must fail");
    assert!(matches!(err, RunnerError::MissingCommand { .. }), "{err}");
    assert!(err.to_string().contains("no-such-script"), "{err}");
}
