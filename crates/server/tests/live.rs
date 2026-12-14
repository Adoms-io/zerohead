//! Live notifications (`plan/27`): one push per burst, nothing when quiet, nothing woken.

mod common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{Client, HoldingAdapter, TestServer, next_run};
use ct_codecs::{Base64UrlSafeNoPadding, Decoder, Encoder};
use p256::elliptic_curve::sec1::ToSec1Point;
use serde_json::{Value, json};
use zerohead_core::{CompanyId, Event, RunEvent, RunId, RunLogEntry, now_ms};
use zerohead_server::{PushMessage, PushTransport};

const PATIENCE: Duration = Duration::from_secs(15);

struct Recorder {
    sent: Mutex<Vec<PushMessage>>,
}

impl Recorder {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::default(),
        })
    }

    fn count(&self) -> usize {
        self.sent.lock().unwrap().len()
    }
}

impl PushTransport for Recorder {
    fn send(&self, message: &PushMessage) -> Result<u16, String> {
        self.sent.lock().unwrap().push(message.clone());
        Ok(201)
    }
}

fn subscription_keys() -> (String, String) {
    let scalar =
        Base64UrlSafeNoPadding::decode_to_vec("IQ9Ur0ykXoHS9gzfYX0aBjy9lvdrjx_PFUXmie9YRcY", None)
            .unwrap();
    let secret = p256::SecretKey::from_slice(&scalar).unwrap();
    let public = secret.public_key().to_sec1_point(false);
    (
        Base64UrlSafeNoPadding::encode_to_string(public.as_bytes()).unwrap(),
        Base64UrlSafeNoPadding::encode_to_string(b"0123456789abcdef").unwrap(),
    )
}

fn subscription(endpoint: &str, live: Option<bool>) -> Value {
    let (p256dh, auth) = subscription_keys();
    let mut body = json!({
        "subscription": {"endpoint": endpoint, "keys": {"p256dh": p256dh, "auth": auth}}
    });
    if let Some(live) = live {
        body["live"] = json!(live);
    }
    body
}

async fn subscribe(client: &mut Client, live: Option<bool>) {
    let result = client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/live", live),
        )
        .await;
    assert_eq!(result["live"], json!(live.unwrap_or(false)));
}

fn pending(server: &TestServer, company: &str) -> usize {
    server
        .server
        .store()
        .company(&CompanyId::from(company))
        .unwrap()
        .pending_wakeups()
        .unwrap()
        .len()
}

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_quiet_company_sends_nothing_and_wakes_nothing() {
    let recorder = Recorder::new();
    let push = recorder.clone();
    let server = TestServer::start_with(move |config| config.push = Some(push)).await;
    let mut client = server.client().await;
    subscribe(&mut client, Some(true)).await;
    let set = client.ok("push.set_live", json!({"live": false})).await;
    assert_eq!(set["live"], false);
    let set = client.ok("push.set_live", json!({"live": true})).await;
    assert_eq!(set["live"], true);
    assert!(
        server
            .server
            .store()
            .list_push_subscriptions()
            .unwrap()
            .iter()
            .any(|row| row.live)
    );

    let company = client
        .ok("companies.create", json!({"name": "Quiet"}))
        .await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok(
            "agents.create",
            json!({"company_id": company, "name": "Ada", "title": "Writer", "adapter": "claude_code", "paused": true}),
        )
        .await;
    client
        .ok(
            "tasks.create",
            json!({"company_id": company, "title": "A note"}),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(recorder.count(), 0, "a quiet company sends no push");
    assert_eq!(pending(&server, &company), 0, "nothing was woken");
    server.stop().await;
}

#[tokio::test]
async fn a_burst_of_steps_is_one_push_and_wakes_nothing() {
    let recorder = Recorder::new();
    let push = recorder.clone();
    let mut specs = None;
    let server = TestServer::start_with(|config| {
        config.push = Some(push);
        specs = Some(HoldingAdapter::install(config));
    })
    .await;
    let mut specs = specs.unwrap();
    let mut client = server.client().await;
    subscribe(&mut client, Some(true)).await;

    let company = client.ok("companies.create", json!({"name": "Busy"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ada = client
        .ok(
            "agents.create",
            json!({"company_id": company, "name": "Ada", "title": "Writer", "adapter": "claude_code"}),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company, "title": "Edit the page", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok(
            "agents.run_now",
            json!({"company_id": company, "agent_id": ada, "task_id": task}),
        )
        .await;
    let _spec = next_run(&mut specs).await;
    let company_id = company.clone();
    wait_until("the run is going", || {
        // The scheduler has claimed the wakeup once the run exists.
        pending(&server, &company_id) == 0
    })
    .await;

    let run_id = client.ok("runs.list", json!({"company_id": company})).await["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|run| run["status"] == "running")
        .expect("a run is going")["id"]
        .as_str()
        .unwrap()
        .to_owned();

    wait_until("the first live push", || recorder.count() >= 1).await;
    let before = recorder.count();
    let wakeups = pending(&server, &company);
    for seq in 1..=20 {
        server.server.engine().publish(
            &CompanyId::from(company.as_str()),
            Event::RunEvent {
                run_id: RunId::from(run_id.as_str()),
                entry: RunLogEntry {
                    seq,
                    at: now_ms(),
                    event: RunEvent::ToolCall {
                        name: "Edit".into(),
                        summary: format!("file{seq}.md"),
                    },
                },
            },
        );
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        recorder.count(),
        before,
        "a burst of steps inside the window does not send again (was {before})"
    );
    assert!(before < 5, "the run did not push once per step ({before})");
    assert_eq!(
        pending(&server, &company),
        wakeups,
        "the live notification woke nothing"
    );
    server.stop().await;
}

#[tokio::test]
async fn a_blocked_question_alerts_once_and_wakes_nothing() {
    let recorder = Recorder::new();
    let push = recorder.clone();
    let server = TestServer::start_with(move |config| config.push = Some(push)).await;
    let mut client = server.client().await;
    // Alerts go out whether or not live status is on.
    subscribe(&mut client, Some(false)).await;

    let company = client.ok("companies.create", json!({"name": "Asks"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ada = client
        .ok(
            "agents.create",
            json!({
                "company_id": company,
                "name": "Ada",
                "title": "Writer",
                "adapter": "claude_code",
                "paused": true
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company, "title": "The refund page", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Let the listener see the task before it is blocked, so the block is the new cause.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let wakeups = pending(&server, &company);
    let db = server
        .server
        .store()
        .company(&CompanyId::from(company.as_str()))
        .unwrap();
    let agent_actor = zerohead_core::Actor::Agent(zerohead_core::AgentId::from(ada.as_str()));
    let task_id = zerohead_core::TaskId::from(task.as_str());
    db.add_comment(&task_id, &agent_actor, "Should we refund annual plans?")
        .unwrap();
    let (_, updated) = db
        .update_task_with_side_effects(
            &task_id,
            zerohead_store::TaskPatch {
                status: Some(zerohead_core::TaskStatus::Blocked),
                ..Default::default()
            },
            &agent_actor,
        )
        .unwrap();
    server.server.engine().publish(
        &CompanyId::from(company.as_str()),
        Event::TaskUpdated { task: updated },
    );
    wait_until("the question alert", || recorder.count() >= 1).await;
    let after_question = recorder.count();
    client
        .ok(
            "tasks.update",
            json!({"company_id": company, "task_id": task, "title": "The refund page, still"}),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        recorder.count(),
        after_question,
        "the same question does not alert again"
    );
    assert_eq!(
        pending(&server, &company),
        wakeups,
        "the alert woke nothing"
    );
    server.stop().await;
}

#[tokio::test]
async fn non_question_or_delegated_blocked_tasks_do_not_send_question_alerts() {
    let recorder = Recorder::new();
    let push = recorder.clone();
    let server = TestServer::start_with(move |config| config.push = Some(push)).await;
    let mut client = server.client().await;
    subscribe(&mut client, Some(false)).await;

    let company = client.ok("companies.create", json!({"name": "Calm"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ada = client
        .ok(
            "agents.create",
            json!({
                "company_id": company,
                "name": "Ada",
                "title": "Lead",
                "adapter": "claude_code",
                "paused": true
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let db = server
        .server
        .store()
        .company(&CompanyId::from(company.as_str()))
        .unwrap();
    let agent_actor = zerohead_core::Actor::Agent(zerohead_core::AgentId::from(ada.as_str()));

    // 1. Standalone non-question blocker emits an ActionNeeded Inbox item and pushes once
    //    (never as a Question).
    let t_status = client
        .ok(
            "tasks.create",
            json!({"company_id": company, "title": "Webhook deploy", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let t_status_id = zerohead_core::TaskId::from(t_status.as_str());
    db.add_comment(
        &t_status_id,
        &agent_actor,
        "Waiting on upstream DNS propagation.",
    )
    .unwrap();
    let (_, blocked_status) = db
        .update_task_with_side_effects(
            &t_status_id,
            zerohead_store::TaskPatch {
                status: Some(zerohead_core::TaskStatus::Blocked),
                ..Default::default()
            },
            &agent_actor,
        )
        .unwrap();
    server.server.engine().publish(
        &CompanyId::from(company.as_str()),
        Event::TaskUpdated {
            task: blocked_status,
        },
    );
    wait_until("standalone action_needed push", || recorder.count() == 1).await;
    let status_items = db.list_inbox_items(false, now_ms()).unwrap().items;
    assert_eq!(status_items.len(), 1);
    assert_eq!(
        status_items[0].kind,
        zerohead_core::InboxItemKind::ActionNeeded,
        "standalone blocked task without `?` must emit ActionNeeded, never Question"
    );

    // 2. Delegated parent blocked while child task is open sends NO push and NO Inbox item.
    let t_parent = client
        .ok(
            "tasks.create",
            json!({"company_id": company, "title": "Ship release", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _child = client
        .ok(
            "tasks.create",
            json!({
                "company_id": company,
                "title": "Run checks",
                "parent_task_id": t_parent,
                "assignee_agent_id": ada
            }),
        )
        .await;
    let t_parent_id = zerohead_core::TaskId::from(t_parent.as_str());
    db.add_comment(&t_parent_id, &agent_actor, "Waiting on child task?")
        .unwrap();
    let (_, blocked_parent) = db
        .update_task_with_side_effects(
            &t_parent_id,
            zerohead_store::TaskPatch {
                status: Some(zerohead_core::TaskStatus::Blocked),
                ..Default::default()
            },
            &agent_actor,
        )
        .unwrap();
    server.server.engine().publish(
        &CompanyId::from(company.as_str()),
        Event::TaskUpdated {
            task: blocked_parent,
        },
    );

    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        recorder.count(),
        1,
        "delegated blocked parent must never push (only the standalone ActionNeeded task pushed)"
    );
    let all_items = db.list_inbox_items(false, now_ms()).unwrap().items;
    assert!(
        all_items
            .iter()
            .all(|i| i.task_id.as_ref() != Some(&t_parent_id)),
        "delegated blocked parent must emit neither Question nor ActionNeeded"
    );
    server.stop().await;
}
