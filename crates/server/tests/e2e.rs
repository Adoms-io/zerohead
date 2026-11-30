//! The end-to-end gate (design section 2, "Tests"): start the server on a free port with a temp
//! data directory, pair a device, create a company, an agent and a task, let a heartbeat run the
//! fake agent, read the streamed run log, and see the task finish. Every layer of the stack
//! must keep this green.

mod common;

use std::time::Duration;

use common::{TestServer, fake_agent, get};
use serde_json::{Value, json};

#[tokio::test]
async fn a_paired_device_gets_a_task_done_by_an_agent() {
    let server = TestServer::start().await;

    // The server is up.
    let (status, health) = get(&server.url("/api/health")).await;
    assert_eq!(status, 200);
    let health: Value = serde_json::from_str(&health).unwrap();
    assert_eq!(
        health,
        json!({"ok": true, "version": env!("CARGO_PKG_VERSION")})
    );

    // Pair a device, then log in over the socket.
    let token = server.pair("Laptop").await;
    let mut client = server.connect().await;
    assert_eq!(
        client.fails("companies.list", json!({})).await,
        "unauthenticated"
    );
    let login = client.ok("auth.login", json!({"token": token})).await;
    assert_eq!(login["device"]["name"], "Laptop");

    // A company, with events switched on before anything happens in it.
    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let company_id = company["id"].as_str().unwrap();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    // An agent driven by the fake agent, and a task for it.
    let agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": fake_agent("complete_task"),
            }),
        )
        .await["agent"]
        .clone();
    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Ship the walking skeleton",
                "assignee_agent_id": agent["id"],
            }),
        )
        .await["task"]
        .clone();
    assert_eq!(task["status"], "todo");
    assert_eq!(task["number"], 1);

    // The scheduler picks the task up and runs the agent. Follow the live stream to the end.
    let mut events = Vec::new();
    loop {
        let event = client.event().await;
        assert_eq!(event["company_id"], company_id);
        let name = event["event"].as_str().unwrap().to_owned();
        events.push(event);
        if name == "run.finished" {
            break;
        }
    }
    let seqs: Vec<u64> = events
        .iter()
        .map(|event| event["seq"].as_u64().unwrap())
        .collect();
    let first = seqs[0];
    assert!(
        seqs.iter().copied().eq(first..first + seqs.len() as u64),
        "seq goes up by one: {seqs:?}"
    );

    let named = |name: &str| -> Vec<&Value> {
        events
            .iter()
            .filter(|event| event["event"] == name)
            .collect()
    };
    let started = named("run.started");
    assert_eq!(started.len(), 1);
    let run_id = started[0]["data"]["run"]["id"].as_str().unwrap();
    assert_eq!(started[0]["data"]["run"]["status"], "running");
    assert_eq!(started[0]["data"]["run"]["task_id"], task["id"]);

    // The streamed run log: the fake agent's output through the real parser.
    let stream: Vec<&Value> = named("run.event")
        .iter()
        .map(|event| &event["data"]["entry"])
        .collect();
    let kinds: Vec<&str> = stream
        .iter()
        .map(|entry| entry["event"]["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "started",
            "session",
            "text",
            "tool_call",
            "tool_result",
            "tool_call",
            "tool_result",
            "usage",
            "finished"
        ]
    );
    assert_eq!(stream[3]["event"]["name"], "mcp__zerohead__task_comment");
    assert_eq!(
        stream[4]["event"],
        json!({"type": "tool_result", "name": "mcp__zerohead__task_comment", "ok": true, "summary": "Comment added."})
    );
    assert_eq!(stream[6]["event"]["summary"], "Task #1 is now done.");
    assert_eq!(stream[8]["event"]["outcome"], "succeeded");

    // What the agent did through its tools arrived as events too.
    let comments = named("comment.created");
    assert_eq!(comments.len(), 1);
    assert_eq!(
        comments[0]["data"]["comment"]["author"],
        format!("agent:{}", agent["id"].as_str().unwrap())
    );
    assert!(
        named("task.updated")
            .iter()
            .any(|event| event["data"]["task"]["status"] == "done")
    );
    let finished = named("run.finished")[0]["data"]["run"].clone();
    assert_eq!(finished["status"], "succeeded");

    // The task finished.
    let params = json!({"company_id": company_id, "task_id": task["id"]});
    let done = client.ok("tasks.get", params.clone()).await["task"].clone();
    assert_eq!(done["status"], "done");
    assert_eq!(done["status_version"], 1);
    let comments = client.ok("tasks.comments", params).await["comments"].clone();
    assert_eq!(comments.as_array().unwrap().len(), 1);
    assert_eq!(comments[0]["body"], "Done by the fake agent.");

    // The run is on record, with what the agent reported.
    let runs = client
        .ok("runs.list", json!({"company_id": company_id}))
        .await["runs"]
        .clone();
    assert_eq!(runs.as_array().unwrap().len(), 1);
    let run = &runs[0];
    assert_eq!(run["id"], run_id);
    assert_eq!(run["status"], "succeeded");
    assert_eq!(run["exit_code"], 0);
    assert_eq!(run["session_id"], "fake-session");
    assert_eq!(run["result_text"], "Task completed.");
    assert_eq!(
        (run["input_tokens"].as_i64(), run["output_tokens"].as_i64()),
        (Some(10), Some(5))
    );
    assert_eq!(run["cost_e7"], 123_000);
    assert_eq!(run["error"], Value::Null);

    // The stored log is the stream that was sent live.
    let params = json!({"company_id": company_id, "run_id": run_id});
    let log = client.ok("runs.log", params).await["entries"].clone();
    let stream: Vec<Value> = stream.into_iter().cloned().collect();
    assert_eq!(log, Value::from(stream));
    let log_file = server
        .dir
        .path()
        .join("data")
        .join("companies")
        .join(company_id)
        .join("runs")
        .join(format!("{run_id}.ndjson"));
    assert_eq!(
        std::fs::read_to_string(log_file).unwrap().lines().count(),
        9
    );

    // Both tool calls are in the activity log under the run's ID.
    let activity = client
        .ok("activity.list", json!({"company_id": company_id}))
        .await["activity"]
        .clone();
    for tool in ["tool.task_comment", "tool.task_set_status"] {
        let entry = activity
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["action"] == tool)
            .unwrap_or_else(|| panic!("no {tool} in the activity log"));
        assert_eq!(entry["details"]["run_id"], run_id);
        assert_eq!(entry["details"]["ok"], true);
        assert_eq!(entry["entity_id"], task["id"]);
    }

    // Nothing the agent did woke it again: after many more ticks there is still one run.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let runs = client
        .ok("runs.list", json!({"company_id": company_id}))
        .await["runs"]
        .clone();
    assert_eq!(runs.as_array().unwrap().len(), 1);

    server.stop().await;
}

/// The same walk, with a Codex agent. The fake agent speaks Codex JSONL when its first argument
/// is `exec`, which is how that adapter starts it.
#[tokio::test]
async fn a_paired_device_gets_a_task_done_by_a_codex_agent() {
    let server = TestServer::start().await;
    let token = server.pair("Laptop").await;
    let mut client = server.connect().await;
    client.ok("auth.login", json!({"token": token})).await;

    let company = client.ok("companies.create", json!({"name": "Acme"})).await["company"].clone();
    let company_id = company["id"].as_str().unwrap();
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
                "adapter": "codex",
                "adapter_config": fake_agent("complete_task"),
            }),
        )
        .await["agent"]
        .clone();
    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Ship the walking skeleton",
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

    let named = |name: &str| -> Vec<&Value> {
        events
            .iter()
            .filter(|event| event["event"] == name)
            .collect()
    };
    let run_id = named("run.started")[0]["data"]["run"]["id"]
        .as_str()
        .unwrap();
    let stream: Vec<&Value> = named("run.event")
        .iter()
        .map(|event| &event["data"]["entry"])
        .collect();
    let kinds: Vec<&str> = stream
        .iter()
        .map(|entry| entry["event"]["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "started",
            "session",
            "text",
            "tool_call",
            "tool_result",
            "tool_call",
            "tool_result",
            "text",
            "usage",
            "finished"
        ]
    );
    assert_eq!(stream[3]["event"]["name"], "mcp__zerohead__task_comment");
    assert_eq!(
        stream[4]["event"],
        json!({"type": "tool_result", "name": "mcp__zerohead__task_comment", "ok": true, "summary": "Comment added."})
    );
    assert_eq!(stream[6]["event"]["summary"], "Task #1 is now done.");
    assert_eq!(stream[9]["event"]["outcome"], "succeeded");
    assert_eq!(stream[8]["event"]["cost_e7"], Value::Null);

    let params = json!({"company_id": company_id, "task_id": task["id"]});
    let done = client.ok("tasks.get", params.clone()).await["task"].clone();
    assert_eq!(done["status"], "done");
    let comments = client.ok("tasks.comments", params).await["comments"].clone();
    assert_eq!(comments[0]["body"], "Done by the fake agent.");

    let run = &client
        .ok("runs.list", json!({"company_id": company_id}))
        .await["runs"][0];
    assert_eq!(run["id"], run_id);
    assert_eq!(run["status"], "succeeded");
    assert_eq!(run["session_id"], "fake-session");
    assert_eq!(run["result_text"], "Task completed.");
    assert_eq!(
        (run["input_tokens"].as_i64(), run["output_tokens"].as_i64()),
        (Some(10), Some(5))
    );
    assert_eq!(run["cost_e7"], Value::Null);
    assert_eq!(run["error"], Value::Null);

    let log_file = server
        .dir
        .path()
        .join("data")
        .join("companies")
        .join(company_id)
        .join("runs")
        .join(format!("{run_id}.ndjson"));
    assert_eq!(
        std::fs::read_to_string(log_file).unwrap().lines().count(),
        10
    );

    server.stop().await;
}

#[tokio::test]
async fn a_run_writes_memory_produces_a_handoff_and_can_be_undone() {
    let server = TestServer::start().await;
    let token = server.pair("Laptop").await;
    let mut client = server.connect().await;
    client.ok("auth.login", json!({"token": token})).await;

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
                "adapter": "claude_code",
                "adapter_config": fake_agent("write_memory"),
            }),
        )
        .await["agent"]
        .clone();
    let agent_id = agent["id"].as_str().unwrap().to_owned();

    let task = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Document architecture notes",
                "assignee_agent_id": agent_id,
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

    let memory_events: Vec<&Value> = events
        .iter()
        .filter(|event| event["event"] == "memory.changed")
        .collect();
    assert_eq!(
        memory_events.len(),
        2,
        "expected one memory.changed from the agent and one from the handoff: {memory_events:?}"
    );

    // The task finished.
    let done = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": task["id"]}),
        )
        .await["task"]
        .clone();
    assert_eq!(done["status"], "done");

    // The page written by the agent exists.
    let page = client
        .ok(
            "memory.read",
            json!({"company_id": company_id, "path": "knowledge/fake-agent-note.md"}),
        )
        .await["page"]
        .clone();
    assert_eq!(page["title"], "Fake Agent Note");
    assert!(
        page["content"]
            .as_str()
            .unwrap()
            .contains("Recorded during the task run.")
    );

    // The automatic handoff page exists and names the task, agent, outcome and result.
    let handoff = client
        .ok(
            "memory.read",
            json!({"company_id": company_id, "path": "handoffs/task-1.md"}),
        )
        .await["page"]
        .clone();
    let handoff_body = handoff["content"].as_str().unwrap();
    for expected in [
        "Document architecture notes",
        "Ada",
        "succeeded",
        "Memory updated and task completed.",
    ] {
        assert!(
            handoff_body.contains(expected),
            "missing {expected:?} in handoff:\n{handoff_body}"
        );
    }

    // The change feed has both the handoff (system) and the agent's page write (agent:<id>).
    let changes = client
        .ok("memory.changes", json!({"company_id": company_id}))
        .await["changes"]
        .clone();
    let changes = changes.as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["author_id"], "system");
    let agent_change = &changes[1];
    assert_eq!(agent_change["author_id"], format!("agent:{agent_id}"));
    assert_eq!(agent_change["author_name"], "Ada");
    assert_eq!(agent_change["message"], "Record note from fake agent");

    // The owner can undo the agent's change through the API.
    let undone = client
        .ok(
            "memory.undo",
            json!({"company_id": company_id, "change_id": agent_change["id"]}),
        )
        .await["change"]
        .clone();
    assert_eq!(undone["author_id"], "user");
    let undo_event = client.event_named("memory.changed").await;
    assert_eq!(undo_event["data"]["change"]["id"], undone["id"]);
    assert_eq!(
        client
            .fails(
                "memory.read",
                json!({"company_id": company_id, "path": "knowledge/fake-agent-note.md"}),
            )
            .await,
        "not_found"
    );

    // Runaway protection: neither the agent's memory write, nor the handoff, nor the undo woke the agent.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let runs = client
        .ok("runs.list", json!({"company_id": company_id}))
        .await["runs"]
        .clone();
    assert_eq!(runs.as_array().unwrap().len(), 1);

    server.stop().await;
}
