//! Web Push subscriptions for signed-in devices, and the install's VAPID private key.

use rusqlite::params;
use zerohead_core::{DeviceId, PushSubscription, PushSubscriptionId, now_ms};

use crate::Result;
use crate::instance::Store;

/// Install setting that holds the URL-safe unpadded base64 VAPID private scalar.
pub const VAPID_PRIVATE_SETTING: &str = "vapid_private_b64";

/// A subscription row, ready to encrypt a message for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSubscription {
    pub id: PushSubscriptionId,
    pub device_id: DeviceId,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    /// This device shows the live notification (`plan/27`). Alerts ignore it.
    pub live: bool,
}

impl Store {
    /// Inserts `value` when `key` is absent, then returns the value that is stored.
    pub fn ensure_setting(&self, key: &str, value: &str) -> Result<String> {
        let now = now_ms();
        self.conn().execute(
            "INSERT INTO settings (key, value, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (key) DO NOTHING",
            params![key, value, now],
        )?;
        let stored =
            self.conn()
                .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
                    row.get(0)
                })?;
        Ok(stored)
    }

    /// Inserts or replaces the subscription for this endpoint. The endpoint is unique, so a
    /// browser that signs in as another device moves the row.
    /// Inserts or replaces the subscription for this endpoint. `live` left out keeps the stored
    /// choice; a new row is off. The endpoint is unique, so a browser that signs in as another
    /// device moves the row.
    pub fn upsert_push_subscription(
        &self,
        device_id: &DeviceId,
        subscription: &PushSubscription,
        live: Option<bool>,
    ) -> Result<()> {
        let live = live.map(i64::from);
        self.conn().execute(
            "INSERT INTO push_subscriptions
                (id, device_id, endpoint, p256dh, auth, created_at, live)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, COALESCE(?7, 0))
             ON CONFLICT (endpoint) DO UPDATE SET
                 device_id = excluded.device_id,
                 p256dh = excluded.p256dh,
                 auth = excluded.auth,
                 live = COALESCE(?7, push_subscriptions.live)",
            params![
                PushSubscriptionId::new().as_str(),
                device_id.as_str(),
                subscription.endpoint,
                subscription.keys.p256dh,
                subscription.keys.auth,
                now_ms(),
                live,
            ],
        )?;
        Ok(())
    }

    /// Sets the live notification for every subscription of this device. Returns how many rows
    /// changed. Alerts are not stored here.
    pub fn set_device_push_live(&self, device_id: &DeviceId, live: bool) -> Result<usize> {
        let changed = self.conn().execute(
            "UPDATE push_subscriptions SET live = ?2 WHERE device_id = ?1",
            params![device_id.as_str(), i64::from(live)],
        )?;
        Ok(changed)
    }

    /// Drops one endpoint for this device, or every subscription of the device when `endpoint` is
    /// omitted. Returns how many rows were deleted.
    pub fn delete_push_subscriptions(
        &self,
        device_id: &DeviceId,
        endpoint: Option<&str>,
    ) -> Result<usize> {
        let deleted = match endpoint {
            Some(endpoint) => self.conn().execute(
                "DELETE FROM push_subscriptions WHERE device_id = ?1 AND endpoint = ?2",
                params![device_id.as_str(), endpoint],
            )?,
            None => self.conn().execute(
                "DELETE FROM push_subscriptions WHERE device_id = ?1",
                [device_id.as_str()],
            )?,
        };
        Ok(deleted)
    }

    /// Drops a subscription the push service says is gone, whoever it belonged to.
    pub fn delete_push_endpoint(&self, endpoint: &str) -> Result<bool> {
        let deleted = self.conn().execute(
            "DELETE FROM push_subscriptions WHERE endpoint = ?1",
            [endpoint],
        )?;
        Ok(deleted == 1)
    }

    pub fn list_push_subscriptions(&self) -> Result<Vec<StoredSubscription>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT * FROM push_subscriptions ORDER BY id")?;
        let rows = statement.query_map([], |row| {
            Ok(StoredSubscription {
                id: row.get::<_, String>("id")?.into(),
                device_id: row.get::<_, String>("device_id")?.into(),
                endpoint: row.get("endpoint")?,
                p256dh: row.get("p256dh")?,
                auth: row.get("auth")?,
                live: row.get::<_, i64>("live")? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
