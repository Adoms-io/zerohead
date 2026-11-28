//! The install database (`instance.sqlite`) and the door to each company's database.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::{Connection, OptionalExtension, Row, params};
use zerohead_core::{Company, CompanyId, Device, DeviceId, now_ms};

use crate::company::CompanyDb;
use crate::db::{self, get_id};
use crate::{Result, StoreError};

const MIGRATIONS: &[&str] = &[include_str!("../migrations/instance/0001_init.sql")];

/// All of zerohead's data under one data directory.
pub struct Store {
    root: PathBuf,
    instance: Mutex<Connection>,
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
            companies: Mutex::new(HashMap::new()),
        })
    }

    /// The data directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `<data dir>/companies/<company-id>/`. Only call with the ID of an existing company.
    pub fn company_dir(&self, id: &CompanyId) -> PathBuf {
        self.root.join("companies").join(id.as_str())
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        self.instance.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Companies

    /// Creates the company's folder and database, then lists it in the install database.
    pub fn create_company(&self, name: &str) -> Result<Company> {
        let now = now_ms();
        let company = Company {
            id: CompanyId::new(),
            name: name.to_owned(),
            created_at: now,
            updated_at: now,
        };
        let dir = self.company_dir(&company.id);
        std::fs::create_dir_all(&dir)?;
        let company_db = Arc::new(CompanyDb::open(&dir)?);
        self.conn().execute(
            "INSERT INTO companies (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![company.id.as_str(), company.name, now],
        )?;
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
        if let Some(company_db) = self.cache().get(id) {
            return Ok(company_db.clone());
        }
        self.get_company(id)?;
        let company_db = Arc::new(CompanyDb::open(&self.company_dir(id))?);
        Ok(self.cache().entry(id.clone()).or_insert(company_db).clone())
    }

    fn cache(&self) -> MutexGuard<'_, HashMap<CompanyId, Arc<CompanyDb>>> {
        self.companies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    // Pairing codes and devices. Codes and tokens are stored as hashes only.

    pub fn add_pairing_code(&self, code_hash: &str, expires_at: i64) -> Result<()> {
        self.conn().execute(
            "INSERT INTO pairing_codes (code_hash, expires_at, created_at) VALUES (?1, ?2, ?3)",
            params![code_hash, expires_at, now_ms()],
        )?;
        Ok(())
    }

    /// Uses a pairing code up. `false` if it is unknown, already used or expired.
    pub fn redeem_pairing_code(&self, code_hash: &str) -> Result<bool> {
        let now = now_ms();
        let redeemed = self.conn().execute(
            "UPDATE pairing_codes SET used_at = ?2
             WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
            params![code_hash, now],
        )?;
        Ok(redeemed == 1)
    }

    pub fn add_device(&self, name: &str, token_hash: &str) -> Result<Device> {
        let device = Device {
            id: DeviceId::new(),
            name: name.to_owned(),
            created_at: now_ms(),
            last_seen_at: None,
        };
        self.conn().execute(
            "INSERT INTO devices (id, name, token_hash, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![
                device.id.as_str(),
                device.name,
                token_hash,
                device.created_at
            ],
        )?;
        Ok(device)
    }

    /// The device holding this token, marking it as seen now.
    pub fn device_for_token(&self, token_hash: &str) -> Result<Option<Device>> {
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

fn device_from_row(row: &Row<'_>) -> rusqlite::Result<Device> {
    Ok(Device {
        id: get_id(row, "id")?,
        name: row.get("name")?,
        created_at: row.get("created_at")?,
        last_seen_at: row.get("last_seen_at")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        store.add_pairing_code("fresh", now_ms() + 60_000).unwrap();
        store.add_pairing_code("stale", now_ms() - 1).unwrap();
        assert!(store.redeem_pairing_code("fresh").unwrap());
        assert!(!store.redeem_pairing_code("fresh").unwrap());
        assert!(!store.redeem_pairing_code("stale").unwrap());
        assert!(!store.redeem_pairing_code("unknown").unwrap());
    }

    #[test]
    fn devices_are_found_by_token_hash_until_deleted() {
        let (_dir, store) = store();
        let device = store.add_device("Laptop", "hash-1").unwrap();
        let found = store.device_for_token("hash-1").unwrap().unwrap();
        assert_eq!(found.id, device.id);
        assert!(found.last_seen_at.is_some());
        assert!(store.device_for_token("hash-2").unwrap().is_none());
        assert_eq!(store.list_devices().unwrap().len(), 1);

        assert!(store.delete_device(&device.id).unwrap());
        assert!(!store.delete_device(&device.id).unwrap());
        assert!(!store.device_exists(&device.id).unwrap());
        assert!(store.device_for_token("hash-1").unwrap().is_none());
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
