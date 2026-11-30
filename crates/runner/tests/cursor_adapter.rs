//! Integration tests for the `cursor` adapter against `zerohead-fake-agent`.
//!
//! The fake agent speaks Cursor's streaming format as the documentation describes it, and finds
//! zerohead's tools the way the documentation says the real CLI does (the `zerohead` entry of
//! `<home>/.cursor/mcp.json`, `${env:NAME}` expanded, loaded only with `--approve-mcps`). None of
//! this has run against a real Cursor.
//!
//! Every test gives the run a temporary home folder, through `HOME` and `USERPROFILE`, so the real
//! `~/.cursor` is never read or written.

use std::collections::BTreeMap;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::post;
use serde_json::{Value, json};
use zerohead_runner::{
    AdapterKind, McpEndpoint, RunEvent, RunHandle, RunOutcome, RunSpec, RunnerError, adapter,
};

const PATIENCE: Duration = Duration::from_secs(30);
const SENTINEL: &str = "sekret-token-should-not-leak";
const EXTRA: &str = "extra-secret-value-9f3c";

/// A home folder and a project folder that go away with the test.
struct Place {
    home: tempfile::TempDir,
    project: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        Self {
            home: tempfile::tempdir().unwrap(),
            project: tempfile::tempdir().unwrap(),
        }
    }

    fn settings(&self) -> PathBuf {
        self.home.path().join(".cursor").join("mcp.json")
    }

    fn put_settings(&self, text: &str) {
        std::fs::create_dir_all(self.home.path().join(".cursor")).unwrap();
        std::fs::write(self.settings(), text).unwrap();
    }

    fn spec(&self, scenario: &str, timeout: Duration) -> RunSpec {
        let home = self.home.path().to_string_lossy().into_owned();
        RunSpec {
            run_id: "run-cursor-1".into(),
            agent_id: "agent-1".into(),
            task_id: None,
            adapter: AdapterKind::Cursor,
            config: json!({
                "command": zerohead_fake_agent::binary_path(),
                // Both names: Windows reads `USERPROFILE`, the others `HOME`.
                "env": {"ZEROHEAD_FAKE_SCENARIO": scenario, "HOME": home, "USERPROFILE": home},
            }),
            cwd: self.project.path().to_path_buf(),
            prompt: "Say hello".into(),
            system_append: None,
            mcp: None,
            env: Vec::new(),
            resume_session: None,
            timeout,
        }
    }
}

fn with_mcp(mut spec: RunSpec, url: &str) -> RunSpec {
    spec.mcp = Some(McpEndpoint {
        url: url.into(),
        token: SENTINEL.into(),
    });
    spec
}

async fn start(spec: RunSpec) -> RunHandle {
    adapter(AdapterKind::Cursor)
        .expect("cursor adapter")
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

async fn wait_for_report(path: &Path) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && let Ok(value) = serde_json::from_str::<Value>(&text)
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

/// Every file under `dir` with its bytes, by path relative to it, and the folders.
fn snapshot(dir: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if path.is_dir() {
                out.insert(name, None);
                walk(root, &path, out);
            } else {
                out.insert(name, Some(std::fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

fn servers(path: &Path) -> serde_json::Map<String, Value> {
    let value: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    value["mcpServers"].as_object().unwrap().clone()
}

fn entry() -> Value {
    json!({
        "url": "${env:ZEROHEAD_MCP_URL}",
        "headers": {"Authorization": "Bearer ${env:ZEROHEAD_MCP_TOKEN}"}
    })
}

#[cfg(target_os = "linux")]
fn process_cmdline(pid: u32) -> String {
    let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    String::from_utf8_lossy(&bytes).into_owned()
}

// What the run reports back.

#[tokio::test]
async fn a_successful_run_parses_events_and_finishes() {
    let place = Place::new();
    let events = all_events(start(place.spec("text_only", PATIENCE)).await).await;
    assert!(matches!(events[0], RunEvent::Started { pid } if pid > 0));
    assert_eq!(
        &events[1..],
        [
            RunEvent::Session {
                id: "fake-session".into()
            },
            RunEvent::Text {
                text: "Hello from the fake agent.".into()
            },
            // The stream has no price: tokens as reported (none), never $0.
            RunEvent::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cost_e7: None
            },
            RunEvent::Finished {
                outcome: RunOutcome::Succeeded,
                exit_code: Some(0),
                result_text: Some("Hello from the fake agent.".into()),
                error: None,
            },
        ]
    );
    // No tools asked for: nothing was written to the owner's settings.
    assert!(!place.settings().exists());
}

#[tokio::test]
async fn usage_is_read_when_reported_and_is_never_priced() {
    let place = Place::new();
    let events = all_events(start(place.spec("spend", PATIENCE)).await).await;
    assert!(events.contains(&RunEvent::Usage {
        input_tokens: 10,
        output_tokens: 5,
        cost_e7: None
    }));
}

#[tokio::test]
async fn a_failing_exit_is_a_failed_run() {
    let place = Place::new();
    let events = all_events(start(place.spec("fail", PATIENCE)).await).await;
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
async fn unknown_and_malformed_lines_survive_as_text_and_do_not_fail_the_run() {
    let place = Place::new();
    let events = all_events(start(place.spec("cursor_unknown", PATIENCE)).await).await;
    for wanted in ["future_v9_event", "not-json malformed {line"] {
        assert!(
            events
                .iter()
                .any(|event| matches!(event, RunEvent::Text { text } if text.contains(wanted))),
            "{wanted}: {events:?}"
        );
    }
    assert!(matches!(
        events.last().unwrap(),
        RunEvent::Finished {
            outcome: RunOutcome::Succeeded,
            ..
        }
    ));
}

#[tokio::test]
async fn an_error_result_fails_the_run_even_with_exit_code_zero() {
    let place = Place::new();
    let events = all_events(start(place.spec("cursor_zero_exit_error", PATIENCE)).await).await;
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Failed,
            exit_code: Some(0),
            result_text: Some("Started.".into()),
            error: Some("cursor reported an error despite exit 0".into()),
        }
    );
}

#[tokio::test]
async fn an_exit_with_no_result_line_is_not_a_success() {
    let place = Place::new();
    let events = all_events(start(place.spec("no_turn", PATIENCE)).await).await;
    assert_eq!(
        events.last().unwrap(),
        &RunEvent::Finished {
            outcome: RunOutcome::Failed,
            exit_code: Some(0),
            result_text: None,
            error: Some("the agent exited before it finished".into()),
        }
    );
}

#[tokio::test]
async fn a_final_line_with_no_newline_still_counts() {
    let place = Place::new();
    let events = all_events(start(place.spec("partial", PATIENCE)).await).await;
    assert!(matches!(
        events.last().unwrap(),
        RunEvent::Finished {
            outcome: RunOutcome::Succeeded,
            result_text: Some(text),
            ..
        } if text == "partial-ok"
    ));
}

#[tokio::test]
async fn not_being_signed_in_says_what_to_do() {
    let place = Place::new();
    let events = all_events(start(place.spec("cursor_not_signed_in", PATIENCE)).await).await;
    let Some(RunEvent::Finished {
        outcome: RunOutcome::Failed,
        error: Some(error),
        ..
    }) = events.last()
    else {
        panic!("{events:?}");
    };
    assert!(error.contains("Authentication required"), "{error}");
    assert!(error.contains("cursor-agent login"), "{error}");
    assert!(error.contains("CURSOR_API_KEY"), "{error}");
}

#[tokio::test]
async fn a_missing_program_is_clear_and_changes_nothing() {
    let place = Place::new();
    let mut missing = with_mcp(place.spec("text_only", PATIENCE), "http://127.0.0.1:9/mcp");
    missing.config["command"] = json!("no-such-dir/no-such-cursor-agent");
    let error = adapter(AdapterKind::Cursor)
        .unwrap()
        .start(missing)
        .await
        .err()
        .expect("a missing command must fail");
    assert!(
        matches!(error, RunnerError::MissingCommand { .. }),
        "{error}"
    );
    assert!(error.to_string().contains("cursor-agent"), "{error}");
    assert!(
        !place.settings().exists(),
        "the owner's settings were touched"
    );
}

#[tokio::test]
async fn a_bad_setting_is_refused_before_anything_is_written() {
    let place = Place::new();
    for (key, value) in [
        ("args", json!(["--api-key", "x"])),
        ("sandbox", json!("enabled")),
        ("model", json!("--force")),
    ] {
        let mut spec = with_mcp(place.spec("text_only", PATIENCE), "http://127.0.0.1:9/mcp");
        spec.config[key] = value;
        let error = adapter(AdapterKind::Cursor)
            .unwrap()
            .start(spec)
            .await
            .err()
            .expect("refused");
        assert!(
            matches!(error, RunnerError::InvalidConfig(_)),
            "{key}: {error}"
        );
    }
    assert!(!place.settings().exists());
}

// What reaches the CLI.

#[tokio::test]
async fn the_prompt_is_on_stdin_so_a_leading_dash_cannot_become_a_flag() {
    let place = Place::new();
    let report = place.home.path().join("report.json");
    let mut spec = place.spec("text_only", PATIENCE);
    spec.prompt = "--force --api-key=evil do it".into();
    spec.config["env"]["ZEROHEAD_FAKE_ECHO_PROMPT"] = json!("1");
    spec.config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);
    spec.system_append = Some("Be brief.".into());
    let events = all_events(start(spec).await).await;
    let info = wait_for_report(&report).await;
    let args: Vec<String> = serde_json::from_value(info["args"].clone()).unwrap();
    assert_eq!(
        args,
        ["-p", "--output-format", "stream-json", "--force", "--trust"]
    );
    assert!(matches!(
        events.last().unwrap(),
        RunEvent::Finished {
            outcome: RunOutcome::Succeeded,
            result_text: Some(text),
            ..
        } if text == "# Additional instructions\n\nBe brief.\n\n# Task\n\n--force --api-key=evil do it"
    ));
}

#[tokio::test]
async fn the_command_line_has_the_flags_and_the_run_works_in_the_project_folder() {
    let place = Place::new();
    let report = place.home.path().join("report.json");
    let mut spec = with_mcp(place.spec("text_only", PATIENCE), "http://127.0.0.1:9/mcp");
    spec.config["model"] = json!("gpt-5");
    spec.config["env"]["CURSOR_API_KEY"] = json!("key-owner-typed-in");
    spec.config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);
    spec.resume_session = Some("prior-session-1".into());
    all_events(start(spec).await).await;
    let info = wait_for_report(&report).await;
    let args: Vec<String> = serde_json::from_value(info["args"].clone()).unwrap();
    assert_eq!(
        args,
        [
            "-p",
            "--output-format",
            "stream-json",
            "--force",
            "--trust",
            "--approve-mcps",
            "--model",
            "gpt-5",
            "--resume",
            "prior-session-1",
        ]
    );
    // The key reaches the CLI by environment, never as `--api-key`.
    assert_eq!(info["cursor_api_key"], "key-owner-typed-in");
    assert!(!args.iter().any(|arg| arg.contains("key-owner")));
    let cwd = PathBuf::from(info["cwd"].as_str().unwrap());
    assert_eq!(
        std::fs::canonicalize(cwd).unwrap(),
        std::fs::canonicalize(place.project.path()).unwrap()
    );
    // Unbound to a run's own variables when there are no tools.
    let mut plain = place.spec("text_only", PATIENCE);
    plain.config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);
    let _ = std::fs::remove_file(&report);
    all_events(start(plain).await).await;
    let info = wait_for_report(&report).await;
    let args: Vec<String> = serde_json::from_value(info["args"].clone()).unwrap();
    assert!(!args.contains(&"--approve-mcps".to_owned()), "{args:?}");
}

#[tokio::test]
async fn the_token_is_on_no_command_line_and_in_no_file_after_the_run() {
    let endings = [
        ("text_only", PATIENCE, "success"),
        ("fail", PATIENCE, "failure"),
        ("hang", Duration::from_secs(2), "timeout"),
        ("hang", PATIENCE, "cancel"),
    ];
    for (scenario, timeout, ending) in endings {
        let place = Place::new();
        let report = place.home.path().join("report.json");
        let mut spec = with_mcp(place.spec(scenario, timeout), "http://127.0.0.1:4747/mcp");
        spec.config["secrets"] = json!([EXTRA]);
        spec.config["env"]["ZEROHEAD_FAKE_EXTRA"] = json!(EXTRA);
        spec.config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);
        let mut run = start(spec).await;
        let info = wait_for_report(&report).await;
        assert_eq!(info["argv_has_token"], json!(false), "{ending}: {info}");
        assert_eq!(info["token_in_file"], json!(false), "{ending}: {info}");
        assert_eq!(info["token_in_env"], json!(true), "{ending}: {info}");
        assert_eq!(info["mcp_url"], "http://127.0.0.1:4747/mcp", "{ending}");
        let started = next(&mut run).await.expect("started");
        let RunEvent::Started { pid } = started else {
            panic!("{ending}: {started:?}");
        };
        #[cfg(target_os = "linux")]
        assert!(!process_cmdline(pid).contains(SENTINEL), "{ending}");
        #[cfg(not(target_os = "linux"))]
        let _ = pid;
        if ending == "cancel" {
            run.cancel.cancel();
        }
        let events = all_events(run).await;
        assert!(
            !format!("{events:?}").contains(SENTINEL),
            "{ending}: the token is in the events"
        );
        // After the run: the owner's settings hold the one static entry and nothing of the run.
        let text = std::fs::read_to_string(place.settings()).unwrap();
        assert!(!text.contains(SENTINEL), "{ending}: {text}");
        assert!(!text.contains("4747"), "{ending}: {text}");
        assert_eq!(servers(&place.settings())["zerohead"], entry(), "{ending}");
        // Nothing else was left in the home folder, and nothing in the project.
        let mut left: Vec<String> = snapshot(place.home.path()).into_keys().collect();
        left.retain(|name| name != "report.json");
        assert_eq!(left, [".cursor", ".cursor/mcp.json"], "{ending}");
        assert!(snapshot(place.project.path()).is_empty(), "{ending}");
    }
}

#[tokio::test]
async fn secrets_are_redacted_from_everything_a_run_reports() {
    for scenario in ["leak", "leak_fail"] {
        let place = Place::new();
        let mut spec = with_mcp(place.spec(scenario, PATIENCE), "http://127.0.0.1:9/mcp");
        spec.config["secrets"] = json!([EXTRA]);
        spec.config["env"]["ZEROHEAD_FAKE_EXTRA"] = json!(EXTRA);
        let events = all_events(start(spec).await).await;
        let rendered = format!("{events:?}");
        assert!(!rendered.contains(SENTINEL), "{scenario}: {rendered}");
        assert!(!rendered.contains(EXTRA), "{scenario}: {rendered}");
        assert!(rendered.contains("[redacted]"), "{scenario}: {rendered}");
    }
}

#[tokio::test]
async fn timeout_and_cancel_kill_the_whole_process_tree() {
    let place = Place::new();
    let started = Instant::now();
    let mut run = start(place.spec("hang", Duration::from_secs(2))).await;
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

    let mut run = start(place.spec("hang", PATIENCE)).await;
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

// The owner's Cursor settings.

#[tokio::test]
async fn other_entries_survive_byte_for_byte_and_the_entry_is_added_once() {
    let place = Place::new();
    let old = "{\r\n\t\"mcpServers\": {\r\n\t\t\"keep\":  {\"command\": \"x\", \"args\": [\"{\"]}\r\n\t},\r\n\t\"other\": [1, 2.50]\r\n}\r\n";
    place.put_settings(old);
    for round in 0..3 {
        let spec = with_mcp(place.spec("text_only", PATIENCE), "http://127.0.0.1:9/mcp");
        all_events(start(spec).await).await;
        let now = std::fs::read_to_string(place.settings()).unwrap();
        if round == 0 {
            // One piece was put in; every byte before and after it is the old file's.
            let at = now.find(",\r\n\t\t\"zerohead\"").expect("inserted");
            // The entry's keys are sorted, so it ends with the `url`.
            let tail = "ZEROHEAD_MCP_URL}\"}";
            let end = now[at..].find(tail).unwrap() + at + tail.len();
            assert_eq!(format!("{}{}", &now[..at], &now[end..]), old);
        }
        let found = servers(&place.settings());
        assert_eq!(found.len(), 2);
        assert_eq!(found["zerohead"], entry());
        assert_eq!(now.matches("zerohead").count(), 1, "round {round}: {now}");
    }
}

#[tokio::test]
async fn a_settings_file_that_cannot_be_read_is_left_alone_and_the_run_does_not_start() {
    for (old, wanted) in [
        ("{\"mcpServers\": {\"a\": ", "cannot be read as JSON"),
        ("// mine\n{}", "cannot be read as JSON"),
        (
            "{\"mcpServers\": {\"zerohead\": {\"url\": \"http://elsewhere/\"}}}",
            "not zerohead's",
        ),
    ] {
        let place = Place::new();
        place.put_settings(old);
        let report = place.home.path().join("report.json");
        let mut spec = with_mcp(place.spec("text_only", PATIENCE), "http://127.0.0.1:9/mcp");
        spec.config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);
        let error = adapter(AdapterKind::Cursor)
            .unwrap()
            .start(spec)
            .await
            .err()
            .expect("the run must not start");
        assert!(matches!(error, RunnerError::InvalidConfig(_)), "{error}");
        let message = error.to_string();
        assert!(message.contains(wanted), "{message}");
        assert!(message.contains("did not change it"), "{message}");
        assert_eq!(std::fs::read_to_string(place.settings()).unwrap(), old);
        assert!(!report.exists(), "the program was started");
        assert_eq!(snapshot(place.home.path()).len(), 2); // .cursor and mcp.json
    }
}

#[tokio::test]
async fn runs_starting_at_once_leave_one_valid_entry() {
    let place = Place::new();
    let old = "{\n  \"mcpServers\": {\n    \"keep\": {\"url\": \"http://keep/\"}\n  }\n}\n";
    place.put_settings(old);
    let specs: Vec<RunSpec> = (0..8)
        .map(|_| with_mcp(place.spec("text_only", PATIENCE), "http://127.0.0.1:9/mcp"))
        .collect();
    let runs = futures_start(specs).await;
    for run in runs {
        let events = all_events(run).await;
        assert!(matches!(
            events.last().unwrap(),
            RunEvent::Finished {
                outcome: RunOutcome::Succeeded,
                ..
            }
        ));
    }
    let found = servers(&place.settings());
    assert_eq!(found.len(), 2);
    assert_eq!(found["keep"], json!({"url": "http://keep/"}));
    assert_eq!(found["zerohead"], entry());
    let now = std::fs::read_to_string(place.settings()).unwrap();
    assert_eq!(now.matches("zerohead").count(), 1, "{now}");
    assert_eq!(snapshot(place.home.path()).len(), 2);
}

async fn futures_start(specs: Vec<RunSpec>) -> Vec<RunHandle> {
    let mut tasks = Vec::new();
    for spec in specs {
        tasks.push(tokio::spawn(async move { start(spec).await }));
    }
    let mut runs = Vec::new();
    for task in tasks {
        runs.push(task.await.unwrap());
    }
    runs
}

#[tokio::test]
async fn the_project_folder_is_unchanged_even_with_a_cursor_folder_of_its_own() {
    let place = Place::new();
    let own = "{\"mcpServers\": {\"project-tool\": {\"command\": \"tool\"}}}";
    let project = place.project.path();
    std::fs::create_dir_all(project.join(".cursor")).unwrap();
    std::fs::write(project.join(".cursor").join("mcp.json"), own).unwrap();
    std::fs::write(project.join("README.md"), "# Project\n").unwrap();
    let before = snapshot(project);
    let spec = with_mcp(
        place.spec("complete_task", PATIENCE),
        "http://127.0.0.1:9/mcp",
    );
    // No server answers there: the run fails on its own terms, and still changes nothing.
    let mut spec = spec;
    spec.prompt = "Task ID: t-1".into();
    all_events(start(spec).await).await;
    assert_eq!(snapshot(project), before);
    assert_eq!(
        std::fs::read_to_string(project.join(".cursor").join("mcp.json")).unwrap(),
        own
    );
    // The entry went to the home folder, not into the project's own file.
    assert_eq!(servers(&place.settings())["zerohead"], entry());
}

// The agent reaches zerohead's tools.

#[derive(Clone, Default)]
struct Calls(Arc<Mutex<Vec<(String, String)>>>);

async fn mcp(State(calls): State<Calls>, headers: HeaderMap, body: String) -> impl IntoResponse {
    let request: Value = serde_json::from_str(&body).unwrap();
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let method = request["method"].as_str().unwrap_or_default().to_owned();
    let label = match method.as_str() {
        "tools/call" => format!("tools/call {}", request["params"]["name"].as_str().unwrap()),
        other => other.to_owned(),
    };
    calls.0.lock().unwrap().push((label, authorization));
    if request["id"].is_null() {
        return (StatusCode::ACCEPTED, String::new());
    }
    let result = match method.as_str() {
        "tools/call" => json!({"content": [{"type": "text", "text": "ok"}]}),
        _ => json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
    };
    (
        StatusCode::OK,
        json!({"jsonrpc": "2.0", "id": request["id"], "result": result}).to_string(),
    )
}

#[tokio::test]
async fn the_agent_reaches_zerohead_tools_with_the_runs_own_address_and_token() {
    let calls = Calls::default();
    let app = Router::new()
        .route("/mcp", post(mcp))
        .with_state(calls.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let place = Place::new();
    let mut spec = with_mcp(place.spec("complete_task", PATIENCE), &url);
    spec.prompt = "Task ID: t-1\nDo it".into();
    let events = all_events(start(spec).await).await;
    server.abort();

    assert!(matches!(
        events.last().unwrap(),
        RunEvent::Finished {
            outcome: RunOutcome::Succeeded,
            ..
        }
    ));
    let seen = calls.0.lock().unwrap().clone();
    let methods: Vec<&str> = seen.iter().map(|(method, _)| method.as_str()).collect();
    assert_eq!(
        methods,
        [
            "initialize",
            "notifications/initialized",
            "tools/call task_comment",
            "tools/call task_set_status"
        ]
    );
    assert!(
        seen.iter()
            .all(|(_, authorization)| authorization == &format!("Bearer {SENTINEL}")),
        "{seen:?}"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        RunEvent::ToolCall { name, .. } if name == "mcp__zerohead__task_comment"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        RunEvent::ToolResult { name, ok: true, summary } if name == "mcp__zerohead__task_set_status" && summary == "ok"
    )));
}
