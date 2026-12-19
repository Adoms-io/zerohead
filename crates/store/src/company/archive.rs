//! Archiving, restoring and deleting an agent (`plan/12`). Each is one transaction.

use rusqlite::{Transaction, TransactionBehavior, params};
use serde_json::json;
use zerohead_core::{
    Actor, Agent, AgentId, Approval, ConnectorId, RoutineId, Task, TaskComment, TaskId, Team,
    WakeupId, now_ms,
};

use super::approvals::approval_from_row;
use super::routines::pause_agent_routines;
use super::tasks::{get_task, insert_activity};
use super::teams::{Reach, move_teams_up_from, reach, settle};
use super::{CompanyDb, agent_from_row, read_agent_with_projects};
use crate::{Result, StoreError};

/// What archiving changed, so each change can be announced.
#[derive(Debug, Clone)]
pub struct Archived {
    pub agent: Agent,
    /// The open tasks that were the agent's and are now unassigned, then any other task one of
    /// its retired approvals unblocked (back to `todo`, its assignee kept).
    pub tasks: Vec<Task>,
    /// The `system` comment on each of those tasks.
    pub comments: Vec<TaskComment>,
    /// The agents that reported to it and now report to its manager (or to no one).
    pub moved: Vec<Agent>,
    /// Its pending approvals, now rejected by zerohead so no decision wakes it.
    pub approvals: Vec<Approval>,
    /// Its routines that were running, now paused (`plan/20`).
    pub routines: Vec<RoutineId>,
    /// The teams that sat under it, now in its place (`plan/22`).
    pub teams: Vec<Team>,
}

/// What deleting removed.
#[derive(Debug, Clone)]
pub struct Deleted {
    pub agent: Agent,
    /// The connectors it had been granted; the grants are gone.
    pub grants: Vec<ConnectorId>,
    /// Its routines that were still running, now paused (`plan/20`).
    pub routines: Vec<RoutineId>,
}

/// An agent as it stands, deleted ones included.
fn read_agent(tx: &Transaction<'_>, id: &AgentId) -> Result<Agent> {
    read_agent_with_projects(tx, id)?.ok_or_else(|| StoreError::NotFound(format!("agent {id}")))
}

/// An agent that is not deleted: a deleted one is "not found" to everything that changes one.
fn read_kept_agent(tx: &Transaction<'_>, id: &AgentId) -> Result<Agent> {
    let agent = read_agent(tx, id)?;
    if agent.deleted_at.is_some() {
        return Err(StoreError::NotFound(format!("agent {id}")));
    }
    Ok(agent)
}

impl CompanyDb {
    /// An agent that can be given work, a manager, a grant or a budget, or be run: an archived
    /// one is refused (`Conflict`) and a deleted one is not found.
    pub fn get_working_agent(&self, id: &AgentId) -> Result<Agent> {
        let agent = self.get_agent(id)?;
        if agent.deleted_at.is_some() {
            return Err(StoreError::NotFound(format!("agent {id}")));
        }
        if agent.archived_at.is_some() {
            return Err(StoreError::Conflict(format!(
                "{} is archived. Restore it first.",
                agent.name
            )));
        }
        Ok(agent)
    }

    /// Archived agents that are not deleted yet, the first archived first.
    pub fn list_archived_agents(&self) -> Result<Vec<Agent>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT * FROM agents WHERE archived_at IS NOT NULL AND deleted_at IS NULL
             ORDER BY archived_at, id",
        )?;
        let mut agents = statement
            .query_map([], agent_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        super::hydrate_agents_projects(&conn, &mut agents)?;
        Ok(agents)
    }

    /// Deleted agents, oldest deletion first. Only their names and titles mean anything now.
    pub fn list_deleted_agents(&self) -> Result<Vec<Agent>> {
        let conn = self.conn();
        let mut statement = conn
            .prepare("SELECT * FROM agents WHERE deleted_at IS NOT NULL ORDER BY deleted_at, id")?;
        let mut agents = statement
            .query_map([], agent_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        super::hydrate_agents_projects(&conn, &mut agents)?;
        Ok(agents)
    }

    /// Archived agents archived at `at` or earlier: the ones the sweep deletes.
    pub fn archived_by(&self, at: i64) -> Result<Vec<AgentId>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id FROM agents
             WHERE archived_at IS NOT NULL AND archived_at <= ?1 AND deleted_at IS NULL
             ORDER BY archived_at, id",
        )?;
        let ids = statement.query_map([at], |row| row.get::<_, String>(0))?;
        Ok(ids
            .map(|id| id.map(AgentId::from))
            .collect::<rusqlite::Result<_>>()?)
    }

    /// Archives the agent: it stops, its open tasks become unassigned, its reports move up to
    /// its manager, its pending wakeups are dropped and its pending approvals retired. Refused
    /// while a run of it is queued or running; nothing changes then.
    pub fn archive_agent(&self, id: &AgentId) -> Result<Archived> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let archived = archive_in(&tx, id, &Actor::User, None, now_ms())?;
        tx.commit()?;
        Ok(archived)
    }

    /// `agent_archive` (`plan/23` §3): `caller` archives an agent below it, with its reason in
    /// the activity log. Refused, changing nothing, for itself or anyone outside its reach.
    pub fn archive_agent_by(
        &self,
        caller: &AgentId,
        id: &AgentId,
        reason: &str,
    ) -> Result<Archived> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if id == caller {
            return Err(StoreError::Invalid("You cannot archive yourself.".into()));
        }
        let reach = reach(&tx, caller)?;
        if !reach.has_agent(id) {
            return Err(StoreError::Invalid(format!(
                "{} is not below you. {}",
                name_or_id(&tx, id),
                reach.agent_words()
            )));
        }
        let archived = archive_in(
            &tx,
            id,
            &Actor::Agent(caller.clone()),
            Some(reason),
            now_ms(),
        )?;
        tx.commit()?;
        Ok(archived)
    }
}

/// An agent's name when it exists and is not deleted, else its id: refusals say the same
/// whether or not it exists.
pub(super) fn name_or_id(tx: &Transaction<'_>, id: &AgentId) -> String {
    read_agent(tx, id)
        .ok()
        .filter(|a| a.deleted_at.is_none())
        .map_or_else(|| id.to_string(), |a| a.name)
}

/// Archives the agent inside `tx` (see [`CompanyDb::archive_agent`]). `reason` is recorded with
/// it when given.
pub(super) fn archive_in(
    tx: &Transaction<'_>,
    id: &AgentId,
    actor: &Actor,
    reason: Option<&str>,
    now: i64,
) -> Result<Archived> {
    let agent = read_kept_agent(tx, id)?;
    let name = agent.name.clone();
    if agent.archived_at.is_some() {
        return Err(StoreError::Conflict(format!("{name} is already archived.")));
    }
    let running: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM runs WHERE agent_id = ?1 AND status IN ('queued', 'running'))",
            [id.as_str()],
            |row| row.get(0),
        )?;
    if running {
        return Err(StoreError::Conflict(format!(
            "{name} is working. Cancel its run or wait for it to end, then archive it."
        )));
    }
    let because = format!("{name} was archived.");
    tx.execute(
        "UPDATE agents SET archived_at = ?2, updated_at = ?2 WHERE id = ?1",
        params![id.as_str(), now],
    )?;

    // Its pending wakeups: dropped, each said in the activity log.
    let wakeups: Vec<(String, Option<String>)> = {
        let mut statement = tx.prepare(
            "SELECT id, task_id FROM wakeups WHERE agent_id = ?1 AND status = 'pending'",
        )?;
        let rows = statement.query_map([id.as_str()], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    for (wakeup, task_id) in &wakeups {
        tx.execute(
            "UPDATE wakeups SET status = 'done', updated_at = ?2 WHERE id = ?1",
            params![wakeup, now],
        )?;
        insert_activity(
            tx,
            &Actor::System,
            "wakeup.dropped",
            "agent",
            id.as_str(),
            json!({"reason": because, "task_id": task_id, "wakeup_id": WakeupId::from(wakeup.clone())}),
            now,
        )?;
    }

    // Its pending approvals: retired as rejected by zerohead, which wakes nobody. A task
    // one of them blocked goes back to `todo`, as a decision would have put it.
    let pending: Vec<Approval> = {
        let mut statement = tx.prepare(
            "SELECT * FROM approvals WHERE agent_id = ?1 AND status = 'pending' ORDER BY id",
        )?;
        let rows = statement.query_map([id.as_str()], approval_from_row)?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut unblocked: Vec<TaskId> = Vec::new();
    for approval in &pending {
        let hire_json = approval
            .hire
            .as_ref()
            .map(super::approvals::scrub_hire_secrets)
            .map(|h| serde_json::to_string(&h))
            .transpose()
            .map_err(|error| StoreError::Conflict(error.to_string()))?;
        tx.execute(
            "UPDATE approvals SET status = 'rejected', decided_by = ?2, decided_at = ?3,
                     reason = ?4, updated_at = ?3, hire = COALESCE(?5, hire)
                 WHERE id = ?1 AND status = 'pending'",
            params![
                approval.id.as_str(),
                Actor::System.to_string(),
                now,
                because,
                hire_json,
            ],
        )?;
        super::inbox::close_approval_inbox(tx, &approval.id, now)?;
        if approval.blocked_task
            && let Some(task_id) = &approval.task_id
        {
            let changed = tx.execute(
                "UPDATE tasks SET status = 'todo',
                         status_version = status_version + 1, updated_at = ?2
                     WHERE id = ?1 AND status = 'blocked'",
                params![task_id.as_str(), now],
            )?;
            if changed > 0 && !unblocked.contains(task_id) {
                unblocked.push(task_id.clone());
            }
        }
        insert_activity(
            tx,
            &Actor::System,
            "approval.decided",
            "approval",
            approval.id.as_str(),
            json!({
                "decision": "rejected",
                "reason": because,
                "agent_id": approval.agent_id,
                "task_id": approval.task_id,
            }),
            now,
        )?;
    }
    let mut approvals = Vec::with_capacity(pending.len());
    for approval in pending {
        approvals.push(tx.query_row(
            "SELECT * FROM approvals WHERE id = ?1",
            [approval.id.as_str()],
            approval_from_row,
        )?);
    }

    // Its open tasks: unassigned, each with a `system` comment (which wakes nobody).
    // Chat threads (`kind = 'chat'`) stay linked to the assistant so they remain readable while
    // archived and resume if the assistant is restored (`plan/31`).
    let open: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT id FROM tasks
                 WHERE assignee_agent_id = ?1
                   AND kind <> 'chat'
                   AND status NOT IN ('done', 'cancelled')
                 ORDER BY number",
        )?;
        let rows = statement.query_map([id.as_str()], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut tasks = Vec::with_capacity(open.len());
    let mut comments = Vec::with_capacity(open.len());
    for task_id in open {
        let task_id = TaskId::from(task_id);
        tx.execute(
            "UPDATE tasks SET assignee_agent_id = NULL, updated_at = ?2 WHERE id = ?1",
            params![task_id.as_str(), now],
        )?;
        let comment = TaskComment {
            id: zerohead_core::CommentId::new(),
            task_id: task_id.clone(),
            author: Actor::System,
            body: format!("Unassigned: {because}"),
            invocation: None,
            created_at: now,
        };
        tx.execute(
            "INSERT INTO task_comments (id, task_id, author, body, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                comment.id.as_str(),
                task_id.as_str(),
                comment.author.to_string(),
                comment.body,
                now
            ],
        )?;
        tasks.push(get_task(tx, &task_id)?);
        comments.push(comment);
    }
    // A task a retired approval unblocked that is not one of the above (given to another
    // agent, or to no one, since the approval was asked): it changed too, so it is said.
    for task_id in unblocked {
        if !tasks.iter().any(|t| t.id == task_id) {
            tasks.push(get_task(tx, &task_id)?);
        }
    }

    // Its reports: now under its manager, or at the top.
    let reports: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT id FROM agents WHERE reports_to = ?1 AND deleted_at IS NULL ORDER BY id",
        )?;
        let rows = statement.query_map([id.as_str()], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut moved = Vec::with_capacity(reports.len());
    for report in reports {
        let report = AgentId::from(report);
        tx.execute(
            "UPDATE agents SET reports_to = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                report.as_str(),
                agent.reports_to.as_ref().map(AgentId::as_str),
                now
            ],
        )?;
        moved.push(read_agent(tx, &report)?);
    }
    // Its teams: now in its place, and their people's managers worked out again.
    let teams = move_teams_up_from(tx, &agent, now)?;
    let settled = settle(tx, now, &[])?;
    for changed in settled.agents {
        match moved.iter_mut().find(|m| m.id == changed.id) {
            Some(slot) => *slot = changed,
            None => moved.push(changed),
        }
    }

    let routines = pause_agent_routines(tx, id, &because, now)?;
    insert_activity(
        tx,
        actor,
        "agent.archived",
        "agent",
        id.as_str(),
        json!({
            "name": name,
            "reason": reason,
            "tasks": tasks.iter().map(|task| &task.id).collect::<Vec<_>>(),
            "moved": moved.iter().map(|agent| &agent.id).collect::<Vec<_>>(),
            "wakeups": wakeups.len(),
            "approvals": approvals.iter().map(|approval| &approval.id).collect::<Vec<_>>(),
        }),
        now,
    )?;
    // A team's task asked of it: the ask is spent, so the owner is asked (`plan/22`).
    for task in settled.tasks {
        if !tasks.iter().any(|t| t.id == task.id) {
            tasks.push(task);
        }
    }
    let agent = read_agent(tx, id)?;
    Ok(Archived {
        agent,
        tasks,
        comments,
        moved,
        approvals,
        routines,
        teams,
    })
}

impl CompanyDb {
    /// Takes the agent out of the archive, paused. Its tasks and reports are not given back, and
    /// nothing is woken. It keeps its manager only when that manager is active or paused and does
    /// not work on its own (`plan/14`: nobody reports to one that does).
    pub fn restore_agent(&self, id: &AgentId) -> Result<Agent> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let agent = restore_in(&tx, id, &Actor::User, now_ms())?;
        tx.commit()?;
        Ok(agent)
    }

    /// `agent_restore` (`plan/23` §3): `caller` restores an archived agent whose kept manager is
    /// the caller or an agent below it. It comes back paused; nothing is woken.
    pub fn restore_agent_by(&self, caller: &AgentId, id: &AgentId) -> Result<Agent> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reach = reach(&tx, caller)?;
        let target = read_agent(&tx, id).ok().filter(|a| a.archived_at.is_some());
        if !target.as_ref().is_some_and(|a| reach.covers(a)) {
            let archived: Vec<String> = archived_in_reach(&tx, &reach)?
                .iter()
                .map(|a| format!("{} ({})", a.name, a.id))
                .collect();
            let can = if archived.is_empty() {
                "No archived agent reported to you or to an agent below you.".to_owned()
            } else {
                format!(
                    "The archived agents you can restore: {}.",
                    archived.join(", ")
                )
            };
            return Err(StoreError::Invalid(format!(
                "{} is not an archived agent of yours. {can}",
                name_or_id(&tx, id)
            )));
        }
        let agent = restore_in(&tx, id, &Actor::Agent(caller.clone()), now_ms())?;
        tx.commit()?;
        Ok(agent)
    }
}

/// Archived agents (not deleted) the caller may restore or ask to delete.
fn archived_in_reach(tx: &Transaction<'_>, reach: &Reach) -> Result<Vec<Agent>> {
    let mut statement = tx.prepare(
        "SELECT * FROM agents WHERE archived_at IS NOT NULL AND deleted_at IS NULL
         ORDER BY archived_at, id",
    )?;
    let agents = statement.query_map([], agent_from_row)?;
    let agents: Vec<Agent> = agents.collect::<rusqlite::Result<_>>()?;
    Ok(agents.into_iter().filter(|a| reach.covers(a)).collect())
}

/// Restores the agent inside `tx` (see [`CompanyDb::restore_agent`]).
pub(super) fn restore_in(
    tx: &Transaction<'_>,
    id: &AgentId,
    actor: &Actor,
    now: i64,
) -> Result<Agent> {
    let agent = read_kept_agent(tx, id)?;
    if agent.archived_at.is_none() {
        return Err(StoreError::Conflict(format!(
            "{} is not archived.",
            agent.name
        )));
    }
    tx.execute(
        "UPDATE agents SET archived_at = NULL, status = 'paused', updated_at = ?2,
                 reports_to = (SELECT boss.id FROM agents AS boss
                               WHERE boss.id = agents.reports_to
                                 AND boss.archived_at IS NULL AND boss.deleted_at IS NULL
                                 AND boss.independent = 0)
             WHERE id = ?1",
        params![id.as_str(), now],
    )?;
    insert_activity(
        tx,
        actor,
        "agent.restored",
        "agent",
        id.as_str(),
        json!({"name": agent.name}),
        now,
    )?;
    read_agent(tx, id)
}

impl CompanyDb {
    /// Deletes an archived agent for good: its settings (secrets included), instructions,
    /// heartbeat, connector grants and agent budget go. The row stays, with its name, so past
    /// runs, costs and activity keep their agent. `actor` is the owner, or zerohead for the
    /// 30-day sweep. Removing the agent's own folder is the caller's.
    pub fn delete_agent_as(&self, id: &AgentId, actor: &Actor) -> Result<Deleted> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let deleted = delete_in(&tx, id, actor, now_ms())?;
        tx.commit()?;
        Ok(deleted)
    }

    /// [`CompanyDb::delete_agent_as`] by the owner.
    pub fn delete_agent(&self, id: &AgentId) -> Result<Deleted> {
        self.delete_agent_as(id, &Actor::User)
    }
}

/// Deletes an archived agent inside `tx` (see [`CompanyDb::delete_agent_as`]).
pub(super) fn delete_in(
    tx: &Transaction<'_>,
    id: &AgentId,
    actor: &Actor,
    now: i64,
) -> Result<Deleted> {
    delete_in_with_reason(tx, id, actor, None, now)
}

/// Deletes an archived agent inside `tx`, recording `reason` and `without_approval` when a
/// manager deletes without approval.
pub(super) fn delete_in_with_reason(
    tx: &Transaction<'_>,
    id: &AgentId,
    actor: &Actor,
    reason: Option<&str>,
    now: i64,
) -> Result<Deleted> {
    let agent = read_kept_agent(tx, id)?;
    if agent.archived_at.is_none() {
        return Err(StoreError::Conflict(format!(
            "Archive {} first.",
            agent.name
        )));
    }
    tx.execute(
        "UPDATE agents SET deleted_at = ?2, updated_at = ?2, instructions = '',
                 instructions_author = NULL, instructions_updated_at = NULL,
                 adapter_config = '{}', heartbeat_interval_s = NULL, holds = '[]',
                 budget_blocked = 0, hold_reason = NULL
             WHERE id = ?1",
        params![id.as_str(), now],
    )?;
    let grants: Vec<String> = {
        let mut statement = tx.prepare(
            "SELECT connector_id FROM connector_grants WHERE agent_id = ?1 ORDER BY connector_id",
        )?;
        let rows = statement.query_map([id.as_str()], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    tx.execute(
        "DELETE FROM connector_grants WHERE agent_id = ?1",
        [id.as_str()],
    )?;
    tx.execute(
        "DELETE FROM budgets WHERE scope = 'agent' AND agent_id = ?1",
        [id.as_str()],
    )?;
    tx.execute(
        "UPDATE wakeups SET status = 'done', updated_at = ?2
             WHERE agent_id = ?1 AND status = 'pending'",
        params![id.as_str(), now],
    )?;
    let routines = pause_agent_routines(tx, id, &format!("{} was deleted.", agent.name), now)?;
    let mut details = json!({"name": agent.name});
    if let Some(reason) = reason {
        details["reason"] = json!(reason);
        details["without_approval"] = json!(true);
    }
    insert_activity(
        tx,
        actor,
        "agent.deleted",
        "agent",
        id.as_str(),
        details,
        now,
    )?;
    let agent = read_agent(tx, id)?;
    Ok(Deleted {
        agent,
        grants: grants.into_iter().map(ConnectorId::from).collect(),
        routines,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tasks::tests::new_task;
    use super::super::tests::{company_db, new_agent};
    use super::*;
    use crate::{ApprovalRequest, RunFinish, StoreError, TaskFilter};
    use serde_json::json;
    use zerohead_core::{
        Actor, AgentStatus, ApprovalStatus, BudgetScope, ConnectorGrantScope, RunStatus,
        TaskStatus, WakeReason,
    };

    fn finish_run(db: &CompanyDb, agent: &zerohead_core::AgentId) -> zerohead_core::RunId {
        db.add_wakeup(agent, None, WakeReason::Manual).unwrap();
        let wakeup = db.pending_wakeups().unwrap().remove(0);
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        db.finish_run(
            &run.id,
            RunFinish {
                status: RunStatus::Succeeded,
                exit_code: Some(0),
                error: None,
                result_text: None,
            },
        )
        .unwrap();
        run.id
    }

    #[test]
    fn a_task_a_retired_approval_unblocks_is_handed_back_even_when_it_is_not_the_agents() {
        // Bo asked on a task that was later given to Ada. Archiving Bo retires the approval and
        // unblocks the task: the task is in what archiving changed, so its event is sent.
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let bo = db.create_agent(new_agent("Bo", None)).unwrap();
        let run = finish_run(&db, &bo.id);
        let task = db.create_task(new_task("Ask first", Some(&bo.id))).unwrap();
        db.request_approval(&ApprovalRequest {
            kind: "decision".into(),
            title: "Ship it?".into(),
            details: String::new(),
            agent_id: bo.id.clone(),
            run_id: run,
            task_id: Some(task.id.clone()),
            actor: Actor::Agent(bo.id.clone()).to_string(),
        })
        .unwrap();
        db.update_task(
            &task.id,
            crate::TaskPatch {
                assignee_agent_id: Some(Some(ada.id.clone())),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(db.get_task(&task.id).unwrap().status, TaskStatus::Blocked);

        let archived = db.archive_agent(&bo.id).unwrap();

        let unblocked = archived
            .tasks
            .iter()
            .find(|t| t.id == task.id)
            .expect("the unblocked task is in what archiving changed");
        assert_eq!(unblocked.status, TaskStatus::Todo);
        assert_eq!(unblocked.assignee_agent_id.as_ref(), Some(&ada.id));
        // It stays Ada's, with no comment: only the archived agent's own tasks get one.
        assert!(archived.comments.iter().all(|c| c.task_id != task.id));
    }

    #[test]
    fn archiving_hands_the_work_back_in_one_transaction() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let bo = db.create_agent(new_agent("Bo", Some(&ada.id))).unwrap();
        let cy = db.create_agent(new_agent("Cy", Some(&bo.id))).unwrap();
        let run = finish_run(&db, &bo.id);
        let open = db.create_task(new_task("Open", Some(&bo.id))).unwrap();
        let mut finished = new_task("Finished", Some(&bo.id));
        finished.status = TaskStatus::Done;
        let finished = db.create_task(finished).unwrap();
        db.add_wakeup(&bo.id, Some(&open.id), WakeReason::Assignment)
            .unwrap();
        let approval = db
            .request_approval(&ApprovalRequest {
                kind: "decision".into(),
                title: "Ship it?".into(),
                details: String::new(),
                agent_id: bo.id.clone(),
                run_id: run,
                task_id: Some(open.id.clone()),
                actor: Actor::Agent(bo.id.clone()).to_string(),
            })
            .unwrap();
        assert_eq!(db.get_task(&open.id).unwrap().status, TaskStatus::Blocked);

        let archived = db.archive_agent(&bo.id).unwrap();

        assert!(archived.agent.archived_at.is_some());
        assert_eq!(archived.tasks.len(), 1, "only the open task");
        let open = db.get_task(&open.id).unwrap();
        assert_eq!(open.assignee_agent_id, None);
        assert_eq!(open.status, TaskStatus::Todo, "no longer blocked on Bo");
        assert_eq!(
            db.get_task(&finished.id).unwrap().assignee_agent_id,
            Some(bo.id.clone()),
            "finished work keeps its name"
        );
        let comments = db.list_comments(&open.id).unwrap();
        assert_eq!(comments.len(), 1);
        assert_eq!(comments[0].author, Actor::System);
        assert_eq!(comments[0].body, "Unassigned: Bo was archived.");
        assert_eq!(
            db.get_agent(&cy.id).unwrap().reports_to,
            Some(ada.id.clone()),
            "Cy now reports to Bo's manager"
        );
        assert_eq!(archived.moved.len(), 1);
        assert!(db.pending_wakeups().unwrap().is_empty());
        let retired = db.get_approval(&approval.id).unwrap();
        assert_eq!(retired.status, ApprovalStatus::Rejected);
        assert_eq!(retired.decided_by.as_deref(), Some("system"));
        assert_eq!(archived.approvals.len(), 1);
        let actions: Vec<_> = db
            .list_activity(20)
            .unwrap()
            .into_iter()
            .map(|entry| entry.action)
            .collect();
        assert!(
            actions.contains(&"agent.archived".to_owned()),
            "{actions:?}"
        );
        assert!(
            actions.contains(&"wakeup.dropped".to_owned()),
            "{actions:?}"
        );

        let listed: Vec<_> = db
            .list_agents()
            .unwrap()
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(listed, vec![ada.id.clone(), cy.id.clone()]);
        let in_archive: Vec<_> = db
            .list_archived_agents()
            .unwrap()
            .into_iter()
            .map(|a| a.id)
            .collect();
        assert_eq!(in_archive, vec![bo.id.clone()]);
        assert!(
            db.list_tasks(&TaskFilter::default()).unwrap().len() == 2,
            "no task is lost"
        );
    }

    #[test]
    fn archiving_is_refused_while_a_run_is_going_and_changes_nothing() {
        let (_dir, db) = company_db();
        let bo = db.create_agent(new_agent("Bo", None)).unwrap();
        let task = db.create_task(new_task("Open", Some(&bo.id))).unwrap();
        db.add_wakeup(&bo.id, None, WakeReason::Manual).unwrap();
        let wakeup = db.pending_wakeups().unwrap().remove(0);
        db.claim_wakeup(&wakeup).unwrap().unwrap();

        match db.archive_agent(&bo.id) {
            Err(StoreError::Conflict(message)) => assert_eq!(
                message,
                "Bo is working. Cancel its run or wait for it to end, then archive it."
            ),
            other => panic!("{other:?}"),
        }
        assert_eq!(db.get_agent(&bo.id).unwrap().archived_at, None);
        assert_eq!(
            db.get_task(&task.id).unwrap().assignee_agent_id,
            Some(bo.id)
        );
    }

    #[test]
    fn no_wakeup_is_made_for_an_archived_agent_and_a_dropped_one_is_not_claimed() {
        let (_dir, db) = company_db();
        let bo = db.create_agent(new_agent("Bo", None)).unwrap();
        db.add_wakeup(&bo.id, None, WakeReason::Manual).unwrap();
        let read_before = db.pending_wakeups().unwrap().remove(0);
        db.archive_agent(&bo.id).unwrap();
        assert!(
            db.claim_wakeup(&read_before).unwrap().is_none(),
            "a wakeup the archive dropped is never claimed"
        );
        assert!(!db.add_wakeup(&bo.id, None, WakeReason::Manual).unwrap());
        assert!(db.pending_wakeups().unwrap().is_empty());
    }

    #[test]
    fn restoring_pauses_the_agent_and_wakes_nothing() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let bo = db.create_agent(new_agent("Bo", Some(&ada.id))).unwrap();
        db.archive_agent(&bo.id).unwrap();
        db.archive_agent(&ada.id).unwrap();
        let restored = db.restore_agent(&bo.id).unwrap();
        assert_eq!(restored.archived_at, None);
        assert_eq!(restored.status, AgentStatus::Paused);
        assert_eq!(
            restored.reports_to, None,
            "its manager is archived, so it reports to the owner"
        );
        assert!(db.pending_wakeups().unwrap().is_empty());
        assert!(matches!(
            db.restore_agent(&bo.id),
            Err(StoreError::Conflict(_))
        ));
    }

    #[test]
    fn archive_and_restore_never_give_an_agent_on_its_own_a_report_or_a_manager() {
        let (_dir, db) = company_db();
        // Archiving one on its own moves nobody: nobody reports to it and it has no manager.
        let mut solo = new_agent("Sol", None);
        solo.independent = true;
        let sol = db.create_agent(solo).unwrap();
        let archived = db.archive_agent(&sol.id).unwrap();
        assert!(archived.moved.is_empty());
        let restored = db.restore_agent(&sol.id).unwrap();
        assert!(restored.independent);
        assert_eq!(restored.reports_to, None);

        // Bo is archived while reporting to Ada; Ada then works on its own (the owner's check
        // sees only agents that are not archived). Restored, Bo reports to the owner, not to Ada.
        let ada = db.create_agent(new_agent("Ada", None)).unwrap();
        let bo = db.create_agent(new_agent("Bo", Some(&ada.id))).unwrap();
        db.archive_agent(&bo.id).unwrap();
        let mut on_its_own = db.get_agent(&ada.id).unwrap();
        on_its_own.independent = true;
        db.save_agent(&on_its_own).unwrap();
        let restored = db.restore_agent(&bo.id).unwrap();
        assert_eq!(
            restored.reports_to, None,
            "nobody reports to an agent that works on its own"
        );
    }

    #[test]
    fn only_an_archived_agent_is_deleted_and_its_secrets_go() {
        let (_dir, db) = company_db();
        let mut agent = new_agent("Bo", None);
        agent.adapter_config = json!({"env": {"TOKEN": (["made", "up", "value"].join("-"))}});
        agent.instructions = "Write the site.".into();
        agent.heartbeat_interval_s = Some(600);
        let bo = db.create_agent(agent).unwrap();
        db.upsert_budget(BudgetScope::Agent, Some(&bo.id), None, 10, 80, true, 1)
            .unwrap();
        let connector = db
            .create_connector(crate::NewConnector {
                id: zerohead_core::ConnectorId::new(),
                slug: "docs".into(),
                name: "Docs".into(),
                url: "http://127.0.0.1:9/mcp".into(),
                auth: zerohead_core::ConnectorAuth::None,
                headers: Default::default(),
                enabled: true,
                approval: zerohead_core::ConnectorApproval::default(),
                preset: None,
                sealed: None,
            })
            .unwrap();
        db.set_connector_grant(&bo.id, &connector.id, &ConnectorGrantScope::Connector)
            .unwrap();

        match db.delete_agent(&bo.id) {
            Err(StoreError::Conflict(message)) => assert_eq!(message, "Archive Bo first."),
            other => panic!("{other:?}"),
        }
        db.archive_agent(&bo.id).unwrap();
        let deleted = db.delete_agent(&bo.id).unwrap();
        assert_eq!(deleted.grants, vec![connector.id.clone()]);

        let gone = db.get_agent(&bo.id).unwrap();
        assert!(gone.deleted_at.is_some());
        assert_eq!(gone.name, "Bo", "the name stays for past records");
        assert_eq!(gone.adapter_config, json!({}));
        assert_eq!(gone.instructions, "");
        assert_eq!(gone.heartbeat_interval_s, None);
        assert!(db.list_budgets().unwrap().is_empty());
        assert!(
            db.list_connector_grants(None, Some(&bo.id))
                .unwrap()
                .is_empty()
        );
        assert!(db.list_agents().unwrap().is_empty());
        assert!(db.list_archived_agents().unwrap().is_empty());
        assert!(matches!(
            db.restore_agent(&bo.id),
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            db.archive_agent(&bo.id),
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            db.delete_agent(&bo.id),
            Err(StoreError::NotFound(_))
        ));
        assert!(
            db.list_activity(10)
                .unwrap()
                .iter()
                .any(|entry| entry.action == "agent.deleted" && entry.details["name"] == "Bo")
        );
    }

    #[test]
    fn the_archive_lists_who_is_due_by_a_given_time() {
        let (_dir, db) = company_db();
        let bo = db.create_agent(new_agent("Bo", None)).unwrap();
        let archived = db.archive_agent(&bo.id).unwrap().agent.archived_at.unwrap();
        assert!(db.archived_by(archived - 1).unwrap().is_empty());
        assert_eq!(db.archived_by(archived).unwrap(), vec![bo.id]);
    }

    #[test]
    fn archiving_an_assistant_keeps_its_chats_linked_read_only_and_restorable() {
        let (_dir, db) = company_db();
        let mut assistant = new_agent("Bo", None);
        assistant.independent = true;
        let bo = db.create_agent(assistant).unwrap();

        let (thread, _) = db
            .create_chat_thread(&bo.id, "Plan my week", Some("Weekly plan"))
            .unwrap();
        let work_task = db
            .create_task(new_task("Regular task", Some(&bo.id)))
            .unwrap();

        let archived = db.archive_agent(&bo.id).unwrap();
        // Regular work task is unassigned, but the chat thread stays linked to Bo.
        assert_eq!(
            archived.tasks.iter().map(|t| &t.id).collect::<Vec<_>>(),
            vec![&work_task.id]
        );
        let kept_chat = db.get_task(&thread.id).unwrap();
        assert_eq!(kept_chat.assignee_agent_id.as_ref(), Some(&bo.id));

        // Chat is still listed for the archived assistant, and sending is refused (read-only).
        let listed = db.list_chat_threads(Some(&bo.id), false).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, thread.id);
        assert!(matches!(
            db.send_chat_message(&thread.id, "Still there?"),
            Err(StoreError::Invalid(msg)) if msg.contains("archived")
        ));

        // Restoring the assistant brings the chat back to writable.
        db.restore_agent(&bo.id).unwrap();
        let (updated, comment) = db.send_chat_message(&thread.id, "Welcome back").unwrap();
        assert_eq!(updated.id, thread.id);
        assert_eq!(comment.body, "Welcome back");
    }
}
