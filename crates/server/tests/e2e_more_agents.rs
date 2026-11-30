//! End-to-end tests through the server for the `process`, `http`, `opencode`, `pi` and `cursor`
//! adapters.
//!
//! Each test mirrors the gate in `e2e.rs`: start a real server, pair a device, create a company,
//! an agent of that adapter kind, and a task, let the scheduler run it through `/mcp`, verify the
//! task finishes and exactly one run happens for it.

mod common;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::post;
use common::{TestServer, fake_agent};
use serde_json::{Value, json};

/// Runaway protection without a sleep. `first_task` is done and has had one run. Give the same
/// agent a second task and wait for that run to finish. The scheduler works in order, so a
/// second run for the first task would have started and finished before this one does. Then
/// exactly two runs exist, one for each task.
async fn assert_one_run_per_task(
    client: &mut common::Client,
    company_id: &str,
    agent: &Value,
    first_task: &Value,
    label: &str,
) {
    let second = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": format!("Second task with {label}"),
                "assignee_agent_id": agent["id"],
            }),
        )
        .await["task"]
        .clone();
    let finished = client.event_named("run.finished").await["data"]["run"].clone();
    assert_eq!(finished["task_id"], second["id"], "{label}: {finished}");
    let runs = client
        .ok("runs.list", json!({"company_id": company_id}))
        .await["runs"]
        .clone();
    let mut tasks: Vec<_> = runs
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["task_id"].clone())
        .collect();
    tasks.sort_by_key(Value::to_string);
    let mut expected = vec![first_task["id"].clone(), second["id"].clone()];
    expected.sort_by_key(Value::to_string);
    assert_eq!(tasks, expected, "{label}: one run for each task");
}

async fn run_fake_cli_adapter_e2e(adapter_name: &str, expect_session: bool, expect_usage: bool) {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    // The Cursor adapter adds one entry to the settings under the home folder: a temporary one,
    // never the real one.
    let home = tempfile::tempdir().unwrap();
    let mut config = fake_agent("complete_task");
    if adapter_name == "cursor" {
        config["env"]["HOME"] = json!(home.path());
        config["env"]["USERPROFILE"] = json!(home.path());
    }

    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let company_id = company["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": adapter_name,
                "adapter_config": config,
            }),
        )
        .await["agent"]
        .clone();
    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": format!("Complete task with {adapter_name}"),
                "assignee_agent_id": agent["id"],
            }),
        )
        .await["task"]
        .clone();

    let mut events = Vec::new();
    loop {
        let event = client.event().await;
        let name = event["event"].as_str().unwrap().to_owned();
        events.push(event);
        if name == "run.finished" {
            break;
        }
    }

    let finished = events
        .iter()
        .find(|e| e["event"] == "run.finished")
        .unwrap()["data"]["run"]
        .clone();
    assert_eq!(
        finished["status"], "succeeded",
        "{adapter_name}: {finished}"
    );
    assert_eq!(finished["exit_code"], 0, "{adapter_name}: {finished}");
    assert_eq!(
        finished["result_text"], "Task completed.",
        "{adapter_name}: {finished}"
    );
    assert_eq!(finished["error"], Value::Null, "{adapter_name}: {finished}");
    if expect_session {
        assert_eq!(
            finished["session_id"], "fake-session",
            "{adapter_name}: {finished}"
        );
    } else {
        // `process` has no sessions, and a Pi run cannot be resumed.
        assert_eq!(finished["session_id"], Value::Null, "{adapter_name}");
    }
    if expect_usage {
        assert_eq!(
            (
                finished["input_tokens"].as_i64(),
                finished["output_tokens"].as_i64()
            ),
            (Some(10), Some(5)),
            "{adapter_name}: {finished}"
        );
        assert_eq!(finished["cost_e7"], 123_000, "{adapter_name}: {finished}");
    }

    if adapter_name == "cursor" {
        // The CLI reports no price: the run is unpriced, never $0.
        assert_eq!(finished["cost_e7"], Value::Null, "{finished}");
        let settings = std::fs::read_to_string(home.path().join(".cursor/mcp.json")).unwrap();
        let settings: Value = serde_json::from_str(&settings).unwrap();
        assert_eq!(
            settings["mcpServers"]["zerohead"]["headers"]["Authorization"],
            "Bearer ${env:ZEROHEAD_MCP_TOKEN}"
        );
    }

    let params = json!({"company_id": company_id, "task_id": task["id"]});
    let done = client.ok("tasks.get", params.clone()).await["task"].clone();
    assert_eq!(done["status"], "done", "{adapter_name}");
    let comments = client.ok("tasks.comments", params).await["comments"].clone();
    assert_eq!(comments.as_array().unwrap().len(), 1, "{adapter_name}");
    assert_eq!(
        comments[0]["body"], "Done by the fake agent.",
        "{adapter_name}"
    );

    assert_one_run_per_task(&mut client, &company_id, &agent, &task, adapter_name).await;

    server.stop().await;
}

#[tokio::test]
async fn e2e_process_adapter_completes_a_task_in_one_run() {
    run_fake_cli_adapter_e2e("process", false, false).await;
}

#[tokio::test]
async fn e2e_opencode_adapter_completes_a_task_in_one_run() {
    run_fake_cli_adapter_e2e("opencode", true, true).await;
}

#[tokio::test]
async fn e2e_cursor_adapter_completes_a_task_in_one_run() {
    run_fake_cli_adapter_e2e("cursor", true, false).await;
}

#[tokio::test]
async fn e2e_pi_adapter_completes_a_task_in_one_run() {
    run_fake_cli_adapter_e2e("pi", false, true).await;
}

/// What the HTTP agent was sent, as `(agent_id, task_id)` JSON fields of each request.
type Seen = Arc<Mutex<Vec<(Value, Value)>>>;

async fn http_agent_handler(State(seen): State<Seen>, body: String) -> impl IntoResponse {
    let payload: Value = serde_json::from_str(&body).unwrap();
    seen.lock()
        .unwrap()
        .push((payload["agent_id"].clone(), payload["task_id"].clone()));
    // The task comes from the JSON field the server sent, not from the prompt text.
    let task_id = payload["task_id"].as_str().unwrap().to_owned();
    let mcp_url = payload["mcp"]["url"].as_str().unwrap().to_owned();
    let mcp_token = payload["mcp"]["token"].as_str().unwrap().to_owned();

    let call = move || -> Result<(), String> {
        let post_mcp = |rpc_body: Value| -> Result<Value, String> {
            let mut resp = ureq::post(&mcp_url)
                .header("Authorization", format!("Bearer {mcp_token}"))
                .header("Content-Type", "application/json")
                .header("Accept", "application/json, text/event-stream")
                .send(rpc_body.to_string())
                .map_err(|e| e.to_string())?;
            let text = resp
                .body_mut()
                .read_to_string()
                .map_err(|e| e.to_string())?;
            if text.is_empty() {
                return Ok(Value::Null);
            }
            serde_json::from_str(&text).map_err(|e| e.to_string())
        };
        post_mcp(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "http-test-agent", "version": "0.1.0"}
            }
        }))?;
        post_mcp(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        post_mcp(json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "task_comment",
                "arguments": {"task_id": task_id, "body": "Done by the HTTP agent."}
            }
        }))?;
        post_mcp(json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "task_set_status",
                "arguments": {"task_id": task_id, "status": "done"}
            }
        }))?;
        Ok(())
    };
    tokio::task::spawn_blocking(call).await.unwrap().unwrap();
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        json!({"result": "Task completed over HTTP."}).to_string(),
    )
}

#[tokio::test]
async fn e2e_http_adapter_completes_a_task_in_one_run() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Seen::default();
    let app = Router::new()
        .route("/run", post(http_agent_handler))
        .with_state(Arc::clone(&seen));
    let http_server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let server = TestServer::start().await;
    let mut client = server.client().await;

    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let company_id = company["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Webhook",
                "title": "Remote Engineer",
                "adapter": "http",
                "adapter_config": {"url": format!("http://{addr}/run")},
            }),
        )
        .await["agent"]
        .clone();
    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Complete task with http",
                "assignee_agent_id": agent["id"],
            }),
        )
        .await["task"]
        .clone();

    let mut events = Vec::new();
    loop {
        let event = client.event().await;
        let name = event["event"].as_str().unwrap().to_owned();
        events.push(event);
        if name == "run.finished" {
            break;
        }
    }

    let finished = events
        .iter()
        .find(|e| e["event"] == "run.finished")
        .unwrap()["data"]["run"]
        .clone();
    assert_eq!(finished["status"], "succeeded");
    assert_eq!(finished["result_text"], "Task completed over HTTP.");
    assert_eq!(finished["error"], Value::Null);

    let params = json!({"company_id": company_id, "task_id": task["id"]});
    let done = client.ok("tasks.get", params.clone()).await["task"].clone();
    assert_eq!(done["status"], "done");
    let comments = client.ok("tasks.comments", params).await["comments"].clone();
    assert_eq!(comments.as_array().unwrap().len(), 1);
    assert_eq!(comments[0]["body"], "Done by the HTTP agent.");

    assert_one_run_per_task(&mut client, &company_id, &agent, &task, "http").await;
    // Each request carried the real agent id and that run's task id as JSON fields.
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "{seen:?}");
    assert_eq!(seen[0], (agent["id"].clone(), task["id"].clone()));
    assert_eq!(seen[1].0, agent["id"]);
    assert!(seen[1].1.is_string());

    server.stop().await;
    http_server.abort();
}
