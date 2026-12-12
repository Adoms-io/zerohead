//! Integration tests for standalone continuous chat (`plan/42`, API level 42).

mod common;

use std::time::Duration;

use common::TestServer;
use serde_json::{Value, json};
use zerohead_core::ErrorCode;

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
