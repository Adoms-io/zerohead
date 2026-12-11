//! Server RPC tests for Plan 32: automatic fallback models & adapter cooldowns.

mod common;

use common::TestServer;
use serde_json::json;
use zerohead_core::{AdapterKind, FallbackReason, HarnessConnection, now_ms};

#[tokio::test]
async fn agent_and_company_fallback_chains_validate_and_save() {
    let server = TestServer::start_unconnected().await;
    // Connect Claude Code and Codex so validation accepts them (and leave Cursor disconnected).
    server
        .server
        .store()
        .set_harness_connection(&HarnessConnection {
            harness: AdapterKind::ClaudeCode,
            path: "/usr/bin/claude".into(),
            version: "1.0".into(),
            settings_file: None,
            connected_at: now_ms(),
        })
        .unwrap();
    server
        .server
        .store()
        .set_harness_connection(&HarnessConnection {
            harness: AdapterKind::Codex,
            path: "/usr/bin/codex".into(),
            version: "1.0".into(),
            settings_file: None,
            connected_at: now_ms(),
        })
        .unwrap();

    let mut client = server.client().await;
    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    client.event_named("company.created").await;

    let agent_id = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": {"model": "claude-opus-4-6"},
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client.event_named("agent.created").await;

    // 1. Reject http/process adapters
    let code = client
        .fails(
            "agents.update",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "fallback_chain": [{"adapter": "http"}],
            }),
        )
        .await;
    assert_eq!(code, "invalid");

    // 2. Reject disconnected harness (Cursor)
    let code = client
        .fails(
            "agents.update",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "fallback_chain": [{"adapter": "cursor"}],
            }),
        )
        .await;
    assert_eq!(code, "invalid");

    // 3. Reject self-fallback (duplicating primary)
    let code = client
        .fails(
            "agents.update",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "fallback_chain": [{"adapter": "claude_code", "model": "claude-opus-4-6"}],
            }),
        )
        .await;
    assert_eq!(code, "invalid");

    // 4. Reject duplicate entries in chain
    let code = client
        .fails(
            "agents.update",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "fallback_chain": [
                    {"adapter": "codex", "model": "o3"},
                    {"adapter": "codex", "model": "o3"},
                ],
            }),
        )
        .await;
    assert_eq!(code, "invalid");

    // 5. Reject invalid effort
    let code = client
        .fails(
            "agents.update",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "fallback_chain": [{"adapter": "codex", "model": "o3", "effort": "turbo_bogus"}],
            }),
        )
        .await;
    assert_eq!(code, "invalid");

    // 6. Reject > 5 entries
    let code = client
        .fails(
            "companies.update_settings",
            json!({
                "company_id": company_id,
                "default_fallback_chain": [
                    {"adapter": "codex", "model": "m1"},
                    {"adapter": "codex", "model": "m2"},
                    {"adapter": "codex", "model": "m3"},
                    {"adapter": "codex", "model": "m4"},
                    {"adapter": "codex", "model": "m5"},
                    {"adapter": "codex", "model": "m6"},
                ],
            }),
        )
        .await;
    assert_eq!(code, "invalid");

    // 7. Save valid agent fallback chain & mode
    let updated = client
        .ok(
            "agents.update",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "fallback_mode": "custom",
                "fallback_chain": [
                    {"adapter": "codex", "model": "o3", "effort": "high"}
                ],
            }),
        )
        .await["agent"]
        .clone();
    assert_eq!(updated["fallback_mode"], "custom");
    assert_eq!(updated["fallback_chain"][0]["adapter"], "codex");
    assert_eq!(updated["fallback_chain"][0]["model"], "o3");
    assert_eq!(updated["fallback_chain"][0]["effort"], "high");

    // 8. Save valid company default fallback chain
    let settings = client
        .ok(
            "companies.update_settings",
            json!({
                "company_id": company_id,
                "default_fallback_chain": [
                    {"adapter": "codex", "model": "o3"}
                ],
            }),
        )
        .await["settings"]
        .clone();
    assert_eq!(settings["default_fallback_chain"][0]["adapter"], "codex");
    assert_eq!(settings["default_fallback_chain"][0]["model"], "o3");

    server.stop().await;
}

#[tokio::test]
async fn fallback_cooldowns_list_clear_and_broadcast_event() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    client.event_named("company.created").await;

    let now = now_ms();
    server
        .server
        .store()
        .upsert_adapter_cooldown(
            AdapterKind::ClaudeCode,
            "",
            FallbackReason::AuthExpired,
            "not logged in",
            now + 3_600_000,
            now,
        )
        .unwrap();

    let listed = client.ok("fallback.cooldowns", json!({})).await;
    assert_eq!(listed["cooldowns"].as_array().unwrap().len(), 1);
    assert_eq!(listed["cooldowns"][0]["adapter"], "claude_code");
    assert_eq!(listed["cooldowns"][0]["reason"], "auth_expired");

    let cleared = client
        .ok("fallback.clear_cooldown", json!({"adapter": "claude_code"}))
        .await;
    assert!(cleared["cooldowns"].as_array().unwrap().is_empty());

    let event = client.event_named("fallback.changed").await;
    assert!(event["data"]["cooldowns"].as_array().unwrap().is_empty());

    server.stop().await;
}

#[tokio::test]
async fn api_level_is_at_least_34_and_fallback_changed_broadcasts_once() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let info = client.ok("connect.status", json!({})).await;
    let level = info["server"]["api_level"].as_u64().unwrap();
    assert!(level >= 34, "expected api_level >= 34, got {level}");

    // Create two companies so we can verify fallback.changed is broadcast once (install-level).
    let c1 = client.ok("companies.create", json!({"name": "One"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let c2 = client.ok("companies.create", json!({"name": "Two"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": c1}))
        .await;
    client
        .ok("events.subscribe", json!({"company_id": c2}))
        .await;

    let now = now_ms();
    server
        .server
        .store()
        .upsert_adapter_cooldown(
            AdapterKind::ClaudeCode,
            "",
            FallbackReason::AuthExpired,
            "not logged in",
            now + 3_600_000,
            now,
        )
        .unwrap();
    client
        .ok("fallback.clear_cooldown", json!({"adapter": "claude_code"}))
        .await;
    let ev = client.event_named("fallback.changed").await;
    assert_eq!(ev["company_id"], "");

    server.stop().await;
}
