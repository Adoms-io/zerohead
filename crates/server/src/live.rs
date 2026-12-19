//! The live notification (`plan/27`): one per company, replaced in place, closed when quiet.
//!
//! It reads the company and sends a push. It never wakes, starts or retries a run.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::Duration;

use tokio::sync::broadcast;
use zerohead_core::{
    Agent, AgentHold, AgentStatus, Approval, ApprovalStatus, BudgetScope, CompanyId, Connector,
    ConnectorKind, Event, InboxItem, InboxItemKind, InboxItemSource, RoutineNotify, Run, RunEvent,
    RunId, RunStatus, Task, TaskId, TaskStatus, TriggerRule, enum_str, inbox_body_preview, now_ms,
    text_contains_question,
};
use zerohead_engine::Published;
use zerohead_engine::openrouter::needs_install_key;
use zerohead_store::{RunFilter, TaskFilter};

use crate::AppState;
use crate::push::{self, Notice};

const WINDOW_MS: i64 = 30_000;
const MAX_LINES: usize = 4;
const LINE_CHARS: usize = 80;
const LIST_LIMIT: u32 = 200;

const NUMBER_WORDS: [&str; 13] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    "eleven", "twelve",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Quiet,
    Stopped,
    Needs,
    Working,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NeedKind {
    SpendFault,
    CompanyBudget,
    Approval,
    TeamTask,
    ExpiredAccount,
    Proposal,
    FailedRun,
    HeldTeam,
    HeldAgent,
    Tool,
    HeldTrigger,
    OpenRouter,
}

struct Need {
    key: String,
    kind: NeedKind,
    task_id: Option<TaskId>,
}

struct Worker {
    name: String,
    step: String,
    task_id: Option<TaskId>,
}

struct Alert {
    id: String,
    notice: Notice,
}

struct Picture {
    phase: Phase,
    notice: LiveNotice,
    questions: Vec<Alert>,
    action_needed: Vec<Alert>,
    team_tasks: Vec<Alert>,
    accounts: Vec<Alert>,
    inbox: Vec<Alert>,
}

#[derive(Clone)]
struct LiveNotice {
    close: bool,
    title: String,
    body: String,
    navigate: String,
    fingerprint: String,
    need_keys: BTreeSet<String>,
}

#[derive(Default)]
struct Slot {
    shown: Option<String>,
    last_sent_ms: i64,
    pending: Option<LiveNotice>,
    known_needs: BTreeSet<String>,
}

#[derive(Default)]
struct Coalescer {
    slots: HashMap<CompanyId, Slot>,
}

enum LiveAction {
    Send(LiveNotice),
    /// The words changed inside the 30 second window. `flush` sends them when it ends.
    Hold,
    Skip,
}

impl Coalescer {
    /// `None` is a quiet company. A new need sends at once; other changes wait out the window.
    fn consider(
        &mut self,
        company: &CompanyId,
        notice: Option<LiveNotice>,
        now: i64,
    ) -> LiveAction {
        let slot = self.slots.entry(company.clone()).or_default();
        let Some(notice) = notice else {
            slot.pending = None;
            if slot.shown.take().is_some() {
                slot.known_needs.clear();
                slot.last_sent_ms = now;
                return LiveAction::Send(close_notice());
            }
            return LiveAction::Skip;
        };
        if slot.shown.as_ref() == Some(&notice.fingerprint) {
            slot.pending = None;
            slot.known_needs.clone_from(&notice.need_keys);
            return LiveAction::Skip;
        }
        let new_need = notice
            .need_keys
            .iter()
            .any(|key| !slot.known_needs.contains(key));
        let due = slot.last_sent_ms.saturating_add(WINDOW_MS);
        if slot.shown.is_none() || new_need || now >= due {
            slot.shown = Some(notice.fingerprint.clone());
            slot.known_needs.clone_from(&notice.need_keys);
            slot.last_sent_ms = now;
            slot.pending = None;
            LiveAction::Send(notice)
        } else {
            slot.pending = Some(notice);
            LiveAction::Hold
        }
    }

    fn flush(&mut self, now: i64) -> Vec<(CompanyId, LiveNotice)> {
        let mut ready = Vec::new();
        for (company, slot) in &mut self.slots {
            let due = slot
                .pending
                .is_some()
                .then_some(slot.last_sent_ms.saturating_add(WINDOW_MS));
            if due.is_some_and(|due| now >= due)
                && let Some(notice) = slot.pending.take()
            {
                slot.shown = Some(notice.fingerprint.clone());
                slot.known_needs.clone_from(&notice.need_keys);
                slot.last_sent_ms = now;
                ready.push((company.clone(), notice));
            }
        }
        ready
    }

    fn next_due_ms(&self) -> Option<i64> {
        self.slots
            .values()
            .filter(|slot| slot.pending.is_some())
            .map(|slot| slot.last_sent_ms.saturating_add(WINDOW_MS))
            .min()
    }
}

/// Causes already announced. A cause is recorded once and never announced again.
#[derive(Default)]
struct AlertBook {
    questions: HashSet<String>,
    action_needed: HashSet<String>,
    team_tasks: HashSet<String>,
    accounts: HashSet<String>,
    inbox: HashSet<String>,
}

impl AlertBook {
    fn take(&mut self, picture: &Picture, announce: bool) -> Vec<Notice> {
        let mut out = Vec::new();
        for alert in &picture.questions {
            if self.questions.insert(alert.id.clone()) && announce {
                out.push(alert.notice.clone());
            }
        }
        for alert in &picture.action_needed {
            if self.action_needed.insert(alert.id.clone()) && announce {
                out.push(alert.notice.clone());
            }
        }
        for alert in &picture.team_tasks {
            if self.team_tasks.insert(alert.id.clone()) && announce {
                out.push(alert.notice.clone());
            }
        }
        for alert in &picture.accounts {
            if self.accounts.insert(alert.id.clone()) && announce {
                out.push(alert.notice.clone());
            }
        }
        for alert in &picture.inbox {
            if self.inbox.insert(alert.id.clone()) && announce {
                out.push(alert.notice.clone());
            }
        }
        out
    }
}

pub(crate) async fn listen(state: AppState, mut events: broadcast::Receiver<Published>) {
    let mut coalescer = Coalescer::default();
    let mut books: HashMap<CompanyId, AlertBook> = HashMap::new();
    let mut steps: HashMap<RunId, String> = HashMap::new();
    // What is already true at start is not news. Later changes are.
    if let Ok(companies) = state.store.list_companies() {
        for company in companies {
            if let Err(error) = apply(
                &state,
                &company.id,
                &steps,
                &mut coalescer,
                &mut books,
                now_ms(),
                false,
            ) {
                tracing::warn!(%error, "could not read a company for the live notification");
            }
        }
    }
    let mut due: Option<tokio::time::Instant> = None;
    loop {
        let sleep = async {
            if let Some(at) = due {
                tokio::time::sleep_until(at).await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::select! {
            biased;
            () = state.shutdown.cancelled() => break,
            () = sleep => {
                let now = now_ms();
                for (company, notice) in coalescer.flush(now) {
                    queue_live(&state, &company, &notice);
                }
                due = due_at(&coalescer, now);
            }
            received = events.recv() => {
                match received {
                    Ok(published) => {
                        note_step(&mut steps, &published.event);
                        let now = now_ms();
                        if let Err(error) = apply(
                            &state,
                            &published.company_id,
                            &steps,
                            &mut coalescer,
                            &mut books,
                            now,
                            true,
                        ) {
                            tracing::warn!(%error, "could not update the live notification");
                        }
                        due = due_at(&coalescer, now);
                    }
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!(missed, "the live notification listener fell behind");
                        let now = now_ms();
                        if let Ok(companies) = state.store.list_companies() {
                            for company in companies {
                                if let Err(error) = apply(
                                    &state,
                                    &company.id,
                                    &steps,
                                    &mut coalescer,
                                    &mut books,
                                    now,
                                    true,
                                ) {
                                    tracing::warn!(%error, "could not refresh the live notification");
                                }
                            }
                        }
                        due = due_at(&coalescer, now);
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

fn due_at(coalescer: &Coalescer, now: i64) -> Option<tokio::time::Instant> {
    let due = coalescer.next_due_ms()?;
    let wait = due.saturating_sub(now).max(0) as u64;
    Some(tokio::time::Instant::now() + Duration::from_millis(wait))
}

/// Reads the company, sends alerts that are new, and decides the live notification.
/// Reading only: nothing here inserts a wakeup or starts a run.
fn apply(
    state: &AppState,
    company: &CompanyId,
    steps: &HashMap<RunId, String>,
    coalescer: &mut Coalescer,
    books: &mut HashMap<CompanyId, AlertBook>,
    now: i64,
    announce: bool,
) -> Result<(), String> {
    let picture = load(state, company, steps)?;
    let book = books.entry(company.clone()).or_default();
    if announce {
        for notice in book.take(&picture, true) {
            let state = state.clone();
            tokio::task::spawn_blocking(move || push::send_notice(&state, &notice));
        }
    } else {
        book.take(&picture, false);
    }
    let action = match picture.phase {
        Phase::Quiet => coalescer.consider(company, None, now),
        _ => coalescer.consider(company, Some(picture.notice), now),
    };
    if let LiveAction::Send(notice) = action {
        queue_live(state, company, &notice);
    }
    Ok(())
}

fn queue_live(state: &AppState, company: &CompanyId, notice: &LiveNotice) {
    let state = state.clone();
    let company = company.clone();
    let notice = notice.clone();
    tokio::task::spawn_blocking(move || {
        push::deliver_live(
            &state,
            &company,
            notice.close,
            &notice.title,
            &notice.body,
            &notice.navigate,
        );
    });
}

fn note_step(steps: &mut HashMap<RunId, String>, event: &Event) {
    match event {
        Event::RunEvent { run_id, entry } => {
            if let Some(text) = step_text(&entry.event) {
                steps.insert(run_id.clone(), text);
            }
        }
        Event::RunFinished { run } => {
            steps.remove(&run.id);
        }
        _ => {}
    }
}

fn step_text(event: &RunEvent) -> Option<String> {
    let text = match event {
        RunEvent::Text { text } => text.clone(),
        RunEvent::ToolCall { name, summary } => {
            if summary.trim().is_empty() {
                name.clone()
            } else {
                summary.clone()
            }
        }
        RunEvent::ToolResult { summary, .. } if !summary.trim().is_empty() => summary.clone(),
        _ => return None,
    };
    let line = one_line(&text);
    if line.is_empty() { None } else { Some(line) }
}

fn load(
    state: &AppState,
    company: &CompanyId,
    steps: &HashMap<RunId, String>,
) -> Result<Picture, String> {
    let db = state
        .store
        .company(company)
        .map_err(|error| error.to_string())?;
    let agents = db.list_agents().map_err(|error| error.to_string())?;
    let tasks = db
        .list_tasks(&TaskFilter::default())
        .map_err(|error| error.to_string())?;
    let teams = db.list_teams().map_err(|error| error.to_string())?;
    let budgets = db.list_budgets().map_err(|error| error.to_string())?;
    let fault = db.spend_fault().map_err(|error| error.to_string())?;
    let approvals = db
        .list_approvals(Some(ApprovalStatus::Pending), LIST_LIMIT)
        .map_err(|error| error.to_string())?;
    let running = db
        .list_runs(
            &RunFilter {
                status: Some(RunStatus::Running),
                ..RunFilter::default()
            },
            LIST_LIMIT,
        )
        .map_err(|error| error.to_string())?;
    let recent = db
        .list_runs(&RunFilter::default(), LIST_LIMIT)
        .map_err(|error| error.to_string())?;
    let unseen = db
        .list_runs(
            &RunFilter {
                unseen_failed: true,
                ..RunFilter::default()
            },
            LIST_LIMIT,
        )
        .map_err(|error| error.to_string())?;
    let connectors = db.list_connectors().map_err(|error| error.to_string())?;
    let triggers = db
        .list_triggers(None, now_ms())
        .map_err(|error| error.to_string())?;
    let grants = db
        .effective_connector_grants(None)
        .map_err(|error| error.to_string())?;
    let needed: HashSet<String> = grants
        .iter()
        .map(|grant| grant.connector_id.to_string())
        .collect();

    let spend_fault = fault.is_some()
        || (!agents.is_empty()
            && agents
                .iter()
                .all(|agent| agent.holds.iter().any(is_spend_fault)));
    let company_budget = !spend_fault
        && !agents.is_empty()
        && agents
            .iter()
            .all(|agent| agent.holds.iter().any(is_company_budget));

    let mut needs = Vec::new();
    if spend_fault {
        needs.push(Need {
            key: "spend_fault".into(),
            kind: NeedKind::SpendFault,
            task_id: None,
        });
    } else if company_budget {
        needs.push(Need {
            key: "company_budget".into(),
            kind: NeedKind::CompanyBudget,
            task_id: None,
        });
    }

    let harnesses = match state.harnesses.list() {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(%error, "could not read agent tools for the live notification");
            Vec::new()
        }
    };
    for harness in &harnesses {
        if harness.state == zerohead_core::HarnessState::Connected {
            continue;
        }
        let waiting = agents
            .iter()
            .any(|agent| agent.status == AgentStatus::Active && agent.adapter == harness.harness);
        if waiting {
            needs.push(Need {
                key: format!("tool:{}", enum_str(&harness.harness)),
                kind: NeedKind::Tool,
                task_id: None,
            });
        }
    }

    let key_set = state
        .store
        .get_openrouter_config()
        .map(|config| config.to_status().key.set)
        .unwrap_or(true);
    if !key_set
        && agents.iter().any(|agent| {
            agent.status == AgentStatus::Active
                && needs_install_key(agent.adapter, &agent.adapter_config)
        })
    {
        needs.push(Need {
            key: "openrouter".into(),
            kind: NeedKind::OpenRouter,
            task_id: None,
        });
    }

    let mut pending = approvals;
    pending.sort_by_key(|approval| approval.created_at);
    for approval in &pending {
        needs.push(Need {
            key: format!("approval:{}", approval.id),
            kind: NeedKind::Approval,
            task_id: approval.task_id.clone(),
        });
    }

    let mut team_tasks = Vec::new();
    for task in &tasks {
        let Some(team_id) = &task.assignee_team_id else {
            continue;
        };
        if task.status.is_closed() {
            continue;
        }
        let Some(team) = teams.iter().find(|team| team.id == *team_id) else {
            continue;
        };
        let above = db.agent_above_team(team_id).ok().flatten();
        let asked = task.asked_agent_id.as_ref();
        let agent = asked.and_then(|id| agents.iter().find(|agent| agent.id == *id));
        let waiting = above.is_none()
            || asked != above.as_ref()
            || agent.is_none_or(|agent| agent.status != AgentStatus::Active);
        if !waiting {
            continue;
        }
        needs.push(Need {
            key: format!("team_task:{}", task.id),
            kind: NeedKind::TeamTask,
            task_id: Some(task.id.clone()),
        });
        team_tasks.push(Alert {
            id: task.id.to_string(),
            notice: Notice {
                title: "Pick an agent".into(),
                body: clip(
                    &format!(
                        "{} has a task waiting: {}.",
                        team.name,
                        one_line(&task.title)
                    ),
                    200,
                ),
                navigate: format!("/tasks/{}", task.id),
            },
        });
    }

    let mut accounts = Vec::new();
    let mut expired: Vec<&Connector> = connectors
        .iter()
        .filter(|connector| {
            connector.kind == ConnectorKind::Composio
                && connector.enabled
                && connector.composio.as_ref().is_some_and(|composio| {
                    composio.account_status == zerohead_core::ComposioAccountStatus::Expired
                })
        })
        .collect();
    expired.sort_by(|a, b| a.name.cmp(&b.name));
    for connector in expired {
        needs.push(Need {
            key: format!("composio:{}", connector.id),
            kind: NeedKind::ExpiredAccount,
            task_id: None,
        });
        if needed.contains(&connector.id.to_string()) {
            accounts.push(Alert {
                id: connector.id.to_string(),
                notice: Notice {
                    title: "Sign-in expired".into(),
                    body: clip(&format!("{} needs signing in again.", connector.name), 200),
                    navigate: format!("/connectors/{}", connector.id),
                },
            });
        }
    }

    for trigger in &triggers {
        if trigger.held.is_some() && trigger.rule == TriggerRule::CreateTask && !trigger.paused {
            needs.push(Need {
                key: format!("trigger:{}", trigger.id),
                kind: NeedKind::HeldTrigger,
                task_id: None,
            });
        }
    }

    for budget in &budgets {
        if budget.scope != BudgetScope::Team {
            continue;
        }
        let Some(team_id) = &budget.team_id else {
            continue;
        };
        let holds = agents.iter().any(|agent| {
            agent
                .holds
                .iter()
                .any(|hold| budget_id_of(hold) == Some(&budget.id))
        });
        if !holds {
            continue;
        }
        if teams.iter().any(|team| team.id == *team_id) {
            needs.push(Need {
                key: format!("held_team:{}", budget.id),
                kind: NeedKind::HeldTeam,
                task_id: None,
            });
        }
    }

    for agent in &agents {
        if agent.holds.iter().any(is_own_budget) {
            needs.push(Need {
                key: format!("held:{}", agent.id),
                kind: NeedKind::HeldAgent,
                task_id: None,
            });
        }
    }

    let memory = state.store.company_dir(company).join("memory");
    if memory.join(".git").is_dir()
        && let Ok(repo) = state.engine.memory(company)
        && let Ok(proposals) = repo.proposals()
    {
        let mut proposals = proposals;
        proposals.sort_by_key(|proposal| proposal.created_at);
        for proposal in proposals {
            needs.push(Need {
                key: format!("proposal:{}", proposal.id),
                kind: NeedKind::Proposal,
                task_id: None,
            });
        }
    }

    for run in &unseen {
        if run.status == RunStatus::Failed && run.seen_at.is_none() {
            needs.push(Need {
                key: format!("run:{}", run.id),
                kind: NeedKind::FailedRun,
                task_id: run.task_id.clone(),
            });
        }
    }

    let inbox_items = db
        .list_inbox_items(false, now_ms())
        .map(|list| list.items)
        .unwrap_or_default();
    let summary = inbox_summary(&db, &agents, &inbox_items);
    let questions = questions_of(
        &db,
        &agents,
        &tasks,
        &recent,
        &pending,
        &inbox_items,
        &summary.flagged_tasks,
    );
    let action_needed = action_needed_of(
        &db,
        &agents,
        &tasks,
        &recent,
        &pending,
        &inbox_items,
        &summary.flagged_tasks,
    );
    let working = workers_of(state, company, &agents, &running, steps);

    Ok(compose(
        spend_fault || company_budget,
        needs,
        questions,
        action_needed,
        summary.extra_questions,
        summary.extra_action_needed,
        summary.decisions,
        summary.to_read,
        working,
        team_tasks,
        accounts,
        summary.alerts,
    ))
}

struct InboxSummary {
    alerts: Vec<Alert>,
    flagged_tasks: HashSet<TaskId>,
    extra_questions: usize,
    extra_action_needed: usize,
    decisions: usize,
    to_read: usize,
}

/// Derives push alerts (agent question/action_needed/decision/review flags, routine
/// completion/paused per `RoutineNotify`) and unread counts from the company's open Inbox items
/// (`plan/29` §5–§6).
fn inbox_summary(
    db: &zerohead_store::CompanyDb,
    agents: &[Agent],
    items: &[InboxItem],
) -> InboxSummary {
    let mut alerts = Vec::new();
    let mut flagged_tasks = HashSet::new();
    let mut extra_questions = 0usize;
    let mut extra_action_needed = 0usize;
    let mut decisions = 0usize;
    let mut to_read = 0usize;

    let routines_by_id: HashMap<_, _> = db
        .list_routines(None)
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();

    for item in items {
        if item.done_at.is_some() {
            continue;
        }
        let agent_name = item
            .agent_id
            .as_ref()
            .and_then(|id| agents.iter().find(|a| a.id == *id))
            .map(|a| a.name.as_str())
            .unwrap_or("An agent");

        match (item.source, item.kind) {
            (InboxItemSource::Agent, InboxItemKind::Question) => {
                extra_questions += 1;
                if let Some(tid) = &item.task_id {
                    flagged_tasks.insert(tid.clone());
                }
                let nav = item
                    .task_id
                    .as_ref()
                    .map(|tid| format!("/tasks/{tid}"))
                    .unwrap_or_else(|| "/inbox".into());
                alerts.push(Alert {
                    id: format!("inbox:{}", item.id),
                    notice: Notice {
                        title: "Question".into(),
                        body: clip(&format!("{agent_name}: {}", one_line(&item.title)), 200),
                        navigate: nav,
                    },
                });
            }
            (InboxItemSource::Agent, InboxItemKind::ActionNeeded) => {
                extra_action_needed += 1;
                if let Some(tid) = &item.task_id {
                    flagged_tasks.insert(tid.clone());
                }
                let nav = item
                    .task_id
                    .as_ref()
                    .map(|tid| format!("/tasks/{tid}"))
                    .unwrap_or_else(|| "/inbox".into());
                alerts.push(Alert {
                    id: format!("inbox:{}", item.id),
                    notice: Notice {
                        title: "Action needed".into(),
                        body: clip(&format!("{agent_name}: {}", one_line(&item.title)), 200),
                        navigate: nav,
                    },
                });
            }
            (InboxItemSource::Agent, InboxItemKind::Decision) => {
                decisions += 1;
                if let Some(tid) = &item.task_id {
                    flagged_tasks.insert(tid.clone());
                }
                let headline = one_line(&item.title);
                let body = if item.options.is_empty() {
                    format!("{agent_name}: {headline}")
                } else {
                    let opts: Vec<String> = item
                        .options
                        .iter()
                        .take(4)
                        .map(|opt| one_line(&db.clean_inbox_label(opt)))
                        .filter(|opt| !opt.is_empty())
                        .collect();
                    if opts.is_empty() {
                        format!("{agent_name}: {headline}")
                    } else {
                        format!("{agent_name}: {headline} ({})", opts.join(" / "))
                    }
                };
                alerts.push(Alert {
                    id: format!("inbox:{}", item.id),
                    notice: Notice {
                        title: "Decision needed".into(),
                        body: clip(&body, 200),
                        navigate: "/inbox".into(),
                    },
                });
            }
            (InboxItemSource::Agent, InboxItemKind::Review) => {
                if let Some(tid) = &item.task_id {
                    flagged_tasks.insert(tid.clone());
                }
                if item.read_at.is_none() {
                    to_read += 1;
                }
                let nav = item
                    .task_id
                    .as_ref()
                    .map(|tid| format!("/tasks/{tid}"))
                    .unwrap_or_else(|| "/inbox".into());
                alerts.push(Alert {
                    id: format!("inbox:{}", item.id),
                    notice: Notice {
                        title: "Review requested".into(),
                        body: clip(&format!("{agent_name}: {}", one_line(&item.title)), 200),
                        navigate: nav,
                    },
                });
            }
            (InboxItemSource::Agent, InboxItemKind::Note) => {
                if let Some(tid) = &item.task_id {
                    flagged_tasks.insert(tid.clone());
                }
                // Notes never send a push (`plan/29` §4, §6); counted in the live summary only.
                if item.read_at.is_none() {
                    to_read += 1;
                }
            }
            (_, InboxItemKind::Note) => {
                if item.read_at.is_none() {
                    to_read += 1;
                }
            }
            (_, InboxItemKind::RoutineResult) => {
                if item.read_at.is_none() {
                    to_read += 1;
                }
                let notify = item
                    .routine_id
                    .as_ref()
                    .and_then(|rid| routines_by_id.get(rid))
                    .map(|r| r.notify)
                    .unwrap_or(RoutineNotify::EachTime);
                if notify == RoutineNotify::EachTime {
                    let (preview, _) = inbox_body_preview(&item.body, &item.title, false);
                    let body = if preview.is_empty() {
                        one_line(&item.title)
                    } else {
                        format!("{} · {preview}", one_line(&item.title))
                    };
                    let nav = item
                        .task_id
                        .as_ref()
                        .map(|tid| format!("/tasks/{tid}"))
                        .unwrap_or_else(|| "/inbox".into());
                    alerts.push(Alert {
                        id: format!("routine_result:{}", item.id),
                        notice: Notice {
                            title: "Routine done".into(),
                            body: clip(&body, 200),
                            navigate: nav,
                        },
                    });
                }
            }
            (_, InboxItemKind::RoutinePaused) => {
                if item.read_at.is_none() {
                    to_read += 1;
                }
                let notify = item
                    .routine_id
                    .as_ref()
                    .and_then(|rid| routines_by_id.get(rid))
                    .map(|r| r.notify)
                    .unwrap_or(RoutineNotify::EachTime);
                if notify != RoutineNotify::Never {
                    let nav = item
                        .routine_id
                        .as_ref()
                        .map(|rid| format!("/routines/{rid}"))
                        .unwrap_or_else(|| "/inbox".into());
                    let (preview, _) = inbox_body_preview(&item.body, &item.title, false);
                    let body = if preview.is_empty() {
                        one_line(&item.title)
                    } else {
                        format!("{}: {preview}", one_line(&item.title))
                    };
                    alerts.push(Alert {
                        id: format!("routine_paused:{}", item.id),
                        notice: Notice {
                            title: "Routine paused".into(),
                            body: clip(&body, 200),
                            navigate: nav,
                        },
                    });
                }
            }
            (_, InboxItemKind::InReview) if item.read_at.is_none() => {
                to_read += 1;
            }
            (_, InboxItemKind::SpendAnomaly) => {
                if item.read_at.is_none() {
                    to_read += 1;
                }
                let body = one_line(&item.title);
                alerts.push(Alert {
                    id: format!("inbox:{}", item.id),
                    notice: Notice {
                        title: "Spend spike".into(),
                        body: clip(&body, 200),
                        navigate: "/inbox".into(),
                    },
                });
            }
            _ => {}
        }
    }

    InboxSummary {
        alerts,
        flagged_tasks,
        extra_questions,
        extra_action_needed,
        decisions,
        to_read,
    }
}

fn system_blocked_task_eligible<'a>(
    db: &zerohead_store::CompanyDb,
    tasks: &'a [Task],
    recent: &[Run],
    pending_approvals: &[Approval],
    agent_flagged_tasks: &HashSet<TaskId>,
    task_id: &TaskId,
) -> Option<&'a Task> {
    let task = tasks.iter().find(|t| t.id == *task_id)?;
    if task.status != TaskStatus::Blocked
        || task_busy(task, recent)
        || agent_flagged_tasks.contains(&task.id)
        || pending_approvals
            .iter()
            .any(|a| a.task_id.as_ref() == Some(&task.id))
        || db.task_waiting_on_manager(&task.id).unwrap_or(false)
    {
        return None;
    }
    let blocked_by_open = task.blocked_by.iter().any(|id| {
        tasks
            .iter()
            .find(|other| other.id == *id)
            .is_none_or(|other| !other.status.is_closed())
    });
    if blocked_by_open {
        return None;
    }
    let has_open_children = tasks
        .iter()
        .any(|other| other.parent_task_id.as_ref() == Some(&task.id) && !other.status.is_closed());
    if has_open_children {
        return None;
    }
    Some(task)
}

/// Emits `"Question"` push alerts strictly for open system blocked-task `Question` Inbox items
/// whose task is still blocked without pending approvals, open blockers, open child tasks,
/// open agent flags, or a manager report wait, and whose text contains an actual question.
fn questions_of(
    db: &zerohead_store::CompanyDb,
    agents: &[Agent],
    tasks: &[Task],
    recent: &[Run],
    pending_approvals: &[Approval],
    inbox_items: &[InboxItem],
    agent_flagged_tasks: &HashSet<TaskId>,
) -> Vec<Alert> {
    let mut out = Vec::new();
    let mut seen_tasks = HashSet::new();
    for item in inbox_items {
        if item.done_at.is_some()
            || item.source != InboxItemSource::System
            || item.kind != InboxItemKind::Question
        {
            continue;
        }
        let Some(task_id) = &item.task_id else {
            continue;
        };
        if !seen_tasks.insert(task_id.clone()) {
            continue;
        }
        let Some(task) = system_blocked_task_eligible(
            db,
            tasks,
            recent,
            pending_approvals,
            agent_flagged_tasks,
            task_id,
        ) else {
            continue;
        };
        let has_question = if !item.body.trim().is_empty() {
            text_contains_question(&item.body)
        } else {
            text_contains_question(&item.title)
        };
        if !has_question {
            continue;
        }
        let name = item
            .agent_id
            .as_ref()
            .or(task.assignee_agent_id.as_ref())
            .and_then(|id| agents.iter().find(|agent| agent.id == *id))
            .map(|agent| agent.name.as_str())
            .unwrap_or("An agent");
        let (preview, _) = inbox_body_preview(&item.body, &item.title, true);
        let snippet = if !preview.is_empty() {
            preview
        } else {
            one_line(&item.title)
        };
        out.push(Alert {
            id: task.id.to_string(),
            notice: Notice {
                title: "Question".into(),
                body: clip(&format!("{name} asks: {snippet}"), 200),
                navigate: format!("/tasks/{}", task.id),
            },
        });
    }
    out
}

/// Emits `"Action needed"` push alerts for open system blocked-task `ActionNeeded` Inbox items
/// whose task is still standalone-blocked (no pending approvals, open blockers, open child tasks,
/// open agent flags, or manager report wait).
fn action_needed_of(
    db: &zerohead_store::CompanyDb,
    agents: &[Agent],
    tasks: &[Task],
    recent: &[Run],
    pending_approvals: &[Approval],
    inbox_items: &[InboxItem],
    agent_flagged_tasks: &HashSet<TaskId>,
) -> Vec<Alert> {
    let mut out = Vec::new();
    let mut seen_tasks = HashSet::new();
    for item in inbox_items {
        if item.done_at.is_some()
            || item.source != InboxItemSource::System
            || item.kind != InboxItemKind::ActionNeeded
        {
            continue;
        }
        let Some(task_id) = &item.task_id else {
            continue;
        };
        if !seen_tasks.insert(task_id.clone()) {
            continue;
        }
        let Some(task) = system_blocked_task_eligible(
            db,
            tasks,
            recent,
            pending_approvals,
            agent_flagged_tasks,
            task_id,
        ) else {
            continue;
        };
        let name = item
            .agent_id
            .as_ref()
            .or(task.assignee_agent_id.as_ref())
            .and_then(|id| agents.iter().find(|agent| agent.id == *id))
            .map(|agent| agent.name.as_str())
            .unwrap_or("An agent");
        let (preview, _) = inbox_body_preview(&item.body, &item.title, true);
        let snippet = if !preview.is_empty() {
            preview
        } else {
            one_line(&item.title)
        };
        out.push(Alert {
            id: task.id.to_string(),
            notice: Notice {
                title: "Action needed".into(),
                body: clip(&format!("{name}: {snippet}"), 200),
                navigate: format!("/tasks/{}", task.id),
            },
        });
    }
    out
}

fn task_busy(task: &Task, recent: &[Run]) -> bool {
    task.checkout_run_id.is_some()
        || recent.iter().any(|run| {
            run.task_id.as_ref() == Some(&task.id)
                && matches!(run.status, RunStatus::Queued | RunStatus::Running)
        })
}

fn workers_of(
    state: &AppState,
    company: &CompanyId,
    agents: &[Agent],
    running: &[Run],
    steps: &HashMap<RunId, String>,
) -> Vec<Worker> {
    let mut seen = HashSet::new();
    let mut working = Vec::new();
    for run in running {
        if !seen.insert(run.agent_id.clone()) {
            continue;
        }
        let name = agents
            .iter()
            .find(|agent| agent.id == run.agent_id)
            .map(|agent| agent.name.clone())
            .unwrap_or_else(|| "An agent".into());
        let step = steps.get(&run.id).cloned().unwrap_or_else(|| {
            logged_step(state, company, &run.id).unwrap_or_else(|| "Working".into())
        });
        working.push(Worker {
            name,
            step,
            task_id: run.task_id.clone(),
        });
    }
    working
}

fn logged_step(state: &AppState, company: &CompanyId, run: &RunId) -> Option<String> {
    let entries = state.engine.read_run_log(company, run, 0).ok()?;
    entries
        .iter()
        .rev()
        .find_map(|entry| step_text(&entry.event))
}

#[allow(clippy::too_many_arguments)]
fn compose(
    stopped: bool,
    needs: Vec<Need>,
    questions: Vec<Alert>,
    action_needed: Vec<Alert>,
    extra_questions: usize,
    extra_action_needed: usize,
    decisions: usize,
    to_read: usize,
    working: Vec<Worker>,
    team_tasks: Vec<Alert>,
    accounts: Vec<Alert>,
    inbox: Vec<Alert>,
) -> Picture {
    let phase = if stopped {
        Phase::Stopped
    } else if !needs.is_empty() {
        Phase::Needs
    } else if !working.is_empty() {
        Phase::Working
    } else {
        Phase::Quiet
    };
    let total_questions = questions.len() + extra_questions;
    let total_action_needed = action_needed.len() + extra_action_needed;
    let title = title_of(phase, needs.len(), working.len()).unwrap_or_default();
    let body = body_of(
        &needs,
        decisions,
        total_questions,
        total_action_needed,
        to_read,
        &working,
    );
    let navigate = navigate_of(
        &needs,
        &working,
        decisions,
        total_questions,
        total_action_needed,
    );
    let mut need_keys: BTreeSet<String> = needs.iter().map(|need| need.key.clone()).collect();
    for question in &questions {
        need_keys.insert(format!("question:{}", question.id));
    }
    for action in &action_needed {
        need_keys.insert(format!("action_needed:{}", action.id));
    }
    for alert in &inbox {
        need_keys.insert(alert.id.clone());
    }
    let fingerprint = format!("{title}\n{body}\n{navigate}");
    Picture {
        phase,
        notice: LiveNotice {
            close: false,
            title,
            body,
            navigate,
            fingerprint,
            need_keys,
        },
        questions,
        action_needed,
        team_tasks,
        accounts,
        inbox,
    }
}

/// The same words as the tab title, without " · zerohead". Quiet has none: the notification closes.
fn title_of(phase: Phase, needs: usize, working: usize) -> Option<String> {
    match phase {
        Phase::Quiet => None,
        Phase::Stopped => Some("Everything is stopped".into()),
        Phase::Needs => {
            let word = capitalize(&count_word(needs));
            let tail = if needs == 1 {
                "thing needs you"
            } else {
                "things need you"
            };
            Some(format!("{word} {tail}"))
        }
        Phase::Working => {
            if working == 1 {
                Some("One agent is at work".into())
            } else {
                Some(format!(
                    "{} agents are at work",
                    capitalize(&count_word(working))
                ))
            }
        }
    }
}

fn body_of(
    needs: &[Need],
    decisions: usize,
    questions: usize,
    action_needed: usize,
    to_read: usize,
    working: &[Worker],
) -> String {
    let mut lines = Vec::new();
    if needs.iter().any(|need| need.kind == NeedKind::SpendFault) {
        lines.push("Spend could not be recorded.".into());
    } else if needs
        .iter()
        .any(|need| need.kind == NeedKind::CompanyBudget)
    {
        lines.push("The company's budget is spent.".into());
    }
    if let Some(counts) = count_line(needs, decisions, questions, action_needed, to_read) {
        lines.push(counts);
    }
    for worker in working {
        lines.push(clip(
            &format!("{} · {}", worker.name, worker.step),
            LINE_CHARS,
        ));
    }
    if lines.len() > MAX_LINES {
        let extra = lines.len() - (MAX_LINES - 1);
        lines.truncate(MAX_LINES - 1);
        lines.push(format!("+{extra} more"));
    }
    lines.join("\n")
}

fn count_line(
    needs: &[Need],
    decisions: usize,
    questions: usize,
    action_needed: usize,
    to_read: usize,
) -> Option<String> {
    let mut parts = Vec::new();
    let push = |parts: &mut Vec<String>, n: usize, one: &str, many: &str| {
        if n > 0 {
            parts.push(format!("{n} {}", if n == 1 { one } else { many }));
        }
    };
    push(
        &mut parts,
        count(needs, NeedKind::Approval),
        "approval",
        "approvals",
    );
    push(&mut parts, decisions, "decision", "decisions");
    push(&mut parts, questions, "question", "questions");
    push(&mut parts, action_needed, "action needed", "actions needed");
    push(
        &mut parts,
        count(needs, NeedKind::TeamTask),
        "team task",
        "team tasks",
    );
    push(
        &mut parts,
        count(needs, NeedKind::ExpiredAccount),
        "expired account",
        "expired accounts",
    );
    push(
        &mut parts,
        count(needs, NeedKind::Proposal),
        "proposal",
        "proposals",
    );
    push(
        &mut parts,
        count(needs, NeedKind::FailedRun),
        "failed run",
        "failed runs",
    );
    push(
        &mut parts,
        count(needs, NeedKind::HeldTeam),
        "held team",
        "held teams",
    );
    push(
        &mut parts,
        count(needs, NeedKind::HeldAgent),
        "held agent",
        "held agents",
    );
    push(
        &mut parts,
        count(needs, NeedKind::Tool),
        "tool to connect",
        "tools to connect",
    );
    push(
        &mut parts,
        count(needs, NeedKind::HeldTrigger),
        "held trigger",
        "held triggers",
    );
    push(
        &mut parts,
        count(needs, NeedKind::OpenRouter),
        "OpenRouter key",
        "OpenRouter keys",
    );
    if to_read > 0 {
        parts.push(format!("{to_read} to read"));
        return Some(parts.join(", "));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!("{} waiting", parts.join(", ")))
    }
}

fn count(needs: &[Need], kind: NeedKind) -> usize {
    needs.iter().filter(|need| need.kind == kind).count()
}

fn navigate_of(
    needs: &[Need],
    working: &[Worker],
    decisions: usize,
    questions: usize,
    action_needed: usize,
) -> String {
    if decisions == 0
        && questions == 0
        && action_needed == 0
        && needs.is_empty()
        && working.len() == 1
        && let Some(task) = &working[0].task_id
    {
        return format!("/tasks/{task}");
    }
    if decisions == 0
        && questions == 0
        && action_needed == 0
        && working.is_empty()
        && needs.len() == 1
        && let Some(task) = &needs[0].task_id
    {
        return format!("/tasks/{task}");
    }
    "/".into()
}

fn close_notice() -> LiveNotice {
    LiveNotice {
        close: true,
        title: String::new(),
        body: String::new(),
        navigate: "/".into(),
        fingerprint: "close".into(),
        need_keys: BTreeSet::new(),
    }
}

fn count_word(n: usize) -> String {
    NUMBER_WORDS
        .get(n)
        .copied()
        .map(str::to_owned)
        .unwrap_or_else(|| n.to_string())
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let cut: String = text.chars().take(max - 1).collect();
    format!("{cut}…")
}

fn is_spend_fault(hold: &AgentHold) -> bool {
    matches!(hold, AgentHold::SpendFault)
}

fn is_company_budget(hold: &AgentHold) -> bool {
    matches!(
        hold,
        AgentHold::BudgetReached {
            scope: BudgetScope::Company,
            ..
        }
    )
}

fn is_own_budget(hold: &AgentHold) -> bool {
    matches!(
        hold,
        AgentHold::BudgetReached {
            scope: BudgetScope::Agent,
            ..
        }
    )
}

fn budget_id_of(hold: &AgentHold) -> Option<&zerohead_core::BudgetId> {
    match hold {
        AgentHold::BudgetReached { budget_id, .. } => Some(budget_id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::push::{PushMessage, PushTransport};

    fn notice(step: &str, keys: &[&str]) -> LiveNotice {
        LiveNotice {
            close: false,
            title: "One agent is at work".into(),
            body: format!("Ada · {step}"),
            navigate: "/tasks/t1".into(),
            fingerprint: format!("work:{step}"),
            need_keys: keys.iter().map(|key| (*key).to_owned()).collect(),
        }
    }

    struct Count(AtomicUsize);

    impl PushTransport for Count {
        fn send(&self, _: &PushMessage) -> Result<u16, String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(201)
        }
    }

    fn push_if_send(transport: &Count, action: LiveAction) {
        if let LiveAction::Send(notice) = action {
            let _ = transport.send(&PushMessage {
                endpoint: "https://push.example/live".into(),
                ttl: 60,
                body: notice.fingerprint.into_bytes(),
                headers: Vec::new(),
            });
        }
    }

    #[test]
    fn the_title_matches_the_tab() {
        assert_eq!(title_of(Phase::Quiet, 0, 0), None);
        assert_eq!(
            title_of(Phase::Working, 0, 2).as_deref(),
            Some("Two agents are at work")
        );
        assert_eq!(
            title_of(Phase::Working, 0, 1).as_deref(),
            Some("One agent is at work")
        );
        assert_eq!(
            title_of(Phase::Needs, 1, 1).as_deref(),
            Some("One thing needs you")
        );
        assert_eq!(
            title_of(Phase::Needs, 3, 0).as_deref(),
            Some("Three things need you")
        );
        assert_eq!(
            title_of(Phase::Needs, 13, 0).as_deref(),
            Some("13 things need you")
        );
        assert_eq!(
            title_of(Phase::Stopped, 1, 0).as_deref(),
            Some("Everything is stopped")
        );
    }

    #[test]
    fn the_body_puts_needs_first_then_the_newest_steps_and_folds_the_rest() {
        let needs = vec![Need {
            key: "approval:1".into(),
            kind: NeedKind::Approval,
            task_id: None,
        }];
        let working = vec![
            Worker {
                name: "Ada".into(),
                step: "Editing landing.md".into(),
                task_id: None,
            },
            Worker {
                name: "Bo".into(),
                step: "Reading memory: pricing".into(),
                task_id: None,
            },
            Worker {
                name: "Cy".into(),
                step: "Running the tests".into(),
                task_id: None,
            },
            Worker {
                name: "Di".into(),
                step: "Writing the notes".into(),
                task_id: None,
            },
        ];
        let body = body_of(&needs, 0, 1, 0, 0, &working);
        let lines: Vec<_> = body.lines().collect();
        assert_eq!(lines[0], "1 approval, 1 question waiting");
        assert_eq!(lines[1], "Ada · Editing landing.md");
        assert_eq!(lines[2], "Bo · Reading memory: pricing");
        assert_eq!(lines[3], "+2 more");
        assert_eq!(lines.len(), 4);
    }

    #[test]
    fn one_task_opens_that_task_and_anything_more_opens_home() {
        let working = vec![Worker {
            name: "Ada".into(),
            step: "Working".into(),
            task_id: Some(TaskId::from("task-1")),
        }];
        assert_eq!(navigate_of(&[], &working, 0, 0, 0), "/tasks/task-1");
        assert_eq!(navigate_of(&[], &working, 0, 1, 0), "/");
        assert_eq!(navigate_of(&[], &working, 1, 0, 0), "/");
        assert_eq!(navigate_of(&[], &working, 0, 0, 1), "/");
        let needs = vec![Need {
            key: "team_task:task-2".into(),
            kind: NeedKind::TeamTask,
            task_id: Some(TaskId::from("task-2")),
        }];
        assert_eq!(navigate_of(&needs, &[], 0, 0, 0), "/tasks/task-2");
    }

    #[test]
    fn a_burst_of_steps_pushes_once_per_30_seconds_a_new_need_at_once_and_quiet_sends_nothing() {
        let transport = Count(AtomicUsize::new(0));
        let mut coalescer = Coalescer::default();
        let company = CompanyId::from("company-1");

        push_if_send(
            &transport,
            coalescer.consider(&company, Some(notice("a.md", &[])), 0),
        );
        for second in 1..30 {
            let action = coalescer.consider(
                &company,
                Some(notice(&format!("file{second}.md"), &[])),
                second * 1000,
            );
            assert!(
                matches!(action, LiveAction::Hold),
                "second {second} should wait"
            );
        }
        assert_eq!(
            transport.0.load(Ordering::SeqCst),
            1,
            "the burst is one push"
        );

        for (_, notice) in coalescer.flush(30_000) {
            push_if_send(&transport, LiveAction::Send(notice));
        }
        assert_eq!(
            transport.0.load(Ordering::SeqCst),
            2,
            "the next window sends once"
        );

        push_if_send(
            &transport,
            coalescer.consider(&company, Some(notice("need", &["approval:1"])), 31_000),
        );
        assert_eq!(
            transport.0.load(Ordering::SeqCst),
            3,
            "a new need sends at once"
        );
        let held = coalescer.consider(&company, Some(notice("later", &["approval:1"])), 32_000);
        assert!(matches!(held, LiveAction::Hold));

        let mut quiet = Coalescer::default();
        let action = quiet.consider(&company, None, 0);
        assert!(matches!(action, LiveAction::Skip));
        assert_eq!(
            transport.0.load(Ordering::SeqCst),
            3,
            "a quiet company sends nothing"
        );

        let closing = coalescer.consider(&company, None, 40_000);
        assert!(matches!(closing, LiveAction::Send(notice) if notice.close));
    }

    #[test]
    fn each_new_alert_fires_once_per_cause() {
        let question = Alert {
            id: "task-1".into(),
            notice: Notice {
                title: "Question".into(),
                body: "Ada asks: the refund page?".into(),
                navigate: "/tasks/task-1".into(),
            },
        };
        let team = Alert {
            id: "task-2".into(),
            notice: Notice {
                title: "Pick an agent".into(),
                body: "Design has a task waiting: Landing.".into(),
                navigate: "/tasks/task-2".into(),
            },
        };
        let account = Alert {
            id: "conn-1".into(),
            notice: Notice {
                title: "Sign-in expired".into(),
                body: "Gmail needs signing in again.".into(),
                navigate: "/connectors/conn-1".into(),
            },
        };
        let picture = Picture {
            phase: Phase::Needs,
            notice: close_notice(),
            questions: vec![question],
            action_needed: vec![],
            team_tasks: vec![team],
            accounts: vec![account],
            inbox: vec![],
        };
        let mut book = AlertBook::default();
        assert!(
            book.take(&picture, false).is_empty(),
            "what is already there is not news"
        );
        assert!(
            book.take(&picture, true).is_empty(),
            "the same cause does not fire again"
        );

        let again = Picture {
            questions: vec![Alert {
                id: "task-9".into(),
                notice: Notice {
                    title: "Question".into(),
                    body: "Bo asks: which price?".into(),
                    navigate: "/tasks/task-9".into(),
                },
            }],
            ..picture
        };
        let fired = book.take(&again, true);
        assert_eq!(fired.len(), 1);
        assert_eq!(fired[0].title, "Question");
        assert!(book.take(&again, true).is_empty());
    }

    #[test]
    fn a_tool_step_is_its_summary() {
        assert_eq!(
            step_text(&RunEvent::ToolCall {
                name: "Edit".into(),
                summary: "landing.md".into(),
            })
            .as_deref(),
            Some("landing.md")
        );
        assert_eq!(step_text(&RunEvent::Started { pid: 1 }), None);
    }

    #[test]
    fn decisions_and_action_needed_count_separately_from_questions() {
        assert_eq!(
            count_line(&[], 1, 0, 0, 0).as_deref(),
            Some("1 decision waiting")
        );
        assert_eq!(
            count_line(&[], 2, 0, 0, 0).as_deref(),
            Some("2 decisions waiting")
        );
        assert_eq!(
            count_line(&[], 0, 0, 1, 0).as_deref(),
            Some("1 action needed waiting")
        );
        assert_eq!(
            count_line(&[], 2, 1, 2, 3).as_deref(),
            Some("2 decisions, 1 question, 2 actions needed, 3 to read")
        );
        let needs = vec![Need {
            key: "approval:1".into(),
            kind: NeedKind::Approval,
            task_id: None,
        }];
        let body = body_of(&needs, 1, 0, 1, 0, &[]);
        assert_eq!(body, "1 approval, 1 decision, 1 action needed waiting");
        assert!(!body.contains("question"));
    }

    #[test]
    fn inbox_summary_and_questions_of_never_mislabel_decisions_or_non_question_blocked_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let store = zerohead_store::Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let ada = db
            .create_agent(zerohead_store::NewAgent {
                name: "Ada".into(),
                title: "Lead".into(),
                reports_to: None,
                adapter: zerohead_core::AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: zerohead_core::AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,

                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
                project_ids: Vec::new(),
                default_project_id: None,
            })
            .unwrap();
        let agent_actor = zerohead_core::Actor::Agent(ada.id.clone());

        // 1. Decision flag counts as `decisions`, NOT `extra_questions`, and shows options concisely.
        let t_dec = db
            .create_task(zerohead_store::NewTask {
                title: "Pricing".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(ada.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.flag_for_owner(
            zerohead_store::AgentNoticeParams {
                agent_id: ada.id.clone(),
                run_id: None,
                kind: zerohead_core::AgentFlagKind::Decision,
                title: "Starting price".into(),
                body: "Pick a launch price.".into(),
                task_id: Some(t_dec.id.clone()),
                options: vec!["$29".into(), "$49".into()],
                wait: true,
            },
            now_ms(),
        )
        .unwrap();

        // 2. Non-question standalone blocked task emits NO Question alert, and DOES emit an
        //    "Action needed" alert.
        let t_action = db
            .create_task(zerohead_store::NewTask {
                title: "External sync".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(ada.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_comment(&t_action.id, &agent_actor, "Start local Redis to continue.")
            .unwrap();
        db.update_task_with_side_effects(
            &t_action.id,
            zerohead_store::TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..Default::default()
            },
            &agent_actor,
        )
        .unwrap();

        // 2b. Agent-flagged ActionNeeded emits once in `inbox_summary` (NOT duplicated in
        //     `action_needed_of`).
        let t_flag_action = db
            .create_task(zerohead_store::NewTask {
                title: "Sign in to Stripe".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(ada.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.flag_for_owner(
            zerohead_store::AgentNoticeParams {
                agent_id: ada.id.clone(),
                run_id: None,
                kind: zerohead_core::AgentFlagKind::ActionNeeded,
                title: "Sign in to Stripe CLI".into(),
                body: "Run stripe login on this machine.".into(),
                task_id: Some(t_flag_action.id.clone()),
                options: vec![],
                wait: true,
            },
            now_ms(),
        )
        .unwrap();

        // 2c. Blocked task with open blocker emits neither Question nor ActionNeeded.
        let t_dep_blocker = db
            .create_task(zerohead_store::NewTask {
                title: "Upstream blocker".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(ada.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        let t_dep = db
            .create_task(zerohead_store::NewTask {
                title: "Blocked on upstream".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(ada.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: vec![t_dep_blocker.id.clone()],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_comment(&t_dep.id, &agent_actor, "Waiting on upstream.")
            .unwrap();
        db.update_task_with_side_effects(
            &t_dep.id,
            zerohead_store::TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..Default::default()
            },
            &agent_actor,
        )
        .unwrap();

        // 3. Blocked task with pending approval emits NO Question alert.
        let t_ap = db
            .create_task_with_side_effects(zerohead_store::NewTask {
                title: "Delete prod table".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(ada.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        let wakeup = db
            .pending_wakeups()
            .unwrap()
            .into_iter()
            .find(|w| w.task_id.as_ref() == Some(&t_ap.id))
            .unwrap();
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        db.request_approval(&zerohead_store::ApprovalRequest {
            kind: "action".into(),
            title: "Drop staging table".into(),
            details: "Confirm drop?".into(),
            agent_id: ada.id.clone(),
            run_id: run.id.clone(),
            task_id: Some(t_ap.id.clone()),
            actor: agent_actor.to_string(),
        })
        .unwrap();
        db.finish_run(
            &run.id,
            zerohead_store::RunFinish {
                status: RunStatus::Succeeded,
                exit_code: Some(0),
                error: None,
                result_text: Some("Waiting on approval?".into()),
            },
        )
        .unwrap();

        // 4. Blocked task with actual question DOES emit a Question alert.
        let t_q = db
            .create_task(zerohead_store::NewTask {
                title: "Refund policy".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(ada.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_comment(
            &t_q.id,
            &agent_actor,
            "Summary: Should we refund annual plans?",
        )
        .unwrap();
        db.update_task_with_side_effects(
            &t_q.id,
            zerohead_store::TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..Default::default()
            },
            &agent_actor,
        )
        .unwrap();

        let agents = db.list_agents().unwrap();
        let tasks = db.list_tasks(&TaskFilter::default()).unwrap();
        let pending = db
            .list_approvals(Some(ApprovalStatus::Pending), LIST_LIMIT)
            .unwrap();
        let inbox_items = db.list_inbox_items(false, now_ms()).unwrap().items;
        let summary = inbox_summary(&db, &agents, &inbox_items);
        assert_eq!(summary.decisions, 1);
        assert_eq!(summary.extra_questions, 0);
        assert_eq!(summary.extra_action_needed, 1);
        assert!(summary.flagged_tasks.contains(&t_flag_action.id));
        assert!(summary.alerts.iter().any(|a| {
            a.notice.title == "Decision needed"
                && a.notice.body == "Ada: Starting price ($29 / $49)"
        }));
        assert!(summary.alerts.iter().any(|a| {
            a.notice.title == "Action needed"
                && a.notice.body == "Ada: Sign in to Stripe CLI"
                && a.notice.navigate == format!("/tasks/{}", t_flag_action.id)
        }));

        let questions = questions_of(
            &db,
            &agents,
            &tasks,
            &[],
            &pending,
            &inbox_items,
            &summary.flagged_tasks,
        );
        assert_eq!(questions.len(), 1, "only the real question task alerts");
        assert_eq!(questions[0].id, t_q.id.as_str());
        assert_eq!(questions[0].notice.title, "Question");
        assert_eq!(
            questions[0].notice.body,
            "Ada asks: Should we refund annual plans?"
        );

        let actions = action_needed_of(
            &db,
            &agents,
            &tasks,
            &[],
            &pending,
            &inbox_items,
            &summary.flagged_tasks,
        );
        assert_eq!(
            actions.len(),
            1,
            "only the standalone blocked task without `?` alerts via action_needed_of"
        );
        assert_eq!(actions[0].id, t_action.id.as_str());
        assert_eq!(actions[0].notice.title, "Action needed");
        assert_eq!(
            actions[0].notice.body,
            "Ada: Start local Redis to continue."
        );
        assert_eq!(
            actions[0].notice.navigate,
            format!("/tasks/{}", t_action.id)
        );
    }
}
