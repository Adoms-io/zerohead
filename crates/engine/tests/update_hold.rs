//! The hold an update takes (`plan/10` §5), driven with the real adapter and the fake agent: a
//! run going keeps the update waiting and is never cancelled, nothing starts while held, and the
//! wakeups made before and during the hold run once after it. Nothing here starts a real agent.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use rusqlite::Connection;
use serde_json::json;
use tokio::sync::{Notify, Semaphore, mpsc};
use zerohead_core::{
    Actor, AdapterKind, Agent, AgentTrust, Company, Run, RunEvent, RunOutcome, RunStatus, TaskKind,
    TaskPriority, TaskStatus, WakeReason,
};
use zerohead_engine::{Engine, EngineConfig, EngineError};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_store::{CompanyDb, NewAgent, NewTask, RunFilter, Store};

const PATIENCE: Duration = Duration::from_secs(30);

struct Fixture {
    engine: Engine,
    store: Arc<Store>,
    company: Company,
    db: Arc<CompanyDb>,
    _dir: tempfile::TempDir,
}

fn fixture(run_timeout: Duration) -> Fixture {
    fixture_with(run_timeout, Arc::new(zerohead_runner::adapter))
}

fn fixture_with(run_timeout: Duration, adapters: zerohead_engine::AdapterSource) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let company = store.create_company("Acme").unwrap();
    let db = store.company(&company.id).unwrap();
    let engine = Engine::new(
        store.clone(),
        EngineConfig {
            adapters,
            require_connected_harness: false,
            run_timeout,
            mcp_url: None,
            ..EngineConfig::default()
        },
    );
    Fixture {
        engine,
        store,
        company,
        db,
        _dir: dir,
    }
}

/// An adapter whose start can be held open, and whose runs end only when the test says so, so a
/// test decides when a pass is in the middle of launching and when a run's end is written.
struct Parked {
    /// A start has begun.
    entered: Notify,
    /// A start continues for each permit.
    gate: Semaphore,
    senders: Mutex<Vec<mpsc::Sender<RunEvent>>>,
}

impl Parked {
    fn new(open: bool) -> Arc<Parked> {
        Arc::new(Parked {
            entered: Notify::new(),
            gate: Semaphore::new(usize::from(open)),
            senders: Mutex::default(),
        })
    }

    fn factory(self: &Arc<Self>) -> zerohead_engine::AdapterSource {
        let adapter = self.clone();
        Arc::new(move |_| Ok(adapter.clone() as Arc<dyn AgentAdapter>))
    }

    fn finish_all(&self) {
        for sender in self.senders.lock().unwrap().drain(..) {
            sender
                .try_send(RunEvent::Finished {
                    outcome: RunOutcome::Succeeded,
                    exit_code: Some(0),
                    result_text: Some("done".into()),
                    error: None,
                })
                .unwrap();
        }
    }
}

#[async_trait]
impl AgentAdapter for Parked {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, _spec: RunSpec) -> Result<RunHandle, RunnerError> {
        self.entered.notify_one();
        self.gate.acquire().await.unwrap().forget();
        let (sender, events) = mpsc::channel(8);
        sender
            .try_send(RunEvent::Started { pid: 1_000_000_001 })
            .unwrap();
        self.senders.lock().unwrap().push(sender);
        Ok(RunHandle {
            events,
            cancel: CancelHandle::new(),
        })
    }
}

impl Fixture {
    /// An agent run by the fake agent in `scenario` (`""` is the default: it finishes at once).
    fn agent(&self, name: &str, scenario: &str, heartbeat: Option<i64>) -> Agent {
        let mut config = json!({"command": zerohead_fake_agent::binary_path()});
        if !scenario.is_empty() {
            config["env"] = json!({"ZEROHEAD_FAKE_SCENARIO": scenario});
        }
        self.db
            .create_agent(NewAgent {
                name: name.to_owned(),
                title: "Engineer".to_owned(),
                reports_to: None,
                adapter: AdapterKind::ClaudeCode,
                adapter_config: config,
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: heartbeat,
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

    fn task(&self, title: &str, assignee: &Agent) {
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
            .unwrap();
    }

    fn runs(&self) -> Vec<Run> {
        self.db.list_runs(&RunFilter::default(), 500).unwrap()
    }

    fn pending(&self) -> usize {
        self.db.pending_wakeups().unwrap().len()
    }

    async fn settle(&self) {
        tokio::time::timeout(PATIENCE, self.engine.idle())
            .await
            .expect("runs never finished");
    }
}

async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !check() {
        assert!(Instant::now() < deadline, "never happened: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn a_run_going_keeps_the_update_waiting_and_is_not_cancelled() {
    let f = fixture(Duration::from_secs(3));
    let agent = f.agent("Ada", "hang", None);
    f.task("Never ends", &agent);
    f.engine.tick().await.unwrap();
    assert_eq!(f.engine.runs_going(), 1);

    let hold = f.engine.hold_for_update().await;
    // It waits for the run; nothing cuts the run short.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(hold.runs_going(), 1, "the run is still going");
    assert_eq!(f.runs()[0].status, RunStatus::Running, "and not cancelled");

    eventually("the run ends by its own time limit", || {
        hold.runs_going() == 0
    })
    .await;
    f.settle().await;
    let runs = f.runs();
    assert_eq!(runs.len(), 1);
    assert_eq!(
        runs[0].status,
        RunStatus::TimedOut,
        "ended by its own limit, not cancelled"
    );
}

#[tokio::test]
async fn no_run_starts_while_held_and_each_wakeup_runs_once_after() {
    let f = fixture(Duration::from_secs(30));
    let first = f.agent("Ada", "", None);
    let second = f.agent("Bo", "", None);
    f.task("Before the hold", &first);
    assert_eq!(f.pending(), 1);

    let hold = f.engine.hold_for_update().await;
    f.task("During the hold", &second);
    assert_eq!(f.pending(), 2, "a wakeup made during the hold is kept");
    for _ in 0..5 {
        f.engine.tick().await.unwrap();
    }
    f.settle().await;
    assert!(f.runs().is_empty(), "nothing starts while held");
    assert_eq!(f.pending(), 2, "nothing was dropped or changed");

    drop(hold);
    f.engine.tick().await.unwrap();
    f.settle().await;
    f.engine.tick().await.unwrap();
    f.settle().await;
    let runs = f.runs();
    assert_eq!(runs.len(), 2, "each wakeup ran, once");
    assert_eq!(f.pending(), 0);
    let mut agents: Vec<_> = runs.iter().map(|run| run.agent_id.clone()).collect();
    agents.sort();
    agents.dedup();
    assert_eq!(agents.len(), 2, "one run for each agent");
}

#[tokio::test]
async fn the_hold_creates_no_wakeup_not_even_a_heartbeat() {
    let f = fixture(Duration::from_secs(30));
    let agent = f.agent("Ada", "", Some(60));
    let later = agent.created_at + 3 * 3_600_000;

    let hold = f.engine.hold_for_update().await;
    f.engine.tick_at(later).await.unwrap();
    f.settle().await;
    assert_eq!(f.pending(), 0, "a due heartbeat makes no wakeup while held");
    assert!(f.runs().is_empty());
    drop(hold);
    assert_eq!(f.pending(), 0, "and lifting the hold makes none");

    f.engine.tick_at(later).await.unwrap();
    f.settle().await;
    assert_eq!(
        f.runs().len(),
        1,
        "the heartbeat is due once the hold is gone"
    );
}

#[tokio::test]
async fn run_now_while_held_says_so_and_makes_no_wakeup() {
    let f = fixture(Duration::from_secs(30));
    let agent = f.agent("Ada", "", None);
    let hold = f.engine.hold_for_update().await;
    let error = f
        .engine
        .run_now(&f.company.id, &agent.id, None)
        .unwrap_err();
    match error {
        EngineError::Conflict(words) => {
            assert_eq!(
                words,
                "zerohead is updating; this run starts when it is done"
            );
        }
        other => panic!("expected a conflict, got {other:?}"),
    }
    assert_eq!(f.pending(), 0, "no wakeup was made");
    drop(hold);
    f.engine.run_now(&f.company.id, &agent.id, None).unwrap();
    assert_eq!(f.pending(), 1);
    assert_eq!(
        f.db.pending_wakeups().unwrap()[0].reason,
        WakeReason::Manual
    );
}

#[tokio::test]
async fn a_second_hold_is_lifted_with_the_last_one() {
    let f = fixture(Duration::from_secs(30));
    let agent = f.agent("Ada", "", None);
    f.task("Waits", &agent);
    let one = f.engine.hold_for_update().await;
    let two = f.engine.hold_for_update().await;
    drop(one);
    f.engine.tick().await.unwrap();
    f.settle().await;
    assert!(f.runs().is_empty(), "still held by the other");
    drop(two);
    f.engine.tick().await.unwrap();
    f.settle().await;
    assert_eq!(f.runs().len(), 1);
}

#[tokio::test]
async fn a_server_on_trial_starts_no_run_until_the_trial_ends() {
    let f = fixture(Duration::from_secs(30));
    let agent = f.agent("Ada", "", None);
    f.task("Waits for the trial", &agent);
    f.engine.set_on_trial(true);
    for _ in 0..3 {
        f.engine.tick().await.unwrap();
    }
    f.settle().await;
    assert!(f.runs().is_empty(), "no run starts on trial");
    assert_eq!(f.pending(), 1, "the wakeup waits, unchanged");
    let error = f
        .engine
        .run_now(&f.company.id, &agent.id, None)
        .unwrap_err();
    assert!(matches!(error, EngineError::Conflict(_)));

    f.engine.set_on_trial(false);
    f.engine.tick().await.unwrap();
    f.settle().await;
    assert_eq!(f.runs().len(), 1, "the pending wakeup runs once");
}

#[tokio::test]
async fn a_hold_waits_for_a_pass_in_progress_and_counts_the_run_it_claimed() {
    let parked = Parked::new(false);
    let f = fixture_with(Duration::from_secs(30), parked.factory());
    let agent = f.agent("Ada", "", None);
    f.task("Claimed by a pass", &agent);
    let engine = f.engine.clone();
    let pass = tokio::spawn(async move { engine.tick().await });
    parked.entered.notified().await;

    let engine = f.engine.clone();
    let hold = tokio::spawn(async move { engine.hold_for_update().await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !hold.is_finished(),
        "the hold waits for the pass that is claiming a wakeup"
    );

    parked.gate.add_permits(1);
    let hold = hold.await.unwrap();
    assert_eq!(hold.runs_going(), 1, "the claimed run counts");
    pass.await.unwrap().unwrap();
    parked.finish_all();
    eventually("the run ended", || hold.runs_going() == 0).await;
    f.settle().await;
}

#[tokio::test]
async fn the_count_is_not_zero_until_a_runs_end_is_recorded() {
    let parked = Parked::new(true);
    let f = fixture_with(Duration::from_secs(30), parked.factory());
    let agent = f.agent("Ada", "", None);
    f.task("Ends slowly", &agent);
    f.engine.tick().await.unwrap();
    assert_eq!(f.engine.runs_going(), 1);
    // The run's start is written; now the database refuses writes for a moment.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let path = f.store.company_dir(&f.company.id).join("company.sqlite");
    let writer = Connection::open(path).unwrap();
    writer.execute_batch("BEGIN EXCLUSIVE").unwrap();
    parked.finish_all();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        f.engine.runs_going(),
        1,
        "the run's end is not in the database yet"
    );
    writer.execute_batch("COMMIT").unwrap();
    eventually("the run's end was recorded", || f.engine.runs_going() == 0).await;
    f.settle().await;
    assert_eq!(f.runs()[0].status, RunStatus::Succeeded);
}

#[tokio::test]
async fn a_spend_fault_raised_before_the_hold_is_stored_while_held() {
    let f = fixture(Duration::from_secs(30));
    let agent = f.agent("Ada", "", None);
    f.task("Spends", &agent);
    let sql = |sql: &str| {
        let path = f.store.company_dir(&f.company.id).join("company.sqlite");
        Connection::open(path).unwrap().execute_batch(sql).unwrap();
    };
    // Spend cannot be recorded, and neither can the fault: it is held in memory.
    sql("CREATE TRIGGER no_costs BEFORE INSERT ON costs BEGIN SELECT RAISE(ABORT, 'full'); END");
    sql("CREATE TRIGGER no_fault BEFORE INSERT ON spend_fault BEGIN SELECT RAISE(ABORT, 'x'); END");
    f.engine.tick().await.unwrap();
    f.settle().await;
    assert!(f.engine.spend_fault(&f.company.id).unwrap().is_some());
    assert!(f.db.spend_fault().unwrap().is_none(), "not stored yet");

    // The database works again, but an update holds the engine: the fault is still recorded.
    sql("DROP TRIGGER no_fault");
    let hold = f.engine.hold_for_update().await;
    f.engine.tick().await.unwrap();
    assert!(
        f.db.spend_fault().unwrap().is_some(),
        "a held pass still stores a pending fault"
    );
    drop(hold);
}
