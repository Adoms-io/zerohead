//! Task changes that can wake agents: creating, updating and commenting on tasks, and running an
//! agent by hand. Both the client protocol and the agent tools go through these, so the wake
//! rules live in one place.

use serde_json::json;
use zerohead_core::{
    Actor, AdapterKind, Agent, AgentId, AgentStatus, CompanyId, EffortLevel, Event, RunId,
    SlashInvocation, Task, TaskComment, TaskId, TaskKind, TaskStatus, WakeReason, enum_str, now_ms,
};
use zerohead_store::{CompanyDb, NewTask, OwnerUpload, TaskPatch, TaskUpdateOutcome};

use crate::{
    Engine, EngineError, Result, agent_config, fallback::overlay_task_overrides, openrouter,
};

impl Engine {
    /// Creates a task and wakes its assignee.
    pub fn create_task(&self, company_id: &CompanyId, new: NewTask) -> Result<Task> {
        self.create_task_with_uploads(company_id, new, &[])
    }

    pub fn create_task_for_tool(
        &self,
        company_id: &CompanyId,
        new: NewTask,
        run_id: &RunId,
    ) -> Result<Task> {
        self.create_task_inner(company_id, new, Some(run_id), &[])
    }

    pub fn create_task_with_uploads(
        &self,
        company_id: &CompanyId,
        new: NewTask,
        uploads: &[OwnerUpload],
    ) -> Result<Task> {
        self.create_task_inner(company_id, new, None, uploads)
    }

    fn create_task_inner(
        &self,
        company_id: &CompanyId,
        new: NewTask,
        tool_run: Option<&RunId>,
        uploads: &[OwnerUpload],
    ) -> Result<Task> {
        let db = self.inner.store.company(company_id)?;
        check_title(&new.title)?;
        if let Some(project_id) = &new.project_id {
            db.get_project(project_id)?;
        }
        let assignee = match &new.assignee_agent_id {
            Some(assignee) => Some(db.get_working_agent(assignee)?),
            None => None,
        };
        // A work task created without a project inherits the assignee's `default_project_id`
        // (API level 50); an explicit `null` or a chat never does.
        let new = NewTask {
            project_id: match (
                new.kind,
                &new.project_id,
                new.inherit_default_project,
                &assignee,
            ) {
                (kind, None, true, Some(agent)) if kind != TaskKind::Chat => {
                    agent.default_project_id.clone()
                }
                _ => new.project_id.clone(),
            },
            ..new
        };
        let (model_override, effort_override) = normalize_overrides(
            new.model_override.as_deref(),
            new.effort_override.as_deref(),
        )?;
        self.validate_overrides(
            new.kind,
            assignee.as_ref(),
            &model_override,
            &effort_override,
        )?;
        if let Some(parent) = &new.parent_task_id {
            db.get_task(parent)?;
        }
        for blocker in &new.blocked_by {
            db.get_task(blocker)?;
        }
        let new = NewTask {
            model_override: model_override.clone(),
            effort_override: effort_override.clone(),
            model_override_set_by: (model_override.is_some() || effort_override.is_some())
                .then(|| new.created_by.clone()),
            ..new
        };
        let (task, attachments) = match tool_run {
            Some(run_id) => db
                .create_task_with_tool_activity(new, run_id)
                .map(|task| (task, Vec::new())),
            None => db.create_task_with_uploads(new, uploads),
        }
        .map_err(|err| match err {
            zerohead_store::StoreError::Invalid(msg) => EngineError::Invalid(msg),
            other => EngineError::Store(other),
        })?;
        self.publish(company_id, Event::TaskCreated { task: task.clone() });
        for attachment in attachments {
            self.publish(
                company_id,
                Event::AttachmentCreated {
                    attachment: Box::new(attachment),
                },
            );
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

        // Validate new override values and changes of assignee. Existing overrides may
        // outlive their credentials and must still be clearable while editing the task.
        let mut patch = patch;
        let current = db.get_task(task_id)?;
        if let Some(model_patch) = patch.model_override.take() {
            patch.model_override = Some(normalize_override_value(model_patch.as_deref(), "model")?);
        }
        if let Some(effort_patch) = patch.effort_override.take() {
            patch.effort_override =
                Some(normalize_override_value(effort_patch.as_deref(), "effort")?);
        }
        let next_agent_id = if matches!(patch.assignee_team_id, Some(Some(_))) {
            &None
        } else {
            patch
                .assignee_agent_id
                .as_ref()
                .unwrap_or(&current.assignee_agent_id)
        };
        let next_model = patch
            .model_override
            .as_ref()
            .unwrap_or(&current.model_override);
        let next_effort = patch
            .effort_override
            .as_ref()
            .unwrap_or(&current.effort_override);
        let sets_model = next_model.is_some() && next_model != &current.model_override;
        let sets_effort = next_effort.is_some() && next_effort != &current.effort_override;
        if (sets_model || sets_effort || next_agent_id != &current.assignee_agent_id)
            && (next_model.is_some() || next_effort.is_some())
        {
            let assignee = next_agent_id
                .as_ref()
                .map(|id| db.get_working_agent(id))
                .transpose()?;
            self.validate_overrides(current.kind, assignee.as_ref(), next_model, next_effort)?;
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
        self.add_comment_with_uploads(company_id, actor, task_id, body, &[])
    }

    pub fn add_comment_for_tool(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        body: &str,
        run_id: &RunId,
    ) -> Result<TaskComment> {
        self.add_comment_inner(company_id, actor, task_id, body, Some(run_id), &[], None)
    }

    pub fn add_comment_with_uploads(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        body: &str,
        uploads: &[OwnerUpload],
    ) -> Result<TaskComment> {
        self.add_comment_inner(company_id, actor, task_id, body, None, uploads, None)
    }

    pub fn add_comment_with_uploads_and_invocation(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        body: &str,
        uploads: &[OwnerUpload],
        invocation: Option<&SlashInvocation>,
    ) -> Result<TaskComment> {
        self.add_comment_inner(company_id, actor, task_id, body, None, uploads, invocation)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_comment_inner(
        &self,
        company_id: &CompanyId,
        actor: &Actor,
        task_id: &TaskId,
        body: &str,
        tool_run: Option<&RunId>,
        uploads: &[OwnerUpload],
        invocation: Option<&SlashInvocation>,
    ) -> Result<TaskComment> {
        let db = self.inner.store.company(company_id)?;
        if body.trim().is_empty() {
            return Err(EngineError::Invalid("a comment needs some text".into()));
        }
        let (comment, propagated, attachments) = match tool_run {
            Some(run_id) => {
                let (comment, propagated) =
                    db.add_comment_with_report_reply(task_id, actor, body, Some(run_id))?;
                (comment, propagated, Vec::new())
            }
            None => db.add_comment_with_uploads_and_invocation(
                task_id, actor, body, uploads, invocation,
            )?,
        };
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
        for attachment in attachments {
            self.publish(
                company_id,
                Event::AttachmentCreated {
                    attachment: Box::new(attachment),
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
        let (config, _) = overlay_task_overrides(&agent, task.as_ref());
        if let Some(words) = self.openrouter_block_for_config(agent.adapter, &config)? {
            return Err(EngineError::Conflict(words));
        }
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
    /// Checks a task's model and effort overrides against the agent the task would run on.
    ///
    /// Chat threads carry none. A value must be one line with no control or invisible characters,
    /// at most 256 characters, and a valid effort level when set. An HTTP or Process agent refuses
    /// overrides; otherwise the value goes through the adapter's own settings check, OpenRouter
    /// slug validation, and install OpenRouter key check. An unassigned or team task is checked
    /// for hygiene and effort only; the adapter check runs again when assigned to an agent.
    fn validate_overrides(
        &self,
        kind: TaskKind,
        agent: Option<&Agent>,
        model: &Option<String>,
        effort: &Option<String>,
    ) -> Result<()> {
        if kind == TaskKind::Chat && (model.is_some() || effort.is_some()) {
            return Err(EngineError::Invalid(
                "a chat thread runs on its agent's model and effort".into(),
            ));
        }
        if let Some(model) = model {
            if model.chars().count() > 256 {
                return Err(EngineError::Invalid(
                    "the model override is at most 256 characters".into(),
                ));
            }
            check_override_text(model, "model")?;
        }
        if let Some(effort) = effort {
            check_override_text(effort, "effort")?;
            if EffortLevel::from_name(effort).is_none() {
                return Err(EngineError::Invalid(format!(
                    "unknown effort `{effort}`; the levels are {}",
                    EffortLevel::ALL
                        .iter()
                        .map(enum_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
        }
        let Some(agent) = agent else { return Ok(()) };
        if model.is_none() && effort.is_none() {
            return Ok(());
        }
        match agent.adapter {
            AdapterKind::Http | AdapterKind::Process => Err(EngineError::Invalid(format!(
                "{} runs on {} and has no model or effort to override",
                agent.name,
                enum_str(&agent.adapter)
            ))),
            _ => {
                let mut config = agent
                    .adapter_config
                    .as_object()
                    .cloned()
                    .unwrap_or_default();
                if let Some(model) = model {
                    config.insert("model".to_owned(), json!(model));
                }
                if let Some(effort) = effort {
                    config.insert("effort".to_owned(), json!(effort));
                    config.remove("thinking");
                }
                let config = json!(config);
                agent_config::check_strings(&config).map_err(EngineError::Invalid)?;
                agent_config::prepare(agent.adapter, Some(&agent.adapter_config), &config)
                    .map_err(EngineError::Invalid)?;
                if openrouter::uses_openrouter(agent.adapter, &config)
                    && let Some(problem) = openrouter::slug_problem(
                        openrouter::model_slug(agent.adapter, &config).unwrap_or(""),
                    )
                {
                    return Err(EngineError::Invalid(format!(
                        "the model override is not an OpenRouter model: {problem}"
                    )));
                }
                if let Some(words) = self.openrouter_block_for_config(agent.adapter, &config)? {
                    return Err(EngineError::Conflict(words));
                }
                Ok(())
            }
        }
    }
}

fn normalize_override_value(raw: Option<&str>, field: &str) -> Result<Option<String>> {
    match raw {
        None => Ok(None),
        Some(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return Err(EngineError::Invalid(format!(
                    "the {field} override cannot be empty; pass null to clear it"
                )));
            }
            Ok(Some(trimmed.to_owned()))
        }
    }
}

fn normalize_overrides(
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<(Option<String>, Option<String>)> {
    Ok((
        normalize_override_value(model, "model")?,
        normalize_override_value(effort, "effort")?,
    ))
}

fn check_override_text(text: &str, field: &str) -> Result<()> {
    if text.chars().any(crate::hiring::hidden) {
        return Err(EngineError::Invalid(format!(
            "the {field} override must be one line with no control characters"
        )));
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
