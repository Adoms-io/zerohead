//! Install-wide settings (`instance.settings`, `instance.update_settings`, `instance.settings_changed`).

mod common;

use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{HoldingAdapter, TestServer, next_run, post};
use serde_json::json;
use zerohead_core::{DEFAULT_MAX_RUNS, ErrorCode, MAX_MAX_RUNS, MIN_MAX_RUNS};
use zerohead_engine::EngineConfig;
use zerohead_server::{
    Config, MAX_RUNS_SETTING, MaxRunsOverride, PushMessage, PushTransport, Server,
};
use zerohead_store::Store;

struct NoPush;

impl PushTransport for NoPush {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        Err("tests do not contact push services".into())
    }
}

fn config_for(home: &Path, override_value: Option<MaxRunsOverride>) -> Config {
    Config {
        home: home.to_path_buf(),
        bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        web_dir: Some(home.join("no-web-app")),
        allowed_hosts: Vec::new(),
        engine: EngineConfig {
            tick: Duration::from_millis(20),
            ..EngineConfig::default()
        },
        max_runs_override: override_value,
        push: Some(Arc::new(NoPush)),
        connect_url: None,
        update: Default::default(),
        harness: zerohead_server::harness::HarnessOptions {
            home: Some(home.join("home")),
            search: Some(Vec::new()),
            ..Default::default()
        },
        composio_cli: zerohead_server::ComposioCliOptions {
            search_path: false,
            ..Default::default()
        },
    }
}

#[tokio::test]
async fn instance_settings_defaults_updates_broadcasts_and_persists_across_restart() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("data");

    let server = Server::start(config_for(&home, None)).await.unwrap();
    let test = TestServer { server, dir };

    let mut c1 = test.client().await;
    let mut c2 = test.client().await;

    let initial = c1.ok("instance.settings", json!({})).await;
    assert_eq!(
        initial["settings"],
        json!({
            "max_runs": DEFAULT_MAX_RUNS,
            "default_max_runs": DEFAULT_MAX_RUNS,
            "min_max_runs": MIN_MAX_RUNS,
            "max_max_runs": MAX_MAX_RUNS,
            "max_runs_source": "default",
        })
    );
    assert_eq!(test.server.engine().max_runs(), DEFAULT_MAX_RUNS as usize);

    let updated = c1
        .ok("instance.update_settings", json!({ "max_runs": 5 }))
        .await;
    let expected = json!({
        "max_runs": 5,
        "default_max_runs": DEFAULT_MAX_RUNS,
        "min_max_runs": MIN_MAX_RUNS,
        "max_max_runs": MAX_MAX_RUNS,
        "max_runs_source": "setting",
    });
    assert_eq!(updated["settings"], expected);
    assert_eq!(test.server.engine().max_runs(), 5);
    assert_eq!(
        test.server
            .store()
            .get_setting(MAX_RUNS_SETTING)
            .unwrap()
            .as_deref(),
        Some("5")
    );

    // Other open signed-in sessions receive the install-level live event without a company_id.
    let event = c2.event_named("instance.settings_changed").await;
    assert!(event.get("company_id").is_none(), "{event}");
    assert_eq!(event["data"]["settings"], expected);

    drop(c1);
    drop(c2);
    let TestServer { server, dir } = test;
    server.shutdown().await;

    // Restarting with the same data directory restores the saved setting.
    let server = Server::start(config_for(&home, None)).await.unwrap();
    let restarted = TestServer { server, dir };
    let mut c3 = restarted.client().await;
    let reloaded = c3.ok("instance.settings", json!({})).await;
    assert_eq!(reloaded["settings"], expected);
    assert_eq!(reloaded["settings"]["max_runs"], 5);
    assert_eq!(restarted.server.engine().max_runs(), 5);

    restarted.stop().await;
}

#[tokio::test]
async fn instance_settings_validates_bounds_and_rejects_bad_params() {
    let server = TestServer::start().await;
    let mut client = server.client().await;

    for bad in [
        json!({}),
        json!({ "max_runs": 0 }),
        json!({ "max_runs": -1 }),
        json!({ "max_runs": 65 }),
        json!({ "max_runs": 1.5 }),
        json!({ "max_runs": "4" }),
        json!({ "max_runs": null }),
    ] {
        let err = client
            .call("instance.update_settings", bad.clone())
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid, "params: {bad}, err: {err:?}");
    }

    let min = client
        .ok(
            "instance.update_settings",
            json!({ "max_runs": MIN_MAX_RUNS }),
        )
        .await;
    assert_eq!(min["settings"]["max_runs"], MIN_MAX_RUNS);
    assert_eq!(server.server.engine().max_runs(), MIN_MAX_RUNS as usize);

    let max = client
        .ok(
            "instance.update_settings",
            json!({ "max_runs": MAX_MAX_RUNS }),
        )
        .await;
    assert_eq!(max["settings"]["max_runs"], MAX_MAX_RUNS);
    assert_eq!(server.server.engine().max_runs(), MAX_MAX_RUNS as usize);

    server.stop().await;
}

#[tokio::test]
async fn instance_settings_invalid_saved_values_fall_back_to_default() {
    for raw in ["0", "65", "-3", "abc", ""] {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("data");
        {
            let store = Store::open(&home).unwrap();
            store.set_setting(MAX_RUNS_SETTING, raw).unwrap();
        }
        let server = Server::start(config_for(&home, None)).await.unwrap();
        let test = TestServer { server, dir };
        let mut client = test.client().await;
        let res = client.ok("instance.settings", json!({})).await;
        assert_eq!(res["settings"]["max_runs"], DEFAULT_MAX_RUNS, "raw={raw:?}");
        assert_eq!(res["settings"]["max_runs_source"], "default", "raw={raw:?}");
        test.stop().await;
    }
}

#[tokio::test]
async fn instance_settings_override_precedence_and_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("data");
    {
        let store = Store::open(&home).unwrap();
        store.set_setting(MAX_RUNS_SETTING, "4").unwrap();
    }

    // CLI flag override wins over saved setting and rejects live updates.
    let server = Server::start(config_for(&home, Some(MaxRunsOverride::Flag(9))))
        .await
        .unwrap();
    let test = TestServer { server, dir };
    let mut client = test.client().await;
    let res = client.ok("instance.settings", json!({})).await;
    assert_eq!(res["settings"]["max_runs"], 9);
    assert_eq!(res["settings"]["max_runs_source"], "flag");
    assert_eq!(test.server.engine().max_runs(), 9);
    let err = client
        .call("instance.update_settings", json!({ "max_runs": 3 }))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(err.message.contains("--max-runs"), "{err:?}");
    assert_eq!(
        test.server
            .store()
            .get_setting(MAX_RUNS_SETTING)
            .unwrap()
            .as_deref(),
        Some("4")
    );
    drop(client);
    let TestServer { server, dir } = test;
    server.shutdown().await;

    // Env var override wins over saved setting and rejects live updates.
    let server = Server::start(config_for(&home, Some(MaxRunsOverride::Env(7))))
        .await
        .unwrap();
    let test = TestServer { server, dir };
    let mut client = test.client().await;
    let res = client.ok("instance.settings", json!({})).await;
    assert_eq!(res["settings"]["max_runs"], 7);
    assert_eq!(res["settings"]["max_runs_source"], "env");
    let err = client
        .call("instance.update_settings", json!({ "max_runs": 3 }))
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(err.message.contains("ZEROHEAD_MAX_RUNS"), "{err:?}");
    drop(client);
    let TestServer { server, dir } = test;
    server.shutdown().await;

    // Without override, saved setting is active again.
    let server = Server::start(config_for(&home, None)).await.unwrap();
    let test = TestServer { server, dir };
    let mut client = test.client().await;
    let res = client.ok("instance.settings", json!({})).await;
    assert_eq!(res["settings"]["max_runs"], 4);
    assert_eq!(res["settings"]["max_runs_source"], "setting");
    test.stop().await;
}

#[tokio::test]
async fn instance_settings_requires_active_auth_and_is_not_exposed_on_mcp() {
    let mut started = None;
    let server = TestServer::start_with(|config| {
        config.engine.require_connected_harness = false;
        started = Some(HoldingAdapter::install(config));
    })
    .await;
    let mut started = started.unwrap();

    // Unauthenticated socket cannot read or update instance settings.
    let mut anon = server.connect().await;
    assert_eq!(
        anon.call("instance.settings", json!({}))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unauthenticated
    );
    assert_eq!(
        anon.call("instance.update_settings", json!({ "max_runs": 3 }))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unauthenticated
    );

    // Revoked device cannot read or update instance settings.
    let mut owner = server.client().await;
    let victim_token = server.pair("Victim").await;
    let mut victim = server.connect().await;
    let login = victim
        .ok("auth.login", json!({ "token": victim_token }))
        .await;
    let victim_id = login["device"]["id"].as_str().unwrap().to_owned();
    owner
        .ok("devices.revoke", json!({ "device_id": victim_id }))
        .await;
    let mut revoked_reconnect = server.connect().await;
    assert_eq!(
        revoked_reconnect
            .call("auth.login", json!({ "token": victim_token }))
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unauthenticated
    );
    // An already-open revoked socket is closed instead of answering.
    victim
        .send_text(&json!({"id": "99", "method": "instance.settings", "params": {}}).to_string())
        .await;
    assert!(victim.frame().await.is_none());

    // Start an active agent run and confirm MCP never exposes instance.* tools or methods.
    let company = owner
        .ok("companies.create", json!({ "name": "Acme" }))
        .await;
    let company_id = company["company"]["id"].as_str().unwrap();
    let agent = owner
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
            }),
        )
        .await;
    let agent_id = agent["agent"]["id"].as_str().unwrap();
    owner
        .ok(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Check MCP",
                "assignee_agent_id": agent_id,
            }),
        )
        .await;
    let run = next_run(&mut started).await;
    let token = run.mcp.unwrap().token;
    let mcp_url = server.url("/mcp");

    let (status, tools) = post(
        &mcp_url,
        Some(&token),
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}),
    )
    .await;
    assert_eq!(status, 200);
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        !names.iter().any(|n| n.contains("instance")),
        "MCP unexpectedly exposed instance tool: {names:?}"
    );

    let (_, call_err) = post(
        &mcp_url,
        Some(&token),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "instance.update_settings", "arguments": { "max_runs": 10 } }
        }),
    )
    .await;
    assert_eq!(call_err["error"]["code"], -32602);

    let (_, method_err) = post(
        &mcp_url,
        Some(&token),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "instance.settings", "params": {} }),
    )
    .await;
    assert_eq!(method_err["error"]["code"], -32601);

    server.stop().await;
}
