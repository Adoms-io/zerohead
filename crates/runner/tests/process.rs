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
        agent_id: "agent-1".into(),
        task_id: None,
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

const EXTRA: &str = "extra-secret-value-9f3c";

fn with_secret(kind: AdapterKind, scenario: &str, timeout: Duration) -> RunSpec {
    let mut spec = spec(kind, scenario, timeout);
    spec.mcp = Some(McpEndpoint {
        url: "http://127.0.0.1:9/mcp".into(),
        token: SENTINEL.into(),
    });
    spec.config["secrets"] = json!([EXTRA]);
    spec.config["env"]["ZEROHEAD_FAKE_EXTRA"] = json!(EXTRA);
    spec
}

fn assert_no_secret(events: &[RunEvent], kind: AdapterKind, scenario: &str) {
    let rendered = format!("{events:?}");
    assert!(
        !rendered.contains(SENTINEL),
        "{kind:?} {scenario}: {rendered}"
    );
    assert!(!rendered.contains(EXTRA), "{kind:?} {scenario}: {rendered}");
}

fn event_text_len(event: &RunEvent) -> usize {
    match event {
        RunEvent::Text { text } => text.len(),
        RunEvent::Stderr { line } => line.len(),
        RunEvent::ToolCall { name, summary } | RunEvent::ToolResult { name, summary, .. } => {
            name.len() + summary.len()
        }
        RunEvent::Finished {
            result_text, error, ..
        } => {
            result_text.as_ref().map(String::len).unwrap_or(0)
                + error.as_ref().map(String::len).unwrap_or(0)
        }
        RunEvent::Session { id } => id.len(),
        RunEvent::UsageWindow { label, .. } => label.len(),
        _ => 0,
    }
}

fn finished_count(events: &[RunEvent]) -> usize {
    events
        .iter()
        .filter(|event| matches!(event, RunEvent::Finished { .. }))
        .count()
}

#[tokio::test]
async fn secrets_printed_by_the_agent_are_redacted() {
    for kind in ADAPTERS {
        for scenario in ["leak", "leak_fail"] {
            let events = all_events(start(with_secret(kind, scenario, PATIENCE)).await).await;
            assert_no_secret(&events, kind, scenario);
            assert_eq!(finished_count(&events), 1, "{kind:?} {scenario}");
            assert!(
                events.iter().any(|event| {
                    matches!(event, RunEvent::Text { text } if text.contains("[redacted]"))
                }),
                "{kind:?} {scenario} stdout: {events:?}"
            );
            assert!(
                events.iter().any(|event| {
                    matches!(event, RunEvent::Stderr { line } if line.contains("[redacted]"))
                }),
                "{kind:?} {scenario} stderr: {events:?}"
            );
            assert!(
                events.iter().any(|event| {
                    matches!(event, RunEvent::ToolCall { summary, .. } if summary.contains("[redacted]"))
                }),
                "{kind:?} {scenario} tool call: {events:?}"
            );
            assert!(
                events.iter().any(|event| {
                    matches!(event, RunEvent::ToolResult { summary, .. } if summary.contains("[redacted]"))
                }),
                "{kind:?} {scenario} tool result: {events:?}"
            );
            let RunEvent::Finished {
                outcome,
                result_text,
                error,
                ..
            } = events.last().unwrap()
            else {
                panic!("{kind:?} {scenario}: {events:?}");
            };
            let result = result_text.as_deref().unwrap_or("");
            assert!(
                result.contains("[redacted]"),
                "{kind:?} {scenario} {result}"
            );
            if scenario == "leak" {
                assert_eq!(*outcome, RunOutcome::Succeeded, "{kind:?}");
                assert!(error.is_none(), "{kind:?} {error:?}");
            } else {
                assert_eq!(*outcome, RunOutcome::Failed, "{kind:?}");
                let error = error.as_deref().unwrap();
                assert!(error.contains("[redacted]"), "{kind:?} {error}");
            }
        }
    }
}

#[tokio::test]
async fn a_huge_line_is_truncated_and_memory_stays_bounded() {
    for kind in ADAPTERS {
        let events = all_events(start(spec(kind, "flood", PATIENCE)).await).await;
        assert_eq!(finished_count(&events), 1, "{kind:?}");
        for event in &events {
            let length = event_text_len(event);
            assert!(length <= 64 * 1024, "{kind:?} stored {length} bytes");
        }
        assert!(
            events.iter().any(|event| {
                matches!(event, RunEvent::Stderr { line } if line.ends_with("…[truncated]"))
            }),
            "{kind:?}: stderr was not marked truncated"
        );
    }
}

#[tokio::test]
async fn a_final_line_without_a_newline_is_parsed() {
    for kind in ADAPTERS {
        let events = all_events(start(spec(kind, "partial", PATIENCE)).await).await;
        assert!(
            events.iter().any(|event| {
                matches!(
                    event,
                    RunEvent::Usage {
                        input_tokens: 1,
                        output_tokens: 2,
                        ..
                    }
                )
            }),
            "{kind:?} {events:?}"
        );
        assert_eq!(finished_count(&events), 1, "{kind:?}");
        if kind == AdapterKind::ClaudeCode {
            assert!(
                matches!(
                    events.last(),
                    Some(RunEvent::Finished {
                        outcome: RunOutcome::Succeeded,
                        result_text: Some(text),
                        ..
                    }) if text == "partial-ok"
                ),
                "{events:?}"
            );
        }
    }
}

#[tokio::test]
async fn invalid_utf8_on_stderr_is_replaced_and_the_run_finishes() {
    for kind in ADAPTERS {
        let events = all_events(start(spec(kind, "invalid_utf8", PATIENCE)).await).await;
        assert!(
            events.iter().any(|event| {
                matches!(
                    event,
                    RunEvent::Stderr { line }
                        if line.contains('\u{FFFD}') && line.contains("pre") && line.contains("post")
                )
            }),
            "{kind:?} {events:?}"
        );
        assert_eq!(finished_count(&events), 1, "{kind:?}");
    }
}

#[tokio::test]
async fn the_mcp_config_file_is_private_and_removed_however_the_run_ends() {
    let endings = [
        ("text_only", PATIENCE, "success"),
        ("fail", PATIENCE, "failure"),
        ("hang", Duration::from_secs(2), "timeout"),
        ("hang", PATIENCE, "cancel"),
    ];
    for (scenario, timeout, ending) in endings {
        for kind in ADAPTERS {
            let report = std::env::temp_dir().join(format!(
                "zerohead-report-{}-{}-{ending}",
                std::process::id(),
                match kind {
                    AdapterKind::ClaudeCode => "claude",
                    AdapterKind::Codex => "codex",
                    _ => "other",
                }
            ));
            let _ = std::fs::remove_file(&report);
            let mut spec = with_secret(kind, scenario, timeout);
            spec.config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);
            let mut run = start(spec).await;
            let info = wait_for_report(&report).await;
            let raw = std::fs::read_to_string(&report).unwrap();
            assert!(!raw.contains(SENTINEL), "{kind:?} {ending}: {raw}");
            assert!(!raw.contains(EXTRA), "{kind:?} {ending}: {raw}");
            assert_eq!(
                info["argv_has_token"],
                json!(false),
                "{kind:?} {ending} {info}"
            );

            let started = next(&mut run).await.expect("started");
            let RunEvent::Started { pid } = started else {
                panic!("{kind:?} {ending}: {started:?}");
            };
            if scenario == "hang" {
                #[cfg(target_os = "linux")]
                assert!(
                    !process_cmdline(pid).contains(SENTINEL),
                    "{kind:?} cmdline still has the token"
                );
                // Only Linux exposes another process's command line to read back.
                #[cfg(not(target_os = "linux"))]
                let _ = pid;
            }
            if kind == AdapterKind::ClaudeCode {
                assert_eq!(info["token_in_file"], json!(true), "{ending} {info}");
                let mcp_path = std::path::PathBuf::from(info["mcp_config_path"].as_str().unwrap());
                let dir = std::path::PathBuf::from(info["dir"].as_str().unwrap());
                if scenario == "hang" {
                    let text = std::fs::read_to_string(&mcp_path).unwrap();
                    assert!(text.contains(SENTINEL), "{ending}");
                    #[cfg(unix)]
                    {
                        assert_eq!(info["mode"], json!(0o600), "{info}");
                        assert_eq!(info["dir_mode"], json!(0o700), "{info}");
                    }
                }
                if ending == "cancel" {
                    run.cancel.cancel();
                }
                let events = all_events(run).await;
                assert_eq!(finished_count(&events), 1, "{kind:?} {ending}");
                assert_no_secret(&events, kind, ending);
                assert!(!mcp_path.exists(), "{kind:?} {ending}: config file remains");
                assert!(!dir.exists(), "{kind:?} {ending}: config directory remains");
                if scenario == "hang" {
                    let port = events.iter().find_map(|event| match event {
                        RunEvent::Text { text } => text.strip_prefix("leaf port "),
                        _ => None,
                    });
                    if let Some(port) = port {
                        assert_leaf_dies(port.parse().unwrap()).await;
                    }
                }
            } else {
                if ending == "cancel" {
                    run.cancel.cancel();
                }
                let events = all_events(run).await;
                assert_eq!(finished_count(&events), 1, "{kind:?} {ending}");
                assert_no_secret(&events, kind, ending);
            }
            let _ = std::fs::remove_file(&report);
        }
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

fn with_secrets(kind: AdapterKind, scenario: &str, secrets: &[&str], extra: &str) -> RunSpec {
    let mut spec = spec(kind, scenario, PATIENCE);
    spec.mcp = Some(McpEndpoint {
        url: "http://127.0.0.1:9/mcp".into(),
        token: SENTINEL.into(),
    });
    spec.config["secrets"] = json!(secrets);
    spec.config["env"]["ZEROHEAD_FAKE_EXTRA"] = json!(extra);
    spec
}

fn texts_of(events: &[RunEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            RunEvent::Text { text } => Some(text.as_str()),
            RunEvent::Finished { result_text, .. } => result_text.as_deref(),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_secret_that_matches_the_stream_format_does_not_drop_the_result() {
    for kind in ADAPTERS {
        let spec = with_secrets(
            kind,
            "text_only",
            &["turn.completed", "input_tokens", "redacted"],
            "",
        );
        let events = all_events(start(spec).await).await;
        assert!(
            events.iter().any(|event| {
                matches!(
                    event,
                    RunEvent::Usage {
                        input_tokens: 10,
                        output_tokens: 5,
                        ..
                    }
                )
            }),
            "{kind:?} {events:?}"
        );
        assert!(
            matches!(
                events.last(),
                Some(RunEvent::Finished {
                    outcome: RunOutcome::Succeeded,
                    ..
                })
            ),
            "{kind:?} {events:?}"
        );
    }
}

#[tokio::test]
async fn redaction_is_one_pass_and_ignores_short_secrets() {
    let extra = "redacted!! red sec\"ret-value";
    let secrets = ["redacted!!", "redacted", "red", "sec\"ret-value"];
    for kind in ADAPTERS {
        let spec = with_secrets(kind, "leak", &secrets, extra);
        let events = all_events(start(spec).await).await;
        let rendered = format!("{events:?}");
        assert!(!rendered.contains(SENTINEL), "{kind:?} {rendered}");
        let texts = texts_of(&events);
        assert!(
            texts
                .iter()
                .any(|text| text.contains("extra=[redacted] red [redacted]")),
            "{kind:?} {texts:?}"
        );
        assert!(
            texts.iter().all(|text| !text.contains("[[redacted]]")),
            "{kind:?} {texts:?}"
        );
        assert!(
            texts.iter().all(|text| !text.contains("redacted!!")),
            "{kind:?} {texts:?}"
        );
        assert!(
            texts.iter().all(|text| !text.contains("sec\"ret")),
            "{kind:?} {texts:?}"
        );
    }
}

#[tokio::test]
async fn a_failed_run_keeps_only_the_last_4kib_of_stderr() {
    for kind in ADAPTERS {
        let events = all_events(start(spec(kind, "flood_fail", PATIENCE)).await).await;
        let Some(RunEvent::Finished { outcome, error, .. }) = events.last() else {
            panic!("{kind:?} {events:?}");
        };
        assert_eq!(*outcome, RunOutcome::Failed, "{kind:?}");
        let error = error
            .as_deref()
            .expect("a failed run names the stderr tail");
        let prefix = "exited with code 1: ";
        assert!(error.starts_with(prefix), "{kind:?} {error}");
        assert!(
            error.len() - prefix.len() <= 4096,
            "{kind:?} stderr tail is {} bytes",
            error.len() - prefix.len()
        );
        assert!(error.contains("tail-79-"), "{kind:?} {error}");
        assert!(!error.contains("head-0-"), "{kind:?} {error}");
    }
}

#[tokio::test]
async fn a_failed_run_keeps_no_leading_fragment_of_a_secret_in_its_stderr_tail() {
    for kind in ADAPTERS {
        let events =
            all_events(start(with_secret(kind, "leak_long_line_fail", PATIENCE)).await).await;
        let Some(RunEvent::Finished {
            outcome: RunOutcome::Failed,
            error: Some(error),
            ..
        }) = events.last()
        else {
            panic!("{kind:?} {events:?}");
        };
        assert!(
            error.starts_with("exited with code 1: z"),
            "{kind:?} {}",
            &error[..40]
        );
        // The token started 8 bytes before the cut, so its last characters led the kept text.
        for len in 4..=SENTINEL.len() {
            let fragment = &SENTINEL[SENTINEL.len() - len..];
            assert!(!error.contains(fragment), "{kind:?} {fragment}");
        }
        assert_no_secret(&events, kind, "leak_long_line_fail");
    }
}

fn unique_token(label: &str) -> String {
    format!(
        "{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    )
}

fn temp_contains(token: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("zerohead-mcp-") {
            continue;
        }
        let path = entry.path().join("mcp.json");
        if std::fs::read_to_string(path)
            .ok()
            .is_some_and(|text| text.contains(token))
        {
            return true;
        }
    }
    false
}

#[tokio::test]
async fn free_form_args_are_rejected_before_a_config_file_is_created() {
    let token = unique_token("args-token");
    let mut spec = spec(AdapterKind::ClaudeCode, "text_only", PATIENCE);
    spec.mcp = Some(McpEndpoint {
        url: "http://127.0.0.1:9/mcp".into(),
        token: token.clone(),
    });
    spec.config["args"] = json!(["-w"]);
    match adapter(AdapterKind::ClaudeCode).unwrap().start(spec).await {
        Err(error) => {
            let message = error.to_string();
            assert!(
                message.contains("free-form arguments are not supported"),
                "{message}"
            );
            assert!(message.contains("permission_mode"), "{message}");
            assert!(message.contains("secrets"), "{message}");
            assert!(!message.contains(&token), "{message}");
        }
        Ok(mut run) => {
            run.cancel.cancel();
            let _ = tokio::time::timeout(PATIENCE, async {
                while run.events.recv().await.is_some() {}
            })
            .await;
            panic!("free-form args were accepted");
        }
    }
    assert!(
        !temp_contains(&token),
        "a rejected config created a file containing the token"
    );
}

#[tokio::test]
async fn the_mcp_file_is_removed_when_spawn_fails() {
    let token = unique_token("spawn-token");
    let mut spec = spec(AdapterKind::ClaudeCode, "text_only", PATIENCE);
    spec.cwd = PathBuf::from("/no/such/zerohead/cwd");
    spec.mcp = Some(McpEndpoint {
        url: "http://127.0.0.1:9/mcp".into(),
        token: token.clone(),
    });
    let started = adapter(AdapterKind::ClaudeCode).unwrap().start(spec).await;
    let Err(error) = started else {
        panic!("a missing working directory cannot spawn");
    };
    assert!(matches!(error, RunnerError::Spawn { .. }), "{error}");
    assert!(!error.to_string().contains(&token), "{error}");
    assert!(
        !temp_contains(&token),
        "the token file was left behind after spawn failed"
    );
}
