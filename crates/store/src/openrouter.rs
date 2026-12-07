//! The install's OpenRouter key in `instance.sqlite` (`plan/15`). Only its sealed form is
//! stored; this crate never opens or prints it.

use rusqlite::{OptionalExtension, params};
use zerohead_core::{OpenRouterKeyState, OpenRouterStatus, now_ms};

use crate::{Result, Store};

/// The stored row. Never sent to a client: [`StoredOpenRouterConfig::to_status`] is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredOpenRouterConfig {
    pub api_key_sealed: Option<String>,
    pub verified_at: Option<i64>,
    pub error: Option<String>,
}

impl StoredOpenRouterConfig {
    pub fn to_status(&self) -> OpenRouterStatus {
        OpenRouterStatus {
            key: OpenRouterKeyState {
                set: self.api_key_sealed.is_some(),
            },
            verified_at: self.verified_at,
            error: self.error.clone(),
        }
    }
}

impl Store {
    pub fn get_openrouter_config(&self) -> Result<StoredOpenRouterConfig> {
        let row = self
            .conn()
            .query_row(
                "SELECT api_key_sealed, key_verified_at, key_error
                 FROM openrouter_config WHERE id = 1",
                [],
                |row| {
                    Ok(StoredOpenRouterConfig {
                        api_key_sealed: row.get(0)?,
                        verified_at: row.get(1)?,
                        error: row.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    /// Saves a key OpenRouter just accepted.
    pub fn set_openrouter_key(&self, sealed: &str, verified_at: i64) -> Result<OpenRouterStatus> {
        self.conn().execute(
            "INSERT INTO openrouter_config (id, api_key_sealed, key_verified_at, key_error, updated_at)
             VALUES (1, ?1, ?2, NULL, ?3)
             ON CONFLICT (id) DO UPDATE SET
                 api_key_sealed = excluded.api_key_sealed,
                 key_verified_at = excluded.key_verified_at,
                 key_error = NULL,
                 updated_at = excluded.updated_at",
            params![sealed, verified_at, now_ms()],
        )?;
        Ok(self.get_openrouter_config()?.to_status())
    }

    /// Records a check of the stored key without changing it.
    pub fn set_openrouter_key_check(
        &self,
        verified_at: Option<i64>,
        error: Option<&str>,
    ) -> Result<OpenRouterStatus> {
        self.conn().execute(
            "UPDATE openrouter_config
             SET key_verified_at = COALESCE(?1, key_verified_at), key_error = ?2, updated_at = ?3
             WHERE id = 1",
            params![verified_at, error, now_ms()],
        )?;
        Ok(self.get_openrouter_config()?.to_status())
    }

    pub fn clear_openrouter_key(&self) -> Result<OpenRouterStatus> {
        self.conn()
            .execute("DELETE FROM openrouter_config WHERE id = 1", [])?;
        Ok(self.get_openrouter_config()?.to_status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_stored_checked_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert!(!store.get_openrouter_config().unwrap().to_status().key.set);

        let status = store.set_openrouter_key("v1.sealed", 1000).unwrap();
        assert!(status.key.set);
        assert_eq!(status.verified_at, Some(1000));

        let failed = store
            .set_openrouter_key_check(None, Some("refused"))
            .unwrap();
        assert_eq!(failed.verified_at, Some(1000));
        assert_eq!(failed.error.as_deref(), Some("refused"));
        assert_eq!(
            store
                .get_openrouter_config()
                .unwrap()
                .api_key_sealed
                .as_deref(),
            Some("v1.sealed")
        );

        let cleared = store.clear_openrouter_key().unwrap();
        assert_eq!(cleared, OpenRouterStatus::default());
    }
}
