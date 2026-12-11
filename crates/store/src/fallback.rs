//! Install-wide adapter cooldowns for automatic model fallback (`plan/32`, migration `0016`).

use rusqlite::params;
use zerohead_core::{AdapterCooldown, AdapterKind, FallbackReason, enum_str, parse_enum};

use crate::Result;
use crate::db::bad_value;
use crate::instance::Store;

impl Store {
    /// Records or extends an install-wide cooldown for `(adapter, model_key, reason)`.
    pub fn upsert_adapter_cooldown(
        &self,
        adapter: AdapterKind,
        model_key: &str,
        reason: FallbackReason,
        detail: &str,
        until_at: i64,
        created_at: i64,
    ) -> Result<AdapterCooldown> {
        let reason_str = enum_str(&reason);
        self.conn().execute(
            "INSERT INTO adapter_cooldowns (adapter, model_key, reason, detail, until_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (adapter, model_key, reason) DO UPDATE SET
                 detail = excluded.detail,
                 until_at = excluded.until_at,
                 created_at = excluded.created_at",
            params![
                enum_str(&adapter),
                model_key,
                reason_str,
                detail,
                until_at,
                created_at,
            ],
        )?;
        Ok(AdapterCooldown {
            adapter,
            model_key: model_key.to_owned(),
            reason,
            detail: detail.to_owned(),
            until_at,
            created_at,
        })
    }

    /// Active cooldowns whose `until_at > now`, ordered by adapter and model key.
    pub fn list_adapter_cooldowns(&self, now: i64) -> Result<Vec<AdapterCooldown>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT adapter, model_key, reason, detail, until_at, created_at
             FROM adapter_cooldowns
             WHERE until_at > ?1
             ORDER BY adapter, model_key, reason",
        )?;
        let rows = stmt.query_map([now], cooldown_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Clears cooldowns for `adapter`: either a specific `model_key` or every cooldown for that
    /// adapter when `model_key` is `None`. Returns how many rows were removed.
    pub fn clear_adapter_cooldown(
        &self,
        adapter: AdapterKind,
        model_key: Option<&str>,
    ) -> Result<usize> {
        let deleted = match model_key {
            Some(key) => self.conn().execute(
                "DELETE FROM adapter_cooldowns WHERE adapter = ?1 AND model_key = ?2",
                params![enum_str(&adapter), key],
            )?,
            None => self.conn().execute(
                "DELETE FROM adapter_cooldowns WHERE adapter = ?1",
                params![enum_str(&adapter)],
            )?,
        };
        Ok(deleted)
    }

    /// Clears any `auth_expired` cooldown for `adapter`. Returns how many rows were removed.
    pub fn clear_auth_cooldown(&self, adapter: AdapterKind) -> Result<usize> {
        let deleted = self.conn().execute(
            "DELETE FROM adapter_cooldowns WHERE adapter = ?1 AND reason = 'auth_expired'",
            params![enum_str(&adapter)],
        )?;
        Ok(deleted)
    }

    /// Clears OpenRouter-specific cooldowns (`model_key = 'openrouter'` or `'openrouter/%'`) on
    /// Pi and OpenCode without touching direct-provider cooldowns on those adapters.
    pub fn clear_openrouter_cooldowns(&self) -> Result<usize> {
        let deleted = self.conn().execute(
            "DELETE FROM adapter_cooldowns
             WHERE adapter IN ('pi', 'opencode')
               AND (model_key = 'openrouter' OR model_key LIKE 'openrouter/%')",
            [],
        )?;
        Ok(deleted)
    }

    /// Whether `adapter` still has any active `auth_expired` cooldown at `now`.
    pub fn has_active_auth_cooldown(&self, adapter: AdapterKind, now: i64) -> Result<bool> {
        let count: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM adapter_cooldowns
             WHERE adapter = ?1 AND reason = 'auth_expired' AND until_at > ?2",
            params![enum_str(&adapter), now],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }
}

fn cooldown_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AdapterCooldown> {
    let adapter_name: String = row.get("adapter")?;
    let adapter = parse_enum(&adapter_name).ok_or_else(|| bad_value("adapter", &adapter_name))?;
    let reason_name: String = row.get("reason")?;
    let reason = parse_enum(&reason_name).ok_or_else(|| bad_value("reason", &reason_name))?;
    Ok(AdapterCooldown {
        adapter,
        model_key: row.get("model_key")?,
        reason,
        detail: row.get("detail")?,
        until_at: row.get("until_at")?,
        created_at: row.get("created_at")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldowns_upsert_list_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let now = 1_000_000;

        store
            .upsert_adapter_cooldown(
                AdapterKind::ClaudeCode,
                "",
                FallbackReason::AuthExpired,
                "signed out",
                now + 3_600_000,
                now,
            )
            .unwrap();
        store
            .upsert_adapter_cooldown(
                AdapterKind::Codex,
                "o3",
                FallbackReason::QuotaOverloaded,
                "429",
                now + 900_000,
                now,
            )
            .unwrap();

        let active = store.list_adapter_cooldowns(now).unwrap();
        assert_eq!(active.len(), 2);
        // After 15 min, only Claude Code auth cooldown remains.
        let later = store.list_adapter_cooldowns(now + 900_001).unwrap();
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].adapter, AdapterKind::ClaudeCode);

        // Clear auth cooldown for Claude Code.
        assert_eq!(
            store.clear_auth_cooldown(AdapterKind::ClaudeCode).unwrap(),
            1
        );
        assert!(
            store
                .list_adapter_cooldowns(now + 900_001)
                .unwrap()
                .is_empty()
        );

        // Clear specific model cooldown.
        assert_eq!(
            store
                .clear_adapter_cooldown(AdapterKind::Codex, Some("o3"))
                .unwrap(),
            1
        );
        assert!(store.list_adapter_cooldowns(now).unwrap().is_empty());

        // Quota cooldown must never overwrite auth cooldown on the same (adapter, model_key).
        store
            .upsert_adapter_cooldown(
                AdapterKind::ClaudeCode,
                "",
                FallbackReason::AuthExpired,
                "signed out",
                now + 3_600_000,
                now,
            )
            .unwrap();
        store
            .upsert_adapter_cooldown(
                AdapterKind::ClaudeCode,
                "",
                FallbackReason::QuotaOverloaded,
                "429",
                now + 900_000,
                now,
            )
            .unwrap();
        assert_eq!(store.list_adapter_cooldowns(now).unwrap().len(), 2);
        assert_eq!(
            store.list_adapter_cooldowns(now + 900_001).unwrap().len(),
            1
        );
        assert_eq!(
            store.list_adapter_cooldowns(now + 900_001).unwrap()[0].reason,
            FallbackReason::AuthExpired
        );

        // OpenRouter-specific clear leaves non-OpenRouter Pi cooldowns intact.
        store
            .upsert_adapter_cooldown(
                AdapterKind::Pi,
                "openrouter",
                FallbackReason::AuthExpired,
                "bad key",
                now + 3_600_000,
                now,
            )
            .unwrap();
        store
            .upsert_adapter_cooldown(
                AdapterKind::Pi,
                "claude-sonnet-4-6",
                FallbackReason::QuotaOverloaded,
                "429",
                now + 900_000,
                now,
            )
            .unwrap();
        assert_eq!(store.clear_openrouter_cooldowns().unwrap(), 1);
        let remaining = store.list_adapter_cooldowns(now).unwrap();
        assert!(
            remaining
                .iter()
                .any(|c| c.adapter == AdapterKind::Pi && c.model_key == "claude-sonnet-4-6")
        );
        assert!(!remaining.iter().any(|c| c.model_key == "openrouter"));
    }
}
