//! Company skills store: `skill_uses`, `run_feedback`, `skill_sources`, and skill-proposal
//! Inbox helpers (`plan/33`, company migration `0028`).

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Row, TransactionBehavior, params};
use serde_json::json;
use zerohead_core::{
    Actor, AgentId, InboxItem, InboxItemId, InboxItemKind, InboxItemSource, ProjectId, RunFeedback,
    RunFeedbackId, RunFeedbackRating, RunId, SkillSource, SkillSourceId, SkillStats, SkillUse,
    SkillUseId, TaskId, TeamId, enum_str, now_ms,
};

use super::CompanyDb;
use super::inbox::{close_by_cause, upsert_skill_proposal_item};
use super::tasks::insert_activity;
use crate::db::{get_enum, get_id, get_opt_id};
use crate::{Result, StoreError};

/// Maximum open skill-proposal Inbox items per agent so a low-trust agent cannot flood the Inbox.
pub const MAX_OPEN_SKILL_PROPOSALS_PER_AGENT: i64 = 3;

/// Maximum length of a run feedback note.
pub const MAX_FEEDBACK_NOTE_CHARS: usize = 2_000;

/// Input for `CompanyDb::upsert_run_feedback`.
#[derive(Debug, Clone)]
pub struct NewRunFeedback {
    pub run_id: RunId,
    pub rating: RunFeedbackRating,
    pub note: String,
    pub skill_path: Option<String>,
    pub inbox_item_id: Option<InboxItemId>,
}

/// Input for `CompanyDb::add_skill_source`.
#[derive(Debug, Clone)]
pub struct NewSkillSource {
    pub slug: String,
    pub name: String,
    pub path: String,
    pub project_id: Option<ProjectId>,
    pub team_id: Option<TeamId>,
}

fn skill_use_from_row(row: &Row<'_>) -> rusqlite::Result<SkillUse> {
    Ok(SkillUse {
        id: get_id(row, "id")?,
        skill_path: row.get("skill_path")?,
        run_id: get_id(row, "run_id")?,
        task_id: get_opt_id(row, "task_id")?,
        agent_id: get_id(row, "agent_id")?,
        created_at: row.get("created_at")?,
    })
}

fn run_feedback_from_row(row: &Row<'_>) -> rusqlite::Result<RunFeedback> {
    Ok(RunFeedback {
        id: get_id(row, "id")?,
        run_id: get_id(row, "run_id")?,
        task_id: get_opt_id(row, "task_id")?,
        inbox_item_id: get_opt_id(row, "inbox_item_id")?,
        rating: get_enum(row, "rating")?,
        note: row.get("note")?,
        skill_path: row.get("skill_path")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn skill_source_from_row(row: &Row<'_>) -> rusqlite::Result<SkillSource> {
    Ok(SkillSource {
        id: get_id(row, "id")?,
        slug: row.get("slug")?,
        name: row.get("name")?,
        path: row.get("path")?,
        project_id: get_opt_id(row, "project_id")?,
        team_id: get_opt_id(row, "team_id")?,
        skill_count: 0,
        last_synced_at: row.get("last_synced_at")?,
        last_error: row.get("last_error")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

impl CompanyDb {
    /// Records that `agent_id` read `skill_path` during `run_id`. Deduplicated per
    /// `(run_id, skill_path)`.
    pub fn record_skill_use(
        &self,
        skill_path: &str,
        run_id: &RunId,
        task_id: Option<&TaskId>,
        agent_id: &AgentId,
    ) -> Result<()> {
        let id = SkillUseId::new();
        let now = now_ms();
        self.conn().execute(
            "INSERT OR IGNORE INTO skill_uses (id, skill_path, run_id, task_id, agent_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                id.as_str(),
                skill_path,
                run_id.as_str(),
                task_id.map(TaskId::as_str),
                agent_id.as_str(),
                now,
            ],
        )?;
        Ok(())
    }

    /// Skills read during one run.
    pub fn list_skill_uses_for_run(&self, run_id: &RunId) -> Result<Vec<SkillUse>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT * FROM skill_uses WHERE run_id = ?1 ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([run_id.as_str()], skill_use_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Recent uses of one skill path, newest first.
    pub fn list_skill_uses_for_path(
        &self,
        skill_path: &str,
        limit: usize,
    ) -> Result<Vec<SkillUse>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT * FROM skill_uses WHERE skill_path = ?1
             ORDER BY created_at DESC, id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![skill_path, limit as i64], skill_use_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Saves or updates the owner's thumbs-up / thumbs-down feedback for a run.
    /// Never wakes or starts any run.
    pub fn upsert_run_feedback(&self, input: NewRunFeedback) -> Result<RunFeedback> {
        let note = input.note.trim();
        if note.chars().count() > MAX_FEEDBACK_NOTE_CHARS {
            return Err(StoreError::Invalid(format!(
                "Feedback note is at most {MAX_FEEDBACK_NOTE_CHARS} characters."
            )));
        }
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let task_id: Option<String> = tx
            .query_row(
                "SELECT task_id FROM runs WHERE id = ?1",
                [input.run_id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("run {}", input.run_id)))?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM run_feedback WHERE run_id = ?1",
                [input.run_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let rating_str = enum_str(&input.rating);
        let id = match existing {
            Some(existing_id) => {
                tx.execute(
                    "UPDATE run_feedback
                     SET rating = ?2,
                         note = ?3,
                         skill_path = COALESCE(?4, skill_path),
                         inbox_item_id = COALESCE(?5, inbox_item_id),
                         updated_at = ?6
                     WHERE id = ?1",
                    params![
                        existing_id,
                        rating_str,
                        note,
                        input.skill_path.as_deref(),
                        input.inbox_item_id.as_ref().map(InboxItemId::as_str),
                        now,
                    ],
                )?;
                existing_id
            }
            None => {
                let new_id = RunFeedbackId::new().to_string();
                tx.execute(
                    "INSERT INTO run_feedback (
                         id, run_id, task_id, inbox_item_id, rating, note, skill_path,
                         created_at, updated_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
                    params![
                        new_id,
                        input.run_id.as_str(),
                        task_id.as_deref(),
                        input.inbox_item_id.as_ref().map(InboxItemId::as_str),
                        rating_str,
                        note,
                        input.skill_path.as_deref(),
                        now,
                    ],
                )?;
                new_id
            }
        };
        insert_activity(
            &tx,
            &Actor::User,
            "run.feedback",
            "run",
            input.run_id.as_str(),
            json!({
                "rating": rating_str,
                "skill_path": input.skill_path,
            }),
            now,
        )?;
        let feedback = tx.query_row(
            "SELECT * FROM run_feedback WHERE id = ?1",
            [id.as_str()],
            run_feedback_from_row,
        )?;
        tx.commit()?;
        Ok(feedback)
    }

    /// Existing owner feedback for one run, if any.
    pub fn get_run_feedback(&self, run_id: &RunId) -> Result<Option<RunFeedback>> {
        let conn = self.conn();
        Ok(conn
            .query_row(
                "SELECT * FROM run_feedback WHERE run_id = ?1",
                [run_id.as_str()],
                run_feedback_from_row,
            )
            .optional()?)
    }

    /// Recent feedback linked to a skill path (either explicitly via `run_feedback.skill_path`
    /// or on a run that read the skill in `skill_uses`), newest first.
    pub fn list_feedback_for_skill(
        &self,
        skill_path: &str,
        limit: usize,
    ) -> Result<Vec<RunFeedback>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT rf.* FROM run_feedback rf
             LEFT JOIN skill_uses su ON su.run_id = rf.run_id
             WHERE rf.skill_path = ?1 OR su.skill_path = ?1
             ORDER BY rf.updated_at DESC, rf.id DESC LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![skill_path, limit as i64], run_feedback_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Aggregated local stats for every skill path that has recorded uses or feedback.
    pub fn skill_stats_map(&self) -> Result<HashMap<String, SkillStats>> {
        let conn = self.conn();
        let mut out: HashMap<String, SkillStats> = HashMap::new();

        {
            let mut stmt = conn.prepare(
                "SELECT su.skill_path,
                        COUNT(*) AS uses,
                        COUNT(DISTINCT su.run_id) AS runs_used,
                        SUM(CASE WHEN r.status = 'succeeded' THEN 1 ELSE 0 END) AS runs_succeeded,
                        MAX(su.created_at) AS last_used_at
                 FROM skill_uses su
                 LEFT JOIN runs r ON r.id = su.run_id
                 GROUP BY su.skill_path",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)? as u32,
                    row.get::<_, i64>(2)? as u32,
                    row.get::<_, i64>(3)? as u32,
                    row.get::<_, Option<i64>>(4)?,
                ))
            })?;
            for row in rows {
                let (path, uses, runs_used, runs_succeeded, last_used_at) = row?;
                out.insert(
                    path,
                    SkillStats {
                        uses,
                        runs_used,
                        runs_succeeded,
                        thumbs_up: 0,
                        thumbs_down: 0,
                        last_used_at,
                    },
                );
            }
        }

        // Count thumbs up/down per skill (attributed via explicit skill_path or skill_uses).
        {
            let mut stmt = conn.prepare(
                "SELECT path, rating, COUNT(*) FROM (
                     SELECT DISTINCT rf.run_id,
                            COALESCE(su.skill_path, rf.skill_path) AS path,
                            rf.rating
                     FROM run_feedback rf
                     LEFT JOIN skill_uses su ON su.run_id = rf.run_id
                     WHERE COALESCE(su.skill_path, rf.skill_path) IS NOT NULL
                 )
                 GROUP BY path, rating",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? as u32,
                ))
            })?;
            for row in rows {
                let (path, rating, count) = row?;
                let entry = out.entry(path).or_default();
                match rating.as_str() {
                    "up" => entry.thumbs_up += count,
                    "down" => entry.thumbs_down += count,
                    _ => {}
                }
            }
        }

        Ok(out)
    }

    // Skill sources (`skill_sources`)

    pub fn list_skill_sources(&self) -> Result<Vec<SkillSource>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT * FROM skill_sources ORDER BY name ASC, id ASC")?;
        let rows = stmt.query_map([], skill_source_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_skill_source(&self, id: &SkillSourceId) -> Result<SkillSource> {
        self.conn()
            .query_row(
                "SELECT * FROM skill_sources WHERE id = ?1",
                [id.as_str()],
                skill_source_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("skill source {id}")))
    }

    pub fn get_skill_source_by_slug(&self, slug: &str) -> Result<Option<SkillSource>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT * FROM skill_sources WHERE slug = ?1",
                [slug],
                skill_source_from_row,
            )
            .optional()?)
    }

    pub fn add_skill_source(&self, new: NewSkillSource) -> Result<SkillSource> {
        let id = SkillSourceId::new();
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        tx.execute(
            "INSERT INTO skill_sources (
                 id, slug, name, path, project_id, team_id,
                 last_synced_at, last_error, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, NULL, NULL, ?7, ?7)",
            params![
                id.as_str(),
                new.slug,
                new.name,
                new.path,
                new.project_id.as_ref().map(ProjectId::as_str),
                new.team_id.as_ref().map(TeamId::as_str),
                now,
            ],
        )
        .map_err(|err| {
            if let rusqlite::Error::SqliteFailure(code, _) = &err
                && code.code == rusqlite::ErrorCode::ConstraintViolation
            {
                StoreError::Conflict(format!(
                    "A skill source named `{}` already exists.",
                    new.slug
                ))
            } else {
                StoreError::from(err)
            }
        })?;
        insert_activity(
            &tx,
            &Actor::User,
            "skill_source.added",
            "skill_source",
            id.as_str(),
            json!({ "name": new.name, "slug": new.slug, "path": new.path }),
            now,
        )?;
        let source = tx.query_row(
            "SELECT * FROM skill_sources WHERE id = ?1",
            [id.as_str()],
            skill_source_from_row,
        )?;
        tx.commit()?;
        Ok(source)
    }

    pub fn remove_skill_source(&self, id: &SkillSourceId) -> Result<()> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let changed = tx.execute("DELETE FROM skill_sources WHERE id = ?1", [id.as_str()])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("skill source {id}")));
        }
        insert_activity(
            &tx,
            &Actor::User,
            "skill_source.removed",
            "skill_source",
            id.as_str(),
            json!({}),
            now,
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn mark_skill_source_synced(
        &self,
        id: &SkillSourceId,
        last_error: Option<&str>,
    ) -> Result<SkillSource> {
        let now = now_ms();
        self.conn().execute(
            "UPDATE skill_sources
             SET last_synced_at = ?2, last_error = ?3, updated_at = ?2
             WHERE id = ?1",
            params![id.as_str(), now, last_error],
        )?;
        self.get_skill_source(id)
    }

    /// Creates a `needs_you` Inbox item for a pending skill proposal, capped at
    /// [`MAX_OPEN_SKILL_PROPOSALS_PER_AGENT`] open skill proposals per agent.
    /// Returns `Ok(None)` if the agent is already at the cap.
    pub fn open_skill_proposal_inbox_item(
        &self,
        proposal_id: &str,
        agent_id: &AgentId,
        run_id: Option<&RunId>,
        task_id: Option<&TaskId>,
        title: &str,
        body: &str,
    ) -> Result<Option<InboxItem>> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let open_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM inbox_items
             WHERE agent_id = ?1 AND source = ?2 AND done_at IS NULL",
            params![agent_id.as_str(), enum_str(&InboxItemSource::SkillProposal)],
            |row| row.get(0),
        )?;
        if open_count >= MAX_OPEN_SKILL_PROPOSALS_PER_AGENT {
            return Ok(None);
        }
        let cause_key = format!("skill_proposal:{proposal_id}");
        let item = upsert_skill_proposal_item(
            &tx,
            &cause_key,
            proposal_id,
            InboxItemKind::SkillProposal,
            InboxItemSource::SkillProposal,
            title,
            body,
            agent_id,
            task_id,
            run_id,
            now,
        )?;
        tx.commit()?;
        Ok(Some(item))
    }

    /// Closes the Inbox item linked to `proposal_id` when the proposal is approved or rejected.
    pub fn close_skill_proposal_inbox_item(&self, proposal_id: &str) -> Result<Option<InboxItem>> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(StoreError::from)?;
        let cause_key = format!("skill_proposal:{proposal_id}");
        let closed = close_by_cause(&tx, &cause_key, now)?;
        tx.commit()?;
        Ok(closed)
    }
}
