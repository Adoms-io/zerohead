//! Subscription usage windows for the whole install. They are not per company.

use rusqlite::{OptionalExtension, params};
use zerohead_core::{AdapterKind, UsageLimitState, UsageWindow, enum_str, now_ms, parse_enum};

use crate::Result;
use crate::db::bad_value;
use crate::instance::Store;

impl Store {
    /// Replaces the latest observation of one window. An empty label is stored as `window`.
    pub fn upsert_usage_window(
        &self,
        adapter: AdapterKind,
        label: &str,
        used_pct: f32,
        resets_at: Option<i64>,
        observed_at: i64,
    ) -> Result<()> {
        let label = if label.is_empty() { "window" } else { label };
        self.conn().execute(
            "INSERT INTO usage_windows (adapter, label, used_pct, resets_at, observed_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (adapter, label) DO UPDATE SET
                 used_pct = excluded.used_pct,
                 resets_at = excluded.resets_at,
                 observed_at = excluded.observed_at",
            params![enum_str(&adapter), label, used_pct, resets_at, observed_at],
        )?;
        Ok(())
    }

    /// Forgets one window. `false` when there was none.
    pub fn delete_usage_window(&self, adapter: AdapterKind, label: &str) -> Result<bool> {
        let deleted = self.conn().execute(
            "DELETE FROM usage_windows WHERE adapter = ?1 AND label = ?2",
            params![enum_str(&adapter), label],
        )?;
        Ok(deleted == 1)
    }

    pub fn list_usage_windows(&self) -> Result<Vec<UsageWindow>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM usage_windows ORDER BY adapter, label")?;
        let windows = statement.query_map([], window_from_row)?;
        Ok(windows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn usage_limit(&self, adapter: AdapterKind) -> Result<Option<UsageLimitState>> {
        let state = self.conn().query_row(
            "SELECT * FROM usage_limit_state WHERE adapter = ?1",
            [enum_str(&adapter)],
            limit_from_row,
        );
        Ok(state.optional()?)
    }

    pub fn list_usage_limits(&self) -> Result<Vec<(AdapterKind, UsageLimitState)>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM usage_limit_state ORDER BY adapter")?;
        let rows = statement.query_map([], |row| {
            let adapter_name: String = row.get("adapter")?;
            let adapter =
                parse_enum(&adapter_name).ok_or_else(|| bad_value("adapter", &adapter_name))?;
            Ok((adapter, limit_from_row(row)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Writes the latch and returns what it was before this write. `None` means there was no row.
    pub fn set_usage_limit(
        &self,
        adapter: AdapterKind,
        limited: bool,
        label: Option<&str>,
        used_pct: Option<f32>,
        resets_at: Option<i64>,
    ) -> Result<Option<UsageLimitState>> {
        let previous = self.usage_limit(adapter)?;
        self.conn().execute(
            "INSERT INTO usage_limit_state (adapter, limited, label, used_pct, resets_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (adapter) DO UPDATE SET
                 limited = excluded.limited,
                 label = excluded.label,
                 used_pct = excluded.used_pct,
                 resets_at = excluded.resets_at,
                 updated_at = excluded.updated_at",
            params![
                enum_str(&adapter),
                i64::from(limited),
                label,
                used_pct,
                resets_at,
                now_ms(),
            ],
        )?;
        Ok(previous)
    }
}

fn window_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageWindow> {
    let adapter: String = row.get("adapter")?;
    Ok(UsageWindow {
        adapter: parse_enum(&adapter).ok_or_else(|| bad_value("adapter", &adapter))?,
        label: row.get("label")?,
        used_pct: row.get("used_pct")?,
        resets_at: row.get("resets_at")?,
        observed_at: row.get("observed_at")?,
    })
}

fn limit_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<UsageLimitState> {
    Ok(UsageLimitState {
        limited: row.get::<_, i64>("limited")? != 0,
        label: row.get("label")?,
        used_pct: row.get("used_pct")?,
        resets_at: row.get("resets_at")?,
    })
}
