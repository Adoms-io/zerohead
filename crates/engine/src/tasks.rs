//! Task changes that can wake agents: creating, updating and commenting on tasks, and running an
//! agent by hand. Both the client protocol and the agent tools go through these, so the wake
//! rules live in one place.

use serde_json::json;
use zerohead_core::{
    Actor, AgentId, AgentStatus, CompanyId, Event, Task, TaskComment, TaskId, WakeReason,
};
use zerohead_store::{CompanyDb, NewTask, TaskPatch};

use crate::{Engine, EngineError, Result};

impl Engine {
    /// Creates a task and wakes its assignee.
    pub fn create_task(&self, company_id: &CompanyId, new: NewTask) -> Result<Task> {
        let db = self.inner.store.company(company_id)?;
        check_title(&new.title)?;
        if let Some(project_id) = &new.project_id {
            db.get_project(project_id)?;
        }
        if let Some(assignee) = &new.assignee_agent_id {
            db.get_agent(assignee)?;
        }
        if let Some(parent) = &new.parent_task_id {
            db.get_task(parent)?;
        }
        for blocker in &new.blocked_by {
            db.get_task(blocker)?;
        }
        let actor = new.created_by.clone();
        let task = db.create_task(new)?;
        db.add_activity(
            &actor,
            "task.created",
            "task",
            task.id.as_str(),
            json!({"title": task.title, "assignee_agent_id": task.assignee_agent_id}),
        )?;
        self.publish(company_id, Event::TaskCreated { task: task.clone() });
        if let Some(assignee) = &task.assignee_agent_id {
            wake(&db, assignee, &task.id, WakeReason::Assignment, &actor)?;
        }
        Ok(task)
    }

    /// Changes a task and wakes its new assignee if the assignee changed.
    pub fn update_task(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        patch: TaskPatch,
    ) -> Result<Task> {
        let db = self.inner.store.company(company_id)?;
        if let Some(title) = &patch.title {
            check_title(title)?;
        }
        if let Some(Some(project_id)) = &patch.project_id {
            db.get_project(project_id)?;
        }
        if let Some(Some(assignee)) = &patch.assignee_agent_id {
            db.get_agent(assignee)?;
        }
        if let Some(Some(parent)) = &patch.parent_task_id {
            check_parent(&db, task_id, parent)?;
        }
        for blocker in patch.blocked_by.iter().flatten() {
            if blocker == task_id {
                return Err(EngineError::Invalid("a task cannot block itself".into()));
            }
            db.get_task(blocker)?;
        }

        let (before, task) = db.update_task(task_id, patch)?;
        let mut changes = serde_json::Map::new();
        if before.status != task.status {
            changes.insert(
                "status".into(),
                json!({"from": before.status, "to": task.status}),
            );
        }
        if before.assignee_agent_id != task.assignee_agent_id {
            let change = json!({"from": before.assignee_agent_id, "to": task.assignee_agent_id});
            changes.insert("assignee_agent_id".into(), change);
        }
        db.add_activity(
            actor,
            "task.updated",
            "task",
            task.id.as_str(),
            changes.into(),
        )?;
        self.publish(company_id, Event::TaskUpdated { task: task.clone() });
        if before.assignee_agent_id != task.assignee_agent_id
            && let Some(assignee) = &task.assignee_agent_id
        {
            wake(&db, assignee, &task.id, WakeReason::Assignment, actor)?;
        }
        Ok(task)
    }

    /// Adds a comment and wakes the task's assignee, unless the assignee wrote it or zerohead
    /// itself did.
    pub fn add_comment(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        body: &str,
    ) -> Result<TaskComment> {
        let db = self.inner.store.company(company_id)?;
        if body.trim().is_empty() {
            return Err(EngineError::Invalid("a comment needs some text".into()));
        }
        let task = db.get_task(task_id)?;
        let comment = db.add_comment(task_id, actor, body)?;
        db.add_activity(
            actor,
            "comment.created",
            "task",
            task_id.as_str(),
            json!({"comment_id": comment.id}),
        )?;
        self.publish(
            company_id,
            Event::CommentCreated {
                comment: comment.clone(),
            },
        );
        // A system comment reports a failed run. Waking the agent for it would be a retry.
        if let Some(assignee) = &task.assignee_agent_id
            && *actor != Actor::System
        {
            wake(&db, assignee, task_id, WakeReason::Comment, actor)?;
        }
        Ok(comment)
    }

    /// Asks for an agent to be run, as the user. With a task, the task must be the agent's.
    pub fn run_now(
        &self,
        company_id: &CompanyId,
        agent_id: &AgentId,
        task_id: Option<&TaskId>,
    ) -> Result<()> {
        let db = self.inner.store.company(company_id)?;
        let agent = db.get_agent(agent_id)?;
        if agent.status == AgentStatus::Paused {
            return Err(EngineError::Conflict(format!(
                "{} is paused; resume the agent before running it",
                agent.name
            )));
        }
        if let Some(task_id) = task_id
            && db.get_task(task_id)?.assignee_agent_id.as_ref() != Some(agent_id)
        {
            return Err(EngineError::Invalid(format!(
                "the task is not assigned to {}",
                agent.name
            )));
        }
        db.add_wakeup(agent_id, task_id, WakeReason::Manual)?;
        db.add_activity(
            &Actor::User,
            "agent.run_requested",
            "agent",
            agent_id.as_str(),
            json!({"task_id": task_id}),
        )?;
        Ok(())
    }
}

/// Wakes `agent_id` about a task, unless the agent itself caused it: an agent's own changes
/// never wake it.
fn wake(
    db: &CompanyDb,
    agent_id: &AgentId,
    task_id: &TaskId,
    reason: WakeReason,
    actor: &Actor,
) -> Result<()> {
    if actor.agent_id() != Some(agent_id) {
        db.add_wakeup(agent_id, Some(task_id), reason)?;
    }
    Ok(())
}

fn check_title(title: &str) -> Result<()> {
    if title.trim().is_empty() {
        return Err(EngineError::Invalid("a task needs a title".into()));
    }
    Ok(())
}

/// The new parent must exist and must not be the task itself or one of its descendants.
fn check_parent(db: &CompanyDb, task_id: &TaskId, parent: &TaskId) -> Result<()> {
    let mut ancestor = Some(parent.clone());
    while let Some(id) = ancestor {
        if id == *task_id {
            return Err(EngineError::Invalid(
                "a task cannot be its own parent or ancestor".into(),
            ));
        }
        ancestor = db.get_task(&id)?.parent_task_id;
    }
    Ok(())
}
