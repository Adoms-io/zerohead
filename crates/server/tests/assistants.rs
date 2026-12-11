//! Personal Assistants (`plan/31`, API level 33): chat threads backed by `TaskKind::Chat`,
//! conversational prompts, MCP guards (`task_set_status` refused on chat, `task_list_mine`
//! excludes chat), thread lifecycle, and promotion to company work tasks.

mod common;

use common::{Client, HoldingAdapter, TestServer, next_run, post};
use serde_json::{Value, json};
use zerohead_core::connect::API_LEVEL;

async fn mcp_tool(
    server: &TestServer,
    token: &str,
    name: &str,
    arguments: Value,
) -> Result<String, String> {
    let (status, body) = post(
        &server.url("/mcp"),
        Some(token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments}
        }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let result = &body["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_owned();
    if result["isError"] == true {
        Err(text)
    } else {
        Ok(text)
    }
}

async fn setup_company(client: &mut Client) -> String {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    company_id
}

#[tokio::test]
async fn api_level_is_at_least_33() {
    const {
        assert!(API_LEVEL >= 33);
    }
}

#[tokio::test]
async fn assistants_rpc_lifecycle_and_promotion() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let assistant = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Bo",
                "title": "Personal assistant",
                "adapter": "claude_code",
                "adapter_config": {"env": {"ZEROHEAD_FAKE_SCENARIO": "text_only"}},
                "independent": true,
            }),
        )
        .await["agent"]
        .clone();
    let assistant_id = assistant["id"].as_str().unwrap().to_owned();

    let team_agent = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Ada",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": {"env": {"ZEROHEAD_FAKE_SCENARIO": "text_only"}},
            }),
        )
        .await["agent"]
        .clone();
    let team_agent_id = team_agent["id"].as_str().unwrap().to_owned();

    // Team agent cannot have assistant chat threads.
    let err = client
        .call(
            "assistants.create_thread",
            json!({
                "company_id": company_id,
                "agent_id": team_agent_id,
                "message": "Hi Ada",
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(zerohead_core::enum_str(&err.code), "invalid");

    // Create a chat thread for Bo; title is auto-derived from the first line.
    let created = client
        .ok(
            "assistants.create_thread",
            json!({
                "company_id": company_id,
                "agent_id": assistant_id,
                "message": "Plan my Thursday morning\nInclude a gym slot.",
            }),
        )
        .await;
    let thread_id = created["thread"]["id"].as_str().unwrap().to_owned();
    assert_eq!(created["thread"]["kind"], "chat");
    assert_eq!(created["thread"]["status"], "in_progress");
    assert_eq!(created["thread"]["title"], "Plan my Thursday morning");
    assert_eq!(
        created["comment"]["body"],
        "Plan my Thursday morning\nInclude a gym slot."
    );

    // Wait for the assistant's reply run to finish.
    let finished = client.event_named("run.finished").await;
    assert_eq!(finished["data"]["run"]["status"], "succeeded");
    assert_eq!(finished["data"]["run"]["task_id"], thread_id);

    // Chat thread must NOT be auto-closed after the run finishes.
    let after_run = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": thread_id}),
        )
        .await["task"]
        .clone();
    assert_eq!(after_run["status"], "in_progress");

    // Default tasks.list excludes chat threads; kind=chat or include_chat=true returns them.
    let work_tasks = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert!(work_tasks.is_empty());
    let chat_tasks = client
        .ok(
            "tasks.list",
            json!({"company_id": company_id, "kind": "chat"}),
        )
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(chat_tasks.len(), 1);
    assert_eq!(chat_tasks[0]["id"], thread_id);

    // assistants.list_threads returns the summary.
    let listed = client
        .ok(
            "assistants.list_threads",
            json!({"company_id": company_id, "agent_id": assistant_id}),
        )
        .await["threads"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], thread_id);
    assert_eq!(listed[0]["agent_id"], assistant_id);
    assert!(!listed[0]["last_preview"].as_str().unwrap().is_empty());

    // Send a follow-up message and wait for the second turn to finish.
    let sent = client
        .ok(
            "assistants.send_message",
            json!({
                "company_id": company_id,
                "thread_id": thread_id,
                "body": "Move gym to 7am.",
            }),
        )
        .await;
    assert_eq!(sent["comment"]["body"], "Move gym to 7am.");
    let finished2 = client.event_named("run.finished").await;
    assert_eq!(finished2["data"]["run"]["status"], "succeeded");

    // Promote a turn to a real company task assigned to Ada.
    let promoted = client
        .ok(
            "assistants.promote_to_task",
            json!({
                "company_id": company_id,
                "thread_id": thread_id,
                "title": "Book Thursday studio",
                "description": "From chat with Bo.",
                "assignee_agent_id": team_agent_id,
                "priority": "high",
            }),
        )
        .await["task"]
        .clone();
    assert_eq!(promoted["kind"], "work");
    assert_eq!(promoted["promoted_from_task_id"], thread_id);
    assert_eq!(promoted["assignee_agent_id"], team_agent_id);

    // Chat thread stays open; work task now appears in default tasks.list.
    let work_tasks = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await["tasks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(work_tasks.len(), 1);
    assert_eq!(work_tasks[0]["id"], promoted["id"]);

    // Rename & archive thread, then reopen without waking.
    let updated = client
        .ok(
            "assistants.update_thread",
            json!({
                "company_id": company_id,
                "thread_id": thread_id,
                "title": "Thursday schedule",
                "archived": true,
            }),
        )
        .await["thread"]
        .clone();
    assert_eq!(updated["title"], "Thursday schedule");
    assert_eq!(updated["status"], "done");

    let open_threads = client
        .ok(
            "assistants.list_threads",
            json!({"company_id": company_id, "agent_id": assistant_id}),
        )
        .await["threads"]
        .as_array()
        .unwrap()
        .clone();
    assert!(open_threads.is_empty());

    let all_threads = client
        .ok(
            "assistants.list_threads",
            json!({
                "company_id": company_id,
                "agent_id": assistant_id,
                "include_archived": true,
            }),
        )
        .await["threads"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(all_threads.len(), 1);

    let reopened = client
        .ok(
            "assistants.update_thread",
            json!({
                "company_id": company_id,
                "thread_id": thread_id,
                "archived": false,
            }),
        )
        .await["thread"]
        .clone();
    assert_eq!(reopened["status"], "in_progress");

    server.stop().await;
}

#[tokio::test]
async fn mcp_refuses_task_set_status_on_chat_and_task_list_mine_excludes_chats() {
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        specs = Some(HoldingAdapter::install(config));
        config.engine.max_runs = 2;
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let assistant = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Bo",
                "title": "Personal assistant",
                "adapter": "claude_code",
                "independent": true,
            }),
        )
        .await["agent"]
        .clone();
    let assistant_id = assistant["id"].as_str().unwrap().to_owned();

    // Create one chat thread; HoldingAdapter holds the run so we can inspect prompt & call MCP tools.
    let created = client
        .ok(
            "assistants.create_thread",
            json!({
                "company_id": company_id,
                "agent_id": assistant_id,
                "message": "Check my tasks",
            }),
        )
        .await;
    let thread_id = created["thread"]["id"].as_str().unwrap().to_owned();
    let spec = next_run(&mut specs).await;
    assert!(
        spec.prompt
            .contains("This is an ongoing 1-on-1 conversation with the owner."),
        "{}",
        spec.prompt
    );
    assert!(spec.prompt.contains("Check my tasks"), "{}", spec.prompt);
    assert!(!spec.prompt.contains("task_set_status"), "{}", spec.prompt);

    let token = spec.mcp.unwrap().token;

    // task_set_status must refuse chat threads.
    let err = mcp_tool(
        &server,
        &token,
        "task_set_status",
        json!({"task_id": thread_id, "status": "done"}),
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("chat thread"),
        "expected chat thread refusal, got: {err}"
    );

    // task_list_mine must exclude chat threads.
    let mine = mcp_tool(&server, &token, "task_list_mine", json!({}))
        .await
        .unwrap();
    let parsed: Vec<Value> = serde_json::from_str(&mine).unwrap();
    assert!(
        parsed.is_empty(),
        "task_list_mine should exclude chat threads: {parsed:?}"
    );

    server.stop().await;
}

#[tokio::test]
async fn tasks_create_refuses_chat_kind_and_chat_preserves_indentation() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;

    let assistant = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Bo",
                "title": "Assistant",
                "adapter": "process",
                "adapter_config": {"command": "echo ok"},
                "independent": true,
                "paused": true,
            }),
        )
        .await;
    let agent_id = assistant["agent"]["id"].as_str().unwrap().to_owned();

    let err = client
        .call(
            "tasks.create",
            json!({
                "company_id": company_id,
                "title": "Bad chat",
                "kind": "chat",
                "assignee_agent_id": agent_id,
            }),
        )
        .await
        .unwrap_err();
    assert!(
        err.message.contains("assistants.create_thread"),
        "expected refusal pointing to assistants.create_thread, got: {err:?}"
    );

    let indented = "    fn main() {\n        println!(\"hi\");\n    }";
    let created = client
        .ok(
            "assistants.create_thread",
            json!({
                "company_id": company_id,
                "agent_id": agent_id,
                "message": indented,
            }),
        )
        .await;
    assert_eq!(created["comment"]["body"].as_str().unwrap(), indented);

    let thread_id = created["thread"]["id"].as_str().unwrap().to_owned();
    let follow_up = "  - item 1\n    - nested";
    let sent = client
        .ok(
            "assistants.send_message",
            json!({
                "company_id": company_id,
                "thread_id": thread_id,
                "body": follow_up,
            }),
        )
        .await;
    assert_eq!(sent["comment"]["body"].as_str().unwrap(), follow_up);

    server.stop().await;
}
