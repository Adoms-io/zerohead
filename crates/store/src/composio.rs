//! Install-level Composio configuration in `instance.sqlite` (`plan/11`).
//!
//! Stores only the sealed form of the owner's project API key; this crate never opens or prints it.

use rusqlite::{OptionalExtension, params};
use zerohead_core::{ComposioKeyState, ComposioStatus, now_ms};

use crate::{Result, Store};

/// Stored Composio configuration for this install. Never sent to a client directly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoredComposioConfig {
    pub api_key_sealed: Option<String>,
    pub verified_at: Option<i64>,
    pub error: Option<String>,
}

impl StoredComposioConfig {
    /// What clients are allowed to see: `{"set": true}` or `{"set": false}`, never the key.
    pub fn to_status(&self) -> ComposioStatus {
        ComposioStatus {
            key: ComposioKeyState {
                set: self.api_key_sealed.is_some(),
            },
            verified_at: self.verified_at,
            error: self.error.clone(),
        }
    }
}

impl Store {
    pub fn get_composio_config(&self) -> Result<StoredComposioConfig> {
        let row = self
            .conn()
            .query_row(
                "SELECT api_key_sealed, key_verified_at, key_error
                 FROM composio_config WHERE id = 1",
                [],
                |row| {
                    Ok(StoredComposioConfig {
                        api_key_sealed: row.get(0)?,
                        verified_at: row.get(1)?,
                        error: row.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(row.unwrap_or_default())
    }

    /// Saves a newly verified sealed Composio API key.
    pub fn set_composio_key(&self, sealed: String, verified_at: i64) -> Result<ComposioStatus> {
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO composio_config (id, api_key_sealed, key_verified_at, key_error, updated_at)
             VALUES (1, ?1, ?2, NULL, ?3)
             ON CONFLICT (id) DO UPDATE SET
                 api_key_sealed = excluded.api_key_sealed,
                 key_verified_at = excluded.key_verified_at,
                 key_error = NULL,
                 updated_at = excluded.updated_at",
            params![sealed, verified_at, now],
        )?;
        Ok(self.get_composio_config()?.to_status())
    }

    /// Updates the verification timestamp / error without changing the stored key.
    pub fn set_composio_key_check(
        &self,
        verified_at: Option<i64>,
        error: Option<String>,
    ) -> Result<ComposioStatus> {
        let now = now_ms();
        self.conn().execute(
            "UPDATE composio_config
             SET key_verified_at = COALESCE(?1, key_verified_at),
                 key_error = ?2,
                 updated_at = ?3
             WHERE id = 1",
            params![verified_at, error, now],
        )?;
        Ok(self.get_composio_config()?.to_status())
    }

    /// Removes the stored Composio API key and its check state.
    pub fn clear_composio_key(&self) -> Result<ComposioStatus> {
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO composio_config (id, api_key_sealed, key_verified_at, key_error, updated_at)
             VALUES (1, NULL, NULL, NULL, ?1)
             ON CONFLICT (id) DO UPDATE SET
                 api_key_sealed = NULL,
                 key_verified_at = NULL,
                 key_error = NULL,
                 updated_at = excluded.updated_at",
            params![now],
        )?;
        Ok(self.get_composio_config()?.to_status())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composio_key_stores_updates_check_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();

        let empty = store.get_composio_config().unwrap();
        assert!(!empty.to_status().key.set);

        let status = store.set_composio_key("v1.sealed".into(), 1000).unwrap();
        assert!(status.key.set);
        assert_eq!(status.verified_at, Some(1000));
        assert_eq!(status.error, None);

        let failed = store
            .set_composio_key_check(None, Some("refused".into()))
            .unwrap();
        assert!(failed.key.set);
        assert_eq!(failed.verified_at, Some(1000));
        assert_eq!(failed.error.as_deref(), Some("refused"));

        let cleared = store.clear_composio_key().unwrap();
        assert!(!cleared.key.set);
        assert_eq!(cleared.verified_at, None);
        assert_eq!(cleared.error, None);
    }
}
