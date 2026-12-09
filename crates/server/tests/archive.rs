//! Archiving, restoring and deleting an agent over the client protocol (`plan/12`).

mod common;

use std::time::Duration;

use common::{Client, TestServer};
use serde_json::{Value, json};
use zerohead_core::API_LEVEL;

async fn setup_company(client: &mut Client) -> String {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    company_id
}

async fn create_agent(
    client: &mut Client,
    company_id: &str,
    name: &str,
    boss: Option<&str>,
) -> String {
    let mut params = json!({
        "company_id": company_id,
        "name": name,
        "title": "Engineer",
        "adapter": "claude_code",
        "adapter_config": {"env": {"TOKEN": (["made", "up", "value"].join("-"))}},
    });
    if let Some(boss) = boss {
        params["reports_to"] = json!(boss);
    }
    let created = client.ok("agents.create", params).await;
    created["agent"]["id"].as_str().unwrap().to_owned()
}

/// Waits until the agent's run for its task has ended (an agent with a run going cannot be
/// archived): on a slow computer the run is still going when the events go quiet for a moment.
async fn wait_for_its_run_to_end(client: &mut Client, company_id: &str, agent_id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let runs = client
            .ok(
                "runs.list",
                json!({"company_id": company_id, "agent_id": agent_id}),
            )
            .await;
        let runs = runs["runs"].as_array().unwrap();
        let going = runs
            .iter()
            .any(|run| matches!(run["status"].as_str(), Some("queued" | "running")));
        if !runs.is_empty() && !going {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the run did not end: {runs:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn names(list: &Value) -> Vec<String> {
    list["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|agent| agent["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn api_level_has_the_archive() {
    const { assert!(API_LEVEL >= 9) };
    let server = TestServer::start().await;
    let token = server.pair("Test").await;
    let mut client = server.connect().await;
    let login = client.ok("auth.login", json!({"token": token})).await;
    assert_eq!(login["server"]["api_level"], API_LEVEL);
    server.stop().await;
}

#[tokio::test]
async fn archive_restore_and_delete_over_the_protocol() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = setup_company(&mut client).await;
    let ada = create_agent(&mut client, &company_id, "Ada", None).await;
    let bo = create_agent(&mut client, &company_id, "Bo", Some(&ada)).await;
    let cy = create_agent(&mut client, &company_id, "Cy", Some(&bo)).await;
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Write the page"}),
        )
        .await;
    let task_id = task["task"]["id"].as_str().unwrap().to_owned();
    // An open subtask keeps the task open after its run (`plan/05` §7), so archiving hands it back.
    client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "A part of it", "parent_task_id": task_id}),
        )
        .await;
    client
        .ok(
            "tasks.update",
            json!({"company_id": company_id, "task_id": task_id, "assignee_agent_id": bo}),
        )
        .await;
    wait_for_its_run_to_end(&mut client, &company_id, &bo).await;
    while !client.no_event_within(Duration::from_millis(200)).await {
        client.event().await;
    }

    let archived = client
        .ok(
            "agents.archive",
            json!({"company_id": company_id, "agent_id": bo}),
        )
        .await;
    assert!(archived["agent"]["archived_at"].is_i64());
    assert_eq!(
        archived["agent"]["adapter_config"]["env"]["TOKEN"],
        json!({"set": true}),
        "secrets stay on the server"
    );
    let event = client.event_named("agent.updated").await;
    assert_eq!(event["data"]["agent"]["id"], bo.as_str());
    let moved = client.event_named("agent.updated").await;
    assert_eq!(moved["data"]["agent"]["id"], cy.as_str());
    assert_eq!(moved["data"]["agent"]["reports_to"], ada.as_str());
    let handed_back = client.event_named("task.updated").await;
    assert_eq!(handed_back["data"]["task"]["id"], task_id.as_str());
    assert!(handed_back["data"]["task"]["assignee_agent_id"].is_null());

    let live = client
        .ok("agents.list", json!({"company_id": company_id}))
        .await;
    assert_eq!(names(&live), ["Ada", "Cy"]);
    let archive = client
        .ok(
            "agents.list",
            json!({"company_id": company_id, "archived": true}),
        )
        .await;
    assert_eq!(names(&archive), ["Bo"]);

    let refusal = json!({"company_id": company_id, "agent_id": bo});
    assert_eq!(
        client.fails("agents.run_now", refusal.clone()).await,
        "conflict"
    );
    assert_eq!(
        client
            .fails(
                "agents.update",
                json!({"company_id": company_id, "agent_id": bo, "name": "Bob"}),
            )
            .await,
        "conflict"
    );
    assert_eq!(
        client
            .fails(
                "tasks.update",
                json!({"company_id": company_id, "task_id": task_id, "assignee_agent_id": bo}),
            )
            .await,
        "conflict"
    );
    assert_eq!(
        client
            .fails(
                "agents.update",
                json!({"company_id": company_id, "agent_id": cy, "reports_to": bo}),
            )
            .await,
        "conflict",
        "an archived agent manages no one"
    );
    assert_eq!(
        client.fails("agents.archive", refusal.clone()).await,
        "conflict"
    );

    let restored = client
        .ok(
            "agents.restore",
            json!({"company_id": company_id, "agent_id": bo}),
        )
        .await;
    assert_eq!(restored["agent"]["status"], "paused");
    assert!(restored["agent"].get("archived_at").is_none());
    assert_eq!(
        client
            .fails(
                "agents.delete",
                json!({"company_id": company_id, "agent_id": bo}),
            )
            .await,
        "conflict",
        "archive it first"
    );

    client
        .ok(
            "agents.archive",
            json!({"company_id": company_id, "agent_id": bo}),
        )
        .await;
    while !client.no_event_within(Duration::from_millis(200)).await {
        client.event().await;
    }
    client
        .ok(
            "agents.delete",
            json!({"company_id": company_id, "agent_id": bo}),
        )
        .await;
    let deleted = client.event_named("agent.deleted").await;
    assert_eq!(deleted["data"]["agent_id"], bo.as_str());
    assert_eq!(deleted["company_id"], company_id.as_str());

    let gone = client
        .ok(
            "agents.get",
            json!({"company_id": company_id, "agent_id": bo}),
        )
        .await;
    assert!(gone["agent"]["deleted_at"].is_i64());
    assert_eq!(gone["agent"]["name"], "Bo");
    assert_eq!(gone["agent"]["adapter_config"], json!({}));
    let archive = client
        .ok(
            "agents.list",
            json!({"company_id": company_id, "archived": true}),
        )
        .await;
    assert!(names(&archive).is_empty());
    // Past records still name it: `{deleted: true}` answers deleted agents, settings emptied.
    let deleted_list = client
        .ok(
            "agents.list",
            json!({"company_id": company_id, "deleted": true}),
        )
        .await;
    assert_eq!(names(&deleted_list), vec!["Bo"]);
    assert_eq!(deleted_list["agents"][0]["adapter_config"], json!({}));
    let live = client
        .ok("agents.list", json!({"company_id": company_id}))
        .await;
    assert!(!names(&live).contains(&"Bo".to_string()));
    for method in ["agents.restore", "agents.archive", "agents.delete"] {
        assert_eq!(
            client
                .fails(method, json!({"company_id": company_id, "agent_id": bo}))
                .await,
            "not_found",
            "{method}"
        );
    }
    server.stop().await;
}
