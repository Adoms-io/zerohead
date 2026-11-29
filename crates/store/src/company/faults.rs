//! The spend fault: set while spend could not be recorded for this company.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use zerohead_core::{ActivityId, Actor, RunId, SpendFault, now_ms};

use super::CompanyDb;
use crate::Result;

impl CompanyDb {
    /// The fault, when one is set.
    pub fn spend_fault(&self) -> Result<Option<SpendFault>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT raised_at, run_id, detail FROM spend_fault WHERE id = 1",
                [],
                |row| {
                    Ok(SpendFault {
                        raised_at: row.get("raised_at")?,
                        run_id: row.get::<_, Option<String>>("run_id")?.map(RunId::from),
                        detail: row.get("detail")?,
                    })
                },
            )
            .optional()?)
    }

    /// Sets the fault and logs it. `Ok(false)` means one was already set, and it is kept as it
    /// was: the first fault is the one the owner acknowledges.
    pub fn raise_spend_fault(&self, fault: &SpendFault) -> Result<bool> {
        let (run_id, detail, now) = (fault.run_id.as_ref(), &fault.detail, fault.raised_at);
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted = tx.execute(
            "INSERT INTO spend_fault (id, run_id, detail, raised_at) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT (id) DO NOTHING",
            params![run_id.map(RunId::as_str), detail, now],
        )?;
        if inserted == 0 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, 'system', 'budget.fault_raised', 'company', 'spend', ?2, ?3)",
            params![
                ActivityId::new().as_str(),
                serde_json::json!({"run_id": run_id, "detail": detail}).to_string(),
                now,
            ],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Clears the fault and logs who did it and when. `Ok(None)` means none was set.
    pub fn clear_spend_fault(&self, by: &Actor) -> Result<Option<SpendFault>> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let fault = tx
            .query_row(
                "SELECT raised_at, run_id, detail FROM spend_fault WHERE id = 1",
                [],
                |row| {
                    Ok(SpendFault {
                        raised_at: row.get("raised_at")?,
                        run_id: row.get::<_, Option<String>>("run_id")?.map(RunId::from),
                        detail: row.get("detail")?,
                    })
                },
            )
            .optional()?;
        let Some(fault) = fault else {
            return Ok(None);
        };
        tx.execute("DELETE FROM spend_fault WHERE id = 1", [])?;
        tx.execute(
            "INSERT INTO activity (id, actor, action, entity_type, entity_id, details, created_at)
             VALUES (?1, ?2, 'budget.fault_acknowledged', 'company', 'spend', ?3, ?4)",
            params![
                ActivityId::new().as_str(),
                by.to_string(),
                serde_json::json!({
                    "raised_at": fault.raised_at,
                    "run_id": fault.run_id,
                    "detail": fault.detail,
                })
                .to_string(),
                now,
            ],
        )?;
        tx.commit()?;
        Ok(Some(fault))
    }
}
