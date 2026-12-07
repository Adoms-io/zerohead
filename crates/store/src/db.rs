//! Opening a database, migrations, and small helpers for reading rows.

use std::path::Path;
use std::time::Duration;

use rusqlite::types::Type;
use rusqlite::{Connection, OpenFlags, Row, TransactionBehavior};
use serde::de::DeserializeOwned;

use crate::{Result, StoreError};

/// Opens (or creates) a database in WAL mode and applies the migrations it has not seen yet.
/// `PRAGMA user_version` counts the migrations applied.
pub(crate) fn open(path: &Path, migrations: &[&str]) -> Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    while migrate_one(&mut conn, path, migrations)? {}
    Ok(conn)
}

/// Opens an existing database to look at it: read-only, so nothing is created, migrated or
/// written, and only when its schema is exactly the one this program knows. An older or newer one
/// is refused in words (the server, or a command that writes, brings an older one up to date).
pub(crate) fn open_read_only(path: &Path, migrations: &[&str]) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let known = migrations.len();
    match (version as usize).cmp(&known) {
        std::cmp::Ordering::Equal => Ok(conn),
        std::cmp::Ordering::Greater => Err(StoreError::Conflict(format!(
            "{} was written by a newer zerohead (schema {version}, this program knows {known}), so it is not read.",
            path.display()
        ))),
        std::cmp::Ordering::Less => Err(StoreError::Conflict(format!(
            "{} was written by an older zerohead (schema {version}, this program knows {known}), so it is not read. A zerohead that runs the server brings it up to date.",
            path.display()
        ))),
    }
}

/// A database in memory with every migration applied: what a data folder with no database yet
/// would hold, for a command that only looks.
pub(crate) fn open_blank(migrations: &[&str]) -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    for migration in migrations {
        conn.execute_batch(migration)?;
    }
    Ok(conn)
}

/// Applies the next migration, if there is one. Returns whether it applied one.
fn migrate_one(conn: &mut Connection, path: &Path, migrations: &[&str]) -> Result<bool> {
    // Immediate, so two processes opening a new database don't both apply a migration.
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: u32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version as usize > migrations.len() {
        return Err(StoreError::Conflict(format!(
            "{} was written by a newer zerohead (schema {version}, this build knows {})",
            path.display(),
            migrations.len()
        )));
    }
    let Some(migration) = migrations.get(version as usize) else {
        return Ok(false);
    };
    tx.execute_batch(migration)?;
    tx.pragma_update(None, "user_version", version + 1)?;
    tx.commit()?;
    Ok(true)
}

/// Reads a string enum column such as `status`.
pub(crate) fn get_enum<T: DeserializeOwned>(row: &Row<'_>, column: &str) -> rusqlite::Result<T> {
    let name: String = row.get(column)?;
    zerohead_core::parse_enum(&name).ok_or_else(|| bad_value(column, &name))
}

/// Reads a JSON column.
pub(crate) fn get_json(row: &Row<'_>, column: &str) -> rusqlite::Result<serde_json::Value> {
    let text: String = row.get(column)?;
    serde_json::from_str(&text).map_err(|_| bad_value(column, &text))
}

/// Reads an ID column.
pub(crate) fn get_id<T: From<String>>(row: &Row<'_>, column: &str) -> rusqlite::Result<T> {
    row.get::<_, String>(column).map(T::from)
}

/// Reads an ID column that may be null.
pub(crate) fn get_opt_id<T: From<String>>(
    row: &Row<'_>,
    column: &str,
) -> rusqlite::Result<Option<T>> {
    Ok(row.get::<_, Option<String>>(column)?.map(T::from))
}

pub(crate) fn bad_value(column: &str, value: &str) -> rusqlite::Error {
    let message = format!("unexpected value in column {column}: {value}");
    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_apply_in_order_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let first = "CREATE TABLE a (id INTEGER PRIMARY KEY);";
        let second = "ALTER TABLE a ADD COLUMN name TEXT; INSERT INTO a (name) VALUES ('x');";

        drop(open(&path, &[first]).unwrap());
        let conn = open(&path, &[first, second]).unwrap();
        drop(conn);
        // opening again must not run the insert a second time
        let conn = open(&path, &[first, second]).unwrap();
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM a", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        drop(conn);

        let newer = open(&path, &[first]);
        assert!(
            matches!(newer, Err(StoreError::Conflict(_))),
            "a newer schema is refused"
        );
    }

    #[test]
    fn looking_never_migrates_or_makes_anything_and_names_a_schema_that_differs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.sqlite");
        let first = "CREATE TABLE a (id INTEGER PRIMARY KEY);";
        let second = "ALTER TABLE a ADD COLUMN name TEXT;";
        drop(open(&path, &[first]).unwrap());
        let before = std::fs::read(&path).unwrap();

        let older = open_read_only(&path, &[first, second])
            .unwrap_err()
            .to_string();
        assert!(
            older.contains("older") && older.contains("schema 1"),
            "{older}"
        );
        let newer = open_read_only(&path, &[]).unwrap_err().to_string();
        assert!(
            newer.contains("newer") && newer.contains("schema 1"),
            "{newer}"
        );
        let conn = open_read_only(&path, &[first]).unwrap();
        assert!(
            conn.execute("INSERT INTO a (id) VALUES (1)", []).is_err(),
            "read only"
        );
        drop(conn);

        let version = |path: &Path| -> u32 {
            Connection::open(path)
                .unwrap()
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap()
        };
        assert_eq!(version(&path), 1, "not migrated");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(
            open_read_only(&dir.path().join("missing.sqlite"), &[first]).is_err(),
            "it does not make a database"
        );
        assert!(!dir.path().join("missing.sqlite").exists());
    }
}
