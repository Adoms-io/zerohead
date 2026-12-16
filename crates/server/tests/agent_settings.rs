//! An agent's settings: validation against its adapter, and the rule that a saved secret (an
//! environment value, a header value) never leaves the server again.

mod common;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::post;
use common::{Client, TestServer, fake_agent};
use serde_json::{Value, json};
use zerohead_core::AgentId;

const ENV_SECRET: &str = "sk-live-env-secret-4711";
const HEADER_SECRET: &str = "Bearer header-secret-4711";
const NEW_SECRET: &str = "sk-live-replacement-9000";

async fn company(server: &TestServer) -> (Client, String) {
    let mut client = server.client().await;
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    client.event_named("company.created").await;
    (client, company_id)
}

fn create_params(company_id: &str, name: &str, adapter: &str, config: Value) -> Value {
    json!({
        "company_id": company_id, "name": name, "title": "Engineer",
        "adapter": adapter, "adapter_config": config,
    })
}

fn stored_config(server: &TestServer, company_id: &str, agent_id: &str) -> Value {
    let company_id: zerohead_core::CompanyId = company_id.into();
    let agent_id: AgentId = agent_id.into();
    server
        .server
        .store()
        .company(&company_id)
        .unwrap()
        .get_agent(&agent_id)
        .unwrap()
        .adapter_config
}

#[tokio::test]
async fn saved_secrets_are_in_no_answer_event_or_log() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let everything = |values: &[&Value]| values.iter().map(|v| v.to_string()).collect::<String>();

    let process = client
        .ok(
            "agents.create",
            create_params(
                &company_id,
                "Proc",
                "process",
                json!({"command": "/bin/true", "env": {"API_KEY": ENV_SECRET, "PLAIN": "plain-value-1"}}),
            ),
        )
        .await["agent"]
        .clone();
    let created_event = client.event_named("agent.created").await;
    let http = client
        .ok(
            "agents.create",
            create_params(
                &company_id,
                "Web",
                "http",
                json!({"url": "https://agent.test/run", "headers": {"Authorization": HEADER_SECRET}}),
            ),
        )
        .await["agent"]
        .clone();
    let http_event = client.event_named("agent.created").await;

    // What the owner saved is stored whole; only what is sent to a client is masked.
    let id = process["id"].as_str().unwrap();
    assert_eq!(
        stored_config(&server, &company_id, id)["env"]["API_KEY"],
        ENV_SECRET
    );
    let marker = json!({"set": true});
    assert_eq!(
        process["adapter_config"],
        json!({"command": "/bin/true", "env": {"API_KEY": marker, "PLAIN": marker}})
    );
    assert_eq!(
        http["adapter_config"],
        json!({"url": "https://agent.test/run", "headers": {"Authorization": marker}})
    );

    // A change to an unrelated field and a change to the settings.
    let updated = client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": id, "title": "Lead"}),
        )
        .await["agent"]
        .clone();
    let updated_event = client.event_named("agent.updated").await;
    let replaced = client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": id, "adapter": "process",
                   "adapter_config": {"command": "/bin/true", "env": {"API_KEY": NEW_SECRET}}}),
        )
        .await["agent"]
        .clone();
    let replaced_event = client.event_named("agent.updated").await;

    let got = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": id}),
        )
        .await;
    let listed = client
        .ok("agents.list", json!({"company_id": company_id}))
        .await;
    let activity = client
        .ok("activity.list", json!({"company_id": company_id}))
        .await;
    let seen = everything(&[
        &process,
        &http,
        &created_event,
        &http_event,
        &updated,
        &updated_event,
        &replaced,
        &replaced_event,
        &got,
        &listed,
        &activity,
    ]);
    for secret in [ENV_SECRET, HEADER_SECRET, NEW_SECRET, "plain-value-1"] {
        assert!(!seen.contains(secret), "{secret} reached a client: {seen}");
    }
    assert!(seen.contains("API_KEY") && seen.contains("Authorization"));
    assert_eq!(
        stored_config(&server, &company_id, id)["env"],
        json!({"API_KEY": NEW_SECRET}),
        "a value that was replaced and a row that was not sent"
    );

    // Errors never carry a value either.
    let bad = json!({"company_id": company_id, "agent_id": id,
        "adapter_config": {"command": "/bin/true", "env": {"API_KEY": ENV_SECRET}, "model": ENV_SECRET}});
    let error = client.call("agents.update", bad).await.unwrap_err();
    assert_eq!(zerohead_core::enum_str(&error.code), "invalid");
    assert!(error.message.contains("model"), "{}", error.message);
    assert!(!error.message.contains(ENV_SECRET), "{}", error.message);
    server.stop().await;
}

#[tokio::test]
async fn a_secret_is_kept_replaced_or_removed_by_what_is_sent() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let agent = client
        .ok(
            "agents.create",
            create_params(
                &company_id,
                "Proc",
                "process",
                json!({"command": "run.sh", "env": {"A": "alpha-value", "B": "beta-value", "C": "gamma-value"}}),
            ),
        )
        .await["agent"]
        .clone();
    let id = agent["id"].as_str().unwrap();
    let update = |config: Value| json!({"company_id": company_id, "agent_id": id, "adapter": "process", "adapter_config": config});
    // A is kept (marker), B is replaced (text), C is removed (not sent), D is new.
    let result = client
        .ok(
            "agents.update",
            update(json!({"command": "run.sh",
                "env": {"A": {"set": true}, "B": "new-beta", "D": "delta-value"}})),
        )
        .await["agent"]
        .clone();
    assert_eq!(
        stored_config(&server, &company_id, id),
        json!({"command": "run.sh", "env": {"A": "alpha-value", "B": "new-beta", "D": "delta-value"}})
    );
    assert_eq!(
        result["adapter_config"]["env"],
        json!({"A": {"set": true}, "B": {"set": true}, "D": {"set": true}})
    );

    // The marker alone is never a value: nothing is saved under a name that has no value.
    for config in [
        json!({"command": "run.sh", "env": {"NEW": {"set": true}}}),
        json!({"command": "run.sh", "env": {"A": {"set": true, "extra": 1}}}),
        json!({"command": "run.sh", "env": {"A": {"set": false}}}),
        json!({"command": "run.sh", "env": {"A": null}}),
        json!({"command": "run.sh", "env": {"A": ""}}),
    ] {
        let error = client
            .call("agents.update", update(config.clone()))
            .await
            .unwrap_err();
        assert_eq!(zerohead_core::enum_str(&error.code), "invalid", "{config}");
        assert!(
            error.message.contains("env."),
            "{config}: {}",
            error.message
        );
    }
    assert_eq!(
        stored_config(&server, &company_id, id)["env"]["A"],
        "alpha-value",
        "a refused save changes nothing"
    );
    // The text of the marker is only ever a plain string.
    client
        .ok(
            "agents.update",
            update(json!({"command": "run.sh", "env": {"A": "{\"set\":true}"}})),
        )
        .await;
    assert_eq!(
        stored_config(&server, &company_id, id)["env"]["A"],
        "{\"set\":true}"
    );

    // Sending no list removes them all; leaving `adapter_config` out changes nothing.
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": id, "name": "Renamed"}),
        )
        .await;
    assert_eq!(
        stored_config(&server, &company_id, id)["env"]["A"],
        "{\"set\":true}"
    );
    client
        .ok("agents.update", update(json!({"command": "run.sh"})))
        .await;
    assert_eq!(
        stored_config(&server, &company_id, id),
        json!({"command": "run.sh"})
    );

    // A new adapter starts from what is sent: nothing carries over, so a marker has no value.
    client
        .ok(
            "agents.update",
            update(json!({"command": "run.sh", "env": {"K": "kept-value-1"}})),
        )
        .await;
    let switch = json!({"company_id": company_id, "agent_id": id, "adapter": "codex",
        "adapter_config": {"env": {"K": {"set": true}}}});
    let error = client.call("agents.update", switch).await.unwrap_err();
    assert_eq!(zerohead_core::enum_str(&error.code), "invalid");
    assert!(error.message.contains("env.K"), "{}", error.message);
    let switch = json!({"company_id": company_id, "agent_id": id, "adapter": "codex"});
    let switched = client.ok("agents.update", switch).await["agent"].clone();
    assert_eq!(switched["adapter"], "codex");
    assert_eq!(switched["adapter_config"], json!({}));
    assert_eq!(stored_config(&server, &company_id, id), json!({}));
    server.stop().await;
}

#[tokio::test]
async fn settings_are_checked_against_their_adapter() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let cases = [
        ("http", json!({}), "url"),
        ("http", json!({"url": "ftp://agent.test"}), "url"),
        (
            "http",
            json!({"url": "https://a.test", "command": "x"}),
            "command",
        ),
        (
            "http",
            json!({"url": "https://a.test", "env": {"A": "b"}}),
            "env",
        ),
        (
            "http",
            json!({"url": "https://a.test", "headers": {"Bad Name": "v"}}),
            "headers",
        ),
        ("process", json!({}), "command"),
        (
            "process",
            json!({"command": "x", "url": "https://a.test"}),
            "url",
        ),
        (
            "process",
            json!({"command": "x", "args": ["--flag"]}),
            "args",
        ),
        (
            "process",
            json!({"command": "x", "headers": {"A": "b"}}),
            "headers",
        ),
        (
            "claude_code",
            json!({"permission_mode": "yolo"}),
            "permission_mode",
        ),
        (
            "claude_code",
            json!({"disallowed_tools": ""}),
            "disallowed_tools",
        ),
        ("claude_code", json!({"secrets": ["abcdefghij"]}), "secrets"),
        ("codex", json!({"sandbox": "none"}), "sandbox"),
        (
            "codex",
            json!({"permission_mode": "plan"}),
            "permission_mode",
        ),
        ("opencode", json!({"auto_approve": "yes"}), "auto_approve"),
        ("pi", json!({"provider": "openai"}), "provider"),
        ("pi", json!({"thinking": "deep"}), "thinking"),
        ("cursor", json!({"sandbox": "enabled"}), "sandbox"),
        ("cursor", json!({"model": "--force"}), "model"),
        ("cursor", json!({"args": ["--api-key", "x"]}), "args"),
    ];
    for (adapter, config, named) in cases {
        let params = create_params(&company_id, "X", adapter, config.clone());
        let error = client.call("agents.create", params).await.unwrap_err();
        assert_eq!(
            zerohead_core::enum_str(&error.code),
            "invalid",
            "{adapter} {config}"
        );
        assert!(
            error.message.contains(named),
            "{adapter} {config}: {}",
            error.message
        );
    }
    assert!(
        client
            .ok("agents.list", json!({"company_id": company_id}))
            .await["agents"]
            .as_array()
            .unwrap()
            .is_empty(),
        "a refused create saves nothing"
    );

    // A good config for every kind.
    for (adapter, config) in [
        (
            "claude_code",
            json!({"permission_mode": "plan", "disallowed_tools": "WebFetch"}),
        ),
        ("codex", json!({"sandbox": "read-only"})),
        ("opencode", json!({"agent": "build", "auto_approve": false})),
        (
            "pi",
            json!({"provider": "openai", "model": "gpt-5", "env": {"OPENAI_API_KEY": "sk-1234567890"}}),
        ),
        (
            "http",
            json!({"url": "http://127.0.0.1:9/run", "headers": {"X-Key": "abc"}}),
        ),
        (
            "cursor",
            json!({"model": "gpt-5", "env": {"CURSOR_API_KEY": "key-1234567890"}}),
        ),
        ("process", json!({"command": "run.sh"})),
    ] {
        let agent = client
            .ok(
                "agents.create",
                create_params(&company_id, adapter, adapter, config),
            )
            .await["agent"]
            .clone();
        assert_eq!(agent["adapter"], adapter);
    }

    // An agent saved earlier with settings the adapter does not have (a key typed in the wrong
    // place) is shown with only the settings it has, and can still be renamed.
    let legacy = {
        let id: zerohead_core::CompanyId = company_id.as_str().into();
        let db = server.server.store().company(&id).unwrap();
        db.create_agent(zerohead_store::NewAgent {
            name: "Old".into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: zerohead_core::AdapterKind::Cursor,
            adapter_config: json!({"command": "cursor-agent", "api_key": "sk-typed-in-a-wrong-key"}),
            trust: zerohead_core::AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            paused: false,
            independent: false,
            project_ids: Vec::new(),
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap()
    };
    let got = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": legacy.id}),
        )
        .await["agent"]
        .clone();
    assert_eq!(got["adapter"], "cursor");
    assert_eq!(got["adapter_config"], json!({"command": "cursor-agent"}));
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": legacy.id, "name": "Older"}),
        )
        .await;
    // New settings go through the same checks as for a new agent.
    let wrong = json!({"company_id": company_id, "agent_id": legacy.id,
        "adapter_config": {"api_key": "sk-typed-in-a-wrong-key"}});
    assert_eq!(client.fails("agents.update", wrong).await, "invalid");
    // The refusal of a kind that has no adapter yet is tested where it can be: with the answer
    // given (`engine::agent_config`), the engine's own run test, and the app's form tests.
    server.stop().await;
}

#[tokio::test]
async fn an_env_value_the_agent_prints_is_removed_from_the_run_log() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let mut config = fake_agent("leak");
    config["env"]["ZEROHEAD_FAKE_EXTRA"] = json!("extra-secret-value-123");
    let agent = client
        .ok(
            "agents.create",
            create_params(&company_id, "Leaky", "process", config),
        )
        .await["agent"]
        .clone();
    client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Go", "assignee_agent_id": agent["id"]}),
        )
        .await;
    let mut seen = Vec::new();
    let finished = loop {
        let event = client.event().await;
        let done = event["event"] == "run.finished";
        seen.push(event.clone());
        if done {
            break event["data"]["run"].clone();
        }
    };
    let log = client
        .ok(
            "runs.log",
            json!({"company_id": company_id, "run_id": finished["id"]}),
        )
        .await;
    let text = format!("{finished}{log}{}", Value::Array(seen));
    assert!(
        text.contains("[redacted]"),
        "the fake agent printed the value: {text}"
    );
    assert!(!text.contains("extra-secret-value-123"), "{text}");
    server.stop().await;
}

#[tokio::test]
async fn saved_headers_reach_the_address_and_a_kept_header_still_works() {
    let received: Arc<Mutex<Vec<String>>> = Arc::default();
    async fn handler(State(seen): State<Arc<Mutex<Vec<String>>>>, headers: HeaderMap) -> String {
        let value = headers
            .get("x-api-key")
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default();
        seen.lock().unwrap().push(value);
        "ok".to_owned()
    }
    let app = Router::new()
        .route("/run", post(handler))
        .with_state(received.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let web = tokio::spawn(async move { axum::serve(listener, app).await });

    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let url = format!("http://{address}/run");
    let agent = client
        .ok(
            "agents.create",
            create_params(
                &company_id,
                "Web",
                "http",
                json!({"url": url, "headers": {"X-Api-Key": "header-value-1"}}),
            ),
        )
        .await["agent"]
        .clone();
    // Save again with the header kept by its marker.
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": agent["id"],
                "adapter_config": {"url": url, "headers": {"X-Api-Key": {"set": true}}}}),
        )
        .await;
    client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Go", "assignee_agent_id": agent["id"]}),
        )
        .await;
    let finished = client.event_named("run.finished").await["data"]["run"].clone();
    assert_eq!(finished["status"], "succeeded", "{finished}");
    assert_eq!(received.lock().unwrap().as_slice(), ["header-value-1"]);
    web.abort();
    server.stop().await;
}

#[tokio::test]
async fn credentials_in_an_address_are_refused_and_never_returned() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let password = "url-pass-secret-77";

    // Refused on create and on update, with the setting named, no value, and where to put it.
    for url in [
        format!("http://probeuser:{password}@127.0.0.1:1/run"),
        format!("https://{password}@host.test/run"),
    ] {
        let params = create_params(&company_id, "Web", "http", json!({"url": url}));
        let error = client.call("agents.create", params).await.unwrap_err();
        assert_eq!(zerohead_core::enum_str(&error.code), "invalid");
        assert!(
            error.message.contains("adapter_config.url"),
            "{}",
            error.message
        );
        assert!(error.message.contains("Authorization"), "{}", error.message);
        assert!(!error.message.contains(password), "{}", error.message);
    }
    let ok = client
        .ok(
            "agents.create",
            create_params(
                &company_id,
                "Web",
                "http",
                json!({"url": "https://host.test/run"}),
            ),
        )
        .await["agent"]
        .clone();
    client.event_named("agent.created").await;
    let id = ok["id"].as_str().unwrap();
    let update = json!({"company_id": company_id, "agent_id": id,
        "adapter_config": {"url": format!("https://u:{password}@host.test/run")}});
    let error = client.call("agents.update", update).await.unwrap_err();
    assert!(!error.message.contains(password), "{}", error.message);
    assert_eq!(
        stored_config(&server, &company_id, id)["url"],
        "https://host.test/run",
        "a refused save changes nothing"
    );

    // A row that holds one anyway (stored before this rule) is shown without it, in every
    // answer and event.
    {
        let db = server
            .server
            .store()
            .company(&company_id.as_str().into())
            .unwrap();
        let mut agent = db.get_agent(&id.into()).unwrap();
        agent.adapter_config = json!({"url": format!("https://old:{password}@host.test/run")});
        db.save_agent(&agent).unwrap();
    }
    let renamed = client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": id, "title": "Lead"}),
        )
        .await;
    let event = client.event_named("agent.updated").await;
    let got = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": id}),
        )
        .await;
    let listed = client
        .ok("agents.list", json!({"company_id": company_id}))
        .await;
    let seen = format!("{renamed}{event}{got}{listed}");
    assert!(!seen.contains(password) && !seen.contains("old:"), "{seen}");
    assert_eq!(
        got["agent"]["adapter_config"]["url"],
        "https://host.test/run"
    );
    server.stop().await;
}

#[tokio::test]
async fn header_names_that_differ_only_by_case_are_refused_naming_both() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let params = create_params(
        &company_id,
        "Web",
        "http",
        json!({"url": "https://host.test/run", "headers": {"Authorization": "aaa", "authorization": "bbb"}}),
    );
    let error = client.call("agents.create", params).await.unwrap_err();
    assert_eq!(zerohead_core::enum_str(&error.code), "invalid");
    assert!(
        error.message.contains("`Authorization`") && error.message.contains("`authorization`"),
        "{}",
        error.message
    );
    server.stop().await;
}

#[tokio::test]
async fn a_rename_from_a_stale_form_neither_fails_nor_removes_a_value_added_elsewhere() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let agent = client
        .ok(
            "agents.create",
            create_params(
                &company_id,
                "Proc",
                "process",
                json!({"command": "run.sh", "env": {"A": "alpha-value"}}),
            ),
        )
        .await["agent"]
        .clone();
    let id = agent["id"].as_str().unwrap();
    // Another device adds B and drops nothing.
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": id, "adapter": "process",
                "adapter_config": {"command": "run.sh", "env": {"A": {"set": true}, "B": "beta-value"}}}),
        )
        .await;
    // A form opened before that only renames: it sends neither `adapter` nor `adapter_config`.
    let renamed = client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": id, "name": "Renamed"}),
        )
        .await["agent"]
        .clone();
    assert_eq!(renamed["name"], "Renamed");
    assert_eq!(
        stored_config(&server, &company_id, id)["env"],
        json!({"A": "alpha-value", "B": "beta-value"})
    );
    // Another device removes A; a stale form that still sends A's marker is told so, by name.
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": id, "adapter": "process",
                "adapter_config": {"command": "run.sh", "env": {"B": {"set": true}}}}),
        )
        .await;
    let stale = json!({"company_id": company_id, "agent_id": id, "adapter": "process",
        "adapter_config": {"command": "run.sh", "env": {"A": {"set": true}, "B": {"set": true}}}});
    let error = client.call("agents.update", stale).await.unwrap_err();
    assert!(error.message.contains("env.A") && error.message.contains("no saved value to keep"));
    server.stop().await;
}

#[tokio::test]
async fn names_that_are_words_of_an_object_are_ordinary_rows() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    let agent = client
        .ok(
            "agents.create",
            create_params(
                &company_id,
                "Proc",
                "process",
                json!({"command": "run.sh", "env": {"constructor": "value-one-1", "toString": "value-two-2", "__proto__": "value-three-3"}}),
            ),
        )
        .await["agent"]
        .clone();
    let marker = json!({"set": true});
    assert_eq!(
        agent["adapter_config"]["env"],
        json!({"constructor": marker, "toString": marker, "__proto__": marker})
    );
    let id = agent["id"].as_str().unwrap();
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": id, "adapter": "process",
                "adapter_config": {"command": "run.sh",
                    "env": {"constructor": marker, "toString": "changed-2222", "__proto__": marker}}}),
        )
        .await;
    assert_eq!(
        stored_config(&server, &company_id, id)["env"],
        json!({"constructor": "value-one-1", "toString": "changed-2222", "__proto__": "value-three-3"})
    );
    server.stop().await;
}

#[tokio::test]
async fn a_claude_code_agent_saved_with_retired_settings_still_runs_and_saves() {
    let server = TestServer::start().await;
    let (mut client, company_id) = company(&server).await;
    // Saved before the owner's own settings, MCP servers and no turn limit became the rule.
    let mut config = fake_agent("text_only");
    config["max_turns"] = json!(5);
    config["inherit_user_mcp"] = json!(true);
    config["inherit_user_settings"] = json!(false);
    let agent = {
        let id: zerohead_core::CompanyId = company_id.as_str().into();
        let db = server.server.store().company(&id).unwrap();
        db.create_agent(zerohead_store::NewAgent {
            name: "Old".into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: zerohead_core::AdapterKind::ClaudeCode,
            adapter_config: config,
            trust: zerohead_core::AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            paused: false,
            independent: false,

            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: Vec::new(),
            default_project_id: None,
        })
        .unwrap()
    };
    let agent_id = agent.id.to_string();
    // The app no longer sees them; a run never passes them to the runner.
    let got = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await["agent"]
        .clone();
    assert!(got["adapter_config"].get("max_turns").is_none(), "{got}");
    client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Go", "assignee_agent_id": agent_id}),
        )
        .await;
    let finished = client.event_named("run.finished").await["data"]["run"].clone();
    assert_eq!(finished["status"], "succeeded", "{finished}");

    // An older app sends them back with a save: taken, and they are gone from what is stored.
    let mut sent = got["adapter_config"].clone();
    sent["max_turns"] = json!(5);
    sent["inherit_user_mcp"] = json!(true);
    sent["disallowed_tools"] = json!("WebFetch");
    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": agent_id, "adapter_config": sent}),
        )
        .await;
    let stored = stored_config(&server, &company_id, &agent_id);
    for key in ["max_turns", "inherit_user_mcp", "inherit_user_settings"] {
        assert!(stored.get(key).is_none(), "{key} still stored: {stored}");
    }
    assert_eq!(stored["disallowed_tools"], "WebFetch");
    server.stop().await;
}
