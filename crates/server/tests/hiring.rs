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
async fn a_company_holds_at_most_25_agents_counting_hires_that_wait() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    // Ada and 23 more make 24; one hire waiting makes 25.
    for n in 0..23 {
        create_agent(
            &mut held.client,
            &company_id,
            json!({"name": format!("A{n}")}),
        )
        .await;
    }
    held.hire("Bo").await.unwrap();
    let refused = held.hire("Cy").await.unwrap_err();
    assert_eq!(
        refused,
        "The company has 25 agents, the most it can have, counting hires that wait for the owner."
    );
    assert_eq!(held.pending().await.len(), 1);
    held.server.stop().await;
}

#[tokio::test]
async fn an_agent_may_leave_three_hires_waiting_and_ask_for_five_a_day() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    for name in ["B1", "B2", "B3"] {
        held.hire(name).await.unwrap();
    }
    let refused = held.hire("B4").await.unwrap_err();
    assert_eq!(
        refused,
        "You already have 3 hires waiting for the owner. Wait for the owner to decide them."
    );
    for asked in held.pending().await.into_iter().take(2) {
        decide(&mut held.client, &company_id, &asked, "rejected").await;
    }
    held.hire("B4").await.unwrap();
    held.hire("B5").await.unwrap();
    let asked = held.pending().await.remove(0);
    decide(&mut held.client, &company_id, &asked, "rejected").await;
    assert_eq!(held.pending().await.len(), 2);
    let refused = held.hire("B6").await.unwrap_err();
    assert_eq!(
        refused,
        "You have asked to hire 5 agents today, the most in one day. Ask again tomorrow."
    );
    // Refusals are on the record, as every tool call is.
    let activity = held
        .client
        .ok("activity.list", json!({"company_id": company_id}))
        .await["activity"]
        .clone();
    let hires: Vec<_> = activity
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["action"] == "tool.hire_agent")
        .collect();
    assert_eq!(hires.len(), 7, "{activity}");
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
async fn approving_checks_again_that_the_company_has_room() {
    let mut held = Held::start(json!({"name": "Ada"})).await;
    let company_id = held.company_id.clone();
    held.hire("Bo").await.unwrap();
    let asked = held.pending().await.remove(0);
    // The owner makes the company full by hand while the hire waits.
    for n in 0..24 {
        create_agent(
            &mut held.client,
            &company_id,
            json!({"name": format!("A{n}")}),
        )
        .await;
    }
    let answered = decide(&mut held.client, &company_id, &asked, "approved").await;
    assert_eq!(answered["status"], "rejected");
    assert_eq!(
        answered["reason"],
        "Not hired: The company has 25 agents, the most it can have, counting hires that wait \
         for the owner."
    );
    assert_eq!(agents(&mut held.client, &company_id).await.len(), 25);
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
