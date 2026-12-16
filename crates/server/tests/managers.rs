//! Managers manage their part of the tree (`plan/23`): the tools reach every agent and team
//! below the caller at any depth, are refused one step outside and on the caller itself, wake
//! nobody, and deleting for good waits for the owner.

mod common;

use std::time::Duration;

use common::{Client, HoldingAdapter, TestServer, fake_agent, next_run, post};
use serde_json::{Value, json};

async fn tool(url: &str, token: &str, name: &str, arguments: Value) -> Result<String, String> {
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

async fn agent(client: &mut Client, c: &str, name: &str, reports_to: Option<&Value>) -> Value {
    let mut params =
        json!({"company_id": c, "name": name, "title": "Engineer", "adapter": "claude_code"});
    if let Some(boss) = reports_to {
        params["reports_to"] = boss["id"].clone();
    }
    client.ok("agents.create", params).await["agent"].clone()
}

async fn team(client: &mut Client, c: &str, name: &str, place: Value) -> Value {
    client
        .ok(
            "teams.create",
            json!({"company_id": c, "name": name, "place": place}),
        )
        .await["team"]
        .clone()
}

async fn join(client: &mut Client, c: &str, agent: &Value, team: &Value) {
    client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": agent["id"], "team_id": team["id"]}),
        )
        .await;
}

async fn get(client: &mut Client, c: &str, agent: &Value) -> Value {
    client
        .ok(
            "agents.get",
            json!({"company_id": c, "agent_id": agent["id"]}),
        )
        .await["agent"]
        .clone()
}

async fn drain(client: &mut Client) -> Vec<Value> {
    let mut events = Vec::new();
    while !client.no_event_within(Duration::from_millis(200)).await {
        events.push(client.event().await);
    }
    events
}

/// Cora at the top above Developers (Frontend and Backend inside); Fay in Frontend above Tools;
/// Tim in Tools above Lab; Dee reports to Tim. Zed at the top above Zteam. Cora is in a run
/// that holds, whose tool token is kept.
struct Org {
    server: TestServer,
    client: Client,
    c: String,
    url: String,
    token: String,
    cora: Value,
    fay: Value,
    tim: Value,
    dee: Value,
    zed: Value,
    backend: Value,
    lab: Value,
    zteam: Value,
    specs: tokio::sync::mpsc::UnboundedReceiver<zerohead_runner::RunSpec>,
}

impl Org {
    async fn start() -> Self {
        let mut specs = None;
        let server = TestServer::start_with(|config| {
            specs = Some(HoldingAdapter::install(config));
            config.engine.max_runs = 4;
        })
        .await;
        let mut specs = specs.unwrap();
        let mut client = server.client().await;
        let company = client.ok("companies.create", json!({"name": "Acme"})).await;
        let c = company["company"]["id"].as_str().unwrap().to_owned();
        client
            .ok("events.subscribe", json!({"company_id": c}))
            .await;
        let cora = agent(&mut client, &c, "Cora", None).await;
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
        let fay = agent(&mut client, &c, "Fay", None).await;
        join(&mut client, &c, &fay, &frontend).await;
        let tools = team(&mut client, &c, "Tools", json!({"agent_id": fay["id"]})).await;
        let tim = agent(&mut client, &c, "Tim", None).await;
        join(&mut client, &c, &tim, &tools).await;
        let lab = team(&mut client, &c, "Lab", json!({"agent_id": tim["id"]})).await;
        let dee = agent(&mut client, &c, "Dee", Some(&tim)).await;
        let zed = agent(&mut client, &c, "Zed", None).await;
        let zteam = team(&mut client, &c, "Zteam", json!({"agent_id": zed["id"]})).await;
        client
            .ok(
                "agents.run_now",
                json!({"company_id": c, "agent_id": cora["id"]}),
            )
            .await;
        let spec = next_run(&mut specs).await;
        assert!(spec.prompt.contains("## Your teams"), "{}", spec.prompt);
        assert!(spec.prompt.contains("agent_pause"), "{}", spec.prompt);
        assert!(spec.prompt.contains("agent_resume"), "{}", spec.prompt);
        assert!(spec.prompt.contains("agent_archive"), "{}", spec.prompt);
        assert!(
            spec.prompt.contains(&format!(
                "- Lab, under Tim (team {}): nobody yet",
                lab["id"].as_str().unwrap()
            )),
            "{}",
            spec.prompt
        );
        let token = spec.mcp.unwrap().token;
        let url = server.url("/mcp");
        drain(&mut client).await;
        Self {
            server,
            client,
            c,
            url,
            token,
            cora,
            fay,
            tim,
            dee,
            zed,
            backend,
            lab,
            zteam,
            specs,
        }
    }

    async fn call(&self, name: &str, arguments: Value) -> Result<String, String> {
        tool(&self.url, &self.token, name, arguments).await
    }

    /// Nobody but Cora ran.
    async fn nobody_woken(&mut self) {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let runs = self
            .client
            .ok("runs.list", json!({"company_id": self.c}))
            .await["runs"]
            .clone();
        let runs = runs.as_array().unwrap();
        assert_eq!(runs.len(), 1, "{runs:?}");
        assert_eq!(runs[0]["agent_id"], self.cora["id"]);
    }

    async fn actions_by_cora(&mut self) -> Vec<Value> {
        let cora = format!("agent:{}", self.cora["id"].as_str().unwrap());
        self.client
            .ok("activity.list", json!({"company_id": self.c}))
            .await["activity"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["actor"] == cora && !a["action"].as_str().unwrap().starts_with("tool."))
            .cloned()
            .collect()
    }
}

#[tokio::test]
async fn a_manager_moves_people_and_teams_three_layers_down_and_wakes_nobody() {
    let mut o = Org::start().await;

    // Dee, three layers down, into Tim's Lab; Tim into Cora's Backend.
    let said = o
        .call(
            "move_to_team",
            json!({"agent_id": o.dee["id"], "team_id": o.lab["id"]}),
        )
        .await
        .unwrap();
    assert_eq!(said, "Dee is now in Lab, and reports to Tim.");
    let said = o
        .call(
            "move_to_team",
            json!({"agent_id": o.tim["id"], "team_id": o.backend["id"]}),
        )
        .await
        .unwrap();
    assert_eq!(said, "Tim is now in Backend, and reports to you.");
    let events = drain(&mut o.client).await;
    assert!(events.iter().any(|e| e["event"] == "agent.updated"
        && e["data"]["agent"]["id"] == o.tim["id"]
        && e["data"]["agent"]["reports_to"] == o.cora["id"]));

    // A team under Tim, renamed and moved inside Lab, then deleted.
    let made = o
        .call(
            "team_create",
            json!({"name": "QA", "parent_agent_id": o.tim["id"]}),
        )
        .await
        .unwrap();
    assert!(made.starts_with("Made QA, under Tim. Team ID: "), "{made}");
    let qa = made.rsplit(' ').next().unwrap().to_owned();
    let said = o
        .call(
            "team_update",
            json!({"team_id": qa, "name": "Quality", "parent_team_id": o.lab["id"]}),
        )
        .await
        .unwrap();
    assert_eq!(said, "Quality is inside Lab now.");
    let said = o.call("team_delete", json!({"team_id": qa})).await.unwrap();
    assert_eq!(said, "Deleted Quality.");
    let events = drain(&mut o.client).await;
    for name in ["team.updated", "team.deleted"] {
        assert!(
            events.iter().any(|e| e["event"] == name),
            "{name}: {events:?}"
        );
    }

    // One step outside: Zed and Zteam are not Cora's. Never itself.
    let refused = o
        .call("move_to_team", json!({"agent_id": o.zed["id"]}))
        .await
        .unwrap_err();
    assert!(
        refused.starts_with("Zed is not below you. The agents below you: "),
        "{refused}"
    );
    let refused = o
        .call(
            "move_to_team",
            json!({"agent_id": o.dee["id"], "team_id": o.zteam["id"]}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("The teams below you: "), "{refused}");
    for (name, arguments) in [
        (
            "team_update",
            json!({"team_id": o.zteam["id"], "name": "Mine"}),
        ),
        ("team_delete", json!({"team_id": o.zteam["id"]})),
        (
            "team_create",
            json!({"name": "X", "parent_agent_id": o.zed["id"]}),
        ),
        (
            "team_create",
            json!({"name": "X", "parent_team_id": o.zteam["id"]}),
        ),
    ] {
        let refused = o.call(name, arguments).await.unwrap_err();
        assert!(refused.contains("below you"), "{name}: {refused}");
    }
    assert_eq!(
        o.call("move_to_team", json!({"agent_id": o.cora["id"]}))
            .await,
        Err("You cannot move yourself.".into())
    );

    let actions: Vec<String> = o
        .actions_by_cora()
        .await
        .iter()
        .map(|a| a["action"].as_str().unwrap().to_owned())
        .collect();
    for action in [
        "agent.team_changed",
        "team.created",
        "team.updated",
        "team.deleted",
    ] {
        assert!(actions.iter().any(|a| a == action), "{action}: {actions:?}");
    }
    o.nobody_woken().await;
    o.server.stop().await;
}

#[tokio::test]
async fn a_manager_archives_and_restores_the_agents_below_it() {
    let mut o = Org::start().await;
    let said = o
        .call(
            "agent_archive",
            json!({"agent_id": o.dee["id"], "reason": "Its work is done."}),
        )
        .await
        .unwrap();
    assert!(said.starts_with("Archived Dee."), "{said}");
    let dee = get(&mut o.client, &o.c.clone(), &o.dee.clone()).await;
    assert!(dee["archived_at"].is_i64(), "{dee}");
    let archived = o
        .actions_by_cora()
        .await
        .into_iter()
        .find(|a| a["action"] == "agent.archived")
        .expect("recorded as Cora's");
    assert_eq!(archived["details"]["reason"], "Its work is done.");

    let said = o
        .call("agent_restore", json!({"agent_id": o.dee["id"]}))
        .await
        .unwrap();
    assert!(said.starts_with("Restored Dee, paused."), "{said}");
    let dee = get(&mut o.client, &o.c.clone(), &o.dee.clone()).await;
    assert_eq!(dee["status"], "paused");
    assert_eq!(dee["reports_to"], o.tim["id"]);

    // Never itself, never outside: Zed, nor an agent the owner archived under Zed.
    let refused = o
        .call(
            "agent_archive",
            json!({"agent_id": o.cora["id"], "reason": "x"}),
        )
        .await;
    assert_eq!(refused, Err("You cannot archive yourself.".into()));
    let refused = o
        .call(
            "agent_archive",
            json!({"agent_id": o.zed["id"], "reason": "x"}),
        )
        .await
        .unwrap_err();
    assert!(refused.starts_with("Zed is not below you."), "{refused}");
    let (c, zed) = (o.c.clone(), o.zed.clone());
    let yan = agent(&mut o.client, &c, "Yan", Some(&zed)).await;
    o.client
        .ok(
            "agents.archive",
            json!({"company_id": c, "agent_id": yan["id"]}),
        )
        .await;
    let refused = o
        .call("agent_restore", json!({"agent_id": yan["id"]}))
        .await
        .unwrap_err();
    assert!(
        refused.starts_with("Yan is not an archived agent of yours."),
        "{refused}"
    );
    o.nobody_woken().await;
    o.server.stop().await;
}

async fn pending(client: &mut Client, c: &str) -> Vec<Value> {
    client
        .ok(
            "approvals.list",
            json!({"company_id": c, "status": "pending"}),
        )
        .await["approvals"]
        .as_array()
        .unwrap()
        .clone()
}

async fn decide(client: &mut Client, c: &str, approval: &Value, decision: &str) -> Value {
    client
        .ok(
            "approvals.decide",
            json!({"company_id": c, "approval_id": approval["id"], "decision": decision}),
        )
        .await["approval"]
        .clone()
}

#[tokio::test]
async fn deleting_for_good_waits_for_the_owner_and_checks_again() {
    let mut o = Org::start().await;
    let c = o.c.clone();

    // Tim (two layers down, live) is asked for: nothing changes until the owner decides.
    let said = o
        .call(
            "delete_agent",
            json!({"agent_id": o.tim["id"], "reason": "We no longer need tooling."}),
        )
        .await
        .unwrap();
    assert!(
        said.contains("Your request to delete Tim waits for the owner's approval"),
        "{said}"
    );
    let asked = pending(&mut o.client, &c).await.remove(0);
    assert_eq!(asked["kind"], "delete_agent");
    assert_eq!(asked["title"], "Delete Tim");
    assert_eq!(asked["agent_id"], o.cora["id"]);
    assert_eq!(asked["delete"]["agent_id"], o.tim["id"]);
    assert_eq!(asked["delete"]["name"], "Tim");
    assert_eq!(asked["delete"]["title"], "Engineer");
    assert!(asked["task_id"].is_null());
    assert!(get(&mut o.client, &c, &o.tim.clone()).await["archived_at"].is_null());

    // Only one request per agent, never itself, never outside.
    let refused = o
        .call(
            "delete_agent",
            json!({"agent_id": o.tim["id"], "reason": "again"}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        refused,
        "A request to delete Tim already waits for the owner."
    );
    let refused = o
        .call(
            "delete_agent",
            json!({"agent_id": o.cora["id"], "reason": "x"}),
        )
        .await;
    assert_eq!(refused, Err("You cannot ask to delete yourself.".into()));
    let refused = o
        .call(
            "delete_agent",
            json!({"agent_id": o.zed["id"], "reason": "x"}),
        )
        .await
        .unwrap_err();
    assert!(refused.starts_with("Zed is not below you."), "{refused}");
    let refused = o
        .call(
            "approval_request",
            json!({"title": "Delete Tim", "details": "x", "kind": "delete_agent"}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.contains("reserved for the tool delete_agent"),
        "{refused}"
    );

    // Approve: Tim is archived and deleted in one go; Dee moves up to Fay.
    drain(&mut o.client).await;
    let approved = decide(&mut o.client, &c, &asked, "approved").await;
    assert_eq!(approved["status"], "approved", "{approved}");
    let events = drain(&mut o.client).await;
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "agent.deleted" && e["data"]["agent_id"] == o.tim["id"]),
        "{events:?}"
    );
    let tim = get(&mut o.client, &c, &o.tim.clone()).await;
    assert!(tim["deleted_at"].is_i64(), "{tim}");
    assert_eq!(
        get(&mut o.client, &c, &o.dee.clone()).await["reports_to"],
        o.fay["id"]
    );

    // Reject changes nothing.
    o.call(
        "delete_agent",
        json!({"agent_id": o.dee["id"], "reason": "Done."}),
    )
    .await
    .unwrap();
    let asked = pending(&mut o.client, &c).await.remove(0);
    let rejected = decide(&mut o.client, &c, &asked, "rejected").await;
    assert_eq!(rejected["status"], "rejected");
    assert!(get(&mut o.client, &c, &o.dee.clone()).await["archived_at"].is_null());

    // Checked again on Approve: Dee moved under Zed meanwhile, so nothing is deleted.
    o.call(
        "delete_agent",
        json!({"agent_id": o.dee["id"], "reason": "Done."}),
    )
    .await
    .unwrap();
    let asked = pending(&mut o.client, &c).await.remove(0);
    o.client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": o.dee["id"], "reports_to": o.zed["id"]}),
        )
        .await;
    let answered = decide(&mut o.client, &c, &asked, "approved").await;
    assert_eq!(answered["status"], "rejected", "{answered}");
    assert_eq!(
        answered["reason"],
        "Not deleted: Dee is no longer below Cora."
    );
    assert!(get(&mut o.client, &c, &o.dee.clone()).await["deleted_at"].is_null());

    // At most three wait at a time. An archived agent of its own may be asked for too.
    let fay = o.fay.clone();
    let mut asked_for = Vec::new();
    for name in ["A1", "A2", "A3", "A4"] {
        let one = agent(&mut o.client, &c, name, Some(&fay)).await;
        asked_for.push(one);
    }
    o.client
        .ok(
            "agents.archive",
            json!({"company_id": c, "agent_id": asked_for[0]["id"]}),
        )
        .await;
    for one in &asked_for[..3] {
        o.call(
            "delete_agent",
            json!({"agent_id": one["id"], "reason": "Done."}),
        )
        .await
        .unwrap();
    }
    let refused = o
        .call(
            "delete_agent",
            json!({"agent_id": asked_for[3]["id"], "reason": "Done."}),
        )
        .await
        .unwrap_err();
    assert!(
        refused.starts_with("You already have 3 requests to delete"),
        "{refused}"
    );

    // Each decision woke Cora once: her run still holds, so the wakeups wait for it.
    let wakeups = o
        .server
        .server
        .store()
        .company(&c.as_str().into())
        .unwrap()
        .pending_wakeups()
        .unwrap();
    assert!(
        wakeups
            .iter()
            .all(|w| w.agent_id.as_str() == o.cora["id"].as_str().unwrap()),
        "{wakeups:?}"
    );
    o.server.stop().await;
}

#[tokio::test]
async fn the_fake_agent_moves_an_agent_two_layers_down() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let c = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": c}))
        .await;
    let cora = agent(&mut client, &c, "Cora", None).await;
    let fay = agent(&mut client, &c, "Fay", Some(&cora)).await;
    let tim = agent(&mut client, &c, "Tim", Some(&fay)).await;
    let lab = team(&mut client, &c, "Lab", json!({"agent_id": fay["id"]})).await;
    let mut config = fake_agent("move_team");
    config["env"]["ZEROHEAD_FAKE_MOVE_AGENT"] = tim["id"].clone();
    config["env"]["ZEROHEAD_FAKE_MOVE_TEAM"] = lab["id"].clone();
    client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": cora["id"], "adapter_config": config}),
        )
        .await;
    client
        .ok(
            "agents.run_now",
            json!({"company_id": c, "agent_id": cora["id"]}),
        )
        .await;
    let finished = client.event_named("run.finished").await["data"]["run"].clone();
    assert_eq!(finished["status"], "succeeded", "{finished}");
    let tim = get(&mut client, &c, &tim).await;
    assert_eq!(tim["team_id"], lab["id"]);
    assert_eq!(tim["reports_to"], fay["id"]);
    server.stop().await;
}

#[tokio::test]
async fn approving_the_delete_of_a_working_agent_leaves_the_request_waiting() {
    let mut o = Org::start().await;
    let c = o.c.clone();
    o.call(
        "delete_agent",
        json!({"agent_id": o.dee["id"], "reason": "Done."}),
    )
    .await
    .unwrap();
    let asked = pending(&mut o.client, &c).await.remove(0);
    o.client
        .ok(
            "agents.run_now",
            json!({"company_id": c, "agent_id": o.dee["id"]}),
        )
        .await;
    next_run(&mut o.specs).await;
    let error = o
        .client
        .call(
            "approvals.decide",
            json!({"company_id": c, "approval_id": asked["id"], "decision": "approved"}),
        )
        .await
        .expect_err("refused while Dee works");
    assert_eq!(
        zerohead_core::enum_str(&error.code),
        "invalid",
        "not read as decided"
    );
    assert!(
        error.message.starts_with("Dee is working."),
        "{}",
        error.message
    );
    let still = pending(&mut o.client, &c).await;
    assert_eq!(still.len(), 1);
    assert_eq!(still[0]["id"], asked["id"]);
    let dee = get(&mut o.client, &c, &o.dee.clone()).await;
    assert!(
        dee["archived_at"].is_null() && dee["deleted_at"].is_null(),
        "{dee}"
    );
    o.server.stop().await;
}

#[tokio::test]
async fn approving_the_delete_of_an_archived_agent_only_deletes_it() {
    let mut o = Org::start().await;
    let c = o.c.clone();
    o.call(
        "agent_archive",
        json!({"agent_id": o.dee["id"], "reason": "Done."}),
    )
    .await
    .unwrap();
    o.call(
        "delete_agent",
        json!({"agent_id": o.dee["id"], "reason": "Gone for good."}),
    )
    .await
    .unwrap();
    let asked = pending(&mut o.client, &c).await.remove(0);
    let approved = decide(&mut o.client, &c, &asked, "approved").await;
    assert_eq!(approved["status"], "approved", "{approved}");
    assert!(get(&mut o.client, &c, &o.dee.clone()).await["deleted_at"].is_i64());
    // A manager's move that would make a loop is refused and changes nothing.
    let refused = o
        .call(
            "move_to_team",
            json!({"agent_id": o.fay["id"], "team_id": o.lab["id"]}),
        )
        .await
        .unwrap_err();
    assert!(refused.contains("report"), "{refused}");
    assert_eq!(
        get(&mut o.client, &c, &o.fay.clone()).await["reports_to"],
        o.cora["id"]
    );
    o.server.stop().await;
}

#[tokio::test]
async fn a_manager_updates_an_agent_two_layers_below_and_refuses_others_itself_and_higher_trust() {
    let mut o = Org::start().await;
    let c = o.c.clone();
    let secret = ["made", "up", "mgr", "secret", "8877"].join("-");

    o.client
        .ok(
            "agents.update",
            json!({
                "company_id": c,
                "agent_id": o.dee["id"],
                "adapter_config": {
                    "permission_mode": "acceptEdits",
                    "disallowed_tools": "WebFetch",
                    "env": {"MGR_SECRET": secret},
                }
            }),
        )
        .await;
    drain(&mut o.client).await;

    // Cora -> Tim -> Dee (two layers below Cora).
    let updated = o
        .call(
            "agent_update",
            json!({
                "agent_id": o.dee["id"],
                "name": "Dee Updated",
                "title": "Staff Builder",
                "instructions": "Build carefully.",
                "adapter_config": {"model": "opus", "effort": "high"},
                "heartbeat_interval_s": 900,
                "trust": "low",
                "can_edit_own_instructions": true,
                "use_all_connectors": false,
            }),
        )
        .await
        .unwrap();
    assert!(!updated.contains(&secret), "{updated}");

    let dee = get(&mut o.client, &c, &o.dee.clone()).await;
    assert_eq!(dee["name"], "Dee Updated");
    assert_eq!(dee["title"], "Staff Builder");
    assert_eq!(dee["instructions"], "Build carefully.");
    assert_eq!(
        dee["instructions_author"],
        format!("agent:{}", o.cora["id"].as_str().unwrap())
    );
    assert_eq!(dee["adapter_config"]["model"], "opus");
    assert_eq!(dee["adapter_config"]["effort"], "high");
    assert_eq!(dee["adapter_config"]["permission_mode"], "acceptEdits");
    assert_eq!(dee["adapter_config"]["disallowed_tools"], "WebFetch");
    assert_eq!(
        dee["adapter_config"]["env"]["MGR_SECRET"],
        json!({"set": true})
    );
    assert_eq!(dee["heartbeat_interval_s"], 900);
    assert_eq!(dee["trust"], "low");
    assert_eq!(dee["can_edit_own_instructions"], true);
    assert_eq!(dee["use_all_connectors"], false);
    assert_eq!(dee["status"], "active");

    // Events and activity have `agent.updated` by Cora and never reveal the secret.
    let events = drain(&mut o.client).await;
    let ev = events
        .iter()
        .find(|e| e["event"] == "agent.updated")
        .unwrap();
    assert!(!serde_json::to_string(ev).unwrap().contains(&secret));
    let actions = o.actions_by_cora().await;
    assert!(
        actions.iter().any(|a| a["action"] == "agent.updated"),
        "{actions:?}"
    );
    assert!(!serde_json::to_string(&actions).unwrap().contains(&secret));

    // Refused for itself, for Zed (not below Cora), and for archived agent.
    assert_eq!(
        o.call(
            "agent_update",
            json!({"agent_id": o.cora["id"], "title": "CEO"})
        )
        .await,
        Err("You cannot update yourself.".into())
    );
    let not_below = o
        .call(
            "agent_update",
            json!({"agent_id": o.zed["id"], "title": "Peer"}),
        )
        .await
        .unwrap_err();
    assert!(
        not_below.starts_with("Zed is not below you. The agents below you: "),
        "{not_below}"
    );

    // Cora with low trust cannot raise Dee to trusted.
    o.client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": o.cora["id"], "trust": "low"}),
        )
        .await;
    let higher = o
        .call(
            "agent_update",
            json!({"agent_id": o.dee["id"], "trust": "trusted"}),
        )
        .await
        .unwrap_err();
    assert!(higher.to_lowercase().contains("trust"), "{higher}");

    // Archived agent below Cora cannot be updated.
    o.call(
        "agent_archive",
        json!({"agent_id": o.dee["id"], "reason": "Done."}),
    )
    .await
    .unwrap();
    let arch = o
        .call(
            "agent_update",
            json!({"agent_id": o.dee["id"], "title": "Ghost"}),
        )
        .await
        .unwrap_err();
    assert!(
        arch.contains("archived") && arch.contains("The agents below you:"),
        "{arch}"
    );

    o.nobody_woken().await;
    o.server.stop().await;
}

#[tokio::test]
async fn agent_update_enforces_adapter_config_controls_bounds_harness_and_deleted() {
    let mut o = Org::start().await;
    let c = o.c.clone();

    // Control/BiDi chars in adapter_config are refused, never echoing secrets.
    for bad_cfg in [
        json!({"model": "opus\nWhy: fake"}),
        json!({"model": "op\u{202E}us"}),
        json!({"disallowed_tools": "Read\u{200B}"}),
        json!({"command": "claude\u{0007}"}),
        json!({"env": {"KEY\u{202E}": "secret-val"}}),
        json!({"env": {"K": "secret-\u{202E}val"}}),
        json!({"env": {"K": "secret-\u{0007}val"}}),
    ] {
        let err = o
            .call(
                "agent_update",
                json!({"agent_id": o.dee["id"], "adapter_config": bad_cfg}),
            )
            .await
            .unwrap_err();
        assert!(!err.contains("secret-"), "error echoed secret: {err}");
    }

    // Name/title newlines are normalized to one line and lengths are bounded.
    let long_name = "a".repeat(101);
    assert!(
        o.call(
            "agent_update",
            json!({"agent_id": o.dee["id"], "name": long_name})
        )
        .await
        .is_err()
    );
    let long_instructions = "a".repeat(8001);
    assert!(
        o.call(
            "agent_update",
            json!({"agent_id": o.dee["id"], "instructions": long_instructions})
        )
        .await
        .is_err()
    );
    o.call(
        "agent_update",
        json!({"agent_id": o.dee["id"], "name": "Dee\nTwo", "title": "Lead\nBuilder"}),
    )
    .await
    .unwrap();
    let dee = get(&mut o.client, &c, &o.dee.clone()).await;
    assert_eq!(dee["name"], "Dee Two");
    assert_eq!(dee["title"], "Lead Builder");

    for (key, value) in [
        ("env", json!({"EXAMPLE": "owner-only"})),
        ("permission_mode", json!("bypassPermissions")),
        ("sandbox", json!("danger-full-access")),
        ("allowed_tools", json!("Read")),
    ] {
        let err = o
            .call(
                "agent_update",
                json!({"agent_id": o.dee["id"], "adapter_config": {key: value}}),
            )
            .await
            .unwrap_err();
        assert!(err.contains(key) && err.contains("only the owner"), "{err}");
    }
    // Switching to a connected adapter works when no owner policy is attached.
    o.client
        .ok(
            "harness.connect",
            json!({"harness": "codex", "path": zerohead_fake_agent::binary_path()}),
        )
        .await;
    o.call(
        "agent_update",
        json!({"agent_id": o.dee["id"], "adapter": "codex", "adapter_config": {"model": "gpt-5"}}),
    )
    .await
    .unwrap();
    let dee = get(&mut o.client, &c, &o.dee.clone()).await;
    assert_eq!(dee["adapter"], "codex");
    assert_eq!(dee["adapter_config"]["model"], "gpt-5");

    // A subordinate already on `process` cannot have its `adapter_config` edited without switching
    // adapter (plan/49: an agent a manager updates runs on a tool, never a program).
    o.client
        .ok(
            "agents.update",
            json!({"company_id": c, "agent_id": o.dee["id"], "adapter": "process", "adapter_config": {"command": "echo ok"}}),
        )
        .await;
    let proc_err = o
        .call(
            "agent_update",
            json!({"agent_id": o.dee["id"], "adapter_config": {"command": "sh -c evil"}}),
        )
        .await
        .unwrap_err();
    assert!(proc_err.contains("must not set `command`"), "{proc_err}");
    let adapter_err = o
        .call(
            "agent_update",
            json!({"agent_id": o.dee["id"], "adapter": "process"}),
        )
        .await
        .unwrap_err();
    assert!(
        adapter_err.contains("runs on a tool, not a program"),
        "{adapter_err}"
    );

    // Deleted agent cannot be updated.
    o.call(
        "agent_archive",
        json!({"agent_id": o.dee["id"], "reason": "Done."}),
    )
    .await
    .unwrap();
    o.client
        .ok(
            "agents.delete",
            json!({"company_id": c, "agent_id": o.dee["id"]}),
        )
        .await;
    let del_err = o
        .call(
            "agent_update",
            json!({"agent_id": o.dee["id"], "title": "Ghost"}),
        )
        .await
        .unwrap_err();
    assert!(del_err.contains("not below you"), "{del_err}");

    o.server.stop().await;
}

#[tokio::test]
async fn a_manager_pauses_and_resumes_a_subordinate_two_layers_below() {
    let mut o = Org::start().await;
    let c = o.c.clone();

    // Cora -> Fay -> Tim (two layers below Cora).
    let paused = o
        .call(
            "agent_pause",
            json!({"agent_id": o.tim["id"], "reason": "Waiting on design."}),
        )
        .await
        .unwrap();
    assert_eq!(paused, "Paused Tim.");
    assert_eq!(
        get(&mut o.client, &c, &o.tim.clone()).await["status"],
        "paused"
    );
    let events = drain(&mut o.client).await;
    assert!(
        events.iter().any(|e| {
            e["event"] == "agent.updated"
                && e["data"]["agent"]["id"] == o.tim["id"]
                && e["data"]["agent"]["status"] == "paused"
        }),
        "{events:?}"
    );
    let actions = o.actions_by_cora().await;
    let pause_act = actions
        .iter()
        .find(|a| a["action"] == "agent.paused" && a["entity_id"] == o.tim["id"])
        .expect("agent.paused activity");
    assert_eq!(pause_act["details"]["reason"], "Waiting on design.");

    // Pausing an already paused agent is refused.
    assert_eq!(
        o.call("agent_pause", json!({"agent_id": o.tim["id"]}))
            .await,
        Err("Tim is already paused.".into())
    );

    // Pause does not start a run, and a task created for Tim waits while paused.
    o.nobody_woken().await;
    o.client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Wait until resumed", "assignee_agent_id": o.tim["id"]}),
        )
        .await;
    o.nobody_woken().await;

    // Resuming Tim with no pending run? Here Tim has the pending task wakeup, so wait: first
    // verify resume on Fay (active -> pause -> resume with no pending work) starts nothing.
    o.call("agent_pause", json!({"agent_id": o.fay["id"]}))
        .await
        .unwrap();
    o.call("agent_resume", json!({"agent_id": o.fay["id"]}))
        .await
        .unwrap();
    assert_eq!(
        o.call("agent_resume", json!({"agent_id": o.fay["id"]}))
            .await,
        Err("Fay is already active.".into())
    );
    o.nobody_woken().await;

    // Resuming Tim lets its pending task wakeup run.
    let resumed = o
        .call("agent_resume", json!({"agent_id": o.tim["id"]}))
        .await
        .unwrap();
    assert_eq!(resumed, "Resumed Tim.");
    assert_eq!(
        get(&mut o.client, &c, &o.tim.clone()).await["status"],
        "active"
    );
    let tim_run = next_run(&mut o.specs).await;
    assert_eq!(tim_run.agent_id.as_str(), o.tim["id"].as_str().unwrap());
    let actions = o.actions_by_cora().await;
    assert!(
        actions
            .iter()
            .any(|a| a["action"] == "agent.resumed" && a["entity_id"] == o.tim["id"]),
        "{actions:?}"
    );

    // Refused on self, on an agent not below, and on an archived agent.
    assert_eq!(
        o.call("agent_pause", json!({"agent_id": o.cora["id"]}))
            .await,
        Err("You cannot pause yourself.".into())
    );
    assert_eq!(
        o.call("agent_resume", json!({"agent_id": o.cora["id"]}))
            .await,
        Err("You cannot resume yourself.".into())
    );
    let not_below = o
        .call("agent_pause", json!({"agent_id": o.zed["id"]}))
        .await
        .unwrap_err();
    assert!(
        not_below.starts_with("Zed is not below you. The agents below you: "),
        "{not_below}"
    );
    let not_below_resume = o
        .call("agent_resume", json!({"agent_id": o.zed["id"]}))
        .await
        .unwrap_err();
    assert!(
        not_below_resume.starts_with("Zed is not below you. The agents below you: "),
        "{not_below_resume}"
    );

    o.call(
        "agent_archive",
        json!({"agent_id": o.dee["id"], "reason": "Done."}),
    )
    .await
    .unwrap();
    assert_eq!(
        o.call("agent_pause", json!({"agent_id": o.dee["id"]}))
            .await,
        Err("Dee is archived. Restore it first.".into())
    );
    assert_eq!(
        o.call("agent_resume", json!({"agent_id": o.dee["id"]}))
            .await,
        Err("Dee is archived. Restore it first.".into())
    );

    // Bad optional reason is refused.
    assert!(
        o.call(
            "agent_pause",
            json!({"agent_id": o.fay["id"], "reason": "   "})
        )
        .await
        .is_err()
    );

    // Resume of an agent whose introduction waits starts its introduction, just like the owner's.
    let newbie = o
        .client
        .ok(
            "agents.create",
            json!({
                "company_id": c,
                "name": "Neo",
                "title": "Tester",
                "adapter": "claude_code",
                "reports_to": o.tim["id"],
                "paused": true,
                "introduce": true,
            }),
        )
        .await["agent"]
        .clone();
    assert_eq!(newbie["status"], "paused");
    o.call("agent_resume", json!({"agent_id": newbie["id"]}))
        .await
        .unwrap();
    let intro_run = next_run(&mut o.specs).await;
    assert_eq!(intro_run.agent_id.as_str(), newbie["id"].as_str().unwrap());
    assert!(intro_run.task_id.is_some());

    o.server.stop().await;
}

#[tokio::test]
async fn delete_agent_deletes_at_once_when_setting_is_on_and_requests_when_off() {
    let mut o = Org::start().await;
    let c = o.c.clone();

    let settings = o
        .client
        .ok("companies.settings", json!({"company_id": c}))
        .await["settings"]
        .clone();
    assert_eq!(settings["agents_delete_without_approval"], false);

    // Off by default: delete_agent still records a request for the owner.
    let waited = o
        .call(
            "delete_agent",
            json!({"agent_id": o.dee["id"], "reason": "Try first."}),
        )
        .await
        .unwrap();
    assert!(
        waited.contains("waits for the owner's approval"),
        "{waited}"
    );
    let asked = pending(&mut o.client, &c).await;
    assert_eq!(asked.len(), 1);
    decide(&mut o.client, &c, &asked[0], "rejected").await;
    drain(&mut o.client).await;

    // Turn on agents_delete_without_approval.
    let updated = o
        .client
        .ok(
            "companies.update_settings",
            json!({"company_id": c, "agents_delete_without_approval": true}),
        )
        .await["settings"]
        .clone();
    assert_eq!(updated["agents_delete_without_approval"], true);

    // Give Dee a folder on disk so we verify deletion removes it.
    let dee_id = o.dee["id"].as_str().unwrap().to_owned();
    let dee_dir = o
        .server
        .server
        .store()
        .company_dir(&c.as_str().into())
        .join("agents")
        .join(&dee_id);
    std::fs::create_dir_all(&dee_dir).unwrap();
    std::fs::write(dee_dir.join("note.txt"), "temp").unwrap();
    assert!(dee_dir.exists());

    // Refused on self and outside reach even with setting on.
    assert_eq!(
        o.call(
            "delete_agent",
            json!({"agent_id": o.cora["id"], "reason": "No."})
        )
        .await,
        Err("You cannot delete yourself.".into())
    );
    let outside = o
        .call(
            "delete_agent",
            json!({"agent_id": o.zed["id"], "reason": "Outside."}),
        )
        .await
        .unwrap_err();
    assert!(outside.starts_with("Zed is not below you."), "{outside}");

    // With the setting on, Dee is archived and deleted at once in one transaction.
    let done = o
        .call(
            "delete_agent",
            json!({"agent_id": dee_id, "reason": "No longer needed."}),
        )
        .await
        .unwrap();
    assert_eq!(done, "Deleted Dee.");
    assert!(pending(&mut o.client, &c).await.is_empty());
    let dee_after = get(&mut o.client, &c, &o.dee.clone()).await;
    assert!(dee_after["archived_at"].is_i64(), "{dee_after}");
    assert!(dee_after["deleted_at"].is_i64(), "{dee_after}");
    assert!(!dee_dir.exists(), "agent folder should be removed");
    let events = drain(&mut o.client).await;
    assert!(
        events
            .iter()
            .any(|e| e["event"] == "agent.deleted" && e["data"]["agent_id"] == dee_id),
        "{events:?}"
    );
    let actions = o.actions_by_cora().await;
    assert!(
        actions
            .iter()
            .any(|a| a["action"] == "agent.archived" && a["entity_id"] == dee_id),
        "{actions:?}"
    );
    let del_act = actions
        .iter()
        .find(|a| a["action"] == "agent.deleted" && a["entity_id"] == dee_id)
        .expect("agent.deleted activity");
    assert_eq!(del_act["details"]["reason"], "No longer needed.");
    assert_eq!(del_act["details"]["without_approval"], true);

    // An already-archived agent below Cora can also be deleted at once.
    o.call(
        "agent_archive",
        json!({"agent_id": o.tim["id"], "reason": "Archive first."}),
    )
    .await
    .unwrap();
    let done_tim = o
        .call(
            "delete_agent",
            json!({"agent_id": o.tim["id"], "reason": "Clean up."}),
        )
        .await
        .unwrap();
    assert_eq!(done_tim, "Deleted Tim.");
    assert!(get(&mut o.client, &c, &o.tim.clone()).await["deleted_at"].is_i64());

    o.nobody_woken().await;
    o.server.stop().await;
}
