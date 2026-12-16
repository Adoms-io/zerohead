//! `zerohead agent …`, the real program, against a test server: the run's tools from the command
//! line, as the run's agent, and only while the run lasts.

#[path = "../../server/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use common::{Client, HoldingAdapter, TestServer, fake_agent, next_run};
use serde_json::{Value, json};
use zerohead_runner::RunSpec;

/// What `zerohead agent …` said: its exit, stdout and stderr.
struct Said {
    ok: bool,
    out: String,
    err: String,
}

/// Runs the real program with this session file (or none) and `input` on stdin.
async fn agent(session: Option<&Path>, args: &[&str], input: &str) -> Said {
    let mut command = Command::new(env!("CARGO_BIN_EXE_zerohead"));
    command
        .arg("agent")
        .args(args)
        .env_remove("ZEROHEAD_AGENT_SESSION")
        .env_remove("ZEROHEAD_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(session) = session {
        command.env("ZEROHEAD_AGENT_SESSION", session);
    }
    let input = input.to_owned();
    let Output {
        status,
        stdout,
        stderr,
    } = tokio::task::spawn_blocking(move || {
        use std::io::Write;
        let mut child = command.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap();
    Said {
        ok: status.success(),
        out: String::from_utf8_lossy(&stdout).into_owned(),
        err: String::from_utf8_lossy(&stderr).into_owned(),
    }
}

/// A company with one agent in a held run on its own task, and the run's session file written
/// the way the runner writes it.
struct Held {
    server: TestServer,
    client: Client,
    company_id: String,
    agent_id: String,
    subordinate_id: String,
    task_id: String,
    spec: RunSpec,
    session: PathBuf,
    _dir: tempfile::TempDir,
}

async fn held() -> Held {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    let agent = json!({"company_id": company_id, "name": "Ada", "title": "Engineer", "adapter": "claude_code", "full_subagent_control": true});
    let agent_id = client.ok("agents.create", agent).await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // A subordinate under Ada with full sub-agent control on, so the gated tools have a target.
    let subordinate = json!({"company_id": company_id, "name": "Bo", "title": "Junior", "adapter": "claude_code", "reports_to": agent_id, "full_subagent_control": true});
    let subordinate_id = client.ok("agents.create", subordinate).await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let task = json!({"company_id": company_id, "title": "Ship it", "assignee_agent_id": agent_id});
    let task_id = client.ok("tasks.create", task).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let spec = next_run(&mut specs).await;
    let mcp = spec.mcp.clone().expect("a run has a tool endpoint");
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session.json");
    std::fs::write(
        &session,
        json!({"url": mcp.url, "token": mcp.token}).to_string(),
    )
    .unwrap();
    Held {
        server,
        client,
        company_id,
        agent_id,
        subordinate_id,
        task_id,
        spec,
        session,
        _dir: dir,
    }
}

#[tokio::test]
async fn without_a_session_it_says_it_works_only_inside_a_run() {
    let said = agent(None, &["tools"], "").await;
    assert!(!said.ok);
    assert!(
        said.err.contains("works only inside a zerohead run"),
        "{}",
        said.err
    );
    let missing = tempfile::tempdir().unwrap();
    let said = agent(Some(&missing.path().join("gone.json")), &["tasks"], "").await;
    assert!(!said.ok);
    assert!(
        said.err.contains("removed when the run ends"),
        "{}",
        said.err
    );
}

/// A session file that names an endpoint off this computer over plain `http` is refused before
/// anything is sent, and the token is never printed.
#[tokio::test]
async fn a_session_naming_another_endpoint_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let session = dir.path().join("session.json");
    let token = format!("made-up-{}", std::process::id());
    // A closed loopback port and a documentation address: neither is ever contacted.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    for url in [
        format!("http://127.0.0.1:{port}/elsewhere"),
        "http://192.0.2.10:4100/mcp".to_owned(),
    ] {
        std::fs::write(&session, json!({"url": url, "token": token}).to_string()).unwrap();
        let said = agent(Some(&session), &["tools"], "").await;
        assert!(!said.ok);
        assert!(
            said.err.contains("not zerohead's on this computer"),
            "{url}: {}",
            said.err
        );
        assert!(!said.err.contains(&token) && !said.out.contains(&token));
    }
}

#[tokio::test]
async fn tools_and_call_work_as_the_agent_and_a_refusal_is_the_tools_words() {
    let mut held = held().await;
    let session = Some(held.session.as_path());

    let said = agent(session, &["tools"], "").await;
    assert!(said.ok, "{}", said.err);
    for tool in [
        "task_comment",
        "memory_write",
        "approval_request",
        "set_my_instructions",
    ] {
        assert!(
            said.out.lines().any(|line| line.starts_with(tool)),
            "{tool} in:\n{}",
            said.out
        );
    }

    let arguments = json!({"task_id": held.task_id}).to_string();
    let said = agent(session, &["call", "task_get", "--json", &arguments], "").await;
    assert!(said.ok, "{}", said.err);
    assert!(said.out.contains("Ship it"), "{}", said.out);

    // From stdin, and from a file.
    let said = agent(session, &["call", "task_get", "-"], &arguments).await;
    assert!(said.ok && said.out.contains("Ship it"), "{}", said.err);
    let file = held._dir.path().join("arguments.json");
    std::fs::write(&file, &arguments).unwrap();
    let said = agent(
        session,
        &["call", "task_get", "--json-file", file.to_str().unwrap()],
        "",
    )
    .await;
    assert!(said.ok && said.out.contains("Ship it"), "{}", said.err);

    // The tool refuses: its words, and a failure.
    let said = agent(
        session,
        &[
            "call",
            "task_get",
            "--json",
            r#"{"task_id":"no-such-task"}"#,
        ],
        "",
    )
    .await;
    assert!(!said.ok);
    assert!(!said.err.trim().is_empty());
    // A tool the server does not have.
    let said = agent(session, &["call", "no_such_tool"], "").await;
    assert!(!said.ok);
    assert!(said.err.contains("unknown tool"), "{}", said.err);

    // Every call is on the record as the agent's, under the run.
    let activity = held
        .client
        .ok("activity.list", json!({"company_id": held.company_id}))
        .await["activity"]
        .clone();
    let entry = activity
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["action"] == "tool.task_get")
        .expect("the call is in the activity log");
    assert_eq!(entry["details"]["run_id"], held.spec.run_id);
    assert_eq!(
        entry["actor"],
        format!("agent:{}", held.agent_id),
        "{entry}"
    );
    held.server.stop().await;
}

#[tokio::test]
async fn each_short_form_calls_its_tool() {
    let mut held = held().await;
    let session = Some(held.session.as_path());
    let task = held.task_id.clone();

    let said = agent(session, &["tasks"], "").await;
    assert!(said.ok && said.out.contains("Ship it"), "{}", said.err);
    let said = agent(session, &["task", "show", &task], "").await;
    assert!(said.ok && said.out.contains("Ship it"), "{}", said.err);
    let said = agent(session, &["task", "comment", &task, "Halfway there."], "").await;
    assert!(said.ok, "{}", said.err);
    let said = agent(session, &["task", "status", &task, "in_progress"], "").await;
    assert!(said.ok, "{}", said.err);
    // `task assign` reaches `task_assign`, which refuses a task not given to a team.
    let said = agent(session, &["task", "assign", &task, "nobody"], "").await;
    assert!(
        !said.ok && said.err.contains("is not given to a team"),
        "{}",
        said.err
    );
    let said = agent(
        session,
        &[
            "task",
            "create",
            "--title",
            "Write the docs",
            "--description",
            "For the CLI",
            "--priority",
            "low",
            "--parent",
            &task,
            "--workspace-mode",
            "in_place",
        ],
        "",
    )
    .await;
    assert!(said.ok, "{}", said.err);
    let created: Value = serde_json::from_str(&said.out).unwrap();
    assert_eq!(created["workspace_mode"], "in_place");

    let said = agent(
        session,
        &[
            "task",
            "update",
            created["id"].as_str().unwrap(),
            "--title",
            "Write CLI docs",
            "--priority",
            "high",
        ],
        "",
    )
    .await;
    assert!(
        said.ok && said.out.contains("Write CLI docs"),
        "{}",
        said.err
    );

    let said = agent(session, &["task", "below"], "").await;
    assert!(said.ok && said.out.contains("\"tasks\""), "{}", said.err);
    let said = agent(session, &["agents"], "").await;
    assert!(said.ok && said.out.contains("\"agents\""), "{}", said.err);
    let said = agent(session, &["teams"], "").await;
    assert!(said.ok && said.out.contains("\"teams\""), "{}", said.err);
    let said = agent(session, &["projects"], "").await;
    assert!(said.ok && said.out.contains("\"projects\""), "{}", said.err);
    let said = agent(session, &["runs", "--limit", "5"], "").await;
    assert!(said.ok && said.out.contains("\"runs\""), "{}", said.err);

    // Full sub-agent control short forms reach their gated MCP tools.
    let sub = held.subordinate_id.clone();
    let said = agent(session, &["agent", &sub], "").await;
    assert!(said.ok && said.out.contains("Bo"), "{}", said.err);
    let said = agent(session, &["agent-grants", "list", &sub], "").await;
    assert!(said.ok && said.out.contains("\"grants\""), "{}", said.err);
    let said = agent(session, &["budget", "list"], "").await;
    assert!(said.ok && said.out.contains("\"budgets\""), "{}", said.err);
    let said = agent(session, &["skills"], "").await;
    assert!(said.ok, "{}", said.err);
    // A run of the subordinate: `run show` and `run cancel` on it.
    let said = agent(session, &["run", "show", "no-such-run"], "").await;
    assert!(!said.ok, "{}", said.out);
    let said = agent(session, &["run", "cancel", "no-such-run"], "").await;
    assert!(!said.ok, "{}", said.out);
    // The company's own budget is out of reach: `budget set` on no agent or team is refused.
    let said = agent(session, &["budget", "set", "--limit", "10000000"], "").await;
    assert!(!said.ok, "{}", said.out);

    // Routine short forms: create (daily), list, update (weekdays), pause, resume, run-now, delete.
    let said = agent(
        session,
        &[
            "routine",
            "create",
            "--title",
            "Morning check",
            "--instructions",
            "Check inbox",
            "--daily",
            "09:00",
            "--time-zone",
            "UTC",
            "--notify",
            "only_when_needed",
        ],
        "",
    )
    .await;
    assert!(said.ok, "{}", said.err);
    let created_routine: Value = serde_json::from_str(&said.out).unwrap();
    let routine_id = created_routine["routine"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(created_routine["routine"]["title"], "Morning check");
    assert_eq!(created_routine["routine"]["notify"], "only_when_needed");

    let said = agent(session, &["routines"], "").await;
    assert!(
        said.ok && said.out.contains(&routine_id),
        "{} / {}",
        said.out,
        said.err
    );
    let said = agent(
        session,
        &[
            "routine",
            "update",
            &routine_id,
            "--title",
            "Weekday check",
            "--weekdays",
            "mon,wed,fri",
            "--at",
            "10:15",
        ],
        "",
    )
    .await;
    assert!(
        said.ok && said.out.contains("Weekday check"),
        "{}",
        said.err
    );
    let said = agent(session, &["routine", "pause", &routine_id], "").await;
    assert!(
        said.ok && said.out.contains("\"paused\":true"),
        "{}",
        said.err
    );
    let said = agent(session, &["routine", "resume", &routine_id], "").await;
    assert!(
        said.ok && said.out.contains("\"paused\":false"),
        "{}",
        said.err
    );
    let said = agent(session, &["routine", "run-now", &routine_id], "").await;
    assert!(said.ok && said.out.contains("\"task\""), "{}", said.err);
    let said = agent(session, &["routine", "delete", &routine_id], "").await;
    assert!(
        said.ok && said.out.contains("\"deleted\":true"),
        "{}",
        said.err
    );

    // Connector & trigger short forms reach their MCP tools cleanly.
    let said = agent(session, &["connectors"], "").await;
    assert!(
        said.ok && said.out.contains("\"connectors\""),
        "{}",
        said.err
    );
    let said = agent(session, &["triggers"], "").await;
    assert!(said.ok && said.out.contains("\"triggers\""), "{}", said.err);
    let said = agent(session, &["trigger", "events", "--limit", "5"], "").await;
    assert!(said.ok && said.out.contains("\"events\""), "{}", said.err);
    let said = agent(session, &["trigger", "types", "no-such-conn"], "").await;
    assert!(
        !said.ok && said.err.contains("do not have access"),
        "{}",
        said.err
    );
    let said = agent(
        session,
        &[
            "trigger",
            "create",
            "--connector",
            "no-such-conn",
            "--slug",
            "GMAIL_NEW_GMAIL_MESSAGE",
            "--config",
            r#"{"labelIds":"INBOX"}"#,
            "--rule",
            "record",
        ],
        "",
    )
    .await;
    assert!(
        !said.ok && said.err.contains("do not have access"),
        "{}",
        said.err
    );
    let said = agent(
        session,
        &["trigger", "update", "no-such-trigger", "--paused", "true"],
        "",
    )
    .await;
    assert!(!said.ok, "{}", said.out);
    let said = agent(session, &["trigger", "delete", "no-such-trigger"], "").await;
    assert!(!said.ok, "{}", said.out);

    let said = agent(
        session,
        &["memory", "write", "knowledge/cli.md", "--file", "-"],
        "# The CLI\n\nAgents can use it.\n",
    )
    .await;
    assert!(said.ok, "{}", said.err);
    let said = agent(session, &["memory", "read", "knowledge/cli.md"], "").await;
    assert!(
        said.ok && said.out.contains("Agents can use it."),
        "{}",
        said.err
    );
    let said = agent(session, &["memory", "list", "knowledge"], "").await;
    assert!(
        said.ok && said.out.contains("knowledge/cli.md"),
        "{}",
        said.out
    );
    let said = agent(session, &["memory", "search", "Agents"], "").await;
    assert!(said.ok, "{}", said.err);

    // Only during an introduction task: refused here, in the tool's words.
    let said = agent(
        session,
        &["instructions", "set", "--file", "-"],
        "Be brief.",
    )
    .await;
    assert!(!said.ok);
    assert!(said.err.contains("introduction"), "{}", said.err);
    // No such approval: refused.
    let said = agent(session, &["approval", "run", "no-such-approval"], "").await;
    assert!(!said.ok, "{}", said.out);
    let said = agent(
        session,
        &[
            "approval",
            "request",
            "--title",
            "Ship on Friday?",
            "--details",
            "The docs are done.",
            "--task",
            &task,
        ],
        "",
    )
    .await;
    assert!(said.ok, "{}", said.err);

    // What the short forms did is there, as the agent's.
    let params = json!({"company_id": held.company_id, "task_id": task});
    let comments = held.client.ok("tasks.comments", params).await["comments"].clone();
    assert_eq!(comments[0]["body"], "Halfway there.");
    assert_eq!(comments[0]["author"], format!("agent:{}", held.agent_id));
    let tasks = held
        .client
        .ok("tasks.list", json!({"company_id": held.company_id}))
        .await["tasks"]
        .clone();
    assert!(
        tasks.as_array().unwrap().iter().any(|t| {
            t["title"] == "Write CLI docs"
                && t["priority"] == "high"
                && t["workspace_mode"] == "in_place"
                && t["parent_task_id"] == json!(task)
        }),
        "{tasks}"
    );
    let approvals = held
        .client
        .ok("approvals.list", json!({"company_id": held.company_id}))
        .await["approvals"]
        .clone();
    assert_eq!(approvals[0]["title"], "Ship on Friday?", "{approvals}");
    held.server.stop().await;
}

#[tokio::test]
async fn a_session_of_a_run_that_ended_is_refused() {
    let mut held = held().await;
    let said = agent(Some(&held.session), &["tasks"], "").await;
    assert!(said.ok, "{}", said.err);
    held.client
        .ok("events.subscribe", json!({"company_id": held.company_id}))
        .await;
    held.client
        .ok(
            "runs.cancel",
            json!({"company_id": held.company_id, "run_id": held.spec.run_id}),
        )
        .await;
    held.client.event_named("run.finished").await;
    let said = agent(Some(&held.session), &["tasks"], "").await;
    assert!(!said.ok);
    assert!(said.err.contains("has ended"), "{}", said.err);
    held.server.stop().await;
}

/// The whole way: the fake agent, started by the real Claude Code adapter, runs `zerohead agent
/// task comment` as a child process. The comment is the agent's, on the record like the tool's,
/// and the session file is gone when the run ends.
#[tokio::test]
async fn an_agent_comments_through_the_cli_during_its_run() {
    let server = TestServer::start_with(|config| {
        config.engine.zerohead_bin = Some(PathBuf::from(env!("CARGO_BIN_EXE_zerohead")));
    })
    .await;
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    let report = server.dir.path().join("report.json");
    let mut config = fake_agent("use_cli");
    config["env"]["ZEROHEAD_FAKE_REPORT"] = json!(report);
    let agent = json!({
        "company_id": company_id, "name": "Ada", "title": "Engineer",
        "adapter": "claude_code", "adapter_config": config,
    });
    let agent_id = client.ok("agents.create", agent).await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let task = json!({"company_id": company_id, "title": "Ship it", "assignee_agent_id": agent_id});
    let task_id = client.ok("tasks.create", task).await["task"]["id"].clone();
    let finished = client.event_named("run.finished").await;
    let run = &finished["data"]["run"];
    assert_eq!(run["status"], "succeeded", "{finished}");
    assert_eq!(run["result_text"], "Comment added.", "{finished}");

    let params = json!({"company_id": company_id, "task_id": task_id});
    let comments = client.ok("tasks.comments", params).await["comments"].clone();
    assert_eq!(comments[0]["body"], "Commented through the zerohead CLI.");
    assert_eq!(comments[0]["author"], format!("agent:{agent_id}"));
    let activity = client
        .ok("activity.list", json!({"company_id": company_id}))
        .await["activity"]
        .clone();
    let entry = activity
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["action"] == "tool.task_comment")
        .expect("the same entry as the tool's");
    assert_eq!(entry["details"]["run_id"], run["id"]);
    assert_eq!(entry["details"]["ok"], true);
    assert_eq!(entry["entity_id"], task_id);

    let info: Value = serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
    let session = PathBuf::from(info["session_path"].as_str().unwrap());
    assert!(!session.exists(), "the session file is gone after the run");
    server.stop().await;
}
