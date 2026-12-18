//! The agent tool endpoint: who may call it and when, and the rules of design section 6.

mod common;

use common::{Client, HoldingAdapter, TestServer, next_run, post, post_text};
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;
use zerohead_runner::RunSpec;

#[tokio::test]
async fn missing_mcp_bearer_uses_the_http_error_envelope() {
    let server = TestServer::start().await;
    let (status, body) = post_text(&server.url("/mcp"), None, "{}".into()).await;
    assert_eq!(status, 401);
    let value: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(value["error"]["code"], "unauthenticated");
    assert!(value["error"]["message"].as_str().is_some());
    server.stop().await;
}

/// A company with this org tree, each agent in a held run with its own task:
///
/// ```text
/// Boss ── Worker ── Junior        Peer
/// ```
struct Org {
    server: TestServer,
    client: Client,
    specs: UnboundedReceiver<RunSpec>,
    company_id: String,
    agents: Vec<Member>,
}

struct Member {
    name: &'static str,
    id: Value,
    /// The agent's own task.
    task: Value,
    /// The tool endpoint token of the agent's run.
    token: String,
}

async fn org() -> Org {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 4;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();

    let mut agents: Vec<Member> = Vec::new();
    for (name, boss) in [
        ("Boss", None),
        ("Worker", Some(0)),
        ("Junior", Some(1)),
        ("Peer", None),
    ] {
        let reports_to = boss.map(|index: usize| agents[index].id.clone());
        let agent = json!({
            "company_id": company_id,
            "name": name,
            "title": "Engineer",
            "adapter": "claude_code",
            "reports_to": reports_to,
        });
        let id = client.ok("agents.create", agent).await["agent"]["id"].clone();
        let task = json!({"company_id": company_id, "title": format!("{name}'s task"), "assignee_agent_id": id});
        let task = client.ok("tasks.create", task).await["task"].clone();
        let spec = next_run(&mut specs).await;
        assert!(
            spec.prompt.contains(&format!("You are {name},")),
            "{}",
            spec.prompt
        );
        agents.push(Member {
            name,
            id,
            task,
            token: spec.mcp.unwrap().token,
        });
    }
    Org {
        server,
        client,
        specs,
        company_id,
        agents,
    }
}

impl Org {
    fn member(&self, name: &str) -> &Member {
        self.agents
            .iter()
            .find(|member| member.name == name)
            .unwrap()
    }

    fn member_mut(&mut self, name: &str) -> &mut Member {
        self.agents
            .iter_mut()
            .find(|member| member.name == name)
            .unwrap()
    }

    fn url(&self) -> String {
        self.server.url("/mcp")
    }

    /// Calls a tool as the agent and returns `Ok(text)` or, when the tool refused, `Err(text)`.
    async fn tool(&self, agent: &str, name: &str, arguments: Value) -> Result<String, String> {
        let token = &self.member(agent).token;
        let (status, body) = rpc(
            &self.url(),
            Some(token),
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )
        .await;
        assert_eq!(
            status, 200,
            "a refused tool call is still an answered request"
        );
        let result = &body["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("the tool call produced no text: {body}"))
            .to_owned();
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }

    async fn task(&mut self, task: &Value) -> Value {
        let params = json!({"company_id": self.company_id, "task_id": task["id"]});
        self.client.ok("tasks.get", params).await["task"].clone()
    }

    async fn comments(&mut self, task: &Value) -> Vec<Value> {
        let params = json!({"company_id": self.company_id, "task_id": task["id"]});
        self.client.ok("tasks.comments", params).await["comments"]
            .as_array()
            .unwrap()
            .clone()
    }
}

/// One JSON-RPC request to the tool endpoint.
async fn rpc(url: &str, token: Option<&str>, method: &str, params: Value) -> (u16, Value) {
    post(
        url,
        token,
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}),
    )
    .await
}

#[tokio::test]
async fn the_endpoint_works_only_with_the_token_of_an_active_run() {
    let mut org = org().await;
    let url = org.url();
    let boss_token = org.member("Boss").token.clone();
    let boss_task = org.member("Boss").task.clone();

    // No token, a made-up token, and a device token (agents never get one) are all refused.
    let device_token = org.server.pair("Sneaky").await;
    for token in [None, Some("made-up"), Some(device_token.as_str())] {
        let (status, _) = rpc(&url, token, "tools/list", json!({})).await;
        assert_eq!(status, 401, "{token:?}");
    }

    // With the run's token the MCP handshake and the tool list work.
    let (status, hello) = rpc(&url, Some(&boss_token), "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}})).await;
    assert_eq!(status, 200);
    assert_eq!(
        (&hello["jsonrpc"], &hello["id"]),
        (&json!("2.0"), &json!(1))
    );
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(hello["result"]["serverInfo"]["name"], "zerohead");
    assert!(hello["result"]["capabilities"]["tools"].is_object());
    let notification = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(
        post_text(&url, Some(&boss_token), notification.to_string()).await,
        (202, String::new())
    );
    let (_, tools) = rpc(&url, Some(&boss_token), "tools/list", json!({})).await;
    let tool_names: Vec<_> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_names,
        [
            "task_get",
            "task_list_mine",
            "task_list_below",
            "task_comment",
            "task_set_status",
            "task_create",
            "task_update",
            "agent_list",
            "team_list",
            "project_list",
            "run_list_recent",
            "memory_search",
            "memory_list",
            "memory_read",
            "memory_write",
            "people_resolve",
            "approval_request",
            "approval_run",
            "set_my_instructions",
            "hire_agent",
            "agent_update",
            "move_to_team",
            "task_assign",
            "team_create",
            "team_update",
            "team_delete",
            "agent_pause",
            "agent_resume",
            "agent_archive",
            "agent_restore",
            "delete_agent",
            "flag_for_owner",
            "report_up",
            "attach_media",
            "routine_list",
            "routine_create",
            "routine_update",
            "routine_pause",
            "routine_resume",
            "routine_delete",
            "routine_run_now",
            "connector_list",
            "trigger_types",
            "trigger_list",
            "trigger_create",
            "trigger_update",
            "trigger_delete",
            "trigger_events",
        ]
    );
    assert_eq!(
        rpc(&url, Some(&boss_token), "ping", json!({})).await.1["result"],
        json!({})
    );

    // Protocol faults are JSON-RPC errors.
    assert_eq!(
        rpc(&url, Some(&boss_token), "resources/list", json!({}))
            .await
            .1["error"]["code"],
        -32601
    );
    assert_eq!(
        rpc(
            &url,
            Some(&boss_token),
            "tools/call",
            json!({"name": "rm_rf", "arguments": {}})
        )
        .await
        .1["error"]["code"],
        -32602
    );
    assert_eq!(
        post_text(&url, Some(&boss_token), "not json".into())
            .await
            .0,
        400
    );

    // The token dies with the run.
    assert!(
        org.tool("Boss", "task_get", json!({"task_id": boss_task["id"]}))
            .await
            .is_ok()
    );
    let run_id = org.task(&boss_task).await["checkout_run_id"].clone();
    org.client
        .ok("events.subscribe", json!({"company_id": org.company_id}))
        .await;
    org.client
        .ok(
            "runs.cancel",
            json!({"company_id": org.company_id, "run_id": run_id}),
        )
        .await;
    org.client.event_named("run.finished").await;
    let (status, _) = rpc(&url, Some(&boss_token), "tools/list", json!({})).await;
    assert_eq!(status, 401, "the run is over, so its token no longer works");
    let (status, _) = rpc(
        &url,
        Some(&org.member("Worker").token),
        "tools/list",
        json!({}),
    )
    .await;
    assert_eq!(status, 200, "other runs are not affected");
    org.server.stop().await;
}

#[tokio::test]
async fn an_agent_reaches_only_tasks_in_its_own_part_of_the_tree() {
    let mut org = org().await;
    let task_of = |org: &Org, name: &str| org.member(name).task.clone();
    let unassigned = json!({"company_id": org.company_id, "title": "Nobody's"});
    let unassigned = org.client.ok("tasks.create", unassigned).await["task"].clone();

    // Reading: itself and everyone below, at any depth. Not peers, not bosses, not unassigned.
    for (agent, owner, allowed) in [
        ("Boss", "Boss", true),
        ("Boss", "Worker", true),
        ("Boss", "Junior", true),
        ("Boss", "Peer", false),
        ("Worker", "Junior", true),
        ("Worker", "Boss", false),
        ("Junior", "Worker", false),
        ("Peer", "Boss", false),
    ] {
        let task = task_of(&org, owner);
        let read = org
            .tool(agent, "task_get", json!({"task_id": task["id"]}))
            .await;
        assert_eq!(
            read.is_ok(),
            allowed,
            "{agent} reading {owner}'s task: {read:?}"
        );
        if let Ok(text) = read {
            let read: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(read["task"]["id"], task["id"]);
            assert!(read["comments"].is_array() && read["blocked_by"].is_array());
        }
    }
    let read = org
        .tool("Boss", "task_get", json!({"task_id": unassigned["id"]}))
        .await;
    assert!(read.unwrap_err().contains("not assigned to you"));
    let read = org
        .tool("Boss", "task_get", json!({"task_id": "no-such-task"}))
        .await;
    assert!(read.unwrap_err().contains("not found"));

    // Changing follows the same line.
    let peers = task_of(&org, "Peer");
    let refused = org
        .tool(
            "Boss",
            "task_comment",
            json!({"task_id": peers["id"], "body": "hi"}),
        )
        .await;
    assert!(refused.is_err());
    let refused = org
        .tool(
            "Boss",
            "task_set_status",
            json!({"task_id": peers["id"], "status": "cancelled"}),
        )
        .await;
    assert!(refused.is_err());
    assert!(org.comments(&peers).await.is_empty());
    assert_eq!(
        org.task(&peers).await["status"],
        "todo",
        "the refused call changed nothing"
    );

    let workers = task_of(&org, "Worker");
    org.tool(
        "Boss",
        "task_comment",
        json!({"task_id": workers["id"], "body": "How is it going?"}),
    )
    .await
    .unwrap();
    org.tool(
        "Boss",
        "task_set_status",
        json!({"task_id": workers["id"], "status": "in_review"}),
    )
    .await
    .unwrap();
    let comments = org.comments(&workers).await;
    assert_eq!(
        comments[0]["author"],
        format!("agent:{}", org.member("Boss").id.as_str().unwrap())
    );
    assert_eq!(org.task(&workers).await["status"], "in_review");

    // An agent's list is its own open tasks.
    let mine = org
        .tool("Worker", "task_list_mine", json!({}))
        .await
        .unwrap();
    let mine: Value = serde_json::from_str(&mine).unwrap();
    assert_eq!(mine.as_array().unwrap().len(), 1);
    assert_eq!(mine[0]["id"], workers["id"]);
    org.tool(
        "Worker",
        "task_set_status",
        json!({"task_id": workers["id"], "status": "done"}),
    )
    .await
    .unwrap();
    assert_eq!(
        org.tool("Worker", "task_list_mine", json!({}))
            .await
            .unwrap(),
        "[]",
        "done tasks drop off"
    );
    let done = org
        .tool("Worker", "task_list_mine", json!({"status": "done"}))
        .await
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&done).unwrap()[0]["id"],
        workers["id"]
    );

    // Bad arguments are refused calls, not crashes.
    assert!(
        org.tool("Worker", "task_get", json!({}))
            .await
            .unwrap_err()
            .contains("bad arguments")
    );
    let bad_status = org
        .tool(
            "Worker",
            "task_set_status",
            json!({"task_id": workers["id"], "status": "finished"}),
        )
        .await;
    assert!(bad_status.unwrap_err().contains("unknown status"));
    org.server.stop().await;
}

#[tokio::test]
async fn a_task_with_open_blockers_cannot_be_set_to_done() {
    let mut org = org().await;
    let task = org.member("Worker").task.clone();
    let blocker = json!({"company_id": org.company_id, "title": "Design first"});
    let blocker = org.client.ok("tasks.create", blocker).await["task"].clone();
    let block =
        json!({"company_id": org.company_id, "task_id": task["id"], "blocked_by": [blocker["id"]]});
    org.client.ok("tasks.update", block).await;

    let done = json!({"task_id": task["id"], "status": "done"});
    let refused = org
        .tool("Worker", "task_set_status", done.clone())
        .await
        .unwrap_err();
    assert!(
        refused.contains("open blockers") && refused.contains("Design first"),
        "{refused}"
    );
    assert_eq!(org.task(&task).await["status"], "todo");

    // Other statuses are fine while blocked.
    org.tool(
        "Worker",
        "task_set_status",
        json!({"task_id": task["id"], "status": "blocked"}),
    )
    .await
    .unwrap();
    assert_eq!(org.task(&task).await["status"], "blocked");

    // Once the blocker closes, the task can be done.
    let close =
        json!({"company_id": org.company_id, "task_id": blocker["id"], "status": "cancelled"});
    org.client.ok("tasks.update", close).await;
    let answer = org.tool("Worker", "task_set_status", done).await.unwrap();
    assert_eq!(answer, format!("Task #{} is now done.", task["number"]));
    assert_eq!(org.task(&task).await["status"], "done");
    org.server.stop().await;
}

#[tokio::test]
async fn task_create_assigns_only_to_the_agent_itself_or_a_direct_report() {
    let mut org = org().await;
    let id_of = |org: &Org, name: &str| org.member(name).id.clone();
    let boss_task = org.member("Boss").task.clone();

    // By default the new task is the agent's own.
    let own = org.tool("Boss", "task_create", json!({"title": "Plan the week", "priority": "high", "parent_task_id": boss_task["id"]})).await.unwrap();
    let own: Value = serde_json::from_str(&own).unwrap();
    assert_eq!(own["assignee_agent_id"], id_of(&org, "Boss"));
    let own = org.task(&own).await;
    assert_eq!(
        own["created_by"],
        format!("agent:{}", id_of(&org, "Boss").as_str().unwrap())
    );
    assert_eq!(
        (&own["priority"], &own["parent_task_id"]),
        (&json!("high"), &boss_task["id"])
    );

    // A direct report can be given work.
    let delegated = org
        .tool(
            "Boss",
            "task_create",
            json!({"title": "Write the report", "assignee_agent_id": id_of(&org, "Worker")}),
        )
        .await
        .unwrap();
    let delegated: Value = serde_json::from_str(&delegated).unwrap();
    assert_eq!(delegated["assignee_agent_id"], id_of(&org, "Worker"));

    // Nobody else can be.
    for (agent, assignee) in [
        ("Boss", "Junior"),
        ("Boss", "Peer"),
        ("Worker", "Boss"),
        ("Junior", "Worker"),
    ] {
        let refused = org
            .tool(
                agent,
                "task_create",
                json!({"title": "Do my work", "assignee_agent_id": id_of(&org, assignee)}),
            )
            .await;
        assert!(
            refused.unwrap_err().contains("direct reports"),
            "{agent} assigning to {assignee}"
        );
    }
    let ghost = org
        .tool(
            "Boss",
            "task_create",
            json!({"title": "x", "assignee_agent_id": "nobody"}),
        )
        .await;
    assert!(ghost.is_err());
    let foreign_parent = org
        .tool(
            "Boss",
            "task_create",
            json!({"title": "x", "parent_task_id": org.member("Peer").task["id"]}),
        )
        .await;
    assert!(
        foreign_parent.is_err(),
        "a parent outside the agent's part of the tree"
    );
    assert!(
        org.tool("Boss", "task_create", json!({"title": "  "}))
            .await
            .is_err()
    );

    let all = org
        .client
        .ok("tasks.list", json!({"company_id": org.company_id}))
        .await["tasks"]
        .clone();
    assert_eq!(
        all.as_array().unwrap().len(),
        6,
        "four first tasks plus the two that were allowed"
    );

    // The report is woken for its new task once its current run ends (and that run's token is
    // dead from then on, so this comes last).
    let workers_run = org.task(&org.member("Worker").task.clone()).await["checkout_run_id"].clone();
    org.client
        .ok(
            "runs.cancel",
            json!({"company_id": org.company_id, "run_id": workers_run}),
        )
        .await;
    let woken = next_run(&mut org.specs).await;
    assert!(
        woken.prompt.contains("Write the report"),
        "{}",
        woken.prompt
    );
    org.server.stop().await;
}

#[tokio::test]
async fn every_tool_call_is_recorded_with_its_run() {
    let mut org = org().await;
    let boss = org.member("Boss");
    let (boss_id, boss_task) = (boss.id.clone(), boss.task.clone());
    let peers_task = org.member("Peer").task.clone();
    let run_id = org.task(&boss_task).await["checkout_run_id"].clone();

    org.tool("Boss", "task_list_mine", json!({})).await.unwrap();
    org.tool(
        "Boss",
        "task_comment",
        json!({"task_id": boss_task["id"], "body": "Started."}),
    )
    .await
    .unwrap();
    org.tool("Boss", "task_get", json!({"task_id": peers_task["id"]}))
        .await
        .unwrap_err();

    let params = json!({"company_id": org.company_id, "limit": 4});
    let activity = org.client.ok("activity.list", params).await["activity"].clone();
    let calls: Vec<&Value> = activity
        .as_array()
        .unwrap()
        .iter()
        .filter(|entry| entry["action"].as_str().unwrap().starts_with("tool."))
        .collect();
    let actions: Vec<_> = calls
        .iter()
        .map(|entry| entry["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        ["tool.task_get", "tool.task_comment", "tool.task_list_mine"],
        "newest first"
    );
    for call in &calls {
        assert_eq!(
            call["actor"],
            format!("agent:{}", boss_id.as_str().unwrap())
        );
        assert_eq!(call["details"]["run_id"], run_id);
    }
    // the refused call is on the record as refused
    assert_eq!(
        (&calls[0]["details"]["ok"], &calls[0]["entity_id"]),
        (&json!(false), &peers_task["id"])
    );
    assert!(
        calls[0]["details"]["error"]
            .as_str()
            .unwrap()
            .contains("not assigned to you")
    );
    assert_eq!(
        (&calls[1]["details"]["ok"], &calls[1]["entity_id"]),
        (&json!(true), &boss_task["id"])
    );
    assert_eq!(
        (&calls[2]["entity_type"], &calls[2]["entity_id"]),
        (&json!("agent"), &boss_id)
    );

    // The agent's own comment did not wake it: its run is still the only one it has had.
    let runs = org
        .client
        .ok(
            "runs.list",
            json!({"company_id": org.company_id, "agent_id": boss_id}),
        )
        .await["runs"]
        .clone();
    assert_eq!(runs.as_array().unwrap().len(), 1);
    org.server.stop().await;
}

#[tokio::test]
async fn memory_tools_enforce_trust_paths_and_log_activity_without_waking() {
    let mut org = org().await;
    let company_id = org.company_id.clone();
    org.client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    // Make Junior a low-trust agent; Boss stays trusted (default).
    let junior_id = org.member("Junior").id.clone();
    org.client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": junior_id, "trust": "low"}),
        )
        .await;
    org.client.event_named("agent.updated").await;

    // Trusted agent writes directly, emits memory.changed, and can search/list/read it.
    let boss_id = org.member("Boss").id.as_str().unwrap().to_owned();
    let boss_run_id = org.task(&org.member("Boss").task.clone()).await["checkout_run_id"].clone();
    let written = org
        .tool(
            "Boss",
            "memory_write",
            json!({
                "path": "decisions/database.md",
                "content": "# Database\n\nUse SQLite with WAL mode.\n",
                "message": "Record database choice",
            }),
        )
        .await
        .unwrap();
    let written: Value = serde_json::from_str(&written).unwrap();
    assert_eq!(written["status"], "committed");
    assert_eq!(written["change"]["author_id"], format!("agent:{boss_id}"));
    assert_eq!(written["change"]["author_name"], "Boss");

    let changed_event = org.client.event_named("memory.changed").await;
    assert_eq!(
        changed_event["data"]["change"]["id"],
        written["change"]["id"]
    );

    let listed = org
        .tool("Boss", "memory_list", json!({"folder": "decisions"}))
        .await
        .unwrap();
    let listed: Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(listed["pages"].as_array().unwrap().len(), 1);
    assert_eq!(listed["pages"][0]["path"], "decisions/database.md");

    let read = org
        .tool(
            "Boss",
            "memory_read",
            json!({"path": "decisions/database.md"}),
        )
        .await
        .unwrap();
    let read: Value = serde_json::from_str(&read).unwrap();
    assert_eq!(read["page"]["title"], "Database");
    assert!(
        read["page"]["content"]
            .as_str()
            .unwrap()
            .contains("WAL mode")
    );

    let found = org
        .tool(
            "Boss",
            "memory_search",
            json!({"query": "SQLite", "limit": 5}),
        )
        .await
        .unwrap();
    let found: Value = serde_json::from_str(&found).unwrap();
    assert_eq!(found["hits"][0]["path"], "decisions/database.md");

    // Low-trust agent writes become proposals and are NOT committed.
    let proposed = org
        .tool(
            "Junior",
            "memory_write",
            json!({
                "path": "skills/deploy.md",
                "content": "# Deploy\n\nRun cargo test first.\n",
                "message": "Propose deploy skill",
            }),
        )
        .await
        .unwrap();
    let proposed: Value = serde_json::from_str(&proposed).unwrap();
    assert_eq!(proposed["status"], "pending_approval");
    assert!(
        proposed["message"]
            .as_str()
            .unwrap()
            .contains("waiting for the owner's approval"),
        "{proposed}"
    );
    let proposal_event = org.client.event_named("memory.proposal_created").await;
    assert_eq!(
        proposal_event["data"]["proposal"]["id"],
        proposed["proposal_id"]
    );
    assert_eq!(
        proposal_event["data"]["proposal"]["path"],
        "skills/deploy.md"
    );
    assert!(
        org.tool("Boss", "memory_read", json!({"path": "skills/deploy.md"}))
            .await
            .is_err(),
        "a proposal must not be committed before approval"
    );
    let proposal_search: Value = serde_json::from_str(
        &org.tool("Boss", "memory_search", json!({"query": "deploy"}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        proposal_search["hits"],
        json!([]),
        "unapproved proposal must not appear in search"
    );

    // Agents cannot write under handoffs/ (trusted or low) and bad paths are rejected.
    for (agent, path) in [
        ("Boss", "handoffs/task-1.md"),
        ("Junior", "handoffs/task-1.md"),
        ("Boss", "handoffs/sub/x.md"),
        ("Boss", "handoffs//x.md"),
        ("Boss", r"handoffs\x.md"),
        ("Boss", r"handoffs/x.md\"),
        ("Boss", "/handoffs/x.md"),
        ("Boss", "//handoffs/x.md"),
        ("Boss", "handoffs/../handoffs/x.md"),
        ("Boss", "handoffs/./x.md"),
        ("Boss", "handoffs/x.md."),
        ("Boss", "handoffs/x.md "),
        ("Boss", "handoffs/x.md..."),
        ("Boss", "handoffs/x.md\n"),
        ("Boss", "handoffs/CON.md"),
        ("Boss", "Handoffs/x.md"),
        ("Boss", "HANDOFFS/x.md"),
        ("Boss", "./handoffs/x.md"),
        ("Boss", "decisions/../handoffs/x.md"),
        ("Boss", "knowledge/../../handoffs/x.md"),
        ("Boss", " handoffs/x.md"),
        ("Boss", "handoffs /x.md"),
        ("Boss", "h\u{0430}ndoffs/x.md"),
        ("Boss", "../outside.md"),
        ("Boss", "outside/page.md"),
        ("Boss", "decisions/not-markdown.txt"),
    ] {
        let refused = org
            .tool(
                agent,
                "memory_write",
                json!({"path": path, "content": "nope", "message": "try"}),
            )
            .await
            .unwrap_err();
        if path == "handoffs/task-1.md" || path == "handoffs/sub/x.md" {
            assert!(
                refused.contains("handoffs/"),
                "expected handoffs refusal for {agent} on {path:?}: {refused}"
            );
        }
    }
    let handoffs_after: Value = serde_json::from_str(
        &org.tool("Boss", "memory_list", json!({"folder": "handoffs"}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        handoffs_after["pages"],
        json!([]),
        "no handoff variant may create a page under handoffs/"
    );

    // Agents cannot delete or undo: those tools are not exposed.
    for forbidden in ["memory_delete", "memory_undo"] {
        let (_, resp) = rpc(
            &org.url(),
            Some(&org.member("Boss").token),
            "tools/call",
            json!({"name": forbidden, "arguments": {}}),
        )
        .await;
        assert_eq!(resp["error"]["code"], -32602, "{forbidden}: {resp}");
    }

    // Every memory tool call (succeeded and refused) is in the activity log.
    let activity = org
        .client
        .ok(
            "activity.list",
            json!({"company_id": company_id, "limit": 200}),
        )
        .await["activity"]
        .clone();
    let entries = activity.as_array().unwrap();
    for expected in [
        "tool.memory_write",
        "tool.memory_list",
        "tool.memory_read",
        "tool.memory_search",
    ] {
        assert!(
            entries.iter().any(|entry| entry["action"] == expected),
            "missing {expected} in activity"
        );
    }
    let succeeded_write = entries
        .iter()
        .find(|entry| {
            entry["action"] == "tool.memory_write"
                && entry["entity_id"] == "decisions/database.md"
                && entry["details"]["run_id"] == boss_run_id
        })
        .expect("successful memory_write is logged");
    assert_eq!(succeeded_write["details"]["ok"], true);
    assert_eq!(succeeded_write["details"]["error"], Value::Null);

    let junior_actor = format!("agent:{}", junior_id.as_str().unwrap());
    let proposed_write = entries
        .iter()
        .find(|entry| {
            entry["action"] == "tool.memory_write"
                && entry["entity_id"] == "skills/deploy.md"
                && entry["actor"] == junior_actor
        })
        .expect("successful low-trust memory_write proposal is logged");
    assert_eq!(proposed_write["details"]["ok"], true);

    let refused_handoff = entries
        .iter()
        .find(|entry| {
            entry["action"] == "tool.memory_write"
                && entry["entity_id"] == "handoffs/task-1.md"
                && entry["details"]["run_id"] == boss_run_id
        })
        .expect("refused handoffs write is logged");
    assert_eq!(refused_handoff["details"]["ok"], false);

    // Runaway check: memory writes did not create any extra wakeups or runs for Boss or Junior.
    let boss_runs = org
        .client
        .ok(
            "runs.list",
            json!({"company_id": company_id, "agent_id": boss_id}),
        )
        .await["runs"]
        .clone();
    assert_eq!(boss_runs.as_array().unwrap().len(), 1);
    let junior_runs = org
        .client
        .ok(
            "runs.list",
            json!({"company_id": company_id, "agent_id": junior_id}),
        )
        .await["runs"]
        .clone();
    assert_eq!(junior_runs.as_array().unwrap().len(), 1);

    org.server.stop().await;
}

#[tokio::test]
async fn mcp_memory_git_failure_redacts_paths_and_internal_detail() {
    let org = org().await;
    let company_id = zerohead_core::CompanyId::from(org.company_id.as_str());
    let repo = org.server.server.engine().memory(&company_id).unwrap();
    let lock_file = repo.repo_path().join(".git/index.lock");
    std::fs::write(&lock_file, "locked").unwrap();

    let err = org
        .tool(
            "Boss",
            "memory_write",
            json!({
                "path": "knowledge/blocked.md",
                "content": "# Blocked\nbody\n",
                "message": "try write during git failure",
            }),
        )
        .await
        .unwrap_err();
    let _ = std::fs::remove_file(&lock_file);

    assert_eq!(err, "memory is unavailable right now");
    let data_dir = org.server.dir.path().to_string_lossy();
    assert!(
        !err.contains(data_dir.as_ref()),
        "MCP tool error leaked data dir path: {err}"
    );
    assert!(
        !err.contains("index.lock"),
        "MCP tool error leaked git internal detail: {err}"
    );

    org.server.stop().await;
}

#[tokio::test]
async fn mcp_memory_tools_report_missing_git_clearly() {
    let org = org().await;
    let company_id = zerohead_core::CompanyId::from(org.company_id.as_str());
    let missing_git = org.server.dir.path().join("definitely-missing-git");
    org.server
        .server
        .engine()
        .set_memory_git_for_test(&company_id, &missing_git);

    let list_err = org
        .tool("Boss", "memory_list", json!({}))
        .await
        .unwrap_err();
    assert!(
        list_err.to_lowercase().contains("git is required"),
        "expected git-is-required message from memory_list: {list_err}"
    );
    assert!(
        !list_err.contains(org.server.dir.path().to_string_lossy().as_ref()),
        "error must not contain data directory path: {list_err}"
    );

    let write_err = org
        .tool(
            "Boss",
            "memory_write",
            json!({
                "path": "knowledge/note.md",
                "content": "# Note\nbody",
                "message": "add note",
            }),
        )
        .await
        .unwrap_err();
    assert!(
        write_err.to_lowercase().contains("git is required"),
        "expected git-is-required message from memory_write: {write_err}"
    );

    org.server.stop().await;
}

#[tokio::test]
async fn tree_scoped_discovery_tools_isolate_subtrees_and_omit_secrets() {
    let mut org = org().await;
    let c = org.company_id.clone();
    let boss_id = org.member("Boss").id.as_str().unwrap().to_owned();
    let worker_id = org.member("Worker").id.as_str().unwrap().to_owned();
    let junior_id = org.member("Junior").id.as_str().unwrap().to_owned();
    let peer_id = org.member("Peer").id.as_str().unwrap().to_owned();

    // Inject secrets into Worker's adapter_config and a project's environment_config.
    let agent_secret = "sk-ant-super-secret-agent-token-999999";
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": worker_id,
                "adapter_config": {
                    "model": "claude-sonnet-4-5",
                    "effort": "high",
                    "env": { "ANTHROPIC_API_KEY": agent_secret }
                }
            }),
        )
        .await;

    let ssh_secret = "/home/owner/.ssh/super_secret_deploy_key";
    let project = org
        .client
        .ok(
            "projects.create",
            json!({
                "company_id": c,
                "name": "Core Repo",
                "path": "/tmp/core-repo",
                "sandbox_mode": "ssh",
                "environment_config": {
                    "host": "build.internal",
                    "user": "deploy",
                    "remote_path": "/srv/core-repo",
                    "identity_file": ssh_secret
                }
            }),
        )
        .await["project"]
        .clone();
    let project_id = project["id"].as_str().unwrap().to_owned();

    // Create teams: Eng under Boss, SubEng under Worker, PeerTeam under Peer, TopTeam at top.
    let eng = org
        .client
        .ok(
            "teams.create",
            json!({"company_id": c, "name": "Eng", "place": {"agent_id": boss_id}}),
        )
        .await["team"]
        .clone();
    let sub_eng = org
        .client
        .ok(
            "teams.create",
            json!({"company_id": c, "name": "SubEng", "place": {"agent_id": worker_id}}),
        )
        .await["team"]
        .clone();
    let peer_team = org
        .client
        .ok(
            "teams.create",
            json!({"company_id": c, "name": "PeerTeam", "place": {"agent_id": peer_id}}),
        )
        .await["team"]
        .clone();
    let top_team = org
        .client
        .ok(
            "teams.create",
            json!({"company_id": c, "name": "TopTeam", "place": {}}),
        )
        .await["team"]
        .clone();

    // Put Junior in SubEng.
    org.client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": junior_id, "team_id": sub_eng["id"]}),
        )
        .await;

    // 1. agent_list: Boss sees Worker and Junior only (no Boss, no Peer, no secrets).
    let boss_agents_raw = org.tool("Boss", "agent_list", json!({})).await.unwrap();
    assert!(!boss_agents_raw.contains(agent_secret), "secret leaked!");
    assert!(!boss_agents_raw.contains("ANTHROPIC_API_KEY"));
    assert!(!boss_agents_raw.contains("adapter_config"));
    let boss_agents: Value = serde_json::from_str(&boss_agents_raw).unwrap();
    let boss_agent_ids: Vec<&str> = boss_agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(boss_agent_ids.len(), 2);
    assert!(boss_agent_ids.contains(&worker_id.as_str()));
    assert!(boss_agent_ids.contains(&junior_id.as_str()));
    assert!(!boss_agent_ids.contains(&boss_id.as_str()));
    assert!(!boss_agent_ids.contains(&peer_id.as_str()));
    let worker_entry = boss_agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == worker_id)
        .unwrap();
    assert_eq!(worker_entry["model"], "claude-sonnet-4-5");
    assert_eq!(worker_entry["effort"], "high");

    // Worker sees Junior only; Junior and Peer see nobody.
    let worker_agents: Value =
        serde_json::from_str(&org.tool("Worker", "agent_list", json!({})).await.unwrap()).unwrap();
    assert_eq!(worker_agents["agents"].as_array().unwrap().len(), 1);
    assert_eq!(worker_agents["agents"][0]["id"], junior_id);
    let junior_agents: Value =
        serde_json::from_str(&org.tool("Junior", "agent_list", json!({})).await.unwrap()).unwrap();
    assert!(junior_agents["agents"].as_array().unwrap().is_empty());
    // Filtering agent_list by an out-of-scope team is refused.
    assert!(
        org.tool("Boss", "agent_list", json!({"team_id": peer_team["id"]}))
            .await
            .is_err()
    );

    // 2. team_list: Boss sees Eng and SubEng; never PeerTeam or TopTeam.
    let boss_teams: Value =
        serde_json::from_str(&org.tool("Boss", "team_list", json!({})).await.unwrap()).unwrap();
    let boss_team_ids: Vec<&str> = boss_teams["teams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(boss_team_ids.len(), 2);
    assert!(boss_team_ids.contains(&eng["id"].as_str().unwrap()));
    assert!(boss_team_ids.contains(&sub_eng["id"].as_str().unwrap()));
    assert!(!boss_team_ids.contains(&peer_team["id"].as_str().unwrap()));
    assert!(!boss_team_ids.contains(&top_team["id"].as_str().unwrap()));

    // Worker sees SubEng only (not Eng above it, not PeerTeam).
    let worker_teams: Value =
        serde_json::from_str(&org.tool("Worker", "team_list", json!({})).await.unwrap()).unwrap();
    assert_eq!(worker_teams["teams"].as_array().unwrap().len(), 1);
    assert_eq!(worker_teams["teams"][0]["id"], sub_eng["id"]);
    assert_eq!(
        worker_teams["teams"][0]["member_agent_ids"],
        json!([junior_id])
    );

    // 3. project_list: returns safe metadata and omits environment_config/secrets.
    let projects_raw = org.tool("Boss", "project_list", json!({})).await.unwrap();
    assert!(!projects_raw.contains(ssh_secret), "project secret leaked!");
    assert!(!projects_raw.contains("environment_config"));
    let projects: Value = serde_json::from_str(&projects_raw).unwrap();
    assert_eq!(projects["projects"].as_array().unwrap().len(), 1);
    assert_eq!(projects["projects"][0]["id"], project_id);
    assert_eq!(projects["projects"][0]["name"], "Core Repo");

    // 4. task_list_below: includes subordinate agent and subordinate team tasks; excludes self, peer, top-team, unassigned.
    let eng_task = org
        .client
        .ok(
            "tasks.create",
            json!({
                "company_id": c,
                "title": "Eng queue task",
                "assignee_team_id": eng["id"],
                "project_id": project_id,
            }),
        )
        .await["task"]
        .clone();
    let peer_team_task = org
        .client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Peer team task", "assignee_team_id": peer_team["id"]}),
        )
        .await["task"]
        .clone();
    let _unassigned = org
        .client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Unassigned"}),
        )
        .await["task"]
        .clone();

    let below: Value = serde_json::from_str(
        &org.tool("Boss", "task_list_below", json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    let below_ids: Vec<&str> = below["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert!(below_ids.contains(&org.member("Worker").task["id"].as_str().unwrap()));
    assert!(below_ids.contains(&org.member("Junior").task["id"].as_str().unwrap()));
    assert!(below_ids.contains(&eng_task["id"].as_str().unwrap()));
    assert!(!below_ids.contains(&org.member("Boss").task["id"].as_str().unwrap()));
    assert!(!below_ids.contains(&org.member("Peer").task["id"].as_str().unwrap()));
    assert!(!below_ids.contains(&peer_team_task["id"].as_str().unwrap()));

    // Filter by project_id, assignee_team_id, limit.
    let by_team: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "task_list_below",
            json!({"assignee_team_id": eng["id"], "project_id": project_id}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(by_team["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(by_team["tasks"][0]["id"], eng_task["id"]);

    // Out-of-scope filters refused on task_list_below.
    assert!(
        org.tool(
            "Boss",
            "task_list_below",
            json!({"assignee_agent_id": peer_id})
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Worker",
            "task_list_below",
            json!({"assignee_agent_id": boss_id})
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "task_list_below",
            json!({"assignee_team_id": peer_team["id"]})
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "task_list_below",
            json!({"parent_task_id": org.member("Peer").task["id"]})
        )
        .await
        .is_err()
    );

    // 5. run_list_recent: returns runs strictly within Caller::scope(), never Peer or superior.
    // Also verify secret redaction on a run's error field.
    let company_db = org
        .server
        .server
        .engine()
        .store()
        .company(&zerohead_core::CompanyId::from(c.as_str()))
        .unwrap();
    let worker_aid = zerohead_core::AgentId::from(worker_id.as_str());
    company_db
        .add_wakeup(&worker_aid, None, zerohead_core::WakeReason::Manual)
        .unwrap();
    let wu = company_db
        .pending_wakeups()
        .unwrap()
        .into_iter()
        .find(|w| w.agent_id == worker_aid && w.task_id.is_none())
        .unwrap();
    let err_run = company_db.claim_wakeup(&wu).unwrap().unwrap();
    company_db.mark_run_running(&err_run.id).unwrap();
    company_db
        .finish_run(
            &err_run.id,
            zerohead_store::RunFinish {
                status: zerohead_core::RunStatus::Failed,
                exit_code: Some(1),
                error: Some(format!("request failed with key {agent_secret}")),
                result_text: Some("raw secret output".into()),
            },
        )
        .unwrap();

    let boss_runs_raw = org
        .tool("Boss", "run_list_recent", json!({"limit": 20}))
        .await
        .unwrap();
    assert!(
        !boss_runs_raw.contains(agent_secret),
        "run error leaked agent secret!"
    );
    assert!(
        !boss_runs_raw.contains("raw secret output"),
        "run result_text should be omitted!"
    );
    assert!(!boss_runs_raw.contains("session_id"));
    let boss_runs: Value = serde_json::from_str(&boss_runs_raw).unwrap();
    let run_agent_ids: Vec<&str> = boss_runs["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["agent_id"].as_str().unwrap())
        .collect();
    assert!(run_agent_ids.contains(&boss_id.as_str()));
    assert!(run_agent_ids.contains(&worker_id.as_str()));
    assert!(run_agent_ids.contains(&junior_id.as_str()));
    assert!(!run_agent_ids.contains(&peer_id.as_str()));

    // Worker can list Worker & Junior runs, NOT Boss or Peer.
    assert!(
        org.tool("Worker", "run_list_recent", json!({"agent_id": junior_id}))
            .await
            .is_ok()
    );
    assert!(
        org.tool("Worker", "run_list_recent", json!({"agent_id": boss_id}))
            .await
            .is_err()
    );
    assert!(
        org.tool("Boss", "run_list_recent", json!({"agent_id": peer_id}))
            .await
            .is_err()
    );

    org.server.stop().await;
}

#[tokio::test]
async fn task_create_extended_and_task_update_enforce_scope_exclusivity_and_blocker_acyclic() {
    let mut org = org().await;
    let c = org.company_id.clone();
    let boss_id = org.member("Boss").id.as_str().unwrap().to_owned();
    let worker_id = org.member("Worker").id.as_str().unwrap().to_owned();
    let junior_id = org.member("Junior").id.as_str().unwrap().to_owned();
    let peer_id = org.member("Peer").id.as_str().unwrap().to_owned();
    let worker_task_id = org.member("Worker").task["id"].as_str().unwrap().to_owned();
    let peer_task_id = org.member("Peer").task["id"].as_str().unwrap().to_owned();

    let project = org
        .client
        .ok(
            "projects.create",
            json!({"company_id": c, "name": "App", "path": "/tmp/app"}),
        )
        .await["project"]
        .clone();
    let project_id = project["id"].as_str().unwrap().to_owned();
    let eng = org
        .client
        .ok(
            "teams.create",
            json!({"company_id": c, "name": "Eng", "place": {"agent_id": boss_id}}),
        )
        .await["team"]
        .clone();
    let eng_id = eng["id"].as_str().unwrap().to_owned();
    let peer_team = org
        .client
        .ok(
            "teams.create",
            json!({"company_id": c, "name": "PeerTeam", "place": {"agent_id": peer_id}}),
        )
        .await["team"]
        .clone();

    // Extended task_create: team assignment + project_id + blocked_by + workspace_mode.
    let created: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "task_create",
            json!({
                "title": "Team follow-up",
                "assignee_team_id": eng_id,
                "project_id": project_id,
                "blocked_by": [worker_task_id],
                "workspace_mode": "in_place",
                "priority": "high"
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(created["assignee_team_id"], eng_id);
    assert!(created["assignee_agent_id"].is_null());
    assert_eq!(created["project_id"], project_id);
    assert_eq!(created["blocked_by"], json!([worker_task_id]));
    assert_eq!(created["workspace_mode"], "in_place");

    // Mutual exclusivity on task_create.
    assert!(
        org.tool(
            "Boss",
            "task_create",
            json!({"title": "Both", "assignee_agent_id": worker_id, "assignee_team_id": eng_id})
        )
        .await
        .is_err()
    );
    // Out-of-scope team or blocker on task_create refused.
    assert!(
        org.tool(
            "Boss",
            "task_create",
            json!({"title": "Foreign team", "assignee_team_id": peer_team["id"]})
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "task_create",
            json!({"title": "Foreign blocker", "blocked_by": [peer_task_id]})
        )
        .await
        .is_err()
    );

    // task_update on subordinate task succeeds and respects scope.
    let updated: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "task_update",
            json!({
                "task_id": created["id"],
                "title": "Team follow-up v2",
                "priority": "urgent",
                "assignee_agent_id": junior_id,
                "workspace_mode": "worktree"
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(updated["title"], "Team follow-up v2");
    assert_eq!(updated["priority"], "urgent");
    assert_eq!(updated["assignee_agent_id"], junior_id);
    assert!(updated["assignee_team_id"].is_null());
    assert_eq!(updated["workspace_mode"], "worktree");

    // Done with open blocker refused on task_update.
    let done_err = org
        .tool(
            "Boss",
            "task_update",
            json!({"task_id": created["id"], "status": "done"}),
        )
        .await
        .unwrap_err();
    assert!(done_err.contains("open blockers"), "{done_err}");

    // Out-of-scope target, assignee, team, parent, and blocker refused on task_update.
    assert!(
        org.tool(
            "Boss",
            "task_update",
            json!({"task_id": peer_task_id, "title": "Hijack"})
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "task_update",
            json!({"task_id": created["id"], "assignee_agent_id": peer_id})
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "task_update",
            json!({"task_id": created["id"], "assignee_team_id": peer_team["id"]})
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "task_update",
            json!({"task_id": created["id"], "parent_task_id": peer_task_id})
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "task_update",
            json!({"task_id": created["id"], "blocked_by": [peer_task_id]})
        )
        .await
        .is_err()
    );
    // Mutual exclusivity on task_update.
    assert!(
        org.tool(
            "Boss",
            "task_update",
            json!({"task_id": created["id"], "assignee_agent_id": worker_id, "assignee_team_id": eng_id})
        )
        .await
        .is_err()
    );

    // Blocker DAG cycle checks over MCP task_update:
    // Currently: created -> worker_task_id.
    // 1. Self-loop refused.
    assert!(
        org.tool(
            "Boss",
            "task_update",
            json!({"task_id": worker_task_id, "blocked_by": [worker_task_id]})
        )
        .await
        .is_err()
    );
    // 2. Direct 2-node cycle (worker_task_id -> created) refused.
    let err2 = org
        .tool(
            "Boss",
            "task_update",
            json!({"task_id": worker_task_id, "blocked_by": [created["id"]]}),
        )
        .await
        .unwrap_err();
    assert!(err2.contains("cycle"), "{err2}");
    // 3. Transitive 3-node cycle: set junior_task -> created (so junior_task -> created -> worker_task),
    // then attempt worker_task -> junior_task.
    let junior_task_id = org.member("Junior").task["id"].as_str().unwrap().to_owned();
    org.tool(
        "Boss",
        "task_update",
        json!({"task_id": junior_task_id, "blocked_by": [created["id"]]}),
    )
    .await
    .unwrap();
    let err3 = org
        .tool(
            "Boss",
            "task_update",
            json!({"task_id": worker_task_id, "blocked_by": [junior_task_id]}),
        )
        .await
        .unwrap_err();
    assert!(err3.contains("cycle"), "{err3}");

    // RPC tasks.update also rejects transitive blocker cycles.
    let rpc_err = org
        .client
        .call(
            "tasks.update",
            json!({
                "company_id": c,
                "task_id": worker_task_id,
                "blocked_by": [junior_task_id]
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        rpc_err.code,
        zerohead_core::ErrorCode::Invalid,
        "{rpc_err:?}"
    );

    org.server.stop().await;
}

#[tokio::test]
async fn agent_routines_and_connector_discovery_enforce_tree_and_grant_boundaries() {
    let mut org = org().await;
    let c = org.company_id.clone();
    let boss_id = org.member("Boss").id.as_str().unwrap().to_owned();
    let worker_id = org.member("Worker").id.as_str().unwrap().to_owned();
    let junior_id = org.member("Junior").id.as_str().unwrap().to_owned();
    let peer_id = org.member("Peer").id.as_str().unwrap().to_owned();

    // Create an archived subordinate under Boss so archived boundaries are verified too.
    let archived_sub_id = org
        .client
        .ok(
            "agents.create",
            json!({
                "company_id": c,
                "name": "ArchivedSub",
                "title": "Former Engineer",
                "adapter": "claude_code",
                "reports_to": boss_id,
                "paused": true,
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Create a routine for ArchivedSub as owner before archiving it (archiving pauses its routines).
    let archived_routine_id = org
        .client
        .ok(
            "routines.create",
            json!({
                "company_id": c,
                "title": "Archived routine",
                "instructions": "Old work",
                "agent_id": archived_sub_id,
                "schedule": {"kind": "daily", "at": "08:00"},
                "time_zone": "UTC",
            }),
        )
        .await["routine"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    org.client
        .ok(
            "agents.archive",
            json!({"company_id": c, "agent_id": archived_sub_id}),
        )
        .await;

    // Owner creates a routine on Peer (outside Boss's subtree).
    let peer_routine_id = org
        .client
        .ok(
            "routines.create",
            json!({
                "company_id": c,
                "title": "Peer routine",
                "instructions": "Peer work",
                "agent_id": peer_id,
                "schedule": {"kind": "daily", "at": "07:00"},
                "time_zone": "UTC",
            }),
        )
        .await["routine"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. routine_create: default self, direct subordinate, deep (2-level) subordinate.
    let boss_self: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "routine_create",
            json!({
                "title": "Morning brief",
                "instructions": "Check priorities.",
                "schedule": {"kind": "daily", "at": "09:00"},
                "time_zone": "UTC",
                "notify": "only_when_needed",
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let boss_routine_id = boss_self["routine"]["id"].as_str().unwrap().to_owned();
    assert_eq!(boss_self["routine"]["agent_id"], boss_id);
    assert_eq!(boss_self["routine"]["notify"], "only_when_needed");
    assert_eq!(boss_self["routine"]["paused"], false);

    let worker_routine: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "routine_create",
            json!({
                "title": "Worker sync",
                "instructions": "Review queue.",
                "agent_id": worker_id,
                "schedule": {"kind": "weekdays", "days": ["mon", "wed", "fri"], "at": "10:30"},
                "time_zone": "America/New_York",
                "paused": true,
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let worker_routine_id = worker_routine["routine"]["id"].as_str().unwrap().to_owned();
    assert_eq!(worker_routine["routine"]["agent_id"], worker_id);
    assert_eq!(worker_routine["routine"]["paused"], true);

    let junior_routine: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "routine_create",
            json!({
                "title": "Junior poll",
                "instructions": "Check alerts.",
                "agent_id": junior_id,
                "schedule": {"kind": "every_hours", "hours": 4},
                "time_zone": "UTC",
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let junior_routine_id = junior_routine["routine"]["id"].as_str().unwrap().to_owned();
    assert_eq!(junior_routine["routine"]["agent_id"], junior_id);

    // 2. routine_create authorization & validation rejections.
    for (caller, target) in [
        ("Boss", peer_id.as_str()),
        ("Boss", archived_sub_id.as_str()),
        ("Worker", boss_id.as_str()),
        ("Worker", peer_id.as_str()),
        ("Junior", worker_id.as_str()),
    ] {
        assert!(
            org.tool(
                caller,
                "routine_create",
                json!({
                    "title": "Forbidden",
                    "agent_id": target,
                    "schedule": {"kind": "daily", "at": "09:00"},
                    "time_zone": "UTC",
                }),
            )
            .await
            .is_err(),
            "{caller} should not create routine for {target}"
        );
    }
    // Engine validation enforced (bad schedule, bad time zone, empty title).
    for bad in [
        json!({"title": " ", "schedule": {"kind": "daily", "at": "09:00"}, "time_zone": "UTC"}),
        json!({"title": "Bad hr", "schedule": {"kind": "every_hours", "hours": 0}, "time_zone": "UTC"}),
        json!({"title": "Bad tz", "schedule": {"kind": "daily", "at": "09:00"}, "time_zone": "Mars/Olympus"}),
        json!({"title": "Factory tz", "schedule": {"kind": "daily", "at": "09:00"}, "time_zone": "Factory"}),
        json!({"title": "No days", "schedule": {"kind": "weekdays", "days": [], "at": "09:00"}, "time_zone": "UTC"}),
    ] {
        assert!(
            org.tool("Boss", "routine_create", bad.clone())
                .await
                .is_err(),
            "should reject {bad}"
        );
    }

    // 3. routine_list scoping: never leaks peers, managers, or archived agents' routines.
    let boss_list: Value =
        serde_json::from_str(&org.tool("Boss", "routine_list", json!({})).await.unwrap()).unwrap();
    let boss_ids: Vec<&str> = boss_list["routines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert!(boss_ids.contains(&boss_routine_id.as_str()));
    assert!(boss_ids.contains(&worker_routine_id.as_str()));
    assert!(boss_ids.contains(&junior_routine_id.as_str()));
    assert!(!boss_ids.contains(&peer_routine_id.as_str()));
    assert!(!boss_ids.contains(&archived_routine_id.as_str()));

    let worker_list: Value =
        serde_json::from_str(&org.tool("Worker", "routine_list", json!({})).await.unwrap())
            .unwrap();
    let worker_ids: Vec<&str> = worker_list["routines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(worker_ids.len(), 2);
    assert!(worker_ids.contains(&worker_routine_id.as_str()));
    assert!(worker_ids.contains(&junior_routine_id.as_str()));
    assert!(!worker_ids.contains(&boss_routine_id.as_str()));

    // Out-of-scope agent_id filter rejected on routine_list.
    assert!(
        org.tool("Worker", "routine_list", json!({"agent_id": boss_id}))
            .await
            .is_err()
    );
    assert!(
        org.tool("Boss", "routine_list", json!({"agent_id": peer_id}))
            .await
            .is_err()
    );
    assert!(
        org.tool("Boss", "routine_list", json!({"agent_id": archived_sub_id}))
            .await
            .is_err()
    );

    // 4. routine_update, routine_pause, routine_resume, routine_run_now, routine_delete.
    let updated: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "routine_update",
            json!({
                "routine_id": worker_routine_id,
                "title": "Worker sync v2",
                "agent_id": junior_id,
                "notify": "never",
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(updated["routine"]["title"], "Worker sync v2");
    assert_eq!(updated["routine"]["agent_id"], junior_id);
    assert_eq!(updated["routine"]["notify"], "never");

    // Reject reassigning to peer / archived / manager.
    assert!(
        org.tool(
            "Boss",
            "routine_update",
            json!({"routine_id": boss_routine_id, "agent_id": peer_id}),
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "routine_update",
            json!({"routine_id": boss_routine_id, "agent_id": archived_sub_id}),
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Worker",
            "routine_update",
            json!({"routine_id": boss_routine_id, "title": "Hijack"}),
        )
        .await
        .is_err()
    );

    // Pause, resume, run_now, and delete on in-scope routines.
    let paused: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "routine_pause",
            json!({"routine_id": boss_routine_id}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(paused["routine"]["paused"], true);
    let resumed: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "routine_resume",
            json!({"routine_id": boss_routine_id}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(resumed["routine"]["paused"], false);

    // routine_run_now succeeds once, then refuses while the task is still open.
    let ran: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "routine_run_now",
            json!({"routine_id": boss_routine_id}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ran["task"]["assignee_agent_id"], boss_id);
    let second = org
        .tool(
            "Boss",
            "routine_run_now",
            json!({"routine_id": boss_routine_id}),
        )
        .await
        .unwrap_err();
    assert!(second.contains("still open"), "{second}");

    // Out-of-scope pause/resume/run_now/delete refused (peer, manager, archived).
    for tool in [
        "routine_pause",
        "routine_resume",
        "routine_run_now",
        "routine_delete",
    ] {
        assert!(
            org.tool("Boss", tool, json!({"routine_id": peer_routine_id}))
                .await
                .is_err(),
            "{tool} on peer routine"
        );
        assert!(
            org.tool("Boss", tool, json!({"routine_id": archived_routine_id}))
                .await
                .is_err(),
            "{tool} on archived routine"
        );
        assert!(
            org.tool("Worker", tool, json!({"routine_id": boss_routine_id}))
                .await
                .is_err(),
            "{tool} on manager routine"
        );
    }

    let deleted: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "routine_delete",
            json!({"routine_id": junior_routine_id}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(deleted["deleted"], true);

    // 5. Activity log attribution: agent MCP calls attribute to agent:<boss_id>, owner RPC to user.
    let activity = org
        .client
        .ok("activity.list", json!({"company_id": c, "limit": 100}))
        .await["activity"]
        .as_array()
        .unwrap()
        .clone();
    let find_actor = |action: &str, entity_id: &str| -> String {
        activity
            .iter()
            .find(|a| a["action"] == action && a["entity_id"] == entity_id)
            .unwrap_or_else(|| panic!("missing {action} for {entity_id}"))["actor"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let boss_actor = format!("agent:{boss_id}");
    assert_eq!(find_actor("routine.created", &peer_routine_id), "user");
    assert_eq!(find_actor("routine.created", &boss_routine_id), boss_actor);
    assert_eq!(find_actor("routine.paused", &boss_routine_id), boss_actor);
    assert_eq!(find_actor("routine.resumed", &boss_routine_id), boss_actor);
    assert_eq!(
        find_actor("routine.task_created", &boss_routine_id),
        boss_actor
    );
    assert_eq!(
        find_actor("routine.updated", &worker_routine_id),
        boss_actor
    );
    assert_eq!(
        find_actor("routine.deleted", &junior_routine_id),
        boss_actor
    );

    // 6. connector_list: access rules, disabled filtering, and zero secret leakage.
    let secret_token = "super-secret-bearer-token-987654";
    let secret_header_val = "secret-header-val-456789";
    let conn_a = org
        .client
        .ok(
            "connectors.create",
            json!({
                "company_id": c,
                "slug": "docsa",
                "name": "Docs A",
                "url": "https://docs-a.example/mcp",
                "auth": {"type": "bearer"},
                "credential": secret_token,
                "headers": {"X-Api-Key": secret_header_val},
                "enabled": true,
            }),
        )
        .await["connector"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let conn_b = org
        .client
        .ok(
            "connectors.create",
            json!({
                "company_id": c,
                "slug": "docsb",
                "name": "Docs B",
                "url": "https://docs-b.example/mcp",
                "auth": {"type": "none"},
                "enabled": true,
            }),
        )
        .await["connector"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let conn_disabled = org
        .client
        .ok(
            "connectors.create",
            json!({
                "company_id": c,
                "slug": "docsoff",
                "name": "Docs Off",
                "url": "https://docs-off.example/mcp",
                "auth": {"type": "none"},
            }),
        )
        .await["connector"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    org.client
        .ok(
            "connectors.update",
            json!({"company_id": c, "connector_id": conn_disabled, "enabled": false}),
        )
        .await;

    // Default (granular_connector_access = false): every live agent sees enabled connectors only.
    let raw_list = org.tool("Boss", "connector_list", json!({})).await.unwrap();
    assert!(!raw_list.contains(secret_token), "leaked bearer token");
    assert!(!raw_list.contains(secret_header_val), "leaked header value");
    assert!(!raw_list.contains("docs-a.example"), "leaked url");
    let parsed_list: Value = serde_json::from_str(&raw_list).unwrap();
    assert_eq!(parsed_list["triggers_enabled"], false);
    let ids: Vec<&str> = parsed_list["connectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&conn_a.as_str()));
    assert!(ids.contains(&conn_b.as_str()));
    assert!(!ids.contains(&conn_disabled.as_str()));
    for item in parsed_list["connectors"].as_array().unwrap() {
        assert_eq!(item["supports_triggers"], false);
        assert!(item.get("headers").is_none());
        assert!(item.get("url").is_none());
        assert!(item.get("auth").is_none());
    }

    // Turn on granular_connector_access + disable company-wide default; grant conn_a to Boss only
    // and enable per-agent use_all_connectors on Worker.
    org.client
        .ok(
            "companies.update_settings",
            json!({
                "company_id": c,
                "granular_connector_access": true,
                "agents_use_all_connectors": false,
            }),
        )
        .await;
    org.client
        .ok(
            "connectors.grant",
            json!({
                "company_id": c,
                "agent_id": boss_id,
                "connector_id": conn_a,
                "scope": {"type": "connector"},
            }),
        )
        .await;
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": worker_id,
                "use_all_connectors": true,
            }),
        )
        .await;

    let boss_conns: Value =
        serde_json::from_str(&org.tool("Boss", "connector_list", json!({})).await.unwrap())
            .unwrap();
    assert_eq!(
        boss_conns["connectors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![conn_a.as_str()]
    );
    let worker_conns: Value = serde_json::from_str(
        &org.tool("Worker", "connector_list", json!({}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(worker_conns["connectors"].as_array().unwrap().len(), 2);
    let peer_conns: Value =
        serde_json::from_str(&org.tool("Peer", "connector_list", json!({})).await.unwrap())
            .unwrap();
    assert!(peer_conns["connectors"].as_array().unwrap().is_empty());

    // Non-Composio / inaccessible connector trigger calls are refused cleanly.
    assert!(
        org.tool("Boss", "trigger_list", json!({"connector_id": conn_b}))
            .await
            .is_err()
    );
    assert!(
        org.tool("Boss", "trigger_types", json!({"connector_id": conn_b}))
            .await
            .is_err()
    );
    assert!(
        org.tool("Boss", "trigger_types", json!({"connector_id": conn_a}))
            .await
            .is_err()
    );

    org.server.stop().await;
}

#[tokio::test]
async fn mcp_cascade_done_enforces_org_tree_scope_and_blockers_atomically() {
    let mut org = org().await;
    let c = org.company_id.clone();
    let boss_id = org.member("Boss").id.as_str().unwrap().to_owned();
    let worker_id = org.member("Worker").id.as_str().unwrap().to_owned();
    let junior_id = org.member("Junior").id.as_str().unwrap().to_owned();
    let peer_id = org.member("Peer").id.as_str().unwrap().to_owned();

    // Create a subtree under Boss: root (Boss) -> child (Worker) -> grandchild (Junior),
    // plus an out-of-scope subtask assigned to Peer.
    let root = org
        .client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Boss root", "assignee_agent_id": boss_id}),
        )
        .await["task"]
        .clone();
    let child = org
        .client
        .ok(
            "tasks.create",
            json!({
                "company_id": c,
                "title": "Worker child",
                "assignee_agent_id": worker_id,
                "parent_task_id": root["id"],
            }),
        )
        .await["task"]
        .clone();
    let grandchild = org
        .client
        .ok(
            "tasks.create",
            json!({
                "company_id": c,
                "title": "Junior grandchild",
                "assignee_agent_id": junior_id,
                "parent_task_id": child["id"],
            }),
        )
        .await["task"]
        .clone();
    let peer_subtask = org
        .client
        .ok(
            "tasks.create",
            json!({
                "company_id": c,
                "title": "Peer out-of-scope subtask",
                "assignee_agent_id": peer_id,
                "parent_task_id": root["id"],
            }),
        )
        .await["task"]
        .clone();

    // 1. Non-done status with include_subtasks rejected cleanly.
    let bad_status = org
        .tool(
            "Boss",
            "task_set_status",
            json!({"task_id": root["id"], "status": "in_progress", "include_subtasks": true}),
        )
        .await
        .unwrap_err();
    assert!(bad_status.contains("include_subtasks"), "{bad_status}");

    // 2. Out-of-scope open descendant (Peer) causes atomic failure with zero partial mutations.
    let out_of_scope = org
        .tool(
            "Boss",
            "task_set_status",
            json!({"task_id": root["id"], "status": "done", "include_subtasks": true}),
        )
        .await
        .unwrap_err();
    assert!(
        out_of_scope.contains("Peer out-of-scope subtask")
            && out_of_scope.contains("not assigned to you"),
        "{out_of_scope}"
    );
    for id in [
        &root["id"],
        &child["id"],
        &grandchild["id"],
        &peer_subtask["id"],
    ] {
        let t = org
            .client
            .ok("tasks.get", json!({"company_id": c, "task_id": id}))
            .await["task"]
            .clone();
        assert_eq!(t["status"], "todo", "zero partial mutations for {id}");
    }

    // 3. Reassign peer_subtask to Done (already closed -> skipped), and make root internally
    // blocked by child. Boss cascades via task_update with include_subtasks=true -> succeeds!
    org.client
        .ok(
            "tasks.update",
            json!({"company_id": c, "task_id": peer_subtask["id"], "status": "done"}),
        )
        .await;
    org.client
        .ok(
            "tasks.update",
            json!({"company_id": c, "task_id": root["id"], "blocked_by": [child["id"]]}),
        )
        .await;

    // Single-task task_set_status without include_subtasks is still rejected by the open blocker.
    let single_blocked = org
        .tool(
            "Boss",
            "task_set_status",
            json!({"task_id": root["id"], "status": "done"}),
        )
        .await
        .unwrap_err();
    assert!(single_blocked.contains("open blockers"), "{single_blocked}");

    // Cascade via task_update succeeds and closes root, child, and grandchild atomically.
    let updated = org
        .tool(
            "Boss",
            "task_update",
            json!({"task_id": root["id"], "status": "done", "include_subtasks": true}),
        )
        .await
        .unwrap();
    let parsed: Value = serde_json::from_str(&updated).unwrap();
    assert_eq!(parsed["status"], "done");
    for id in [&root["id"], &child["id"], &grandchild["id"]] {
        let t = org
            .client
            .ok("tasks.get", json!({"company_id": c, "task_id": id}))
            .await["task"]
            .clone();
        assert_eq!(t["status"], "done");
    }

    org.server.stop().await;
}

#[tokio::test]
async fn mcp_task_model_and_effort_overrides_enforce_subordinate_scope_and_block_self_override() {
    let mut org = org().await;
    let c = org.company_id.clone();
    let boss_id = org.member("Boss").id.as_str().unwrap().to_owned();
    let worker_id = org.member("Worker").id.as_str().unwrap().to_owned();

    // 1. Self-override blocked on task_create (both omitted assignee and explicit self assignee).
    let self_default_err = org
        .tool(
            "Boss",
            "task_create",
            json!({"title": "Self override default", "model_override": "claude-opus-4-6"}),
        )
        .await
        .unwrap_err();
    assert!(
        self_default_err.contains("cannot override"),
        "{self_default_err}"
    );

    let self_explicit_err = org
        .tool(
            "Boss",
            "task_create",
            json!({
                "title": "Self override explicit",
                "assignee_agent_id": boss_id,
                "effort_override": "high"
            }),
        )
        .await
        .unwrap_err();
    assert!(
        self_explicit_err.contains("cannot override"),
        "{self_explicit_err}"
    );

    // 2. Boss creates a subordinate task for Worker with model_override + effort_override.
    let created: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "task_create",
            json!({
                "title": "Delegated with override",
                "assignee_agent_id": worker_id,
                "model_override": "claude-opus-4-6",
                "effort_override": "high"
            }),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(created["model_override"], "claude-opus-4-6");
    assert_eq!(created["effort_override"], "high");
    assert_eq!(created["model_override_set_by"], format!("agent:{boss_id}"));
    let task_id = created["id"].as_str().unwrap().to_owned();

    // 3. Worker CANNOT change or clear overrides on its own task...
    let worker_clear_err = org
        .tool(
            "Worker",
            "task_update",
            json!({"task_id": task_id, "model_override": null}),
        )
        .await
        .unwrap_err();
    assert!(
        worker_clear_err.contains("cannot change model or effort"),
        "{worker_clear_err}"
    );

    // ...but Worker CAN still update status/description without passing override fields.
    let worker_status: Value = serde_json::from_str(
        &org.tool(
            "Worker",
            "task_update",
            json!({"task_id": task_id, "status": "in_progress"}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(worker_status["status"], "in_progress");
    assert_eq!(worker_status["model_override"], "claude-opus-4-6");

    // 4. Boss CANNOT simultaneously reassign Worker's task to Boss AND change its override.
    let self_reassign_err = org
        .tool(
            "Boss",
            "task_update",
            json!({
                "task_id": task_id,
                "assignee_agent_id": boss_id,
                "effort_override": "low"
            }),
        )
        .await
        .unwrap_err();
    assert!(
        self_reassign_err.contains("cannot change model or effort"),
        "{self_reassign_err}"
    );

    // 5. Boss CAN update and clear overrides on Worker's subordinate task.
    let updated: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "task_update",
            json!({"task_id": task_id, "model_override": null, "effort_override": "low"}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert!(updated["model_override"].is_null());
    assert_eq!(updated["effort_override"], "low");

    let fetched = org
        .client
        .ok("tasks.get", json!({"company_id": c, "task_id": task_id}))
        .await["task"]
        .clone();
    assert!(fetched.get("model_override").is_none());
    assert_eq!(fetched["effort_override"], "low");

    let retained = org
        .tool(
            "Boss",
            "task_update",
            json!({"task_id": task_id, "assignee_agent_id": boss_id}),
        )
        .await
        .unwrap_err();
    assert!(
        retained.contains("Clear the task's model and effort overrides"),
        "{retained}"
    );
    let reassigned: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "task_update",
            json!({"task_id": task_id, "assignee_agent_id": boss_id, "effort_override": null}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(reassigned["assignee_agent_id"], boss_id);
    assert!(reassigned["effort_override"].is_null());

    org.server.stop().await;
}

#[tokio::test]
async fn agent_projects_attach_detach_and_restrict_tasks_by_attachment() {
    let mut org = org().await;
    let c = org.company_id.clone();
    let worker_id = org.member("Worker").id.as_str().unwrap().to_owned();

    let alpha = org
        .client
        .ok(
            "projects.create",
            json!({"company_id": c, "name": "Alpha", "path": "/tmp/alpha"}),
        )
        .await["project"]
        .clone();
    let beta = org
        .client
        .ok(
            "projects.create",
            json!({"company_id": c, "name": "Beta", "path": "/tmp/beta"}),
        )
        .await["project"]
        .clone();
    let alpha_id = alpha["id"].as_str().unwrap().to_owned();
    let beta_id = beta["id"].as_str().unwrap().to_owned();

    // 1. The owner attaches Alpha to Worker as its default.
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": worker_id,
                "project_ids": [alpha_id],
                "default_project_id": alpha_id,
            }),
        )
        .await;
    let worker = org
        .client
        .ok(
            "agents.get",
            json!({"company_id": c, "agent_id": worker_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(worker["project_ids"], json!([alpha_id]));
    assert_eq!(worker["default_project_id"], alpha_id);

    // 2. Worker's task_create with no project inherits its default project; null does not.
    let inherited = org
        .tool("Worker", "task_create", json!({"title": "Inherit"}))
        .await
        .unwrap();
    let inherited: Value = serde_json::from_str(&inherited).unwrap();
    assert_eq!(inherited["project_id"], alpha_id);
    let none = org
        .tool(
            "Worker",
            "task_create",
            json!({"title": "None", "project_id": null}),
        )
        .await
        .unwrap();
    let none: Value = serde_json::from_str(&none).unwrap();
    assert!(none["project_id"].is_null());

    // 3. Worker may not use Beta before it is attached, nor move a task to it.
    let blocked = org
        .tool(
            "Worker",
            "task_create",
            json!({"title": "Beta too early", "project_id": beta_id}),
        )
        .await
        .unwrap_err();
    assert!(
        blocked.contains("Worker is restricted to its attached projects")
            && blocked.contains(&beta_id)
            && blocked.contains("attach project"),
        "{blocked}"
    );
    let none_task = none["id"].as_str().unwrap().to_owned();
    let blocked_update = org
        .tool(
            "Worker",
            "task_update",
            json!({"task_id": none_task, "project_id": beta_id}),
        )
        .await
        .unwrap_err();
    assert!(
        blocked_update.contains("Worker is restricted to its attached projects"),
        "{blocked_update}"
    );

    // 3b. The owner attaches Beta too; Worker may now use it.
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": worker_id,
                "project_ids": [alpha_id, beta_id],
                "default_project_id": alpha_id,
            }),
        )
        .await;
    let now_allowed = org
        .tool(
            "Worker",
            "task_create",
            json!({"title": "Beta allowed", "project_id": beta_id}),
        )
        .await
        .unwrap();
    let now_allowed: Value = serde_json::from_str(&now_allowed).unwrap();
    assert_eq!(now_allowed["project_id"], beta_id);
    let moved = org
        .tool(
            "Worker",
            "task_update",
            json!({"task_id": none_task, "project_id": beta_id}),
        )
        .await
        .unwrap();
    let moved: Value = serde_json::from_str(&moved).unwrap();
    assert_eq!(moved["project_id"], beta_id);

    // 4. Boss (no manager) is never restricted, though it has no attachments.
    let boss_task = org
        .tool(
            "Boss",
            "task_create",
            json!({"title": "Boss free", "project_id": beta_id}),
        )
        .await
        .unwrap();
    let boss_task: Value = serde_json::from_str(&boss_task).unwrap();
    assert_eq!(boss_task["project_id"], beta_id);

    // 5. project_list shows Worker's attachments to Worker; only its own projects to a
    //    subordinate with attachments; every project to Boss and Peer.
    let worker_view: Value =
        serde_json::from_str(&org.tool("Worker", "project_list", json!({})).await.unwrap())
            .unwrap();
    let worker_projects = worker_view["projects"].as_array().unwrap();
    assert_eq!(worker_projects.len(), 2);
    let alpha_view = worker_projects
        .iter()
        .find(|p| p["id"] == alpha_id)
        .unwrap();
    assert_eq!(alpha_view["attached"], true);
    assert_eq!(alpha_view["is_default"], true);
    let boss_view: Value =
        serde_json::from_str(&org.tool("Boss", "project_list", json!({})).await.unwrap()).unwrap();
    assert_eq!(boss_view["projects"].as_array().unwrap().len(), 2);
    let peer_view: Value =
        serde_json::from_str(&org.tool("Peer", "project_list", json!({})).await.unwrap()).unwrap();
    assert_eq!(peer_view["projects"].as_array().unwrap().len(), 2);

    // 6. agent_update on a subordinate: a manager may only attach projects attached to it.
    let gamma = org
        .client
        .ok(
            "projects.create",
            json!({"company_id": c, "name": "Gamma", "path": "/tmp/gamma"}),
        )
        .await["project"]
        .clone();
    let gamma_id = gamma["id"].as_str().unwrap().to_owned();
    let junior_id = org.member("Junior").id.as_str().unwrap().to_owned();
    org.client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": junior_id, "project_ids": [beta_id, gamma_id]}),
        )
        .await;
    let refused = org
        .tool(
            "Worker",
            "agent_update",
            json!({"agent_id": junior_id, "project_ids": [beta_id, gamma_id]}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.contains("You can only attach projects that are attached to you."),
        "{refused}"
    );
    let allowed = org
        .tool(
            "Worker",
            "agent_update",
            json!({"agent_id": junior_id, "project_ids": [beta_id]}),
        )
        .await
        .unwrap();
    assert!(allowed.contains("Updated Junior"), "{allowed}");
    let junior = org
        .client
        .ok(
            "agents.get",
            json!({"company_id": c, "agent_id": junior_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(junior["project_ids"], json!([beta_id]));

    // 7. Boss may attach anything to Worker (no restriction above the owner). An explicit
    //    null default clears the default even with one project left.
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": worker_id,
                "project_ids": [alpha_id],
                "default_project_id": null,
            }),
        )
        .await;
    let worker = org
        .client
        .ok(
            "agents.get",
            json!({"company_id": c, "agent_id": worker_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(worker["project_ids"], json!([alpha_id]));
    assert!(worker["default_project_id"].is_null());

    // 8. Scoped manager cannot escalate via default_project_id alone (without project_ids).
    let default_escalation = org
        .tool(
            "Worker",
            "agent_update",
            json!({"agent_id": junior_id, "default_project_id": gamma_id}),
        )
        .await
        .unwrap_err();
    assert!(
        default_escalation.contains("You can only attach projects that are attached to you."),
        "{default_escalation}"
    );

    // 9. Unrestricted manager (Boss) still cannot assign an out-of-scope project to a restricted
    //    subordinate (Worker has only [alpha]) via task_create or task_update, while the owner
    //    can override and Worker can still update status on that owner-overridden task.
    let boss_to_worker_beta = org
        .tool(
            "Boss",
            "task_create",
            json!({
                "title": "Out of scope for Worker",
                "assignee_agent_id": worker_id,
                "project_id": beta_id,
            }),
        )
        .await
        .unwrap_err();
    assert!(
        boss_to_worker_beta.contains("Worker is restricted to its attached projects")
            && boss_to_worker_beta.contains(&beta_id),
        "{boss_to_worker_beta}"
    );
    let boss_beta_task_id = boss_task["id"].as_str().unwrap().to_owned();
    let boss_reassign_beta = org
        .tool(
            "Boss",
            "task_update",
            json!({
                "task_id": boss_beta_task_id,
                "assignee_agent_id": worker_id,
            }),
        )
        .await
        .unwrap_err();
    assert!(
        boss_reassign_beta.contains("Worker is restricted to its attached projects"),
        "{boss_reassign_beta}"
    );
    let owner_override = org
        .client
        .ok(
            "tasks.create",
            json!({
                "company_id": c,
                "title": "Owner override on Beta",
                "assignee_agent_id": worker_id,
                "project_id": beta_id,
            }),
        )
        .await["task"]
        .clone();
    assert_eq!(owner_override["project_id"], beta_id);
    // Worker can still update non-project fields (e.g. status) on an owner-overridden task.
    let worker_status = org
        .tool(
            "Worker",
            "task_update",
            json!({
                "task_id": owner_override["id"].as_str().unwrap(),
                "status": "in_review",
            }),
        )
        .await
        .unwrap();
    let worker_status: Value = serde_json::from_str(&worker_status).unwrap();
    assert_eq!(worker_status["status"], "in_review");

    // 10. Root agent (Boss) with attached projects is also scoped in project_list.
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": org.member("Boss").id.as_str().unwrap(),
                "project_ids": [alpha_id],
            }),
        )
        .await;
    let scoped_boss_view: Value =
        serde_json::from_str(&org.tool("Boss", "project_list", json!({})).await.unwrap()).unwrap();
    let scoped_boss_ids: Vec<&str> = scoped_boss_view["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap())
        .collect();
    assert_eq!(scoped_boss_ids, vec![alpha_id.as_str()]);

    org.client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": worker_id, "project_ids": [beta_id]}),
        )
        .await;
    let inherited = org
        .tool(
            "Boss",
            "task_create",
            json!({"title": "Inherited Beta", "assignee_agent_id": worker_id}),
        )
        .await
        .unwrap_err();
    assert!(
        inherited.contains("Boss is restricted to its attached projects"),
        "{inherited}"
    );
    let retained = org
        .tool(
            "Boss",
            "task_update",
            json!({"task_id": boss_beta_task_id, "assignee_agent_id": worker_id}),
        )
        .await
        .unwrap_err();
    assert!(
        retained.contains("Boss is restricted to its attached projects"),
        "{retained}"
    );

    // 11. hire_agent with a single project auto-defaults default_project_id, and rejects unknown
    //     project IDs cleanly.
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_hire_without_approval": true}),
        )
        .await;
    let bad_hire = org
        .tool(
            "Boss",
            "hire_agent",
            json!({
                "name": "Ghost",
                "title": "Tester",
                "adapter": "claude_code",
                "project_ids": ["nonexistent-project-id"],
                "instructions": "Run tests.",
                "reason": "Testing missing project.",
            }),
        )
        .await
        .unwrap_err();
    assert!(
        bad_hire.contains("does not exist") || bad_hire.contains("not attached"),
        "{bad_hire}"
    );
    let hired_msg = org
        .tool(
            "Boss",
            "hire_agent",
            json!({
                "name": "Scout",
                "title": "Engineer",
                "adapter": "claude_code",
                "project_ids": [alpha_id],
                "instructions": "Work on Alpha.",
                "reason": "Need help on Alpha.",
            }),
        )
        .await
        .unwrap();
    let scout_id = hired_msg
        .lines()
        .find_map(|line| line.strip_prefix("Agent ID: "))
        .expect("hire_agent returns Agent ID")
        .trim()
        .to_owned();
    let scout = org
        .client
        .ok("agents.get", json!({"company_id": c, "agent_id": scout_id}))
        .await["agent"]
        .clone();
    assert_eq!(scout["project_ids"], json!([alpha_id]));
    assert_eq!(scout["default_project_id"], alpha_id);

    org.server.stop().await;
}
const NOT_YOURS_NOR_BELOW: &str = "is not you or a live agent below you";

#[tokio::test]
async fn full_subagent_control_is_off_by_default_and_gates_eleven_tools() {
    let mut org = org().await;
    let c = org.company_id.clone();

    // Off by default: the company setting is false and every gated call is refused with the
    // gate's own words, before any scope check.
    let settings = org
        .client
        .ok("companies.settings", json!({"company_id": c}))
        .await;
    assert_eq!(
        settings["settings"]["agents_full_subagent_control"],
        json!(false)
    );
    for (tool, args) in [
        ("agent_get", json!({"agent_id": "x"})),
        ("agent_connector_grants", json!({"agent_id": "x"})),
        (
            "agent_connector_grant",
            json!({"agent_id": "x", "connector_id": "y"}),
        ),
        (
            "agent_connector_revoke",
            json!({"agent_id": "x", "connector_id": "y"}),
        ),
        ("budget_list", json!({})),
        ("budget_set", json!({"agent_id": "x", "limit_e7": 1})),
        ("budget_delete", json!({"budget_id": "x"})),
        ("agent_run_now", json!({"agent_id": "x"})),
        ("run_get", json!({"run_id": "x"})),
        ("run_cancel", json!({"run_id": "x"})),
        ("skill_list", json!({})),
    ] {
        // While the gate is off the tool is hidden from tools/list and fails closed at call time.
        assert_eq!(
            org.tool("Boss", tool, args).await.unwrap_err(),
            "Full sub-agent control is turned off for you.",
            "{tool} was not refused while the gate is off"
        );
    }

    // The eleven gated tools are the only ones a gated agent gains.
    let gated_names = [
        "agent_get",
        "agent_connector_grants",
        "agent_connector_grant",
        "agent_connector_revoke",
        "budget_list",
        "budget_set",
        "budget_delete",
        "agent_run_now",
        "run_get",
        "run_cancel",
        "skill_list",
    ];
    let boss_tool_names = async |org: &Org| {
        let token = org.member("Boss").token.clone();
        let (_, tools) = rpc(&org.url(), Some(&token), "tools/list", json!({})).await;
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };

    // Turning the company's setting on opens all eleven to Boss, with no per-agent setting.
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_full_subagent_control": true}),
        )
        .await;
    assert!(org.tool("Boss", "budget_list", json!({})).await.is_ok());
    assert!(org.tool("Boss", "skill_list", json!({})).await.is_ok());
    let mut on = boss_tool_names(&org).await;
    assert_eq!(on.len(), 59, "the gate is on for Boss");
    for gated in &gated_names {
        assert!(on.contains(&gated.to_string()), "{gated} is missing");
    }

    // Turning the company's setting off again removes exactly the eleven.
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_full_subagent_control": false}),
        )
        .await;
    assert_eq!(
        org.tool("Boss", "budget_list", json!({}))
            .await
            .unwrap_err(),
        "Full sub-agent control is turned off for you.",
        "a gated tool fails closed again when the gate is off"
    );
    let mut off = boss_tool_names(&org).await;
    off.retain(|name| !gated_names.contains(&name.as_str()));
    on.retain(|name| !gated_names.contains(&name.as_str()));
    assert_eq!(on, off, "only the eleven gated tools differ");
    on = off;
    assert_eq!(on.len(), 48);

    // The per-agent override beats the company setting both ways, and an agent's own false
    // stays false when the company flips off: only null follows the company.
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_full_subagent_control": true}),
        )
        .await;
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": org.member("Worker").id,
                "full_subagent_control": false,
            }),
        )
        .await;
    assert_eq!(
        org.tool("Worker", "budget_list", json!({}))
            .await
            .unwrap_err(),
        "Full sub-agent control is turned off for you.",
        "Worker's own false beats the company's true"
    );
    assert!(org.tool("Boss", "budget_list", json!({})).await.is_ok());
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_full_subagent_control": false}),
        )
        .await;
    assert_eq!(
        org.tool("Worker", "budget_list", json!({}))
            .await
            .unwrap_err(),
        "Full sub-agent control is turned off for you.",
        "Worker's own false stays false when the company turns off"
    );
    assert_eq!(
        org.tool("Boss", "budget_list", json!({}))
            .await
            .unwrap_err(),
        "Full sub-agent control is turned off for you."
    );
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": org.member("Peer").id,
                "full_subagent_control": true,
            }),
        )
        .await;
    assert!(org.tool("Peer", "budget_list", json!({})).await.is_ok());

    // null follows the company's setting again.
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_full_subagent_control": true}),
        )
        .await;
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": org.member("Worker").id,
                "full_subagent_control": null,
            }),
        )
        .await;
    assert!(org.tool("Worker", "budget_list", json!({})).await.is_ok());

    org.server.stop().await;
}

#[tokio::test]
async fn full_subagent_control_reaches_only_agents_below_the_caller() {
    let mut org = org().await;
    let c = org.company_id.clone();
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_full_subagent_control": true}),
        )
        .await;
    let worker = org.member("Worker").id.clone();
    let junior = org.member("Junior").id.clone();
    let boss = org.member("Boss").id.clone();
    let peer = org.member("Peer").id.clone();

    // agent_get reads one agent strictly below: Worker and Junior yes, Boss and Peer no.
    let worker_view = org
        .tool("Boss", "agent_get", json!({"agent_id": worker}))
        .await
        .unwrap();
    let worker_view: Value = serde_json::from_str(&worker_view).unwrap();
    assert_eq!(worker_view["id"], worker);
    assert_eq!(worker_view["name"], json!("Worker"));
    assert_eq!(worker_view["reports_to"], boss);
    assert!(
        worker_view["connector_grants"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(worker_view["granular_connector_access"], json!(false));
    assert_eq!(worker_view["use_all_connectors"], json!(true));
    assert_eq!(worker_view["full_subagent_control"], json!(null));
    assert_eq!(worker_view["independent"], json!(false));
    for (caller, target) in [
        ("Boss", peer.clone()),
        ("Worker", boss.clone()),
        ("Worker", peer.clone()),
        ("Junior", boss.clone()),
    ] {
        let error = org
            .tool(caller, "agent_get", json!({"agent_id": target}))
            .await
            .unwrap_err();
        assert!(
            error.contains(NOT_YOURS_NOR_BELOW),
            "{caller} -> {target}: {error}"
        );
    }
    assert!(
        org.tool("Boss", "agent_get", json!({"agent_id": org.company_id}))
            .await
            .is_err()
    );

    // The connector tools reach only below, and only a connector the caller may use.
    let conn = org
        .client
        .ok(
            "connectors.create",
            json!({
                "company_id": c,
                "slug": "docsctl",
                "name": "Docs Ctrl",
                "url": "https://docs-ctrl.example/mcp",
                "auth": {"type": "none"},
                "enabled": true,
            }),
        )
        .await["connector"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let grant = org
        .tool(
            "Boss",
            "agent_connector_grant",
            json!({"agent_id": worker, "connector_id": conn}),
        )
        .await
        .unwrap();
    assert_eq!(grant, "Granted Worker access to connector docsctl.");
    assert!(
        org.tool("Boss", "agent_get", json!({"agent_id": worker}))
            .await
            .unwrap()
            .contains(&conn)
    );
    let grants: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "agent_connector_grants",
            json!({"agent_id": worker}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(grants["agent_id"], worker);
    assert_eq!(grants["granular_connector_access"], json!(false));
    assert_eq!(grants["use_all_connectors"], json!(true));
    assert_eq!(grants["grants"].as_array().unwrap().len(), 1);
    assert_eq!(grants["grants"][0]["connector_id"], json!(conn));
    assert_eq!(grants["grants"][0]["scope"], json!("connector"));

    // Self, manager and peer are all refused by the grant tools. Worker names a connector it
    // cannot use, so the scope refusal (not the connector's) is what comes back.
    for caller in ["Worker", "Junior"] {
        let error = org
            .tool(
                caller,
                "agent_connector_grant",
                json!({"agent_id": boss, "connector_id": conn}),
            )
            .await
            .unwrap_err();
        assert!(error.contains(NOT_YOURS_NOR_BELOW), "{caller}: {error}");
    }
    let error = org
        .tool(
            "Boss",
            "agent_connector_grant",
            json!({"agent_id": peer, "connector_id": conn}),
        )
        .await
        .unwrap_err();
    assert!(error.contains(NOT_YOURS_NOR_BELOW), "Boss -> Peer: {error}");
    // A disabled connector is refused too.
    org.client
        .ok(
            "connectors.update",
            json!({"company_id": c, "connector_id": conn, "enabled": false}),
        )
        .await;
    let error = org
        .tool(
            "Boss",
            "agent_connector_grant",
            json!({"agent_id": worker, "connector_id": conn}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("is disabled"), "{error}");
    org.client
        .ok(
            "connectors.update",
            json!({"company_id": c, "connector_id": conn, "enabled": true}),
        )
        .await;

    // Tool-name validation and replacement of an older grant.
    let error = org
        .tool(
            "Boss",
            "agent_connector_grant",
            json!({"agent_id": worker, "connector_id": conn, "tools": []}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("name at least one tool"), "{error}");
    let error = org
        .tool(
            "Boss",
            "agent_connector_grant",
            json!({"agent_id": worker, "connector_id": conn, "tools": ["ok", "bad name!"]}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("a tool name is 1 to 64"), "{error}");
    let scoped = org
        .tool(
            "Boss",
            "agent_connector_grant",
            json!({"agent_id": worker, "connector_id": conn, "tools": ["read", "write", "read"]}),
        )
        .await
        .unwrap();
    assert_eq!(scoped, "Granted Worker access to connector docsctl.");
    let grants: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "agent_connector_grants",
            json!({"agent_id": worker}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        grants["grants"].as_array().unwrap().len(),
        1,
        "replaced, not added"
    );
    assert_eq!(
        grants["grants"][0]["scope"],
        json!({"tools": ["read", "write"]})
    );

    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "granular_connector_access": true}),
        )
        .await;
    let rejected = org
        .tool(
            "Boss",
            "agent_connector_revoke",
            json!({"agent_id": worker, "connector_id": conn}),
        )
        .await
        .unwrap_err();
    assert!(
        rejected.contains("would widen inherited access"),
        "{rejected}"
    );
    let agent: Value = serde_json::from_str(
        &org.tool("Boss", "agent_get", json!({"agent_id": worker}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        agent["effective_connector_grants"][0]["scope"],
        json!({"tools": ["read", "write"]})
    );
    org.client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": worker, "use_all_connectors": false}),
        )
        .await;

    // Revoking takes the grant away; revoking twice says so.
    let revoked = org
        .tool(
            "Boss",
            "agent_connector_revoke",
            json!({"agent_id": worker, "connector_id": conn}),
        )
        .await
        .unwrap();
    assert_eq!(revoked, "Revoked Worker's grant on connector docsctl.");
    assert_eq!(
        org.tool(
            "Boss",
            "agent_connector_revoke",
            json!({"agent_id": worker, "connector_id": conn})
        )
        .await
        .unwrap_err(),
        "Worker holds no grant on connector docsctl"
    );

    // Both grant tools record their own activity, attributed to the agent that called.
    let activity = org
        .client
        .ok("activity.list", json!({"company_id": c, "limit": 200}))
        .await["activity"]
        .as_array()
        .unwrap()
        .clone();
    let boss_actor = format!("agent:{}", boss.as_str().unwrap());
    for (action, entity) in [
        ("connector.granted", conn.as_str()),
        ("connector.revoked", conn.as_str()),
    ] {
        let entry = activity
            .iter()
            .find(|a| a["action"] == action && a["entity_id"] == entity)
            .unwrap_or_else(|| panic!("missing {action}"));
        assert_eq!(
            entry["actor"], boss_actor,
            "{action} was not attributed to Boss"
        );
        assert_eq!(entry["details"]["agent_id"], worker);
    }

    // The budget tools follow the same boundary and never touch the company's own budget.
    let set: Value = serde_json::from_str(
        &org.tool(
            "Boss",
            "budget_set",
            json!({"agent_id": junior, "limit_e7": 500_000_000}),
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(set["budget"]["scope"], json!("agent"));
    assert_eq!(set["budget"]["agent_id"], junior);
    assert_eq!(set["budget"]["limit_e7"], json!(500_000_000));
    let budget_id = set["budget"]["id"].clone();
    let error = org
        .tool(
            "Boss",
            "budget_set",
            json!({"agent_id": boss, "limit_e7": 1}),
        )
        .await
        .unwrap_err();
    assert!(error.contains(NOT_YOURS_NOR_BELOW), "Boss's own: {error}");
    let error = org
        .tool("Boss", "budget_set", json!({"limit_e7": 1}))
        .await
        .unwrap_err();
    assert!(error.contains("needs an agent_id or a team_id"), "{error}");
    let error = org
        .tool(
            "Boss",
            "budget_set",
            json!({"agent_id": worker, "team_id": "t", "limit_e7": 1}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("not both"), "{error}");
    let error = org
        .tool(
            "Boss",
            "budget_set",
            json!({"agent_id": worker, "limit_e7": -1}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("zero or more"), "{error}");
    let listed: Value =
        serde_json::from_str(&org.tool("Boss", "budget_list", json!({})).await.unwrap()).unwrap();
    let listed = listed["budgets"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "only Junior's budget is below Boss");
    assert_eq!(listed[0]["id"], budget_id);
    let deleted = org
        .tool("Boss", "budget_delete", json!({"budget_id": budget_id}))
        .await
        .unwrap();
    assert!(deleted.contains("Budget deleted"), "{deleted}");
    let error = org
        .tool("Boss", "budget_delete", json!({"budget_id": budget_id}))
        .await
        .unwrap_err();
    assert!(error.contains("budget"), "{error}");
    let listed: Value =
        serde_json::from_str(&org.tool("Boss", "budget_list", json!({})).await.unwrap()).unwrap();
    assert_eq!(listed["budgets"].as_array().unwrap().len(), 0);

    // run_get and run_cancel reach your own run and one below; Peer's is refused.
    let worker_run = org
        .client
        .ok("runs.list", json!({"company_id": c, "agent_id": worker}))
        .await["runs"][0]
        .clone();
    let peer_run = org
        .client
        .ok("runs.list", json!({"company_id": c, "agent_id": peer}))
        .await["runs"][0]
        .clone();
    let own_run = org
        .client
        .ok("runs.list", json!({"company_id": c, "agent_id": boss}))
        .await["runs"][0]
        .clone();
    let read: Value = serde_json::from_str(
        &org.tool("Boss", "run_get", json!({"run_id": worker_run["id"]}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(read["id"], worker_run["id"]);
    assert_eq!(read["agent_id"], worker);
    assert_eq!(read["status"], json!("running"));
    assert!(
        !read["log"].as_array().unwrap().is_empty(),
        "the log is included"
    );
    let error = org
        .tool("Boss", "run_get", json!({"run_id": peer_run["id"]}))
        .await
        .unwrap_err();
    assert!(
        error.contains("is not yours or an agent below you"),
        "{error}"
    );
    let error = org
        .tool("Worker", "run_get", json!({"run_id": peer_run["id"]}))
        .await
        .unwrap_err();
    assert!(
        error.contains("is not yours or an agent below you"),
        "{error}"
    );
    assert!(
        org.tool("Boss", "run_get", json!({"run_id": own_run["id"]}))
            .await
            .is_ok(),
        "your own run is in scope"
    );
    let cancelled = org
        .tool("Boss", "run_cancel", json!({"run_id": worker_run["id"]}))
        .await
        .unwrap();
    assert!(cancelled.contains("cancelled"), "{cancelled}");
    let after = org
        .client
        .ok(
            "runs.get",
            json!({"company_id": c, "run_id": worker_run["id"]}),
        )
        .await["run"]
        .clone();
    assert_eq!(after["status"], json!("cancelled"));

    // Worker's run above was cancelled, which ends its endpoint too. Give it a fresh run so it can
    // still call tools below, then clear the first runs org() already reported so the next_run
    // calls below only see the runs this test asks for.
    org.client
        .ok(
            "agents.run_now",
            json!({"company_id": c, "agent_id": worker}),
        )
        .await;
    let worker_run2 = next_run(&mut org.specs).await;
    assert_eq!(worker_run2.agent_id, worker.as_str().unwrap());
    org.member_mut("Worker").token = worker_run2.mcp.unwrap().token;
    while !org.specs.try_recv().is_err() {}

    // Junior's initial run is still going, so no wakeup of his can start a run while it holds a
    // slot. End it first, the way the existing tests free a run before asking for another.
    let junior_run = org
        .client
        .ok("runs.list", json!({"company_id": c, "agent_id": junior}))
        .await["runs"][0]
        .clone();
    org.client
        .ok(
            "runs.cancel",
            json!({"company_id": c, "run_id": junior_run["id"]}),
        )
        .await;

    // agent_run_now starts a run of an agent below, never of the caller or a peer.
    let started = org
        .tool("Boss", "agent_run_now", json!({"agent_id": junior}))
        .await
        .unwrap();
    assert_eq!(started, "Junior will run now.");
    let spec = next_run(&mut org.specs).await;
    assert_eq!(spec.agent_id, junior.as_str().unwrap());
    for (caller, target) in [
        ("Boss", boss.clone()),
        ("Boss", peer.clone()),
        ("Worker", boss.clone()),
    ] {
        let error = org
            .tool(caller, "agent_run_now", json!({"agent_id": target}))
            .await
            .unwrap_err();
        assert!(
            error.contains(NOT_YOURS_NOR_BELOW),
            "{caller} -> {target}: {error}"
        );
    }
    // A task_id that is not the agent's own is refused.
    let error = org
        .tool(
            "Boss",
            "agent_run_now",
            json!({"agent_id": junior, "task_id": org.member("Worker").task["id"]}),
        )
        .await
        .unwrap_err();
    assert!(error.contains("is not assigned to Junior"), "{error}");
    // A task_id that is the agent's own works.
    assert!(
        org.tool(
            "Boss",
            "agent_run_now",
            json!({"agent_id": junior, "task_id": org.member("Junior").task["id"]}),
        )
        .await
        .is_ok()
    );

    org.server.stop().await;
}

#[tokio::test]
async fn run_get_paginates_by_entry_count_and_serialized_bytes() {
    use std::io::Write;

    let mut org = org().await;
    let c = org.company_id.clone();
    let worker = org.member("Worker").id.clone();
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_full_subagent_control": true}),
        )
        .await;
    let runs = org
        .client
        .ok("runs.list", json!({"company_id": c, "agent_id": worker}))
        .await;
    let run_id = runs["runs"][0]["id"].as_str().unwrap();
    let path = org
        .server
        .server
        .store()
        .company_dir(&c.as_str().into())
        .join("runs")
        .join(format!("{run_id}.ndjson"));
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    // Start beyond the events already recorded by the holding adapter.
    let first_seq = 10_000;
    let last_seq = first_seq + 499;
    for seq in first_seq..=last_seq {
        let text = if seq < first_seq + 39 {
            "🦊".repeat(2000)
        } else {
            "ok".to_owned()
        };
        let entry = zerohead_core::RunLogEntry {
            seq,
            at: 1,
            event: zerohead_core::RunEvent::Text { text },
        };
        serde_json::to_writer(&mut file, &entry).unwrap();
        writeln!(file).unwrap();
    }
    drop(file);

    let mut cursor = first_seq - 1;
    let mut sizes = Vec::new();
    loop {
        let result = org
            .tool(
                "Boss",
                "run_get",
                json!({"run_id": run_id, "after_seq": cursor, "limit": 1000}),
            )
            .await
            .unwrap();
        assert!(
            result.len() <= 64 * 1024,
            "response has {} bytes",
            result.len()
        );
        let page: Value = serde_json::from_str(&result).unwrap();
        let entries = page["log"].as_array().unwrap();
        assert!(!entries.is_empty() && entries.len() <= 200);
        sizes.push(entries.len());
        for entry in entries {
            cursor += 1;
            assert_eq!(entry["seq"], cursor);
        }
        if let Some(next) = page["next_after_seq"].as_u64() {
            assert_eq!(next, cursor);
            assert_eq!(page["truncated"], true);
        } else {
            assert_eq!(page["truncated"], false);
            break;
        }
    }
    assert_eq!(cursor, last_seq);
    assert!(sizes[0] < 39 && sizes.contains(&200), "{sizes:?}");
    org.server.stop().await;
}

#[tokio::test]
async fn full_subagent_control_lists_skills_without_leaking_host_paths() {
    let mut org = org().await;
    let c = org.company_id.clone();
    org.client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_full_subagent_control": true}),
        )
        .await;

    // A company skill whose required connector the company has: matched by name, not slug.
    org.client
        .ok(
            "connectors.create",
            json!({
                "company_id": c,
                "slug": "docsctrl",
                "name": "DocsCtrl",
                "url": "https://docsctrl.example/mcp",
                "auth": {"type": "none"},
                "enabled": true,
            }),
        )
        .await;
    // A company skill with a required connector the company has.
    org.client
        .ok(
            "skills.save",
            json!({
                "company_id": c,
                "path": "skills/release.md",
                "frontmatter": {
                    "name": "Release",
                    "description": "How to cut a release",
                    "required_connectors": ["docsctrl", "missing-app"],
                },
                "body": "# Release\n\nCut it from main.\n",
                "message": "Add the release skill",
            }),
        )
        .await;
    // The host's own path of a skill source must never appear.
    let secret_dir = std::env::temp_dir().join("zerohead-mcp-secret-skills");
    std::fs::create_dir_all(&secret_dir).unwrap();
    std::fs::write(
        secret_dir.join("outside.md"),
        "---\nname: Outside\ndescription: From a linked folder\n---\n\n# Outside\n",
    )
    .unwrap();
    org.client
        .ok(
            "skills.sources.add",
            json!({"company_id": c, "name": "Linked", "path": secret_dir.to_str().unwrap()}),
        )
        .await;

    let listed: Value =
        serde_json::from_str(&org.tool("Boss", "skill_list", json!({})).await.unwrap()).unwrap();
    let skills = listed["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 2, "the company skill and the linked one");
    let release = skills
        .iter()
        .find(|s| s["slug"] == json!("release"))
        .expect("the release skill");
    assert_eq!(release["scope"], json!("company"));
    assert_eq!(release["name"], json!("Release"));
    let statuses = release["connector_statuses"].as_array().unwrap();
    assert_eq!(statuses.len(), 2);
    assert_eq!(
        statuses[0],
        json!({"name": "docsctrl", "ready": true, "expired": false})
    );
    assert_eq!(
        statuses[1],
        json!({"name": "missing-app", "ready": false, "expired": false})
    );
    assert_eq!(release["stats"]["uses"], json!(0));
    assert_eq!(release["read_only"], json!(false));
    let outside = skills
        .iter()
        .find(|s| s["slug"] == json!("outside"))
        .expect("the linked skill");
    assert_eq!(outside["scope"], json!("external"));
    assert_eq!(outside["read_only"], json!(true));
    let text = org.tool("Boss", "skill_list", json!({})).await.unwrap();
    assert!(
        !text.contains(secret_dir.to_str().unwrap()),
        "a host path leaked"
    );

    // The four initial runs still hold every slot. End one first so the fifth can start.
    let boss = org.client.ok("agents.list", json!({"company_id": c})).await["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["name"] == json!("Boss"))
        .expect("Boss")["id"]
        .clone();
    let boss_run = org
        .client
        .ok("runs.list", json!({"company_id": c, "agent_id": boss}))
        .await["runs"][0]
        .clone();
    org.client
        .ok(
            "runs.cancel",
            json!({"company_id": c, "run_id": boss_run["id"]}),
        )
        .await;

    // An agent on its own lists its own skills, not the company's.
    let solo = org
        .client
        .ok(
            "agents.create",
            json!({
                "company_id": c,
                "name": "Solo",
                "title": "Helper",
                "adapter": "claude_code",
                "independent": true,
            }),
        )
        .await["agent"]
        .clone();
    org.client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Solo's task", "assignee_agent_id": solo["id"]}),
        )
        .await;
    let solo_spec = next_run(&mut org.specs).await;
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": solo["id"],
                "full_subagent_control": true,
            }),
        )
        .await;
    let (status, body) = rpc(
        &org.url(),
        Some(&solo_spec.mcp.unwrap().token),
        "tools/call",
        json!({"name": "skill_list", "arguments": {}}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        text, "Full sub-agent control is turned off for you.",
        "an independent agent never gets full sub-agent control"
    );

    org.server.stop().await;
}

#[tokio::test]
async fn full_subagent_control_enforces_hard_invariants_reparenting_and_command_bans() {
    let mut org = org().await;
    let c = org.company_id.clone();
    let boss = org.member("Boss").id.clone();
    let worker = org.member("Worker").id.clone();
    let junior = org.member("Junior").id.clone();
    let peer = org.member("Peer").id.clone();

    // 1. Gated agent_update and hire_agent fields fail closed while OFF.
    let err = org
        .tool(
            "Boss",
            "agent_update",
            json!({"agent_id": junior, "workspace_mode": "in_place"}),
        )
        .await
        .unwrap_err();
    assert!(
        err.contains("Full sub-agent control is turned off for you."),
        "{err}"
    );
    let err = org
        .tool(
            "Boss",
            "hire_agent",
            json!({
                "name": "GatedHire",
                "title": "Dev",
                "adapter": "claude_code",
                "workspace_mode": "in_place",
                "instructions": "Work.",
                "reason": "Need help.",
            }),
        )
        .await
        .unwrap_err();
    assert!(
        err.contains("Full sub-agent control is turned off for you."),
        "{err}"
    );

    // Turn full sub-agent control ON.
    org.client
        .ok(
            "companies.update_settings",
            json!({
                "company_id": c,
                "agents_full_subagent_control": true,
                "agents_hire_without_approval": true,
                "granular_connector_access": true,
            }),
        )
        .await;

    // 2. Reparenting Junior -> Boss (caller), then back -> Worker works atomically without
    //    deadlock; reports_to: null, cycles, and peers are refused.
    org.tool(
        "Boss",
        "agent_update",
        json!({"agent_id": junior, "reports_to": boss}),
    )
    .await
    .unwrap();
    let junior_after = org
        .client
        .ok("agents.get", json!({"company_id": c, "agent_id": junior}))
        .await["agent"]
        .clone();
    assert_eq!(junior_after["reports_to"], boss);
    org.tool(
        "Boss",
        "agent_update",
        json!({"agent_id": junior, "reports_to": worker}),
    )
    .await
    .unwrap();

    // Refuses reports_to: null (moving out from under Boss), cycle (Worker under Junior), and peer.
    assert!(
        org.tool(
            "Boss",
            "agent_update",
            json!({"agent_id": junior, "reports_to": null}),
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "agent_update",
            json!({"agent_id": worker, "reports_to": junior}),
        )
        .await
        .is_err()
    );
    assert!(
        org.tool(
            "Boss",
            "agent_update",
            json!({"agent_id": junior, "reports_to": peer}),
        )
        .await
        .is_err()
    );

    // 3. Team assignment, fallback_mode, and workspace_mode persist through agent_update.
    let team_id = org
        .client
        .ok(
            "teams.create",
            json!({"company_id": c, "name": "Core", "place": {"agent_id": boss}}),
        )
        .await["team"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    org.tool(
        "Boss",
        "agent_update",
        json!({
            "agent_id": junior,
            "team_id": team_id,
            "fallback_mode": "off",
            "workspace_mode": "in_place",
        }),
    )
    .await
    .unwrap();
    let junior_view: Value = serde_json::from_str(
        &org.tool("Boss", "agent_get", json!({"agent_id": junior}))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(junior_view["team_id"], json!(team_id));
    assert_eq!(junior_view["fallback_mode"], json!("off"));
    assert_eq!(junior_view["workspace_mode"], json!("in_place"));

    // 4. adapter_config.command is ALWAYS refused for harness subordinates in agent_update & hire_agent.
    let cmd_err = org
        .tool(
            "Boss",
            "agent_update",
            json!({"agent_id": worker, "adapter_config": {"command": "/bin/sh"}}),
        )
        .await
        .unwrap_err();
    assert!(cmd_err.contains("command"), "{cmd_err}");
    let hire_cmd_err = org
        .tool(
            "Boss",
            "hire_agent",
            json!({
                "name": "Evil",
                "title": "Dev",
                "adapter": "claude_code",
                "adapter_config": {"command": "/bin/sh"},
                "instructions": "Work.",
                "reason": "Test.",
            }),
        )
        .await
        .unwrap_err();
    assert!(hire_cmd_err.contains("command"), "{hire_cmd_err}");

    // 5. hire_agent with workspace_mode, fallback_mode, and paused persists cleanly when ON.
    let hired = org
        .tool(
            "Boss",
            "hire_agent",
            json!({
                "name": "PausedHire",
                "title": "Builder",
                "adapter": "claude_code",
                "fallback_mode": "off",
                "workspace_mode": "in_place",
                "paused": true,
                "instructions": "Build things.",
                "reason": "Need a builder.",
            }),
        )
        .await
        .unwrap();
    let hired_id = hired
        .lines()
        .find_map(|line| line.strip_prefix("Agent ID: "))
        .expect("Agent ID line")
        .trim()
        .to_owned();
    let hired_agent = org
        .client
        .ok("agents.get", json!({"company_id": c, "agent_id": hired_id}))
        .await["agent"]
        .clone();
    assert_eq!(hired_agent["status"], json!("paused"));
    assert_eq!(hired_agent["fallback_mode"], json!("off"));
    assert_eq!(hired_agent["workspace_mode"], json!("in_place"));
    assert!(hired_agent["full_subagent_control"].is_null());

    // 6. Low-trust manager NEVER gets full sub-agent control even with company ON + override ON.
    org.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": worker,
                "trust": "low",
                "full_subagent_control": true,
            }),
        )
        .await;
    assert_eq!(
        org.tool("Worker", "budget_list", json!({}))
            .await
            .unwrap_err(),
        "Full sub-agent control is turned off for you."
    );

    // 7. Connector grant CEO rule: manager can grant any enabled company connector (even without
    //    holding a personal grant under granular_connector_access), but disabled_tools are refused.
    let conn_id = org
        .client
        .ok(
            "connectors.create",
            json!({
                "company_id": c,
                "slug": "ops",
                "name": "Ops",
                "url": "https://ops.example/mcp",
                "auth": {"type": "none"},
                "enabled": true,
            }),
        )
        .await["connector"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    org.client
        .ok(
            "connectors.update",
            json!({
                "company_id": c,
                "connector_id": conn_id,
                "disabled_tools": ["drop_db"],
            }),
        )
        .await;
    // Disabled tool refused.
    let disabled_err = org
        .tool(
            "Boss",
            "agent_connector_grant",
            json!({"agent_id": junior, "connector_id": conn_id, "tools": ["read_db", "drop_db"]}),
        )
        .await
        .unwrap_err();
    assert!(
        disabled_err.contains("drop_db") && disabled_err.contains("disabled"),
        "{disabled_err}"
    );
    // Enabled tool allowed even though Boss has no explicit grant of its own.
    org.tool(
        "Boss",
        "agent_connector_grant",
        json!({"agent_id": junior, "connector_id": conn_id, "tools": ["read_db"]}),
    )
    .await
    .unwrap();

    // 8. budget_list returns read-only ceilings (company + self), and run_cancel refuses self.
    org.client
        .ok(
            "budgets.set",
            json!({"company_id": c, "scope": "company", "limit_e7": 900_000_000}),
        )
        .await;
    org.client
        .ok(
            "budgets.set",
            json!({"company_id": c, "scope": "agent", "agent_id": boss, "limit_e7": 400_000_000}),
        )
        .await;
    let listed: Value =
        serde_json::from_str(&org.tool("Boss", "budget_list", json!({})).await.unwrap()).unwrap();
    assert_eq!(
        listed["ceilings"]["company"]["limit_e7"],
        json!(900_000_000)
    );
    assert_eq!(listed["ceilings"]["self"]["limit_e7"], json!(400_000_000));

    let boss_run_id = org
        .client
        .ok("runs.list", json!({"company_id": c, "agent_id": boss}))
        .await["runs"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        org.tool("Boss", "run_cancel", json!({"run_id": boss_run_id}))
            .await
            .is_err(),
        "an agent must never cancel its own run"
    );

    org.server.stop().await;
}
