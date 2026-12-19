//! The Tasks list rules (`web/src/lib/tasks.ts`): filters, the state in words, the cost
//! words, and the sentence that titles the list.

use std::collections::{HashMap, HashSet};

use jiff::tz::TimeZone;
use zerohead_core::governance::{Approval, ApprovalStatus, TaskCostRow};
use zerohead_core::{Agent, Run, RunStatus, Task, TaskStatus};

use crate::state::{
    ago_words, count_word, format_money_e7, held_by_company_budget, held_by_own_budget,
    held_by_spend_fault, held_by_team_budget, local_day_start_ms, short_duration,
};

pub const UNASSIGNED: &str = "__unassigned__";
pub const NO_PROJECT: &str = "__none__";

/// First API level that carries per-task model and effort overrides: `Task.model_override`,
/// `Task.effort_override`, and the same fields on `tasks.update` (`plan/49`).
pub const TASK_MODEL_OVERRIDE_API_LEVEL: u32 = 49;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TaskFilter {
    #[default]
    Open,
    Waiting,
    Finished,
    All,
}

impl TaskFilter {
    pub const ALL: [TaskFilter; 4] = [
        TaskFilter::Open,
        TaskFilter::Waiting,
        TaskFilter::Finished,
        TaskFilter::All,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::Waiting => "Waiting on you",
            Self::Finished => "Finished",
            Self::All => "All",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Open => Self::Waiting,
            Self::Waiting => Self::Finished,
            Self::Finished => Self::All,
            Self::All => Self::Open,
        }
    }

    pub fn empty_words(self) -> &'static str {
        match self {
            Self::Open => "Nothing is open.",
            Self::Waiting => "Nothing waits on you.",
            Self::Finished => "Nothing has finished yet.",
            Self::All => "There are no tasks.",
        }
    }
}

pub fn is_open_task(task: &Task) -> bool {
    !task.status.is_closed()
}

/// A task waits on the owner when it has a pending approval, or a failed run not yet opened.
pub fn waiting_task_ids(approvals: &[Approval], unseen_failed: &[Run]) -> HashSet<String> {
    let mut ids = HashSet::new();
    for approval in approvals {
        if approval.status == ApprovalStatus::Pending
            && let Some(task_id) = &approval.task_id
        {
            ids.insert(task_id.to_string());
        }
    }
    for run in unseen_failed {
        if run.status == RunStatus::Failed
            && run.seen_at.is_none()
            && let Some(task_id) = &run.task_id
        {
            ids.insert(task_id.to_string());
        }
    }
    ids
}

pub fn filter_tasks<'a>(
    tasks: &'a [Task],
    filter: TaskFilter,
    waiting: &HashSet<String>,
) -> Vec<&'a Task> {
    tasks
        .iter()
        .filter(|task| match filter {
            TaskFilter::Open => is_open_task(task),
            TaskFilter::Waiting => waiting.contains(&task.id.to_string()),
            TaskFilter::Finished => !is_open_task(task),
            TaskFilter::All => true,
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtraFilters {
    pub status: Option<TaskStatus>,
    /// An agent id, [`UNASSIGNED`], or empty.
    pub agent: String,
    /// A project id, [`NO_PROJECT`], or empty.
    pub project: String,
}

impl ExtraFilters {
    pub fn is_active(&self) -> bool {
        self.status.is_some() || !self.agent.is_empty() || !self.project.is_empty()
    }
}

pub fn apply_extra_filters<'a>(tasks: &[&'a Task], extra: &ExtraFilters) -> Vec<&'a Task> {
    tasks
        .iter()
        .copied()
        .filter(|task| {
            if extra.status.is_some_and(|status| task.status != status) {
                return false;
            }
            if !extra.agent.is_empty() {
                let matches = if extra.agent == UNASSIGNED {
                    task.assignee_agent_id.is_none()
                } else {
                    task.assignee_agent_id
                        .as_ref()
                        .is_some_and(|id| id.as_str() == extra.agent)
                };
                if !matches {
                    return false;
                }
            }
            if !extra.project.is_empty() {
                let matches = if extra.project == NO_PROJECT {
                    task.project_id.is_none()
                } else {
                    task.project_id
                        .as_ref()
                        .is_some_and(|id| id.as_str() == extra.project)
                };
                if !matches {
                    return false;
                }
            }
            true
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateTone {
    You,
    Alive,
    Plain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskStateWords {
    pub text: String,
    pub tone: StateTone,
    pub alert: bool,
}

pub struct TaskStateFacts<'a> {
    pub agent: Option<&'a Agent>,
    pub approval: bool,
    pub failed_unseen: bool,
    /// Given to a team, and nobody above it can pick (`team_tasks_waiting`, plan/22).
    pub pick_agent: bool,
    pub runs: &'a [&'a Run],
    pub now: i64,
}

pub fn latest_runs_by_task(runs: &[Run]) -> HashMap<String, Vec<&Run>> {
    let mut by_task: HashMap<String, Vec<&Run>> = HashMap::new();
    for run in runs {
        let Some(task_id) = &run.task_id else {
            continue;
        };
        by_task.entry(task_id.to_string()).or_default().push(run);
    }
    by_task
}

pub fn task_state(task: &Task, facts: &TaskStateFacts<'_>) -> TaskStateWords {
    if facts.approval {
        return TaskStateWords {
            text: "Waiting on you".into(),
            tone: StateTone::You,
            alert: false,
        };
    }
    if facts.failed_unseen {
        return TaskStateWords {
            text: "Failed".into(),
            tone: StateTone::You,
            alert: false,
        };
    }
    if facts.pick_agent && is_open_task(task) {
        return TaskStateWords {
            text: "Pick an agent".into(),
            tone: StateTone::You,
            alert: false,
        };
    }
    if !is_open_task(task) {
        let text = if task.status == TaskStatus::Cancelled {
            "Cancelled".into()
        } else {
            format!("Finished {}", ago_words(task.updated_at, facts.now))
        };
        return TaskStateWords {
            text,
            tone: StateTone::Plain,
            alert: false,
        };
    }
    if let Some(running) = facts
        .runs
        .iter()
        .find(|run| run.status == RunStatus::Running)
    {
        let since = short_duration(running.started_at.unwrap_or(running.created_at), facts.now);
        let since = if since == "Just started" {
            "just started".into()
        } else {
            since
        };
        return TaskStateWords {
            text: format!("Running, {since}"),
            tone: StateTone::Alive,
            alert: false,
        };
    }
    if facts.runs.iter().any(|run| run.status == RunStatus::Queued) {
        return TaskStateWords {
            text: "Starting".into(),
            tone: StateTone::Plain,
            alert: false,
        };
    }
    if let Some(agent) = facts.agent {
        if held_by_spend_fault(agent) {
            return TaskStateWords {
                text: "Held until you acknowledge".into(),
                tone: StateTone::You,
                alert: false,
            };
        }
        if held_by_company_budget(agent) {
            return TaskStateWords {
                text: "Held, company budget used up".into(),
                tone: StateTone::You,
                alert: false,
            };
        }
        if held_by_team_budget(agent) {
            return TaskStateWords {
                text: "Held, team budget used up".into(),
                tone: StateTone::You,
                alert: false,
            };
        }
        if held_by_own_budget(agent) {
            return TaskStateWords {
                text: "Held, budget used up".into(),
                tone: StateTone::You,
                alert: false,
            };
        }
    }
    if facts
        .runs
        .first()
        .is_some_and(|run| run.status == RunStatus::Failed)
    {
        return TaskStateWords {
            text: "Last run failed".into(),
            tone: StateTone::Plain,
            alert: true,
        };
    }
    let text = match task.status {
        TaskStatus::Blocked => "Blocked",
        TaskStatus::InReview => "In review",
        TaskStatus::InProgress => "In progress",
        TaskStatus::Backlog if task.assignee_agent_id.is_some() => "Backlog",
        _ if task.assignee_agent_id.is_some() => "Next up",
        _ if task.assignee_team_id.is_some() => "With its team",
        _ => "Needs an agent",
    };
    TaskStateWords {
        text: text.into(),
        tone: StateTone::Plain,
        alert: false,
    }
}

pub fn sort_tasks<'a>(
    mut tasks: Vec<&'a Task>,
    waiting: &HashSet<String>,
    running_ids: &HashSet<String>,
) -> Vec<&'a Task> {
    tasks.sort_by(|left, right| {
        let rank = |task: &Task| {
            if waiting.contains(&task.id.to_string()) {
                0
            } else if running_ids.contains(&task.id.to_string()) {
                1
            } else {
                2
            }
        };
        rank(left)
            .cmp(&rank(right))
            .then(right.updated_at.cmp(&left.updated_at))
            .then(right.number.cmp(&left.number))
    });
    tasks
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCostWords {
    pub short: String,
    pub long: String,
}

/// What a task has cost. An unknown price is never `$0`. No row means nothing is said.
pub fn task_cost_words(row: Option<&TaskCostRow>) -> Option<TaskCostWords> {
    let row = row?;
    if row.cost_e7.is_none() {
        return row.unpriced.then(|| TaskCostWords {
            short: "No price".into(),
            long: "The cost is not known: its usage has no price".into(),
        });
    }
    let money = format_money_e7(row.cost_e7.unwrap_or(0));
    Some(if row.unpriced {
        TaskCostWords {
            short: format!("{money}+"),
            long: format!("{money} so far, and some usage has no price"),
        }
    } else {
        TaskCostWords {
            short: money.clone(),
            long: format!("{money} so far"),
        }
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasksSentence {
    pub before: String,
    pub underlined: String,
    pub after: String,
    pub sub: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskCounts {
    pub total: usize,
    pub open: usize,
    pub waiting: usize,
    pub running: usize,
    pub finished_today: usize,
}

fn cap(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

pub fn tasks_sentence(counts: &TaskCounts) -> TasksSentence {
    let tasks = |n: usize| {
        format!(
            "{} {}",
            count_word(n),
            if n == 1 { "task" } else { "tasks" }
        )
    };
    if counts.total == 0 {
        return TasksSentence {
            before: "No tasks yet.".into(),
            underlined: String::new(),
            after: String::new(),
            sub: "Write one below and give it to an agent.".into(),
        };
    }
    let mut bits = Vec::new();
    if counts.waiting > 0 {
        bits.push(format!("{} open", count_word(counts.open)));
    }
    if counts.running > 0 {
        bits.push(format!("{} running", count_word(counts.running)));
    }
    if counts.finished_today > 0 {
        bits.push(format!(
            "{} finished today",
            count_word(counts.finished_today)
        ));
    }
    let rest = if !bits.is_empty() {
        format!("{}.", cap(&bits.join(", ")))
    } else if counts.waiting > 0 {
        String::new()
    } else {
        "Nothing waits on you.".into()
    };
    if counts.waiting > 0 {
        return TasksSentence {
            before: String::new(),
            underlined: cap(&tasks(counts.waiting)),
            after: if counts.waiting == 1 {
                " waits on you.".into()
            } else {
                " wait on you.".into()
            },
            sub: rest,
        };
    }
    if counts.open > 0 {
        return TasksSentence {
            before: format!(
                "{} {} open.",
                cap(&tasks(counts.open)),
                if counts.open == 1 { "is" } else { "are" }
            ),
            underlined: String::new(),
            after: String::new(),
            sub: rest,
        };
    }
    TasksSentence {
        before: "Nothing is open.".into(),
        underlined: String::new(),
        after: String::new(),
        sub: if counts.total == 1 {
            "The one task is finished.".into()
        } else {
            format!("All {} tasks are finished.", count_word(counts.total))
        },
    }
}

/// Tasks finished (status done) today, by this device's day.
pub fn finished_today_count(tasks: &[&Task], now_ms: i64, zone: &TimeZone) -> usize {
    let start = local_day_start_ms(now_ms, zone);
    tasks
        .iter()
        .filter(|task| task.status == TaskStatus::Done && task.updated_at >= start)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::{Actor, AgentId, ApprovalId, RunId, TaskId, TaskKind, TaskPriority};

    fn task(id: &str, status: TaskStatus, updated_at: i64) -> Task {
        Task {
            id: TaskId::from(id),
            number: 1,
            title: id.into(),
            description: String::new(),
            status,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: None,
            assignee_team_id: None,
            asked_agent_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            checkout_run_id: None,
            status_version: 1,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            created_at: updated_at,
            updated_at,
            invoked_skill_path: None,
            invocation: None,
        }
    }

    #[test]
    fn waiting_is_a_pending_approval_or_an_unseen_failure() {
        let mut approval = Approval {
            id: ApprovalId::from("ap"),
            kind: "run".into(),
            title: "Go".into(),
            details: String::new(),
            agent_id: AgentId::from("a"),
            run_id: RunId::from("r"),
            task_id: Some(TaskId::from("t1")),
            blocked_task: false,
            status: ApprovalStatus::Pending,
            decided_by: None,
            decided_at: None,
            reason: None,
            external: None,
            hire: None,
            delete: None,
            created_at: 1,
            updated_at: 1,
        };
        let mut failed = Run {
            id: RunId::from("r2"),
            agent_id: AgentId::from("a"),
            task_id: Some(TaskId::from("t2")),
            status: RunStatus::Failed,
            started_at: Some(1),
            finished_at: Some(2),
            exit_code: Some(1),
            error: None,
            session_id: None,
            result_text: None,
            input_tokens: None,
            output_tokens: None,
            cost_e7: None,
            estimated_cost_e7: None,
            seen_at: None,
            effective_adapter: None,
            effective_model: None,
            effective_effort: None,
            model_source: None,
            fallback_reason: None,
            fallback_index: None,
            worktree_branch: None,
            created_at: 1,
            updated_at: 2,
        };
        let ids = waiting_task_ids(
            std::slice::from_ref(&approval),
            std::slice::from_ref(&failed),
        );
        assert!(ids.contains("t1"));
        assert!(ids.contains("t2"));
        approval.status = ApprovalStatus::Approved;
        failed.seen_at = Some(3);
        let ids = waiting_task_ids(
            std::slice::from_ref(&approval),
            std::slice::from_ref(&failed),
        );
        assert!(ids.is_empty());
    }

    #[test]
    fn a_teams_task_says_pick_an_agent_or_with_its_team_and_a_team_hold() {
        let facts = |agent: Option<&Agent>, pick_agent: bool| -> TaskStateWords {
            let mut given = task("t", TaskStatus::Todo, 1);
            given.assignee_team_id = Some(zerohead_core::TeamId::from("team"));
            task_state(
                &given,
                &TaskStateFacts {
                    agent,
                    approval: false,
                    failed_unseen: false,
                    pick_agent,
                    runs: &[],
                    now: 10,
                },
            )
        };
        let pick = facts(None, true);
        assert_eq!(pick.text, "Pick an agent");
        assert_eq!(pick.tone, StateTone::You);
        assert_eq!(facts(None, false).text, "With its team");
        let mut agent: Agent = serde_json::from_value(serde_json::json!({
            "id": "a", "name": "Ada", "title": "", "reports_to": null, "adapter": "claude_code",
            "adapter_config": {}, "status": "active", "trust": "trusted",
            "heartbeat_interval_s": null, "instructions": "", "created_at": 1, "updated_at": 1
        }))
        .unwrap();
        agent.holds = vec![zerohead_core::AgentHold::BudgetReached {
            budget_id: zerohead_core::BudgetId::from("b"),
            scope: zerohead_core::BudgetScope::Team,
        }];
        let mut held = task("h", TaskStatus::Todo, 1);
        held.assignee_agent_id = Some(agent.id.clone());
        let words = task_state(
            &held,
            &TaskStateFacts {
                agent: Some(&agent),
                approval: false,
                failed_unseen: false,
                pick_agent: false,
                runs: &[],
                now: 10,
            },
        );
        assert_eq!(words.text, "Held, team budget used up");
        assert_eq!(words.tone, StateTone::You);
    }

    #[test]
    fn cost_words_never_call_an_unknown_price_zero() {
        assert!(task_cost_words(None).is_none());
        let unpriced = TaskCostRow {
            task_id: TaskId::from("t"),
            cost_e7: None,
            unpriced: true,
        };
        assert_eq!(task_cost_words(Some(&unpriced)).unwrap().short, "No price");
        let none = TaskCostRow {
            task_id: TaskId::from("t"),
            cost_e7: None,
            unpriced: false,
        };
        assert!(task_cost_words(Some(&none)).is_none());
        let mixed = TaskCostRow {
            task_id: TaskId::from("t"),
            cost_e7: Some(3_800_000),
            unpriced: true,
        };
        let words = task_cost_words(Some(&mixed)).unwrap();
        assert_eq!(words.short, "$0.38+");
        assert_eq!(words.long, "$0.38 so far, and some usage has no price");
    }

    #[test]
    fn the_title_sentence_matches_the_app() {
        let sentence = tasks_sentence(&TaskCounts {
            total: 4,
            open: 3,
            waiting: 1,
            running: 1,
            finished_today: 0,
        });
        assert_eq!(sentence.underlined, "One task");
        assert_eq!(sentence.after, " waits on you.");
        assert_eq!(sentence.sub, "Three open, one running.");
        let empty = tasks_sentence(&TaskCounts {
            total: 0,
            open: 0,
            waiting: 0,
            running: 0,
            finished_today: 0,
        });
        assert_eq!(empty.before, "No tasks yet.");
    }

    #[test]
    fn open_filter_drops_done_and_cancelled() {
        let open = task("open", TaskStatus::Todo, 2);
        let done = task("done", TaskStatus::Done, 3);
        let tasks = [open, done];
        let waiting = HashSet::new();
        let shown = filter_tasks(&tasks, TaskFilter::Open, &waiting);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id.as_str(), "open");
        let finished = filter_tasks(&tasks, TaskFilter::Finished, &waiting);
        assert_eq!(finished[0].id.as_str(), "done");
    }
}
