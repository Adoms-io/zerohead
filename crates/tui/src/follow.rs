//! Runs and Approvals. Filters stay on what is already loaded.
//! Cancel, approve and reject each wait for their own confirmation.
//! A held Enter or Space does not send the method again.

use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyEvent};
use zerohead_core::governance::{Approval, ApprovalStatus, ApprovalsListParams};
use zerohead_core::rpc::RunsCancelParams;
use zerohead_core::{
    Agent, AgentId, ApprovalId, CompanyId, Run, RunId, RunLogEntry, RunStatus, Task, TaskId,
};

use crate::browse::{self, Browse, Call};

const STATUSES: [&str; 7] = [
    "Any",
    "Running",
    "Queued",
    "Succeeded",
    "Failed",
    "Cancelled",
    "Timed out",
];

#[derive(Debug, Clone, Default)]
pub struct Follow {
    pub run_status: usize,
    pub run_agent: usize,
    pub run_task: usize,
    pub extra_open: bool,
    pub extra_field: usize,
    pub run_index: usize,
    pub open_run: Option<String>,
    pub raw: bool,
    /// One page-wide "Show all" for steps that have a longer text.
    pub show_full: bool,
    pub cancel: Option<CancelConfirm>,
    pub approval_index: usize,
    pub open_approval: Option<String>,
    pub approvals_inflight: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelConfirm {
    pub run_id: RunId,
    /// False starts on Go back, so Enter does not cancel.
    pub focus_confirm: bool,
    pub submitting: bool,
    pub held: bool,
    pub error: Option<String>,
}

impl CancelConfirm {
    fn new(run_id: RunId) -> Self {
        Self {
            run_id,
            focus_confirm: false,
            submitting: false,
            held: false,
            error: None,
        }
    }
}

/// What Runs and Approvals can read without touching the server.
pub struct RunView<'a> {
    pub company_id: &'a CompanyId,
    pub api_level: u32,
    pub connected: bool,
    pub runs: &'a [Run],
    /// Failed runs older than the newest hundred. Opening one still has to resolve.
    pub unseen_failed: &'a [Run],
    pub tasks: &'a [Task],
    pub agents: &'a [Agent],
    pub approvals: &'a [Approval],
    pub decided: Option<&'a [Approval]>,
    pub decided_failed: bool,
    pub run_logs: &'a HashMap<RunId, Vec<RunLogEntry>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Handled,
    ClearNotice,
    Calls(Vec<Call>),
    OpenApprove { id: ApprovalId, reject: bool },
}

pub struct ApprovalRow<'a> {
    pub approval: &'a Approval,
    pub pending: bool,
}

pub fn status_word(index: usize) -> &'static str {
    STATUSES.get(index).copied().unwrap_or("Any")
}

pub fn close_run(follow: &mut Follow, browse: &mut Browse) {
    if let Some(id) = follow.open_run.take() {
        browse.logs_asked.remove(&id);
    }
    follow.raw = false;
    follow.show_full = false;
    follow.cancel = None;
    browse.seen_failed.clear();
}

pub fn runs_shown<'a>(follow: &Follow, view: &RunView<'a>) -> Vec<&'a Run> {
    let agents = agent_choices(view.agents);
    let tasks = task_choices(view.tasks);
    let agent = agents.get(follow.run_agent).and_then(|(id, _)| id.as_ref());
    let task = tasks.get(follow.run_task).and_then(|(id, _)| id.as_ref());
    let mut runs: Vec<&Run> = view
        .runs
        .iter()
        .filter(|run| status_matches(follow.run_status, run.status))
        .filter(|run| agent.is_none_or(|id| &run.agent_id == id))
        .filter(|run| task.is_none_or(|id| run.task_id.as_ref() == Some(id)))
        .collect();
    runs.sort_by(|left, right| {
        right
            .created_at
            .cmp(&left.created_at)
            .then(right.id.as_str().cmp(left.id.as_str()))
    });
    runs
}

pub fn agent_choices(agents: &[Agent]) -> Vec<(Option<AgentId>, String)> {
    let mut rows: Vec<&Agent> = agents.iter().collect();
    rows.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then(left.id.as_str().cmp(right.id.as_str()))
    });
    let mut out = vec![(None, "Any".into())];
    for agent in rows {
        out.push((Some(agent.id.clone()), agent.name.clone()));
    }
    out
}

pub fn task_choices(tasks: &[Task]) -> Vec<(Option<TaskId>, String)> {
    let mut rows: Vec<&Task> = tasks.iter().collect();
    rows.sort_by_key(|task| task.number);
    let mut out = vec![(None, "Any".into())];
    for task in rows {
        out.push((
            Some(task.id.clone()),
            format!("#{} {}", task.number, task.title),
        ));
    }
    out
}

pub fn approval_rows<'a>(view: &RunView<'a>) -> Vec<ApprovalRow<'a>> {
    let mut rows = Vec::new();
    for approval in view
        .approvals
        .iter()
        .filter(|approval| approval.status == ApprovalStatus::Pending)
    {
        rows.push(ApprovalRow {
            approval,
            pending: true,
        });
    }
    if let Some(decided) = view.decided {
        for approval in decided
            .iter()
            .filter(|approval| approval.status != ApprovalStatus::Pending)
        {
            rows.push(ApprovalRow {
                approval,
                pending: false,
            });
        }
    }
    rows
}

pub fn find_approval<'a>(view: &RunView<'a>, id: &str) -> Option<&'a Approval> {
    view.approvals
        .iter()
        .find(|approval| approval.id.as_str() == id)
        .or_else(|| {
            view.decided
                .and_then(|list| list.iter().find(|approval| approval.id.as_str() == id))
        })
}

/// `None` and a failed load are not an empty decided list.
pub fn decided_words(decided: Option<&[Approval]>, failed: bool) -> &'static str {
    if decided.is_none() && failed {
        "Could not load decided approvals."
    } else if decided.is_none() {
        "Loading decisions…"
    } else if decided.is_some_and(|list| {
        list.iter()
            .all(|approval| approval.status == ApprovalStatus::Pending)
    }) {
        "Nothing decided yet. Approvals you approve or reject are kept here."
    } else {
        ""
    }
}

pub fn on_runs_key(
    follow: &mut Follow,
    browse: &mut Browse,
    key: KeyEvent,
    view: &RunView<'_>,
) -> Option<Effect> {
    if let Some(id) = follow.open_run.clone()
        && find_run(view, &id).is_none()
    {
        follow.open_run = None;
        follow.raw = false;
        follow.show_full = false;
        follow.cancel = None;
    }
    if follow.cancel.is_some() {
        return Some(cancel_key(follow, key, view));
    }
    if follow.open_run.is_some() {
        run_detail_key(follow, browse, key, view)
    } else {
        run_list_key(follow, browse, key, view)
    }
}

pub fn on_approvals_key(follow: &mut Follow, key: KeyEvent, view: &RunView<'_>) -> Option<Effect> {
    if let Some(id) = follow.open_approval.clone()
        && find_approval(view, &id).is_none()
    {
        follow.open_approval = None;
    }
    if follow.open_approval.is_some() {
        approval_detail_key(follow, key, view)
    } else {
        approval_list_key(follow, key, view)
    }
}

pub fn open_run_calls(browse: &mut Browse, view: &RunView<'_>, run: &Run) -> Vec<Call> {
    let mut calls = Vec::new();
    let id = run.id.to_string();
    if !view.run_logs.contains_key(&run.id) && browse.logs_asked.insert(id) {
        calls.push(Call::LoadRunLog {
            company_id: view.company_id.clone(),
            run_id: run.id.clone(),
        });
    }
    if let Some(call) =
        browse::queue_mark_seen(browse, view.company_id, view.api_level, view.connected, run)
    {
        calls.push(call);
    }
    calls
}

pub fn reload_open_run(browse: &mut Browse, view: &RunView<'_>, run_id: &str) -> Vec<Call> {
    let Some(run) = find_run(view, run_id) else {
        return Vec::new();
    };
    browse.logs_asked.remove(run_id);
    open_run_calls(browse, view, run)
}

pub fn cancel_finished(follow: &mut Follow, ok: bool, message: String) {
    if follow.cancel.is_none() {
        return;
    }
    if ok {
        follow.cancel = None;
        return;
    }
    if let Some(confirm) = follow.cancel.as_mut() {
        confirm.submitting = false;
        confirm.error = Some(if message.trim().is_empty() {
            "Could not cancel the run.".into()
        } else {
            message
        });
    }
}

pub fn load_approvals(company_id: &CompanyId) -> Call {
    Call::LoadApprovals(ApprovalsListParams {
        company_id: company_id.clone(),
        status: None,
        limit: None,
    })
}

fn run_list_key(
    follow: &mut Follow,
    browse: &mut Browse,
    key: KeyEvent,
    view: &RunView<'_>,
) -> Option<Effect> {
    let shown_len = runs_shown(follow, view).len();
    clamp(&mut follow.run_index, shown_len);
    match key.code {
        KeyCode::Char('f') => {
            follow.run_status = (follow.run_status + 1) % STATUSES.len();
            let len = runs_shown(follow, view).len();
            clamp(&mut follow.run_index, len);
            Some(Effect::Handled)
        }
        KeyCode::Char('F') => {
            follow.extra_open = !follow.extra_open;
            Some(Effect::Handled)
        }
        KeyCode::Tab | KeyCode::BackTab if follow.extra_open => {
            follow.extra_field = if follow.extra_field == 0 { 1 } else { 0 };
            Some(Effect::Handled)
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Char('h') if follow.extra_open => {
            let forward = matches!(key.code, KeyCode::Right);
            if follow.extra_field == 0 {
                cycle(
                    &mut follow.run_agent,
                    agent_choices(view.agents).len(),
                    forward,
                );
            } else {
                cycle(
                    &mut follow.run_task,
                    task_choices(view.tasks).len(),
                    forward,
                );
            }
            let len = runs_shown(follow, view).len();
            clamp(&mut follow.run_index, len);
            Some(Effect::Handled)
        }
        KeyCode::Char('j') | KeyCode::Down => {
            let len = runs_shown(follow, view).len();
            if follow.run_index + 1 < len {
                follow.run_index += 1;
            }
            Some(Effect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            follow.run_index = follow.run_index.saturating_sub(1);
            Some(Effect::Handled)
        }
        KeyCode::Enter => Some(open_selected_run(follow, browse, view)),
        KeyCode::Char('x') => Some(Effect::Handled),
        KeyCode::Esc if follow.extra_open => {
            follow.extra_open = false;
            Some(Effect::Handled)
        }
        KeyCode::Esc => Some(Effect::ClearNotice),
        _ => None,
    }
}

fn run_detail_key(
    follow: &mut Follow,
    browse: &mut Browse,
    key: KeyEvent,
    view: &RunView<'_>,
) -> Option<Effect> {
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            close_run(follow, browse);
            Some(Effect::Handled)
        }
        KeyCode::Char('g') => {
            follow.raw = !follow.raw;
            Some(Effect::Handled)
        }
        KeyCode::Char('s') => {
            follow.show_full = !follow.show_full;
            Some(Effect::Handled)
        }
        KeyCode::Char('x') => {
            if let Some(run) = current_run(follow, view)
                && run.status == RunStatus::Running
            {
                follow.cancel = Some(CancelConfirm::new(run.id.clone()));
            }
            Some(Effect::Handled)
        }
        KeyCode::Char('j')
        | KeyCode::Char('k')
        | KeyCode::Down
        | KeyCode::Up
        | KeyCode::PageDown
        | KeyCode::PageUp => None,
        _ => None,
    }
}

fn open_selected_run(follow: &mut Follow, browse: &mut Browse, view: &RunView<'_>) -> Effect {
    let run = {
        let shown = runs_shown(follow, view);
        shown.get(follow.run_index).copied().cloned()
    };
    let Some(run) = run else {
        return Effect::Handled;
    };
    follow.open_run = Some(run.id.to_string());
    follow.raw = false;
    follow.show_full = false;
    Effect::Calls(open_run_calls(browse, view, &run))
}

fn cancel_key(follow: &mut Follow, key: KeyEvent, view: &RunView<'_>) -> Effect {
    if follow
        .cancel
        .as_ref()
        .is_some_and(|confirm| confirm.submitting)
        || held_cancel(follow, key.code)
    {
        return Effect::Handled;
    }
    match key.code {
        KeyCode::Esc => {
            follow.cancel = None;
            Effect::Handled
        }
        KeyCode::Tab
        | KeyCode::BackTab
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::Up
        | KeyCode::Down
        | KeyCode::Char('h')
        | KeyCode::Char('l') => {
            if let Some(confirm) = follow.cancel.as_mut() {
                confirm.focus_confirm = !confirm.focus_confirm;
            }
            Effect::Handled
        }
        KeyCode::Enter | KeyCode::Char(' ') => confirm_cancel(follow, view),
        _ => Effect::Handled,
    }
}

fn confirm_cancel(follow: &mut Follow, view: &RunView<'_>) -> Effect {
    let armed = follow
        .cancel
        .as_ref()
        .is_some_and(|confirm| confirm.focus_confirm);
    if !armed {
        follow.cancel = None;
        return Effect::Handled;
    }
    let Some(run_id) = follow.cancel.as_ref().map(|confirm| confirm.run_id.clone()) else {
        return Effect::Handled;
    };
    let running = view
        .runs
        .iter()
        .any(|run| run.id == run_id && run.status == RunStatus::Running);
    if !running {
        if let Some(confirm) = follow.cancel.as_mut() {
            confirm.error = Some("This run is not running.".into());
        }
        return Effect::Handled;
    }
    if let Some(confirm) = follow.cancel.as_mut() {
        confirm.submitting = true;
        confirm.held = true;
        confirm.error = None;
    }
    Effect::Calls(vec![Call::Cancel(RunsCancelParams {
        company_id: view.company_id.clone(),
        run_id,
    })])
}

fn approval_list_key(follow: &mut Follow, key: KeyEvent, view: &RunView<'_>) -> Option<Effect> {
    clamp(&mut follow.approval_index, approval_rows(view).len());
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => {
            let len = approval_rows(view).len();
            if follow.approval_index + 1 < len {
                follow.approval_index += 1;
            }
            Some(Effect::Handled)
        }
        KeyCode::Char('k') | KeyCode::Up => {
            follow.approval_index = follow.approval_index.saturating_sub(1);
            Some(Effect::Handled)
        }
        KeyCode::Enter => {
            let id = approval_rows(view)
                .get(follow.approval_index)
                .map(|row| row.approval.id.to_string());
            if let Some(id) = id {
                follow.open_approval = Some(id);
            }
            Some(Effect::Handled)
        }
        KeyCode::Char('a') => Some(decide_selected(follow, view, false)),
        KeyCode::Char('d') => Some(decide_selected(follow, view, true)),
        KeyCode::Esc => Some(Effect::ClearNotice),
        _ => None,
    }
}

fn approval_detail_key(follow: &mut Follow, key: KeyEvent, view: &RunView<'_>) -> Option<Effect> {
    match key.code {
        KeyCode::Esc | KeyCode::Backspace => {
            follow.open_approval = None;
            Some(Effect::Handled)
        }
        KeyCode::Char('a') => Some(decide_open(follow, view, false)),
        KeyCode::Char('d') => Some(decide_open(follow, view, true)),
        KeyCode::Char('j')
        | KeyCode::Char('k')
        | KeyCode::Down
        | KeyCode::Up
        | KeyCode::PageDown
        | KeyCode::PageUp => None,
        _ => None,
    }
}

fn decide_selected(follow: &Follow, view: &RunView<'_>, reject: bool) -> Effect {
    let rows = approval_rows(view);
    let Some(row) = rows.get(follow.approval_index) else {
        return Effect::Handled;
    };
    if !row.pending {
        return Effect::Handled;
    }
    Effect::OpenApprove {
        id: row.approval.id.clone(),
        reject,
    }
}

fn decide_open(follow: &Follow, view: &RunView<'_>, reject: bool) -> Effect {
    let Some(id) = follow.open_approval.as_deref() else {
        return Effect::Handled;
    };
    let Some(approval) = find_approval(view, id) else {
        return Effect::Handled;
    };
    if approval.status != ApprovalStatus::Pending {
        return Effect::Handled;
    }
    Effect::OpenApprove {
        id: approval.id.clone(),
        reject,
    }
}

fn current_run<'a>(follow: &Follow, view: &'a RunView<'_>) -> Option<&'a Run> {
    let id = follow.open_run.as_deref()?;
    find_run(view, id)
}

fn find_run<'a>(view: &'a RunView<'_>, id: &str) -> Option<&'a Run> {
    view.runs
        .iter()
        .chain(view.unseen_failed.iter())
        .find(|run| run.id.as_str() == id)
}

fn status_matches(index: usize, status: RunStatus) -> bool {
    match index {
        0 => true,
        1 => status == RunStatus::Running,
        2 => status == RunStatus::Queued,
        3 => status == RunStatus::Succeeded,
        4 => status == RunStatus::Failed,
        5 => status == RunStatus::Cancelled,
        6 => status == RunStatus::TimedOut,
        _ => true,
    }
}

fn cycle(index: &mut usize, len: usize, forward: bool) {
    if len == 0 {
        *index = 0;
        return;
    }
    *index = if forward {
        (*index + 1) % len
    } else {
        index.checked_sub(1).unwrap_or(len - 1)
    };
}

fn clamp(index: &mut usize, len: usize) {
    if len == 0 {
        *index = 0;
    } else if *index >= len {
        *index = len - 1;
    }
}

fn held_cancel(follow: &mut Follow, code: KeyCode) -> bool {
    let Some(confirm) = follow.cancel.as_mut() else {
        return false;
    };
    if !confirm.held {
        return false;
    }
    if matches!(code, KeyCode::Enter | KeyCode::Char(' ')) {
        true
    } else {
        confirm.held = false;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use zerohead_core::{AdapterKind, AgentStatus, AgentTrust};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn run(id: &str, status: RunStatus, created_at: i64) -> Run {
        Run {
            id: RunId::from(id),
            agent_id: AgentId::from("ada"),
            task_id: Some(TaskId::from("t1")),
            status,
            started_at: Some(created_at),
            finished_at: (!matches!(status, RunStatus::Running | RunStatus::Queued))
                .then_some(created_at + 1),
            exit_code: None,
            error: (status == RunStatus::Failed).then(|| "cookie expired".into()),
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
            created_at,
            updated_at: created_at,
        }
    }

    struct World {
        company: CompanyId,
        runs: Vec<Run>,
        tasks: Vec<Task>,
        agents: Vec<Agent>,
        approvals: Vec<Approval>,
        decided: Option<Vec<Approval>>,
        decided_failed: bool,
        logs: HashMap<RunId, Vec<RunLogEntry>>,
        api_level: u32,
    }

    impl World {
        fn view(&self) -> RunView<'_> {
            RunView {
                company_id: &self.company,
                api_level: self.api_level,
                connected: true,
                runs: &self.runs,
                unseen_failed: &[],
                tasks: &self.tasks,
                agents: &self.agents,
                approvals: &self.approvals,
                decided: self.decided.as_deref(),
                decided_failed: self.decided_failed,
                run_logs: &self.logs,
            }
        }
    }

    fn world(runs: Vec<Run>) -> World {
        World {
            company: CompanyId::from("c1"),
            runs,
            tasks: vec![Task {
                id: TaskId::from("t1"),
                number: 7,
                title: "Fix the login redirect".into(),
                description: String::new(),
                status: zerohead_core::TaskStatus::InProgress,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::High,
                project_id: None,
                assignee_agent_id: Some(AgentId::from("ada")),
                assignee_team_id: None,
                asked_agent_id: None,
                checkout_run_id: None,
                parent_task_id: None,
                blocked_by: vec![],
                last_message_at: None,
                promoted_from_task_id: None,
                workspace_mode: None,
                worktree: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                status_version: 1,
                created_by: zerohead_core::Actor::User,
                created_at: 1,
                updated_at: 1,
                invoked_skill_path: None,
                invocation: None,
            }],
            agents: vec![Agent {
                project_ids: Vec::new(),
                default_project_id: None,
                id: AgentId::from("ada"),
                name: "Ada".into(),
                title: "Engineer".into(),
                reports_to: None,
                adapter: AdapterKind::Http,
                adapter_config: serde_json::json!({}),
                status: AgentStatus::Active,
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                limited_until: None,
                budget_blocked: false,
                usage_limited_until: None,
                hold_reason: None,
                holds: vec![],
                instructions: String::new(),
                instructions_author: None,
                instructions_updated_at: None,
                independent: false,
                can_edit_own_instructions: None,
                use_all_connectors: None,
                team_id: None,
                archived_at: None,
                deleted_at: None,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
                created_at: 1,
                updated_at: 1,
            }],
            approvals: vec![],
            decided: None,
            decided_failed: false,
            logs: HashMap::new(),
            api_level: 2,
        }
    }

    fn marks(effect: &Effect) -> usize {
        let Effect::Calls(calls) = effect else {
            return 0;
        };
        calls
            .iter()
            .filter(|call| matches!(call, Call::MarkSeen(_)))
            .count()
    }

    #[test]
    fn a_status_filter_does_not_ask_the_server() {
        let failed = run("r-old", RunStatus::Failed, 1);
        let running = run("r-new", RunStatus::Running, 2);
        let world = world(vec![failed, running]);
        let view = world.view();
        let mut follow = Follow::default();
        let mut browse = Browse::default();
        let effect = on_runs_key(&mut follow, &mut browse, key(KeyCode::Char('f')), &view);
        assert_eq!(effect, Some(Effect::Handled));
        assert_eq!(status_word(follow.run_status), "Running");
        let shown = runs_shown(&follow, &view);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].id.as_str(), "r-new");
        assert!(browse.seen_inflight.is_empty());
    }

    #[test]
    fn the_list_does_not_mark_seen_and_opening_a_failed_run_does_once() {
        let failed = run("r1", RunStatus::Failed, 5);
        let world = world(vec![failed]);
        let view = world.view();
        let mut follow = Follow::default();
        let mut browse = Browse::default();
        assert_eq!(
            on_runs_key(&mut follow, &mut browse, key(KeyCode::Char('j')), &view),
            Some(Effect::Handled)
        );
        assert!(browse.seen_inflight.is_empty());
        let opened = on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view).unwrap();
        assert_eq!(marks(&opened), 1);
        assert_eq!(follow.open_run.as_deref(), Some("r1"));
        assert_eq!(
            on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view),
            None
        );
        assert_eq!(browse.seen_inflight.len(), 1);
        close_run(&mut follow, &mut browse);
        let again = on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view).unwrap();
        assert_eq!(marks(&again), 0);
    }

    #[test]
    fn an_older_server_opens_the_run_without_marking_it() {
        let failed = run("r1", RunStatus::Failed, 5);
        let mut world = world(vec![failed]);
        world.api_level = 1;
        let view = world.view();
        let mut follow = Follow::default();
        let mut browse = Browse::default();
        let opened = on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view).unwrap();
        assert_eq!(marks(&opened), 0);
        assert!(
            matches!(opened, Effect::Calls(ref calls) if calls.iter().any(|call| matches!(call, Call::LoadRunLog { .. })))
        );
    }

    #[test]
    fn cancel_starts_on_go_back_and_sends_runs_cancel_once() {
        let running = run("r1", RunStatus::Running, 5);
        let world = world(vec![running]);
        let view = world.view();
        let mut follow = Follow::default();
        let mut browse = Browse::default();
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view);
        assert_eq!(
            on_runs_key(&mut follow, &mut browse, key(KeyCode::Char('x')), &view),
            Some(Effect::Handled)
        );
        assert!(
            follow
                .cancel
                .as_ref()
                .is_some_and(|confirm| !confirm.focus_confirm)
        );
        assert_eq!(
            on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view),
            Some(Effect::Handled)
        );
        assert!(follow.cancel.is_none());

        on_runs_key(&mut follow, &mut browse, key(KeyCode::Char('x')), &view);
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Right), &view);
        let sent = on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view).unwrap();
        match sent {
            Effect::Calls(calls) => {
                assert_eq!(calls.len(), 1);
                assert!(matches!(calls[0], Call::Cancel(_)));
            }
            other => panic!("expected one cancel, got {other:?}"),
        }
        assert_eq!(
            on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view),
            Some(Effect::Handled)
        );
        assert!(
            follow
                .cancel
                .as_ref()
                .is_some_and(|confirm| confirm.submitting)
        );
    }

    #[test]
    fn a_queued_run_cannot_be_cancelled() {
        let queued = run("r1", RunStatus::Queued, 5);
        let world = world(vec![queued]);
        let view = world.view();
        let mut follow = Follow::default();
        let mut browse = Browse::default();
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view);
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Char('x')), &view);
        assert!(follow.cancel.is_none());
    }

    #[test]
    fn a_failed_decided_load_is_not_an_empty_list() {
        assert_eq!(
            decided_words(None, true),
            "Could not load decided approvals."
        );
        assert_ne!(decided_words(None, true), decided_words(Some(&[]), false));
        assert!(decided_words(Some(&[]), false).contains("Nothing decided yet"));
    }

    #[test]
    fn approve_and_reject_open_the_dialog_and_do_not_decide() {
        let mut world = world(vec![]);
        world.approvals.push(Approval {
            id: ApprovalId::from("ap1"),
            kind: "action".into(),
            title: "Run the migration".into(),
            details: String::new(),
            agent_id: AgentId::from("ada"),
            run_id: RunId::from("r1"),
            task_id: None,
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
        });
        let mut decided = world.approvals[0].clone();
        decided.id = ApprovalId::from("ap2");
        decided.status = ApprovalStatus::Approved;
        decided.title = "Already done".into();
        world.decided = Some(vec![decided]);
        let view = world.view();
        let mut follow = Follow::default();
        let approve = on_approvals_key(&mut follow, key(KeyCode::Char('a')), &view).unwrap();
        assert_eq!(
            approve,
            Effect::OpenApprove {
                id: ApprovalId::from("ap1"),
                reject: false,
            }
        );
        let reject = on_approvals_key(&mut follow, key(KeyCode::Char('d')), &view).unwrap();
        assert_eq!(
            reject,
            Effect::OpenApprove {
                id: ApprovalId::from("ap1"),
                reject: true,
            }
        );
        follow.approval_index = 1;
        assert_eq!(
            on_approvals_key(&mut follow, key(KeyCode::Char('a')), &view),
            Some(Effect::Handled)
        );
    }

    #[test]
    fn cancel_failure_latches_enter_until_another_key() {
        let mut r1 = run("r1", RunStatus::Running, 10);
        r1.task_id = None;
        let world = world(vec![r1]);
        let view = world.view();
        let mut follow = Follow::default();
        let mut browse = Browse::default();
        follow.open_run = Some("r1".into());

        on_runs_key(&mut follow, &mut browse, key(KeyCode::Char('x')), &view);
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Tab), &view);
        let first = on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view);
        assert!(matches!(first, Some(Effect::Calls(ref calls)) if calls.len() == 1));

        cancel_finished(&mut follow, false, "Already finished.".into());
        // Held Enter after failure is ignored.
        let held = on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view);
        assert_eq!(held, Some(Effect::Handled));
        // Move focus away and back clears latch, fresh Enter sends once.
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Tab), &view);
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Tab), &view);
        let retry = on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view);
        assert!(matches!(retry, Some(Effect::Calls(ref calls)) if calls.len() == 1));
    }

    #[test]
    fn stale_run_and_approval_indices_clamp_on_shrink() {
        let r1 = run("r1", RunStatus::Succeeded, 10);
        let mut world = world(vec![r1]);
        world.approvals.push(Approval {
            id: ApprovalId::from("ap1"),
            kind: "action".into(),
            title: "Deploy".into(),
            details: String::new(),
            agent_id: AgentId::from("ada"),
            run_id: RunId::from("r1"),
            task_id: None,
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
        });
        let view = world.view();
        let mut follow = Follow {
            run_index: 5,
            approval_index: 5,
            ..Follow::default()
        };
        let mut browse = Browse::default();
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Enter), &view);
        assert_eq!(follow.run_index, 0);
        assert_eq!(follow.open_run.as_deref(), Some("r1"));

        let effect = on_approvals_key(&mut follow, key(KeyCode::Enter), &view);
        assert_eq!(effect, Some(Effect::Handled));
        assert_eq!(follow.approval_index, 0);
        assert_eq!(follow.open_approval.as_deref(), Some("ap1"));
    }

    #[test]
    fn older_unseen_failed_run_opens_and_backspace_closes_details() {
        let old_fail = run("r-old", RunStatus::Failed, 1);
        let mut world = world(vec![]);
        world.approvals.push(Approval {
            id: ApprovalId::from("ap1"),
            kind: "action".into(),
            title: "Deploy".into(),
            details: String::new(),
            agent_id: AgentId::from("ada"),
            run_id: RunId::from("r-old"),
            task_id: None,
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
        });
        let unseen = vec![old_fail];
        let view = RunView {
            company_id: &world.company,
            api_level: 2,
            connected: true,
            runs: &world.runs,
            unseen_failed: &unseen,
            tasks: &world.tasks,
            agents: &world.agents,
            approvals: &world.approvals,
            decided: None,
            decided_failed: false,
            run_logs: &world.logs,
        };
        let mut follow = Follow {
            open_run: Some("r-old".into()),
            open_approval: Some("ap1".into()),
            ..Follow::default()
        };
        let mut browse = Browse::default();

        // Older unseen failed run resolves (does not auto-close) and handles `g` + `Backspace`.
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Char('g')), &view);
        assert_eq!(follow.open_run.as_deref(), Some("r-old"));
        assert!(follow.raw);
        on_runs_key(&mut follow, &mut browse, key(KeyCode::Backspace), &view);
        assert!(follow.open_run.is_none());

        // Backspace closes approval detail too.
        on_approvals_key(&mut follow, key(KeyCode::Backspace), &view);
        assert!(follow.open_approval.is_none());
    }
}
