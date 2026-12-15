//! Cached model catalogs for harnesses and OpenRouter (`plan/30`, instance migration 0015).

use rusqlite::{OptionalExtension, Row, params};
use zerohead_core::harness::ModelSource;
use zerohead_core::{ModelOption, enum_str, parse_enum};

use crate::Result;
use crate::db::bad_value;
use crate::instance::Store;

/// One row of `model_catalogs` in `instance.sqlite`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CachedModelCatalog {
    pub catalog_key: String,
    pub source: ModelSource,
    pub account_note: Option<String>,
    pub cli_version: Option<String>,
    pub models: Vec<ModelOption>,
    pub fetched_at: i64,
    pub problem: Option<String>,
}

impl Store {
    /// Reads one cached model catalog (`"claude_code"`, `"codex"`, `"cursor"`, `"opencode"`,
    /// `"pi"`, or `"openrouter"`), or `None` if it has never been cached.
    pub fn model_catalog(&self, catalog_key: &str) -> Result<Option<CachedModelCatalog>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT catalog_key, source, account_note, cli_version, models_json, fetched_at, problem
                 FROM model_catalogs WHERE catalog_key = ?1",
                [catalog_key],
                catalog_from_row,
            )
            .optional()?)
    }

    /// Inserts or replaces a cached model catalog.
    pub fn upsert_model_catalog(&self, catalog: &CachedModelCatalog) -> Result<()> {
        let models_json = serde_json::to_string(&catalog.models)
            .map_err(|e| crate::StoreError::Invalid(e.to_string()))?;
        self.conn().execute(
            "INSERT INTO model_catalogs
                 (catalog_key, source, account_note, cli_version, models_json, fetched_at, problem)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT (catalog_key) DO UPDATE SET
                 source = excluded.source,
                 account_note = excluded.account_note,
                 cli_version = excluded.cli_version,
                 models_json = excluded.models_json,
                 fetched_at = excluded.fetched_at,
                 problem = excluded.problem",
            params![
                catalog.catalog_key,
                enum_str(&catalog.source),
                catalog.account_note,
                catalog.cli_version,
                models_json,
                catalog.fetched_at,
                catalog.problem,
            ],
        )?;
        Ok(())
    }

    /// Updates only `problem` on an existing row (used when a refresh fails and we want to keep
    /// the previously discovered models intact). Returns `true` if a row existed.
    pub fn set_model_catalog_problem(
        &self,
        catalog_key: &str,
        problem: Option<&str>,
    ) -> Result<bool> {
        let updated = self.conn().execute(
            "UPDATE model_catalogs SET problem = ?2 WHERE catalog_key = ?1",
            params![catalog_key, problem],
        )?;
        Ok(updated == 1)
    }

    /// Deletes a cached model catalog row.
    pub fn delete_model_catalog(&self, catalog_key: &str) -> Result<bool> {
        let deleted = self.conn().execute(
            "DELETE FROM model_catalogs WHERE catalog_key = ?1",
            [catalog_key],
        )?;
        Ok(deleted == 1)
    }
}

fn catalog_from_row(row: &Row<'_>) -> rusqlite::Result<CachedModelCatalog> {
    let source_str: String = row.get("source")?;
    let source: ModelSource =
        parse_enum(&source_str).ok_or_else(|| bad_value("source", &source_str))?;
    let models_json: String = row.get("models_json")?;
    let models: Vec<ModelOption> =
        serde_json::from_str(&models_json).map_err(|e| bad_value("models_json", &e.to_string()))?;
    Ok(CachedModelCatalog {
        catalog_key: row.get("catalog_key")?,
        source,
        account_note: row.get("account_note")?,
        cli_version: row.get("cli_version")?,
        models,
        fetched_at: row.get("fetched_at")?,
        problem: row.get("problem")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use zerohead_core::EffortLevel;

    #[test]
    fn model_catalog_round_trips_and_preserves_models_on_problem_update() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.model_catalog("claude_code").unwrap(), None);

        let row = CachedModelCatalog {
            catalog_key: "claude_code".into(),
            source: ModelSource::Discovered,
            account_note: Some("Claude Max".into()),
            cli_version: Some("2.1.345".into()),
            models: vec![ModelOption {
                id: "opus".into(),
                label: "Claude Opus 5.5".into(),
                resolved_id: Some("claude-opus-5-5".into()),
                description: Some("Best model".into()),
                context_window: Some(200_000),
                effort_levels: vec![EffortLevel::Low, EffortLevel::High],
                default_effort: Some(EffortLevel::High),
                effort_model_ids: BTreeMap::new(),
                is_default: true,
                secondary: false,
                subscription_note: None,
                source: ModelSource::Discovered,
            }],
            fetched_at: 1_700_000_000_000,
            problem: None,
        };
        store.upsert_model_catalog(&row).unwrap();
        assert_eq!(
            store.model_catalog("claude_code").unwrap(),
            Some(row.clone())
        );

        assert!(
            store
                .set_model_catalog_problem("claude_code", Some("timed out"))
                .unwrap()
        );
        let updated = store.model_catalog("claude_code").unwrap().unwrap();
        assert_eq!(updated.models, row.models);
        assert_eq!(updated.problem.as_deref(), Some("timed out"));

        assert!(store.delete_model_catalog("claude_code").unwrap());
        assert_eq!(store.model_catalog("claude_code").unwrap(), None);
    }
}
