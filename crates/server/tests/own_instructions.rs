//! Agents changing their own instructions (`plan/21`): the company's setting, each agent's
//! override, and the introduction-only rule when neither allows it.

mod common;

use common::{Client, HoldingAdapter, TestServer, next_run, post};
use serde_json::{Value, json};
use zerohead_runner::RunSpec;

async fn set_mine(server: &TestServer, token: &str, text: &str) -> Result<String, String> {
    let (status, body) = post(
        &server.url("/mcp"),
        Some(token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": "set_my_instructions", "arguments": {"instructions": text}},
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

struct Setup {
    server: TestServer,
    client: Client,
    company_id: String,
    specs: tokio::sync::mpsc::UnboundedReceiver<RunSpec>,
}

impl Setup {
    async fn start() -> Self {
        let mut specs = None;
        let server = TestServer::start_with(|config| {
            specs = Some(HoldingAdapter::install(config));
            config.engine.max_runs = 4;
        })
        .await;
        let mut client = server.client().await;
        let company = client.ok("companies.create", json!({"name": "Acme"})).await;
        let company_id = company["company"]["id"].as_str().unwrap().to_owned();
        client
            .ok("events.subscribe", json!({"company_id": company_id}))
            .await;
        Self {
            server,
            client,
            company_id,
            specs: specs.unwrap(),
        }
    }

    async fn agent(&mut self, name: &str, extra: Value) -> Value {
        let mut params = json!({
            "company_id": self.company_id,
            "name": name,
            "title": "Engineer",
            "adapter": "claude_code",
            "instructions": "The owner's words.",
        });
        for (key, value) in extra.as_object().unwrap() {
            params[key] = value.clone();
        }
        self.client.ok("agents.create", params).await["agent"].clone()
    }

    /// Runs the agent with no task and returns its run's tool token.
    async fn run(&mut self, agent: &Value) -> String {
        self.client
            .ok(
                "agents.run_now",
                json!({"company_id": self.company_id, "agent_id": agent["id"]}),
            )
            .await;
        next_run(&mut self.specs).await.mcp.unwrap().token
    }

    async fn company_setting(&mut self, on: bool) -> Value {
        self.client
            .ok(
                "companies.update_settings",
                json!({"company_id": self.company_id, "agents_edit_own_instructions": on}),
            )
            .await["settings"]
            .clone()
    }

    async fn override_for(&mut self, agent: &Value, value: Value) -> Value {
        self.client
            .ok(
                "agents.update",
                json!({
                    "company_id": self.company_id,
                    "agent_id": agent["id"],
                    "can_edit_own_instructions": value,
                }),
            )
            .await["agent"]
            .clone()
    }

    async fn get(&mut self, agent: &Value) -> Value {
        self.client
            .ok(
                "agents.get",
                json!({"company_id": self.company_id, "agent_id": agent["id"]}),
            )
            .await["agent"]
            .clone()
    }
}

const REFUSED: &str = "set_my_instructions can only be used during your open introduction task, \
                       and not after the owner has written your instructions";

#[tokio::test]
async fn the_company_setting_is_off_by_default_and_turning_it_on_lets_any_run_write() {
    let mut setup = Setup::start().await;
    let settings = setup
        .client
        .ok(
            "companies.settings",
            json!({"company_id": setup.company_id}),
        )
        .await["settings"]
        .clone();
    assert_eq!(
        settings,
        json!({
            "agents_edit_own_instructions": false,
            "agents_hire_without_approval": false,
            "agents_use_all_connectors": true,
            "outside_calls_need_approval": true,
            "agents_delete_without_approval": false,
            "company_skills_need_approval": false,
            "default_workspace_mode": "worktree",
            "granular_connector_access": false,
            "low_trust_requires_sandbox": false,
            "agents_full_subagent_control": false
        })
    );

    let ada = setup.agent("Ada", json!({})).await;
    assert!(ada.get("can_edit_own_instructions").is_none(), "{ada}");
    let token = setup.run(&ada).await;
    assert_eq!(
        set_mine(&setup.server, &token, "Mine now.")
            .await
            .unwrap_err(),
        REFUSED
    );
    assert_eq!(setup.get(&ada).await["instructions"], "The owner's words.");

    // On for the company: the same run, with no task and after the owner wrote them, may.
    let settings = setup.company_setting(true).await;
    assert_eq!(settings["agents_edit_own_instructions"], true);
    let event = setup.client.event_named("company.settings_updated").await;
    assert_eq!(
        event["data"]["settings"]["agents_edit_own_instructions"],
        true
    );
    assert_eq!(
        set_mine(&setup.server, &token, "Mine now.").await.unwrap(),
        "Your instructions have been updated."
    );
    let updated = setup.client.event_named("agent.updated").await["data"]["agent"].clone();
    assert_eq!(updated["instructions"], "Mine now.");
    let agent_actor = format!("agent:{}", ada["id"].as_str().unwrap());
    assert_eq!(updated["instructions_author"], agent_actor);
    assert!(updated["instructions_updated_at"].as_i64().unwrap() > 0);

    // The owner writes again; the agent may still change them.
    setup
        .client
        .ok(
            "agents.update",
            json!({"company_id": setup.company_id, "agent_id": ada["id"], "instructions": "Owner again."}),
        )
        .await;
    set_mine(&setup.server, &token, "Mine again.")
        .await
        .unwrap();
    let saved = setup.get(&ada).await;
    assert_eq!(saved["instructions"], "Mine again.");
    assert_eq!(saved["instructions_author"], agent_actor);

    let activity = setup
        .client
        .ok("activity.list", json!({"company_id": setup.company_id}))
        .await["activity"]
        .clone();
    let rows: Vec<_> = activity
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["action"] == "tool.set_my_instructions")
        .collect();
    // Two writes and the one refusal, each on the record once.
    assert_eq!(rows.len(), 3, "{activity}");
    assert!(rows.iter().all(|row| row["actor"] == agent_actor));
    assert_eq!(
        rows.iter()
            .filter(|row| row["details"]["ok"] == true)
            .count(),
        2
    );
    assert!(
        activity
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["action"] == "company.settings_updated")
    );
    setup.server.stop().await;
}

#[tokio::test]
async fn an_agents_own_setting_wins_over_the_company_both_ways() {
    let mut setup = Setup::start().await;
    let ada = setup.agent("Ada", json!({})).await;
    let bo = setup.agent("Bo", json!({})).await;

    // Company off, Ada on.
    let saved = setup.override_for(&ada, json!(true)).await;
    assert_eq!(saved["can_edit_own_instructions"], true);
    let ada_token = setup.run(&ada).await;
    let bo_token = setup.run(&bo).await;
    set_mine(&setup.server, &ada_token, "Ada's own.")
        .await
        .unwrap();
    assert_eq!(
        set_mine(&setup.server, &bo_token, "Bo's own.")
            .await
            .unwrap_err(),
        REFUSED
    );

    // Company on, Ada off: Ada may not, Bo (following the company) may.
    setup.company_setting(true).await;
    let saved = setup.override_for(&ada, json!(false)).await;
    assert_eq!(saved["can_edit_own_instructions"], false);
    assert_eq!(
        set_mine(&setup.server, &ada_token, "Ada again.")
            .await
            .unwrap_err(),
        REFUSED
    );
    set_mine(&setup.server, &bo_token, "Bo's own.")
        .await
        .unwrap();

    // Back to following the company.
    let saved = setup.override_for(&ada, Value::Null).await;
    assert!(saved.get("can_edit_own_instructions").is_none(), "{saved}");
    set_mine(&setup.server, &ada_token, "Ada follows.")
        .await
        .unwrap();
    assert_eq!(setup.get(&ada).await["instructions"], "Ada follows.");
    assert_eq!(setup.get(&bo).await["instructions"], "Bo's own.");
    setup.server.stop().await;
}

#[tokio::test]
async fn when_off_only_the_open_introduction_may_write_and_only_before_the_owner() {
    let mut setup = Setup::start().await;
    let ada = setup
        .agent("Ada", json!({"instructions": "", "introduce": true}))
        .await;
    let token = next_run(&mut setup.specs).await.mcp.unwrap().token;
    set_mine(&setup.server, &token, "From my introduction.")
        .await
        .unwrap();
    setup
        .client
        .ok(
            "agents.update",
            json!({"company_id": setup.company_id, "agent_id": ada["id"], "instructions": "The owner's."}),
        )
        .await;
    assert_eq!(
        set_mine(&setup.server, &token, "Overwrite.")
            .await
            .unwrap_err(),
        REFUSED
    );
    assert_eq!(setup.get(&ada).await["instructions"], "The owner's.");
    setup.server.stop().await;
}
