//! Task changes that can wake agents: creating, updating and commenting on tasks, and running an
//! agent by hand. Both the client protocol and the agent tools go through these, so the wake
//! rules live in one place.

use serde_json::json;
use zerohead_core::{
    Actor, AgentId, AgentStatus, CompanyId, Event, RunId, Task, TaskComment, TaskId, TaskStatus,
    WakeReason, now_ms,
};
use zerohead_store::{CompanyDb, NewTask, TaskPatch, TaskUpdateOutcome};

use crate::{Engine, EngineError, Result};

impl Engine {
    /// Creates a task and wakes its assignee.
    pub fn create_task(&self, company_id: &CompanyId, new: NewTask) -> Result<Task> {
        self.create_task_inner(company_id, new, None)
    }

    pub fn create_task_for_tool(
        &self,
        company_id: &CompanyId,
        new: NewTask,
        run_id: &RunId,
    ) -> Result<Task> {
        self.create_task_inner(company_id, new, Some(run_id))
    }

    fn create_task_inner(
        &self,
        company_id: &CompanyId,
        new: NewTask,
        tool_run: Option<&RunId>,
    ) -> Result<Task> {
        let db = self.inner.store.company(company_id)?;
        check_title(&new.title)?;
        if let Some(project_id) = &new.project_id {
            db.get_project(project_id)?;
        }
        if let Some(assignee) = &new.assignee_agent_id {
            db.get_working_agent(assignee)?;
        }
        if let Some(parent) = &new.parent_task_id {
            db.get_task(parent)?;
        }
        for blocker in &new.blocked_by {
            db.get_task(blocker)?;
        }
        let task = match tool_run {
            Some(run_id) => {
                db.create_task_with_tool_activity(new, run_id)
                    .map_err(|err| match err {
                        zerohead_store::StoreError::Invalid(msg) => EngineError::Invalid(msg),
                        other => EngineError::Store(other),
                    })?
            }
            None => db
                .create_task_with_side_effects(new)
                .map_err(|err| match err {
                    zerohead_store::StoreError::Invalid(msg) => EngineError::Invalid(msg),
                    other => EngineError::Store(other),
                })?,
        };
        self.publish(company_id, Event::TaskCreated { task: task.clone() });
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
        Ok(self
            .update_task_inner(company_id, actor, task_id, patch, None)?
            .task)
    }

    pub fn update_task_for_tool(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        patch: TaskPatch,
        run_id: &RunId,
    ) -> Result<Task> {
        Ok(self
            .update_task_inner(
                company_id,
                actor,
                task_id,
                patch,
                Some(("task_set_status", run_id)),
            )?
            .task)
    }

    pub fn update_task_for_tool_outcome(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        patch: TaskPatch,
        run_id: &RunId,
        tool_name: &str,
    ) -> Result<TaskUpdateOutcome> {
        self.update_task_inner(company_id, actor, task_id, patch, Some((tool_name, run_id)))
    }

    pub fn update_task_for_tool_named(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        patch: TaskPatch,
        run_id: &RunId,
        tool_name: &str,
    ) -> Result<Task> {
        Ok(self
            .update_task_inner(company_id, actor, task_id, patch, Some((tool_name, run_id)))?
            .task)
    }

    fn update_task_inner(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        patch: TaskPatch,
        tool_run: Option<(&str, &RunId)>,
    ) -> Result<TaskUpdateOutcome> {
        if patch.include_subtasks && patch.status != Some(TaskStatus::Done) {
            return Err(EngineError::Invalid(
                "include_subtasks can only be used when marking a task done".into(),
            ));
        }
        let db = self.inner.store.company(company_id)?;
        if let Some(title) = &patch.title {
            check_title(title)?;
        }
        if let Some(Some(project_id)) = &patch.project_id {
            db.get_project(project_id)?;
        }
        if let Some(Some(assignee)) = &patch.assignee_agent_id {
            db.get_working_agent(assignee)?;
        }
        if let Some(Some(parent)) = &patch.parent_task_id {
            check_parent(&db, task_id, parent)?;
        }
        if let Some(blockers) = &patch.blocked_by {
            for blocker in blockers {
                if blocker == task_id {
                    return Err(EngineError::Invalid("a task cannot block itself".into()));
                }
                db.get_task(blocker)?;
            }
            db.check_blocker_acyclic(task_id, blockers)
                .map_err(|err| match err {
                    zerohead_store::StoreError::Invalid(msg) => EngineError::Invalid(msg),
                    other => EngineError::Store(other),
                })?;
        }

        let map_store_err = |err: zerohead_store::StoreError| match err {
            zerohead_store::StoreError::Invalid(msg) => EngineError::Invalid(msg),
            zerohead_store::StoreError::Conflict(msg) => EngineError::Conflict(msg),
            other => EngineError::Store(other),
        };
        let outcome = match tool_run {
            Some((tool_name, run_id)) => db
                .update_task_cascade_with_named_tool_activity(
                    task_id, patch, actor, run_id, tool_name,
                )
                .map_err(map_store_err)?,
            None => db
                .update_task_cascade_with_side_effects(task_id, patch, actor)
                .map_err(map_store_err)?,
        };
        if outcome.root_changed {
            self.publish(
                company_id,
                Event::TaskUpdated {
                    task: outcome.task.clone(),
                },
            );
        }
        for subtask in &outcome.cascaded {
            self.publish(
                company_id,
                Event::TaskUpdated {
                    task: subtask.clone(),
                },
            );
        }
        Ok(outcome)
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
        self.add_comment_inner(company_id, actor, task_id, body, None)
    }

    pub fn add_comment_for_tool(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        body: &str,
        run_id: &RunId,
    ) -> Result<TaskComment> {
        self.add_comment_inner(company_id, actor, task_id, body, Some(run_id))
    }

    fn add_comment_inner(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        body: &str,
        tool_run: Option<&RunId>,
    ) -> Result<TaskComment> {
        let db = self.inner.store.company(company_id)?;
        if body.trim().is_empty() {
            return Err(EngineError::Invalid("a comment needs some text".into()));
        }
        let (comment, propagated) =
            db.add_comment_with_report_reply(task_id, actor, body, tool_run)?;
        self.publish(
            company_id,
            Event::CommentCreated {
                comment: comment.clone(),
            },
        );
        if let Some(prop) = propagated {
            self.publish(
                company_id,
                Event::CommentCreated {
                    comment: prop.copied_comment,
                },
            );
            self.publish(
                company_id,
                Event::TaskUpdated {
                    task: prop.source_task,
                },
            );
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
        // Held for the whole request: an update cannot start its hold between this check and the
        // wakeup below.
        let _not_held = self.run_gate()?;
        let db = self.inner.store.company(company_id)?;
        // An archived agent is a conflict, a deleted one is not found.
        let agent = db.get_working_agent(agent_id)?;
        if agent.status == AgentStatus::Paused {
            return Err(EngineError::Conflict(format!(
                "{} is paused; resume the agent before running it",
                agent.name
            )));
        }
        if let Some(words) = self.harness_block(agent.adapter)? {
            return Err(EngineError::Conflict(words));
        }
        if let Some(words) = self.openrouter_block(&agent)? {
            return Err(EngineError::Conflict(words));
        }
        let task = match task_id {
            Some(task_id) => {
                let t = db.get_task(task_id)?;
                if t.assignee_agent_id.as_ref() != Some(agent_id) {
                    return Err(EngineError::Invalid(format!(
                        "the task is not assigned to {}",
                        agent.name
                    )));
                }
                Some(t)
            }
            None => None,
        };
        let now = now_ms();
        if self.sandbox_required_for_task(&db, &agent, task.as_ref()) {
            let _ = self.apply_holds(company_id, &db, &agent, now);
            return Err(EngineError::Conflict(format!(
                "{} is a low-trust agent and this company requires a Docker or SSH sandbox. Assign the task to a sandboxed project or turn off the low-trust sandbox rule in Settings.",
                agent.name
            )));
        }
        // Never answers success for a run that cannot start.
        if self.fault_in(company_id, &db)?.is_some() {
            return Err(Self::spend_fault_error());
        }
        match self.budget_blocks_agent(&db, agent_id, now) {
            Ok(true) => {
                if let Err(error) = self.apply_holds(company_id, &db, &agent, now).or_else(|_| {
                    self.fail_closed_budget(company_id, &db, agent_id)
                        .map(|()| agent.clone())
                }) {
                    tracing::error!(%error, "could not mark the agent budget-blocked");
                }
                return Err(EngineError::BudgetExceeded("monthly budget reached".into()));
            }
            Ok(false) => {
                if let Err(error) = self.apply_holds(company_id, &db, &agent, now) {
                    tracing::error!(%error, "could not refresh holds; the run will not start");
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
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
