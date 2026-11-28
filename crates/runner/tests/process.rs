//! Runs the real `claude_code` and `codex` adapters against `zerohead-fake-agent`: output
//! parsing, exit codes, stdin, and killing the whole process tree on cancel and on timeout.

use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;
use zerohead_runner::{
    AdapterKind, McpEndpoint, RunEvent, RunHandle, RunOutcome, RunSpec, RunnerError, adapter,
};

/// No test should ever wait longer than this for anything.
const PATIENCE: Duration = Duration::from_secs(30);

const ADAPTERS: [AdapterKind; 2] = [AdapterKind::ClaudeCode, AdapterKind::Codex];

/// A token that must never show up in an event or an error string.
const SENTINEL: &str = "sekret-token-should-not-leak";

fn spec(kind: AdapterKind, scenario: &str, timeout: Duration) -> RunSpec {
    RunSpec {
        run_id: "run-1".into(),
        adapter: kind,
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
    let adapter = adapter(spec.adapter).expect("a supported adapter");
    adapter.start(spec).await.unwrap()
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

/// Reads events up to the fake agent's "leaf port N" line and returns the port.
async fn leaf_port(run: &mut RunHandle) -> u16 {
    loop {
        match next(run)
            .await
            .expect("the run ended before reporting its leaf")
        {
            RunEvent::Text { text } => {
                let port = text.strip_prefix("leaf port ").expect("a leaf port line");
                return port.parse().unwrap();
            }
            RunEvent::Finished { .. } => panic!("the run finished before reporting its leaf"),
            _ => {}
        }
    }
}

fn leaf_is_alive(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

/// The leaf dies a moment after the kill is sent, so give it a little time.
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

fn session() -> RunEvent {
    RunEvent::Session {
        id: "fake-session".into(),
    }
}

fn text(text: &str) -> RunEvent {
    RunEvent::Text { text: text.into() }
}

fn finished(
    outcome: RunOutcome,
    exit_code: Option<i32>,
    result: Option<&str>,
    error: Option<&str>,
) -> RunEvent {
    RunEvent::Finished {
        outcome,
        exit_code,
        result_text: result.map(str::to_owned),
        error: error.map(str::to_owned),
    }
}

#[tokio::test]
async fn a_successful_run_streams_parsed_events_and_ends_with_finished() {
    for kind in ADAPTERS {
        let events = all_events(start(spec(kind, "text_only", PATIENCE)).await).await;
        assert!(
            matches!(events[0], RunEvent::Started { pid } if pid > 0),
            "{kind:?} {events:?}"
        );
        let hello = "Hello from the fake agent.";
        let tail: Vec<RunEvent> = match kind {
            AdapterKind::ClaudeCode => vec![
                session(),
                text(hello),
                RunEvent::UsageWindow {
                    label: "five_hour".into(),
                    used_pct: 50.0,
                    resets_at: Some(1_700_000_000_000),
                },
                RunEvent::UsageWindow {
                    label: "seven_day".into(),
                    used_pct: 25.0,
                    resets_at: Some(1_700_003_600_000),
                },
                RunEvent::Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                    cost_e7: Some(123_000),
                },
                finished(RunOutcome::Succeeded, Some(0), Some(hello), None),
            ],
            AdapterKind::Codex => vec![
                session(),
                text(hello),
                RunEvent::Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                    cost_e7: None,
                },
                finished(RunOutcome::Succeeded, Some(0), Some(hello), None),
            ],
            other => panic!("unexpected adapter {other:?}"),
        };
        assert_eq!(events[1..], tail, "{kind:?}");
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, RunEvent::Stderr { .. })),
            "the stdin banner is not an error: {kind:?} {events:?}"
        );
    }
}

#[tokio::test]
async fn a_non_zero_exit_is_a_failed_run_with_stderr_in_the_error() {
    for kind in ADAPTERS {
        let events = all_events(start(spec(kind, "fail", PATIENCE)).await).await;
        let stderr = RunEvent::Stderr {
            line: "zerohead-fake-agent: failing on purpose".into(),
        };
        assert!(events.contains(&stderr), "{kind:?} {events:?}");
        let error = match kind {
            // Claude prints no error event, so the last stderr line is the failure.
            AdapterKind::ClaudeCode => {
                "exited with code 1: zerohead-fake-agent: failing on purpose"
            }
            // Codex's error event is the failure, ahead of the exit code.
            AdapterKind::Codex => "zerohead-fake-agent: failing on purpose",
            other => panic!("unexpected adapter {other:?}"),
        };
        assert_eq!(
            events.last().unwrap(),
            &finished(RunOutcome::Failed, Some(1), None, Some(error)),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn an_exit_before_the_agent_finishes_is_a_failure_only_for_codex() {
    let claude = all_events(start(spec(AdapterKind::ClaudeCode, "no_turn", PATIENCE)).await).await;
    assert_eq!(
        claude.last().unwrap(),
        &finished(RunOutcome::Succeeded, Some(0), None, None)
    );

    let codex = all_events(start(spec(AdapterKind::Codex, "no_turn", PATIENCE)).await).await;
    assert_eq!(
        codex.last().unwrap(),
        &finished(
            RunOutcome::Failed,
            Some(0),
            None,
            Some("the agent exited before it finished"),
        )
    );
}

#[tokio::test]
async fn cancel_kills_the_whole_process_tree() {
    for kind in ADAPTERS {
        let mut run = start(spec(kind, "hang", PATIENCE)).await;
        let port = leaf_port(&mut run).await;
        assert!(
            leaf_is_alive(port),
            "{kind:?}: the leaf should be running before the cancel"
        );

        run.cancel.cancel();
        let events = all_events(run).await;
        let RunEvent::Finished {
            outcome,
            exit_code,
            result_text,
            error,
        } = events.last().unwrap()
        else {
            panic!("{kind:?}: the stream must end with Finished: {events:?}");
        };
        assert_eq!(*outcome, RunOutcome::Cancelled, "{kind:?}");
        assert_eq!(*exit_code, None, "{kind:?}");
        assert_eq!(error.as_deref(), Some("cancelled"), "{kind:?}");
        // Codex remembers the leaf line as its last agent message. Claude only records
        // result_text from a result line, which a cancelled hang never prints.
        match kind {
            AdapterKind::ClaudeCode => assert!(result_text.is_none(), "{kind:?} {result_text:?}"),
            AdapterKind::Codex => assert!(
                result_text
                    .as_deref()
                    .is_some_and(|text| text.starts_with("leaf port ")),
                "{kind:?} {result_text:?}"
            ),
            other => panic!("unexpected adapter {other:?}"),
        }
        assert_leaf_dies(port).await;
    }
}

#[tokio::test]
async fn a_run_past_its_timeout_is_killed_with_its_tree() {
    for kind in ADAPTERS {
        let started = Instant::now();
        let mut run = start(spec(kind, "hang", Duration::from_secs(2))).await;
        let port = leaf_port(&mut run).await;

        let events = all_events(run).await;
        assert!(started.elapsed() >= Duration::from_secs(2), "{kind:?}");
        let RunEvent::Finished { outcome, error, .. } = events.last().unwrap() else {
            panic!("{kind:?}: the stream must end with Finished: {events:?}");
        };
        assert_eq!(*outcome, RunOutcome::TimedOut, "{kind:?}");
        assert_eq!(error.as_deref(), Some("timed out after 2 s"), "{kind:?}");
        assert_leaf_dies(port).await;
    }
}

#[tokio::test]
async fn dropping_the_run_kills_the_process_tree() {
    for kind in ADAPTERS {
        let mut run = start(spec(kind, "hang", PATIENCE)).await;
        let port = leaf_port(&mut run).await;
        drop(run);
        assert_leaf_dies(port).await;
    }
}

#[tokio::test]
async fn a_missing_command_is_a_clear_error() {
    for kind in ADAPTERS {
        let mut spec = spec(kind, "text_only", PATIENCE);
        spec.config = json!({"command": "no-such-dir/no-such-agent"});
        spec.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            token: SENTINEL.into(),
        });
        let adapter = adapter(kind).unwrap();
        let Err(error) = adapter.start(spec).await else {
            panic!("{kind:?}: starting a missing command must fail");
        };
        assert!(
            matches!(error, RunnerError::MissingCommand { .. }),
            "{kind:?} {error}"
        );
        let message = error.to_string();
        assert!(message.contains("no-such-agent"), "{kind:?} {message}");
        assert!(message.contains("command"), "{kind:?} {message}");
        assert!(!message.contains(SENTINEL), "{kind:?} {message}");
    }
}

#[tokio::test]
async fn the_prompt_is_read_from_stdin_and_stdin_is_closed() {
    let prompt = "prompt-via-stdin-9f3c\nsecond line";
    for kind in ADAPTERS {
        let mut spec = spec(kind, "text_only", PATIENCE);
        spec.prompt = prompt.into();
        spec.config["env"]["ZEROHEAD_FAKE_ECHO_PROMPT"] = json!("1");
        let events = all_events(start(spec).await).await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, RunEvent::Text { text } if text == prompt)),
            "{kind:?}: the reply is the prompt read from stdin: {events:?}"
        );
    }
}

#[tokio::test]
async fn a_secret_never_appears_in_events_or_errors() {
    for kind in ADAPTERS {
        let mut spec = spec(kind, "text_only", PATIENCE);
        spec.mcp = Some(McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            token: SENTINEL.into(),
        });
        let events = all_events(start(spec).await).await;
        let rendered = format!("{events:?}");
        assert!(!rendered.contains(SENTINEL), "{kind:?} {rendered}");
        assert!(
            matches!(
                events.last(),
                Some(RunEvent::Finished {
                    outcome: RunOutcome::Succeeded,
                    error: None,
                    ..
                })
            ),
            "{kind:?} {events:?}"
        );
    }
}
