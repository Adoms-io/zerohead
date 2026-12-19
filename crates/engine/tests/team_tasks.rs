//! A task given to a team (`plan/22` milestone 3): it wakes the agent above once, and nobody
//! again while it stays with the team. A team at the top, or a paused agent above, wakes
//! nobody: the task waits for the owner. A team's memory (`plan/22` milestone 4) is in the
//! prompt of its people and the agent above, and of nobody else. The adapter plays a script and
//! starts no process.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use zerohead_core::{
    Actor, AdapterKind, Agent, AgentStatus, AgentTrust, Company, Run, RunEvent, RunOutcome, Task,
    TaskKind, TaskPriority, TaskStatus, Team, TeamPlace, WakeReason, now_ms,
};
use zerohead_engine::{Engine, EngineConfig};
use zerohead_runner::{AgentAdapter, CancelHandle, RunHandle, RunSpec, RunnerError};
use zerohead_store::{CompanyDb, NewAgent, NewTask, RunFilter, Store, TaskPatch};

const PATIENCE: Duration = Duration::from_secs(30);

struct Stub {
    fail: Mutex<bool>,
    specs: Mutex<Vec<RunSpec>>,
}

#[async_trait]
impl AgentAdapter for Stub {
    fn kind(&self) -> AdapterKind {
        AdapterKind::ClaudeCode
    }

    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError> {
        self.specs.lock().unwrap().push(spec);
        let outcome = if *self.fail.lock().unwrap() {
            RunOutcome::Failed
        } else {
            RunOutcome::Succeeded
        };
        let (sender, events) = tokio::sync::mpsc::channel(8);
        tokio::spawn(async move {
            for event in [
                RunEvent::Started { pid: 1 },
                RunEvent::Finished {
                    outcome,
                    exit_code: Some(0),
                    result_text: Some("looked".into()),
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

struct Harness {
    engine: Engine,
    company: Company,
    db: Arc<CompanyDb>,
    stub: Arc<Stub>,
    _dir: tempfile::TempDir,
}

fn harness() -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(dir.path()).unwrap());
    let company = store.create_company("Acme").unwrap();
    let db = store.company(&company.id).unwrap();
    let stub = Arc::new(Stub {
        fail: Mutex::new(false),
        specs: Mutex::default(),
    });
    let adapter = stub.clone();
    let engine = Engine::new(
        store,
        EngineConfig {
            mcp_url: Some("http://127.0.0.1:9/mcp".into()),
            max_runs: 4,
            runs_per_hour: 100,
            require_connected_harness: false,
            adapters: Arc::new(move |_| Ok(adapter.clone() as Arc<dyn AgentAdapter>)),
            ..EngineConfig::default()
        },
    );
    Harness {
        engine,
        company,
        db,
        stub,
        _dir: dir,
    }
}

impl Harness {
    fn agent(&self, name: &str, reports_to: Option<&Agent>) -> Agent {
        self.db
            .create_agent(NewAgent {
                name: name.to_owned(),
                title: "Engineer".to_owned(),
                reports_to: reports_to.map(|a| a.id.clone()),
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
            .unwrap()
    }

    fn team(&self, name: &str, under: Option<&Agent>) -> Team {
        self.db
            .create_team(
                name,
                &TeamPlace {
                    agent_id: under.map(|a| a.id.clone()),
                    team_id: None,
                },
            )
            .unwrap()
    }

    fn join(&self, agent: &Agent, team: &Team) {
        let agent = self.db.get_agent(&agent.id).unwrap();
        self.db
            .save_agent_and_team(&agent, Some(Some(&team.id)))
            .unwrap();
    }

    fn give(&self, title: &str, team: &Team) -> Task {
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
                    assignee_agent_id: None,
                    assignee_team_id: Some(team.id.clone()),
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

    fn update(&self, task: &Task, patch: TaskPatch) -> Task {
        self.engine
            .update_task(&self.company.id, &Actor::User, &task.id, patch)
            .unwrap()
    }

    fn pending_for(&self, agent: &Agent) -> Vec<WakeReason> {
        self.db
            .pending_wakeups()
            .unwrap()
            .into_iter()
            .filter(|w| w.agent_id == agent.id)
            .map(|w| w.reason)
            .collect()
    }

    async fn settle(&self) {
        for _ in 0..3 {
            self.engine.tick_at(now_ms()).await.unwrap();
            tokio::time::timeout(PATIENCE, self.engine.idle())
                .await
                .expect("runs never finished");
        }
    }

    fn runs_of(&self, agent: &Agent) -> Vec<Run> {
        self.db
            .list_runs(&RunFilter::default(), 500)
            .unwrap()
            .into_iter()
            .filter(|r| r.agent_id == agent.id)
            .collect()
    }

    fn task(&self, task: &Task) -> Task {
        self.db.get_task(&task.id).unwrap()
    }
}

#[tokio::test]
async fn a_task_given_to_a_team_wakes_the_agent_above_once_and_never_again() {
    for fail in [false, true] {
        let h = harness();
        *h.stub.fail.lock().unwrap() = fail;
        let cora = h.agent("Cora", None);
        let design = h.team("Design", Some(&cora));
        let dee = h.agent("Dee", None);
        h.join(&dee, &design);

        let task = h.give("Draw the logo", &design);
        assert_eq!(task.assignee_team_id.as_ref(), Some(&design.id));
        assert_eq!(task.assignee_agent_id, None);
        assert_eq!(task.asked_agent_id.as_ref(), Some(&cora.id));
        assert_eq!(h.pending_for(&cora), [WakeReason::Assignment]);
        assert!(h.pending_for(&dee).is_empty());

        h.settle().await;
        assert_eq!(h.runs_of(&cora).len(), 1, "the agent above ran once");
        let prompt = h.stub.specs.lock().unwrap()[0].prompt.clone();
        assert!(prompt.contains("task_assign"), "{prompt}");
        assert!(prompt.contains(&format!("Dee ({})", dee.id)), "{prompt}");
        let now = h.task(&task);
        assert_eq!(
            now.status,
            TaskStatus::Todo,
            "a team's task is not done by itself"
        );
        assert_eq!(now.assignee_team_id.as_ref(), Some(&design.id));
        assert_eq!(now.asked_agent_id, None, "it was asked and its run ended");

        // Nothing else wakes it while the task stays with the team.
        h.engine
            .add_comment(&h.company.id, &Actor::User, &task.id, "Any news?")
            .unwrap();
        h.update(
            &task,
            TaskPatch {
                assignee_team_id: Some(Some(design.id.clone())),
                assignee_agent_id: Some(None),
                title: Some("Draw the logo again".into()),
                ..TaskPatch::default()
            },
        );
        h.update(
            &task,
            TaskPatch {
                status: Some(TaskStatus::Done),
                ..TaskPatch::default()
            },
        );
        h.update(
            &task,
            TaskPatch {
                status: Some(TaskStatus::Todo),
                ..TaskPatch::default()
            },
        );
        h.settle().await;
        assert_eq!(h.runs_of(&cora).len(), 1, "never re-woken (fail: {fail})");
        assert!(h.runs_of(&dee).is_empty());
        assert!(h.pending_for(&cora).is_empty());
    }
}

#[tokio::test]
async fn a_team_at_the_top_or_under_a_paused_agent_waits_for_the_owner() {
    let h = harness();
    let top = h.team("Ops", None);
    let task = h.give("Count the chairs", &top);
    assert_eq!(task.asked_agent_id, None);
    assert!(h.db.pending_wakeups().unwrap().is_empty());

    let cora = h.agent("Cora", None);
    let design = h.team("Design", Some(&cora));
    h.db.set_agent_status(&cora.id, AgentStatus::Paused)
        .unwrap();
    let task = h.give("Draw the logo", &design);
    assert_eq!(task.asked_agent_id, None);
    assert!(h.pending_for(&cora).is_empty());
    h.db.set_agent_status(&cora.id, AgentStatus::Active)
        .unwrap();
    h.settle().await;
    assert!(h.runs_of(&cora).is_empty(), "resuming does not ask again");
}

#[tokio::test]
async fn the_asked_agent_runs_only_while_it_is_still_the_agent_above() {
    let h = harness();
    let mia = h.agent("Mia", None);
    let cora = h.agent("Cora", Some(&mia));
    let bo = h.agent("Bo", None);
    let design = h.team("Design", Some(&cora));

    // The team moves under Bo before Cora runs: Cora's wakeup is dropped, Bo is not woken.
    let task = h.give("Draw the logo", &design);
    h.db.update_team(
        &design.id,
        None,
        Some(&TeamPlace {
            agent_id: Some(bo.id.clone()),
            team_id: None,
        }),
    )
    .unwrap();
    h.settle().await;
    assert!(h.runs_of(&cora).is_empty());
    assert!(h.runs_of(&bo).is_empty());
    assert!(h.db.pending_wakeups().unwrap().is_empty());
    // Cora is no longer the one who can pick, so the ask is gone and the owner is asked; moving
    // the team back under Cora does not make it look handled again.
    assert_eq!(h.task(&task).asked_agent_id, None);
    h.db.update_team(
        &design.id,
        None,
        Some(&TeamPlace {
            agent_id: Some(cora.id.clone()),
            team_id: None,
        }),
    )
    .unwrap();
    h.settle().await;
    assert_eq!(h.task(&task).asked_agent_id, None);
    assert!(h.runs_of(&cora).is_empty());

    // Archiving the agent above moves its team to its manager, who is not woken either.
    let ops = h.team("Ops", Some(&cora));
    let paper = h.give("Order paper", &ops);
    assert_eq!(paper.asked_agent_id.as_ref(), Some(&cora.id));
    h.engine.archive_agent(&h.company.id, &cora.id).unwrap();
    assert_eq!(
        h.db.get_team(&ops.id).unwrap().parent_agent_id.as_ref(),
        Some(&mia.id)
    );
    assert_eq!(h.task(&paper).asked_agent_id, None, "the owner is asked");
    h.settle().await;
    assert!(h.runs_of(&mia).is_empty(), "nobody up the chain is woken");

    // Restored and placed above the team again, Cora is still not asked.
    h.engine.restore_agent(&h.company.id, &cora.id).unwrap();
    h.db.set_agent_status(&cora.id, AgentStatus::Active)
        .unwrap();
    h.db.update_team(
        &ops.id,
        None,
        Some(&TeamPlace {
            agent_id: Some(cora.id.clone()),
            team_id: None,
        }),
    )
    .unwrap();
    h.settle().await;
    assert_eq!(h.task(&paper).asked_agent_id, None);
    assert!(h.runs_of(&cora).is_empty());
}

#[tokio::test]
async fn a_run_cut_short_by_a_restart_spends_the_ask() {
    let h = harness();
    let cora = h.agent("Cora", None);
    let design = h.team("Design", Some(&cora));
    let task = h.give("Draw the logo", &design);
    // The wakeup is claimed and its run started, then the server stops before it ends.
    let wakeup =
        h.db.pending_wakeups()
            .unwrap()
            .into_iter()
            .find(|w| w.agent_id == cora.id)
            .unwrap();
    h.db.claim_wakeup(&wakeup).unwrap().expect("a queued run");
    let orphans = h.db.fail_orphaned_runs().unwrap();
    assert_eq!(orphans.len(), 1);
    assert_eq!(h.task(&task).asked_agent_id, None, "the owner is asked");
    h.settle().await;
    assert!(
        h.runs_of(&cora)
            .iter()
            .all(|r| r.error.as_deref() == Some("orphaned"))
    );
}

#[tokio::test]
async fn pausing_the_asked_agent_holds_its_wakeup_and_resuming_runs_it_once() {
    let h = harness();
    let cora = h.agent("Cora", None);
    let design = h.team("Design", Some(&cora));
    h.give("Draw the logo", &design);
    h.db.set_agent_status(&cora.id, AgentStatus::Paused)
        .unwrap();
    h.settle().await;
    assert!(h.runs_of(&cora).is_empty());
    h.db.set_agent_status(&cora.id, AgentStatus::Active)
        .unwrap();
    h.settle().await;
    assert_eq!(h.runs_of(&cora).len(), 1);
}

#[tokio::test]
async fn an_agent_or_a_team_never_both() {
    let h = harness();
    let cora = h.agent("Cora", None);
    let design = h.team("Design", Some(&cora));
    let dee = h.agent("Dee", None);
    h.join(&dee, &design);
    let task = h.give("Draw the logo", &design);

    let both = h.engine.update_task(
        &h.company.id,
        &Actor::User,
        &task.id,
        TaskPatch {
            assignee_agent_id: Some(Some(dee.id.clone())),
            assignee_team_id: Some(Some(design.id.clone())),
            ..TaskPatch::default()
        },
    );
    assert!(both.is_err());

    // The owner picks Dee: the team and the ask go, and Dee is woken once.
    let picked = h.update(
        &task,
        TaskPatch {
            assignee_agent_id: Some(Some(dee.id.clone())),
            ..TaskPatch::default()
        },
    );
    assert_eq!(picked.assignee_team_id, None);
    assert_eq!(picked.asked_agent_id, None);
    assert_eq!(h.pending_for(&dee), [WakeReason::Assignment]);

    // Deleting a team leaves its tasks with nobody.
    let task = h.give("Pick colours", &design);
    h.db.delete_team(&design.id).unwrap();
    let now = h.task(&task);
    assert_eq!(now.assignee_team_id, None);
    assert_eq!(now.asked_agent_id, None);
}

fn task_for(h: &Harness, title: &str, agent: &Agent) -> Task {
    h.engine
        .create_task(
            &h.company.id,
            NewTask {
                title: title.to_owned(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                assignee_agent_id: Some(agent.id.clone()),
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

/// The prompt of the newest run of `agent`.
fn prompt_of(h: &Harness, agent: &Agent) -> String {
    h.stub
        .specs
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|spec| spec.agent_id == agent.id.as_str())
        .map(|spec| spec.prompt.clone())
        .unwrap_or_else(|| panic!("{} never ran", agent.name))
}

#[tokio::test]
async fn a_teams_memory_is_in_the_prompt_of_its_people_and_the_agent_above_only() {
    let h = harness();
    let cora = h.agent("Cora", None);
    let dee = h.agent("Dee", Some(&cora));
    let max = h.agent("Max", Some(&cora));
    let design = h.team("Design", Some(&cora));
    h.join(&dee, &design);
    let page = format!("teams/{}/palette.md", design.id);
    h.engine
        .memory(&h.company.id)
        .unwrap()
        .write(
            &page,
            "# Palette\n\nThe logo palette is teal and stone.",
            &zerohead_engine::memory::author_for_user(),
            "palette",
        )
        .unwrap();

    // The same words in each task's title, so the summary would find the page for anyone.
    task_for(&h, "Choose the logo palette", &max);
    task_for(&h, "Choose the logo palette", &dee);
    task_for(&h, "Choose the logo palette", &cora);
    h.settle().await;

    let outsider = prompt_of(&h, &max);
    assert!(!outsider.contains(design.id.as_str()), "{outsider}");
    assert!(!outsider.contains("## Your teams' memory"), "{outsider}");
    assert!(!outsider.contains("teal"), "{outsider}");
    for who in [&dee, &cora] {
        let prompt = prompt_of(&h, who);
        assert!(prompt.contains("## Your teams' memory"), "{prompt}");
        assert!(
            prompt.contains(&format!("- Design (teams/{}/): {page}", design.id)),
            "{prompt}"
        );
        assert!(
            prompt.contains("teal"),
            "the summary finds it for {}: {prompt}",
            who.name
        );
    }
}

#[test]
fn an_archived_or_independent_agent_reaches_no_teams_memory() {
    use zerohead_engine::memory::{TeamMemory, team_folder_of};
    let h = harness();
    let cora = h.agent("Cora", None);
    let dee = h.agent("Dee", Some(&cora));
    let design = h.team("Design", Some(&cora));
    h.join(&dee, &design);
    let dee = h.db.get_agent(&dee.id).unwrap();
    let page = format!("teams/{}/x.md", design.id);
    assert!(TeamMemory::for_agent(&h.db, &dee).unwrap().reaches(&page));
    let other = format!("teams/{}/x.md", "elsewhere");
    assert!(!TeamMemory::for_agent(&h.db, &dee).unwrap().reaches(&other));
    assert!(
        TeamMemory::for_agent(&h.db, &dee)
            .unwrap()
            .reaches("knowledge/x.md")
    );
    assert_eq!(team_folder_of("TEAMS/abc/x.md"), Some("abc"));
    let mut archived = dee.clone();
    archived.archived_at = Some(now_ms());
    assert!(
        !TeamMemory::for_agent(&h.db, &archived)
            .unwrap()
            .reaches(&page)
    );
    let mut independent = dee.clone();
    independent.independent = true;
    assert!(
        !TeamMemory::for_agent(&h.db, &independent)
            .unwrap()
            .reaches(&page)
    );
    // Archived for real: it leaves its team, and reaches nothing.
    h.engine.archive_agent(&h.company.id, &dee.id).unwrap();
    let archived = h.db.get_agent(&dee.id).unwrap();
    assert!(
        !TeamMemory::for_agent(&h.db, &archived)
            .unwrap()
            .reaches(&page)
    );
}
