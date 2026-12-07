//! The hold an update takes (`plan/10` §5), driven with the real adapter and the fake agent: a
//! run going keeps the update waiting and is never cancelled, nothing starts while held, and the
//! wakeups made before and during the hold run once after it. Nothing here starts a real agent.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use zerohead_core::{
    Actor, AdapterKind, Agent, AgentTrust, Company, Run, RunStatus, TaskKind, TaskPriority,
    TaskStatus, WakeReason,
};
use zerohead_engine::{Engine, EngineConfig, EngineError};
use zerohead_store::{CompanyDb, NewAgent, NewTask, RunFilter, Store};

const PATIENCE: Duration = Duration::from_secs(30);

struct Fixture {
    engine: Engine,
    company: Company,
    db: Arc<CompanyDb>,
    _dir: tempfile::TempDir,
}

fn fixture(run_timeout: Duration) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let company = store.create_company("Acme").unwrap();
    let db = store.company(&company.id).unwrap();
    let engine = Engine::new(
        store,
        EngineConfig {
            adapters: Arc::new(zerohead_runner::adapter),
            require_connected_harness: false,
            run_timeout,
            mcp_url: None,
            ..EngineConfig::default()
        },
    );
    Fixture {
        engine,
        company,
        db,
        _dir: dir,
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
                    parent_task_id: None,
                    created_by: Actor::User,
                    blocked_by: Vec::new(),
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
