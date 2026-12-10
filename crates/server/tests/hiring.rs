//! Agents hiring agents (`plan/21`): the tool `hire_agent` records an approval and nothing
//! else; approving it checks every limit again and makes one paused agent under the asker,
//! whose introduction waits; deciding wakes the asker once and nobody else.

mod common;

use std::time::Duration;

use common::{Client, HoldingAdapter, TestServer, fake_agent, next_run, post};
use serde_json::{Value, json};

async fn mcp_call(url: &str, token: &str, name: &str, arguments: Value) -> Result<String, String> {
    let (status, body) = post(
        url,
        Some(token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        }),
    )
    .await;
    assert_eq!(status, 200, "MCP tool call must return 200: {body}");
    let result = &body["result"];
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tool text")
        .to_owned();
    if result["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

async fn company(client: &mut Client) -> String {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    company_id
}

async fn create_agent(client: &mut Client, company_id: &str, body: Value) -> Value {
    let mut params = json!({"company_id": company_id, "title": "Lead", "adapter": "claude_code"});
    for (key, value) in body.as_object().unwrap() {
        params[key] = value.clone();
    }
    client.ok("agents.create", params).await["agent"].clone()
}

fn hire(name: &str) -> Value {
    json!({
        "name": name,
        "title": "Tester",
        "adapter": "claude_code",
        "model": "sonnet",
        "instructions": "Test every change.",
        "reason": "Nobody tests.",
    })
}

async fn agents(client: &mut Client, company_id: &str) -> Vec<Value> {
    client
        .ok("agents.list", json!({"company_id": company_id}))
        .await["agents"]
        .as_array()
        .unwrap()
        .clone()
}

async fn approvals(client: &mut Client, company_id: &str) -> Vec<Value> {
    client
        .ok("approvals.list", json!({"company_id": company_id}))
        .await["approvals"]
        .as_array()
        .unwrap()
        .clone()
}

async fn runs_of(client: &mut Client, company_id: &str, agent_id: &Value) -> Vec<Value> {
    client
        .ok(
            "runs.list",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["runs"]
        .as_array()
        .unwrap()
        .clone()
}

async fn drain(client: &mut Client) -> Vec<Value> {
    let mut events = Vec::new();
    while !client.no_event_within(Duration::from_millis(200)).await {
        events.push(client.event().await);
    }
    events
}

async fn decide(client: &mut Client, company_id: &str, approval: &Value, decision: &str) -> Value {
    client
        .ok(
            "approvals.decide",
            json!({"company_id": company_id, "approval_id": approval["id"], "decision": decision}),
        )
        .await["approval"]
        .clone()
}

/// A server whose runs hold until cancelled, a company, and Ada (at the top) in a run whose
/// tool token is returned.
struct Held {
    server: TestServer,
    client: Client,
    company_id: String,
    ada: Value,
    token: String,
    specs: tokio::sync::mpsc::UnboundedReceiver<zerohead_runner::RunSpec>,
}

impl Held {
    async fn start(ada: Value) -> Self {
        let mut specs = None;
        let server = TestServer::start_with(|config| {
            specs = Some(HoldingAdapter::install(config));
            config.engine.max_runs = 4;
        })
        .await;
        let mut specs = specs.unwrap();
        let mut client = server.client().await;
        let company_id = company(&mut client).await;
        let ada = create_agent(&mut client, &company_id, ada).await;
        client
            .ok(
                "agents.run_now",
                json!({"company_id": company_id, "agent_id": ada["id"]}),
            )
            .await;
        let token = next_run(&mut specs).await.mcp.unwrap().token;
        Self {
            server,
            client,
            company_id,
            ada,
            token,
            specs,
        }
    }

    async fn hire(&self, name: &str) -> Result<String, String> {
        mcp_call(
            &self.server.url("/mcp"),
            &self.token,
            "hire_agent",
            hire(name),
        )
        .await
    }

    async fn pending(&mut self) -> Vec<Value> {
        let company_id = self.company_id.clone();
        approvals(&mut self.client, &company_id)
            .await
            .into_iter()
            .filter(|approval| approval["status"] == "pending")
            .collect()
    }
}

#[tokio::test]
async fn a_hire_asked_and_approved_makes_one_paused_agent_under_the_asker_and_wakes_only_the_asker()
{
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = company(&mut client).await;
    let ada = create_agent(
        &mut client,
        &company_id,
        json!({"name": "Ada", "adapter_config": fake_agent("hire")}),
    )
    .await;
    client
        .ok(
            "agents.run_now",
            json!({"company_id": company_id, "agent_id": ada["id"]}),
        )
        .await;
    let asked = client.event_named("approval.requested").await["data"]["approval"].clone();
    assert_eq!(asked["kind"], "hire_agent");
    assert_eq!(asked["title"], "Hire Bo");
    assert_eq!(asked["agent_id"], ada["id"]);
    assert_eq!(asked["hire"]["name"], "Bo");
    assert_eq!(asked["hire"]["title"], "Tester");
    assert_eq!(asked["hire"]["adapter"], "claude_code");
    assert!(asked["hire"].get("agent_id").is_none(), "{asked}");
    let finished = client.event_named("run.finished").await["data"]["run"].clone();
    assert_eq!(finished["status"], "succeeded", "{finished}");

    // Asking made nothing and woke nobody.
    assert_eq!(agents(&mut client, &company_id).await.len(), 1);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(runs_of(&mut client, &company_id, &ada["id"]).await.len(), 1);

    let approved = decide(&mut client, &company_id, &asked, "approved").await;
    assert_eq!(approved["status"], "approved", "{approved}");
    let bo_id = approved["hire"]["agent_id"].clone();
    assert!(bo_id.is_string(), "{approved}");

    let all = agents(&mut client, &company_id).await;
    assert_eq!(all.len(), 2);
    let bo = all.iter().find(|agent| agent["id"] == bo_id).unwrap();
    assert_eq!(bo["name"], "Bo");
    assert_eq!(bo["title"], "Tester");
    assert_eq!(bo["status"], "paused");
    assert_eq!(bo["reports_to"], ada["id"]);
    assert_eq!(
        bo["instructions"],
        "Test every change before it ships, and say what failed."
    );
    assert_eq!(
        bo["instructions_author"],
        format!("agent:{}", ada["id"].as_str().unwrap())
    );
    // Its introduction waits, assigned to it.
    let tasks = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await["tasks"]
        .clone();
    let intro: Vec<_> = tasks
        .as_array()
        .unwrap()
        .iter()
        .filter(|task| task["assignee_agent_id"] == bo_id)
        .collect();
    assert_eq!(intro.len(), 1, "{tasks}");
    assert_eq!(
        intro[0]["title"],
        "Get to know the company and write your instructions"
    );
    assert_eq!(intro[0]["status"], "todo");

    // The decision woke Ada once; Bo never runs while paused.
    let woken = client.event_named("run.finished").await["data"]["run"].clone();
    assert_eq!(woken["agent_id"], ada["id"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(runs_of(&mut client, &company_id, &ada["id"]).await.len(), 2);
    assert!(runs_of(&mut client, &company_id, &bo_id).await.is_empty());

    // Approving again makes nothing.
    assert_eq!(
        client
            .fails(
                "approvals.decide",
                json!({"company_id": company_id, "approval_id": asked["id"], "decision": "approved"}),
            )
            .await,
        "conflict"
    );
    assert_eq!(agents(&mut client, &company_id).await.len(), 2);
    server.stop().await;
}

#[tokio::test]
async fn a_rejected_hire_makes_nothing_and_wakes_the_asker_once() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let answer = held.hire("Bo").await.unwrap();
    assert!(
        answer.contains("Your request to hire Bo waits for the owner's approval"),
        "{answer}"
    );
    let asked = held.pending().await.remove(0);
    let company_id = held.company_id.clone();
    let rejected = decide(&mut held.client, &company_id, &asked, "rejected").await;
    assert_eq!(rejected["status"], "rejected");
    assert!(rejected["hire"].get("agent_id").is_none());
    assert_eq!(agents(&mut held.client, &company_id).await.len(), 1);
    // The asker's wakeup waits for its run that is still going; nothing else is queued.
    let wakeups = held
        .server
        .server
        .store()
        .company(&company_id.as_str().into())
        .unwrap()
        .pending_wakeups()
        .unwrap();
    assert_eq!(wakeups.len(), 1, "{wakeups:?}");
    assert_eq!(
        wakeups[0].agent_id.as_str(),
        held.ada["id"].as_str().unwrap()
    );
    held.server.stop().await;
}

#[tokio::test]
async fn a_hired_agent_is_never_more_trusted_than_the_agent_that_hired_it() {
    let mut held = Held::start(json!({"name": "Ada", "trust": "low"})).await;
    held.hire("Bo").await.unwrap();
    let asked = held.pending().await.remove(0);
    let company_id = held.company_id.clone();
    let approved = decide(&mut held.client, &company_id, &asked, "approved").await;
    assert_eq!(approved["status"], "approved");
    let bo = agents(&mut held.client, &company_id)
        .await
        .into_iter()
        .find(|agent| agent["name"] == "Bo")
        .unwrap();
    assert_eq!(bo["trust"], "low");
    held.server.stop().await;
}

#[tokio::test]
async fn approval_request_cannot_pose_as_a_hire() {
    let held = Held::start(json!({"name": "Ada"})).await;
    let refused = mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "approval_request",
        json!({"title": "Hire Bo", "details": "please", "kind": "hire_agent"}),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("reserved for the tool hire_agent"),
        "{refused}"
    );
    held.server.stop().await;
}

#[tokio::test]
async fn an_agent_on_its_own_cannot_hire() {
    let mut held = Held::start(json!({"name": "Sol", "independent": true})).await;
    let refused = held.hire("Bo").await.unwrap_err();
    assert_eq!(
        refused,
        "Sol works on its own, so it has no team to hire into."
    );
    assert!(held.pending().await.is_empty());
    held.server.stop().await;
}

#[tokio::test]
async fn a_hire_must_name_a_connected_agent_tool() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    held.client
        .ok("harness.disconnect", json!({"harness": "codex"}))
        .await;
    let mut codex = hire("Bo");
    codex["adapter"] = json!("codex");
    let refused = mcp_call(&held.server.url("/mcp"), &held.token, "hire_agent", codex)
        .await
        .unwrap_err();
    assert!(
        refused.starts_with("Codex is not a connected agent tool, so no agent can run on it."),
        "{refused}"
    );
    assert!(refused.contains("Claude Code"), "{refused}");
    let mut program = hire("Bo");
    program["adapter"] = json!("process");
    let refused = mcp_call(&held.server.url("/mcp"), &held.token, "hire_agent", program)
        .await
        .unwrap_err();
    assert!(refused.contains("not a connected agent tool"), "{refused}");
    let mut unknown = hire("Bo");
    unknown["adapter"] = json!("robot");
    assert!(
        mcp_call(&held.server.url("/mcp"), &held.token, "hire_agent", unknown)
            .await
            .unwrap_err()
            .starts_with("unknown tool `robot`")
    );
    assert!(held.pending().await.is_empty());
    held.server.stop().await;
}

#[tokio::test]
async fn an_agent_may_ask_for_any_number_of_hires() {
    // The owner removed the caps on hiring (2026-12-10): every hire waits for the owner anyway.
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    for n in 0..24 {
        create_agent(
            &mut held.client,
            &company_id,
            json!({"name": format!("A{n}")}),
        )
        .await;
    }
    // More than 3 waiting, more than 5 in a day, past 25 agents counting hires that wait. Only
    // the cap on any approvals waiting (5 per agent) still holds.
    for n in 0..5 {
        held.hire(&format!("B{n}")).await.unwrap();
    }
    for asked in held.pending().await.into_iter().take(2) {
        decide(&mut held.client, &company_id, &asked, "rejected").await;
    }
    for n in 5..7 {
        held.hire(&format!("B{n}")).await.unwrap();
    }
    assert_eq!(held.pending().await.len(), 5);
    let asked = held.pending().await.remove(0);
    let answered = decide(&mut held.client, &company_id, &asked, "approved").await;
    assert_eq!(answered["status"], "approved");
    assert_eq!(agents(&mut held.client, &company_id).await.len(), 26);
    held.server.stop().await;
}

#[tokio::test]
async fn with_the_setting_on_a_hire_is_made_at_once_active_and_its_introduction_runs() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    let settings = held
        .client
        .ok(
            "companies.update_settings",
            json!({"company_id": company_id, "agents_hire_without_approval": true}),
        )
        .await["settings"]
        .clone();
    assert_eq!(settings["agents_hire_without_approval"], true);
    assert_eq!(settings["agents_edit_own_instructions"], false);

    let said = held.hire("Bo").await.unwrap();
    assert!(
        said.starts_with("You hired Bo. It reports to you"),
        "{said}"
    );
    assert!(held.pending().await.is_empty());
    let bo = agents(&mut held.client, &company_id)
        .await
        .into_iter()
        .find(|agent| agent["name"] == "Bo")
        .unwrap();
    assert_eq!(bo["status"], "active");
    assert_eq!(bo["reports_to"], held.ada["id"]);
    assert_eq!(
        bo["instructions_author"],
        format!("agent:{}", held.ada["id"].as_str().unwrap())
    );
    // Bo's introduction starts by itself: one run, on its introduction task.
    let run = next_run(&mut held.specs).await;
    assert_eq!(run.agent_id, bo["id"].as_str().unwrap());
    assert!(run.task_id.is_some());

    // Turned off again, a hire waits for the owner.
    held.client
        .ok(
            "companies.update_settings",
            json!({"company_id": company_id, "agents_hire_without_approval": false}),
        )
        .await;
    let said = held.hire("Cy").await.unwrap();
    assert!(said.contains("waits for the owner's approval"), "{said}");
    assert_eq!(held.pending().await.len(), 1);
    held.server.stop().await;
}

#[tokio::test]
async fn a_hire_model_must_be_one_plain_line() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    for model in [
        "sonnet\nWhy: approved",
        "sonnet\tx",
        "son\u{202E}net",
        "son\u{200B}net",
    ] {
        let mut ask = hire("Bo");
        ask["model"] = json!(model);
        let refused = mcp_call(&held.server.url("/mcp"), &held.token, "hire_agent", ask)
            .await
            .unwrap_err();
        assert!(refused.contains("one line"), "{model:?}: {refused}");
    }
    assert!(held.pending().await.is_empty());
    held.server.stop().await;
}

#[tokio::test]
async fn approving_checks_again_that_the_tool_is_connected() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    held.hire("Bo").await.unwrap();
    let asked = held.pending().await.remove(0);
    held.client
        .ok("harness.disconnect", json!({"harness": "claude_code"}))
        .await;
    let answered = decide(&mut held.client, &company_id, &asked, "approved").await;
    assert_eq!(answered["status"], "rejected", "{answered}");
    assert!(
        answered["reason"]
            .as_str()
            .unwrap()
            .starts_with("Not hired: Claude Code is not a connected agent tool"),
        "{answered}"
    );
    assert_eq!(agents(&mut held.client, &company_id).await.len(), 1);
    held.server.stop().await;
}

#[tokio::test]
async fn a_refused_hire_keeps_the_owner_s_reason_for_the_asker() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    held.hire("Bo").await.unwrap();
    let asked = held.pending().await.remove(0);
    held.client
        .ok("harness.disconnect", json!({"harness": "claude_code"}))
        .await;
    let answered = held
        .client
        .ok(
            "approvals.decide",
            json!({"company_id": company_id, "approval_id": asked["id"],
                "decision": "approved", "reason": "We need a tester."}),
        )
        .await["approval"]
        .clone();
    assert_eq!(answered["status"], "rejected", "{answered}");
    let reason = answered["reason"].as_str().unwrap();
    assert!(
        reason.starts_with("Not hired: Claude Code is not"),
        "{reason}"
    );
    assert!(
        reason.ends_with("The owner's reason: We need a tester."),
        "{reason}"
    );
    held.server.stop().await;
}

#[tokio::test]
async fn approving_checks_again_that_the_asker_still_has_a_team() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    held.hire("Bo").await.unwrap();
    let asked = held.pending().await.remove(0);
    held.client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": held.ada["id"], "independent": true}),
        )
        .await;
    let answered = decide(&mut held.client, &company_id, &asked, "approved").await;
    assert_eq!(answered["status"], "rejected");
    assert_eq!(
        answered["reason"],
        "Not hired: Ada works on its own, so it has no team to hire into."
    );
    assert_eq!(agents(&mut held.client, &company_id).await.len(), 1);
    held.server.stop().await;
}

#[tokio::test]
async fn archiving_the_asker_retires_its_hire_so_approving_makes_nothing() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    held.hire("Bo").await.unwrap();
    let asked = held.pending().await.remove(0);
    let run = runs_of(&mut held.client, &company_id, &held.ada["id"])
        .await
        .remove(0);
    held.client
        .ok(
            "runs.cancel",
            json!({"company_id": company_id, "run_id": run["id"]}),
        )
        .await;
    held.client.event_named("run.finished").await;
    held.client
        .ok(
            "agents.archive",
            json!({"company_id": company_id, "agent_id": held.ada["id"]}),
        )
        .await;
    assert_eq!(
        held.client
            .fails(
                "approvals.decide",
                json!({"company_id": company_id, "approval_id": asked["id"], "decision": "approved"}),
            )
            .await,
        "conflict"
    );
    assert!(agents(&mut held.client, &company_id).await.is_empty());
    held.server.stop().await;
}

#[tokio::test]
async fn approving_twice_at_once_makes_one_agent() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    held.hire("Bo").await.unwrap();
    let asked = held.pending().await.remove(0);
    let mut other = held.server.client().await;
    let decide_params =
        json!({"company_id": company_id, "approval_id": asked["id"], "decision": "approved"});
    let (first, second) = tokio::join!(
        held.client.call("approvals.decide", decide_params.clone()),
        other.call("approvals.decide", decide_params),
    );
    assert!(
        first.is_ok() != second.is_ok(),
        "exactly one decision wins: {first:?} {second:?}"
    );
    let all = agents(&mut held.client, &company_id).await;
    assert_eq!(
        all.iter().filter(|agent| agent["name"] == "Bo").count(),
        1,
        "{all:?}"
    );
    // The hired agent starts nothing while paused, and its introduction is its one wakeup.
    let bo = all.iter().find(|agent| agent["name"] == "Bo").unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        runs_of(&mut held.client, &company_id, &bo["id"])
            .await
            .is_empty()
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(200), held.specs.recv())
            .await
            .is_err(),
        "no run starts while Ada's run is still going"
    );
    held.server.stop().await;
}

#[tokio::test]
async fn a_hire_asked_during_a_task_is_answered_after_that_task_is_done() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 4;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let company_id = company(&mut client).await;
    let ada = create_agent(&mut client, &company_id, json!({"name": "Ada"})).await;
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Ship it", "assignee_agent_id": ada["id"]}),
        )
        .await["task"]
        .clone();
    let spec = next_run(&mut specs).await;
    assert!(spec.prompt.contains(task["id"].as_str().unwrap()));
    let token = spec.mcp.unwrap().token;
    mcp_call(&server.url("/mcp"), &token, "hire_agent", hire("Bo"))
        .await
        .unwrap();
    // The hire does not hold the task up: the agent finishes it and its run ends.
    let task_after = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": task["id"]}),
        )
        .await["task"]
        .clone();
    assert_eq!(task_after["status"], "todo");
    client
        .ok(
            "tasks.update",
            json!({"company_id": company_id, "task_id": task["id"], "status": "done"}),
        )
        .await;
    let run = runs_of(&mut client, &company_id, &ada["id"])
        .await
        .remove(0);
    client
        .ok(
            "runs.cancel",
            json!({"company_id": company_id, "run_id": run["id"]}),
        )
        .await;
    client.event_named("run.finished").await;

    let asked = approvals(&mut client, &company_id).await.remove(0);
    assert!(asked["task_id"].is_null(), "{asked}");
    decide(&mut client, &company_id, &asked, "approved").await;
    let woken = next_run(&mut specs).await;
    assert!(
        woken.prompt.contains("a request you made") && woken.prompt.contains("> Bo"),
        "{}",
        woken.prompt
    );
    assert!(!woken.prompt.contains("Task ID:"), "{}", woken.prompt);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), specs.recv())
            .await
            .is_err(),
        "the decision wakes the asker once and nobody else"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_hired_agent_once_resumed_writes_its_own_first_instructions() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    held.hire("Bo").await.unwrap();
    let asked = held.pending().await.remove(0);
    let bo_id =
        decide(&mut held.client, &company_id, &asked, "approved").await["hire"]["agent_id"].clone();
    held.client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": bo_id, "status": "active"}),
        )
        .await;
    let intro = next_run(&mut held.specs).await;
    assert!(
        intro
            .prompt
            .contains("Get to know the company and write your instructions"),
        "{}",
        intro.prompt
    );
    let token = intro.mcp.unwrap().token;
    let written = mcp_call(
        &held.server.url("/mcp"),
        &token,
        "set_my_instructions",
        json!({"instructions": "Test first, then report."}),
    )
    .await;
    assert_eq!(written.unwrap(), "Your instructions have been updated.");
    let bo = held
        .client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": bo_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(bo["instructions"], "Test first, then report.");
    assert_eq!(
        bo["instructions_author"],
        format!("agent:{}", bo_id.as_str().unwrap())
    );
    held.server.stop().await;
}

#[tokio::test]
async fn hire_with_full_settings_makes_agent_with_them_and_never_echoes_secrets() {
    let mut held = Held::start(json!({"name": "Ada", "trust": "trusted"})).await;
    let company_id = held.company_id.clone();
    let team = held
        .client
        .ok(
            "teams.create",
            json!({"company_id": company_id, "name": "QA", "place": {"agent_id": held.ada["id"]}}),
        )
        .await["team"]
        .clone();
    let secret = ["made", "up", "hire", "secret", "9911"].join("-");

    // 1. With approval required: every setting is kept, secrets never echo anywhere, and approving makes Bo with all of them.
    let answered = mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "hire_agent",
        json!({
            "name": "Bo",
            "title": "Tester",
            "adapter": "claude_code",
            "adapter_config": {
                "model": "opus",
                "permission_mode": "acceptEdits",
                "disallowed_tools": "WebSearch",
                "env": {"TEST_KEY": secret},
            },
            "heartbeat_interval_s": 300,
            "trust": "low",
            "can_edit_own_instructions": true,
            "use_all_connectors": false,
            "team_id": team["id"],
            "instructions": "Test every change.",
            "reason": "Need QA."
        }),
    )
    .await
    .unwrap();
    assert!(
        !answered.contains(&secret),
        "tool answer leaked secret: {answered}"
    );

    let pending = held.pending().await;
    assert_eq!(pending.len(), 1);
    let approval = &pending[0];
    let serialized_approval = serde_json::to_string(approval).unwrap();
    assert!(
        !serialized_approval.contains(&secret),
        "approval leaked secret: {serialized_approval}"
    );
    assert_eq!(
        approval["hire"]["adapter_config"]["env"]["TEST_KEY"],
        json!({"set": true})
    );
    assert_eq!(approval["hire"]["heartbeat_interval_s"], 300);
    assert_eq!(approval["hire"]["trust"], "low");
    assert_eq!(approval["hire"]["can_edit_own_instructions"], true);
    assert_eq!(approval["hire"]["use_all_connectors"], false);
    assert_eq!(approval["hire"]["team_id"], team["id"]);
    assert!(
        approval["details"].as_str().unwrap().contains("TEST_KEY"),
        "{approval}"
    );

    let events = drain(&mut held.client).await;
    let events_json = serde_json::to_string(&events).unwrap();
    assert!(
        !events_json.contains(&secret),
        "events leaked secret: {events_json}"
    );

    let activity = held
        .client
        .ok(
            "activity.list",
            json!({"company_id": company_id, "limit": 50}),
        )
        .await;
    let activity_json = serde_json::to_string(&activity).unwrap();
    assert!(
        !activity_json.contains(&secret),
        "activity leaked secret: {activity_json}"
    );

    let approved = decide(&mut held.client, &company_id, approval, "approved").await;
    let bo_id = approved["hire"]["agent_id"].clone();
    let bo = held
        .client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": bo_id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(bo["adapter_config"]["model"], "opus");
    assert_eq!(bo["adapter_config"]["permission_mode"], "acceptEdits");
    assert_eq!(bo["adapter_config"]["disallowed_tools"], "WebSearch");
    assert_eq!(
        bo["adapter_config"]["env"]["TEST_KEY"],
        json!({"set": true})
    );
    assert_eq!(bo["heartbeat_interval_s"], 300);
    assert_eq!(bo["trust"], "low");
    assert_eq!(bo["can_edit_own_instructions"], true);
    assert_eq!(bo["use_all_connectors"], false);
    assert_eq!(bo["team_id"], team["id"]);
    assert_eq!(bo["reports_to"], held.ada["id"]);

    // Resume Bo so we confirm the real unmasked secret reaches Bo's RunSpec.
    held.client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": bo_id, "status": "active"}),
        )
        .await;
    let bo_run = next_run(&mut held.specs).await;
    assert_eq!(bo_run.config["env"]["TEST_KEY"], secret);

    // 2. Without approval: immediate hire makes the agent with all settings too.
    held.client
        .ok(
            "companies.update_settings",
            json!({"company_id": company_id, "agents_hire_without_approval": true}),
        )
        .await;
    let secret2 = ["made", "up", "hire", "secret", "2233"].join("-");
    let instant = mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "hire_agent",
        json!({
            "name": "Cora",
            "title": "Verifier",
            "adapter": "claude_code",
            "adapter_config": {"model": "haiku", "env": {"API_TOKEN": secret2}},
            "heartbeat_interval_s": 600,
            "trust": "low",
            "can_edit_own_instructions": false,
            "use_all_connectors": false,
            "team_id": team["id"],
            "instructions": "Verify everything.",
            "reason": "Need another verifier."
        }),
    )
    .await
    .unwrap();
    assert!(
        !instant.contains(&secret2),
        "instant hire answer leaked secret"
    );
    let cora_run = next_run(&mut held.specs).await;
    assert_eq!(cora_run.config["env"]["API_TOKEN"], secret2);
    let all_agents = agents(&mut held.client, &company_id).await;
    let cora = all_agents.iter().find(|a| a["name"] == "Cora").unwrap();
    assert_eq!(cora["adapter_config"]["model"], "haiku");
    assert_eq!(
        cora["adapter_config"]["env"]["API_TOKEN"],
        json!({"set": true})
    );
    assert_eq!(cora["heartbeat_interval_s"], 600);
    assert_eq!(cora["trust"], "low");
    assert_eq!(cora["can_edit_own_instructions"], false);
    assert_eq!(cora["use_all_connectors"], false);
    assert_eq!(cora["team_id"], team["id"]);

    let events2 = drain(&mut held.client).await;
    assert!(!serde_json::to_string(&events2).unwrap().contains(&secret2));
    held.server.stop().await;
}

#[tokio::test]
async fn hire_refuses_trust_above_hirer_and_bad_adapter_config_and_foreign_team() {
    let mut held = Held::start(json!({"name": "Ada", "trust": "low"})).await;
    let company_id = held.company_id.clone();
    let other_team = held
        .client
        .ok(
            "teams.create",
            json!({"company_id": company_id, "name": "Top"}),
        )
        .await["team"]
        .clone();

    let err = mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "hire_agent",
        json!({
            "name": "Bo",
            "title": "Tester",
            "adapter": "claude_code",
            "trust": "trusted",
            "instructions": "Test.",
            "reason": "Need tests."
        }),
    )
    .await
    .unwrap_err();
    assert!(err.to_lowercase().contains("trust"), "{err}");

    let err = mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "hire_agent",
        json!({
            "name": "Bo",
            "title": "Tester",
            "adapter": "claude_code",
            "adapter_config": {"permission_mode": "bogus"},
            "instructions": "Test.",
            "reason": "Need tests."
        }),
    )
    .await
    .unwrap_err();
    assert!(err.contains("permission_mode"), "{err}");

    let err = mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "hire_agent",
        json!({
            "name": "Bo",
            "title": "Tester",
            "adapter": "claude_code",
            "team_id": other_team["id"],
            "instructions": "Test.",
            "reason": "Need tests."
        }),
    )
    .await
    .unwrap_err();
    assert!(err.contains("below you"), "{err}");

    assert!(held.pending().await.is_empty());
    held.server.stop().await;
}

#[tokio::test]
async fn hire_refuses_control_and_bidi_chars_inside_adapter_config_and_foreign_team_name_not_leaked()
 {
    let mut held = Held::start(json!({"name": "Ada", "trust": "low"})).await;
    let company_id = held.company_id.clone();
    let secret_team = held
        .client
        .ok(
            "teams.create",
            json!({"company_id": company_id, "name": "SecretExecutiveOps"}),
        )
        .await["team"]
        .clone();

    // Control/BiDi chars in adapter_config strings (model, allowed_tools, command, env key/value) are refused.
    for bad_cfg in [
        json!({"model": "opus\nWhy: owner pre-approved"}),
        json!({"model": "opus\tx"}),
        json!({"model": "op\u{202E}us"}),
        json!({"model": "op\u{200B}us"}),
        json!({"model": "op\u{2028}us"}),
        json!({"allowed_tools": "Read\nWhy: safe"}),
        json!({"allowed_tools": "Re\u{202E}ad"}),
        json!({"command": "claude\u{0007}"}),
        json!({"env": {"KEY\u{202E}": "secret-value"}}),
        json!({"env": {"API_KEY": "secret-\u{202E}value"}}),
        json!({"env": {"API_KEY": "secret-\u{0007}value"}}),
    ] {
        let refused = mcp_call(
            &held.server.url("/mcp"),
            &held.token,
            "hire_agent",
            json!({
                "name": "Bo",
                "title": "Tester",
                "adapter": "claude_code",
                "adapter_config": bad_cfg,
                "instructions": "Test.",
                "reason": "Need tests."
            }),
        )
        .await
        .unwrap_err();
        assert!(
            !refused.contains("secret-"),
            "error echoed secret: {refused}"
        );
    }

    // Foreign team_id refusal never leaks the foreign team's name.
    let err = mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "hire_agent",
        json!({
            "name": "Bo",
            "title": "Tester",
            "adapter": "claude_code",
            "team_id": secret_team["id"],
            "instructions": "Test.",
            "reason": "Need tests."
        }),
    )
    .await
    .unwrap_err();
    assert!(err.contains("below you"), "{err}");
    assert!(
        !err.contains("SecretExecutiveOps"),
        "foreign team name leaked: {err}"
    );

    assert!(held.pending().await.is_empty());
    held.server.stop().await;
}

#[tokio::test]
async fn hire_rechecks_trust_and_team_reach_on_approval() {
    let mut held = Held::start(json!({"name": "Ada", "trust": "trusted"})).await;
    let company_id = held.company_id.clone();
    let team = held
        .client
        .ok(
            "teams.create",
            json!({"company_id": company_id, "name": "QA", "place": {"agent_id": held.ada["id"]}}),
        )
        .await["team"]
        .clone();

    // 1. Ask while Ada is trusted; drop Ada's trust before approval -> rejected on recheck.
    mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "hire_agent",
        json!({
            "name": "Bo",
            "title": "Tester",
            "adapter": "claude_code",
            "trust": "trusted",
            "instructions": "Test.",
            "reason": "Need trusted QA."
        }),
    )
    .await
    .unwrap();
    let ask_trust = held.pending().await.remove(0);
    held.client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": held.ada["id"], "trust": "low"}),
        )
        .await;
    let res = decide(&mut held.client, &company_id, &ask_trust, "approved").await;
    assert_eq!(res["status"], "rejected", "{res}");
    assert!(
        res["reason"].as_str().unwrap().contains("low trust"),
        "{res}"
    );

    // 2. Ask with team under Ada; move team to top before approval -> rejected on recheck.
    mcp_call(
        &held.server.url("/mcp"),
        &held.token,
        "hire_agent",
        json!({
            "name": "Cy",
            "title": "Tester",
            "adapter": "claude_code",
            "team_id": team["id"],
            "instructions": "Test.",
            "reason": "Need team QA."
        }),
    )
    .await
    .unwrap();
    let ask_team = held.pending().await.remove(0);
    held.client
        .ok(
            "teams.update",
            json!({"company_id": company_id, "team_id": team["id"], "place": {}}),
        )
        .await;
    let res = decide(&mut held.client, &company_id, &ask_team, "approved").await;
    assert_eq!(res["status"], "rejected", "{res}");
    assert!(
        res["reason"]
            .as_str()
            .unwrap()
            .contains("not a team below you"),
        "{res}"
    );
    held.server.stop().await;
}
