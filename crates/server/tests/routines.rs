//! Routines over the client protocol (`plan/20`, API level 16). The clock rules are tested with a
//! fixed clock in `crates/engine/tests/routines.rs`; here the methods, their refusals and events.
//! Runs go to the holding adapter, which starts no process.

mod common;

use common::{Client, HoldingAdapter, TestServer, next_run};
use serde_json::{Value, json};
use zerohead_core::API_LEVEL;
use zerohead_core::rpc::METHODS;

async fn setup(client: &mut Client) -> (String, String) {
    let company = client.ok("companies.create", json!({"name": "Acme"})).await;
    let company_id = company["company"]["id"].as_str().unwrap().to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    let agent = client
        .ok(
            "agents.create",
            json!({"company_id": company_id, "name": "Ada", "title": "Operations",
                   "adapter": "claude_code", "adapter_config": {}}),
        )
        .await;
    let agent_id = agent["agent"]["id"].as_str().unwrap().to_owned();
    (company_id, agent_id)
}

fn every_day(company_id: &str, agent_id: &str) -> Value {
    json!({
        "company_id": company_id,
        "title": "Morning check",
        "instructions": "Read the inbox and say what needs me.",
        "agent_id": agent_id,
        // A day from now, so no scheduler pass of this test makes one by itself.
        "schedule": {"kind": "every_hours", "hours": 24},
        "time_zone": "Asia/Kuala_Lumpur",
    })
}

#[tokio::test]
async fn the_api_level_has_routines() {
    const { assert!(API_LEVEL >= 16) };
    for method in [
        "routines.list",
        "routines.create",
        "routines.update",
        "routines.pause",
        "routines.resume",
        "routines.delete",
        "routines.run_now",
    ] {
        assert!(METHODS.contains(&method), "{method}");
    }
}

#[tokio::test]
async fn routines_are_made_changed_paused_resumed_and_deleted() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let (company_id, agent_id) = setup(&mut client).await;

    let refused = client
        .call(
            "routines.create",
            json!({"company_id": company_id, "title": "Check", "agent_id": agent_id,
                   "schedule": {"kind": "daily", "at": "09:00"}, "time_zone": "Mars/Olympus"}),
        )
        .await
        .unwrap_err()
        .message;
    assert!(refused.contains("Mars/Olympus"), "{refused}");
    let refused = client
        .call(
            "routines.create",
            json!({"company_id": company_id, "title": "Check", "agent_id": agent_id,
                   "schedule": {"kind": "every_hours", "hours": 25}, "time_zone": "UTC"}),
        )
        .await
        .unwrap_err()
        .message;
    assert!(refused.contains("1 to 24 hours"), "{refused}");

    let created = client
        .ok("routines.create", every_day(&company_id, &agent_id))
        .await;
    let routine = &created["routine"];
    let routine_id = routine["id"].as_str().unwrap().to_owned();
    assert_eq!(routine["time_zone"], "Asia/Kuala_Lumpur");
    assert_eq!(routine["paused"], false);
    assert!(routine["next_due_at"].as_i64().is_some());
    let event = client.event_named("routine.updated").await;
    assert_eq!(event["data"]["routine"]["id"], routine_id.as_str());

    let listed = client
        .ok(
            "routines.list",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await;
    assert_eq!(listed["routines"].as_array().unwrap().len(), 1);

    let changed = client
        .ok(
            "routines.update",
            json!({"company_id": company_id, "routine_id": routine_id, "title": "Inbox",
                   "schedule": {"kind": "weekdays", "days": ["mon", "fri"], "at": "09:30"}}),
        )
        .await;
    assert_eq!(changed["routine"]["title"], "Inbox");
    assert_eq!(
        changed["routine"]["schedule"],
        json!({"kind": "weekdays", "days": ["mon", "fri"], "at": "09:30"})
    );

    let params = json!({"company_id": company_id, "routine_id": routine_id});
    let paused = client.ok("routines.pause", params.clone()).await;
    assert_eq!(paused["routine"]["paused"], true);
    assert!(paused["routine"].get("next_due_at").is_none());
    let resumed = client.ok("routines.resume", params.clone()).await;
    assert_eq!(resumed["routine"]["paused"], false);
    assert!(resumed["routine"]["next_due_at"].as_i64().is_some());

    client.ok("routines.delete", params.clone()).await;
    let gone = client.event_named("routine.deleted").await;
    assert_eq!(gone["data"]["routine_id"], routine_id.as_str());
    let listed = client
        .ok("routines.list", json!({"company_id": company_id}))
        .await;
    assert!(listed["routines"].as_array().unwrap().is_empty());
    let missing = client.call("routines.pause", params).await.unwrap_err();
    assert_eq!(missing.code, zerohead_core::ErrorCode::NotFound);
    server.stop().await;
}

#[tokio::test]
async fn run_now_makes_one_task_whose_wakeup_starts_one_run() {
    let mut specs = None;
    let server =
        TestServer::start_with(|config| specs = Some(HoldingAdapter::install(config))).await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    let (company_id, agent_id) = setup(&mut client).await;
    let created = client
        .ok("routines.create", every_day(&company_id, &agent_id))
        .await;
    let routine_id = created["routine"]["id"].as_str().unwrap().to_owned();
    let params = json!({"company_id": company_id, "routine_id": routine_id});

    let ran = client.ok("routines.run_now", params.clone()).await;
    let task = &ran["task"];
    assert!(
        task["title"]
            .as_str()
            .unwrap()
            .starts_with("Morning check — "),
        "{task}"
    );
    assert_eq!(task["description"], "Read the inbox and say what needs me.");
    assert_eq!(task["assignee_agent_id"], agent_id.as_str());
    assert_eq!(ran["routine"]["open_task_id"], task["id"]);
    let spec = next_run(&mut specs).await;
    assert!(spec.prompt.contains("Read the inbox"), "{}", spec.prompt);

    // A second press while that task is open makes nothing.
    let again = client.call("routines.run_now", params).await.unwrap_err();
    assert_eq!(again.code, zerohead_core::ErrorCode::Conflict);
    assert_eq!(again.message, "The last one is still open.");

    let made = client
        .ok(
            "tasks.list",
            json!({"company_id": company_id, "routine_id": routine_id}),
        )
        .await;
    assert_eq!(made["tasks"].as_array().unwrap().len(), 1);
    let all = client
        .ok("tasks.list", json!({"company_id": company_id}))
        .await;
    assert_eq!(all["tasks"].as_array().unwrap().len(), 1);
    let runs = client
        .ok("runs.list", json!({"company_id": company_id}))
        .await;
    assert_eq!(runs["runs"].as_array().unwrap().len(), 1);
    server.stop().await;
}

#[tokio::test]
async fn archiving_the_agent_pauses_its_routine_and_says_so() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let (company_id, agent_id) = setup(&mut client).await;
    let created = client
        .ok("routines.create", every_day(&company_id, &agent_id))
        .await;
    let routine_id = created["routine"]["id"].as_str().unwrap().to_owned();
    client
        .ok(
            "agents.archive",
            json!({"company_id": company_id, "agent_id": agent_id}),
        )
        .await;
    loop {
        let event = client.event_named("routine.updated").await;
        let routine = &event["data"]["routine"];
        if routine["id"] == routine_id.as_str() && routine["paused"] == true {
            assert_eq!(routine["last_note"], "Paused: Ada was archived.");
            break;
        }
    }
    let refused = client
        .call(
            "routines.resume",
            json!({"company_id": company_id, "routine_id": routine_id}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, zerohead_core::ErrorCode::Conflict);
    assert_eq!(refused.message, "Ada is archived. Restore it first.");
    // A new routine for it is refused the same way.
    let refused = client
        .call("routines.create", every_day(&company_id, &agent_id))
        .await
        .unwrap_err()
        .message;
    assert!(refused.contains("archived"), "{refused}");
    server.stop().await;
}
