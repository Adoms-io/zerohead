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
    /// Trigger events are set to reach this computer (`plan/11` §6).
    pub triggers_on: bool,
    pub triggers_since: Option<i64>,
    /// Composio's id of the project's webhook subscription zerohead set.
    pub webhook_subscription_id: Option<String>,
    /// The subscription's signing secret, sealed. Never sent to a client.
    pub webhook_secret_sealed: Option<String>,
    /// `cli` or `key`: which path link, listings and tool calls use. Null keeps a stored key.
    pub calls_via: Option<String>,
    /// The email `composio whoami` named. Not a key.
    pub cli_email: Option<String>,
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
            triggers: zerohead_core::TriggersStatus {
                on: self.triggers_on,
                // The server fills this in from its Connect link.
                linked: false,
                since: self.triggers_since,
            },
        }
    }
}

impl Store {
    pub fn get_composio_config(&self) -> Result<StoredComposioConfig> {
        let row = self
            .conn()
            .query_row(
                "SELECT api_key_sealed, key_verified_at, key_error, triggers_on, triggers_since,
                        webhook_subscription_id, webhook_secret_sealed, calls_via, cli_email
                 FROM composio_config WHERE id = 1",
                [],
                |row| {
                    Ok(StoredComposioConfig {
                        api_key_sealed: row.get(0)?,
                        verified_at: row.get(1)?,
                        error: row.get(2)?,
                        triggers_on: row.get(3)?,
                        triggers_since: row.get(4)?,
                        webhook_subscription_id: row.get(5)?,
                        webhook_secret_sealed: row.get(6)?,
                        calls_via: row.get(7)?,
                        cli_email: row.get(8)?,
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
            "INSERT INTO composio_config (
                 id, api_key_sealed, key_verified_at, key_error, calls_via, updated_at
             )
             VALUES (1, ?1, ?2, NULL, 'key', ?3)
             ON CONFLICT (id) DO UPDATE SET
                 api_key_sealed = excluded.api_key_sealed,
                 key_verified_at = excluded.key_verified_at,
                 key_error = NULL,
                 calls_via = 'key',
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

    /// Removes the stored Composio API key and its check state, and turns triggers off with it.
    pub fn clear_composio_key(&self) -> Result<ComposioStatus> {
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO composio_config (id, api_key_sealed, key_verified_at, key_error, updated_at)
             VALUES (1, NULL, NULL, NULL, ?1)
             ON CONFLICT (id) DO UPDATE SET
                 api_key_sealed = NULL,
                 key_verified_at = NULL,
                 key_error = NULL,
                 triggers_on = 0,
                 triggers_since = NULL,
                 webhook_subscription_id = NULL,
                 webhook_secret_sealed = NULL,
                 updated_at = excluded.updated_at",
            params![now],
        )?;
        // A CLI sign-in that is still stored becomes the path for calls once the key is gone.
        self.conn().execute(
            "UPDATE composio_config
             SET calls_via = CASE WHEN cli_email IS NOT NULL THEN 'cli' ELSE NULL END
             WHERE id = 1",
            [],
        )?;
        Ok(self.get_composio_config()?.to_status())
    }

    /// Records which path Composio calls use, and the email the CLI named. `via` is `cli`, `key`
    /// or none. The email is cleared by passing none.
    pub fn set_composio_calls(
        &self,
        via: Option<&str>,
        email: Option<&str>,
    ) -> Result<ComposioStatus> {
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO composio_config (id, calls_via, cli_email, updated_at)
             VALUES (1, ?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET
                 calls_via = ?1,
                 cli_email = ?2,
                 updated_at = ?3",
            params![via, email, now],
        )?;
        Ok(self.get_composio_config()?.to_status())
    }

    /// Turns triggers on with the subscription Composio made and its sealed signing secret.
    pub fn set_composio_triggers_on(
        &self,
        subscription_id: &str,
        secret_sealed: &str,
    ) -> Result<ComposioStatus> {
        let now = now_ms();
        self.conn().execute(
            "UPDATE composio_config
             SET triggers_on = 1, triggers_since = ?3, webhook_subscription_id = ?1,
                 webhook_secret_sealed = ?2, updated_at = ?3
             WHERE id = 1",
            params![subscription_id, secret_sealed, now],
        )?;
        Ok(self.get_composio_config()?.to_status())
    }

    /// Turns triggers off and forgets the subscription and its secret.
    pub fn set_composio_triggers_off(&self) -> Result<ComposioStatus> {
        let now = now_ms();
        self.conn().execute(
            "UPDATE composio_config
             SET triggers_on = 0, triggers_since = ?1, webhook_subscription_id = NULL,
                 webhook_secret_sealed = NULL, updated_at = ?1
             WHERE id = 1",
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

        let on = store
            .set_composio_triggers_on("sub_1", "v1.sealed-secret")
            .unwrap();
        assert!(on.triggers.on);
        let stored = store.get_composio_config().unwrap();
        assert_eq!(stored.webhook_subscription_id.as_deref(), Some("sub_1"));
        assert_eq!(
            stored.webhook_secret_sealed.as_deref(),
            Some("v1.sealed-secret")
        );

        let cleared = store.clear_composio_key().unwrap();
        assert!(!cleared.key.set);
        assert!(!cleared.triggers.on);
        assert_eq!(
            store.get_composio_config().unwrap().webhook_secret_sealed,
            None
        );
        assert_eq!(cleared.verified_at, None);
        assert_eq!(cleared.error, None);
    }
}
