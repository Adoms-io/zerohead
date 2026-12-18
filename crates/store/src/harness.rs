//! Which agent harnesses the owner connected. Install-wide: a harness lives on the computer, not
//! in one company.

use rusqlite::{OptionalExtension, Row, params};
use zerohead_core::{AdapterKind, HarnessCommands, HarnessConnection, enum_str, parse_enum};

use crate::Result;
use crate::db::bad_value;
use crate::instance::Store;

impl Store {
    pub fn harness_commands(&self, harness: AdapterKind) -> Result<Option<HarnessCommands>> {
        Ok(self.conn().query_row(
            "SELECT cli_version, commands_json, discovered_at FROM harness_commands WHERE harness = ?1",
            [enum_str(&harness)], |row| {
                let json: String = row.get(1)?;
                Ok(HarnessCommands { harness, cli_version: row.get(0)?,
                    commands: serde_json::from_str(&json).map_err(|e| bad_value("commands_json",&e.to_string()))?,
                    discovered_at: Some(row.get(2)?),
                })
            }).optional()?)
    }

    pub fn upsert_harness_commands(&self, catalog: &HarnessCommands) -> Result<()> {
        let commands = serde_json::to_string(&catalog.commands)
            .map_err(|e| crate::StoreError::Invalid(e.to_string()))?;
        self.conn().execute(
            "INSERT INTO harness_commands (harness, cli_version, commands_json, discovered_at)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT(harness) DO UPDATE SET
             cli_version=excluded.cli_version, commands_json=excluded.commands_json,
             discovered_at=excluded.discovered_at",
            params![
                enum_str(&catalog.harness),
                catalog.cli_version,
                commands,
                catalog.discovered_at.unwrap_or_else(zerohead_core::now_ms)
            ],
        )?;
        Ok(())
    }

    /// The connection of one harness, or `None` when it is not connected.
    pub fn harness_connection(&self, harness: AdapterKind) -> Result<Option<HarnessConnection>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT * FROM harness_connections WHERE harness = ?1",
                [enum_str(&harness)],
                connection_from_row,
            )
            .optional()?)
    }

    pub fn list_harness_connections(&self) -> Result<Vec<HarnessConnection>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM harness_connections ORDER BY harness")?;
        let rows = statement.query_map([], connection_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records a harness as connected, replacing an earlier record of it.
    pub fn set_harness_connection(&self, connection: &HarnessConnection) -> Result<()> {
        self.conn().execute(
            "INSERT INTO harness_connections (harness, path, version, connected_at, settings_file)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (harness) DO UPDATE SET
                 path = excluded.path,
                 version = excluded.version,
                 connected_at = excluded.connected_at,
                 settings_file = excluded.settings_file",
            params![
                enum_str(&connection.harness),
                connection.path,
                connection.version,
                connection.connected_at,
                connection.settings_file,
            ],
        )?;
        Ok(())
    }

    /// Remembers the program the owner connected, for after a Disconnect.
    pub fn remember_harness_path(&self, harness: AdapterKind, path: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO harness_paths (harness, path) VALUES (?1, ?2)
             ON CONFLICT (harness) DO UPDATE SET path = excluded.path",
            params![enum_str(&harness), path],
        )?;
        Ok(())
    }

    pub fn remembered_harness_path(&self, harness: AdapterKind) -> Result<Option<String>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT path FROM harness_paths WHERE harness = ?1",
                [enum_str(&harness)],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Forgets the connection. `false` when there was none.
    pub fn delete_harness_connection(&self, harness: AdapterKind) -> Result<bool> {
        let deleted = self.conn().execute(
            "DELETE FROM harness_connections WHERE harness = ?1",
            [enum_str(&harness)],
        )?;
        Ok(deleted == 1)
    }
}

fn connection_from_row(row: &Row<'_>) -> rusqlite::Result<HarnessConnection> {
    let name: String = row.get("harness")?;
    Ok(HarnessConnection {
        harness: parse_enum(&name).ok_or_else(|| bad_value("harness", &name))?,
        path: row.get("path")?,
        version: row.get("version")?,
        connected_at: row.get("connected_at")?,
        settings_file: row.get("settings_file")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connection_is_recorded_replaced_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.harness_connection(AdapterKind::Codex).unwrap(), None);
        let mut connection = HarnessConnection {
            harness: AdapterKind::Codex,
            path: "/tmp/codex".into(),
            version: "codex-cli 1".into(),
            connected_at: 5,
            settings_file: None,
        };
        store.set_harness_connection(&connection).unwrap();
        connection.version = "codex-cli 2".into();
        store.set_harness_connection(&connection).unwrap();
        assert_eq!(
            store.harness_connection(AdapterKind::Codex).unwrap(),
            Some(connection.clone())
        );
        assert_eq!(store.list_harness_connections().unwrap(), [connection]);
        assert!(store.delete_harness_connection(AdapterKind::Codex).unwrap());
        assert!(!store.delete_harness_connection(AdapterKind::Codex).unwrap());
    }

    #[test]
    fn the_last_path_is_remembered_and_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(
            store.remembered_harness_path(AdapterKind::Pi).unwrap(),
            None
        );
        store
            .remember_harness_path(AdapterKind::Pi, "/a/pi")
            .unwrap();
        store
            .remember_harness_path(AdapterKind::Pi, "/b/pi")
            .unwrap();
        assert_eq!(
            store
                .remembered_harness_path(AdapterKind::Pi)
                .unwrap()
                .as_deref(),
            Some("/b/pi")
        );
    }
}
