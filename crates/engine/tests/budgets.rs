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
    Actor, AdapterKind, Agent, AgentHold, AgentId, AgentTrust, BudgetIncidentKind, BudgetScope,
    BudgetsSetParams, Company, CostGroup, CostId, CostsSummaryParams, Event, InboxItem,
    InboxItemKind, Run, RunEvent, RunId, RunOutcome, RunStatus, SPEND_FAULT_HOLD_REASON, Task,
    TaskId, TaskKind, TaskPriority, TaskStatus, WakeReason, now_ms,
};
use zerohead_engine::{ApprovalAsk, Engine, EngineConfig, EngineError, Published};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_store::{CompanyDb, NewAgent, NewTask, RunFilter, Store};

const PATIENCE: Duration = Duration::from_secs(30);
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// What one run plays, and the gate that holds it open after it starts, when it has one.
type Script = (Vec<RunEvent>, Option<Arc<tokio::sync::Semaphore>>);

struct Scripted {
    queue: Mutex<VecDeque<Script>>,
    specs: Mutex<Vec<RunSpec>>,
    /// How many of the next starts fail, as a missing binary would.
    failing_starts: Mutex<usize>,
}

#[async_trait]
impl AgentAdapter for Scripted {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        {
            let mut failing = self.failing_starts.lock().unwrap();
            if *failing > 0 {
                *failing -= 1;
                return Err(RunnerError::InvalidConfig("the binary is missing".into()));
            }
        }
        self.specs.lock().unwrap().push(spec);
        let (script, gate) = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| (succeeded(vec![]), None));
        let (sender, events) = tokio::sync::mpsc::channel(32);
        tokio::spawn(async move {
            for (index, event) in script.into_iter().enumerate() {
                // A gated run reports that it started, then waits for the test to let it go.
                if index == 1
                    && let Some(gate) = &gate
                {
                    gate.acquire().await.unwrap().forget();
                }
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

fn engine_on(store: Arc<Store>, scripted: &Arc<Scripted>) -> Engine {
    let adapter = scripted.clone();
    Engine::new(
        store,
        EngineConfig {
            mcp_url: Some("http://127.0.0.1:9/mcp".into()),
            max_runs: 4,
            runs_per_hour: 100,
            require_connected_harness: false,
            adapters: Arc::new(move |_| Ok(adapter.clone() as Arc<dyn AgentAdapter>)),
            ..EngineConfig::default()
        },
    )
}

fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let company = store.create_company("Acme").unwrap();
    let db = store.company(&company.id).unwrap();
    let scripted = Arc::new(Scripted {
        queue: Mutex::default(),
        specs: Mutex::default(),
        failing_starts: Mutex::new(0),
    });
    let engine = engine_on(store.clone(), &scripted);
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
        self.scripted
            .queue
            .lock()
            .unwrap()
            .push_back((script, None));
    }

    /// Like `enqueue`, but the run stays in progress until the returned gate gets a permit.
    fn enqueue_gated(&self, script: Vec<RunEvent>) -> Arc<tokio::sync::Semaphore> {
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        self.scripted
            .queue
            .lock()
            .unwrap()
            .push_back((script, Some(gate.clone())));
        gate
    }

    fn fail_next_start(&self) {
        *self.scripted.failing_starts.lock().unwrap() += 1;
    }

    /// Runs one scheduler pass without waiting for the runs it starts.
    async fn tick_only(&self) {
        self.engine.tick_at(now_ms()).await.unwrap();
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
                paused: false,
                independent: false,
                project_ids: vec![],
                default_project_id: None,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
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
                    assignee_team_id: None,
                    parent_task_id: None,
                    created_by: Actor::User,
                    blocked_by: Vec::new(),
                    workspace_mode: None,
                    model_override: None,
                    effort_override: None,
                    model_override_set_by: None,
                    inherit_default_project: true,
                    invoked_skill_path: None,
                    invocation: None,
                },
            )
            .unwrap()
    }

    /// Gives `task` an open subtask, so a run that succeeds leaves it open (`plan/05` §7): these
    /// tests ask for an approval on the task after its run has ended.
    fn keep_open(&self, task: &Task) {
        self.db
            .create_task(NewTask {
                title: "Still open".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                assignee_agent_id: None,
                assignee_team_id: None,
                parent_task_id: Some(task.id.clone()),
                created_by: Actor::User,
                blocked_by: Vec::new(),
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
    }

    fn budget(
        &self,
        scope: BudgetScope,
        agent_id: Option<&AgentId>,
        limit_e7: i64,
        hard_stop: bool,
        reservation_e7: Option<i64>,
    ) -> zerohead_core::Budget {
        self.engine
            .set_budget(
                &self.company.id,
                BudgetsSetParams {
                    company_id: self.company.id.clone(),
                    scope,
                    agent_id: agent_id.cloned(),
                    team_id: None,
                    limit_e7,
                    warn_percent: Some(80),
                    hard_stop: Some(hard_stop),
                    reservation_e7,
                },
            )
            .unwrap()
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
    // Two agents run at once, so the insertion order is not fixed.
    let mut stored: Vec<(Option<String>, Option<i64>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    stored.sort_by_key(|(_, cost)| std::cmp::Reverse(*cost));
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
async fn a_warning_fires_once_and_a_budget_without_hard_stop_never_blocks() {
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
    assert_eq!(incident_count(&h, BudgetIncidentKind::Warning), 1, "once");
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 0);

    // Spend is now past the limit, but a budget with hard stop off only warns.
    h.enqueue(succeeded(vec![]));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 3);
    assert!(!h.db.get_agent(&ada.id).unwrap().budget_blocked);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Blocked), 0);
}

#[tokio::test]
async fn the_current_run_finishes_past_a_hard_stop_and_the_next_one_does_not_start() {
    let h = harness();
    let ada = h.agent("Ada");
    h.budget(BudgetScope::Company, None, 10_000_000, true, Some(0));
    h.enqueue(priced(9_000_000));
    h.task("First", &ada);
    h.run_once().await;
    assert_eq!(incident_count(&h, BudgetIncidentKind::Warning), 1);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 0);
    assert!(!h.db.get_agent(&ada.id).unwrap().budget_blocked);

    // Spend 9M, reservation 0: this run starts, crosses the limit, and finishes.
    h.enqueue(priced(9_000_000));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
    assert_eq!(h.runs()[1].status, RunStatus::Succeeded);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Warning), 1);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 1);
    assert!(h.db.get_agent(&ada.id).unwrap().budget_blocked);

    h.enqueue(succeeded(vec![]));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2, "the hard stop blocks the next run");
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);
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
    h.budget(BudgetScope::Company, None, 5_000_000, true, Some(0));
    h.budget(
        BudgetScope::Agent,
        Some(&ada.id),
        100_000_000,
        true,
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

    h.budget(BudgetScope::Company, None, 100_000_000, true, Some(0));
    h.budget(BudgetScope::Agent, Some(&ada.id), 5_000_000, true, Some(0));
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
async fn a_full_window_with_no_reset_time_holds_for_one_hour() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 100.0,
        resets_at: None,
    }]));
    h.task("Held", &ada);
    h.run_once().await;
    let observed = h.engine.list_usage_windows().unwrap()[0].observed_at;
    let hour = 60 * 60 * 1000;

    h.wake(&ada, None);
    h.run_at(observed + hour / 2).await;
    assert_eq!(
        h.db.get_agent(&ada.id).unwrap().usage_limited_until,
        Some(observed + hour)
    );
    assert_eq!(h.runs().len(), 1);

    h.enqueue(succeeded(vec![]));
    h.run_at(observed + hour + 1).await;
    assert!(
        h.db.get_agent(&ada.id)
            .unwrap()
            .usage_limited_until
            .is_none()
    );
    assert_eq!(h.runs().len(), 2, "the hold ends without a new observation");
}

#[tokio::test]
async fn deciding_an_approval_wakes_the_agent_once_with_the_decision_in_the_prompt() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![]));
    let task = h.task("Ship it", &ada);
    h.keep_open(&task);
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
        prompt.contains("The owner rejected a request you made."),
        "{prompt}"
    );
    assert!(prompt.contains("\n> Already blocked (plan)\n"), "{prompt}");
    assert!(prompt.contains("Reason: not yet"), "{prompt}");
    assert!(
        prompt.contains("The owner approved a request you made."),
        "{prompt}"
    );
    assert!(prompt.contains("\n> Ship it (plan)\n"), "{prompt}");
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

fn company_sql(h: &Harness, sql: &str) {
    let path = h.store.company_dir(&h.company.id).join("company.sqlite");
    Connection::open(path).unwrap().execute_batch(sql).unwrap();
}

#[tokio::test]
async fn a_budget_check_that_cannot_be_made_starts_no_run() {
    let h = harness();
    let ada = h.agent("Ada");
    let task = h.task("Held back", &ada);
    company_sql(&h, "ALTER TABLE budgets RENAME TO budgets_gone");

    h.run_once().await;
    assert!(h.runs().is_empty(), "no budget table, no run");
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);
    assert!(
        h.engine
            .run_now(&h.company.id, &ada.id, Some(&task.id))
            .is_err(),
        "run_now fails when the check fails"
    );
    h.run_once().await;
    assert!(h.runs().is_empty());

    company_sql(&h, "ALTER TABLE budgets_gone RENAME TO budgets");
    h.run_once().await;
    assert_eq!(h.runs().len(), 1, "the run starts once the check works");
}

#[tokio::test]
async fn a_cost_table_that_cannot_be_read_starts_no_run() {
    let h = harness();
    let ada = h.agent("Ada");
    h.budget(BudgetScope::Company, None, 1_000_000_000, true, None);
    h.task("Held back", &ada);
    company_sql(&h, "ALTER TABLE costs RENAME TO costs_gone");

    h.run_once().await;
    assert!(h.runs().is_empty(), "spend cannot be read, so no run");
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);

    company_sql(&h, "ALTER TABLE costs_gone RENAME TO costs");
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);
}

#[tokio::test]
async fn unreadable_subscription_usage_starts_no_run_for_any_company() {
    let h = harness();
    let ada = h.agent("Ada");
    h.task("Held back", &ada);
    let path = h._dir.path().join("instance.sqlite");
    let instance = Connection::open(path).unwrap();
    instance
        .execute_batch("ALTER TABLE usage_windows RENAME TO usage_windows_gone")
        .unwrap();

    h.run_once().await;
    assert!(h.runs().is_empty(), "usage cannot be read, so no run");
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);

    instance
        .execute_batch("ALTER TABLE usage_windows_gone RENAME TO usage_windows")
        .unwrap();
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);
}

#[tokio::test]
async fn a_usage_that_cannot_be_recorded_does_not_start_another_run() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(priced(1));
    h.task("First", &ada);
    // The cost insert fails for this run's Usage event; reads of spend still work.
    company_sql(
        &h,
        "CREATE TRIGGER no_costs BEFORE INSERT ON costs BEGIN SELECT RAISE(ABORT, 'full'); END",
    );
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);
    assert!(h.db.get_agent(&ada.id).unwrap().budget_blocked);

    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(
        h.runs().len(),
        1,
        "the agent stays blocked on the next tick"
    );
}

#[tokio::test]
async fn a_decision_stands_when_memory_cannot_be_written() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![]));
    let task = h.task("Ship it", &ada);
    h.keep_open(&task);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();
    h.engine
        .set_memory_git_for_test(&h.company.id, "/nonexistent/git");

    let approval = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: ada.id.clone(),
                run_id,
                task_id: Some(task.id.clone()),
                title: "Ship it".into(),
                details: "Deploy.".into(),
                kind: None,
            },
        )
        .unwrap();
    let mut events = h.engine.subscribe();
    let decided = h
        .engine
        .decide_approval(
            &h.company.id,
            &approval.id,
            zerohead_core::ApprovalDecision::Approved,
            None,
        )
        .expect("memory failing must not fail the decision");
    assert_eq!(decided.status, zerohead_core::ApprovalStatus::Approved);
    assert_eq!(h.db.get_task(&task.id).unwrap().status, TaskStatus::Todo);
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);
    let seen = drain(&mut events);
    assert!(
        seen.iter()
            .any(|published| matches!(published.event, Event::ApprovalDecided { .. }))
    );
    assert!(
        !seen
            .iter()
            .any(|published| matches!(published.event, Event::MemoryChanged { .. }))
    );
}

#[tokio::test]
async fn approval_text_is_kept_to_one_short_line() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![]));
    h.task("Ask", &ada);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();
    let ask = |title: &str, kind: Option<&str>, details: String| ApprovalAsk {
        agent_id: ada.id.clone(),
        run_id: run_id.clone(),
        task_id: None,
        title: title.into(),
        details,
        kind: kind.map(str::to_owned),
    };
    let approval = h
        .engine
        .request_approval(
            &h.company.id,
            ask("  Spend\n## $50  ", Some("spend\nplan"), "d".into()),
        )
        .unwrap();
    assert_eq!(approval.title, "Spend ## $50");
    assert_eq!(approval.kind, "spend plan");
    assert!(!approval.blocked_task, "no task, nothing to block");
    assert!(matches!(
        h.engine
            .decide_approval(
                &h.company.id,
                &approval.id,
                zerohead_core::ApprovalDecision::Rejected,
                Some(&"r".repeat(2_001)),
            )
            .unwrap_err(),
        EngineError::Invalid(_)
    ));
    assert_eq!(
        h.engine
            .get_approval(&h.company.id, &approval.id)
            .unwrap()
            .status,
        zerohead_core::ApprovalStatus::Pending,
        "a refused decision changes nothing"
    );
    for bad in [
        ask("   ", None, "d".into()),
        ask(&"t".repeat(201), None, "d".into()),
        ask("t", Some(&"k".repeat(51)), "d".into()),
        ask("t", None, "d".repeat(20_001)),
    ] {
        assert!(matches!(
            h.engine.request_approval(&h.company.id, bad).unwrap_err(),
            EngineError::Invalid(_)
        ));
    }
}

// ---- Fix round 1: reservations of runs in progress, estimates, spend faults, and the rest ----

fn ended(outcome: RunOutcome, error: Option<&str>) -> Vec<RunEvent> {
    vec![
        RunEvent::Started { pid: 1_000_000_002 },
        RunEvent::Finished {
            outcome,
            exit_code: None,
            result_text: None,
            error: error.map(str::to_owned),
        },
    ]
}

/// `(cost_e7, estimate)` for every cost row, oldest first.
fn cost_rows(h: &Harness) -> Vec<(Option<i64>, i64)> {
    let path = h.store.company_dir(&h.company.id).join("company.sqlite");
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT cost_e7, estimate FROM costs ORDER BY rowid")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
}

fn instance_sql(h: &Harness, sql: &str) {
    let path = h._dir.path().join("instance.sqlite");
    Connection::open(path).unwrap().execute_batch(sql).unwrap();
}

fn summary(h: &Harness) -> Vec<zerohead_core::CostSummaryRow> {
    h.engine
        .cost_summary(
            &h.company.id,
            &CostsSummaryParams {
                company_id: h.company.id.clone(),
                from: None,
                to: None,
                group_by: CostGroup::Agent,
            },
        )
        .unwrap()
}

#[tokio::test]
async fn two_runs_that_fit_alone_but_not_together_do_not_start_together() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    // $0.80 with the default $0.50 reservation: each run fits alone, two do not.
    h.budget(BudgetScope::Company, None, 8_000_000, true, None);
    h.enqueue(priced(7_000_000));
    h.enqueue(priced(7_000_000));
    h.task("A", &ada);
    h.task("B", &bea);

    h.run_once().await;
    assert_eq!(h.runs().len(), 1, "exactly one starts");
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);
    assert_eq!(
        incident_count(&h, BudgetIncidentKind::Blocked),
        0,
        "waiting for a running run is not a block"
    );

    // The first run spent $0.70, so the limit no longer allows the second.
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);
    assert!(h.db.get_agent(&bea.id).unwrap().budget_blocked);
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);
}

#[tokio::test]
async fn the_second_run_starts_after_the_first_finished_when_the_limit_allows() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    h.budget(BudgetScope::Company, None, 8_000_000, true, None);
    h.enqueue(priced(1_000_000));
    h.enqueue(priced(1_000_000));
    h.task("A", &ada);
    h.task("B", &bea);

    h.run_once().await;
    assert_eq!(h.runs().len(), 1, "the second waits for the first");
    h.run_once().await;
    assert_eq!(h.runs().len(), 2, "$0.10 spent leaves room for the second");
}

#[tokio::test]
async fn a_run_still_going_keeps_its_reservation_on_later_passes() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    h.budget(BudgetScope::Company, None, 8_000_000, true, None);
    let gate = h.enqueue_gated(priced(1_000_000));
    h.enqueue(priced(1_000_000));
    h.task("A", &ada);
    h.tick_only().await;
    assert_eq!(h.scripted.specs.lock().unwrap().len(), 1);

    h.task("B", &bea);
    h.tick_only().await;
    h.tick_only().await;
    assert_eq!(
        h.scripted.specs.lock().unwrap().len(),
        1,
        "Ada's run is not over, so Bea's would not fit beside it"
    );

    gate.add_permits(1);
    tokio::time::timeout(PATIENCE, h.engine.idle())
        .await
        .unwrap();
    h.run_once().await;
    assert_eq!(h.scripted.specs.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn a_run_that_times_out_without_usage_still_counts_against_the_budget() {
    let h = harness();
    let ada = h.agent("Ada");
    // $1.00 limit, $0.50 reservation: two silent runs reach the limit.
    h.budget(BudgetScope::Company, None, 10_000_000, true, None);
    for _ in 0..3 {
        h.enqueue(ended(RunOutcome::TimedOut, Some("timed out")));
    }
    h.task("Long", &ada);
    h.run_once().await;
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2, "the third run does not start");
    assert!(h.db.get_agent(&ada.id).unwrap().budget_blocked);
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 1);
}

#[tokio::test]
async fn an_estimate_is_stored_and_reported_apart_from_priced_spend() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    h.budget(
        BudgetScope::Company,
        None,
        1_000_000_000,
        true,
        Some(5_000_000),
    );
    h.budget(
        BudgetScope::Agent,
        Some(&ada.id),
        1_000_000_000,
        true,
        Some(8_000_000),
    );
    h.enqueue(ended(RunOutcome::Failed, Some("boom")));
    h.enqueue(ended(RunOutcome::Cancelled, None));
    h.enqueue(priced(3_000_000));
    h.enqueue(unpriced(40, 10));
    h.task("A", &ada);
    h.task("B", &bea);
    h.run_once().await;
    h.wake(&bea, None);
    h.run_once().await;
    h.wake(&bea, None);
    h.run_once().await;

    let rows = cost_rows(&h);
    let estimates: Vec<_> = rows.iter().filter(|(_, estimate)| *estimate == 1).collect();
    assert_eq!(estimates.len(), 2, "{rows:?}");
    assert!(
        estimates.iter().any(|(cost, _)| *cost == Some(8_000_000)),
        "the largest reservation that applies to Ada: {rows:?}"
    );
    assert!(
        estimates.iter().any(|(cost, _)| *cost == Some(5_000_000)),
        "Bea has only the company budget: {rows:?}"
    );
    assert!(rows.contains(&(Some(3_000_000), 0)), "{rows:?}");
    assert!(
        rows.contains(&(None, 0)),
        "unpriced stays unpriced: {rows:?}"
    );

    let by_agent = summary(&h);
    let ada_row = by_agent
        .iter()
        .find(|row| row.agent_id.as_ref() == Some(&ada.id))
        .unwrap();
    let bea_row = by_agent
        .iter()
        .find(|row| row.agent_id.as_ref() == Some(&bea.id))
        .unwrap();
    assert_eq!((ada_row.cost_e7, ada_row.estimated_cost_e7), (0, 8_000_000));
    assert_eq!(
        (bea_row.cost_e7, bea_row.estimated_cost_e7),
        (3_000_000, 5_000_000)
    );
    assert_eq!(
        (
            bea_row.unpriced_input_tokens,
            bea_row.unpriced_output_tokens
        ),
        (40, 10)
    );
}

#[tokio::test]
async fn nothing_is_charged_without_a_reservation_or_for_a_run_that_never_started() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(ended(RunOutcome::TimedOut, Some("timed out")));
    h.task("No budget", &ada);
    h.run_once().await;
    assert!(cost_rows(&h).is_empty(), "no budget applies");

    h.budget(BudgetScope::Company, None, 1_000_000_000, true, Some(0));
    h.enqueue(ended(RunOutcome::TimedOut, Some("timed out")));
    h.wake(&ada, None);
    h.run_once().await;
    assert!(
        cost_rows(&h).is_empty(),
        "a reservation of zero charges nothing"
    );

    h.budget(
        BudgetScope::Company,
        None,
        1_000_000_000,
        true,
        Some(5_000_000),
    );
    h.fail_next_start();
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 3);
    assert_eq!(h.runs()[2].status, RunStatus::Failed);
    assert!(
        cost_rows(&h).is_empty(),
        "an agent that never started spent nothing"
    );
}

#[tokio::test]
async fn a_run_lost_in_a_crash_is_charged_once_when_the_server_restarts() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    let cat = h.agent("Cat");
    h.budget(
        BudgetScope::Company,
        None,
        1_000_000_000,
        true,
        Some(5_000_000),
    );
    let claim = |agent: &Agent| {
        h.db.add_wakeup(&agent.id, None, WakeReason::Manual)
            .unwrap();
        let wakeup =
            h.db.pending_wakeups()
                .unwrap()
                .into_iter()
                .find(|wakeup| wakeup.agent_id == agent.id)
                .unwrap();
        h.db.claim_wakeup(&wakeup).unwrap().unwrap()
    };
    let lost = claim(&ada);
    h.db.mark_run_running(&lost.id).unwrap();
    // Reported usage without a price before the crash: nothing to estimate.
    let reported = claim(&bea);
    h.db.mark_run_running(&reported.id).unwrap();
    h.db.insert_cost(&zerohead_store::NewCost {
        run_id: &reported.id,
        agent_id: &bea.id,
        adapter: AdapterKind::ClaudeCode,
        model: None,
        input_tokens: 5,
        output_tokens: 5,
        cost_e7: None,
    })
    .unwrap();
    // Queued, never started.
    let _queued = claim(&cat);

    h.engine.recover().unwrap();
    assert_eq!(cost_rows(&h), vec![(None, 0), (Some(5_000_000), 1)]);
    let stored: String =
        Connection::open(h.store.company_dir(&h.company.id).join("company.sqlite"))
            .unwrap()
            .query_row("SELECT run_id FROM costs WHERE estimate = 1", [], |row| {
                row.get(0)
            })
            .unwrap();
    assert_eq!(stored, lost.id.to_string());

    h.engine.recover().unwrap();
    assert_eq!(
        cost_rows(&h).len(),
        2,
        "recovering again charges nothing more"
    );
}

#[tokio::test]
async fn a_failed_update_of_the_runs_totals_still_records_the_cost_and_raises_the_fault() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(priced(12_000_000));
    h.task("Spend", &ada);
    company_sql(
        &h,
        "CREATE TRIGGER no_totals BEFORE UPDATE OF input_tokens ON runs
         BEGIN SELECT RAISE(ABORT, 'database is busy'); END",
    );
    let mut events = h.engine.subscribe();
    h.run_once().await;

    assert_eq!(
        cost_rows(&h),
        vec![(Some(12_000_000), 0)],
        "the cost record exists"
    );
    let fault = h
        .engine
        .spend_fault(&h.company.id)
        .unwrap()
        .expect("a fault");
    assert!(fault.detail.contains("usage totals"), "{}", fault.detail);
    assert_eq!(fault.run_id.as_ref(), Some(&h.runs()[0].id));
    assert_eq!(
        drain(&mut events)
            .iter()
            .filter(|published| matches!(published.event, Event::BudgetFaultRaised { .. }))
            .count(),
        1
    );
}

fn failing_costs(h: &Harness) {
    company_sql(
        h,
        "CREATE TRIGGER no_costs BEFORE INSERT ON costs BEGIN SELECT RAISE(ABORT, 'disk full'); END",
    );
}

fn other_company(h: &Harness) -> (Company, Arc<CompanyDb>, Agent) {
    let company = h.store.create_company("Other").unwrap();
    let db = h.store.company(&company.id).unwrap();
    let agent = db
        .create_agent(NewAgent {
            name: "Zed".into(),
            title: "Engineer".into(),
            reports_to: None,
            adapter: AdapterKind::ClaudeCode,
            adapter_config: json!({"model": "stub-1"}),
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            instructions: String::new(),
            paused: false,
            independent: false,
            project_ids: vec![],
            default_project_id: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
        })
        .unwrap();
    (company, db, agent)
}

#[tokio::test]
async fn a_spend_fault_holds_only_its_own_company_and_needs_the_owner() {
    let h = harness();
    let (other, other_db, zed) = other_company(&h);
    let ada = h.agent("Ada");
    // Two failing reports in one run: one fault, one event.
    h.enqueue(succeeded(vec![
        RunEvent::Usage {
            input_tokens: 1,
            output_tokens: 1,
            cost_e7: Some(1),
        },
        RunEvent::Usage {
            input_tokens: 1,
            output_tokens: 1,
            cost_e7: Some(1),
        },
    ]));
    h.task("First", &ada);
    failing_costs(&h);
    let mut events = h.engine.subscribe();
    h.run_once().await;

    let fault = h
        .engine
        .spend_fault(&h.company.id)
        .unwrap()
        .expect("a fault");
    assert!(
        fault.detail.contains("could not record the cost"),
        "{}",
        fault.detail
    );
    assert!(h.engine.spend_fault(&other.id).unwrap().is_none());
    let seen = drain(&mut events);
    let raised: Vec<_> = seen
        .iter()
        .filter(|published| matches!(published.event, Event::BudgetFaultRaised { .. }))
        .collect();
    assert_eq!(raised.len(), 1, "announced once");
    assert_eq!(raised[0].company_id, h.company.id);
    let held = h.db.get_agent(&ada.id).unwrap();
    assert!(held.budget_blocked);
    assert_eq!(held.hold_reason.as_deref(), Some(SPEND_FAULT_HOLD_REASON));

    // The fault, not the failing disk, holds the company: runs stay stopped once writes work.
    company_sql(&h, "DROP TRIGGER no_costs");
    h.wake(&ada, None);
    let other_task = h
        .engine
        .create_task(
            &other.id,
            NewTask {
                title: "Elsewhere".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                assignee_agent_id: Some(zed.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: Vec::new(),
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                inherit_default_project: true,
                invoked_skill_path: None,
                invocation: None,
            },
        )
        .unwrap();
    h.enqueue(succeeded(vec![]));
    h.run_once().await;
    assert_eq!(h.runs().len(), 1, "no run starts in the faulted company");
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);
    assert_eq!(
        other_db.list_runs(&RunFilter::default(), 10).unwrap().len(),
        1,
        "the other company {} runs",
        other_task.title
    );
    assert!(!other_db.get_agent(&zed.id).unwrap().budget_blocked);

    // run_now never answers success for a run that will not start.
    let error = h.engine.run_now(&h.company.id, &ada.id, None).unwrap_err();
    assert!(
        matches!(error, EngineError::SpendFault(ref message)
            if message.contains("could not be recorded") && message.contains("acknowledge")),
        "{error}"
    );
    h.engine.run_now(&other.id, &zed.id, None).unwrap();

    // Only the owner clears it.
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);
    let mut events = h.engine.subscribe();
    h.engine.acknowledge_spend_fault(&h.company.id).unwrap();
    assert!(
        drain(&mut events)
            .iter()
            .any(|published| matches!(published.event, Event::BudgetFaultCleared {}))
    );
    let activity = h.db.list_activity(50).unwrap();
    let entry = activity
        .iter()
        .find(|entry| entry.action == "budget.fault_acknowledged")
        .expect("the acknowledgement is logged");
    assert_eq!(entry.actor, Actor::User);
    assert!(h.db.get_agent(&ada.id).unwrap().hold_reason.is_none());
    h.run_once().await;
    assert_eq!(h.runs().len(), 2, "runs start again");
    assert!(matches!(
        h.engine.acknowledge_spend_fault(&h.company.id).unwrap_err(),
        EngineError::Conflict(_)
    ));
}

#[tokio::test]
async fn a_spend_fault_is_still_set_after_a_restart() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(priced(1));
    h.task("First", &ada);
    failing_costs(&h);
    h.run_once().await;
    company_sql(&h, "DROP TRIGGER no_costs");
    assert!(h.engine.spend_fault(&h.company.id).unwrap().is_some());

    let store = Arc::new(Store::open(h._dir.path()).unwrap());
    let engine = engine_on(store, &h.scripted);
    let mut events = engine.subscribe();
    assert!(
        engine.spend_fault(&h.company.id).unwrap().is_some(),
        "stored, not in memory"
    );
    h.wake(&ada, None);
    engine.tick_at(now_ms()).await.unwrap();
    engine.idle().await;
    assert_eq!(h.runs().len(), 1, "a restart does not let runs start");
    let held = h.db.get_agent(&ada.id).unwrap();
    assert_eq!(held.hold_reason.as_deref(), Some(SPEND_FAULT_HOLD_REASON));
    assert!(
        !drain(&mut events)
            .iter()
            .any(|published| matches!(published.event, Event::BudgetFaultRaised { .. })),
        "a restart does not announce it again"
    );
    assert!(matches!(
        engine.run_now(&h.company.id, &ada.id, None).unwrap_err(),
        EngineError::SpendFault(_)
    ));

    engine.acknowledge_spend_fault(&h.company.id).unwrap();
    engine.tick_at(now_ms()).await.unwrap();
    engine.idle().await;
    assert_eq!(h.runs().len(), 2);
}

#[tokio::test]
async fn a_fault_that_cannot_be_stored_holds_in_memory_until_it_can() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(priced(1));
    h.task("First", &ada);
    failing_costs(&h);
    company_sql(
        &h,
        "CREATE TRIGGER no_fault BEFORE INSERT ON spend_fault BEGIN SELECT RAISE(ABORT, 'x'); END",
    );
    let mut events = h.engine.subscribe();
    h.run_once().await;
    assert!(h.engine.spend_fault(&h.company.id).unwrap().is_some());
    assert!(h.db.spend_fault().unwrap().is_none(), "not stored yet");
    assert_eq!(
        h.db.get_agent(&ada.id).unwrap().hold_reason.as_deref(),
        Some(SPEND_FAULT_HOLD_REASON)
    );

    company_sql(&h, "DROP TRIGGER no_costs");
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 1, "still held");
    company_sql(&h, "DROP TRIGGER no_fault");
    h.run_once().await;
    assert!(
        h.db.spend_fault().unwrap().is_some(),
        "stored on a later pass"
    );
    assert_eq!(h.runs().len(), 1);
    assert_eq!(
        drain(&mut events)
            .iter()
            .filter(|published| matches!(published.event, Event::BudgetFaultRaised { .. }))
            .count(),
        1
    );
    h.engine.acknowledge_spend_fault(&h.company.id).unwrap();
    assert!(h.engine.spend_fault(&h.company.id).unwrap().is_none());
    assert!(h.db.spend_fault().unwrap().is_none());
}

#[tokio::test]
async fn an_exhausted_window_that_cannot_be_stored_still_holds_its_adapter() {
    let h = harness();
    let ada = h.agent("Ada");
    let reset = now_ms() + 60 * 60 * 1000;
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 100.0,
        resets_at: Some(reset),
    }]));
    h.task("First", &ada);
    instance_sql(
        &h,
        "CREATE TRIGGER no_windows BEFORE INSERT ON usage_windows
         BEGIN SELECT RAISE(ABORT, 'full'); END",
    );
    h.run_once().await;
    assert!(
        h.store.list_usage_windows().unwrap().is_empty(),
        "it could not be stored"
    );
    let shown = h.engine.list_usage_windows().unwrap();
    assert_eq!(shown.len(), 1, "but the owner can see it, and clear it");
    assert_eq!(shown[0].label, "five_hour");

    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 1, "held in memory");
    assert_eq!(
        h.db.get_agent(&ada.id).unwrap().usage_limited_until,
        Some(reset)
    );

    // A newer observation that is stored ends it.
    instance_sql(&h, "DROP TRIGGER no_windows");
    h.store
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "five_hour",
            10.0,
            Some(reset),
            now_ms() + 5,
        )
        .unwrap();
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
}

#[tokio::test]
async fn a_window_that_is_not_full_and_cannot_be_stored_holds_nothing() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 40.0,
        resets_at: None,
    }]));
    h.task("First", &ada);
    instance_sql(
        &h,
        "CREATE TRIGGER no_windows BEFORE INSERT ON usage_windows
         BEGIN SELECT RAISE(ABORT, 'full'); END",
    );
    h.run_once().await;
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
}

#[tokio::test]
async fn a_far_off_reset_time_holds_for_at_most_eight_days() {
    let h = harness();
    let ada = h.agent("Ada");
    let day = 24 * 60 * 60 * 1000;
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 100.0,
        resets_at: Some(now_ms() + 400 * day),
    }]));
    h.task("First", &ada);
    h.run_once().await;
    let observed = h.engine.list_usage_windows().unwrap()[0].observed_at;

    h.wake(&ada, None);
    h.run_at(observed + 7 * day).await;
    assert_eq!(h.runs().len(), 1);
    assert_eq!(
        h.db.get_agent(&ada.id).unwrap().usage_limited_until,
        Some(observed + 8 * day)
    );
    h.run_at(observed + 8 * day + 1).await;
    assert_eq!(
        h.runs().len(),
        2,
        "a reset a year away is treated as eight days"
    );
}

#[tokio::test]
async fn the_owner_can_clear_a_usage_window() {
    let h = harness();
    let ada = h.agent("Ada");
    let reset = now_ms() + 60 * 60 * 1000;
    h.enqueue(succeeded(vec![
        RunEvent::UsageWindow {
            label: "five_hour".into(),
            used_pct: 100.0,
            resets_at: Some(reset),
        },
        RunEvent::UsageWindow {
            label: "seven_day".into(),
            used_pct: 100.0,
            resets_at: Some(reset),
        },
    ]));
    h.task("First", &ada);
    h.run_once().await;
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);

    let mut events = h.engine.subscribe();
    let remaining = h
        .engine
        .clear_usage_window(AdapterKind::ClaudeCode, "five_hour")
        .unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].label, "seven_day");
    assert!(
        !drain(&mut events)
            .iter()
            .any(|published| matches!(published.event, Event::UsageCleared { .. })),
        "another window still holds the adapter"
    );
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);

    h.engine
        .clear_usage_window(AdapterKind::ClaudeCode, "seven_day")
        .unwrap();
    assert!(
        drain(&mut events)
            .iter()
            .any(|published| matches!(published.event, Event::UsageCleared { .. }))
    );
    assert!(
        h.db.get_agent(&ada.id)
            .unwrap()
            .usage_limited_until
            .is_none()
    );
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
    let logged: Vec<_> =
        h.db.list_activity(50)
            .unwrap()
            .into_iter()
            .filter(|entry| entry.action == "usage.window_cleared")
            .collect();
    assert_eq!(logged.len(), 2);
    assert!(logged.iter().all(|entry| entry.actor == Actor::User));
    assert!(matches!(
        h.engine
            .clear_usage_window(AdapterKind::ClaudeCode, "seven_day")
            .unwrap_err(),
        EngineError::Store(zerohead_store::StoreError::NotFound(_))
    ));
}

#[tokio::test]
async fn changing_a_limit_starts_the_months_notices_over() {
    let h = harness();
    let ada = h.agent("Ada");
    h.budget(BudgetScope::Company, None, 10_000_000, true, Some(0));
    h.enqueue(priced(11_000_000));
    h.task("First", &ada);
    h.run_once().await;
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 1);

    h.budget(BudgetScope::Company, None, 20_000_000, true, Some(0));
    assert_eq!(
        incident_count(&h, BudgetIncidentKind::Stop),
        0,
        "the new limit is a new start"
    );

    let mut events = h.engine.subscribe();
    h.enqueue(priced(11_000_000));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(
        incident_count(&h, BudgetIncidentKind::Stop),
        1,
        "crossing it again is announced"
    );
    assert!(
        drain(&mut events)
            .iter()
            .any(|published| matches!(published.event, Event::BudgetIncident { .. }))
    );

    // Only the reservation changes: the notices stay.
    h.budget(BudgetScope::Company, None, 20_000_000, true, Some(1));
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 1);
    h.budget(BudgetScope::Company, None, 20_000_000, false, Some(1));
    assert_eq!(
        incident_count(&h, BudgetIncidentKind::Stop),
        0,
        "hard stop changed"
    );
}

#[tokio::test]
async fn a_negative_price_is_recorded_as_unpriced_and_never_lowers_spend() {
    let h = harness();
    let ada = h.agent("Ada");
    h.budget(BudgetScope::Company, None, 10_000_000, true, Some(0));
    h.enqueue(succeeded(vec![
        RunEvent::Usage {
            input_tokens: 10,
            output_tokens: 5,
            cost_e7: Some(15_000_000),
        },
        RunEvent::Usage {
            input_tokens: 1,
            output_tokens: 1,
            cost_e7: Some(-14_000_000),
        },
    ]));
    h.task("Refund", &ada);
    h.run_once().await;
    assert_eq!(cost_rows(&h), vec![(Some(15_000_000), 0), (None, 0)]);
    assert!(
        h.db.get_agent(&ada.id).unwrap().budget_blocked,
        "the refund did not unblock it"
    );
    let row = &summary(&h)[0];
    assert_eq!(row.cost_e7, 15_000_000);
    assert_eq!(
        (row.unpriced_input_tokens, row.unpriced_output_tokens),
        (1, 1)
    );
}

#[test]
fn the_schema_refuses_negative_amounts_and_a_warning_point_outside_one_to_a_hundred() {
    let h = harness();
    let path = h.store.company_dir(&h.company.id).join("company.sqlite");
    let conn = Connection::open(path).unwrap();
    // Only the checks are under test, not the references to a run and an agent.
    conn.pragma_update(None, "foreign_keys", false).unwrap();
    let insert_budget = |limit: i64, warn: i64, reservation: i64| {
        conn.execute(
            "INSERT INTO budgets (id, scope, limit_e7, warn_percent, reservation_e7, created_at, updated_at)
             VALUES (?1, 'company', ?2, ?3, ?4, 0, 0)",
            rusqlite::params![format!("b{limit}{warn}{reservation}"), limit, warn, reservation],
        )
    };
    assert!(insert_budget(-1, 80, 0).is_err());
    assert!(insert_budget(1, 80, -1).is_err());
    assert!(insert_budget(1, 0, 0).is_err());
    assert!(insert_budget(1, 101, 0).is_err());
    assert!(insert_budget(0, 1, 0).is_ok());
    let insert_cost = |cost: Option<i64>, input: i64| {
        conn.execute(
            "INSERT INTO costs (id, run_id, agent_id, adapter, input_tokens, output_tokens, cost_e7, created_at)
             VALUES (?1, 'r', 'a', 'codex', ?2, 0, ?3, 0)",
            rusqlite::params![format!("c{cost:?}{input}"), input, cost],
        )
    };
    assert!(insert_cost(Some(-1), 0).is_err());
    assert!(insert_cost(None, -1).is_err());
    assert!(insert_cost(Some(0), 0).is_ok());
}

#[tokio::test]
async fn a_failed_launch_leaves_the_decision_for_the_next_run() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![]));
    let task = h.task("Ship it", &ada);
    h.keep_open(&task);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();
    let approval = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: ada.id.clone(),
                run_id,
                task_id: Some(task.id.clone()),
                title: "Ship it".into(),
                details: "Deploy.".into(),
                kind: Some("plan".into()),
            },
        )
        .unwrap();
    h.engine
        .decide_approval(
            &h.company.id,
            &approval.id,
            zerohead_core::ApprovalDecision::Approved,
            Some("go"),
        )
        .unwrap();

    h.fail_next_start();
    h.run_once().await;
    assert_eq!(h.runs()[1].status, RunStatus::Failed);
    assert_eq!(
        h.db.approval_notes(&ada.id, Some(&task.id)).unwrap().len(),
        1,
        "the failed launch did not use the decision up"
    );

    h.enqueue(succeeded(vec![]));
    h.wake(&ada, Some(&task.id));
    h.run_once().await;
    let prompt = h.spec(1).prompt;
    assert!(
        prompt.contains("The owner approved a request you made."),
        "{prompt}"
    );
    assert!(prompt.contains("Reason: go"), "{prompt}");
    assert!(
        h.db.approval_notes(&ada.id, Some(&task.id))
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_decision_wakeup_for_a_budget_held_agent_waits_for_the_budget() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![]));
    let task = h.task("Ship it", &ada);
    h.keep_open(&task);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();
    let approval = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: ada.id.clone(),
                run_id,
                task_id: Some(task.id.clone()),
                title: "Ship it".into(),
                details: "Deploy.".into(),
                kind: None,
            },
        )
        .unwrap();
    // $0.10 limit with a $0.50 reservation: nothing may start.
    h.budget(BudgetScope::Company, None, 1_000_000, true, None);
    h.engine
        .decide_approval(
            &h.company.id,
            &approval.id,
            zerohead_core::ApprovalDecision::Approved,
            None,
        )
        .unwrap();
    h.run_once().await;
    h.run_once().await;
    assert_eq!(
        h.runs().len(),
        1,
        "the decision does not start a run past the budget"
    );
    let pending = h.db.pending_wakeups().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].reason, WakeReason::Approval);

    let budget = &h.engine.list_budgets(&h.company.id).unwrap()[0];
    h.engine.delete_budget(&h.company.id, &budget.id).unwrap();
    h.enqueue(succeeded(vec![]));
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
    assert!(
        h.spec(1)
            .prompt
            .contains("The owner approved a request you made.")
    );
    h.run_once().await;
    assert_eq!(h.runs().len(), 2, "one decision, one run");
}

#[tokio::test]
async fn a_decision_page_is_never_written_over_an_existing_page() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![]));
    h.task("Ship it", &ada);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();
    let approval = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: ada.id.clone(),
                run_id,
                task_id: None,
                title: "Ship it".into(),
                details: "Deploy.".into(),
                kind: None,
            },
        )
        .unwrap();
    let repo = h.engine.memory(&h.company.id).unwrap();
    let path = format!("decisions/approval-{}.md", approval.id);
    repo.write(
        &path,
        "Approved by the owner. (written by someone else)",
        &zerohead_engine::memory::author_for_user(),
        "Early page",
    )
    .unwrap();

    h.engine
        .decide_approval(
            &h.company.id,
            &approval.id,
            zerohead_core::ApprovalDecision::Rejected,
            Some("no"),
        )
        .unwrap();
    assert_eq!(
        repo.read(&path).unwrap().content,
        "Approved by the owner. (written by someone else)",
        "the existing page is untouched"
    );
    let page = repo
        .read(&format!("decisions/approval-{}-2.md", approval.id))
        .unwrap();
    assert!(
        page.content.contains("Rejected by the owner"),
        "{}",
        page.content
    );
}

/// The decision page of an agent that works on its own goes to its own memory: its request's
/// words stay out of company memory (`plan/14`).
#[tokio::test]
async fn a_decision_for_an_agent_on_its_own_goes_to_its_own_memory() {
    let h = harness();
    let mut bo = h.agent("Bo");
    bo.independent = true;
    let bo = h.db.save_agent(&bo).unwrap();
    h.enqueue(succeeded(vec![]));
    h.task("Ship it", &bo);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();
    let approval = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: bo.id.clone(),
                run_id,
                task_id: None,
                title: "Book the flight".into(),
                details: "Paris, Tuesday.".into(),
                kind: None,
            },
        )
        .unwrap();
    h.engine
        .decide_approval(
            &h.company.id,
            &approval.id,
            zerohead_core::ApprovalDecision::Approved,
            None,
        )
        .unwrap();
    let path = format!("decisions/approval-{}.md", approval.id);
    let scope = zerohead_engine::memory::MemoryScope::Agent(bo.id.clone());
    let own = h.engine.memory_in(&h.company.id, &scope).unwrap();
    assert!(own.read(&path).unwrap().content.contains("Book the flight"));
    assert!(matches!(
        h.engine.memory(&h.company.id).unwrap().read(&path),
        Err(zerohead_memory::MemoryError::NotFound(_))
    ));
}

/// When the asking agent cannot be read, the decision stands and no page is written anywhere:
/// never company memory for an agent that may work on its own (`plan/14` §7).
#[tokio::test]
async fn a_decision_page_is_not_written_when_the_agent_cannot_be_read() {
    let h = harness();
    let mut bo = h.agent("Bo");
    bo.independent = true;
    let bo = h.db.save_agent(&bo).unwrap();
    h.enqueue(succeeded(vec![]));
    h.task("Ship it", &bo);
    h.run_once().await;
    let run_id = h.runs()[0].id.clone();
    let approval = h
        .engine
        .request_approval(
            &h.company.id,
            ApprovalAsk {
                agent_id: bo.id.clone(),
                run_id,
                task_id: None,
                title: "Book the flight".into(),
                details: "Paris, Tuesday.".into(),
                kind: None,
            },
        )
        .unwrap();
    company_sql(&h, "UPDATE agents SET adapter = 'unreadable'");
    assert!(h.db.get_agent(&bo.id).is_err(), "the agent cannot be read");

    let decided = h
        .engine
        .decide_approval(
            &h.company.id,
            &approval.id,
            zerohead_core::ApprovalDecision::Approved,
            None,
        )
        .expect("the decision stands");
    assert_eq!(decided.status, zerohead_core::ApprovalStatus::Approved);
    let path = format!("decisions/approval-{}.md", approval.id);
    assert!(matches!(
        h.engine.memory(&h.company.id).unwrap().read(&path),
        Err(zerohead_memory::MemoryError::NotFound(_))
    ));
    let own_dir =
        zerohead_engine::memory::agent_memory_dir(&h.store.company_dir(&h.company.id), &bo.id);
    let own = zerohead_memory::MemoryRepo::open(&own_dir).unwrap();
    assert!(matches!(
        own.read(&path),
        Err(zerohead_memory::MemoryError::NotFound(_))
    ));
}

#[tokio::test]
async fn an_unsaved_window_can_be_cleared_by_the_owner() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 100.0,
        resets_at: Some(now_ms() + 60 * 60 * 1000),
    }]));
    h.task("First", &ada);
    instance_sql(
        &h,
        "CREATE TRIGGER no_windows BEFORE INSERT ON usage_windows
         BEGIN SELECT RAISE(ABORT, 'full'); END",
    );
    h.run_once().await;
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);

    let mut events = h.engine.subscribe();
    assert!(
        h.engine
            .clear_usage_window(AdapterKind::ClaudeCode, "five_hour")
            .unwrap()
            .is_empty()
    );
    assert!(
        drain(&mut events)
            .iter()
            .any(|published| matches!(published.event, Event::UsageCleared { .. }))
    );
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
}

#[tokio::test]
async fn a_stored_fault_keeps_its_reason_when_a_budget_also_holds_the_agent() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    h.budget(BudgetScope::Company, None, 10_000_000, true, Some(0));
    // Ada's run is still going when Bea's report cannot be recorded.
    let gate = h.enqueue_gated(priced(15_000_000));
    h.enqueue(priced(1));
    h.task("A", &ada);
    h.task("B", &bea);
    failing_costs(&h);
    company_sql(
        &h,
        "CREATE TRIGGER no_fault BEFORE INSERT ON spend_fault BEGIN SELECT RAISE(ABORT, 'x'); END",
    );
    h.tick_only().await;
    while h.engine.spend_fault(&h.company.id).unwrap().is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // The fault reaches the database, so it leaves memory; then Ada's report crosses the limit.
    company_sql(&h, "DROP TRIGGER no_fault");
    h.tick_only().await;
    assert!(h.db.spend_fault().unwrap().is_some());
    company_sql(&h, "DROP TRIGGER no_costs");
    gate.add_permits(1);
    tokio::time::timeout(PATIENCE, h.engine.idle())
        .await
        .unwrap();
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 1);
    let held = h.db.get_agent(&ada.id).unwrap();
    assert!(held.budget_blocked);
    assert_eq!(held.hold_reason.as_deref(), Some(SPEND_FAULT_HOLD_REASON));
}

#[tokio::test]
async fn agent_holds_carry_typed_reasons_for_each_case() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");

    // 1. Waiting behind an in-flight run's reservation: BudgetReserved (not budget_blocked).
    let company_budget = h.budget(BudgetScope::Company, None, 8_000_000, true, Some(5_000_000));
    let gate = h.enqueue_gated(priced(1_000_000));
    h.enqueue(priced(1_000_000));
    h.task("A", &ada);
    h.task("B", &bea);
    h.tick_only().await;
    let bea_waiting = h.db.get_agent(&bea.id).unwrap();
    assert!(
        !bea_waiting.budget_blocked,
        "waiting behind a running run does not mark budget_blocked"
    );
    assert_eq!(
        bea_waiting.holds,
        vec![AgentHold::BudgetReserved {
            budget_id: company_budget.id.clone(),
            scope: BudgetScope::Company,
        }]
    );
    assert!(
        h.db.get_agent(&ada.id).unwrap().holds.is_empty(),
        "the running agent itself is not marked as waiting on a reservation"
    );

    // Once Ada's run finishes ($0.10 spent), Bea's reservation wait clears.
    gate.add_permits(1);
    tokio::time::timeout(PATIENCE, h.engine.idle())
        .await
        .unwrap();
    assert!(
        h.db.get_agent(&bea.id).unwrap().holds.is_empty(),
        "finishing Ada's run clears Bea's BudgetReserved hold"
    );

    // 2. Agent's own budget reached vs company budget reached.
    let agent_budget = h.budget(BudgetScope::Agent, Some(&ada.id), 1_000_000, true, Some(0));
    let ada_held = h.db.get_agent(&ada.id).unwrap();
    assert!(ada_held.budget_blocked);
    assert_eq!(
        ada_held.holds,
        vec![AgentHold::BudgetReached {
            budget_id: agent_budget.id.clone(),
            scope: BudgetScope::Agent,
        }]
    );
    assert!(
        !h.db.get_agent(&bea.id).unwrap().budget_blocked,
        "Ada's budget does not hold Bea"
    );

    // Lowering the company budget adds a Company BudgetReached hold alongside Ada's own.
    let company_budget = h.budget(BudgetScope::Company, None, 1_000_000, true, Some(0));
    let ada_both = h.db.get_agent(&ada.id).unwrap();
    assert!(ada_both.holds.contains(&AgentHold::BudgetReached {
        budget_id: company_budget.id.clone(),
        scope: BudgetScope::Company,
    }));
    assert!(ada_both.holds.contains(&AgentHold::BudgetReached {
        budget_id: agent_budget.id.clone(),
        scope: BudgetScope::Agent,
    }));
    assert_eq!(
        h.db.get_agent(&bea.id).unwrap().holds,
        vec![AgentHold::BudgetReached {
            budget_id: company_budget.id.clone(),
            scope: BudgetScope::Company,
        }]
    );

    // 3. Exhausted usage window carries adapter, label and resets_at.
    let reset = now_ms() + 60 * 60 * 1000;
    h.store
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "seven_day",
            100.0,
            Some(reset),
            now_ms(),
        )
        .unwrap();
    h.tick_only().await;
    assert!(
        h.db.get_agent(&bea.id)
            .unwrap()
            .holds
            .contains(&AgentHold::UsageExhausted {
                adapter: AdapterKind::ClaudeCode,
                label: "seven_day".into(),
                resets_at: reset,
            })
    );

    // 4. Spend fault produces SpendFault (plus UsageExhausted while usage is full).
    h.engine
        .delete_budget(&h.company.id, &company_budget.id)
        .unwrap();
    h.engine
        .delete_budget(&h.company.id, &agent_budget.id)
        .unwrap();
    h.engine
        .clear_usage_window(AdapterKind::ClaudeCode, "seven_day")
        .unwrap();
    failing_costs(&h);
    h.enqueue(priced(5));
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(
        h.db.get_agent(&ada.id).unwrap().holds,
        vec![AgentHold::SpendFault]
    );
}

#[tokio::test]
async fn lowering_a_budget_to_or_below_spend_announces_stop_at_once() {
    let h = harness();
    let ada = h.agent("Ada");
    h.enqueue(priced(3_000_000));
    h.task("Spend", &ada);
    h.run_once().await;
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 0);

    // Setting a limit above spend or with hard_stop off records no stop incident.
    let mut events = h.engine.subscribe();
    h.budget(BudgetScope::Company, None, 5_000_000, true, Some(0));
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 0);
    h.budget(BudgetScope::Company, None, 3_000_000, false, Some(0));
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 0);
    let _ = drain(&mut events);

    // Lowering (or turning hard_stop on) at or below spend records Stop and publishes immediately.
    let budget = h.budget(BudgetScope::Company, None, 3_000_000, true, Some(5_000_000));
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 1);
    let published = drain(&mut events);
    let incident = published
        .iter()
        .find_map(|p| match &p.event {
            Event::BudgetIncident { incident } => Some(incident),
            _ => None,
        })
        .expect("lowering a budget to spend must emit budget.incident at once");
    assert_eq!(incident.kind, BudgetIncidentKind::Stop);
    assert_eq!(incident.budget_id, budget.id);
    assert_eq!(incident.budget_scope, BudgetScope::Company);
    assert_eq!(incident.budget_agent_id, None);
    assert_eq!(incident.spend_e7, 3_000_000);
    assert_eq!(incident.limit_e7, 3_000_000);
    assert_eq!(incident.reservation_e7, 5_000_000);
    assert!(h.db.get_agent(&ada.id).unwrap().budget_blocked);
}

#[tokio::test]
async fn a_run_without_usage_shows_its_estimate_on_the_run_record() {
    let h = harness();
    let ada = h.agent("Ada");
    h.budget(
        BudgetScope::Company,
        None,
        100_000_000,
        true,
        Some(4_000_000),
    );
    h.enqueue(ended(RunOutcome::TimedOut, Some("timed out")));
    h.task("Silent", &ada);
    h.run_once().await;

    let run = &h.runs()[0];
    assert_eq!(run.cost_e7, None, "no priced usage was reported");
    assert_eq!(
        run.estimated_cost_e7,
        Some(4_000_000),
        "run carries the estimate separately from cost_e7"
    );
}

#[tokio::test]
async fn a_same_millisecond_stored_window_does_not_wipe_an_unsaved_full_hold() {
    let h = harness();
    let ada = h.agent("Ada");
    let reset = now_ms() + 60 * 60 * 1000;
    // First store a 40% window in SQLite.
    h.store
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "five_hour",
            40.0,
            Some(reset),
            now_ms(),
        )
        .unwrap();
    // Now make usage_windows reject writes and observe a 100% window (goes to unsaved_windows).
    instance_sql(
        &h,
        "CREATE TRIGGER no_windows BEFORE UPDATE ON usage_windows
         BEGIN SELECT RAISE(ABORT, 'full'); END",
    );
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 100.0,
        resets_at: Some(reset),
    }]));
    h.task("Full", &ada);
    h.run_once().await;

    let windows = h.engine.list_usage_windows().unwrap();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].used_pct, 100.0);
    let unsaved_at = windows[0].observed_at;

    // Align the stored 40% row's observed_at to the exact same millisecond as the unsaved 100% hold.
    instance_sql(&h, "DROP TRIGGER no_windows");
    instance_sql(
        &h,
        &format!(
            "UPDATE usage_windows SET observed_at = {unsaved_at} WHERE adapter = 'claude_code' AND label = 'five_hour'"
        ),
    );

    // Same-millisecond stored row must NOT wipe the unsaved 100% hold.
    let listed = h.engine.list_usage_windows().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].used_pct, 100.0);
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(
        h.runs().len(),
        1,
        "the unsaved 100% hold must still block the next run"
    );
}

#[tokio::test]
async fn a_failed_usage_clear_keeps_the_unsaved_in_memory_hold() {
    let h = harness();
    let ada = h.agent("Ada");
    let reset = now_ms() + 60 * 60 * 1000;
    // An earlier observation is stored in SQLite; then the table rejects writes and deletes.
    h.store
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "five_hour",
            40.0,
            Some(reset),
            now_ms() - 1000,
        )
        .unwrap();
    instance_sql(
        &h,
        "CREATE TRIGGER no_windows BEFORE UPDATE ON usage_windows
         BEGIN SELECT RAISE(ABORT, 'full'); END;
         CREATE TRIGGER no_delete_windows BEFORE DELETE ON usage_windows
         BEGIN SELECT RAISE(ABORT, 'read only'); END;",
    );
    h.enqueue(succeeded(vec![RunEvent::UsageWindow {
        label: "five_hour".into(),
        used_pct: 100.0,
        resets_at: Some(reset),
    }]));
    h.task("Full", &ada);
    h.run_once().await;

    assert!(
        h.engine
            .clear_usage_window(AdapterKind::ClaudeCode, "five_hour")
            .is_err(),
        "delete trigger makes clear fail"
    );
    let listed = h.engine.list_usage_windows().unwrap();
    assert_eq!(
        listed.len(),
        1,
        "a failed clear must not drop the in-memory hold"
    );
    assert_eq!(listed[0].used_pct, 100.0);
    h.wake(&ada, None);
    h.run_once().await;
    assert_eq!(
        h.runs().len(),
        1,
        "adapter must stay held after failed clear"
    );
}

#[tokio::test]
async fn a_mid_tick_store_error_still_launches_an_already_claimed_run() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    h.budget(
        BudgetScope::Company,
        None,
        10_000_000,
        true,
        Some(5_000_000),
    );
    h.enqueue(priced(1_000_000));
    h.enqueue(priced(1_000_000));
    // Ada's wakeup is created first (oldest); Bea's fails inside claim_wakeup.
    h.task("A", &ada);
    h.task("B", &bea);
    company_sql(
        &h,
        &format!(
            "CREATE TRIGGER fail_bea_run BEFORE INSERT ON runs
             WHEN NEW.agent_id = '{}'
             BEGIN SELECT RAISE(ABORT, 'injected mid-tick error'); END",
            bea.id.as_str()
        ),
    );

    let tick_result = h.engine.tick().await;
    assert!(tick_result.is_err(), "Bea's claim failure surfaces as Err");
    tokio::time::timeout(PATIENCE, h.engine.idle())
        .await
        .unwrap();

    // Ada's already-claimed run must have launched and finished, releasing its reservation.
    let runs = h.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].agent_id, ada.id);
    assert_eq!(runs[0].status, RunStatus::Succeeded);
    let position = h.db.budget_position(None, 0, i64::MAX).unwrap();
    assert_eq!(
        position.unsettled_runs, 0,
        "no queued run stranded holding a reservation"
    );

    company_sql(&h, "DROP TRIGGER fail_bea_run");
    h.run_once().await;
    assert_eq!(
        h.runs().len(),
        2,
        "Bea runs cleanly once the store recovers"
    );
}

#[tokio::test]
async fn a_second_failure_while_spend_fault_is_unwritable_does_not_announce_twice() {
    let h = harness();
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    let gate = h.enqueue_gated(priced(10));
    h.enqueue(priced(10));
    h.task("A", &ada);
    h.task("B", &bea);
    failing_costs(&h);

    let mut events = h.engine.subscribe();
    h.tick_only().await;
    // Wait until Bea's failed cost insert has stored the spend fault in SQLite.
    while h.db.spend_fault().unwrap().is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let first_batch = drain(&mut events);
    assert_eq!(
        first_batch
            .iter()
            .filter(|p| matches!(p.event, Event::BudgetFaultRaised { .. }))
            .count(),
        1
    );

    // Now make spend_fault unwritable and let Ada's in-flight run hit a second cost failure.
    company_sql(
        &h,
        "CREATE TRIGGER no_fault BEFORE INSERT ON spend_fault BEGIN SELECT RAISE(ABORT, 'x'); END",
    );
    gate.add_permits(1);
    tokio::time::timeout(PATIENCE, h.engine.idle())
        .await
        .unwrap();

    let second_batch = drain(&mut events);
    assert_eq!(
        second_batch
            .iter()
            .filter(|p| matches!(p.event, Event::BudgetFaultRaised { .. }))
            .count(),
        0,
        "a second failure while spend_fault is already stored must not emit a second event"
    );
}

impl Harness {
    fn team_budget(&self, team: &zerohead_core::TeamId, limit_e7: i64) -> zerohead_core::Budget {
        self.engine
            .set_budget(
                &self.company.id,
                BudgetsSetParams {
                    company_id: self.company.id.clone(),
                    scope: BudgetScope::Team,
                    agent_id: None,
                    team_id: Some(team.clone()),
                    limit_e7,
                    warn_percent: Some(80),
                    hard_stop: Some(true),
                    reservation_e7: Some(0),
                },
            )
            .unwrap()
    }

    fn put_in(&self, agent: &Agent, team: Option<&zerohead_core::TeamId>) {
        let agent = self.db.get_agent(&agent.id).unwrap();
        self.db.save_agent_and_team(&agent, Some(team)).unwrap();
    }

    fn blocked(&self, agent: &Agent) -> bool {
        self.db.get_agent(&agent.id).unwrap().budget_blocked
    }
}

/// Cora at the top, Developers under Cora, Frontend inside Developers.
fn developers(h: &Harness) -> (Agent, zerohead_core::TeamId, zerohead_core::TeamId) {
    let cora = h.agent("Cora");
    let dev =
        h.db.create_team(
            "Developers",
            &zerohead_core::TeamPlace {
                agent_id: Some(cora.id.clone()),
                team_id: None,
            },
        )
        .unwrap();
    let front =
        h.db.create_team(
            "Frontend",
            &zerohead_core::TeamPlace {
                agent_id: None,
                team_id: Some(dev.id.clone()),
            },
        )
        .unwrap();
    (cora, dev.id, front.id)
}

#[tokio::test]
async fn a_team_budget_counts_its_people_and_its_teams_people_as_they_are_now() {
    let h = harness();
    let (cora, dev, front) = developers(&h);
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");
    let cal = h.agent("Cal");
    h.put_in(&ada, Some(&front));
    h.put_in(&bea, Some(&dev));
    let budget = h.team_budget(&dev, 10_000_000);
    assert_eq!(budget.scope, BudgetScope::Team);
    assert_eq!(budget.team_id.as_ref(), Some(&dev));
    assert_eq!(budget.agent_id, None);

    // Ada, two teams down, spends past the limit: the whole team stops, nobody else does.
    h.enqueue(priced(12_000_000));
    h.task("Spend", &ada);
    h.run_once().await;
    assert!(h.blocked(&ada));
    assert!(
        h.blocked(&bea),
        "Bea is in Developers, so Ada's spend holds her"
    );
    assert!(!h.blocked(&cal), "Cal is in no team");
    assert!(!h.blocked(&cora), "the agent above is not in the team");
    assert_eq!(incident_count(&h, BudgetIncidentKind::Stop), 1);
    let incident = &h.db.list_incidents().unwrap()[0];
    assert_eq!(incident.budget_scope, BudgetScope::Team);
    assert_eq!(incident.budget_team_id.as_ref(), Some(&dev));
    let hold = &h.db.get_agent(&bea.id).unwrap().holds[0];
    assert!(matches!(
        hold,
        AgentHold::BudgetReached {
            scope: BudgetScope::Team,
            ..
        }
    ));

    h.enqueue(succeeded(vec![]));
    h.wake(&bea, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 1, "the hard stop holds Bea");

    // Ada leaves the team: her spend goes with her, and Bea runs again.
    h.put_in(&ada, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
    assert!(!h.blocked(&bea));
    assert!(
        !h.blocked(&ada),
        "Ada's spend no longer counts in Developers"
    );

    // Ada joins again: her spend counts again.
    h.put_in(&ada, Some(&front));
    h.enqueue(succeeded(vec![]));
    h.wake(&bea, None);
    h.run_once().await;
    assert_eq!(h.runs().len(), 2);
    assert!(h.blocked(&bea));
}

#[tokio::test]
async fn a_team_budget_goes_with_its_team() {
    let h = harness();
    let (_, dev, _) = developers(&h);
    h.team_budget(&dev, 10_000_000);
    h.db.delete_team(&dev).unwrap();
    assert!(h.engine.list_budgets(&h.company.id).unwrap().is_empty());
    let refused = h.engine.set_budget(
        &h.company.id,
        BudgetsSetParams {
            company_id: h.company.id.clone(),
            scope: BudgetScope::Team,
            agent_id: None,
            team_id: Some(dev.clone()),
            limit_e7: 1,
            warn_percent: None,
            hard_stop: None,
            reservation_e7: None,
        },
    );
    assert!(refused.is_err(), "no budget for a team that is gone");
    let refused = h.engine.set_budget(
        &h.company.id,
        BudgetsSetParams {
            company_id: h.company.id.clone(),
            scope: BudgetScope::Team,
            agent_id: None,
            team_id: None,
            limit_e7: 1,
            warn_percent: None,
            hard_stop: None,
            reservation_e7: None,
        },
    );
    assert!(matches!(refused, Err(EngineError::Invalid(_))));
}

#[tokio::test]
async fn when_a_teams_people_cannot_be_read_no_run_starts() {
    let h = harness();
    let (_, dev, _) = developers(&h);
    let ada = h.agent("Ada");
    h.put_in(&ada, Some(&dev));
    h.team_budget(&dev, 100_000_000);
    h.task("Held back", &ada);
    company_sql(&h, "ALTER TABLE teams RENAME TO teams_gone");

    h.run_once().await;
    assert!(h.runs().is_empty(), "membership cannot be read, so no run");
    assert_eq!(h.db.pending_wakeups().unwrap().len(), 1);

    company_sql(&h, "ALTER TABLE teams_gone RENAME TO teams");
    h.run_once().await;
    assert_eq!(h.runs().len(), 1);
}

/// One agent's finished run and its priced cost row on a fixed past, so the anomaly pass can read
/// the day it sits on.
fn seed_priced_cost(h: &Harness, agent: &Agent, cost_e7: i64, created_at: i64) -> RunId {
    let run_id = RunId::new();
    let conn = Connection::open(h.store.company_dir(&h.company.id).join("company.sqlite")).unwrap();
    conn.execute(
        "INSERT INTO runs (id, agent_id, status, started_at, finished_at, created_at, updated_at)
         VALUES (?1, ?2, 'succeeded', ?3, ?3, ?3, ?3)",
        rusqlite::params![run_id.as_str(), agent.id.as_str(), created_at,],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO costs (id, run_id, agent_id, adapter, model, input_tokens, output_tokens,
             cost_e7, created_at)
         VALUES (?1, ?2, ?3, ?4, NULL, 0, 0, ?5, ?6)",
        rusqlite::params![
            CostId::new().as_str(),
            run_id.as_str(),
            agent.id.as_str(),
            "claude_code",
            cost_e7,
            created_at,
        ],
    )
    .unwrap();
    run_id
}

fn anomalies(h: &Harness, now: i64) -> Vec<InboxItem> {
    h.db.list_inbox_items(true, now)
        .unwrap()
        .items
        .into_iter()
        .filter(|item| item.kind == InboxItemKind::SpendAnomaly)
        .collect()
}

#[tokio::test]
async fn a_spend_spike_becomes_one_inbox_item_per_agent_per_day() {
    let h = harness();
    let mut events = h.engine.subscribe();
    let now: i64 = 1_768_478_400_000;
    let day_start = now.div_euclid(DAY_MS) * DAY_MS;
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");

    // Seven quiet days, then a spike today: 7 × $0.10 (1_000_000 e7) averages $0.10, and $10.00
    // (100_000_000 e7) is 100× it.
    for offset in 1..=7 {
        seed_priced_cost(&h, &ada, 1_000_000, day_start - offset * DAY_MS);
    }
    seed_priced_cost(&h, &ada, 100_000_000, day_start + 3_600_000);
    // Bea only has a quiet day, so the pass must leave her alone.
    seed_priced_cost(&h, &bea, 1_000_000, day_start - DAY_MS);

    h.engine.tick_at(now).await.unwrap();

    let found = anomalies(&h, now);
    assert_eq!(found.len(), 1, "only the spiking agent is an anomaly");
    let item = &found[0];
    assert_eq!(item.agent_id.as_ref(), Some(&ada.id));
    assert_eq!(item.kind, zerohead_core::InboxItemKind::SpendAnomaly);
    assert!(item.title.contains("Ada"), "title was: {}", item.title);
    assert!(item.title.contains("$10.00"), "title was: {}", item.title);
    assert!(item.body.contains("$0.10"), "body was: {}", item.body);
    assert!(item.body.contains("$10.00"), "body was: {}", item.body);

    let published = drain(&mut events);
    assert!(
        published
            .iter()
            .any(|published| matches!(published.event, Event::InboxUpdated { .. })),
        "the anomaly is published"
    );

    // A second pass later on the same day (past the 10-minute check interval) dedupes to the one
    // item and publishes nothing more.
    h.engine.tick_at(now + 15 * 60 * 1000).await.unwrap();
    assert_eq!(anomalies(&h, now).len(), 1);
    assert!(drain(&mut events).is_empty());

    // Once the owner marks it read, even a fresh Engine (restart) on the same day never reopens it.
    h.db.mark_inbox_read(Some(&item.id), None, None, now + 20 * 60 * 1000)
        .unwrap();
    let restarted = Engine::new(h.store.clone(), EngineConfig::default());
    let mut restarted_events = restarted.subscribe();
    restarted.tick_at(now + 25 * 60 * 1000).await.unwrap();
    assert!(drain(&mut restarted_events).is_empty());
    let unread = h.db.list_inbox_items(false, now + 30 * 60 * 1000).unwrap();
    assert_eq!(unread.unread_count, 0);
    assert!(unread.items.is_empty());
}

#[tokio::test]
async fn a_quiet_day_never_becomes_an_anomaly() {
    let h = harness();
    let now: i64 = 1_768_478_400_000;
    let day_start = now.div_euclid(DAY_MS) * DAY_MS;
    let ada = h.agent("Ada");
    let bea = h.agent("Bea");

    for offset in 1..=7 {
        seed_priced_cost(&h, &ada, 1_000_000, day_start - offset * DAY_MS);
    }
    seed_priced_cost(&h, &bea, 1_000_000, day_start - DAY_MS);

    h.engine.tick_at(now).await.unwrap();

    assert!(
        anomalies(&h, now).is_empty(),
        "every agent is within its own usual"
    );
    assert!(drain(&mut h.engine.subscribe()).is_empty());
}
