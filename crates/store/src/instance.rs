//! The install database (`instance.sqlite`) and the door to each company's database.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};
use zerohead_core::{Company, CompanyId, Device, DeviceId, now_ms};

use crate::company::CompanyDb;
use crate::db::{self, get_id};
use crate::{Result, StoreError, secret};

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/instance/0001_init.sql"),
    include_str!("../migrations/instance/0002_push_and_usage.sql"),
    include_str!("../migrations/instance/0003_connect.sql"),
    include_str!("../migrations/instance/0004_connect_device_link.sql"),
    include_str!("../migrations/instance/0005_harnesses.sql"),
    include_str!("../migrations/instance/0006_harness_paths.sql"),
    include_str!("../migrations/instance/0007_update_state.sql"),
    include_str!("../migrations/instance/0008_update_request.sql"),
    include_str!("../migrations/instance/0009_update_finished.sql"),
    include_str!("../migrations/instance/0010_composio.sql"),
    include_str!("../migrations/instance/0011_triggers.sql"),
    include_str!("../migrations/instance/0012_openrouter.sql"),
    include_str!("../migrations/instance/0013_live_status.sql"),
    include_str!("../migrations/instance/0014_composio_cli.sql"),
    include_str!("../migrations/instance/0015_model_catalogs.sql"),
    include_str!("../migrations/instance/0016_adapter_cooldowns.sql"),
    include_str!("../migrations/instance/0017_update_changelog.sql"),
    include_str!("../migrations/instance/0018_chat_bridge.sql"),
    include_str!("../migrations/instance/0019_standalone_chat.sql"),
    include_str!("../migrations/instance/0020_standalone_chat_attachments.sql"),
    include_str!("../migrations/instance/0021_voice_config.sql"),
    include_str!("../migrations/instance/0022_personal_skills_and_slash.sql"),
];

/// All of zerohead's data under one data directory.
pub struct Store {
    root: PathBuf,
    instance: Mutex<Connection>,
    /// Opened by [`Store::open_read_only`]: it makes no folder or company database either.
    read_only: bool,
    companies: Mutex<HashMap<CompanyId, Arc<CompanyDb>>>,
}

impl Store {
    /// Opens the data directory, creating it and `instance.sqlite` if needed.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        std::fs::create_dir_all(root.join("companies"))?;
        let instance = db::open(&root.join("instance.sqlite"), MIGRATIONS)?;
        Ok(Self {
            root,
            instance: Mutex::new(instance),
            read_only: false,
            companies: Mutex::new(HashMap::new()),
        })
    }

    /// Opens the data directory only to look: nothing is created, migrated or written, and a
    /// `instance.sqlite` whose schema is not this program's is refused in words (`Conflict`).
    /// With no `instance.sqlite` it is a blank install database in memory, so a command that
    /// looks sees an install with nothing in it and still leaves the folder as it was. Company
    /// databases are never opened this way, so reading a company through it is an error.
    pub fn open_read_only(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        let path = root.join("instance.sqlite");
        let instance = if path.is_file() {
            db::open_read_only(&path, MIGRATIONS)?
        } else {
            db::open_blank(MIGRATIONS)?
        };
        Ok(Self {
            root,
            instance: Mutex::new(instance),
            read_only: true,
            companies: Mutex::new(HashMap::new()),
        })
    }

    pub(super) fn writable(&self) -> Result<()> {
        if self.read_only {
            return Err(StoreError::Conflict(
                "this data folder was opened only to look at it".to_owned(),
            ));
        }
        Ok(())
    }

    /// The data directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<data dir>/companies/<company-id>/`. Only call with the ID of an existing company.
    pub fn company_dir(&self, id: &CompanyId) -> PathBuf {
        self.root.join("companies").join(id.as_str())
    }

    pub(super) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.instance.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Companies

    /// Creates the company's folder and database, then lists it in the install database.
    pub fn create_company(&self, name: &str) -> Result<Company> {
        self.create_company_atomic::<StoreError, _>(name, |_, _, _| Ok(()))
    }

    /// Creates a company inside a staging directory, runs `init` against the staging database and
    /// directory, and only moves the directory into `companies/<id>` and registers it in
    /// `instance.sqlite` if everything succeeds. On any error, the staging directory is removed.
    pub fn create_company_atomic<E, F>(
        &self,
        name: &str,
        init: F,
    ) -> std::result::Result<Company, E>
    where
        E: From<StoreError>,
        F: FnOnce(&Company, &CompanyDb, &Path) -> std::result::Result<(), E>,
    {
        self.writable()?;
        let now = now_ms();
        let company = Company {
            id: CompanyId::new(),
            name: name.to_owned(),
            created_at: now,
            updated_at: now,
        };
        let staging_dir = self
            .root
            .join("companies")
            .join(format!(".staging-{}", company.id.as_str()));
        if staging_dir.exists() {
            std::fs::remove_dir_all(&staging_dir).map_err(StoreError::from)?;
        }
        std::fs::create_dir_all(&staging_dir).map_err(StoreError::from)?;
        let init_result = (|| -> std::result::Result<(), E> {
            let company_db = CompanyDb::open(&staging_dir)?;
            init(&company, &company_db, &staging_dir)?;
            Ok(())
        })();
        if let Err(err) = init_result {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(err);
        }
        let final_dir = self.company_dir(&company.id);
        if let Err(err) = std::fs::rename(&staging_dir, &final_dir) {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(StoreError::from(err).into());
        }
        let company_db = match CompanyDb::open(&final_dir) {
            Ok(db) => Arc::new(db),
            Err(err) => {
                let _ = std::fs::remove_dir_all(&final_dir);
                return Err(err.into());
            }
        };
        if let Err(err) = self.conn().execute(
            "INSERT INTO companies (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![company.id.as_str(), company.name, now],
        ) {
            drop(company_db);
            let _ = std::fs::remove_dir_all(&final_dir);
            return Err(StoreError::from(err).into());
        }
        self.cache().insert(company.id.clone(), company_db);
        Ok(company)
    }

    pub fn list_companies(&self) -> Result<Vec<Company>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM companies ORDER BY id")?;
        let companies = statement.query_map([], company_from_row)?;
        Ok(companies.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_company(&self, id: &CompanyId) -> Result<Company> {
        self.conn()
            .query_row(
                "SELECT * FROM companies WHERE id = ?1",
                [id.as_str()],
                company_from_row,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("company {id}")))
    }

    pub fn rename_company(&self, id: &CompanyId, name: &str) -> Result<Company> {
        self.conn().execute(
            "UPDATE companies SET name = ?2, updated_at = ?3 WHERE id = ?1",
            params![id.as_str(), name, now_ms()],
        )?;
        self.get_company(id)
    }

    /// The company's database. Fails with `NotFound` unless the company is listed in the install
    /// database, so a path is never built from an ID a client made up.
    pub fn company(&self, id: &CompanyId) -> Result<Arc<CompanyDb>> {
        self.writable()?;
        if let Some(company_db) = self.cache().get(id) {
            return Ok(company_db.clone());
        }
        self.get_company(id)?;
        let company_db = Arc::new(CompanyDb::open(&self.company_dir(id))?);
        Ok(self.cache().entry(id.clone()).or_insert(company_db).clone())
    }

    /// Opens the company's database for read-only inspection (used by `zerohead company export`
    /// with `Store::open_read_only`). Never creates or migrates anything.
    pub fn company_read_only(&self, id: &CompanyId) -> Result<Arc<CompanyDb>> {
        if !self.read_only {
            return self.company(id);
        }
        self.get_company(id)?;
        let path = self.company_dir(id).join("company.sqlite");
        if !path.is_file() {
            return Err(StoreError::NotFound(format!("company {id} database")));
        }
        let conn = db::open_read_only(&path, crate::company::MIGRATIONS)?;
        Ok(Arc::new(CompanyDb::from_conn(conn)))
    }

    fn cache(&self) -> MutexGuard<'_, HashMap<CompanyId, Arc<CompanyDb>>> {
        self.companies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    // Pairing codes and devices. Only hashes of codes and tokens are stored.

    /// A new one-time pairing code, valid for `valid_for`.
    pub fn create_pairing_code(&self, valid_for: Duration) -> Result<String> {
        let code = secret::new_pairing_code();
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO pairing_codes (code_hash, expires_at, created_at) VALUES (?1, ?2, ?3)",
            params![
                secret::hash_pairing_code(&code),
                now + valid_for.as_millis() as i64,
                now
            ],
        )?;
        Ok(code)
    }

    /// Uses a pairing code up. `false` if it is unknown, already used or expired.
    pub fn redeem_pairing_code(&self, code: &str) -> Result<bool> {
        let redeemed = self.conn().execute(
            "UPDATE pairing_codes SET used_at = ?2
             WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
            params![secret::hash_pairing_code(code), now_ms()],
        )?;
        Ok(redeemed == 1)
    }

    /// Redeems a code and creates its device atomically. A storage failure cannot consume a
    /// code without also creating the corresponding device.
    pub fn pair_device(&self, code: &str, name: &str) -> Result<Option<(Device, String)>> {
        let token = secret::new_token();
        let now = now_ms();
        let device = Device {
            id: DeviceId::new(),
            name: name.to_owned(),
            created_at: now,
            last_seen_at: None,
            connect_device_id: None,
        };
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let redeemed = tx.execute(
            "UPDATE pairing_codes SET used_at = ?2
             WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
            params![secret::hash_pairing_code(code), now],
        )?;
        if redeemed != 1 {
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO devices (id, name, token_hash, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![
                device.id.as_str(),
                device.name,
                secret::hash_token(&token),
                now
            ],
        )?;
        tx.commit()?;
        Ok(Some((device, token)))
    }

    /// Adds a device and returns it with its token. The token is not stored and cannot be read
    /// back.
    pub fn add_device(&self, name: &str) -> Result<(Device, String)> {
        let token = secret::new_token();
        let device = Device {
            id: DeviceId::new(),
            name: name.to_owned(),
            created_at: now_ms(),
            last_seen_at: None,
            connect_device_id: None,
        };
        self.conn().execute(
            "INSERT INTO devices (id, name, token_hash, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![
                device.id.as_str(),
                device.name,
                secret::hash_token(&token),
                device.created_at
            ],
        )?;
        Ok((device, token))
    }

    /// The device holding this token, marking it as seen now.
    pub fn device_for_token(&self, token: &str) -> Result<Option<Device>> {
        let token_hash = secret::hash_token(token);
        let conn = self.conn();
        conn.execute(
            "UPDATE devices SET last_seen_at = ?2, updated_at = ?2 WHERE token_hash = ?1",
            params![token_hash, now_ms()],
        )?;
        let device = conn.query_row(
            "SELECT * FROM devices WHERE token_hash = ?1",
            [token_hash],
            device_from_row,
        );
        Ok(device.optional()?)
    }

    pub fn device_exists(&self, id: &DeviceId) -> Result<bool> {
        let found =
            self.conn()
                .query_row("SELECT 1 FROM devices WHERE id = ?1", [id.as_str()], |_| {
                    Ok(())
                });
        Ok(found.optional()?.is_some())
    }

    pub fn list_devices(&self) -> Result<Vec<Device>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM devices ORDER BY id")?;
        let devices = statement.query_map([], device_from_row)?;
        Ok(devices.collect::<rusqlite::Result<_>>()?)
    }

    /// Revokes a device by deleting it. `false` if there was no such device.
    pub fn delete_device(&self, id: &DeviceId) -> Result<bool> {
        let deleted = self
            .conn()
            .execute("DELETE FROM devices WHERE id = ?1", [id.as_str()])?;
        Ok(deleted == 1)
    }

    // Settings

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let value =
            self.conn()
                .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                    row.get(0)
                });
        Ok(value.optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO settings (key, value, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (key) DO UPDATE SET value = ?2, updated_at = ?3",
            params![key, value, now_ms()],
        )?;
        Ok(())
    }
}

fn company_from_row(row: &Row<'_>) -> rusqlite::Result<Company> {
    Ok(Company {
        id: get_id(row, "id")?,
        name: row.get("name")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

pub(crate) fn device_from_row(row: &Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        id: get_id(row, "id")?,
        name: row.get("name")?,
        created_at: row.get("created_at")?,
        last_seen_at: row.get("last_seen_at")?,
        connect_device_id: row.get("connect_device_id")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_skills_migration_preserves_existing_chats() {
        use zerohead_core::StandaloneChatId;
        let dir = tempfile::tempdir().unwrap();
        let db = db::open(&dir.path().join("instance.sqlite"), &MIGRATIONS[..21]).unwrap();
        db.execute_batch("INSERT INTO standalone_chats(id, title, adapter, created_at, updated_at, last_message_at)
            VALUES ('chat', 'Existing', 'codex', 1, 1, 1);
            INSERT INTO standalone_chat_messages(id, chat_id, role, content, status, created_at)
            VALUES ('msg', 'chat', 'user', 'Hello', 'complete', 1);").unwrap();
        drop(db);
        let store = Store::open(dir.path()).unwrap();
        let (chat, messages, _) = store
            .get_standalone_chat_with_messages(&StandaloneChatId::from("chat"), 10, None)
            .unwrap();
        assert_eq!(chat.title, "Existing");
        assert_eq!(messages[0].content, "Hello");
        let count: i64 = store.conn().query_row("SELECT COUNT(*) FROM standalone_chats c JOIN standalone_chat_messages m ON m.chat_id = c.id
            WHERE c.compaction_summary IS NULL AND c.compacted_up_to_message_id IS NULL
            AND c.context_reset_before_message_id IS NULL AND m.invocation_json IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 1);
        assert!(store.list_personal_skill_sources().unwrap().is_empty());
    }

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        (dir, store)
    }

    #[test]
    fn each_company_gets_its_own_database_file() {
        let (dir, store) = store();
        let acme = store.create_company("Acme").unwrap();
        let other = store.create_company("Other").unwrap();
        for company in [&acme, &other] {
            let file = dir
                .path()
                .join("companies")
                .join(company.id.as_str())
                .join("company.sqlite");
            assert!(file.is_file(), "{file:?}");
        }
        assert!(dir.path().join("instance.sqlite").is_file());
        store
            .company(&acme.id)
            .unwrap()
            .create_project("Site", "/work/site")
            .unwrap();
        assert_eq!(
            store
                .company(&acme.id)
                .unwrap()
                .list_projects()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .company(&other.id)
                .unwrap()
                .list_projects()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn companies_survive_a_reopen_and_can_be_renamed() {
        let (dir, store) = store();
        let acme = store.create_company("Acme").unwrap();
        store
            .company(&acme.id)
            .unwrap()
            .create_project("Site", "p")
            .unwrap();
        drop(store);

        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.list_companies().unwrap(), vec![acme.clone()]);
        assert_eq!(
            store
                .company(&acme.id)
                .unwrap()
                .list_projects()
                .unwrap()
                .len(),
            1
        );
        let renamed = store.rename_company(&acme.id, "Acme Ltd").unwrap();
        assert_eq!(renamed.name, "Acme Ltd");
        assert_eq!(store.get_company(&acme.id).unwrap(), renamed);
    }

    #[test]
    fn an_unknown_company_is_not_found_and_creates_no_folder() {
        let (dir, store) = store();
        let made_up = CompanyId::from("../../elsewhere");
        assert!(matches!(
            store.company(&made_up),
            Err(StoreError::NotFound(_))
        ));
        assert!(matches!(
            store.get_company(&made_up),
            Err(StoreError::NotFound(_))
        ));
        assert_eq!(
            std::fs::read_dir(dir.path().join("companies"))
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn a_store_opened_to_look_makes_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let blank = Store::open_read_only(&data).unwrap();
        assert!(blank.list_companies().unwrap().is_empty());
        assert!(blank.list_devices().unwrap().is_empty());
        assert_eq!(blank.update_state().unwrap(), crate::UpdateState::unset());
        assert!(blank.create_company("x").is_err());
        assert!(blank.company(&CompanyId::new()).is_err());
        assert!(!data.exists(), "no folder made");

        // An existing current database is read, and a write is refused.
        drop(Store::open(&data).unwrap());
        let looking = Store::open_read_only(&data).unwrap();
        assert!(looking.list_companies().unwrap().is_empty());
        assert!(looking.set_update_mode(crate::UpdateMode::Off).is_err());
    }

    #[test]
    fn databases_use_wal_mode_and_record_the_schema_version() {
        let (_dir, store) = store();
        let conn = store.conn();
        let mode: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        let version: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version as usize, MIGRATIONS.len());
    }

    #[test]
    fn a_pairing_code_works_once_and_not_after_it_expires() {
        let (_dir, store) = store();
        let fresh = store.create_pairing_code(Duration::from_secs(600)).unwrap();
        let stale = store.create_pairing_code(Duration::ZERO).unwrap();
        assert!(
            !store.redeem_pairing_code("AAAA-AAAA").unwrap(),
            "unknown code"
        );
        assert!(!store.redeem_pairing_code(&stale).unwrap(), "expired code");
        assert!(store.redeem_pairing_code(&fresh.to_lowercase()).unwrap());
        assert!(
            !store.redeem_pairing_code(&fresh).unwrap(),
            "a code works only once"
        );
    }

    #[test]
    fn pairing_rolls_back_code_redemption_when_device_creation_fails() {
        let (_dir, store) = store();
        let code = store.create_pairing_code(Duration::from_secs(600)).unwrap();
        store
            .conn()
            .execute_batch(
                "CREATE TRIGGER fail_device_insert BEFORE INSERT ON devices
             BEGIN SELECT RAISE(FAIL, 'injected device insert failure'); END;",
            )
            .unwrap();
        assert!(store.pair_device(&code, "Laptop").is_err());
        store
            .conn()
            .execute_batch("DROP TRIGGER fail_device_insert;")
            .unwrap();
        assert!(
            store.redeem_pairing_code(&code).unwrap(),
            "the transaction rolled back code redemption"
        );
    }

    #[test]
    fn devices_are_found_by_token_until_deleted() {
        let (_dir, store) = store();
        let (device, token) = store.add_device("Laptop").unwrap();
        let found = store.device_for_token(&token).unwrap().unwrap();
        assert_eq!(found.id, device.id);
        assert!(found.last_seen_at.is_some());
        assert!(store.device_for_token("another token").unwrap().is_none());
        assert_eq!(store.list_devices().unwrap().len(), 1);

        assert!(store.delete_device(&device.id).unwrap());
        assert!(!store.delete_device(&device.id).unwrap());
        assert!(!store.device_exists(&device.id).unwrap());
        assert!(store.device_for_token(&token).unwrap().is_none());
    }

    #[test]
    fn tokens_and_codes_are_not_stored_in_the_clear() {
        let (_dir, store) = store();
        let (_, token) = store.add_device("Laptop").unwrap();
        let code = store.create_pairing_code(Duration::from_secs(600)).unwrap();
        let conn = store.conn();
        let token_hash: String = conn
            .query_row("SELECT token_hash FROM devices", [], |row| row.get(0))
            .unwrap();
        let code_hash: String = conn
            .query_row("SELECT code_hash FROM pairing_codes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(token_hash, secret::hash_token(&token));
        assert_ne!(token_hash, token);
        assert_ne!(code_hash, code);
    }

    #[test]
    fn settings_can_be_set_and_replaced() {
        let (_dir, store) = store();
        assert_eq!(store.get_setting("theme").unwrap(), None);
        store.set_setting("theme", "dark").unwrap();
        store.set_setting("theme", "light").unwrap();
        assert_eq!(
            store.get_setting("theme").unwrap().as_deref(),
            Some("light")
        );
    }
}
