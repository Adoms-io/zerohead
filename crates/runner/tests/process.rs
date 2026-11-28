//! Runs the real `claude_code` adapter against `zerohead-fake-agent`: output parsing, exit
//! codes, and killing the whole process tree on cancel and on timeout.

use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;
use zerohead_runner::{
    AdapterKind, RunEvent, RunHandle, RunOutcome, RunSpec, RunnerError, adapter,
};

/// No test should ever wait longer than this for anything.
const PATIENCE: Duration = Duration::from_secs(30);

fn spec(scenario: &str, timeout: Duration) -> RunSpec {
    RunSpec {
        run_id: "run-1".into(),
        adapter: AdapterKind::ClaudeCode,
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
    let adapter = adapter(AdapterKind::ClaudeCode).unwrap();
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

#[tokio::test]
async fn a_successful_run_streams_parsed_events_and_ends_with_finished() {
    let events = all_events(start(spec("text_only", PATIENCE)).await).await;
    assert!(
        matches!(events[0], RunEvent::Started { pid } if pid > 0),
        "{events:?}"
    );
    assert_eq!(
        events[1..],
        [
            RunEvent::Session {
                id: "fake-session".into()
            },
            RunEvent::Text {
                text: "Hello from the fake agent.".into()
            },
            RunEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
                cost_e7: Some(123_000)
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
async fn a_non_zero_exit_is_a_failed_run_with_stderr_in_the_error() {
    let events = all_events(start(spec("fail", PATIENCE)).await).await;
    let stderr = RunEvent::Stderr {
        line: "zerohead-fake-agent: failing on purpose".into(),
    };
    assert!(events.contains(&stderr), "{events:?}");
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
async fn cancel_kills_the_whole_process_tree() {
    let mut run = start(spec("hang", PATIENCE)).await;
    let port = leaf_port(&mut run).await;
    assert!(
        leaf_is_alive(port),
        "the leaf should be running before the cancel"
    );

    run.cancel.cancel();
    let events = all_events(run).await;
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Cancelled,
            exit_code: None,
            result_text: None,
            error: Some("cancelled".into()),
        }
    );
    assert_leaf_dies(port).await;
}

#[tokio::test]
async fn a_run_past_its_timeout_is_killed_with_its_tree() {
    let started = Instant::now();
    let mut run = start(spec("hang", Duration::from_secs(2))).await;
    let port = leaf_port(&mut run).await;

    let events = all_events(run).await;
    assert!(started.elapsed() >= Duration::from_secs(2));
    let RunEvent::Finished { outcome, error, .. } = events.last().unwrap() else {
        panic!("the stream must end with Finished: {events:?}");
    };
    assert_eq!(*outcome, RunOutcome::TimedOut);
    assert_eq!(error.as_deref(), Some("timed out after 2 s"));
    assert_leaf_dies(port).await;
}

#[tokio::test]
async fn dropping_the_run_kills_the_process_tree() {
    let mut run = start(spec("hang", PATIENCE)).await;
    let port = leaf_port(&mut run).await;
    drop(run);
    assert_leaf_dies(port).await;
}

#[tokio::test]
async fn a_missing_command_is_a_clear_error() {
    let mut spec = spec("text_only", PATIENCE);
    spec.config = json!({"command": PathBuf::from("no-such-dir").join("no-such-agent")});
    let adapter = adapter(AdapterKind::ClaudeCode).unwrap();
    let Err(error) = adapter.start(spec).await else {
        panic!("starting a missing command must fail");
    };
    assert!(matches!(error, RunnerError::Spawn { .. }), "{error}");
    assert!(error.to_string().contains("no-such-agent"), "{error}");
}
