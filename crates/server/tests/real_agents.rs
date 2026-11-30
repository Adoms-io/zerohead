//! Smoke tests against the real agent CLIs.
//!
//! Each one starts a real `claude`, `codex` or `cursor-agent` process, which spends the owner's subscription,
//! so they are ignored by default, need `ZEROHEAD_REAL_AGENTS=1` as well, and never run in CI.
//! Run one by hand, and watch it:
//!
//! ```text
//! ZEROHEAD_REAL_AGENTS=1 cargo test -p zerohead-server --test real_agents -- --ignored --nocapture real_claude
//! ```
//!
//! What a pass proves that the fake agent cannot: the CLI accepts the command line the adapter
//! builds, reads the prompt from stdin, connects to `/mcp` with the per-run token, and its
//! real output goes through the parser to a finished run.

mod common;

use std::time::{Duration, Instant};

use common::TestServer;
use serde_json::json;

/// A real model can think for a while; the run itself is one short task.
const RUN_PATIENCE: Duration = Duration::from_secs(300);
const GREETING: &str = "hello from the zerohead smoke test";

async fn a_real_agent_finishes_a_task(adapter: &str) {
    if std::env::var("ZEROHEAD_REAL_AGENTS").as_deref() != Ok("1") {
        eprintln!("skipped: set ZEROHEAD_REAL_AGENTS=1 to start a real {adapter} process");
        return;
    }

    let server = TestServer::start().await;
    let token = server.pair("Smoke test").await;
    let mut client = server.connect().await;
    client.ok("auth.login", json!({"token": token})).await;
    let company = client
        .ok("companies.create", json!({"name": "Smoke"}))
        .await["company"]
        .clone();
    let company_id = company["id"].as_str().unwrap().to_owned();

    // The agent works in an empty folder of its own.
    let folder = server.dir.path().join("workspace");
    std::fs::create_dir_all(&folder).unwrap();
    let project = client
        .ok(
            "projects.create",
            json!({"company_id": company_id, "name": "Scratch", "path": folder}),
        )
        .await["project"]
        .clone();
    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": adapter,
            }),
        )
        .await["agent"]
        .clone();
    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Smoke test: say hello",
                "description": format!(
                    "This is an automated smoke test. Do exactly two things with the zerohead \
                     tools and nothing else: (1) add the comment `{GREETING}` to this task, \
                     (2) set this task's status to done. Do not create, edit or read any files \
                     and do not run any commands."
                ),
                "project_id": project["id"],
                "assignee_agent_id": agent["id"],
            }),
        )
        .await["task"]
        .clone();

    // Wait for the one run to end. Polling, because a real model can be silent for a long time.
    let deadline = Instant::now() + RUN_PATIENCE;
    let run = loop {
        let runs = client
            .ok("runs.list", json!({"company_id": company_id}))
            .await["runs"]
            .clone();
        let finished = runs
            .as_array()
            .unwrap()
            .iter()
            .find(|run| run["status"] != "queued" && run["status"] != "running")
            .cloned();
        if let Some(run) = finished {
            break run;
        }
        assert!(
            Instant::now() < deadline,
            "the run did not finish within {RUN_PATIENCE:?}: {runs}"
        );
        tokio::time::sleep(Duration::from_secs(2)).await;
    };

    // Show what happened, whatever the outcome.
    let log = client
        .ok(
            "runs.log",
            json!({"company_id": company_id, "run_id": run["id"]}),
        )
        .await["entries"]
        .clone();
    for entry in log.as_array().unwrap() {
        let text = entry["event"].to_string();
        let shown: String = text.chars().take(400).collect();
        eprintln!("  log {:>3}: {shown}", entry["seq"]);
    }
    eprintln!("  run: {run}");

    let task = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": task["id"]}),
        )
        .await["task"]
        .clone();
    let comments = client
        .ok(
            "tasks.comments",
            json!({"company_id": company_id, "task_id": task["id"]}),
        )
        .await["comments"]
        .clone();
    eprintln!("  task status: {}", task["status"]);
    eprintln!("  comments: {comments}");

    assert_eq!(run["status"], "succeeded", "the run: {run}");
    assert_eq!(
        task["status"], "done",
        "the agent set the task done through /mcp"
    );
    assert!(
        comments
            .as_array()
            .unwrap()
            .iter()
            .any(
                |comment| comment["body"].as_str().unwrap().contains(GREETING)
                    && comment["author"] == format!("agent:{}", agent["id"].as_str().unwrap())
            ),
        "the agent commented through /mcp: {comments}"
    );
    assert!(
        run["session_id"].is_string(),
        "the session id was read from the stream: {run}"
    );

    // And nothing ran a second time.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let runs = client
        .ok("runs.list", json!({"company_id": company_id}))
        .await["runs"]
        .clone();
    assert_eq!(runs.as_array().unwrap().len(), 1, "exactly one run: {runs}");

    server.stop().await;
}

#[tokio::test]
#[ignore = "starts a real claude process; run by hand with ZEROHEAD_REAL_AGENTS=1"]
async fn real_claude_code_finishes_a_task() {
    a_real_agent_finishes_a_task("claude_code").await;
}

#[tokio::test]
#[ignore = "starts a real codex process; run by hand with ZEROHEAD_REAL_AGENTS=1"]
async fn real_codex_finishes_a_task() {
    a_real_agent_finishes_a_task("codex").await;
}

/// Uses the owner's real Cursor folder on purpose (that is where the sign-in is), so it adds the
/// one `zerohead` entry to the real `~/.cursor/mcp.json`. It has never been run.
#[tokio::test]
#[ignore = "starts a real cursor-agent process; run by hand with ZEROHEAD_REAL_AGENTS=1"]
async fn real_cursor_finishes_a_task() {
    a_real_agent_finishes_a_task("cursor").await;
}
