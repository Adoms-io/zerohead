//! Integration tests for standalone continuous chat (`plan/42`, API level 42).

mod common;
#[cfg(unix)]
#[path = "../../connectors/tests/openrouter_standin/mod.rs"]
mod openrouter_standin;

use std::time::Duration;

use common::TestServer;
#[cfg(unix)]
use openrouter_standin::OpenRouterStandin;
use serde_json::{Value, json};
use zerohead_core::ErrorCode;
#[cfg(unix)]
use zerohead_core::{AdapterKind, StandaloneChatId};

async fn wait_for_chat_finished(client: &mut common::Client, chat_id: &str) -> (Value, Vec<Value>) {
    let mut deltas = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let frame = tokio::time::timeout(remaining, client.frame())
            .await
            .expect("timed out waiting for standalone_chat.updated")
            .expect("socket closed");
        let event = frame["event"].as_str().unwrap_or("");
        if event == "standalone_chat.delta" && frame["data"]["chat_id"] == chat_id {
            deltas.push(frame["data"].clone());
        } else if event == "standalone_chat.updated"
            && frame["data"]["chat"]["id"] == chat_id
            && let Some(msg) = frame["data"].get("message")
            && msg["role"] == "assistant"
            && msg["status"] != "running"
        {
            return (frame["data"].clone(), deltas);
        }
    }
}

#[tokio::test]
async fn independent_chat_works_with_zero_companies_and_streams_events() {
    let server = TestServer::start().await;
    let mut client = server.client().await;

    // Verify 0 companies exist.
    let companies = client.ok("companies.list", json!({})).await;
    assert_eq!(companies["companies"].as_array().unwrap().len(), 0);

    // Create chat with initial message.
    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "claude_code",
                "initial_message": "Hello from zero companies"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["chat"]["title"], "Hello from zero companies");
    assert!(created["chat"]["company_id"].is_null());
    assert_eq!(created["user_message"]["role"], "user");
    assert_eq!(created["assistant_message"]["status"], "running");

    let (finished, _deltas) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(finished["message"]["status"], "complete");
    assert!(
        !finished["message"]["content"]
            .as_str()
            .unwrap()
            .trim()
            .is_empty()
    );

    // Isolated chat directory must exist under `<data dir>/chats/<chat-id>`.
    let chat_dir = server.dir.path().join("data").join("chats").join(&chat_id);
    assert!(
        chat_dir.is_dir(),
        "expected chat dir {}",
        chat_dir.display()
    );

    // Fetch messages via standalone_chat.get.
    let fetched = client
        .ok("standalone_chat.get", json!({ "chat_id": chat_id }))
        .await;
    assert_eq!(fetched["messages"].as_array().unwrap().len(), 2);
    assert_eq!(fetched["has_more"], false);

    // Delete chat removes directory and emits standalone_chat.deleted.
    let deleted = client
        .ok("standalone_chat.delete", json!({ "chat_id": chat_id }))
        .await;
    assert_eq!(deleted["deleted"], true);
    assert!(!chat_dir.exists());

    server.stop().await;
}

#[tokio::test]
async fn company_attach_disconnect_and_openrouter_guard() {
    let server = TestServer::start().await;
    let mut client = server.client().await;

    let co = client
        .ok("companies.create", json!({ "name": "Orbital Labs" }))
        .await;
    let company_id = co["company"]["id"].as_str().unwrap().to_owned();

    // Create an independent chat.
    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "claude_code",
                "title": "Strategy"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();
    assert!(created["chat"]["company_id"].is_null());

    // Attach to company.
    let attached = client
        .ok(
            "standalone_chat.update",
            json!({
                "chat_id": chat_id,
                "company_id": company_id
            }),
        )
        .await;
    assert_eq!(attached["chat"]["company_id"], company_id);
    assert_eq!(attached["chat"]["company_name"], "Orbital Labs");

    // Send a turn while attached.
    client
        .ok(
            "standalone_chat.send",
            json!({ "chat_id": chat_id, "content": "Who is on the team?" }),
        )
        .await;
    let (finished, _) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(finished["message"]["status"], "complete");

    // Disconnect from company -> company_id becomes null and harness_session_id is cleared.
    let detached = client
        .ok(
            "standalone_chat.update",
            json!({
                "chat_id": chat_id,
                "company_id": null
            }),
        )
        .await;
    assert!(detached["chat"]["company_id"].is_null());
    assert!(detached["chat"]["company_name"].is_null());
    let stored = server
        .server
        .store()
        .get_standalone_chat_internal(&zerohead_core::StandaloneChatId::from(chat_id.as_str()))
        .unwrap();
    assert!(stored.harness_session_id.is_none());

    // OpenRouter model on Pi without an install OpenRouter key must fail with Conflict.
    let or_err = client
        .call(
            "standalone_chat.create",
            json!({
                "adapter": "pi",
                "model": "openrouter/anthropic/claude-sonnet-4",
                "initial_message": "Hi"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(or_err.code, ErrorCode::Conflict);

    // Reject non-harness adapter (process).
    let proc_err = client
        .call(
            "standalone_chat.create",
            json!({
                "adapter": "process",
                "title": "Bad"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(proc_err.code, ErrorCode::Invalid);

    server.stop().await;
}

#[tokio::test]
async fn disconnected_harness_refuses_send_with_conflict() {
    let server = TestServer::start_unconnected().await;
    let mut client = server.client().await;

    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "claude_code",
                "title": "Offline test"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();

    let err = client
        .call(
            "standalone_chat.send",
            json!({
                "chat_id": chat_id,
                "content": "Should fail because harness is not connected"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);

    server.stop().await;
}

#[cfg(unix)]
fn write_executable_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[tokio::test]
async fn child_env_excludes_mcp_and_bin_and_uses_locked_down_flags() {
    let server = TestServer::start_unconnected().await;
    let dump_path = server.dir.path().join("env-and-args.txt");
    let script = write_executable_script(
        server.dir.path(),
        "fake-claude-inspect.sh",
        &format!(
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "claude 1.0.0"
  exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  echo '{{"loggedIn":true}}'
  exit 0
fi
{{
  echo "ARGS=$*"
  echo "ZEROHEAD_MCP_URL=${{ZEROHEAD_MCP_URL:-UNSET}}"
  echo "ZEROHEAD_MCP_TOKEN=${{ZEROHEAD_MCP_TOKEN:-UNSET}}"
  echo "ZEROHEAD_AGENT_SESSION=${{ZEROHEAD_AGENT_SESSION:-UNSET}}"
  echo "ZEROHEAD_BIN=${{ZEROHEAD_BIN:-UNSET}}"
}} > "{dump}"
cat >/dev/null
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"sess-inspect-1"}}'
printf '%s\n' '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Inspected ok."}}]}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"result":"Inspected ok.","session_id":"sess-inspect-1"}}'
"#,
            dump = dump_path.display()
        ),
    );

    server
        .server
        .harnesses()
        .connect(AdapterKind::ClaudeCode, script.to_str())
        .await
        .unwrap();

    let mut client = server.client().await;
    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "claude_code",
                "initial_message": "Inspect env"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();
    let (finished, _) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(finished["message"]["status"], "complete");

    let dump = std::fs::read_to_string(&dump_path).unwrap();
    assert!(dump.contains("ZEROHEAD_MCP_URL=UNSET"), "{dump}");
    assert!(dump.contains("ZEROHEAD_MCP_TOKEN=UNSET"), "{dump}");
    assert!(dump.contains("ZEROHEAD_AGENT_SESSION=UNSET"), "{dump}");
    assert!(dump.contains("ZEROHEAD_BIN=UNSET"), "{dump}");
    assert!(dump.contains("--permission-mode plan"), "{dump}");
    assert!(dump.contains("--disallowedTools"), "{dump}");
    assert!(!dump.contains("bypassPermissions"), "{dump}");

    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn company_context_is_quoted_when_connected_and_omitted_after_disconnect() {
    let server = TestServer::start_unconnected().await;
    let log_path = server.dir.path().join("system-prompts.txt");
    let script = write_executable_script(
        server.dir.path(),
        "fake-claude-context.sh",
        &format!(
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "claude 1.0.0"
  exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  echo '{{"loggedIn":true}}'
  exit 0
fi
echo "===TURN===" >> "{log}"
for arg in "$@"; do
  echo "$arg" >> "{log}"
done
cat >/dev/null
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"sess-co-1"}}'
printf '%s\n' '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Got context."}}]}}}}'
printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"result":"Got context.","session_id":"sess-co-1"}}'
"#,
            log = log_path.display()
        ),
    );

    server
        .server
        .harnesses()
        .connect(AdapterKind::ClaudeCode, script.to_str())
        .await
        .unwrap();

    let mut client = server.client().await;
    let co = client
        .ok("companies.create", json!({ "name": "Nebula Corp" }))
        .await;
    let company_id = co["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code"
            }),
        )
        .await;

    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "claude_code",
                "company_id": company_id,
                "initial_message": "Who works here?"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();
    let (finished1, _) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(finished1["message"]["status"], "complete");

    // Assert harness_session_id was recorded BEFORE disconnect.
    let before = server
        .server
        .store()
        .get_standalone_chat_internal(&StandaloneChatId::from(chat_id.as_str()))
        .unwrap();
    assert_eq!(before.harness_session_id.as_deref(), Some("sess-co-1"));

    // Disconnect from company -> clears harness_session_id.
    client
        .ok(
            "standalone_chat.update",
            json!({ "chat_id": chat_id, "company_id": null }),
        )
        .await;
    let after = server
        .server
        .store()
        .get_standalone_chat_internal(&StandaloneChatId::from(chat_id.as_str()))
        .unwrap();
    assert!(after.harness_session_id.is_none());

    // Send second turn after disconnect.
    client
        .ok(
            "standalone_chat.send",
            json!({ "chat_id": chat_id, "content": "Independent follow-up" }),
        )
        .await;
    let (finished2, _) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(finished2["message"]["status"], "complete");

    let log = std::fs::read_to_string(&log_path).unwrap();
    let turns: Vec<&str> = log.split("===TURN===").skip(1).collect();
    assert_eq!(turns.len(), 2, "expected 2 turns in log:\n{log}");
    assert!(
        turns[0].contains("Nebula Corp"),
        "turn 1 missing company:\n{}",
        turns[0]
    );
    assert!(
        turns[0].contains("> Agent: Ada (Engineer)"),
        "turn 1 missing quoted roster:\n{}",
        turns[0]
    );
    assert!(
        !turns[1].contains("Nebula Corp"),
        "turn 2 leaked company after disconnect:\n{}",
        turns[1]
    );
    assert!(
        !turns[1].contains("Agent: Ada"),
        "turn 2 leaked roster after disconnect:\n{}",
        turns[1]
    );

    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn concurrent_send_returns_conflict_and_cancel_persists_cancelled() {
    let server = TestServer::start_unconnected().await;
    let script = write_executable_script(
        server.dir.path(),
        "fake-claude-slow.sh",
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "claude 1.0.0"
  exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  echo '{"loggedIn":true}'
  exit 0
fi
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-slow-1"}'
sleep 30
"#,
    );

    server
        .server
        .harnesses()
        .connect(AdapterKind::ClaudeCode, script.to_str())
        .await
        .unwrap();

    let mut client = server.client().await;
    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "claude_code",
                "initial_message": "Long running question"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();

    // Concurrent send while running must return Conflict.
    let err = client
        .call(
            "standalone_chat.send",
            json!({ "chat_id": chat_id, "content": "Second concurrent send" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);

    // Cancel stops the run and persists cancelled status.
    let cancel_res = client
        .ok("standalone_chat.cancel", json!({ "chat_id": chat_id }))
        .await;
    assert_eq!(cancel_res["cancelled"], true);

    let (finished, _) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(finished["message"]["status"], "cancelled");

    let fetched = client
        .ok("standalone_chat.get", json!({ "chat_id": chat_id }))
        .await;
    let msgs = fetched["messages"].as_array().unwrap();
    assert_eq!(msgs[1]["status"], "cancelled");

    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn openrouter_key_is_injected_and_redacted_in_streamed_output() {
    let key = "sk-or-test-standalone-secret-99887766";
    let standin = OpenRouterStandin::start(key.to_owned()).await;
    let server = TestServer::start_unconnected().await;
    server.server.point_openrouter_at(&standin.url).unwrap();

    let script = write_executable_script(
        server.dir.path(),
        "fake-pi-openrouter.sh",
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "pi 1.7.0"
  exit 0
fi
printf '{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"Key seen: %s"}}\n' "${OPENROUTER_API_KEY:-MISSING}"
printf '{"type":"agent_end","messages":[{"role":"assistant","content":[{"type":"text","text":"Key seen: %s"}]}],"willRetry":false}\n' "${OPENROUTER_API_KEY:-MISSING}"
printf '{"type":"agent_settled","aborted":false}\n'
"#,
    );

    server
        .server
        .harnesses()
        .connect(AdapterKind::Pi, script.to_str())
        .await
        .unwrap();

    let mut client = server.client().await;
    client
        .ok("openrouter.set_key", json!({ "api_key": key }))
        .await;

    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "pi",
                "model": "openrouter/anthropic/claude-sonnet-4",
                "initial_message": "Echo key"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();
    let (finished, deltas) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(finished["message"]["status"], "complete");

    let content = finished["message"]["content"].as_str().unwrap();
    assert!(
        !content.contains("MISSING"),
        "key was not injected: {content}"
    );
    assert!(
        !content.contains(key),
        "key leaked in final content: {content}"
    );
    assert!(
        content.contains("[redacted]"),
        "expected redaction marker: {content}"
    );
    for d in &deltas {
        assert!(!d.to_string().contains(key), "key leaked in delta: {d}");
    }

    server.stop().await;
}

#[cfg(unix)]
#[tokio::test]
async fn stale_session_failure_clears_harness_session_id() {
    let server = TestServer::start_unconnected().await;
    let script = write_executable_script(
        server.dir.path(),
        "fake-claude-stale-session.sh",
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
  echo "claude 1.0.0"
  exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  echo '{"loggedIn":true}'
  exit 0
fi
cat >/dev/null
for arg in "$@"; do
  if [ "$arg" = "--resume" ]; then
    echo "Error: session not found for resume" >&2
    exit 1
  fi
done
printf '%s\n' '{"type":"system","subtype":"init","session_id":"sess-stale-1"}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"First turn ok."}]}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"First turn ok.","session_id":"sess-stale-1"}'
"#,
    );

    server
        .server
        .harnesses()
        .connect(AdapterKind::ClaudeCode, script.to_str())
        .await
        .unwrap();

    let mut client = server.client().await;
    let created = client
        .ok(
            "standalone_chat.create",
            json!({
                "adapter": "claude_code",
                "initial_message": "Turn one"
            }),
        )
        .await;
    let chat_id = created["chat"]["id"].as_str().unwrap().to_owned();
    let (fin1, _) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(fin1["message"]["status"], "complete");

    let stored1 = server
        .server
        .store()
        .get_standalone_chat_internal(&StandaloneChatId::from(chat_id.as_str()))
        .unwrap();
    assert_eq!(stored1.harness_session_id.as_deref(), Some("sess-stale-1"));

    // Second turn attempts --resume and fails with a stale session error -> clears harness_session_id.
    client
        .ok(
            "standalone_chat.send",
            json!({ "chat_id": chat_id, "content": "Turn two" }),
        )
        .await;
    let (fin2, _) = wait_for_chat_finished(&mut client, &chat_id).await;
    assert_eq!(fin2["message"]["status"], "failed");
    assert!(
        fin2["message"]["error"]
            .as_str()
            .unwrap_or("")
            .contains("Previous session expired"),
        "{fin2}"
    );

    let stored2 = server
        .server
        .store()
        .get_standalone_chat_internal(&StandaloneChatId::from(chat_id.as_str()))
        .unwrap();
    assert!(stored2.harness_session_id.is_none());

    server.stop().await;
}
