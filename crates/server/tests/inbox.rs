//! Plan 29: the owner's Inbox, `flag_for_owner`, `report_up`, and routine notifications.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use common::{Client, TestServer, post};
use ct_codecs::{Base64UrlSafeNoPadding, Decoder, Encoder};
use p256::elliptic_curve::sec1::ToSec1Point;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use zerohead_core::{AdapterKind, CompanyId, RunEvent, RunOutcome};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_server::{Config, PushMessage, PushTransport};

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

    fn messages(&self) -> Vec<PushMessage> {
        self.sent.lock().unwrap().clone()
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

type FinishPayload = (RunOutcome, Option<String>, Option<String>);

struct ControlledAdapter {
    started: mpsc::UnboundedSender<RunSpec>,
    finishers: Mutex<HashMap<String, oneshot::Sender<FinishPayload>>>,
}

impl ControlledAdapter {
    fn install(config: &mut Config) -> (Arc<Self>, mpsc::UnboundedReceiver<RunSpec>) {
        let (started, specs) = mpsc::unbounded_channel();
        let adapter = Arc::new(Self {
            started,
            finishers: Mutex::default(),
        });
        let cloned = adapter.clone();
        config.engine.adapters = Arc::new(move |_| Ok(cloned.clone() as Arc<dyn AgentAdapter>));
        (adapter, specs)
    }

    fn finish(
        &self,
        run_id: &str,
        outcome: RunOutcome,
        result_text: Option<&str>,
        error: Option<&str>,
    ) {
        if let Some(tx) = self.finishers.lock().unwrap().remove(run_id) {
            let _ = tx.send((
                outcome,
                result_text.map(str::to_owned),
                error.map(str::to_owned),
            ));
        }
    }
}

#[async_trait]
impl AgentAdapter for ControlledAdapter {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let run_id = spec.run_id.clone();
        let (done_tx, done_rx) = oneshot::channel();
        self.finishers.lock().unwrap().insert(run_id, done_tx);
        let _ = self.started.send(spec);
        let (sender, events) = mpsc::channel(4);
        let cancel = CancelHandle::new();
        let cancelled = cancel.clone();
        tokio::spawn(async move {
            let _ = sender.send(RunEvent::Started { pid: 1 }).await;
            tokio::select! {
                _ = cancelled.cancelled() => {
                    let _ = sender.send(RunEvent::Finished {
                        outcome: RunOutcome::Cancelled,
                        exit_code: None,
                        result_text: None,
                        error: Some("cancelled".into()),
                    }).await;
                }
                res = done_rx => {
                    let (outcome, result_text, error) = res.unwrap_or((RunOutcome::Succeeded, None, None));
                    let _ = sender.send(RunEvent::Finished {
                        outcome,
                        exit_code: Some(if outcome == RunOutcome::Succeeded { 0 } else { 1 }),
                        result_text,
                        error,
                    }).await;
                }
            }
        });
        Ok(RunHandle { events, cancel })
    }
}

async fn next_spec(specs: &mut mpsc::UnboundedReceiver<RunSpec>) -> RunSpec {
    tokio::time::timeout(PATIENCE, specs.recv())
        .await
        .expect("no run started")
        .expect("adapter closed")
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

async fn subscribe(client: &mut Client, live: bool) {
    let (p256dh, auth) = subscription_keys();
    client
        .ok(
            "push.subscribe",
            json!({
                "subscription": {
                    "endpoint": "https://push.example.com/inbox",
                    "keys": {"p256dh": p256dh, "auth": auth}
                },
                "live": live
            }),
        )
        .await;
}

async fn tool(url: &str, token: &str, name: &str, arguments: Value) -> Result<String, String> {
    let (status, body) = post(
        url,
        Some(token),
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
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

async fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn flag_for_owner_limits_replacing_answering_and_read_states() {
    let recorder = Recorder::new();
    let push = recorder.clone();
    let mut handle = None;
    let server = TestServer::start_with(|config| {
        config.push = Some(push);
        handle = Some(ControlledAdapter::install(config));
    })
    .await;
    let (adapter, mut specs) = handle.unwrap();
    let mut client = server.client().await;
    subscribe(&mut client, false).await;

    let c = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": c}))
        .await;

    let ada = client
        .ok(
            "agents.create",
            json!({"company_id": c, "name": "Ada", "title": "Engineer", "adapter": "claude_code"}),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let t1 = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Ship pricing", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let held = next_spec(&mut specs).await;
    let url = server.url("/mcp");
    let token = held.mcp.as_ref().unwrap().token.clone();

    // 1. A decision with invalid options is refused.
    let err = tool(
        &url,
        &token,
        "flag_for_owner",
        json!({"kind": "decision", "title": "Pick one", "options": ["Only one"]}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("2 to 4 options"), "{err}");

    // 2. A valid decision with wait: true creates an Inbox item and blocks the task.
    let ok = tool(
        &url,
        &token,
        "flag_for_owner",
        json!({
            "kind": "decision",
            "title": "Pricing tier",
            "body": "Which starting price?",
            "options": ["$29", "$49"],
            "wait": true
        }),
    )
    .await
    .unwrap();
    assert!(ok.contains("blocked"), "{ok}");

    let task_after = client
        .ok("tasks.get", json!({"company_id": c, "task_id": t1}))
        .await["task"]
        .clone();
    assert_eq!(task_after["status"], "blocked");

    let list = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(list["unread_count"], 1);
    assert_eq!(list["needs_count"], 1);
    let item_id = list["items"][0]["id"].as_str().unwrap().to_owned();

    // 3. Replacing on the same task updates in place rather than adding a second.
    let replaced = tool(
        &url,
        &token,
        "flag_for_owner",
        json!({
            "kind": "decision",
            "title": "Pricing tier v2",
            "body": "Updated options",
            "options": ["$29", "$49", "$99"],
            "wait": true
        }),
    )
    .await
    .unwrap();
    assert!(replaced.contains("Replaced"), "{replaced}");

    let list = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert_eq!(list["items"][0]["id"], item_id);
    assert_eq!(list["items"][0]["title"], "Pricing tier v2");

    // 4. Mark read on a Needs-you item marks read_at, NOT done_at (stays open in Needs you).
    client
        .ok(
            "inbox.mark_read",
            json!({"company_id": c, "item_id": item_id}),
        )
        .await;
    let list = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(list["unread_count"], 0);
    assert_eq!(list["needs_count"], 1);
    assert!(list["items"][0]["read_at"].is_i64());
    assert!(list["items"][0]["done_at"].is_null());

    // 5. Answering the decision writes "You chose: $49", unblocks the task, and closes the item.
    let answered = client
        .ok(
            "inbox.answer",
            json!({"company_id": c, "item_id": item_id, "choice": "$49"}),
        )
        .await;
    assert!(answered["item"]["done_at"].is_i64());
    assert_eq!(answered["comment"]["body"], "You chose: $49");
    assert_eq!(answered["task"]["status"], "todo");

    // Wait for decision push to settle before measuring note pushes.
    wait_until("decision push", || recorder.count() >= 1).await;
    let before_notes_pushes = recorder.count();

    // 6. Cap of 5 unread items per agent: create 5 notes on different tasks, 6th refused.
    for i in 0..5 {
        let tid = client
            .ok(
                "tasks.create",
                json!({"company_id": c, "title": format!("Extra {i}"), "assignee_agent_id": ada}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        tool(
            &url,
            &token,
            "flag_for_owner",
            json!({"kind": "note", "title": format!("Note {i}"), "task_id": tid}),
        )
        .await
        .unwrap();
    }
    let sixth_tid = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Sixth", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let capped = tool(
        &url,
        &token,
        "flag_for_owner",
        json!({"kind": "note", "title": "Too many", "task_id": sixth_tid}),
    )
    .await
    .unwrap_err();
    assert!(
        capped.contains("The owner has 5 unread items from you"),
        "{capped}"
    );

    // Notes never send a push!
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        recorder.count(),
        before_notes_pushes,
        "notes must never push"
    );

    // Mark all read closes all 5 notes at once.
    let marked = client
        .ok("inbox.mark_all_read", json!({"company_id": c}))
        .await;
    assert_eq!(marked["marked"], 5);
    let list = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(list["unread_count"], 0);
    assert_eq!(list["needs_count"], 0);

    adapter.finish(&held.run_id, RunOutcome::Succeeded, Some("Done"), None);
    server.stop().await;
}

#[tokio::test]
async fn report_up_reaches_manager_propagates_wait_reply_and_routes_top_agents_to_owner() {
    let mut handle = None;
    let server = TestServer::start_with(|config| {
        handle = Some(ControlledAdapter::install(config));
    })
    .await;
    let (adapter, mut specs) = handle.unwrap();
    let mut client = server.client().await;

    let c = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let boss = client
        .ok(
            "agents.create",
            json!({"company_id": c, "name": "Boss", "title": "Manager", "adapter": "claude_code"}),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let emp = client
        .ok(
            "agents.create",
            json!({
                "company_id": c,
                "name": "Emp",
                "title": "Engineer",
                "adapter": "claude_code",
                "reports_to": boss
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let emp_task = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Build API", "assignee_agent_id": emp}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let emp_run = next_spec(&mut specs).await;
    let emp_url = server.url("/mcp");
    let emp_token = emp_run.mcp.as_ref().unwrap().token.clone();

    // 1. Employee calls report_up with wait: true -> makes one task for Boss, blocks Emp's task,
    //    adds NOTHING to the owner's Inbox!
    let answer = tool(
        &emp_url,
        &emp_token,
        "report_up",
        json!({
            "kind": "question",
            "title": "Need API schema decision",
            "body": "REST or GraphQL?",
            "wait": true
        }),
    )
    .await
    .unwrap();
    assert!(answer.contains("Reported to Boss"), "{answer}");

    let inbox = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(inbox["items"].as_array().unwrap().len(), 0);

    let emp_task_now = client
        .ok("tasks.get", json!({"company_id": c, "task_id": emp_task}))
        .await["task"]
        .clone();
    assert_eq!(emp_task_now["status"], "blocked");

    // Boss gets woken on the report task!
    let boss_run = next_spec(&mut specs).await;
    let boss_url = server.url("/mcp");
    let boss_token = boss_run.mcp.as_ref().unwrap().token.clone();
    let boss_task_id = boss_run.task_id.as_ref().unwrap().as_str().to_owned();

    // Finish Emp's first run so Emp can wake on Boss's answer.
    adapter.finish(
        &emp_run.run_id,
        RunOutcome::Succeeded,
        Some("Waiting"),
        None,
    );

    // 2. Boss comments on the report task -> copied to Emp's task, unblocks it, wakes Emp once!
    tool(
        &boss_url,
        &boss_token,
        "task_comment",
        json!({"task_id": boss_task_id, "body": "Use REST."}),
    )
    .await
    .unwrap();

    let emp_task_unblocked = client
        .ok("tasks.get", json!({"company_id": c, "task_id": emp_task}))
        .await["task"]
        .clone();
    assert_eq!(emp_task_unblocked["status"], "todo");
    let comments = client
        .ok(
            "tasks.comments",
            json!({"company_id": c, "task_id": emp_task}),
        )
        .await["comments"]
        .as_array()
        .unwrap()
        .clone();
    assert!(
        comments.iter().any(|c| c["body"] == "Use REST."),
        "{comments:?}"
    );

    // Emp wakes once from Boss's reply.
    let emp_run_2 = next_spec(&mut specs).await;
    assert_eq!(emp_run_2.task_id.as_ref().unwrap().as_str(), emp_task);

    // 3. Boss (reports to You) calls report_up -> goes to the owner's Inbox!
    tool(
        &boss_url,
        &boss_token,
        "report_up",
        json!({"kind": "review", "title": "Check launch post", "body": "Ready for review"}),
    )
    .await
    .unwrap();
    let inbox = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(inbox["unread_count"], 1);
    assert_eq!(inbox["items"][0]["title"], "Check launch post");

    // 4. Cap of 5 open reports from Emp to Boss, plus replacement on the same task.
    let emp_url2 = server.url("/mcp");
    let emp_token2 = emp_run_2.mcp.as_ref().unwrap().token.clone();
    let mut created_tids = Vec::new();
    for i in 0..5 {
        let tid = client
            .ok(
                "tasks.create",
                json!({"company_id": c, "title": format!("Work {i}"), "assignee_agent_id": emp}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        tool(
            &emp_url2,
            &emp_token2,
            "report_up",
            json!({"kind": "note", "title": format!("Report {i}"), "task_id": tid}),
        )
        .await
        .unwrap();
        created_tids.push(tid);
    }
    // Replacing report on created_tids[0] succeeds even at cap!
    let rep = tool(
        &emp_url2,
        &emp_token2,
        "report_up",
        json!({"kind": "note", "title": "Report 0 updated", "task_id": created_tids[0]}),
    )
    .await
    .unwrap();
    assert!(rep.contains("Replaced"), "{rep}");

    // A 6th distinct task report is refused.
    let sixth = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Work 6", "assignee_agent_id": emp}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let err = tool(
        &emp_url2,
        &emp_token2,
        "report_up",
        json!({"kind": "note", "title": "Report 6", "task_id": sixth}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("Boss has 5 open reports from you"), "{err}");

    adapter.finish(&emp_run_2.run_id, RunOutcome::Succeeded, Some("Done"), None);
    adapter.finish(&boss_run.run_id, RunOutcome::Succeeded, Some("Done"), None);
    server.stop().await;
}

#[tokio::test]
async fn routine_notify_modes_and_failed_run_seen_sync() {
    let recorder = Recorder::new();
    let push = recorder.clone();
    let mut handle = None;
    let server = TestServer::start_with(|config| {
        config.push = Some(push);
        handle = Some(ControlledAdapter::install(config));
    })
    .await;
    let (adapter, mut specs) = handle.unwrap();
    let mut client = server.client().await;
    subscribe(&mut client, false).await;

    let c = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ada = client
        .ok(
            "agents.create",
            json!({"company_id": c, "name": "Ada", "title": "Analyst", "adapter": "claude_code"}),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // Default notify is each_time.
    let routine = client
        .ok(
            "routines.create",
            json!({
                "company_id": c,
                "title": "Daily briefing",
                "instructions": "Summarize signups.",
                "agent_id": ada,
                "schedule": {"kind": "daily", "at": "09:00"},
                "time_zone": "UTC"
            }),
        )
        .await["routine"]
        .clone();
    assert_eq!(routine["notify"], "each_time");
    let rid = routine["id"].as_str().unwrap().to_owned();

    // Run now -> agent succeeds -> auto-done -> Inbox item + one push!
    let run_now_res = client
        .ok(
            "routines.run_now",
            json!({"company_id": c, "routine_id": rid}),
        )
        .await;
    let routine_task_id = run_now_res["task"]["id"].as_str().unwrap().to_owned();

    let held = next_spec(&mut specs).await;
    adapter.finish(
        &held.run_id,
        RunOutcome::Succeeded,
        Some("3 new signups, 1 refund"),
        None,
    );

    wait_until("routine result push", || recorder.count() >= 1).await;
    let msgs = recorder.messages();
    assert_eq!(msgs.len(), 1);

    let inbox = client.ok("inbox.list", json!({"company_id": c})).await;
    assert!(
        inbox["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "routine_result" && i["task_id"] == routine_task_id),
        "{inbox:?}"
    );

    // Switch routine to only_when_needed: persists properly.
    let updated = client
        .ok(
            "routines.update",
            json!({"company_id": c, "routine_id": rid, "notify": "only_when_needed"}),
        )
        .await["routine"]
        .clone();
    assert_eq!(updated["notify"], "only_when_needed");

    // Failed run sync: failing a run creates a failed_run Inbox item; marking the Inbox item read
    // also sets seen_at on the run.
    let fail_task = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Will fail", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let held_fail = next_spec(&mut specs).await;
    let failed_run_id = held_fail.run_id.as_str().to_owned();
    adapter.finish(&held_fail.run_id, RunOutcome::Failed, None, Some("boom"));

    wait_until("failed_run inbox item", || {
        let db = server
            .server
            .store()
            .company(&CompanyId::from(c.as_str()))
            .unwrap();
        let list = db.list_inbox_items(false, zerohead_core::now_ms()).unwrap();
        list.items
            .iter()
            .any(|i| i.run_id.as_ref().map(|r| r.as_str()) == Some(failed_run_id.as_str()))
    })
    .await;

    let _ = client
        .ok(
            "inbox.mark_read",
            json!({"company_id": c, "task_id": fail_task}),
        )
        .await;
    let run_after = client
        .ok(
            "runs.get",
            json!({"company_id": c, "run_id": failed_run_id}),
        )
        .await["run"]
        .clone();
    assert!(
        run_after["seen_at"].is_i64(),
        "marking failed_run Inbox item read must set runs.seen_at"
    );

    server.stop().await;
}

#[tokio::test]
async fn action_needed_flag_report_up_and_standalone_blocked_tasks_push_and_unblock() {
    let recorder = Recorder::new();
    let push = recorder.clone();
    let mut handle = None;
    let server = TestServer::start_with(|config| {
        config.push = Some(push);
        handle = Some(ControlledAdapter::install(config));
    })
    .await;
    let (adapter, mut specs) = handle.unwrap();
    let mut client = server.client().await;
    subscribe(&mut client, false).await;

    let c = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": c}))
        .await;

    let boss = client
        .ok(
            "agents.create",
            json!({"company_id": c, "name": "Boss", "title": "Lead", "adapter": "claude_code"}),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let emp = client
        .ok(
            "agents.create",
            json!({
                "company_id": c,
                "name": "Emp",
                "title": "Engineer",
                "adapter": "claude_code",
                "reports_to": boss
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. flag_for_owner(kind: "action_needed", wait: true) rejects options, blocks task, pushes,
    //    stays open after mark_read, and unblocks/wakes on inbox.answer.
    let t1 = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Run local e2e", "assignee_agent_id": boss}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let boss_run = next_spec(&mut specs).await;
    let url = server.url("/mcp");
    let boss_token = boss_run.mcp.as_ref().unwrap().token.clone();

    let err = tool(
        &url,
        &boss_token,
        "flag_for_owner",
        json!({
            "kind": "action_needed",
            "title": "Start Postgres",
            "options": ["Now", "Later"],
            "wait": true
        }),
    )
    .await
    .unwrap_err();
    assert!(err.contains("options is only for a decision"), "{err}");

    let ok = tool(
        &url,
        &boss_token,
        "flag_for_owner",
        json!({
            "kind": "action_needed",
            "title": "Start local Postgres",
            "body": "Docker Postgres is stopped on port 5432.",
            "wait": true
        }),
    )
    .await
    .unwrap();
    assert!(ok.contains("blocked"), "{ok}");

    let task_after = client
        .ok("tasks.get", json!({"company_id": c, "task_id": t1}))
        .await["task"]
        .clone();
    assert_eq!(task_after["status"], "blocked");

    let list = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(list["unread_count"], 1);
    assert_eq!(list["needs_count"], 1);
    assert_eq!(list["items"][0]["kind"], "action_needed");
    let item_id = list["items"][0]["id"].as_str().unwrap().to_owned();

    wait_until("action_needed flag push", || recorder.count() >= 1).await;

    // Marking read leaves ActionNeeded open under Needs you.
    client
        .ok(
            "inbox.mark_read",
            json!({"company_id": c, "item_id": item_id}),
        )
        .await;
    let list = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(list["unread_count"], 0);
    assert_eq!(list["needs_count"], 1);
    assert!(list["items"][0]["done_at"].is_null());

    // Finish boss_run before answering so boss wakes on the owner's reply.
    adapter.finish(
        &boss_run.run_id,
        RunOutcome::Succeeded,
        Some("Waiting on Postgres."),
        None,
    );

    let answered = client
        .ok(
            "inbox.answer",
            json!({"company_id": c, "item_id": item_id, "body": "Started Postgres."}),
        )
        .await;
    assert!(answered["item"]["done_at"].is_i64());
    assert_eq!(answered["comment"]["body"], "Started Postgres.");
    assert_eq!(answered["task"]["status"], "todo");

    let boss_run_2 = next_spec(&mut specs).await;
    assert_eq!(boss_run_2.task_id.as_ref().unwrap().as_str(), t1);
    adapter.finish(
        &boss_run_2.run_id,
        RunOutcome::Succeeded,
        Some("Done"),
        None,
    );

    // 2. report_up(kind: "action_needed", wait: true) from Emp to Boss blocks Emp's task,
    //    creates a manager task without cluttering owner Inbox, and unblocks/wakes Emp on reply.
    let emp_task = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Configure cache", "assignee_agent_id": emp}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let emp_run = next_spec(&mut specs).await;
    let emp_token = emp_run.mcp.as_ref().unwrap().token.clone();

    let rep = tool(
        &url,
        &emp_token,
        "report_up",
        json!({
            "kind": "action_needed",
            "title": "Rotate staging Redis password",
            "body": "Staging Redis credentials expired.",
            "wait": true
        }),
    )
    .await
    .unwrap();
    assert!(rep.contains("Reported to Boss"), "{rep}");

    let emp_blocked = client
        .ok("tasks.get", json!({"company_id": c, "task_id": emp_task}))
        .await["task"]
        .clone();
    assert_eq!(emp_blocked["status"], "blocked");
    let inbox_now = client.ok("inbox.list", json!({"company_id": c})).await;
    assert_eq!(inbox_now["needs_count"], 0);

    let boss_report_run = next_spec(&mut specs).await;
    let boss_report_task = boss_report_run
        .task_id
        .as_ref()
        .unwrap()
        .as_str()
        .to_owned();
    let boss_report_token = boss_report_run.mcp.as_ref().unwrap().token.clone();
    let boss_report_detail = client
        .ok(
            "tasks.get",
            json!({"company_id": c, "task_id": boss_report_task}),
        )
        .await["task"]
        .clone();
    assert!(
        boss_report_detail["description"]
            .as_str()
            .unwrap()
            .starts_with("Action needed from Emp."),
        "{boss_report_detail:?}"
    );

    adapter.finish(
        &emp_run.run_id,
        RunOutcome::Succeeded,
        Some("Waiting on manager."),
        None,
    );

    tool(
        &url,
        &boss_report_token,
        "task_comment",
        json!({"task_id": boss_report_task, "body": "Rotated credentials."}),
    )
    .await
    .unwrap();
    adapter.finish(
        &boss_report_run.run_id,
        RunOutcome::Succeeded,
        Some("Done"),
        None,
    );

    let emp_unblocked = client
        .ok("tasks.get", json!({"company_id": c, "task_id": emp_task}))
        .await["task"]
        .clone();
    assert_eq!(emp_unblocked["status"], "todo");
    let emp_run_2 = next_spec(&mut specs).await;
    assert_eq!(emp_run_2.task_id.as_ref().unwrap().as_str(), emp_task);
    adapter.finish(&emp_run_2.run_id, RunOutcome::Succeeded, Some("Done"), None);

    // 3. Standalone blocked task WITHOUT `?` emits system `action_needed` and pushes.
    let before_sys_push = recorder.count();
    let t_sys = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Start local daemon", "assignee_agent_id": boss}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let sys_run = loop {
        let spec = next_spec(&mut specs).await;
        if spec.task_id.as_deref() == Some(t_sys.as_str()) {
            break spec;
        }
        adapter.finish(&spec.run_id, RunOutcome::Succeeded, Some("Done"), None);
    };
    let sys_token = sys_run.mcp.as_ref().unwrap().token.clone();
    tool(
        &url,
        &sys_token,
        "task_set_status",
        json!({"task_id": t_sys, "status": "blocked"}),
    )
    .await
    .unwrap();
    adapter.finish(
        &sys_run.run_id,
        RunOutcome::Succeeded,
        Some("Please start the local Redis daemon on port 6379."),
        None,
    );

    wait_until("system action_needed push", || {
        recorder.count() > before_sys_push
    })
    .await;
    let inbox_sys = client.ok("inbox.list", json!({"company_id": c})).await;
    let sys_item = inbox_sys["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["task_id"] == t_sys && i["done_at"].is_null())
        .expect("open action_needed item for standalone blocked task");
    assert_eq!(sys_item["kind"], "action_needed");
    assert_eq!(sys_item["source"], "system");

    // 4. Standalone blocked task WITH `?` still emits system `question` and pushes (preserving PR #167).
    let before_q_push = recorder.count();
    let t_q = client
        .ok(
            "tasks.create",
            json!({"company_id": c, "title": "Pick release date", "assignee_agent_id": boss}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let q_run = loop {
        let spec = next_spec(&mut specs).await;
        if spec.task_id.as_deref() == Some(t_q.as_str()) {
            break spec;
        }
        adapter.finish(&spec.run_id, RunOutcome::Succeeded, Some("Done"), None);
    };
    let q_token = q_run.mcp.as_ref().unwrap().token.clone();
    tool(
        &url,
        &q_token,
        "task_set_status",
        json!({"task_id": t_q, "status": "blocked"}),
    )
    .await
    .unwrap();
    adapter.finish(
        &q_run.run_id,
        RunOutcome::Succeeded,
        Some("Should we ship Friday or Monday?"),
        None,
    );

    wait_until("system question push", || recorder.count() > before_q_push).await;
    let inbox_q = client.ok("inbox.list", json!({"company_id": c})).await;
    let q_item = inbox_q["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["task_id"] == t_q && i["done_at"].is_null())
        .expect("open question item for standalone blocked task with `?`");
    assert_eq!(q_item["kind"], "question");
    assert_eq!(q_item["source"], "system");

    server.stop().await;
}
