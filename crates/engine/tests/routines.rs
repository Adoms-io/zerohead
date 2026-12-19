//! Routines in the engine (`plan/20`): every spending rule with a fixed clock. Scheduler passes
//! are `tick_at` with a made-up time; no real agent and no network. Most rigs allow no runs
//! (`max_runs: 0`), so a pass only decides routines and the tasks they make stay `todo`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::mpsc;
use zerohead_core::{
    AdapterKind, Agent, AgentStatus, AgentTrust, Company, Event, ROUTINE_MAX_PER_DAY, Routine,
    RoutineOutcome, RoutineSchedule, RoutinesCreateParams, RoutinesUpdateParams, RunEvent,
    RunOutcome, Task, TaskStatus, WakeReason, Weekday,
};
use zerohead_engine::{Engine, EngineConfig, EngineError};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_store::{CompanyDb, NewAgent, Store, TaskFilter, TaskPatch};

const PATIENCE: Duration = Duration::from_secs(30);
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

fn at(text: &str) -> i64 {
    text.parse::<jiff::Timestamp>().unwrap().as_millisecond()
}

/// Succeeds every run and starts no process.
struct Stub {
    starts: Mutex<u32>,
}

#[async_trait]
impl AgentAdapter for Stub {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, _spec: RunSpec) -> Result<RunHandle, RunnerError> {
        *self.starts.lock().unwrap() += 1;
        let (sender, events) = mpsc::channel(8);
        tokio::spawn(async move {
            for event in [
                RunEvent::Started { pid: 1 },
                RunEvent::Usage {
                    input_tokens: 1,
                    output_tokens: 1,
                    cost_e7: Some(10),
                },
                RunEvent::Finished {
                    outcome: RunOutcome::Succeeded,
                    exit_code: Some(0),
                    result_text: Some("done".into()),
                    error: None,
                },
            ] {
                let _ = sender.send(event).await;
            }
        });
        Ok(RunHandle {
            events,
            cancel: CancelHandle::new(),
        })
    }
}

struct Rig {
    engine: Engine,
    store: Arc<Store>,
    stub: Arc<Stub>,
    company: Company,
    db: Arc<CompanyDb>,
    agent: Agent,
    dir: tempfile::TempDir,
}

fn rig_with(configure: impl FnOnce(&mut EngineConfig)) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let company = store.create_company("Acme").unwrap();
    let db = store.company(&company.id).unwrap();
    let stub = Arc::new(Stub {
        starts: Mutex::default(),
    });
    let adapter = stub.clone();
    let mut config = EngineConfig {
        mcp_url: Some("http://127.0.0.1:9/mcp".into()),
        require_connected_harness: false,
        max_runs: 0,
        adapters: Arc::new(move |_| Ok(adapter.clone() as Arc<dyn AgentAdapter>)),
        ..EngineConfig::default()
    };
    configure(&mut config);
    let engine = Engine::new(store.clone(), config);
    let agent = db
        .create_agent(NewAgent {
            name: "Ada".into(),
            title: "Operations".into(),
            reports_to: None,
            adapter: AdapterKind::ClaudeCode,
            adapter_config: json!({}),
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
    Rig {
        engine,
        store,
        stub,
        company,
        db,
        agent,
        dir,
    }
}

fn rig() -> Rig {
    rig_with(|_| {})
}

fn daily(at: &str) -> RoutineSchedule {
    RoutineSchedule::Daily { at: at.into() }
}

impl Rig {
    fn routine(&self, schedule: RoutineSchedule, zone: &str, now: i64) -> Routine {
        self.engine
            .create_routine(
                RoutinesCreateParams {
                    company_id: self.company.id.clone(),
                    title: "Morning check".into(),
                    instructions: "Read the inbox and say what needs me.".into(),
                    agent_id: self.agent.id.clone(),
                    schedule,
                    time_zone: zone.into(),
                    paused: None,
                    notify: None,
                },
                now,
            )
            .unwrap()
    }

    async fn pass(&self, now: i64) {
        self.engine.tick_at(now).await.unwrap();
    }

    fn get(&self, routine: &Routine) -> Routine {
        self.db.get_routine(&routine.id).unwrap()
    }

    fn tasks_of(&self, routine: &Routine) -> Vec<Task> {
        self.db
            .list_tasks(&TaskFilter {
                routine_id: Some(routine.id.clone()),
                ..TaskFilter::default()
            })
            .unwrap()
    }

    fn all_tasks(&self) -> Vec<Task> {
        self.db.list_tasks(&TaskFilter::default()).unwrap()
    }

    fn close(&self, task: &Task) {
        self.db
            .update_task(
                &task.id,
                TaskPatch {
                    status: Some(TaskStatus::Done),
                    ..TaskPatch::default()
                },
            )
            .unwrap();
    }

    fn activity(&self, action: &str) -> usize {
        self.db
            .list_activity(500)
            .unwrap()
            .iter()
            .filter(|row| row.action == action)
            .count()
    }
}

#[tokio::test]
async fn a_due_routine_makes_one_task_whose_assignment_wakeup_is_its_only_wakeup() {
    let rig = rig();
    // 2026-12-09 08:00 in Kuala Lumpur is 00:00 UTC.
    let now = at("2026-12-09T00:00:00Z");
    let routine = rig.routine(daily("09:00"), "Asia/Kuala_Lumpur", now);
    assert_eq!(routine.next_due_at, Some(at("2026-12-09T01:00:00Z")));

    rig.pass(at("2026-12-09T00:59:00Z")).await;
    assert!(rig.all_tasks().is_empty());

    let mut events = rig.engine.subscribe();
    rig.pass(at("2026-12-09T01:00:02Z")).await;
    let tasks = rig.tasks_of(&routine);
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(task.title, "Morning check — 9 Dec 2026");
    assert_eq!(task.description, "Read the inbox and say what needs me.");
    assert_eq!(task.assignee_agent_id.as_ref(), Some(&rig.agent.id));
    assert_eq!(task.status, TaskStatus::Todo);
    let wakeups = rig.db.pending_wakeups().unwrap();
    assert_eq!(wakeups.len(), 1);
    assert_eq!(wakeups[0].reason, WakeReason::Assignment);
    assert_eq!(wakeups[0].task_id.as_ref(), Some(&task.id));

    let after = rig.get(&routine);
    assert_eq!(after.last_outcome, Some(RoutineOutcome::Created));
    assert_eq!(after.open_task_id.as_ref(), Some(&task.id));
    assert_eq!(after.next_due_at, Some(at("2026-12-10T01:00:00Z")));
    let mut seen = Vec::new();
    while let Ok(published) = events.try_recv() {
        seen.push(published.event);
    }
    assert!(
        seen.iter()
            .any(|event| matches!(event, Event::TaskCreated { task: t } if t.id == task.id))
    );
    assert!(
        seen.iter().any(
            |event| matches!(event, Event::RoutineUpdated { routine: r } if r.id == routine.id)
        )
    );
}

#[tokio::test]
async fn the_routines_task_starts_a_run_through_its_assignment_wakeup() {
    let rig = rig_with(|config| config.max_runs = 2);
    let now = at("2026-12-09T08:59:00Z");
    let routine = rig.routine(daily("09:00"), "UTC", now);
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    tokio::time::timeout(PATIENCE, rig.engine.idle())
        .await
        .expect("the run never finished");
    assert_eq!(*rig.stub.starts.lock().unwrap(), 1);
    assert_eq!(rig.tasks_of(&routine).len(), 1);
}

#[tokio::test]
async fn two_hundred_passes_in_the_same_minute_make_one_task() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    let due = at("2026-12-09T09:00:00Z");
    for i in 0..200 {
        rig.pass(due + i * 250).await;
    }
    assert_eq!(rig.tasks_of(&routine).len(), 1);
    assert_eq!(rig.db.pending_wakeups().unwrap().len(), 1);
    assert_eq!(rig.activity("routine.task_created"), 1);
    assert_eq!(rig.activity("routine.skipped"), 0);
}

#[tokio::test]
async fn midnight_is_the_new_day_in_the_routines_zone() {
    let rig = rig();
    // Midnight in Tokyo is 15:00 UTC the day before.
    let routine = rig.routine(daily("00:00"), "Asia/Tokyo", at("2026-12-09T12:00:00Z"));
    assert_eq!(routine.next_due_at, Some(at("2026-12-09T15:00:00Z")));
    rig.pass(at("2026-12-09T15:00:00Z")).await;
    let tasks = rig.tasks_of(&routine);
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "Morning check — 10 Dec 2026");
    assert_eq!(
        rig.get(&routine).next_due_at,
        Some(at("2026-12-10T15:00:00Z"))
    );
}

#[tokio::test]
async fn a_time_lost_to_the_clocks_going_forward_is_due_after_the_gap() {
    let rig = rig();
    // New York, 14 March 2027: 02:00 EST jumps to 03:00 EDT, so 02:30 does not exist that day.
    // jiff's default puts it at 03:30 EDT (07:30 UTC); the day before is 02:30 EST (07:30 UTC)
    // and the day after 02:30 EDT (06:30 UTC).
    let routine = rig.routine(
        daily("02:30"),
        "America/New_York",
        at("2027-03-13T00:00:00Z"),
    );
    assert_eq!(routine.next_due_at, Some(at("2027-03-13T07:30:00Z")));
    rig.pass(at("2027-03-13T07:30:00Z")).await;
    assert_eq!(
        rig.get(&routine).next_due_at,
        Some(at("2027-03-14T07:30:00Z"))
    );
    rig.close(&rig.tasks_of(&routine)[0]);
    rig.pass(at("2027-03-14T07:30:00Z")).await;
    assert_eq!(rig.tasks_of(&routine).len(), 2);
    assert_eq!(
        rig.get(&routine).next_due_at,
        Some(at("2027-03-15T06:30:00Z"))
    );
}

#[tokio::test]
async fn a_time_that_happens_twice_when_the_clocks_go_back_is_due_once() {
    let rig = rig();
    // New York, 1 November 2026: 01:30 happens at 05:30 UTC (EDT) and again at 06:30 UTC (EST).
    let routine = rig.routine(
        daily("01:30"),
        "America/New_York",
        at("2026-11-01T00:00:00Z"),
    );
    assert_eq!(routine.next_due_at, Some(at("2026-11-01T05:30:00Z")));
    rig.pass(at("2026-11-01T05:30:00Z")).await;
    rig.close(&rig.tasks_of(&routine)[0]);
    for minute in 0..90 {
        rig.pass(at("2026-11-01T05:31:00Z") + minute * MINUTE).await;
    }
    assert_eq!(rig.tasks_of(&routine).len(), 1);
    assert_eq!(
        rig.get(&routine).next_due_at,
        Some(at("2026-11-02T06:30:00Z"))
    );
}

#[tokio::test]
async fn a_computer_asleep_for_days_makes_up_nothing() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    // The next pass comes three days later, at 10:00: three due times passed, none is made up.
    rig.pass(at("2026-12-12T10:00:00Z")).await;
    assert!(rig.all_tasks().is_empty());
    assert_eq!(
        rig.get(&routine).next_due_at,
        Some(at("2026-12-13T09:00:00Z"))
    );
    rig.pass(at("2026-12-13T09:00:00Z")).await;
    assert_eq!(rig.tasks_of(&routine).len(), 1);
}

#[tokio::test]
async fn after_a_start_only_the_next_due_time_counts() {
    let rig = rig();
    let routine = rig.routine(
        RoutineSchedule::EveryHours { hours: 2 },
        "UTC",
        at("2026-12-09T08:00:00Z"),
    );
    assert_eq!(routine.next_due_at, Some(at("2026-12-09T10:00:00Z")));
    // The computer was off for days; a fresh server on the same data starts at 13:05 on the
    // 12th. Its first due time is the next one on the routine's two-hour beat, 14:00.
    let restarted = Engine::new(
        rig.store.clone(),
        EngineConfig {
            require_connected_harness: false,
            max_runs: 0,
            ..EngineConfig::default()
        },
    );
    restarted
        .routines_after_start(at("2026-12-12T13:05:00Z"))
        .unwrap();
    assert_eq!(
        rig.get(&routine).next_due_at,
        Some(at("2026-12-12T14:00:00Z"))
    );
    restarted.tick_at(at("2026-12-12T13:06:00Z")).await.unwrap();
    assert!(rig.all_tasks().is_empty());
    restarted.tick_at(at("2026-12-12T14:00:00Z")).await.unwrap();
    assert_eq!(rig.tasks_of(&routine).len(), 1);
}

#[tokio::test]
async fn a_routine_resumed_after_a_pause_makes_up_nothing() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    let paused = rig
        .engine
        .pause_routine(&rig.company.id, &routine.id, at("2026-12-09T08:30:00Z"))
        .unwrap();
    assert!(paused.paused);
    assert_eq!(paused.next_due_at, None);
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    rig.pass(at("2026-12-10T09:00:00Z")).await;
    assert!(rig.all_tasks().is_empty());
    let resumed = rig
        .engine
        .resume_routine(&rig.company.id, &routine.id, at("2026-12-11T09:05:00Z"))
        .unwrap();
    assert_eq!(resumed.next_due_at, Some(at("2026-12-12T09:00:00Z")));
    rig.pass(at("2026-12-11T09:06:00Z")).await;
    assert!(rig.all_tasks().is_empty());
}

#[tokio::test]
async fn while_the_last_task_is_open_the_routine_makes_nothing_and_says_so() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    rig.pass(at("2026-12-10T09:00:00Z")).await;
    assert_eq!(rig.tasks_of(&routine).len(), 1);
    let after = rig.get(&routine);
    assert_eq!(after.last_outcome, Some(RoutineOutcome::Skipped));
    assert_eq!(
        after.last_note.as_deref(),
        Some("Skipped: the last one is still open.")
    );
    assert_eq!(rig.activity("routine.skipped"), 1);
    assert_eq!(rig.db.pending_wakeups().unwrap().len(), 1);

    rig.close(&rig.tasks_of(&routine)[0]);
    rig.pass(at("2026-12-11T09:00:00Z")).await;
    assert_eq!(rig.tasks_of(&routine).len(), 2);
}

#[tokio::test]
async fn a_paused_agent_gets_nothing_and_the_routine_says_why() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    rig.db
        .set_agent_status(&rig.agent.id, AgentStatus::Paused)
        .unwrap();
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    assert!(rig.all_tasks().is_empty());
    assert_eq!(rig.db.pending_wakeups().unwrap().len(), 0);
    let after = rig.get(&routine);
    assert_eq!(after.last_note.as_deref(), Some("Skipped: Ada is paused."));
    assert!(!after.paused);
    assert_eq!(after.next_due_at, Some(at("2026-12-10T09:00:00Z")));
    // Resuming the agent does not make up the time it missed.
    rig.db
        .set_agent_status(&rig.agent.id, AgentStatus::Active)
        .unwrap();
    rig.pass(at("2026-12-09T09:01:00Z")).await;
    assert!(rig.all_tasks().is_empty());
}

#[tokio::test]
async fn archiving_the_agent_pauses_its_routines_and_resuming_one_is_refused() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    let mut events = rig.engine.subscribe();
    rig.engine
        .archive_agent(&rig.company.id, &rig.agent.id)
        .unwrap();
    let after = rig.get(&routine);
    assert!(after.paused);
    assert_eq!(after.next_due_at, None);
    assert_eq!(after.last_outcome, Some(RoutineOutcome::Paused));
    assert_eq!(
        after.last_note.as_deref(),
        Some("Paused: Ada was archived.")
    );
    let mut announced = false;
    while let Ok(published) = events.try_recv() {
        announced |= matches!(published.event, Event::RoutineUpdated { routine: r } if r.id == routine.id && r.paused);
    }
    assert!(announced);
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    assert!(rig.all_tasks().is_empty());
    let refused = rig
        .engine
        .resume_routine(&rig.company.id, &routine.id, at("2026-12-09T09:01:00Z"))
        .unwrap_err();
    assert!(matches!(refused, EngineError::Store(_)), "{refused}");
    assert!(refused.to_string().contains("archived"), "{refused}");
    let run_now = rig
        .engine
        .run_routine_now(&rig.company.id, &routine.id, at("2026-12-09T09:01:00Z"))
        .unwrap_err();
    assert!(
        run_now.to_string().contains("Ada was archived"),
        "{run_now}"
    );

    // Deleted for good: it stays paused and can still not be resumed.
    rig.engine
        .delete_agent(&rig.company.id, &rig.agent.id)
        .unwrap();
    assert!(rig.get(&routine).paused);
    assert!(
        rig.engine
            .resume_routine(&rig.company.id, &routine.id, at("2026-12-09T09:02:00Z"))
            .is_err()
    );
}

#[tokio::test]
async fn an_agent_deleted_under_a_running_routine_pauses_it_at_its_due_time() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    // As if the agent had gone some other way than the archive (a database edited by hand).
    let conn = rusqlite::Connection::open(
        rig.dir
            .path()
            .join("companies")
            .join(rig.company.id.as_str())
            .join("company.sqlite"),
    );
    let conn = match conn {
        Ok(conn) => conn,
        Err(error) => panic!("{error}"),
    };
    conn.execute(
        "UPDATE agents SET deleted_at = 1, archived_at = 1 WHERE id = ?1",
        [rig.agent.id.as_str()],
    )
    .unwrap();
    drop(conn);
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    assert!(rig.all_tasks().is_empty());
    let after = rig.get(&routine);
    assert!(after.paused);
    assert_eq!(
        after.last_note.as_deref(),
        Some("Paused: its agent was deleted.")
    );
}

#[tokio::test]
async fn an_agent_whose_tool_is_not_connected_gets_nothing() {
    let rig = rig_with(|config| config.require_connected_harness = true);
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    assert!(rig.all_tasks().is_empty());
    let note = rig.get(&routine).last_note.unwrap();
    assert!(
        note.starts_with("Skipped: Connect Claude Code first."),
        "{note}"
    );
}

#[tokio::test]
async fn during_an_update_a_due_routine_makes_nothing_and_run_now_is_refused() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    let hold = rig.engine.hold_for_update().await;
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    assert!(rig.all_tasks().is_empty());
    let after = rig.get(&routine);
    assert_eq!(
        after.last_note.as_deref(),
        Some("Skipped: zerohead was updating.")
    );
    assert_eq!(after.next_due_at, Some(at("2026-12-10T09:00:00Z")));
    let refused = rig
        .engine
        .run_routine_now(&rig.company.id, &routine.id, at("2026-12-09T09:01:00Z"))
        .unwrap_err();
    assert!(matches!(refused, EngineError::Conflict(_)), "{refused}");
    drop(hold);
    rig.pass(at("2026-12-09T09:02:00Z")).await;
    assert!(rig.all_tasks().is_empty());
}

#[tokio::test]
async fn run_now_makes_one_task_at_once_under_the_same_rules() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    let (after, task) = rig
        .engine
        .run_routine_now(&rig.company.id, &routine.id, at("2026-12-09T07:00:00Z"))
        .unwrap();
    assert_eq!(task.title, "Morning check — 9 Dec 2026");
    assert_eq!(after.open_task_id.as_ref(), Some(&task.id));
    // Its due time does not move.
    assert_eq!(after.next_due_at, routine.next_due_at);
    assert_eq!(rig.db.pending_wakeups().unwrap().len(), 1);

    // A second press while that task is open makes nothing.
    let refused = rig
        .engine
        .run_routine_now(&rig.company.id, &routine.id, at("2026-12-09T07:00:01Z"))
        .unwrap_err();
    assert_eq!(refused.to_string(), "The last one is still open.");
    // Closed, but less than an hour later: refused too.
    rig.close(&task);
    let refused = rig
        .engine
        .run_routine_now(&rig.company.id, &routine.id, at("2026-12-09T07:30:00Z"))
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "The last one was made less than an hour before."
    );
    assert_eq!(rig.tasks_of(&routine).len(), 1);
    // The 09:00 due time is two hours after it: made.
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    assert_eq!(rig.tasks_of(&routine).len(), 2);
}

#[tokio::test]
async fn every_hour_makes_at_most_one_task_an_hour_and_never_closer() {
    let rig = rig();
    let start = at("2026-12-09T00:00:00Z");
    let routine = rig.routine(RoutineSchedule::EveryHours { hours: 1 }, "UTC", start);
    // Twenty-six hours of passes every ten minutes, the agent closing each task at once.
    let mut now = start;
    while now <= start + 26 * HOUR {
        rig.pass(now).await;
        for task in rig.tasks_of(&routine) {
            if !task.status.is_closed() {
                rig.close(&task);
            }
        }
        now += 10 * MINUTE;
    }
    let tasks = rig.tasks_of(&routine);
    assert_eq!(tasks.len(), 26);
    for pair in tasks.windows(2) {
        assert!(pair[1].created_at - pair[0].created_at >= HOUR);
    }
    // Pressed half an hour after the last: refused, as it already made 24 in the last day.
    let refused = rig
        .engine
        .run_routine_now(
            &rig.company.id,
            &routine.id,
            start + 26 * HOUR + 30 * MINUTE,
        )
        .unwrap_err();
    assert_eq!(refused.to_string(), "It made 24 tasks in the last day.");
}

#[tokio::test]
async fn a_routine_never_makes_more_than_its_day_allows() {
    let rig = rig();
    let routine = rig.routine(
        RoutineSchedule::EveryHours { hours: 1 },
        "UTC",
        at("2026-12-09T00:00:00Z"),
    );
    // Twenty-four closed tasks of it in the last day, as a hand-edited database might hold.
    let due = rig.get(&routine).next_due_at.unwrap();
    let path = rig
        .dir
        .path()
        .join("companies")
        .join(rig.company.id.as_str())
        .join("company.sqlite");
    for n in 1..=i64::from(ROUTINE_MAX_PER_DAY) {
        let task = rig
            .engine
            .create_task(
                &rig.company.id,
                zerohead_store::NewTask {
                    title: format!("Earlier {n}"),
                    description: String::new(),
                    status: TaskStatus::Done,
                    kind: zerohead_core::TaskKind::Work,
                    priority: zerohead_core::TaskPriority::Medium,
                    project_id: None,
                    assignee_agent_id: None,
                    assignee_team_id: None,
                    parent_task_id: None,
                    created_by: zerohead_core::Actor::User,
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
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE tasks SET routine_id = ?2, routine_slot_at = ?3 WHERE id = ?1",
            rusqlite::params![
                task.id.as_str(),
                routine.id.as_str(),
                due - n * 50 * MINUTE + 2 * HOUR
            ],
        )
        .unwrap();
    }
    rig.pass(due).await;
    assert_eq!(rig.tasks_of(&routine).len(), ROUTINE_MAX_PER_DAY as usize);
    assert_eq!(
        rig.get(&routine).last_note.as_deref(),
        Some("Skipped: it made 24 tasks in the last day.")
    );
}

#[tokio::test]
async fn weekdays_make_tasks_only_on_the_days_chosen() {
    let rig = rig();
    let routine = rig.routine(
        RoutineSchedule::Weekdays {
            days: vec![Weekday::Mon, Weekday::Wed],
            at: "09:00".into(),
        },
        "Europe/London",
        // Monday 7 December 2026.
        at("2026-12-07T00:00:00Z"),
    );
    for day in 0..7 {
        let due = at("2026-12-07T09:00:00Z") + day * DAY;
        rig.pass(due).await;
        for task in rig.tasks_of(&routine) {
            if !task.status.is_closed() {
                rig.close(&task);
            }
        }
    }
    let titles: Vec<String> = rig
        .tasks_of(&routine)
        .into_iter()
        .map(|task| task.title)
        .collect();
    assert_eq!(
        titles,
        ["Morning check — 7 Dec 2026", "Morning check — 9 Dec 2026"]
    );
}

#[tokio::test]
async fn bad_settings_are_refused_in_plain_words() {
    let rig = rig();
    let create = |schedule: RoutineSchedule, zone: &str, title: &str| {
        rig.engine
            .create_routine(
                RoutinesCreateParams {
                    company_id: rig.company.id.clone(),
                    title: title.into(),
                    instructions: String::new(),
                    agent_id: rig.agent.id.clone(),
                    schedule,
                    time_zone: zone.into(),
                    paused: None,
                    notify: None,
                },
                at("2026-12-09T00:00:00Z"),
            )
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        create(daily("09:00"), "Mars/Olympus", "Check"),
        "zerohead does not know the time zone \"Mars/Olympus\". Use a name such as Europe/London."
    );
    // A name in the time-zone database that is no place, and that browsers do not know.
    assert_eq!(
        create(daily("09:00"), "Factory", "Check"),
        "zerohead does not know the time zone \"Factory\". Use a name such as Europe/London."
    );
    assert_eq!(
        create(daily("9am"), "UTC", "Check"),
        "\"9am\" is not a time like 09:00."
    );
    assert_eq!(
        create(RoutineSchedule::EveryHours { hours: 0 }, "UTC", "Check"),
        "Every 1 to 24 hours, as a whole number."
    );
    assert_eq!(
        create(
            RoutineSchedule::Weekdays {
                days: vec![],
                at: "09:00".into()
            },
            "UTC",
            "Check"
        ),
        "Choose at least one day."
    );
    assert_eq!(
        create(daily("09:00"), "UTC", "  "),
        "Give the routine a title."
    );
    assert!(rig.db.list_routines(None).unwrap().is_empty());

    // A change of time zone is checked the same way, and a new schedule counts from now.
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T00:00:00Z"));
    let refused = rig
        .engine
        .update_routine(
            RoutinesUpdateParams {
                company_id: rig.company.id.clone(),
                routine_id: routine.id.clone(),
                title: None,
                instructions: None,
                agent_id: None,
                schedule: None,
                time_zone: Some("Nowhere/Here".into()),
                notify: None,
            },
            at("2026-12-09T01:00:00Z"),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("Nowhere/Here"));
    let moved = rig
        .engine
        .update_routine(
            RoutinesUpdateParams {
                company_id: rig.company.id.clone(),
                routine_id: routine.id.clone(),
                title: None,
                instructions: None,
                agent_id: None,
                schedule: Some(daily("08:00")),
                time_zone: Some("Europe/Paris".into()),
                notify: None,
            },
            at("2026-12-09T08:00:00Z"),
        )
        .unwrap();
    // 08:00 in Paris on the 9th (07:00 UTC) has passed: the next is the 10th.
    assert_eq!(moved.next_due_at, Some(at("2026-12-10T07:00:00Z")));
}

/// What a held agent's routine did at 09:00: nothing made, nothing woken, and the reason said.
async fn held_at_nine(rig: &Rig, routine: &Routine) -> Routine {
    rig.pass(at("2026-12-09T09:00:00Z")).await;
    assert!(rig.all_tasks().is_empty(), "a held agent got a task");
    assert_eq!(rig.db.pending_wakeups().unwrap().len(), 0);
    let after = rig.get(routine);
    assert_eq!(after.last_outcome, Some(RoutineOutcome::Skipped));
    assert!(!after.paused);
    assert_eq!(after.next_due_at, Some(at("2026-12-10T09:00:00Z")));
    after
}

#[tokio::test]
async fn an_agent_held_by_a_budget_gets_nothing_and_the_routine_says_why() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    // A budget of nothing that stops runs: Ada is held by it from the first pass.
    rig.engine
        .set_budget(
            &rig.company.id,
            zerohead_core::BudgetsSetParams {
                company_id: rig.company.id.clone(),
                scope: zerohead_core::BudgetScope::Agent,
                agent_id: Some(rig.agent.id.clone()),
                team_id: None,
                limit_e7: 0,
                warn_percent: None,
                hard_stop: Some(true),
                reservation_e7: None,
            },
        )
        .unwrap();
    let after = held_at_nine(&rig, &routine).await;
    let note = after.last_note.unwrap();
    assert!(note.starts_with("Skipped: Ada is held"), "{note}");
}

#[tokio::test]
async fn while_spend_cannot_be_recorded_the_routine_makes_nothing() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    rig.db
        .raise_spend_fault(&zerohead_core::SpendFault {
            raised_at: at("2026-12-09T08:30:00Z"),
            run_id: None,
            detail: "the cost record could not be written".into(),
        })
        .unwrap();
    let after = held_at_nine(&rig, &routine).await;
    assert_eq!(
        after.last_note.as_deref(),
        Some("Skipped: spend could not be recorded, so no run can start until it is acknowledged.")
    );
}

#[tokio::test]
async fn an_agent_at_its_tools_usage_limit_gets_nothing_and_the_routine_says_why() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    // A run reported its 5-hour window full until 13:00; the pass works the hold out from it.
    rig.store
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "5-hour",
            100.0,
            Some(at("2026-12-09T13:00:00Z")),
            at("2026-12-09T08:30:00Z"),
        )
        .unwrap();
    let after = held_at_nine(&rig, &routine).await;
    assert_eq!(
        after.last_note.as_deref(),
        Some("Skipped: Ada's tool is at its usage limit.")
    );
}

#[tokio::test]
async fn run_now_counts_a_usage_limit_reported_since_the_last_pass() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    // A pass at 08:00 found the tool free.
    rig.pass(at("2026-12-09T08:00:00Z")).await;
    // A run then reported its 5-hour window full; no pass has run since.
    rig.store
        .upsert_usage_window(
            AdapterKind::ClaudeCode,
            "5-hour",
            100.0,
            Some(at("2026-12-09T13:00:00Z")),
            at("2026-12-09T08:10:00Z"),
        )
        .unwrap();
    let refused = rig
        .engine
        .run_routine_now(&rig.company.id, &routine.id, at("2026-12-09T08:11:00Z"))
        .unwrap_err();
    assert_eq!(refused.to_string(), "Ada's tool is at its usage limit.");
    assert!(rig.all_tasks().is_empty());
    assert!(rig.db.pending_wakeups().unwrap().is_empty());
}

#[tokio::test]
async fn a_start_gives_a_running_routine_with_no_due_time_its_next_one() {
    let rig = rig();
    let routine = rig.routine(daily("09:00"), "UTC", at("2026-12-09T08:00:00Z"));
    // Left running with no due time (an older build, or a database edited by hand).
    let conn = rusqlite::Connection::open(
        rig.dir
            .path()
            .join("companies")
            .join(rig.company.id.as_str())
            .join("company.sqlite"),
    )
    .unwrap();
    conn.execute(
        "UPDATE routines SET next_due_at = NULL WHERE id = ?1",
        [routine.id.as_str()],
    )
    .unwrap();
    assert_eq!(rig.get(&routine).next_due_at, None);
    rig.engine
        .routines_after_start(at("2026-12-10T10:00:00Z"))
        .unwrap();
    assert_eq!(
        rig.get(&routine).next_due_at,
        Some(at("2026-12-11T09:00:00Z"))
    );
}
