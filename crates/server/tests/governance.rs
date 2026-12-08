//! Costs, budgets, usage windows, approvals, and web push over the client protocol.

mod common;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use common::{Client, TestServer, fake_agent, next_run, post};
use ct_codecs::{Base64UrlSafeNoPadding, Decoder, Encoder};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use zerohead_core::{AdapterKind, RunEvent, RunOutcome, now_ms};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_server::{Config, PushMessage, PushTransport};

const PATIENCE: Duration = Duration::from_secs(30);

enum Script {
    Play(Vec<RunEvent>),
    Hold,
}

struct Scripts {
    queue: Mutex<VecDeque<Script>>,
    specs: mpsc::UnboundedSender<RunSpec>,
}

struct Recorder {
    sent: Mutex<Vec<PushMessage>>,
    result: Mutex<Result<u16, String>>,
}

impl Recorder {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::default(),
            result: Mutex::new(Ok(201)),
        })
    }

    fn sent(&self) -> Vec<PushMessage> {
        self.sent.lock().unwrap().clone()
    }
}

impl PushTransport for Recorder {
    fn send(&self, message: &PushMessage) -> Result<u16, String> {
        self.sent.lock().unwrap().push(message.clone());
        self.result.lock().unwrap().clone()
    }
}

#[async_trait]
impl AgentAdapter for Scripts {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        let _ = self.specs.send(spec);
        let script = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Script::Play(success(vec![])));
        let (sender, events) = mpsc::channel(32);
        let cancel = CancelHandle::new();
        let cancelled = cancel.clone();
        tokio::spawn(async move {
            match script {
                Script::Play(events_to_send) => {
                    for event in events_to_send {
                        let _ = sender.send(event).await;
                    }
                }
                Script::Hold => {
                    let _ = sender.send(RunEvent::Started { pid: 1_000_000_001 }).await;
                    cancelled.cancelled().await;
                    let _ = sender
                        .send(RunEvent::Finished {
                            outcome: RunOutcome::Cancelled,
                            exit_code: None,
                            result_text: None,
                            error: Some("cancelled".into()),
                        })
                        .await;
                }
            }
        });
        Ok(RunHandle { events, cancel })
    }
}

fn success(extra: Vec<RunEvent>) -> Vec<RunEvent> {
    let mut events = vec![RunEvent::Started { pid: 1_000_000_001 }];
    events.extend(extra);
    events.push(RunEvent::Finished {
        outcome: RunOutcome::Succeeded,
        exit_code: Some(0),
        result_text: Some("done".into()),
        error: None,
    });
    events
}

fn finished(outcome: RunOutcome, error: &str) -> Vec<RunEvent> {
    vec![
        RunEvent::Started { pid: 1_000_000_001 },
        RunEvent::Finished {
            outcome,
            exit_code: Some(1),
            result_text: None,
            error: Some(error.into()),
        },
    ]
}

struct Rig {
    server: TestServer,
    client: Client,
    scripts: Arc<Scripts>,
    specs: mpsc::UnboundedReceiver<RunSpec>,
    recorder: Arc<Recorder>,
    company_id: String,
}

async fn rig() -> Rig {
    let (specs_tx, specs) = mpsc::unbounded_channel();
    let scripts = Arc::new(Scripts {
        queue: Mutex::default(),
        specs: specs_tx,
    });
    let recorder = Recorder::new();
    let scripts_for_server = scripts.clone();
    let push = recorder.clone();
    let server = TestServer::start_with(move |config: &mut Config| {
        config.engine.max_runs = 4;
        config.engine.runs_per_hour = 100;
        config.push = Some(push);
        config.engine.adapters =
            Arc::new(move |_| Ok(scripts_for_server.clone() as Arc<dyn AgentAdapter>));
    })
    .await;
    let mut client = server.client().await;
    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    Rig {
        server,
        client,
        scripts,
        specs,
        recorder,
        company_id,
    }
}

impl Rig {
    fn enqueue(&self, script: Script) {
        self.scripts.queue.lock().unwrap().push_back(script);
    }

    async fn agent(&mut self, name: &str) -> String {
        self.client
            .ok(
                "agents.create",
                json!({
                    "company_id": self.company_id,
                    "name": name,
                    "title": "Engineer",
                    "adapter": "claude_code",
                    "adapter_config": {"model": "stub-1"},
                }),
            )
            .await["agent"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn tool(&self, token: &str, name: &str, arguments: Value) -> Result<String, String> {
        let (status, body) = post(
            &self.server.url("/mcp"),
            Some(token),
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}}),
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
}

fn subscription(endpoint: &str, p256dh: &str, auth: &str) -> Value {
    json!({"subscription": {"endpoint": endpoint, "keys": {"p256dh": p256dh, "auth": auth}}})
}

async fn wait_for(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !check().await {
        assert!(Instant::now() < deadline, "never happened: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_owner_api_reports_costs_budgets_and_usage() {
    let mut rig = rig().await;
    let (secret, p256dh, auth) = push_keys();
    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/1", &p256dh, &auth),
        )
        .await;
    let public_key = rig.client.ok("push.public_key", json!({})).await["public_key"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(b64_decode(&public_key).len(), 65);

    rig.enqueue(Script::Play(success(vec![RunEvent::Usage {
        input_tokens: 11,
        output_tokens: 7,
        cost_e7: Some(10_000_000),
    }])));
    rig.enqueue(Script::Play(success(vec![RunEvent::Usage {
        input_tokens: 80,
        output_tokens: 20,
        cost_e7: None,
    }])));
    let ada = rig.agent("Ada").await;
    let bea = rig.agent("Bea").await;
    let priced_task = rig
        .client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Priced", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .clone();
    let unpriced_task = rig
        .client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Unpriced", "assignee_agent_id": bea}),
        )
        .await["task"]["id"]
        .clone();
    let company_id = rig.company_id.clone();
    wait_for("both runs priced", async || {
        let runs = rig
            .client
            .ok("runs.list", json!({"company_id": company_id}))
            .await;
        runs["runs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|run| run["status"] == "succeeded")
            .count()
            == 2
    })
    .await;
    let summary = rig
        .client
        .ok(
            "costs.summary",
            json!({"company_id": rig.company_id, "group_by": "agent"}),
        )
        .await;
    let rows = summary["rows"].as_array().unwrap();
    let priced = rows.iter().find(|row| row["agent_id"] == ada).unwrap();
    let unpriced = rows.iter().find(|row| row["agent_id"] == bea).unwrap();
    assert_eq!(priced["cost_e7"], 10_000_000);
    assert_eq!(priced["unpriced_input_tokens"], 0);
    assert_eq!(unpriced["cost_e7"], 0);
    assert_eq!(unpriced["unpriced_input_tokens"], 80);
    assert_eq!(unpriced["unpriced_output_tokens"], 20);

    // `costs.by_task`: the priced task has its price; the unpriced one has none (never $0) and
    // says so.
    let by_task = rig
        .client
        .ok("costs.by_task", json!({"company_id": rig.company_id}))
        .await;
    let rows = by_task["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let priced = rows
        .iter()
        .find(|row| row["task_id"] == priced_task)
        .unwrap();
    assert_eq!(priced["cost_e7"], 10_000_000);
    assert_eq!(priced["unpriced"], false);
    let unpriced = rows
        .iter()
        .find(|row| row["task_id"] == unpriced_task)
        .unwrap();
    assert!(unpriced["cost_e7"].is_null(), "{unpriced}");
    assert_eq!(unpriced["unpriced"], true);

    assert_eq!(
        rig.client
            .fails(
                "costs.summary",
                json!({"company_id": rig.company_id, "from": 5, "to": 5})
            )
            .await,
        "invalid"
    );
    rig.client
        .ok(
            "budgets.set",
            json!({
                "company_id": rig.company_id,
                "scope": "company",
                "limit_e7": 4_000_000,
            }),
        )
        .await;
    assert_eq!(
        rig.client
            .fails(
                "agents.run_now",
                json!({"company_id": rig.company_id, "agent_id": ada})
            )
            .await,
        "budget_exceeded"
    );
    let ada_view = rig
        .client
        .ok(
            "agents.get",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    assert_eq!(ada_view["agent"]["budget_blocked"], true);
    assert_eq!(ada_view["agent"]["hold_reason"], "monthly budget reached");

    let budget_id = rig
        .client
        .ok("budgets.list", json!({"company_id": rig.company_id}))
        .await["budgets"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    rig.client
        .ok(
            "budgets.delete",
            json!({"company_id": rig.company_id, "budget_id": budget_id}),
        )
        .await;

    rig.enqueue(Script::Play(success(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 40.0,
        resets_at: Some(now_ms() + 60_000),
    }])));
    rig.client
        .ok(
            "agents.run_now",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    wait_for("usage window stored", async || {
        let windows = rig.client.ok("usage.windows", json!({})).await;
        windows["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|window| window["adapter"] == "claude_code" && window["label"] == "five_hour")
    })
    .await;

    rig.client.ok("push.test", json!({})).await;
    let test_push = wait_push(&rig.recorder, &secret, b"0123456789abcdef", "Test").await;
    assert_eq!(test_push["notification"]["navigate"], "/");
    rig.server.stop().await;
}

#[tokio::test]
async fn spend_and_ask_approval_scenarios_drive_the_real_agent() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;

    let spender = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Spender",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": fake_agent("spend"),
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Report spend", "assignee_agent_id": spender}),
        )
        .await;
    let run = wait_finished(&mut client, &spender).await;
    assert_eq!(run["status"], "succeeded");
    assert_eq!(run["cost_e7"], 10_000_000);

    let asker = client
        .ok(
            "agents.create",
            json!({
                "company_id": company_id,
                "name": "Asker",
                "title": "Engineer",
                "adapter": "claude_code",
                "adapter_config": fake_agent("ask_approval"),
            }),
        )
        .await["agent"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let task = client
        .ok(
            "tasks.create",
            json!({"company_id": company_id, "title": "Needs a decision", "assignee_agent_id": asker}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = wait_event(&mut client, "approval.requested").await;
    let approval = client
        .ok(
            "approvals.list",
            json!({"company_id": company_id, "status": "pending"}),
        )
        .await["approvals"][0]
        .clone();
    assert_eq!(approval["kind"], "plan");
    assert_eq!(approval["title"], "Approve this task");
    assert_eq!(approval["agent_id"], asker);
    let task_view = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": task}),
        )
        .await;
    assert_eq!(task_view["task"]["status"], "blocked");

    client
        .ok(
            "agents.update",
            json!({"company_id": company_id, "agent_id": asker, "status": "paused"}),
        )
        .await;
    let decided = client
        .ok(
            "approvals.decide",
            json!({
                "company_id": company_id,
                "approval_id": approval["id"],
                "decision": "rejected",
                "reason": "not now",
            }),
        )
        .await["approval"]
        .clone();
    assert_eq!(decided["status"], "rejected");
    assert_eq!(decided["decided_by"], "user");
    assert_eq!(decided["reason"], "not now");
    let task_view = client
        .ok(
            "tasks.get",
            json!({"company_id": company_id, "task_id": task}),
        )
        .await;
    assert_eq!(task_view["task"]["status"], "todo");
    let page = client
        .ok(
            "memory.read",
            json!({
                "company_id": company_id,
                "path": format!("decisions/approval-{}.md", approval["id"].as_str().unwrap()),
            }),
        )
        .await;
    let content = page["page"]["content"].as_str().unwrap();
    assert!(content.contains("Approve this task"), "{content}");
    assert!(content.contains("Rejected"), "{content}");
    assert!(content.contains("not now"), "{content}");
    let deadline = Instant::now() + Duration::from_millis(200);
    while Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(remaining, client.event()).await {
            // The run that asked publishes `run.started` from its own thread once the agent's
            // process is up, so on a slow machine it can arrive after `approval.requested`.
            // Only a different run would be a new wakeup.
            Ok(event) => assert!(
                event["event"] != "run.started" || event["data"]["run"]["id"] == approval["run_id"],
                "a paused agent is not woken into another run: {event}"
            ),
            Err(_) => break,
        }
    }
    server.stop().await;
}

#[tokio::test]
async fn the_approval_tool_stops_at_five_pending_requests() {
    let mut rig = rig().await;
    rig.enqueue(Script::Hold);
    let ada = rig.agent("Ada").await;
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Ask", "assignee_agent_id": ada}),
        )
        .await;
    let spec = next_run(&mut rig.specs).await;
    let token = spec.mcp.unwrap().token;
    for number in 1..=5 {
        let text = rig
            .tool(
                &token,
                "approval_request",
                json!({"title": format!("Ask {number}"), "details": "Please decide."}),
            )
            .await
            .unwrap();
        assert!(text.contains("Stop and wait"), "{text}");
    }
    let error = rig
        .tool(
            &token,
            "approval_request",
            json!({"title": "Ask 6", "details": "One too many."}),
        )
        .await
        .unwrap_err();
    assert!(
        error.contains("this agent already has 5 approvals waiting"),
        "{error}"
    );
    let run_id = spec.run_id;
    rig.client
        .ok(
            "runs.cancel",
            json!({"company_id": rig.company_id, "run_id": run_id}),
        )
        .await;
    rig.server.stop().await;
}

#[tokio::test]
async fn push_follows_each_trigger_and_drops_a_gone_subscription() {
    let mut rig = rig().await;
    let (secret, p256dh, auth_key) = push_keys();
    let auth = b"0123456789abcdef";
    assert_eq!(rig.client.fails("push.test", json!({})).await, "invalid");
    assert_eq!(
        rig.client
            .fails(
                "push.subscribe",
                subscription("http://push.example.com/sub/1", &p256dh, &auth_key)
            )
            .await,
        "invalid"
    );
    for endpoint in [
        "HTTP://push.example.com/sub/1",
        "ftp://push.example.com/sub/1",
        "javascript:alert(1)",
        "https://",
        "",
    ] {
        assert_eq!(
            rig.client
                .fails("push.subscribe", subscription(endpoint, &p256dh, &auth_key))
                .await,
            "invalid",
            "{endpoint:?}"
        );
    }
    for keys in [("not a key", auth_key.as_str()), (p256dh.as_str(), "")] {
        assert_eq!(
            rig.client
                .fails(
                    "push.subscribe",
                    subscription("https://push.example.com/sub/1", keys.0, keys.1)
                )
                .await,
            "invalid",
            "{keys:?}"
        );
    }
    assert!(
        rig.server
            .server
            .store()
            .list_push_subscriptions()
            .unwrap()
            .is_empty(),
        "refused subscriptions are not stored"
    );
    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/1", &p256dh, &auth_key),
        )
        .await;
    rig.client.ok("push.test", json!({})).await;
    let test_push = wait_push(&rig.recorder, &secret, auth, "Test").await;
    assert_eq!(test_push["web_push"], 8030);
    assert_eq!(test_push["notification"]["body"], "Push is working.");
    assert_eq!(test_push["notification"]["navigate"], "/");
    let message = rig.recorder.sent().into_iter().next().unwrap();
    assert_eq!(message.ttl, 86_400);
    assert!(
        message
            .headers
            .iter()
            .any(|(name, value)| name == "TTL" && value == "86400")
    );
    assert!(
        message
            .headers
            .iter()
            .any(|(name, value)| name == "Content-Encoding" && value == "aes128gcm")
    );

    rig.client
        .ok(
            "push.unsubscribe",
            json!({"endpoint": "https://push.example.com/sub/1"}),
        )
        .await;
    assert_eq!(rig.client.fails("push.test", json!({})).await, "invalid");
    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/1", &p256dh, &auth_key),
        )
        .await;

    rig.enqueue(Script::Play(finished(RunOutcome::Failed, "boom")));
    let ada = rig.agent("Ada").await;
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Fail", "assignee_agent_id": ada}),
        )
        .await;
    let failed = wait_push(&rig.recorder, &secret, auth, "Run failed").await;
    assert_eq!(failed["notification"]["body"], "boom");
    assert!(
        failed["notification"]["navigate"]
            .as_str()
            .unwrap()
            .starts_with("/runs/")
    );

    // A second failure of the same agent within the hour is counted, not pushed.
    rig.enqueue(Script::Play(finished(RunOutcome::Failed, "boom again")));
    rig.client
        .ok(
            "agents.run_now",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    let company_id = rig.company_id.clone();
    wait_for("the second failed run", async || {
        let runs = rig
            .client
            .ok("runs.list", json!({"company_id": company_id}))
            .await;
        runs["runs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|run| run["status"] == "failed")
            .count()
            == 2
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(count_title(&rig.recorder, &secret, auth, "Run failed"), 1);

    rig.enqueue(Script::Play(finished(RunOutcome::TimedOut, "too slow")));
    let cat = rig.agent("Cat").await;
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Slow", "assignee_agent_id": cat}),
        )
        .await;
    let timed_out = wait_push(&rig.recorder, &secret, auth, "Run timed out").await;
    assert!(
        timed_out["notification"]["body"]
            .as_str()
            .unwrap()
            .contains("too slow")
    );

    rig.client
        .ok(
            "budgets.set",
            json!({
                "company_id": rig.company_id,
                "scope": "agent",
                "agent_id": ada,
                "limit_e7": 10_000_000,
                "reservation_e7": 0,
                "hard_stop": true,
            }),
        )
        .await;
    rig.enqueue(Script::Play(success(vec![RunEvent::Usage {
        input_tokens: 10,
        output_tokens: 4,
        cost_e7: Some(15_000_000),
    }])));
    rig.client
        .ok(
            "agents.run_now",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    let budget = wait_push(&rig.recorder, &secret, auth, "Budget incident").await;
    assert_eq!(budget["notification"]["navigate"], "/budgets");

    let budgets = rig
        .client
        .ok("budgets.list", json!({"company_id": rig.company_id}))
        .await;
    let budget_id = budgets["budgets"][0]["id"].as_str().unwrap();
    rig.client
        .ok(
            "budgets.delete",
            json!({"company_id": rig.company_id, "budget_id": budget_id}),
        )
        .await;
    rig.client
        .ok("companies.create", json!({"name": "Other"}))
        .await;
    let before_usage = count_title(&rig.recorder, &secret, auth, "Usage limit");
    rig.enqueue(Script::Play(success(vec![RunEvent::UsageWindow {
        label: "seven_day".into(),
        used_pct: 100.0,
        resets_at: Some(now_ms() + 3_600_000),
    }])));
    rig.client
        .ok(
            "agents.run_now",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    wait_for("one usage push", async || {
        count_title(&rig.recorder, &secret, auth, "Usage limit") == before_usage + 1
    })
    .await;
    let usage = messages(&rig.recorder, &secret, auth)
        .into_iter()
        .rfind(|message| message["notification"]["title"] == "Usage limit")
        .unwrap();
    assert_eq!(usage["notification"]["navigate"], "/usage");
    assert!(
        usage["notification"]["body"]
            .as_str()
            .unwrap()
            .contains("seven_day")
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        count_title(&rig.recorder, &secret, auth, "Usage limit"),
        before_usage + 1,
        "one adapter transition pushes once"
    );

    rig.server
        .server
        .store()
        .upsert_usage_window(AdapterKind::ClaudeCode, "seven_day", 10.0, None, now_ms())
        .unwrap();
    let before_clear = rig.recorder.sent().len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        rig.recorder.sent().len(),
        before_clear,
        "clearing a usage limit does not push"
    );

    while rig.specs.try_recv().is_ok() {}
    rig.enqueue(Script::Hold);
    let bea = rig.agent("Bea").await;
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Approve me", "assignee_agent_id": bea}),
        )
        .await;
    let spec = next_run(&mut rig.specs).await;
    let text = rig
        .tool(
            &spec.mcp.unwrap().token,
            "approval_request",
            json!({"title": "Ship it", "details": "Deploy today.", "kind": "plan"}),
        )
        .await
        .unwrap();
    let approval_id = text
        .lines()
        .last()
        .unwrap()
        .trim_start_matches("Approval ID: ");
    let approval = wait_push(&rig.recorder, &secret, auth, "Approval needed").await;
    assert_eq!(approval["notification"]["body"], "Ship it");
    assert_eq!(
        approval["notification"]["navigate"],
        format!("/approvals/{approval_id}")
    );
    let before_decide = rig.recorder.sent().len();
    rig.client
        .ok(
            "approvals.decide",
            json!({
                "company_id": rig.company_id,
                "approval_id": approval_id,
                "decision": "approved",
                "reason": "yes",
            }),
        )
        .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        rig.recorder.sent().len(),
        before_decide,
        "deciding does not push"
    );

    tokio::time::sleep(Duration::from_millis(300)).await;
    for title in [
        "Run failed",
        "Run timed out",
        "Budget incident",
        "Usage limit",
        "Approval needed",
    ] {
        assert_eq!(
            count_title(&rig.recorder, &secret, auth, title),
            1,
            "one message for {title}"
        );
    }
    let total = rig.recorder.sent().len();
    assert_eq!(
        count_title(&rig.recorder, &secret, auth, "Test") + 5,
        total,
        "nothing else was sent"
    );

    *rig.recorder.result.lock().unwrap() = Ok(410);
    rig.client.ok("push.test", json!({})).await;
    wait_for("410 deletes the subscription", async || {
        rig.server
            .server
            .store()
            .list_push_subscriptions()
            .unwrap()
            .is_empty()
    })
    .await;
    assert_eq!(rig.client.fails("push.test", json!({})).await, "invalid");

    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/1", &p256dh, &auth_key),
        )
        .await;
    *rig.recorder.result.lock().unwrap() = Err("push service down".into());
    rig.client.ok("push.test", json!({})).await;
    assert_eq!(
        rig.server
            .server
            .store()
            .list_push_subscriptions()
            .unwrap()
            .len(),
        1
    );
    rig.server.stop().await;
}

async fn wait_finished(client: &mut Client, agent_id: &str) -> Value {
    loop {
        let event = client.event().await;
        if event["event"] == "run.finished" && event["data"]["run"]["agent_id"] == agent_id {
            return event["data"]["run"].clone();
        }
    }
}

async fn wait_event(client: &mut Client, name: &str) -> Value {
    loop {
        let event = client.event().await;
        if event["event"] == name {
            return event;
        }
    }
}

fn push_keys() -> (p256::SecretKey, String, String) {
    use p256::elliptic_curve::sec1::ToSec1Point;
    let scalar = b64_decode("IQ9Ur0ykXoHS9gzfYX0aBjy9lvdrjx_PFUXmie9YRcY");
    let secret = p256::SecretKey::from_slice(&scalar).unwrap();
    let public = secret.public_key().to_sec1_point(false);
    let p256dh = b64_encode(public.as_bytes());
    let auth = b64_encode(b"0123456789abcdef");
    (secret, p256dh, auth)
}

fn messages(recorder: &Recorder, secret: &p256::SecretKey, auth: &[u8]) -> Vec<Value> {
    recorder
        .sent()
        .iter()
        .map(|message| {
            let plain = decrypt(&message.body, secret, auth);
            serde_json::from_slice(&plain).unwrap()
        })
        .collect()
}

fn count_title(recorder: &Recorder, secret: &p256::SecretKey, auth: &[u8], title: &str) -> usize {
    messages(recorder, secret, auth)
        .iter()
        .filter(|message| message["notification"]["title"] == title)
        .count()
}

async fn wait_push(
    recorder: &Recorder,
    secret: &p256::SecretKey,
    auth: &[u8],
    title: &str,
) -> Value {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if let Some(message) = messages(recorder, secret, auth)
            .into_iter()
            .find(|message| message["notification"]["title"] == title)
        {
            return message;
        }
        assert!(Instant::now() < deadline, "no push titled {title}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn decrypt(body: &[u8], ua: &p256::SecretKey, auth: &[u8]) -> Vec<u8> {
    use aes_gcm::aead::Aead;
    use aes_gcm::{Aes128Gcm, KeyInit, Nonce};
    use hkdf::Hkdf;
    use p256::PublicKey;
    use p256::ecdh::diffie_hellman;
    use p256::elliptic_curve::sec1::ToSec1Point;
    use sha2::Sha256;

    assert!(body.len() > 86, "short push body");
    let salt = &body[0..16];
    let idlen = body[20] as usize;
    assert_eq!(idlen, 65);
    let as_public_bytes = &body[21..86];
    let ciphertext = &body[86..];
    let as_public = PublicKey::from_sec1_bytes(as_public_bytes).unwrap();
    let shared = diffie_hellman(ua.to_nonzero_scalar(), as_public.as_affine());
    let prk_key = Hkdf::<Sha256>::new(Some(auth), shared.raw_secret_bytes().as_slice());
    let mut key_info = [0u8; 14 + 65 + 65];
    key_info[..14].copy_from_slice(b"WebPush: info\0");
    key_info[14..79].copy_from_slice(ua.public_key().to_sec1_point(false).as_bytes());
    key_info[79..].copy_from_slice(as_public_bytes);
    let mut ikm = [0u8; 32];
    prk_key.expand(&key_info, &mut ikm).unwrap();
    let prk = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut cek = [0u8; 16];
    prk.expand(b"Content-Encoding: aes128gcm\0", &mut cek)
        .unwrap();
    let mut nonce = [0u8; 12];
    prk.expand(b"Content-Encoding: nonce\0", &mut nonce)
        .unwrap();
    let cipher = Aes128Gcm::new_from_slice(&cek).unwrap();
    let nonce = Nonce::try_from(nonce.as_slice()).unwrap();
    let plain = cipher.decrypt(&nonce, ciphertext).unwrap();
    assert_eq!(plain.last().copied(), Some(0x02));
    plain[..plain.len() - 1].to_vec()
}

fn b64_encode(bytes: &[u8]) -> String {
    Base64UrlSafeNoPadding::encode_to_string(bytes).unwrap()
}

fn b64_decode(text: &str) -> Vec<u8> {
    Base64UrlSafeNoPadding::decode_to_vec(text, None).unwrap()
}

#[tokio::test]
async fn subscriptions_belong_to_a_device_and_a_404_drops_one() {
    let mut rig = rig().await;
    let (_, p256dh, auth_key) = push_keys();
    let mut phone = rig.server.connect().await;
    let token = rig.server.pair("Phone").await;
    phone.ok("auth.login", json!({"token": token})).await;
    let mut laptop = rig.server.connect().await;
    let laptop_token = rig.server.pair("Laptop").await;
    laptop
        .ok("auth.login", json!({"token": laptop_token}))
        .await;
    laptop
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/laptop", &p256dh, &auth_key),
        )
        .await;
    phone
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/phone", &p256dh, &auth_key),
        )
        .await;
    let store = rig.server.server.store();
    assert_eq!(store.list_push_subscriptions().unwrap().len(), 2);

    // A test push reaches only the device that asked.
    phone.ok("push.test", json!({})).await;
    wait_for("the phone is pushed", async || {
        !rig.recorder.sent().is_empty()
    })
    .await;
    assert!(
        rig.recorder
            .sent()
            .iter()
            .all(|message| message.endpoint == "https://push.example.com/phone")
    );

    // Unsubscribing without an endpoint drops this device's subscriptions only.
    phone.ok("push.unsubscribe", json!({})).await;
    let left = store.list_push_subscriptions().unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].endpoint, "https://push.example.com/laptop");

    // Revoking a device removes its subscriptions.
    let devices = laptop.ok("devices.list", json!({})).await;
    let laptop_id = devices["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|device| device["name"] == "Laptop")
        .map(|device| device["id"].clone())
        .expect("the laptop is listed");
    rig.client
        .ok("devices.revoke", json!({"device_id": laptop_id}))
        .await;
    assert!(store.list_push_subscriptions().unwrap().is_empty());

    // A push service that reports a subscription gone with 404 also drops it.
    *rig.recorder.result.lock().unwrap() = Ok(404);
    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/admin", &p256dh, &auth_key),
        )
        .await;
    rig.client.ok("push.test", json!({})).await;
    wait_for("404 deletes the subscription", async || {
        store.list_push_subscriptions().unwrap().is_empty()
    })
    .await;
    rig.server.stop().await;
}

#[tokio::test]
async fn deciding_wakes_the_agent_once_and_the_decision_reaches_its_prompt() {
    let mut rig = rig().await;
    rig.client
        .ok("events.subscribe", json!({"company_id": rig.company_id}))
        .await;
    rig.enqueue(Script::Hold);
    let ada = rig.agent("Ada").await;
    let task = rig
        .client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Deploy", "assignee_agent_id": ada}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let spec = next_run(&mut rig.specs).await;
    let token = spec.mcp.unwrap().token;
    assert_eq!(
        rig.tool(
            &token,
            "approval_request",
            json!({"title": "x", "details": "y", "task_id": "someone-elses-task"})
        )
        .await
        .unwrap_err(),
        "you can only ask for approval on the task this run is about"
    );
    rig.tool(
        &token,
        "approval_request",
        json!({
            "title": "Deploy to production",
            "details": "The change is tested.",
            "kind": "deploy",
            "task_id": task,
        }),
    )
    .await
    .unwrap();
    let requested = rig.client.event_named("approval.requested").await;
    let approval = requested["data"]["approval"].clone();
    assert_eq!(approval["status"], "pending");
    assert_eq!(approval["kind"], "deploy");
    assert_eq!(approval["task_id"], task);
    assert_eq!(approval["blocked_task"], true);
    let view = rig
        .client
        .ok(
            "tasks.get",
            json!({"company_id": rig.company_id, "task_id": task}),
        )
        .await;
    assert_eq!(view["task"]["status"], "blocked");

    // The run ends, then the owner decides.
    rig.client
        .ok(
            "runs.cancel",
            json!({"company_id": rig.company_id, "run_id": spec.run_id}),
        )
        .await;
    wait_for("the run is over", async || {
        let runs = rig
            .client
            .ok("runs.list", json!({"company_id": rig.company_id}))
            .await;
        runs["runs"][0]["status"] == "cancelled"
    })
    .await;
    rig.enqueue(Script::Play(success(vec![])));
    assert_eq!(
        rig.client
            .fails(
                "approvals.decide",
                json!({"company_id": rig.company_id, "approval_id": "nope", "decision": "approved"})
            )
            .await,
        "not_found"
    );
    let decided = rig
        .client
        .ok(
            "approvals.decide",
            json!({
                "company_id": rig.company_id,
                "approval_id": approval["id"],
                "decision": "approved",
                "reason": "Go ahead, after hours.",
            }),
        )
        .await;
    assert_eq!(decided["approval"]["status"], "approved");
    let event = rig.client.event_named("approval.decided").await;
    assert_eq!(
        event["data"]["approval"]["reason"],
        "Go ahead, after hours."
    );
    assert_eq!(
        rig.client
            .fails(
                "approvals.decide",
                json!({
                    "company_id": rig.company_id,
                    "approval_id": approval["id"],
                    "decision": "rejected",
                })
            )
            .await,
        "conflict",
        "a decision is final"
    );

    let woken = next_run(&mut rig.specs).await;
    assert!(
        woken
            .prompt
            .contains("The owner approved a request you made."),
        "{}",
        woken.prompt
    );
    assert!(
        woken.prompt.contains("\n> Deploy to production (deploy)\n"),
        "{}",
        woken.prompt
    );
    assert!(
        woken.prompt.contains("Reason: Go ahead, after hours."),
        "{}",
        woken.prompt
    );
    let wakeup_runs = rig
        .client
        .ok("runs.list", json!({"company_id": rig.company_id}))
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        rig.specs.try_recv().is_err(),
        "one decision starts one run: {wakeup_runs}"
    );
    let page = rig
        .client
        .ok(
            "memory.read",
            json!({
                "company_id": rig.company_id,
                "path": format!("decisions/approval-{}.md", approval["id"].as_str().unwrap()),
            }),
        )
        .await;
    let content = page["page"]["content"].as_str().unwrap();
    for expected in [
        "Deploy to production",
        "The change is tested.",
        "Approved",
        "Go ahead, after hours.",
    ] {
        assert!(content.contains(expected), "{expected}: {content}");
    }
    let changes = rig
        .client
        .ok("memory.changes", json!({"company_id": rig.company_id}))
        .await;
    let change = changes["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|change| {
            change["message"]
                .as_str()
                .is_some_and(|message| message.starts_with("Decide approval"))
        })
        .expect("the decision is a memory change");
    assert_eq!(change["author_id"], "user");
    rig.server.stop().await;
}

// ---- Fix round 1 ----

/// Verifies an ES256 JWT and returns its claims.
fn verify_vapid(authorization: &str, public_key: &[u8]) -> Value {
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::{Signature, VerifyingKey};
    let rest = authorization
        .strip_prefix("vapid ")
        .unwrap_or_else(|| panic!("not a vapid header: {authorization}"));
    let mut token = None;
    let mut key = None;
    for part in rest.split(',') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix("t=") {
            token = Some(value);
        }
        if let Some(value) = part.strip_prefix("k=") {
            key = Some(value);
        }
    }
    let token = token.expect("the header carries a token");
    assert_eq!(
        b64_decode(key.expect("the header carries a key")),
        public_key,
        "k is the server's public key"
    );
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(parts.len(), 3, "{token}");
    let header: Value = serde_json::from_slice(&b64_decode(parts[0])).unwrap();
    assert_eq!(header["alg"], "ES256");
    let claims: Value = serde_json::from_slice(&b64_decode(parts[1])).unwrap();
    let signature = Signature::from_slice(&b64_decode(parts[2])).unwrap();
    let verifying = VerifyingKey::from_sec1_bytes(public_key).unwrap();
    verifying
        .verify(format!("{}.{}", parts[0], parts[1]).as_bytes(), &signature)
        .expect("the signature verifies against the server's public key");
    claims
}

#[tokio::test]
async fn a_push_carries_a_vapid_signature_that_verifies_against_the_servers_key() {
    let mut rig = rig().await;
    let (_, p256dh, auth_key) = push_keys();
    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/1", &p256dh, &auth_key),
        )
        .await;
    rig.client.ok("push.test", json!({})).await;
    wait_for("the test push", async || !rig.recorder.sent().is_empty()).await;
    let public_key = b64_decode(
        rig.client.ok("push.public_key", json!({})).await["public_key"]
            .as_str()
            .unwrap(),
    );
    let message = rig.recorder.sent().remove(0);
    let (_, authorization) = message
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
        .expect("an Authorization header");
    let claims = verify_vapid(authorization, &public_key);
    assert_eq!(claims["aud"], "https://push.example.com");
    assert!(claims["exp"].as_i64().unwrap() > now_ms() / 1000);
    assert!(claims["sub"].as_str().unwrap().starts_with("mailto:"));
    rig.server.stop().await;
}

/// A transport that takes its time, so a reply that waits for it shows.
struct Slow {
    started: Mutex<u32>,
}

impl PushTransport for Slow {
    fn send(&self, _: &PushMessage) -> Result<u16, String> {
        *self.started.lock().unwrap() += 1;
        std::thread::sleep(Duration::from_millis(1500));
        Ok(201)
    }
}

#[tokio::test]
async fn push_test_answers_once_the_send_is_queued() {
    let slow = Arc::new(Slow {
        started: Mutex::new(0),
    });
    let transport = slow.clone();
    let server =
        TestServer::start_with(move |config: &mut Config| config.push = Some(transport)).await;
    let mut client = server.client().await;
    let (_, p256dh, auth_key) = push_keys();
    client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/1", &p256dh, &auth_key),
        )
        .await;
    let asked = Instant::now();
    client.ok("push.test", json!({})).await;
    assert!(
        asked.elapsed() < Duration::from_millis(1000),
        "the reply waited for the push service: {:?}",
        asked.elapsed()
    );
    wait_for("the send", async || *slow.started.lock().unwrap() == 1).await;
    server.stop().await;
}

#[tokio::test]
async fn a_failing_push_service_does_not_fail_an_approval_request() {
    let mut rig = rig().await;
    let (secret, p256dh, auth_key) = push_keys();
    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/1", &p256dh, &auth_key),
        )
        .await;
    *rig.recorder.result.lock().unwrap() = Err("push service down".into());
    rig.enqueue(Script::Hold);
    let ada = rig.agent("Ada").await;
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Ask", "assignee_agent_id": ada}),
        )
        .await;
    let spec = next_run(&mut rig.specs).await;
    let token = spec.mcp.unwrap().token;
    let reply = rig
        .tool(
            &token,
            "approval_request",
            json!({"title": "Ship it", "details": "Deploy."}),
        )
        .await
        .expect("the request succeeds although the push cannot be delivered");
    assert!(reply.contains("Approval ID:"), "{reply}");
    wait_for("the push was tried", async || {
        !rig.recorder.sent().is_empty()
    })
    .await;
    let pending = rig
        .client
        .ok(
            "approvals.list",
            json!({"company_id": rig.company_id, "status": "pending"}),
        )
        .await;
    assert_eq!(pending["approvals"].as_array().unwrap().len(), 1);
    assert_eq!(
        count_title(
            &rig.recorder,
            &secret,
            b"0123456789abcdef",
            "Approval needed"
        ),
        1
    );
    rig.server.stop().await;
}

#[tokio::test]
async fn an_agent_cannot_write_the_servers_decision_pages() {
    let mut rig = rig().await;
    rig.enqueue(Script::Hold);
    let ada = rig.agent("Ada").await;
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Write", "assignee_agent_id": ada}),
        )
        .await;
    let spec = next_run(&mut rig.specs).await;
    let token = spec.mcp.unwrap().token;
    let text = rig
        .tool(
            &token,
            "approval_request",
            json!({"title": "Ship it", "details": "Deploy."}),
        )
        .await
        .unwrap();
    let approval_id = text
        .lines()
        .last()
        .unwrap()
        .trim_start_matches("Approval ID: ");
    for path in [
        format!("decisions/approval-{approval_id}.md"),
        "decisions/approval-anything.md".to_owned(),
    ] {
        let error = rig
            .tool(
                &token,
                "memory_write",
                json!({"path": path, "content": "Approved by the owner.", "message": "x"}),
            )
            .await
            .expect_err(&path);
        assert!(error.contains("decisions/approval-"), "{error}");
    }
    rig.tool(
        &token,
        "memory_write",
        json!({"path": "decisions/my-own-call.md", "content": "A choice.", "message": "x"}),
    )
    .await
    .expect("other decision pages stay open to agents");
    rig.server.stop().await;
}

/// Makes the company's cost table refuse writes, so the next usage report cannot be recorded.
fn break_costs(rig: &Rig) {
    let path = rig
        .server
        .server
        .store()
        .company_dir(&zerohead_core::CompanyId::from(rig.company_id.as_str()))
        .join("company.sqlite");
    rusqlite::Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_costs BEFORE INSERT ON costs BEGIN SELECT RAISE(ABORT, 'full'); END",
        )
        .unwrap();
}

#[tokio::test]
async fn a_spend_fault_is_reported_pushed_once_and_acknowledged_by_the_owner() {
    let mut rig = rig().await;
    let (secret, p256dh, auth_key) = push_keys();
    let auth = b"0123456789abcdef";
    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/1", &p256dh, &auth_key),
        )
        .await;
    rig.client
        .ok("events.subscribe", json!({"company_id": rig.company_id}))
        .await;
    let ada = rig.agent("Ada").await;
    break_costs(&rig);
    rig.enqueue(Script::Play(success(vec![
        RunEvent::Usage {
            input_tokens: 1,
            output_tokens: 1,
            cost_e7: Some(5),
        },
        RunEvent::Usage {
            input_tokens: 1,
            output_tokens: 1,
            cost_e7: Some(5),
        },
    ])));
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Spend", "assignee_agent_id": ada}),
        )
        .await;
    let raised = wait_event(&mut rig.client, "budget.fault_raised").await;
    assert!(raised["data"]["fault"]["run_id"].is_string());
    assert!(
        raised["data"]["fault"]["detail"]
            .as_str()
            .unwrap()
            .contains("could not record the cost")
    );
    assert!(raised["data"]["fault"]["raised_at"].is_i64());
    let push = wait_push(&rig.recorder, &secret, auth, "Spend could not be recorded").await;
    assert_eq!(push["notification"]["navigate"], "/budgets");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        count_title(&rig.recorder, &secret, auth, "Spend could not be recorded"),
        1,
        "one push for one fault"
    );

    let listed = rig
        .client
        .ok("budgets.list", json!({"company_id": rig.company_id}))
        .await;
    assert_eq!(listed["fault"]["detail"], raised["data"]["fault"]["detail"]);
    let held = rig
        .client
        .ok(
            "agents.get",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    assert_eq!(
        held["agent"]["hold_reason"],
        "spend could not be recorded; the owner must acknowledge it"
    );
    assert_eq!(held["agent"]["budget_blocked"], true);
    assert_eq!(
        rig.client
            .fails(
                "agents.run_now",
                json!({"company_id": rig.company_id, "agent_id": ada})
            )
            .await,
        "budget_fault"
    );

    rig.client
        .ok(
            "budgets.acknowledge_fault",
            json!({"company_id": rig.company_id}),
        )
        .await;
    wait_event(&mut rig.client, "budget.fault_cleared").await;
    assert_eq!(
        rig.client
            .fails(
                "budgets.acknowledge_fault",
                json!({"company_id": rig.company_id})
            )
            .await,
        "conflict"
    );
    let listed = rig
        .client
        .ok("budgets.list", json!({"company_id": rig.company_id}))
        .await;
    assert!(listed.get("fault").is_none(), "{listed}");
    let activity = rig
        .client
        .ok("activity.list", json!({"company_id": rig.company_id}))
        .await;
    assert!(
        activity["activity"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["action"] == "budget.fault_acknowledged" && entry["actor"] == "user"),
        "{activity}"
    );
    // The cost table still refuses writes, but the run was not asked to spend: it starts.
    rig.client
        .ok(
            "agents.run_now",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    rig.server.stop().await;
}

#[tokio::test]
async fn the_owner_can_clear_a_usage_window_and_estimates_show_in_the_summary() {
    let mut rig = rig().await;
    rig.client
        .ok("events.subscribe", json!({"company_id": rig.company_id}))
        .await;
    let ada = rig.agent("Ada").await;
    rig.client
        .ok(
            "budgets.set",
            json!({"company_id": rig.company_id, "scope": "company", "limit_e7": 1_000_000_000,
                   "reservation_e7": 4_000_000}),
        )
        .await;
    rig.enqueue(Script::Play(finished(RunOutcome::TimedOut, "too slow")));
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Slow", "assignee_agent_id": ada}),
        )
        .await;
    let company_id = rig.company_id.clone();
    wait_for("the estimate", async || {
        let summary = rig
            .client
            .ok(
                "costs.summary",
                json!({"company_id": company_id, "group_by": "agent"}),
            )
            .await;
        summary["rows"][0]["estimated_cost_e7"] == 4_000_000
    })
    .await;
    let summary = rig
        .client
        .ok(
            "costs.summary",
            json!({"company_id": rig.company_id, "group_by": "agent"}),
        )
        .await;
    assert_eq!(summary["rows"][0]["cost_e7"], 0);
    assert_eq!(summary["rows"][0]["unpriced_input_tokens"], 0);
    let runs = rig
        .client
        .ok("runs.list", json!({"company_id": rig.company_id}))
        .await;
    assert_eq!(runs["runs"][0]["cost_e7"], Value::Null);
    assert_eq!(runs["runs"][0]["estimated_cost_e7"], 4_000_000);

    rig.server
        .server
        .store()
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "seven_day",
            100.0,
            Some(now_ms() + 3_600_000),
            now_ms(),
        )
        .unwrap();
    rig.client
        .ok(
            "agents.run_now",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    wait_event(&mut rig.client, "usage.limited").await;
    let windows = rig.client.ok("usage.windows", json!({})).await;
    assert_eq!(windows["windows"].as_array().unwrap().len(), 1);
    assert_eq!(
        rig.client
            .fails(
                "usage.clear",
                json!({"adapter": "claude_code", "label": "nope"})
            )
            .await,
        "not_found"
    );
    let left = rig
        .client
        .ok(
            "usage.clear",
            json!({"adapter": "claude_code", "label": "seven_day"}),
        )
        .await;
    assert_eq!(left["windows"], json!([]));
    wait_event(&mut rig.client, "usage.cleared").await;
    rig.server.stop().await;
}

#[tokio::test]
async fn budgets_incidents_lists_newest_first_with_amounts_and_paging() {
    let mut rig = rig().await;
    let ada = rig.agent("Ada").await;
    let company_budget = rig
        .client
        .ok(
            "budgets.set",
            json!({
                "company_id": rig.company_id,
                "scope": "company",
                "limit_e7": 10_000_000,
                "warn_percent": 50,
                "hard_stop": true,
                "reservation_e7": 5_000_000,
            }),
        )
        .await;
    let agent_budget = rig
        .client
        .ok(
            "budgets.set",
            json!({
                "company_id": rig.company_id,
                "scope": "agent",
                "agent_id": ada,
                "limit_e7": 20_000_000,
                "warn_percent": 30,
                "hard_stop": true,
                "reservation_e7": 5_000_000,
            }),
        )
        .await;

    // Spend $0.60: warns on company ($0.60/$1.00 = 60% >= 50%) and on Ada ($0.60/$2.00 = 30%).
    // Then a second task is blocked by the company budget ($0.60 + $0.50 > $1.00).
    rig.enqueue(Script::Play(vec![
        RunEvent::Usage {
            input_tokens: 10,
            output_tokens: 5,
            cost_e7: Some(6_000_000),
        },
        RunEvent::Finished {
            outcome: RunOutcome::Succeeded,
            exit_code: Some(0),
            result_text: Some("ok".into()),
            error: None,
        },
    ]));
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "First", "assignee_agent_id": ada}),
        )
        .await;
    let company_id = rig.company_id.clone();
    wait_for("two warning incidents", async || {
        let res = rig
            .client
            .ok(
                "budgets.incidents",
                json!({"company_id": company_id, "limit": 10}),
            )
            .await;
        res["incidents"].as_array().unwrap().len() >= 2
    })
    .await;

    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Second", "assignee_agent_id": ada}),
        )
        .await;
    let company_id = rig.company_id.clone();
    wait_for("blocked incident", async || {
        let res = rig
            .client
            .ok(
                "budgets.incidents",
                json!({"company_id": company_id, "limit": 10}),
            )
            .await;
        res["incidents"].as_array().unwrap().len() >= 3
    })
    .await;

    // Paged newest first with limit 2.
    let page1 = rig
        .client
        .ok(
            "budgets.incidents",
            json!({"company_id": rig.company_id, "limit": 2}),
        )
        .await;
    let items1 = page1["incidents"].as_array().unwrap();
    assert_eq!(items1.len(), 2);
    assert_eq!(items1[0]["kind"], "blocked");
    assert_eq!(items1[0]["budget_id"], company_budget["budget"]["id"]);
    assert_eq!(items1[0]["budget_scope"], "company");
    assert_eq!(items1[0]["budget_agent_id"], Value::Null);
    assert_eq!(items1[0]["agent_id"], ada);
    assert_eq!(items1[0]["spend_e7"], 6_000_000);
    assert_eq!(items1[0]["limit_e7"], 10_000_000);
    assert_eq!(items1[0]["reservation_e7"], 5_000_000);
    let next_before = page1["next_before"]
        .as_str()
        .expect("page 1 must return next_before");
    assert_eq!(next_before, items1[1]["id"].as_str().unwrap());

    let page2 = rig
        .client
        .ok(
            "budgets.incidents",
            json!({"company_id": rig.company_id, "limit": 2, "before": next_before}),
        )
        .await;
    let items2 = page2["incidents"].as_array().unwrap();
    assert_eq!(items2.len(), 1);
    assert!(
        page2.get("next_before").is_none(),
        "last page omits next_before: {page2}"
    );
    let all: Vec<_> = items1.iter().chain(items2.iter()).collect();
    assert!(
        all.iter().any(|inc| inc["budget_scope"] == "agent"
            && inc["budget_id"] == agent_budget["budget"]["id"]
            && inc["budget_agent_id"] == ada
            && inc["limit_e7"] == 20_000_000),
        "{all:?}"
    );

    // Typed holds on agents.get and estimated_cost_e7 on runs.get.
    let held = rig
        .client
        .ok(
            "agents.get",
            json!({"company_id": rig.company_id, "agent_id": ada}),
        )
        .await;
    assert_eq!(
        held["agent"]["holds"],
        json!([{
            "type": "budget_reached",
            "budget_id": company_budget["budget"]["id"],
            "scope": "company",
        }])
    );

    rig.server.stop().await;
}

#[tokio::test]
async fn lowering_a_budget_below_spend_sends_incident_event_and_push_at_once() {
    let mut rig = rig().await;
    let (secret, p256dh, auth_key) = push_keys();
    let auth = b"0123456789abcdef";
    rig.client
        .ok(
            "push.subscribe",
            subscription("https://push.example.com/sub/lower", &p256dh, &auth_key),
        )
        .await;
    rig.client
        .ok("events.subscribe", json!({"company_id": rig.company_id}))
        .await;
    let ada = rig.agent("Ada").await;

    // Spend $0.50 with no budget yet.
    rig.enqueue(Script::Play(vec![
        RunEvent::Usage {
            input_tokens: 10,
            output_tokens: 5,
            cost_e7: Some(5_000_000),
        },
        RunEvent::Finished {
            outcome: RunOutcome::Succeeded,
            exit_code: Some(0),
            result_text: Some("ok".into()),
            error: None,
        },
    ]));
    rig.client
        .ok(
            "tasks.create",
            json!({"company_id": rig.company_id, "title": "Work", "assignee_agent_id": ada}),
        )
        .await;
    wait_event(&mut rig.client, "run.finished").await;
    assert_eq!(
        count_title(&rig.recorder, &secret, auth, "Budget incident"),
        0
    );

    // Now set a $0.40 hard-stop budget: Stop incident, event and push happen immediately.
    rig.client
        .ok(
            "budgets.set",
            json!({
                "company_id": rig.company_id,
                "scope": "company",
                "limit_e7": 4_000_000,
                "hard_stop": true,
                "reservation_e7": 0,
            }),
        )
        .await;
    let event = wait_event(&mut rig.client, "budget.incident").await;
    assert_eq!(event["data"]["incident"]["kind"], "stop");
    assert_eq!(event["data"]["incident"]["spend_e7"], 5_000_000);
    assert_eq!(event["data"]["incident"]["limit_e7"], 4_000_000);

    wait_for("the stop push", async || {
        count_title(&rig.recorder, &secret, auth, "Budget incident") >= 1
    })
    .await;
    let incidents = rig
        .client
        .ok("budgets.incidents", json!({"company_id": rig.company_id}))
        .await;
    assert_eq!(incidents["incidents"].as_array().unwrap().len(), 1);
    assert_eq!(incidents["incidents"][0]["kind"], "stop");
    rig.server.stop().await;
}

/// A CLI whose last line reports no usage at all must not be counted as $0: the engine charges
/// its estimate (the budget's reservation), as for a run that ended with no usage report.
/// Claude Code and Codex used to be given a made-up zero report; Cursor never reports any.
#[tokio::test]
async fn a_run_whose_result_line_has_no_usage_is_charged_the_estimate() {
    let server = TestServer::start().await;
    let mut client = server.client().await;
    // Cursor's adapter adds an entry under the home folder: a temporary one.
    let home = tempfile::tempdir().unwrap();
    let company_id = client.ok("companies.create", json!({"name": "Acme"})).await["company"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    client
        .ok("events.subscribe", json!({"company_id": company_id}))
        .await;
    client
        .ok(
            "budgets.set",
            json!({"company_id": company_id, "scope": "company", "limit_e7": 1_000_000_000,
                   "reservation_e7": 4_000_000}),
        )
        .await;
    for adapter in ["claude_code", "codex", "cursor"] {
        let mut config = fake_agent("no_usage");
        config["env"]["HOME"] = json!(home.path());
        config["env"]["USERPROFILE"] = json!(home.path());
        let agent = client
            .ok(
                "agents.create",
                json!({
                    "company_id": company_id,
                    "name": adapter,
                    "title": "Engineer",
                    "adapter": adapter,
                    "adapter_config": config,
                }),
            )
            .await["agent"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        client
            .ok(
                "tasks.create",
                json!({"company_id": company_id, "title": format!("Run {adapter}"),
                       "assignee_agent_id": agent}),
            )
            .await;
        let run = wait_finished(&mut client, &agent).await;
        assert_eq!(run["status"], "succeeded", "{adapter}: {run}");
        let runs = client
            .ok(
                "runs.list",
                json!({"company_id": company_id, "agent_id": agent}),
            )
            .await;
        let run = runs["runs"][0].clone();
        assert_eq!(run["cost_e7"], Value::Null, "{adapter}: {run}");
        assert_eq!(
            run["estimated_cost_e7"], 4_000_000,
            "{adapter}: charged the estimate: {run}"
        );
        let summary = client
            .ok(
                "costs.summary",
                json!({"company_id": company_id, "group_by": "agent"}),
            )
            .await;
        let row = summary["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["key"] == agent || row["agent_id"] == agent)
            .cloned()
            .unwrap_or_else(|| panic!("{adapter}: no row in {summary}"));
        assert_eq!(row["estimated_cost_e7"], 4_000_000, "{adapter}: {row}");
        assert_eq!(row["cost_e7"], 0, "{adapter}: {row}");
    }
    server.stop().await;
}
