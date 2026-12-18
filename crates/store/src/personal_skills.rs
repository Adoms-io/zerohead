//! Install-owned linked folders and usage for personal skills.

use rusqlite::{OptionalExtension, Row, params};
use std::collections::HashMap;
use zerohead_core::{
    SkillSource, SkillSourceId, SkillStats, SkillUseId, StandaloneChatId, StandaloneChatMessageId,
    now_ms,
};

use crate::{Result, Store, StoreError, db::get_id};

fn source(row: &Row<'_>) -> rusqlite::Result<SkillSource> {
    Ok(SkillSource {
        id: get_id(row, "id")?,
        slug: row.get("slug")?,
        name: row.get("name")?,
        path: row.get("path")?,
        project_id: None,
        team_id: None,
        skill_count: 0,
        last_synced_at: row.get("last_synced_at")?,
        last_error: row.get("last_error")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

impl Store {
    pub fn list_personal_skill_sources(&self) -> Result<Vec<SkillSource>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT * FROM personal_skill_sources ORDER BY slug")?;
        Ok(stmt
            .query_map([], source)?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_personal_skill_source(&self, id: &SkillSourceId) -> Result<SkillSource> {
        self.conn()
            .query_row(
                "SELECT * FROM personal_skill_sources WHERE id = ?1",
                [id.as_str()],
                source,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("personal skill source".into()))
    }

    pub fn personal_skill_source_by_slug(&self, slug: &str) -> Result<Option<SkillSource>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT * FROM personal_skill_sources WHERE slug = ?1",
                [slug],
                source,
            )
            .optional()?)
    }

    pub fn add_personal_skill_source(
        &self,
        slug: &str,
        name: &str,
        path: &str,
    ) -> Result<SkillSource> {
        self.writable()?;
        let id = SkillSourceId::new();
        self.conn()
            .query_row(
                "INSERT INTO personal_skill_sources(id, slug, name, path, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5) ON CONFLICT(slug) DO NOTHING RETURNING *",
                params![id.as_str(), slug, name, path, now_ms()],
                source,
            )
            .optional()?
            .ok_or_else(|| {
                StoreError::Conflict(format!("Skill source slug '{slug}' is already in use."))
            })
    }

    pub fn mark_personal_skill_source_synced(
        &self,
        id: &SkillSourceId,
        error: Option<&str>,
    ) -> Result<SkillSource> {
        self.writable()?;
        self.conn().query_row(
            "UPDATE personal_skill_sources SET last_synced_at = ?2, last_error = ?3, updated_at = ?2
             WHERE id = ?1 RETURNING *", params![id.as_str(), now_ms(), error], source
        ).optional()?.ok_or_else(|| StoreError::NotFound("personal skill source".into()))
    }

    pub fn remove_personal_skill_source(&self, id: &SkillSourceId) -> Result<()> {
        self.writable()?;
        if self.conn().execute(
            "DELETE FROM personal_skill_sources WHERE id = ?1",
            [id.as_str()],
        )? == 0
        {
            return Err(StoreError::NotFound("personal skill source".into()));
        }
        Ok(())
    }

    pub fn record_personal_skill_use(
        &self,
        path: &str,
        chat_id: Option<&StandaloneChatId>,
        message_id: Option<&StandaloneChatMessageId>,
    ) -> Result<()> {
        self.writable()?;
        self.conn().execute(
            "INSERT INTO personal_skill_uses(id, skill_path, chat_id, message_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                SkillUseId::new().as_str(),
                path,
                chat_id.map(StandaloneChatId::as_str),
                message_id.map(StandaloneChatMessageId::as_str),
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn personal_skill_stats_map(&self) -> Result<HashMap<String, SkillStats>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT skill_path, COUNT(*), MAX(created_at) FROM personal_skill_uses GROUP BY skill_path")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                SkillStats {
                    uses: r.get(1)?,
                    last_used_at: r.get(2)?,
                    ..Default::default()
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_folders_and_usage_are_install_owned() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let folder = store
            .add_personal_skill_source("notes", "Notes", "folder")
            .unwrap();
        assert!(matches!(
            store.add_personal_skill_source("notes", "Other", "other"),
            Err(StoreError::Conflict(_))
        ));
        assert_eq!(
            store.list_personal_skill_sources().unwrap(),
            std::slice::from_ref(&folder)
        );
        assert_eq!(
            store.personal_skill_source_by_slug("notes").unwrap(),
            Some(folder.clone())
        );
        let synced = store
            .mark_personal_skill_source_synced(&folder.id, Some("Missing"))
            .unwrap();
        assert!(synced.last_synced_at.is_some());
        assert_eq!(synced.last_error.as_deref(), Some("Missing"));
        store
            .mark_personal_skill_source_synced(&folder.id, None)
            .unwrap();
        assert!(
            store
                .get_personal_skill_source(&folder.id)
                .unwrap()
                .last_error
                .is_none()
        );
        store.remove_personal_skill_source(&folder.id).unwrap();
        assert!(store.list_personal_skill_sources().unwrap().is_empty());
        let path = "skills/notes.md";
        store.record_personal_skill_use(path, None, None).unwrap();
        let start = now_ms();
        store
            .record_personal_skill_use(
                path,
                Some(&StandaloneChatId::new()),
                Some(&StandaloneChatMessageId::new()),
            )
            .unwrap();
        store
            .record_personal_skill_use("skills/check.md", None, None)
            .unwrap();
        let stats = store.personal_skill_stats_map().unwrap();
        assert_eq!(stats[path].uses, 2);
        assert!(stats[path].last_used_at.unwrap() >= start);
        assert_eq!(stats["skills/check.md"].uses, 1);
    }
}
