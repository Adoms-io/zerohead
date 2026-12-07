//! The install's update settings and state (`plan/10` §6): the owner's mode, the last check and
//! what it found, a version to skip and the phase of an update. Install-wide: the program is one
//! per computer.

use rusqlite::{OptionalExtension, params};

use crate::instance::Store;
use crate::{Result, StoreError};

pub use zerohead_core::{UpdateMode, UpdatePhase};

/// The row of `update_state`; no row reads as the default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateState {
    /// `None`: the owner never chose, which reads as automatic.
    pub mode: Option<UpdateMode>,
    /// When the last check ended (ms since the epoch).
    pub checked_at: Option<i64>,
    /// The last time a check got a good answer.
    pub checked_ok_at: Option<i64>,
    /// The last check's words.
    pub result: Option<String>,
    /// The last check's error, when it got no good answer.
    pub error: Option<String>,
    /// A later signed release, as a version.
    pub available: Option<String>,
    /// A version not tried again until a later one appears.
    pub skip: Option<String>,
    pub phase: UpdatePhase,
    /// When `zerohead update` asked the running server to update (ms), until the server takes it.
    pub requested_at: Option<i64>,
}

impl UpdateState {
    /// What a database with no row says.
    pub fn unset() -> UpdateState {
        UpdateState {
            mode: None,
            checked_at: None,
            checked_ok_at: None,
            result: None,
            error: None,
            available: None,
            skip: None,
            phase: UpdatePhase::Idle,
            requested_at: None,
        }
    }

    /// The mode in force: the owner's, or automatic when unset.
    pub fn effective_mode(&self) -> UpdateMode {
        self.mode.unwrap_or(UpdateMode::Auto)
    }
}

/// One finished check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    pub at: i64,
    pub result: String,
    /// `Some` when the check got no good answer.
    pub error: Option<String>,
    pub available: Option<String>,
}

impl Store {
    pub fn update_state(&self) -> Result<UpdateState> {
        let row = self
            .conn()
            .query_row(
                "SELECT mode, checked_at, checked_ok_at, result, error, available, skip, phase,
                        requested_at
                 FROM update_state WHERE id = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            mode,
            checked_at,
            checked_ok_at,
            result,
            error,
            available,
            skip,
            phase,
            requested_at,
        )) = row
        else {
            return Ok(UpdateState::unset());
        };
        let mode = match mode {
            None => None,
            Some(word) => Some(UpdateMode::parse(&word).ok_or_else(|| {
                StoreError::Conflict(format!("update_state has an unknown mode {word:?}"))
            })?),
        };
        let phase = UpdatePhase::from_text(&phase).ok_or_else(|| {
            StoreError::Conflict(format!(
                "update_state has a phase {phase:?} this zerohead does not know"
            ))
        })?;
        Ok(UpdateState {
            mode,
            checked_at,
            checked_ok_at,
            result,
            error,
            available,
            skip,
            phase,
            requested_at,
        })
    }

    pub fn set_update_mode(&self, mode: UpdateMode) -> Result<()> {
        self.conn().execute(
            "INSERT INTO update_state (id, mode) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET mode = excluded.mode",
            [mode.as_str()],
        )?;
        Ok(())
    }

    /// Records a finished check. A check with no error is a good answer.
    pub fn record_update_check(&self, check: &UpdateCheck) -> Result<()> {
        let ok_at = check.error.is_none().then_some(check.at);
        self.conn().execute(
            "INSERT INTO update_state (id, checked_at, checked_ok_at, result, error, available)
             VALUES (1, ?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (id) DO UPDATE SET
                 checked_at = excluded.checked_at,
                 checked_ok_at = COALESCE(excluded.checked_ok_at, update_state.checked_ok_at),
                 result = excluded.result,
                 error = excluded.error,
                 available = excluded.available",
            params![check.at, ok_at, check.result, check.error, check.available],
        )?;
        Ok(())
    }

    /// Says in words how the last update or request ended, without touching the last check's
    /// time or what it found. `error` is set when it ended badly.
    pub fn set_update_result(&self, result: &str, error: Option<&str>) -> Result<()> {
        self.conn().execute(
            "INSERT INTO update_state (id, result, error) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET result = excluded.result, error = excluded.error",
            params![result, error],
        )?;
        Ok(())
    }

    /// Records what an update is doing (`plan/10` §5).
    pub fn set_update_phase(&self, phase: &UpdatePhase) -> Result<()> {
        self.conn().execute(
            "INSERT INTO update_state (id, phase) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET phase = excluded.phase",
            [phase.to_text()],
        )?;
        Ok(())
    }

    /// Changes the phase only when it is still `expected`. `true` when it changed.
    pub fn change_update_phase(&self, expected: &UpdatePhase, to: &UpdatePhase) -> Result<bool> {
        let changed = self.conn().execute(
            "UPDATE update_state SET phase = ?2 WHERE id = 1 AND phase = ?1",
            [expected.to_text(), to.to_text()],
        )?;
        Ok(changed == 1)
    }

    /// Asks the running server to update (`zerohead update`, `plan/10` §6).
    pub fn request_update(&self, at: i64) -> Result<()> {
        self.conn().execute(
            "INSERT INTO update_state (id, requested_at) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET requested_at = excluded.requested_at",
            [at],
        )?;
        Ok(())
    }

    /// Takes the request: `true` once for each [`request_update`](Self::request_update). In the
    /// same write the phase becomes `checking` (unless an update is already going), so whoever
    /// follows the request never sees it gone with the phase still idle.
    pub fn take_update_request(&self) -> Result<bool> {
        let taken = self.conn().execute(
            "UPDATE update_state SET requested_at = NULL,
                 phase = CASE WHEN phase = 'idle' OR phase LIKE 'ready%' OR phase LIKE 'done%'
                              THEN 'checking' ELSE phase END
             WHERE id = 1 AND requested_at IS NOT NULL",
            [],
        )?;
        Ok(taken == 1)
    }

    /// Forgets a request written before `before` (ms since the epoch): nobody waits for it.
    pub fn drop_update_request_older_than(&self, before: i64) -> Result<()> {
        self.conn().execute(
            "UPDATE update_state SET requested_at = NULL
             WHERE id = 1 AND requested_at IS NOT NULL AND requested_at < ?1",
            [before],
        )?;
        Ok(())
    }

    /// The version not to try again until a later one appears; `None` forgets it.
    pub fn set_update_skip(&self, version: Option<&str>) -> Result<()> {
        self.conn().execute(
            "INSERT INTO update_state (id, skip) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET skip = excluded.skip",
            [version],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_mode_reads_as_automatic_and_a_set_one_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let fresh = store.update_state().unwrap();
        assert_eq!(fresh.mode, None);
        assert_eq!(fresh.effective_mode(), UpdateMode::Auto);
        assert_eq!(fresh.phase, UpdatePhase::Idle);
        assert_eq!(fresh.checked_at, None);
        store.set_update_mode(UpdateMode::Notify).unwrap();
        assert_eq!(
            store.update_state().unwrap().effective_mode(),
            UpdateMode::Notify
        );
        store.set_update_mode(UpdateMode::Off).unwrap();
        assert_eq!(store.update_state().unwrap().mode, Some(UpdateMode::Off));
    }

    #[test]
    fn a_check_is_recorded_and_a_good_one_clears_the_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .record_update_check(&UpdateCheck {
                at: 10,
                result: "Could not reach zerohead.app.".into(),
                error: Some("Could not reach zerohead.app.".into()),
                available: None,
            })
            .unwrap();
        let bad = store.update_state().unwrap();
        assert_eq!(bad.checked_at, Some(10));
        assert_eq!(bad.checked_ok_at, None, "no good answer yet");
        assert_eq!(bad.error.as_deref(), Some("Could not reach zerohead.app."));
        store
            .record_update_check(&UpdateCheck {
                at: 20,
                result: "0.2.0 is available.".into(),
                error: None,
                available: Some("0.2.0".into()),
            })
            .unwrap();
        let good = store.update_state().unwrap();
        assert_eq!(good.checked_at, Some(20));
        assert_eq!(good.checked_ok_at, Some(20));
        assert_eq!(good.error, None);
        assert_eq!(good.available.as_deref(), Some("0.2.0"));
        assert_eq!(good.result.as_deref(), Some("0.2.0 is available."));
    }

    #[test]
    fn a_check_keeps_the_mode_and_the_skip() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.set_update_mode(UpdateMode::Off).unwrap();
        store.set_update_skip(Some("0.2.0")).unwrap();
        store
            .record_update_check(&UpdateCheck {
                at: 1,
                result: "Up to date.".into(),
                error: None,
                available: None,
            })
            .unwrap();
        let state = store.update_state().unwrap();
        assert_eq!(state.mode, Some(UpdateMode::Off));
        assert_eq!(state.skip.as_deref(), Some("0.2.0"));
        store.set_update_skip(None).unwrap();
        assert_eq!(store.update_state().unwrap().skip, None);
    }

    #[test]
    fn a_phase_is_kept_and_changed_only_from_what_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let trial = UpdatePhase::Trial {
            version: "0.2.0".into(),
        };
        let done = UpdatePhase::Done {
            version: "0.2.0".into(),
        };
        assert!(!store.change_update_phase(&trial, &done).unwrap(), "no row");
        store.set_update_phase(&trial).unwrap();
        assert_eq!(store.update_state().unwrap().phase, trial);
        assert!(store.change_update_phase(&trial, &done).unwrap());
        assert!(
            !store
                .change_update_phase(&trial, &UpdatePhase::Idle)
                .unwrap(),
            "it was not on trial any more"
        );
        assert_eq!(store.update_state().unwrap().phase, done);
    }

    #[test]
    fn a_request_is_taken_once_and_leaves_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store.set_update_mode(UpdateMode::Notify).unwrap();
        assert!(!store.take_update_request().unwrap());
        store.request_update(5).unwrap();
        assert_eq!(store.update_state().unwrap().requested_at, Some(5));
        assert!(store.take_update_request().unwrap());
        assert!(!store.take_update_request().unwrap(), "taken once");
        let state = store.update_state().unwrap();
        assert_eq!(state.requested_at, None);
        assert_eq!(state.mode, Some(UpdateMode::Notify));
        assert_eq!(
            state.phase,
            UpdatePhase::Checking,
            "the phase moves with the request"
        );
        // An update that is going keeps its phase.
        let waiting = UpdatePhase::Waiting {
            version: "0.2.0".into(),
        };
        store.set_update_phase(&waiting).unwrap();
        store.request_update(6).unwrap();
        assert!(store.take_update_request().unwrap());
        assert_eq!(store.update_state().unwrap().phase, waiting);
    }

    #[test]
    fn the_mode_has_one_set_of_words() {
        for (word, mode) in [
            ("off", UpdateMode::Off),
            ("notify", UpdateMode::Notify),
            ("auto", UpdateMode::Auto),
        ] {
            assert_eq!(mode.as_str(), word);
            assert_eq!(UpdateMode::parse(word), Some(mode));
        }
        assert_eq!(UpdateMode::parse("automatic"), None);
    }
}
