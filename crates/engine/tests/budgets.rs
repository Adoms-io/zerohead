//! Budgets, cost rows, subscription usage windows, and approvals. The adapter plays a script
//! and starts no process.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use rusqlite::Connection;
use serde_json::json;
use tokio::sync::broadcast;
use zerohead_core::{
    Actor, AdapterKind, Agent, AgentId, AgentTrust, BudgetIncidentKind, BudgetScope,
    BudgetsSetParams, Company, CostGroup, CostsSummaryParams, Event, Run, RunEvent, RunOutcome,
    RunStatus, Task, TaskId, TaskKind, TaskPriority, TaskStatus, WakeReason, now_ms,
};
use zerohead_engine::{ApprovalAsk, Engine, EngineConfig, EngineError, Published};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_store::{CompanyDb, NewAgent, NewTask, RunFilter, Store};

const PATIENCE: Duration = Duration::from_secs(30);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

struct Scripted {
    queue: Mutex<VecDeque<Vec<RunEvent>>>,
    specs: Mutex<Vec<RunSpec>>,
}

#[async_trait]
impl AgentAdapter for Scripted {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        self.specs.lock().unwrap().push(spec);
        let script = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| succeeded(vec![]));
        let (sender, events) = tokio::sync::mpsc::channel(32);
        tokio::spawn(async move {
            for event in script {
                let _ = sender.send(event).await;
            }
        });
        Ok(RunHandle {
            events,
            cancel: CancelHandle::new(),
        })
    }
}

fn succeeded(extra: Vec<RunEvent>) -> Vec<RunEvent> {
    let mut events = vec![
        RunEvent::Started { pid: 1_000_000_001 },
        RunEvent::Session {
            id: "stub-session".into(),
        },
    ];
    events.extend(extra);
    events.push(RunEvent::Finished {
        outcome: RunOutcome::Succeeded,
        exit_code: Some(0),
        result_text: Some("done".into()),
        error: None,
    });
    events
}

fn priced(cost_e7: i64) -> Vec<RunEvent> {
    succeeded(vec![RunEvent::Usage {
        input_tokens: 11,
        output_tokens: 7,
        cost_e7: Some(cost_e7),
    }])
}

fn unpriced(input_tokens: u64, output_tokens: u64) -> Vec<RunEvent> {
    succeeded(vec![RunEvent::Usage {
        input_tokens,
        output_tokens,
        cost_e7: None,
    }])
}

struct Harness {
    store: Arc<Store>,
    engine: Engine,
    company: Company,
    db: Arc<CompanyDb>,
    scripted: Arc<Scripted>,
    _dir: tempfile::TempDir,
}

fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let company = store.create_company("Acme").unwrap();
    let db = store.company(&company.id).unwrap();
    let scripted = Arc::new(Scripted {
        queue: Mutex::default(),
        specs: Mutex::default(),
    });
    let adapter = scripted.clone();
    let engine = Engine::new(
        store.clone(),
        EngineConfig {
            mcp_url: Some("http://127.0.0.1:9/mcp".into()),
            max_runs: 4,
            runs_per_hour: 100,
            adapters: Arc::new(move |_| Ok(adapter.clone() as Arc<dyn AgentAdapter>)),
            ..EngineConfig::default()
        },
    );
    Harness {
        _dir: dir,
        store,
        engine,
        company,
        db,
        scripted,
    }
}

impl Harness {
    fn enqueue(&self, script: Vec<RunEvent>) {
        self.scripted.queue.lock().unwrap().push_back(script);
    }

    fn agent(&self, name: &str) -> Agent {
        self.agent_on(name, AdapterKind::ClaudeCode, json!({"model": "stub-1"}))
    }

    fn agent_on(
        &self,
        name: &str,
        adapter: AdapterKind,
        adapter_config: serde_json::Value,
    ) -> Agent {
        self.db
            .create_agent(NewAgent {
                name: name.to_owned(),
                title: "Engineer".to_owned(),
                reports_to: None,
                adapter,
                adapter_config,
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
            })
            .unwrap()
    }

    fn task(&self, title: &str, assignee: &Agent) -> Task {
        self.engine
            .create_task(
                &self.company.id,
                NewTask {
                    title: title.to_owned(),
                    description: String::new(),
                    status: TaskStatus::Todo,
                    kind: TaskKind::Work,
                    priority: TaskPriority::Medium,
                    project_id: None,
                    assignee_agent_id: Some(assignee.id.clone()),
                    parent_task_id: None,
                    created_by: Actor::User,
                    blocked_by: Vec::new(),
                },
            )
            .unwrap()
    }

    fn budget(
        &self,
        scope: BudgetScope,
        agent_id: Option<&AgentId>,
        limit_e7: i64,
        hard_stop: bool,
        reservation_e7: Option<i64>,
    ) {
        self.engine
            .set_budget(
                &self.company.id,
                BudgetsSetParams {
                    company_id: self.company.id.clone(),
                    scope,
                    agent_id: agent_id.cloned(),
                    limit_e7,
                    warn_percent: Some(80),
                    hard_stop: Some(hard_stop),
                    reservation_e7,
                },
            )
            .unwrap();
    }

    async fn run_at(&self, now: i64) {
        self.engine.tick_at(now).await.unwrap();
        tokio::time::timeout(PATIENCE, self.engine.idle())
            .await
            .expect("runs never finished");
    }

    async fn run_once(&self) {
        self.run_at(now_ms()).await;
    }

    fn runs(&self) -> Vec<Run> {
        let mut runs = self.db.list_runs(&RunFilter::default(), 500).unwrap();
        runs.reverse();
        runs
    }

    fn spec(&self, index: usize) -> RunSpec {
        self.scripted.specs.lock().unwrap()[index].clone()
    }

    fn wake(&self, agent: &Agent, task: Option<&TaskId>) {
        self.db
            .add_wakeup(&agent.id, task, WakeReason::Manual)
            .unwrap();
    }
}

fn drain(events: &mut broadcast::Receiver<Published>) -> Vec<Published> {
    let mut seen = Vec::new();
    while let Ok(published) = events.try_recv() {
        seen.push(published);
    }
    seen
}

fn incident_count(h: &Harness, kind: BudgetIncidentKind) -> usize {
    h.db.list_incidents()
        .unwrap()
        .into_iter()
        .filter(|incident| incident.kind == kind)
        .count()
}

#[tokio::test]
async fn cost_rows_keep_unpriced_tokens_out_of_the_priced_total() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    h.enqueue(priced(10_000_000));
    h.enqueue(unpriced(80, 20));
    h.task("Priced", &ada);
    h.task("Unpriced", &bea);
    h.run_once().await;

    let runs = h.runs();
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[0].cost_e7, Some(10_000_000));
    assert_eq!(runs[1].cost_e7, None);
    assert_eq!(
        (runs[1].input_tokens, runs[1].output_tokens),
        (Some(80), Some(20))
    );

    let path = h.store.company_dir(&h.company.id).join("company.sqlite");
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT model, cost_e7 FROM costs ORDER BY rowid")
        .unwrap();
    let stored: Vec<(Option<String>, Option<i64>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    assert_eq!(
        stored,
        vec![
            (Some("stub-1".into()), Some(10_000_000)),
            (Some("stub-1".into()), None),
        ]
    );

    let rows = h
        .engine
        .cost_summary(
            &h.company.id,
            &CostsSummaryParams {
                company_id: h.company.id.clone(),
                from: None,
                to: None,
                group_by: CostGroup::Agent,
            },
        )
        .unwrap();
    assert_eq!(rows.len(), 2);
    let ada_row = rows
        .iter()
        .find(|row| row.agent_id.as_ref() == Some(&ada.id))
        .unwrap();
    let bea_row = rows
        .iter()
        .find(|row| row.agent_id.as_ref() == Some(&bea.id))
        .unwrap();
    assert_eq!(ada_row.cost_e7, 10_000_000);
    assert_eq!(
        (
            ada_row.unpriced_input_tokens,
            ada_row.unpriced_output_tokens
        ),
        (0, 0)
    );
    assert_eq!(bea_row.cost_e7, 0);
    assert_eq!(
        (
            bea_row.unpriced_input_tokens,
            bea_row.unpriced_output_tokens
        ),
        (80, 20)
    );

    let by_day = h
        .engine
        .cost_summary(
            &h.company.id,
            &CostsSummaryParams {
                company_id: h.company.id.clone(),
                from: None,
                to: None,
                group_by: CostGroup::Day,
            },
        )
        .unwrap();
    assert_eq!(by_day.len(), 1);
    assert!(by_day[0].agent_id.is_none());
    assert_eq!(by_day[0].day.as_ref().map(String::len), Some(10));
    assert_eq!(by_day[0].cost_e7, 10_000_000);
    assert_eq!(
        (
            by_day[0].unpriced_input_tokens,
            by_day[0].unpriced_output_tokens
        ),
        (80, 20)
    );

    let empty = h
        .engine
        .cost_summary(
            &h.company.id,
            &CostsSummaryParams {
                company_id: h.company.id.clone(),
                from: Some(0),
                to: Some(1),
                group_by: CostGroup::Agent,
            },
        )
        .unwrap();
    assert!(empty.is_empty());
    let error = h
        .engine
        .cost_summary(
            &h.company.id,
            &CostsSummaryParams {
                company_id: h.company.id.clone(),
                from: Some(5),
                to: Some(5),
                group_by: CostGroup::Agent,
            },
        )
        .unwrap_err();
    assert!(matches!(error, EngineError::Invalid(_)), "{error}");
}

#[tokio::test]
async fn a_reservation_refuses_the_run_and_leaves_the_wakeup_pending() {
    let h = harness();
    let ada = h.agent("Ada");
    h.budget(BudgetScope::Company, None, 4_000_000, true, None);
    let task = h.task("Wait", &ada);
    h.enqueue(priced(1));
    h.run_once().await;

    assert!(h.runs().is_empty());
    let ada = h.db.get_agent(&ada.id).unwrap();
    assert!(ada.budget_blocked);
    assert_eq!(ada.hold_reason.as_deref(), Some("monthly budget reached"));
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Blocked), 1);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Warning), 0);

    let error = h
        .engine
        .run_now(&h.company.id, &ada.id, Some(&task.id))
        .unwrap_err();
    assert!(
        matches!(error, EngineError::BudgetExceeded(ref message) if message == "monthly budget reached"),
        "{error}"
    );
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);

    h.run_once().await;
    assert_eq!(incident_count(&h, BudgetIncidentKind::Blocked), 1);
    assert!(h.runs().is_empty());

    let budget = &h.engine.list_budgets(&h.company.id).unwrap()[0];
    h.engine.delete_budget(&h.company.id, &budget.id).unwrap();
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);
    assert!(!h.db.get_agent(&ada.id).unwrap().budget_blocked);
}

#[tokio::test]
async fn a_warning_fires_once_and_the_current_run_finishes_past_a_hard_stop() {
    let h = harness();
    let ada = h.agent("Ada");
    h.budget(BudgetScope::Company, None, 10_000_000, false, Some(0));
    h.enqueue(priced(9_000_000));
    h.task("First", &ada);
    let mut events = h.engine.subscribe();
    h.run_once().await;
    assert_eq!(h.runs()[0].status, RunStatus::Succeeded);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Warning), 1);
    assert!(!h.db.get_agent(&ada.id).unwrap().budget_blocked);
    assert!(
        drain(&mut events)
            .iter()
            .any(|published| matches!(published.event, Event::BudgetIncident { .. }))
    );

    h.enqueue(priced(9_000_000));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Warning), 1);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 0);

    h.enqueue(succeeded(vec![]));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(
        h.runs().len(),
        2,
        "spend plus a zero reservation is over the limit"
    );
    assert!(h.db.get_agent(&ada.id).unwrap().budget_blocked);
}

#[tokio::test]
async fn hard_stop_blocks_the_next_run_until_the_limit_is_raised_or_the_month_turns() {
    let h = harness();
    let ada = h.agent("Ada");
    h.budget(BudgetScope::Agent, Some(&ada.id), 10_000_000, true, Some(0));
    h.enqueue(priced(15_000_000));
    h.task("Cross", &ada);
    h.run_once().await;
    assert_eq!(h.runs()[0].status, RunStatus::Succeeded);
    assert!(h.db.get_agent(&ada.id).unwrap().budget_blocked);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 1);

    h.enqueue(succeeded(vec![]));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);

    h.budget(BudgetScope::Agent, Some(&ada.id), 50_000_000, true, Some(0));
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
    assert!(!h.db.get_agent(&ada.id).unwrap().budget_blocked);

    h.enqueue(priced(60_000_000));
    h.wake(&ada, None);
    h.run_once().await;
    assert!(h.db.get_agent(&ada.id).unwrap().budget_blocked);
    h.enqueue(succeeded(vec![]));
    h.wake(&ada, None);
    let later = now_ms() + 32 * DAY_MS;
    h.run_at(later).await;
    assert_eq!(h.runs().len(), 4, "a new month has no priced spend");
    assert!(!h.db.get_agent(&ada.id).unwrap().budget_blocked);
}

#[tokio::test]
async fn unpriced_usage_does_not_count_and_both_budget_scopes_apply() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    h.budget(BudgetScope::Company, None, 1_000_000, true, Some(0));
    h.enqueue(unpriced(1_000_000, 1_000_000));
    h.task("Free", &ada);
    h.run_once().await;
    assert!(!h.db.get_agent(&ada.id).unwrap().budget_blocked);
    h.enqueue(succeeded(vec![]));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);

    let loose = h.engine.list_budgets(&h.company.id).unwrap();
    h.engine.delete_budget(&h.company.id, &loose[0].id).unwrap();
    h.budget(BudgetScope::Company, None, 5_000_000, false, Some(0));
    h.budget(
        BudgetScope::Agent,
        Some(&ada.id),
        100_000_000,
        false,
        Some(0),
    );
    h.enqueue(priced(6_000_000));
    h.wake(&ada, None);
    h.run_once().await;
    h.enqueue(succeeded(vec![]));
    h.wake(&ada, None);
    h.wake(&bea, None);
    h.run_once().await;
    assert!(h.db.get_agent(&ada.id).unwrap().budget_blocked);
    assert!(
        h.db.get_agent(&bea.id).unwrap().budget_blocked,
        "company spend covers every agent"
    );
    assert_eq!(
        h.runs().iter().filter(|run| run.agent_id == bea.id).count(),
        0
    );

    h.budget(BudgetScope::Company, None, 100_000_000, false, Some(0));
    h.budget(BudgetScope::Agent, Some(&ada.id), 5_000_000, false, Some(0));
    h.run_once().await;
    assert!(!h.db.get_agent(&bea.id).unwrap().budget_blocked);
    assert_eq!(
        h.runs().iter().filter(|run| run.agent_id == bea.id).count(),
        1
    );
    assert!(
        h.db.get_agent(&ada.id).unwrap().budget_blocked,
        "Ada's own budget still refuses"
    );
}

#[tokio::test]
async fn a_full_usage_window_holds_only_that_adapter_until_it_resets() {
    let h = harness();
    let other = h.store.create_company("Other").unwrap();
    let claude = h.agent("Claude");
    let codex = h.agent_on("Codex", AdapterKind::Codex, json!({}));
    let reset = now_ms() + 60 * 60 * 1000;
    h.enqueue(succeeded(vec![
        RunEvent::UsageWindow {
            label: "five_hour".into(),
            used_pct: 100.0,
            resets_at: Some(reset - 1_000),
        },
        RunEvent::UsageWindow {
            label: "seven_day".into(),
            used_pct: 100.0,
            resets_at: Some(reset),
        },
    ]));
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 10.0,
        resets_at: Some(reset),
    }]));
    h.task("Claude task", &claude);
    h.task("Codex task", &codex);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);

    let windows = h.engine.list_usage_windows().unwrap();
    assert_eq!(windows.len(), 3);
    assert!(windows.iter().any(|window| {
        window.adapter == AdapterKind::ClaudeCode
            && window.label == "seven_day"
            && window.used_pct == 100.0
    }));

    let mut events = h.engine.subscribe();
    h.enqueue(succeeded(vec![]));
    h.wake(&claude, None);
    h.wake(&codex, None);
    h.run_once().await;
    let claude = h.db.get_agent(&claude.id).unwrap();
    assert_eq!(claude.usage_limited_until, Some(reset));
    assert_eq!(
        claude.hold_reason.as_deref(),
        Some("subscription usage is full")
    );
    assert!(!h.db.get_agent(&codex.id).unwrap().budget_blocked);
    assert!(
        h.db.get_agent(&codex.id)
            .unwrap()
            .usage_limited_until
            .is_none()
    );
    assert_eq!(
        h.runs()
            .iter()
            .filter(|run| run.agent_id == claude.id)
            .count(),
        1
    );
    assert_eq!(
        h.runs()
            .iter()
            .filter(|run| run.agent_id == codex.id)
            .count(),
        2
    );

    let limited: Vec<_> = drain(&mut events)
        .into_iter()
        .filter(|published| matches!(published.event, Event::UsageLimited { .. }))
        .collect();
    assert_eq!(limited.len(), 2, "every company hears the limit");
    assert!(
        limited
            .iter()
            .any(|published| published.company_id == h.company.id)
    );
    assert!(
        limited
            .iter()
            .any(|published| published.company_id == other.id)
    );
    match &limited[0].event {
        Event::UsageLimited {
            adapter,
            label,
            used_pct,
            resets_at,
        } => {
            assert_eq!(*adapter, AdapterKind::ClaudeCode);
            assert_eq!(label, "seven_day");
            assert_eq!(*used_pct, 100.0);
            assert_eq!(*resets_at, Some(reset));
        }
        other => panic!("expected usage.limited, got {other:?}"),
    }

    h.enqueue(succeeded(vec![]));
    h.run_at(reset).await;
    let claude = h.db.get_agent(&claude.id).unwrap();
    assert!(claude.usage_limited_until.is_none());
    assert_eq!(
        h.runs()
            .iter()
            .filter(|run| run.agent_id == claude.id)
            .count(),
        2
    );
    assert!(
        drain(&mut events)
            .iter()
            .any(|published| matches!(published.event, Event::UsageCleared { .. }))
    );
}

#[tokio::test]
async fn a_window_with_no_reset_holds_until_a_later_observation_is_under_full() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 100.0,
        resets_at: None,
    }]));
    h.task("Held", &ada);
    h.run_once().await;
    h.wake(&ada, None);
    h.run_at(now_ms() + 32 * DAY_MS).await;
    assert_eq!(
        h.db.get_agent(&ada.id).unwrap().usage_limited_until,
        Some(i64::MAX)
    );
    assert_eq!(h.runs().len(), 1);

    h.store
        .upsert_usage_window(AdapterKind::ClaudeCode, "five_hour", 40.0, None, now_ms())
        .unwrap();
    h.enqueue(succeeded(vec![]));
    h.run_once().await;
    assert!(
        h.db.get_agent(&ada.id)
            .unwrap()
            .usage_limited_until
            .is_none()
    );
    assert_eq!(h.runs().len(), 2);
}

#[tokio::test]
async fn deciding_an_approval_wakes_the_agent_once_with_the_decision_in_the_prompt() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![]));
    let task = h.task("Ship it", &ada);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();

    let approval = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: ada.id.clone(),
                run_id: run_id.clone(),
                task_id: Some(task.id.clone()),
                title: "Ship it".into(),
                details: "Deploy the change.".into(),
                kind: Some("plan".into()),
            },
        )
        .unwrap();
    assert!(approval.blocked_task);
    assert_eq!(h.db.get_task(&task.id).unwrap().status, TaskStatus::Blocked);
    let second = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: ada.id.clone(),
                run_id: run_id.clone(),
                task_id: Some(task.id.clone()),
                title: "Already blocked".into(),
                details: "This one did not block the task.".into(),
                kind: Some("plan".into()),
            },
        )
        .unwrap();
    assert!(!second.blocked_task);

    h.wake(&ada, Some(&task.id));
    h.engine
        .decide_approval(
            &h.company.id,
            &second.id,
            zerohead_core::ApprovalDecision::Rejected,
            Some("not yet"),
        )
        .unwrap();
    assert_eq!(
        h.db.get_task(&task.id).unwrap().status,
        TaskStatus::Blocked,
        "deciding a request that did not block the task leaves it blocked"
    );
    h.engine
        .decide_approval(
            &h.company.id,
            &approval.id,
            zerohead_core::ApprovalDecision::Approved,
            Some("looks good"),
        )
        .unwrap();
    assert_eq!(h.db.get_task(&task.id).unwrap().status, TaskStatus::Todo);
    let pending = h.db.pending_wakeups().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        pending[0].reason,
        WakeReason::Manual,
        "the approval wakeup collapsed"
    );

    h.enqueue(succeeded(vec![]));
    h.run_once().await;
    let prompt = h.spec(1).prompt;
    assert!(prompt.contains("## Approval decisions"), "{prompt}");
    assert!(
        prompt.contains("The owner rejected \"Already blocked\" (plan)."),
        "{prompt}"
    );
    assert!(prompt.contains("Reason: not yet"), "{prompt}");
    assert!(
        prompt.contains("The owner approved \"Ship it\" (plan)."),
        "{prompt}"
    );
    assert!(prompt.contains("Reason: looks good"), "{prompt}");
    assert_eq!(h.runs().len(), 2);

    h.enqueue(succeeded(vec![]));
    h.wake(&ada, Some(&task.id));
    h.run_once().await;
    assert!(
        !h.spec(2).prompt.contains("## Approval decisions"),
        "a decision is shown once"
    );
}

#[tokio::test]
async fn an_agent_cannot_leave_more_than_five_approvals_waiting() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![]));
    let task = h.task("Ask", &ada);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();
    for number in 1..=5 {
        h.engine
            .request_approval(
                &h.company.id,
                ApprovalAsk {
                    agent_id: ada.id.clone(),
                    run_id: run_id.clone(),
                    task_id: Some(task.id.clone()),
                    title: format!("Ask {number}"),
                    details: "details".into(),
                    kind: None,
                },
            )
            .unwrap();
    }
    let error = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: ada.id.clone(),
                run_id,
                task_id: Some(task.id.clone()),
                title: "Ask 6".into(),
                details: "details".into(),
                kind: None,
            },
        )
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("this agent already has 5 approvals waiting"),
        "{error}"
    );
    assert_eq!(
        h.engine
            .list_approvals(
                &h.company.id,
                Some(zerohead_core::ApprovalStatus::Pending),
                50
            )
            .unwrap()
            .len(),
        5
    );
}
