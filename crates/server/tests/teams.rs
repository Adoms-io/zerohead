//! Teams over the protocol (`plan/22`): the owner's `teams.*` and `agents.update {team_id}`,
//! the events each sends, and the agents' tool `move_to_team`, which moves only the caller's own
//! people between its own teams and wakes nobody.

mod common;

use std::time::Duration;

use common::{Client, HoldingAdapter, TestServer, next_run, post};
use serde_json::{Value, json};

async fn company(client: &mut Client) -> String {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    company_id
}

async fn agent(client: &mut Client, company_id: &str, name: &str) -> Value {
    client
        .ok(
            "agents.create",
            json!({"company_id": company_id, "name": name, "title": "Engineer", "adapter": "claude_code"}),
        )
        .await["agent"]
        .clone()
}

async fn team(client: &mut Client, company_id: &str, name: &str, place: Value) -> Value {
    client
        .ok(
            "teams.create",
            json!({"company_id": company_id, "name": name, "place": place}),
        )
        .await["team"]
        .clone()
}

async fn join(client: &mut Client, company_id: &str, agent: &Value, team: &Value) -> Value {
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": agent["id"], "team_id": team}),
        )
        .await["agent"]
        .clone()
}

async fn get(client: &mut Client, company_id: &str, agent: &Value) -> Value {
    client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": agent["id"]}),
        )
        .await["agent"]
        .clone()
}

async fn refusal(client: &mut Client, method: &str, params: Value) -> (String, String) {
    let error = client.call(method, params).await.expect_err("refused");
    (zerohead_core::enum_str(&error.code), error.message)
}

/// Every event that arrives within a moment.
async fn drain(client: &mut Client) -> Vec<Value> {
    let mut events = Vec::new();
    while !client.no_event_within(Duration::from_millis(200)).await {
        events.push(client.event().await);
    }
    events
}

#[tokio::test]
async fn the_owner_builds_teams_and_reporting_follows_them() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let c = company(&mut client).await;
    let cora = agent(&mut client, &c, "Cora").await;
    let dee = agent(&mut client, &c, "Dee").await;
    let fay = agent(&mut client, &c, "Fay").await;
    let design = team(&mut client, &c, "Design", json!({"agent_id": cora["id"]})).await;
    let developers = team(
        &mut client,
        &c,
        "Developers",
        json!({"agent_id": cora["id"]}),
    )
    .await;
    let frontend = team(
        &mut client,
        &c,
        "Frontend",
        json!({"team_id": developers["id"]}),
    )
    .await;
    assert_eq!(frontend["parent_team_id"], developers["id"]);
    assert!(frontend.get("parent_agent_id").is_none(), "{frontend}");
    let listed = client.ok("teams.list", json!({"company_id": c})).await["teams"].clone();
    assert_eq!(listed.as_array().unwrap().len(), 3);
    drain(&mut client).await;

    let joined = join(&mut client, &c, &dee, &design["id"]).await;
    assert_eq!(joined["team_id"], design["id"]);
    assert_eq!(joined["reports_to"], cora["id"]);
    let joined = join(&mut client, &c, &fay, &frontend["id"]).await;
    assert_eq!(joined["reports_to"], cora["id"], "through Developers");
    let events = drain(&mut client).await;
    assert!(
        events.iter().all(|e| e["event"] == "agent.updated"),
        "{events:?}"
    );

    // Moving Developers to the top: Fay reports to the owner now, and is announced.
    let moved = client
        .ok(
            "teams.update",
            json!({"company_id": c, "team_id": developers["id"], "place": {}}),
        )
        .await["team"]
        .clone();
    assert!(moved.get("parent_agent_id").is_none(), "{moved}");
    let events = drain(&mut client).await;
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "team.updated" && e["data"]["team"]["id"] == developers["id"])
    );
    assert!(events.iter().any(|e| {
        e["event"] == "agent.updated"
            && e["data"]["agent"]["id"] == fay["id"]
            && e["data"]["agent"]
                .get("reports_to")
                .is_some_and(Value::is_null)
    }));
    assert!(get(&mut client, &c, &fay).await["reports_to"].is_null());

    // Refusals, in words.
    let (code, words) = refusal(
        &mut client,
        "teams.update",
        json!({"company_id": c, "team_id": developers["id"], "place": {"team_id": frontend["id"]}}),
    )
    .await;
    assert_eq!(
        (code.as_str(), words.as_str()),
        (
            "invalid",
            "Developers cannot sit inside itself or inside a team within it."
        )
    );
    let (code, words) = refusal(
        &mut client,
        "agents.update",
        json!({"company_id": c, "agent_id": dee["id"], "reports_to": fay["id"]}),
    )
    .await;
    assert_eq!(
        (code.as_str(), words.as_str()),
        (
            "invalid",
            "Dee is in Design, so it reports to Cora. Take it out of Design to choose its manager."
        )
    );
    // Out of the team and a new manager in one call.
    let out = client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": dee["id"], "team_id": null, "reports_to": fay["id"]}),
        )
        .await["agent"]
        .clone();
    assert!(out.get("team_id").is_none(), "{out}");
    assert_eq!(out["reports_to"], fay["id"]);
    let (code, _) = refusal(
        &mut client,
        "agents.update",
        json!({"company_id": c, "agent_id": cora["id"], "independent": true}),
    )
    .await;
    assert_eq!(code, "invalid", "a team sits under Cora");

    // Deleting a team: its people stay, its teams move up.
    drain(&mut client).await;
    client
        .ok(
            "teams.delete",
            json!({"company_id": c, "team_id": developers["id"]}),
        )
        .await;
    let events = drain(&mut client).await;
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "team.deleted" && e["data"]["team_id"] == developers["id"])
    );
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "team.updated" && e["data"]["team"]["id"] == frontend["id"])
    );
    let fay_now = get(&mut client, &c, &fay).await;
    assert_eq!(fay_now["team_id"], frontend["id"]);

    // Archiving the agent above: its team moves to its place (the top) and is announced.
    drain(&mut client).await;
    client
        .ok(
            "agents.archive",
            json!({"company_id": c, "agent_id": cora["id"]}),
        )
        .await;
    let events = drain(&mut client).await;
    assert!(events.iter().any(|e| e["event"] == "team.updated"
        && e["data"]["team"]["id"] == design["id"]
        && e["data"]["team"].get("parent_agent_id").is_none()));
    let (code, _) = refusal(
        &mut client,
        "teams.create",
        json!({"company_id": c, "name": "Late", "place": {"agent_id": cora["id"]}}),
    )
    .await;
    assert_eq!(code, "conflict", "no team sits under an archived agent");
    server.stop().await;
}

async fn mcp_call(url: &str, token: &str, arguments: Value) -> Result<String, String> {
    tool_call(url, token, "move_to_team", arguments).await
}

async fn tool_call(url: &str, token: &str, name: &str, arguments: Value) -> Result<String, String> {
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
    assert_eq!(status, 200, "{body}");
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    if body["result"]["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

#[tokio::test]
async fn the_agent_above_moves_its_people_with_move_to_team_and_wakes_nobody() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 4;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let c = company(&mut client).await;
    let cora = agent(&mut client, &c, "Cora").await;
    let fay = agent(&mut client, &c, "Fay").await;
    let tim = agent(&mut client, &c, "Tim").await;
    let developers = team(
        &mut client,
        &c,
        "Developers",
        json!({"agent_id": cora["id"]}),
    )
    .await;
    let frontend = team(
        &mut client,
        &c,
        "Frontend",
        json!({"team_id": developers["id"]}),
    )
    .await;
    let backend = team(
        &mut client,
        &c,
        "Backend",
        json!({"team_id": developers["id"]}),
    )
    .await;
    let tools = team(&mut client, &c, "Tools", json!({"agent_id": fay["id"]})).await;
    join(&mut client, &c, &fay, &frontend["id"]).await;
    join(&mut client, &c, &tim, &tools["id"]).await;

    client
        .ok(
            "agents.run_now",
            json!({"company_id": c, "agent_id": cora["id"]}),
        )
        .await;
    let spec = next_run(&mut specs).await;
    assert!(spec.prompt.contains("## Your teams"), "{}", spec.prompt);
    assert!(
        spec.prompt.contains(&format!(
            "- Frontend, inside Developers (team {}): Fay ({})",
            frontend["id"].as_str().unwrap(),
            fay["id"].as_str().unwrap()
        )),
        "{}",
        spec.prompt
    );
    let token = spec.mcp.unwrap().token;
    let url = server.url("/mcp");
    drain(&mut client).await;

    let said = mcp_call(
        &url,
        &token,
        json!({"agent_id": fay["id"], "team_id": backend["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(said, "Fay is now in Backend, and reports to you.");
    let event = client.event_named("agent.updated").await;
    assert_eq!(event["data"]["agent"]["team_id"], backend["id"]);

    // Never itself. Tim is in Fay's Tools, two layers down, so Cora reaches him and Tools too
    // (`plan/23`); Tim then reports to Cora, and back in Tools to Fay.
    let refused = mcp_call(&url, &token, json!({"agent_id": cora["id"]})).await;
    assert_eq!(refused, Err("You cannot move yourself.".into()));
    let said = mcp_call(
        &url,
        &token,
        json!({"agent_id": tim["id"], "team_id": backend["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(said, "Tim is now in Backend, and reports to you.");
    let said = mcp_call(
        &url,
        &token,
        json!({"agent_id": tim["id"], "team_id": tools["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(said, "Tim is now in Tools, and reports to Fay.");

    // Out of the team: still reports to Cora.
    let said = mcp_call(&url, &token, json!({"agent_id": fay["id"]}))
        .await
        .unwrap();
    assert_eq!(said, "Fay is in no team now, and still reports to you.");
    let fay_now = get(&mut client, &c, &fay).await;
    assert!(fay_now.get("team_id").is_none(), "{fay_now}");
    assert_eq!(fay_now["reports_to"], cora["id"]);

    // Recorded as Cora's, and nobody was woken.
    let activity = client.ok("activity.list", json!({"company_id": c})).await["activity"].clone();
    let moves: Vec<_> = activity
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["action"] == "agent.team_changed")
        .collect();
    assert_eq!(
        moves.len(),
        2 + 4,
        "two by the owner, four by Cora: {moves:?}"
    );
    assert!(
        moves
            .iter()
            .filter(|a| a["actor"] == format!("agent:{}", cora["id"].as_str().unwrap()))
            .count()
            == 4
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    for who in [&fay, &tim] {
        let runs = client
            .ok("runs.list", json!({"company_id": c, "agent_id": who["id"]}))
            .await["runs"]
            .clone();
        assert!(runs.as_array().unwrap().is_empty(), "{runs}");
    }
    assert!(specs.try_recv().is_err(), "no other run started");
    server.stop().await;
}

#[tokio::test]
async fn a_team_has_a_budget_that_goes_with_it() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let c = company(&mut client).await;
    let cora = agent(&mut client, &c, "Cora").await;
    let design = team(&mut client, &c, "Design", json!({"agent_id": cora["id"]})).await;
    let budget = client
        .ok(
            "budgets.set",
            json!({"company_id": c, "scope": "team", "team_id": design["id"], "limit_e7": 100_000_000}),
        )
        .await["budget"]
        .clone();
    assert_eq!(budget["scope"], "team");
    assert_eq!(budget["team_id"], design["id"]);
    assert!(budget["agent_id"].is_null(), "{budget}");
    let listed = client.ok("budgets.list", json!({"company_id": c})).await["budgets"].clone();
    assert_eq!(listed.as_array().unwrap().len(), 1);

    let (code, _) = refusal(
        &mut client,
        "budgets.set",
        json!({"company_id": c, "scope": "team", "limit_e7": 1}),
    )
    .await;
    assert_eq!(code, "invalid");
    let (code, _) = refusal(
        &mut client,
        "budgets.set",
        json!({"company_id": c, "scope": "team", "team_id": "nope", "limit_e7": 1}),
    )
    .await;
    assert_eq!(code, "not_found");

    client
        .ok(
            "teams.delete",
            json!({"company_id": c, "team_id": design["id"]}),
        )
        .await;
    let listed = client.ok("budgets.list", json!({"company_id": c})).await["budgets"].clone();
    assert!(listed.as_array().unwrap().is_empty(), "{listed}");
    server.stop().await;
}

fn held_by_team(agent: &Value) -> bool {
    agent["budget_blocked"] == true
        && agent["holds"].as_array().is_some_and(|h| {
            h.iter()
                .any(|h| h["type"] == "budget_reached" && h["scope"] == "team")
        })
}

/// Who a team budget holds changes with the team at once, not at the next tick: joining a team,
/// moving a team inside it, and deleting it.
#[tokio::test]
async fn a_team_change_refreshes_who_its_budget_holds() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let c = company(&mut client).await;
    let cora = agent(&mut client, &c, "Cora").await;
    let bo = agent(&mut client, &c, "Bo").await;
    let dee = agent(&mut client, &c, "Dee").await;
    let design = team(&mut client, &c, "Design", json!({"agent_id": cora["id"]})).await;
    let web = team(&mut client, &c, "Web", json!({"agent_id": cora["id"]})).await;
    join(&mut client, &c, &dee, &web["id"]).await;
    client
        .ok(
            "budgets.set",
            json!({"company_id": c, "scope": "team", "team_id": design["id"], "limit_e7": 0}),
        )
        .await;
    assert!(!held_by_team(&get(&mut client, &c, &bo).await));

    join(&mut client, &c, &bo, &design["id"]).await;
    assert!(held_by_team(&get(&mut client, &c, &bo).await), "joining");

    client
        .ok(
            "teams.update",
            json!({"company_id": c, "team_id": web["id"], "place": {"team_id": design["id"]}}),
        )
        .await;
    assert!(
        held_by_team(&get(&mut client, &c, &dee).await),
        "a team moved inside"
    );

    client
        .ok(
            "teams.delete",
            json!({"company_id": c, "team_id": design["id"]}),
        )
        .await;
    assert!(!held_by_team(&get(&mut client, &c, &bo).await), "deleted");
    assert!(!held_by_team(&get(&mut client, &c, &dee).await), "deleted");
    server.stop().await;
}

/// A budget set or deleted, in every scope, is said to every device (API level 23), so another
/// device's screens follow without a reload.
#[tokio::test]
async fn a_budget_change_reaches_every_device() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let c = company(&mut client).await;
    let mut other = server.client().await;
    other.ok("events.subscribe", json!({"company_id": c})).await;
    let cora = agent(&mut client, &c, "Cora").await;
    let design = team(&mut client, &c, "Design", json!({"agent_id": cora["id"]})).await;
    drain(&mut other).await;
    for scope in [
        json!({"scope": "company"}),
        json!({"scope": "agent", "agent_id": cora["id"]}),
        json!({"scope": "team", "team_id": design["id"]}),
    ] {
        let mut params = json!({"company_id": c, "limit_e7": 50_000_000});
        params
            .as_object_mut()
            .unwrap()
            .extend(scope.as_object().unwrap().clone());
        let budget = client.ok("budgets.set", params).await["budget"].clone();
        let events = drain(&mut other).await;
        let said = events
            .iter()
            .find(|e| e["event"] == "budget.updated")
            .unwrap_or_else(|| panic!("no budget.updated for {scope} in {events:?}"));
        assert_eq!(said["data"]["budget"], budget, "{scope}");

        client
            .ok(
                "budgets.delete",
                json!({"company_id": c, "budget_id": budget["id"]}),
            )
            .await;
        let events = drain(&mut other).await;
        let said = events
            .iter()
            .find(|e| e["event"] == "budget.deleted")
            .unwrap_or_else(|| panic!("no budget.deleted for {scope} in {events:?}"));
        assert_eq!(said["data"]["budget_id"], budget["id"], "{scope}");
    }
    // A team's budget removed with its team is said too.
    let budget = client
        .ok(
            "budgets.set",
            json!({"company_id": c, "scope": "team", "team_id": design["id"], "limit_e7": 1}),
        )
        .await["budget"]
        .clone();
    drain(&mut other).await;
    client
        .ok(
            "teams.delete",
            json!({"company_id": c, "team_id": design["id"]}),
        )
        .await;
    let events = drain(&mut other).await;
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "budget.deleted" && e["data"]["budget_id"] == budget["id"]),
        "{events:?}"
    );
    server.stop().await;
}

/// Deleting a team takes its tasks back to nobody, and says so to every device.
#[tokio::test]
async fn deleting_a_team_announces_its_tasks() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let c = company(&mut client).await;
    let ops = team(&mut client, &c, "Ops", json!({})).await;
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Count the chairs", "assignee_team_id": ops["id"]}),
        )
        .await["task"]
        .clone();
    drain(&mut client).await;
    client
        .ok(
            "teams.delete",
            json!({"company_id": c, "team_id": ops["id"]}),
        )
        .await;
    let events = drain(&mut client).await;
    let updated = events
        .iter()
        .find(|e| e["event"] == "task.updated" && e["data"]["task"]["id"] == task["id"])
        .unwrap_or_else(|| panic!("no task.updated in {events:?}"));
    assert!(
        updated["data"]["task"]["assignee_team_id"].is_null(),
        "{updated}"
    );
    server.stop().await;
}

/// `plan/22` milestone 3 over the protocol: a task given to a team wakes the agent above once,
/// which may give it only to the team's people with `task_assign`.
#[tokio::test]
async fn a_task_given_to_a_team_goes_to_one_of_its_people_through_the_agent_above() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 4;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let c = company(&mut client).await;
    let cora = agent(&mut client, &c, "Cora").await;
    let fay = agent(&mut client, &c, "Fay").await;
    let tim = agent(&mut client, &c, "Tim").await;
    let developers = team(
        &mut client,
        &c,
        "Developers",
        json!({"agent_id": cora["id"]}),
    )
    .await;
    let frontend = team(
        &mut client,
        &c,
        "Frontend",
        json!({"team_id": developers["id"]}),
    )
    .await;
    join(&mut client, &c, &fay, &frontend["id"]).await;

    let (code, message) = refusal(
        &mut client,
        "tasks.create",
        json!({"company_id": c, "title": "Both", "assignee_agent_id": fay["id"], "assignee_team_id": developers["id"]}),
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        ("invalid", "A task goes to an agent or to a team, not both.")
    );

    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Fix the login page", "assignee_team_id": developers["id"]}),
        )
        .await["task"]
        .clone();
    assert_eq!(task["assignee_team_id"], developers["id"]);
    assert_eq!(task["asked_agent_id"], cora["id"]);
    assert!(task["assignee_agent_id"].is_null(), "{task}");
    let other = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Tim's", "assignee_agent_id": tim["id"]}),
        )
        .await["task"]
        .clone();

    // Cora is woken for the team's task, and Tim for his own.
    let mut cora_spec = None;
    for _ in 0..2 {
        let spec = next_run(&mut specs).await;
        if spec.prompt.contains("## Given to your team") {
            cora_spec = Some(spec);
        }
    }
    let spec = cora_spec.expect("Cora was asked");
    assert!(
        spec.prompt
            .contains(&format!("Fay ({})", fay["id"].as_str().unwrap())),
        "{}",
        spec.prompt
    );
    let token = spec.mcp.unwrap().token;
    let url = server.url("/mcp");

    let refused = tool_call(
        &url,
        &token,
        "task_assign",
        json!({"task_id": task["id"], "agent_id": cora["id"]}),
    )
    .await;
    assert_eq!(
        refused,
        Err("pick someone in the team, not yourself".into())
    );
    let refused = tool_call(
        &url,
        &token,
        "task_assign",
        json!({"task_id": task["id"], "agent_id": tim["id"]}),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("is not in Developers or a team inside it"),
        "{refused}"
    );
    let refused = tool_call(
        &url,
        &token,
        "task_assign",
        json!({"task_id": other["id"], "agent_id": fay["id"]}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("is not given to a team"), "{refused}");
    // An archived agent is in no team, so it cannot be picked.
    let gus = agent(&mut client, &c, "Gus").await;
    join(&mut client, &c, &gus, &frontend["id"]).await;
    client
        .ok(
            "agents.archive",
            json!({"company_id": c, "agent_id": gus["id"]}),
        )
        .await;
    let refused = tool_call(
        &url,
        &token,
        "task_assign",
        json!({"task_id": task["id"], "agent_id": gus["id"]}),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("is not in Developers or a team inside it"),
        "{refused}"
    );
    // Cora can read the team's task before it picks.
    let read = tool_call(&url, &token, "task_get", json!({"task_id": task["id"]})).await;
    assert!(read.is_ok(), "{read:?}");
    let refused = tool_call(
        &url,
        &token,
        "task_set_status",
        json!({"task_id": task["id"], "status": "done"}),
    )
    .await
    .unwrap_err();
    assert!(
        refused.contains("give it to someone with task_assign"),
        "{refused}"
    );

    let said = tool_call(
        &url,
        &token,
        "task_assign",
        json!({"task_id": task["id"], "agent_id": fay["id"]}),
    )
    .await
    .unwrap();
    assert_eq!(said, format!("Task #{} is now Fay's.", task["number"]));
    let now = client
        .ok("tasks.get", json!({"company_id": c, "task_id": task["id"]}))
        .await["task"]
        .clone();
    assert_eq!(now["assignee_agent_id"], fay["id"]);
    assert!(now.get("assignee_team_id").is_none(), "{now}");
    // Fay is woken once for it when Cora's run lets go of the task; a second pick is refused,
    // since the task is no longer the team's.
    let refused = tool_call(
        &url,
        &token,
        "task_assign",
        json!({"task_id": task["id"], "agent_id": fay["id"]}),
    )
    .await
    .unwrap_err();
    assert!(refused.contains("is not given to a team"), "{refused}");
    let runs = client
        .ok(
            "runs.list",
            json!({"company_id": c, "agent_id": cora["id"]}),
        )
        .await["runs"]
        .clone();
    client
        .ok(
            "runs.cancel",
            json!({"company_id": c, "run_id": runs[0]["id"]}),
        )
        .await;
    let spec = next_run(&mut specs).await;
    assert!(
        spec.prompt.contains("Fix the login page"),
        "{}",
        spec.prompt
    );
    assert!(
        !spec.prompt.contains("## Given to your team"),
        "{}",
        spec.prompt
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(specs.try_recv().is_err(), "no other run started");
    server.stop().await;
}

/// `plan/22` milestone 4 over the protocol: a team's memory (`teams/<team id>/`) is read and
/// written with the memory tools by its people and the agent above it, and by nobody else. A
/// member of a team inside another reads the outer team's pages; not the other way round.
#[tokio::test]
async fn a_teams_memory_is_its_peoples_and_the_agent_aboves_only() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 8;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let c = company(&mut client).await;
    let boss = agent(&mut client, &c, "Boss").await;
    let cora = agent(&mut client, &c, "Cora").await;
    let ben = agent(&mut client, &c, "Ben").await;
    let fay = agent(&mut client, &c, "Fay").await;
    let max = agent(&mut client, &c, "Max").await;
    let lou = agent(&mut client, &c, "Lou").await;
    client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": lou["id"], "trust": "low"}),
        )
        .await;
    client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": cora["id"], "reports_to": boss["id"]}),
        )
        .await;
    let developers = team(
        &mut client,
        &c,
        "Developers",
        json!({"agent_id": cora["id"]}),
    )
    .await;
    let frontend = team(
        &mut client,
        &c,
        "Frontend",
        json!({"team_id": developers["id"]}),
    )
    .await;
    join(&mut client, &c, &ben, &developers["id"]).await;
    join(&mut client, &c, &fay, &frontend["id"]).await;
    join(&mut client, &c, &lou, &developers["id"]).await;
    let dev = developers["id"].as_str().unwrap().to_owned();
    let front = frontend["id"].as_str().unwrap().to_owned();
    // The owner writes in both folders, and sees every team's pages.
    for (path, words) in [
        (
            format!("teams/{dev}/rollout.md"),
            "# Rollout\n\nThe rollout plan is secret.",
        ),
        (
            format!("teams/{front}/buttons.md"),
            "# Buttons\n\nThe rollout of buttons is teal.",
        ),
    ] {
        client
            .ok(
                "memory.write",
                json!({"company_id": c, "path": path, "content": words, "message": "start"}),
            )
            .await;
    }

    let mut tokens = std::collections::HashMap::new();
    for who in [&boss, &cora, &ben, &fay, &max, &lou] {
        client
            .ok(
                "agents.run_now",
                json!({"company_id": c, "agent_id": who["id"]}),
            )
            .await;
        let spec = next_run(&mut specs).await;
        tokens.insert(spec.agent_id.clone(), spec.mcp.unwrap().token);
    }
    let url = server.url("/mcp");
    let token = |who: &Value| tokens[who["id"].as_str().unwrap()].clone();
    let read = |who: &Value, path: String| {
        let token = token(who);
        let url = url.clone();
        async move { tool_call(&url, &token, "memory_read", json!({"path": path})).await }
    };
    let dev_page = format!("teams/{dev}/rollout.md");
    let front_page = format!("teams/{front}/buttons.md");

    // Who reads what.
    for (who, dev_ok, front_ok) in [
        (&cora, true, true),
        (&ben, true, false),
        (&fay, true, true),
        (&boss, false, false),
        (&max, false, false),
    ] {
        let name = who["name"].as_str().unwrap();
        assert_eq!(
            read(who, dev_page.clone()).await.is_ok(),
            dev_ok,
            "{name} reads Developers"
        );
        assert_eq!(
            read(who, front_page.clone()).await.is_ok(),
            front_ok,
            "{name} reads Frontend"
        );
    }
    // A refusal says the same whether or not the page is there.
    let refused = read(&max, dev_page.clone()).await.unwrap_err();
    let missing = read(&max, format!("teams/{dev}/nothing.md"))
        .await
        .unwrap_err();
    assert_eq!(refused, missing);
    assert!(refused.contains("not in"), "{refused}");

    // Search and list leave out the folders the agent does not reach.
    let search = |who: &Value| {
        let token = token(who);
        let url = url.clone();
        async move {
            tool_call(&url, &token, "memory_search", json!({"query": "rollout"}))
                .await
                .unwrap()
        }
    };
    let list = |who: &Value| {
        let token = token(who);
        let url = url.clone();
        async move {
            tool_call(&url, &token, "memory_list", json!({"folder": "teams"}))
                .await
                .unwrap()
        }
    };
    assert!(
        !search(&max).await.contains("teams/"),
        "an outsider finds no team page"
    );
    assert!(
        !list(&max).await.contains("teams/"),
        "an outsider lists no team page"
    );
    let ben_found = search(&ben).await;
    assert!(
        ben_found.contains(&dev_page) && !ben_found.contains(&front_page),
        "{ben_found}"
    );
    let ben_listed = list(&ben).await;
    assert!(
        ben_listed.contains(&dev_page) && !ben_listed.contains(&front_page),
        "{ben_listed}"
    );
    assert!(search(&cora).await.contains(&front_page));

    // Writing: in a folder it reaches, yes; elsewhere, or a team that does not exist, no.
    let write = |who: &Value, path: String| {
        let token = token(who);
        let url = url.clone();
        async move {
            tool_call(
                &url,
                &token,
                "memory_write",
                json!({"path": path, "content": "# Note\n\nHi.", "message": "note"}),
            )
            .await
        }
    };
    assert!(write(&ben, format!("teams/{dev}/note.md")).await.is_ok());
    assert!(write(&cora, format!("teams/{front}/note.md")).await.is_ok());
    assert!(
        write(&ben, format!("teams/{front}/note2.md"))
            .await
            .is_err()
    );
    assert!(write(&max, format!("teams/{dev}/note3.md")).await.is_err());
    assert!(write(&boss, format!("teams/{dev}/note3.md")).await.is_err());
    assert!(
        write(&cora, "teams/no-such-team/note.md".into())
            .await
            .is_err()
    );
    assert!(
        write(&cora, "Teams/no-such-team/note.md".into())
            .await
            .is_err()
    );
    // A low-trust member proposes in its team's folder, under the same trust rules, and is
    // refused outside it as anyone is.
    let proposed = write(&lou, format!("teams/{dev}/idea.md")).await.unwrap();
    assert!(proposed.contains("pending_approval"), "{proposed}");
    let pending = client
        .ok("memory.proposals", json!({"company_id": c}))
        .await;
    assert!(
        pending
            .to_string()
            .contains(&format!("teams/{dev}/idea.md")),
        "{pending}"
    );
    let refused = write(&lou, format!("teams/{front}/idea.md"))
        .await
        .unwrap_err();
    assert!(refused.contains("not in"), "{refused}");
    let pending = client
        .ok("memory.proposals", json!({"company_id": c}))
        .await;
    assert!(
        !pending.to_string().contains(&format!("teams/{front}/")),
        "{pending}"
    );
    server.stop().await;
}
