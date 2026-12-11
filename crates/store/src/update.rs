//! The install's update settings and state (`plan/10` §6): the owner's mode, the last check and
//! what it found, a version to skip and the phase of an update. Install-wide: the program is one
//! per computer.

use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};

use crate::instance::Store;
use crate::{Result, StoreError};

pub use zerohead_core::{ReleaseNoteEntry, UpdateMode, UpdatePhase};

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
    /// When the update the words in `result` are about ended (ms): it finished, went back or did
    /// not finish. `None` for every other result (a check, a refusal) and for an update an older
    /// zerohead recorded.
    pub finished_at: Option<i64>,
    /// Verified release notes for `available` (`plan/37`).
    pub available_notes: Option<Vec<ReleaseNoteEntry>>,
    /// Verified release notes for the update that installed the running version (`plan/37`).
    pub installed_notes: Option<Vec<ReleaseNoteEntry>>,
    /// Last version whose "What's new" banner was dismissed (`plan/37`).
    pub seen_notes_version: Option<String>,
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
            finished_at: None,
            available_notes: None,
            installed_notes: None,
            seen_notes_version: None,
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
    /// Verified release notes for `available`, or `None` to clear.
    pub available_notes: Option<Vec<ReleaseNoteEntry>>,
}

fn parse_notes(json: Option<String>) -> Option<Vec<ReleaseNoteEntry>> {
    json.and_then(|s| serde_json::from_str::<Vec<ReleaseNoteEntry>>(&s).ok())
        .filter(|v| !v.is_empty())
}

fn serialize_notes(notes: &[ReleaseNoteEntry]) -> Option<String> {
    if notes.is_empty() {
        None
    } else {
        serde_json::to_string(notes).ok()
    }
}

impl Store {
    pub fn update_state(&self) -> Result<UpdateState> {
        let row = self
            .conn()
            .query_row(
                "SELECT mode, checked_at, checked_ok_at, result, error, available, skip, phase,
                        requested_at, finished_at, available_notes, installed_notes,
                        seen_notes_version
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
                        row.get::<_, Option<i64>>(9)?,
                        row.get::<_, Option<String>>(10)?,
                        row.get::<_, Option<String>>(11)?,
                        row.get::<_, Option<String>>(12)?,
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
            finished_at,
            available_notes,
            installed_notes,
            seen_notes_version,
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
            finished_at,
            available_notes: parse_notes(available_notes),
            installed_notes: parse_notes(installed_notes),
            seen_notes_version,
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
        let available_notes = check.available_notes.as_deref().and_then(serialize_notes);
        self.conn().execute(
            "INSERT INTO update_state
                 (id, checked_at, checked_ok_at, result, error, available, available_notes)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (id) DO UPDATE SET
                 checked_at = excluded.checked_at,
                 checked_ok_at = COALESCE(excluded.checked_ok_at, update_state.checked_ok_at),
                 result = excluded.result,
                 error = excluded.error,
                 available = excluded.available,
                 available_notes = excluded.available_notes,
                 finished_at = NULL",
            params![
                check.at,
                ok_at,
                check.result,
                check.error,
                check.available,
                available_notes
            ],
        )?;
        Ok(())
    }

    /// Says in words how the last request ended, without touching the last check's time or what
    /// it found. `error` is set when it ended badly. It is not the end of an update, so the time
    /// of the last one is forgotten with its words ([`set_update_end`](Self::set_update_end)).
    pub fn set_update_result(&self, result: &str, error: Option<&str>) -> Result<()> {
        self.conn().execute(
            "INSERT INTO update_state (id, result, error) VALUES (1, ?1, ?2)
             ON CONFLICT (id) DO UPDATE SET
                 result = excluded.result, error = excluded.error, finished_at = NULL",
            params![result, error],
        )?;
        Ok(())
    }

    /// Says in words how an update ended, and when (ms since the epoch).
    pub fn set_update_end(&self, result: &str, error: Option<&str>, at: i64) -> Result<()> {
        self.conn().execute(
            "INSERT INTO update_state (id, result, error, finished_at) VALUES (1, ?1, ?2, ?3)
             ON CONFLICT (id) DO UPDATE SET
                 result = excluded.result, error = excluded.error,
                 finished_at = excluded.finished_at",
            params![result, error, at],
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

    /// Ends a phase with the words of how the update ended and when, in one step and only when the
    /// phase is still `expected` (the trial's cap: the helper may have written its own end). `true`
    /// when it changed. When moving to `Done`, promotes `available_notes` into `installed_notes`.
    pub fn end_update_phase(
        &self,
        expected: &UpdatePhase,
        to: &UpdatePhase,
        result: &str,
        at: i64,
    ) -> Result<bool> {
        let is_done = matches!(to, UpdatePhase::Done { .. });
        let changed = self.conn().execute(
            "UPDATE update_state SET
                 phase = ?2,
                 result = ?3,
                 error = NULL,
                 finished_at = ?4,
                 available = CASE WHEN ?5 THEN NULL ELSE available END,
                 installed_notes = CASE
                     WHEN ?5 AND available_notes IS NOT NULL THEN available_notes
                     ELSE installed_notes
                 END,
                 available_notes = CASE WHEN ?5 THEN NULL ELSE available_notes END
             WHERE id = 1 AND phase = ?1",
            params![expected.to_text(), to.to_text(), result, at, is_done],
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

    /// Records the last version whose "What's new" banner was dismissed (`plan/37`).
    pub fn dismiss_update_notes(&self, version: &str) -> Result<()> {
        self.conn().execute(
            "INSERT INTO update_state (id, seen_notes_version) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET seen_notes_version = excluded.seen_notes_version",
            [version],
        )?;
        Ok(())
    }

    /// Stores verified installed notes after an in-process CLI update (`plan/37`).
    pub fn set_installed_update_notes(&self, notes: &[ReleaseNoteEntry]) -> Result<()> {
        let json = serialize_notes(notes);
        self.conn().execute(
            "INSERT INTO update_state (id, available_notes, installed_notes) VALUES (1, NULL, ?1)
             ON CONFLICT (id) DO UPDATE SET
                 available_notes = NULL,
                 installed_notes = excluded.installed_notes",
            [json],
        )?;
        Ok(())
    }
}

/// What the update helper writes about how an update went (`plan/10` §4).
pub struct HelperOutcome<'a> {
    pub phase: &'a UpdatePhase,
    /// The words of how it ended (`result`), and whether they say it ended badly (`error`).
    pub words: Option<(&'a str, bool)>,
    /// A version not to be tried again until a later one appears.
    pub skip: Option<&'a str>,
}

/// Writes `update_state` as the helper does, **without** the schema check `Store::open` makes. The
/// helper is the old program, and the database it writes to may already be the new version's, which
/// `Store::open` refuses ("written by a newer zerohead"). It touches only these columns of the
/// row, which every version since the finish date keeps: `phase`, `result`, `error`, `available`,
/// `skip` and `finished_at`. A release
/// that changes them must say how an update goes (`plan/10` §4).
pub fn write_update_outcome(home: &Path, outcome: &HelperOutcome<'_>) -> Result<()> {
    let conn = rusqlite::Connection::open(home.join("instance.sqlite"))?;
    conn.busy_timeout(std::time::Duration::from_secs(10))?;
    let (result, error) = match outcome.words {
        Some((words, true)) => (Some(words), Some(words)),
        Some((words, false)) => (Some(words), None),
        None => (None, None),
    };
    // Words say how an update ended, so they say when.
    let finished_at = result.map(|_| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as i64)
    });
    let is_done = matches!(outcome.phase, UpdatePhase::Done { .. });
    conn.execute(
        "INSERT INTO update_state (id, phase, result, error, skip, finished_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (id) DO UPDATE SET
             finished_at = COALESCE(excluded.finished_at, update_state.finished_at),
             phase = excluded.phase,
             result = COALESCE(excluded.result, update_state.result),
             error = CASE WHEN excluded.result IS NULL THEN update_state.error ELSE excluded.error END,
             available = CASE WHEN excluded.result IS NULL THEN update_state.available ELSE NULL END,
             installed_notes = CASE
                 WHEN ?6 AND update_state.available_notes IS NOT NULL THEN update_state.available_notes
                 ELSE update_state.installed_notes
             END,
             available_notes = CASE
                 WHEN ?6 OR excluded.result IS NOT NULL THEN NULL
                 ELSE update_state.available_notes
             END,
             skip = COALESCE(excluded.skip, update_state.skip)",
        params![
            outcome.phase.to_text(),
            result,
            error,
            outcome.skip,
            finished_at,
            is_done
        ],
    )?;
    Ok(())
}

/// Where an update keeps the copy of the databases it made before the swap: `updates/<old
/// version>/` in the data folder (`plan/10` §4, step 2).
pub fn data_copy_dir(home: &Path, old_version: &str) -> PathBuf {
    home.join("updates").join(old_version)
}

/// The databases an update copies and restores, as paths relative to the data folder:
/// `instance.sqlite` and each `companies/<id>/company.sqlite`. Memory repositories, run logs and
/// `memory-index.sqlite` are not among them: no migration touches them.
fn data_files(home: &Path) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if home.join("instance.sqlite").is_file() {
        files.push(PathBuf::from("instance.sqlite"));
    }
    let companies = home.join("companies");
    if companies.is_dir() {
        let mut ids: Vec<_> = std::fs::read_dir(&companies)?
            .collect::<std::io::Result<Vec<_>>>()?
            .into_iter()
            .map(|entry| entry.file_name())
            .collect();
        ids.sort();
        for id in ids {
            let file = Path::new("companies").join(&id).join("company.sqlite");
            if home.join(&file).is_file() {
                files.push(file);
            }
        }
    }
    Ok(files)
}

/// Copies every database of the data folder into `copy` with SQLite's backup API, so each copy is
/// whole and consistent whatever state its journal was in. The server is stopped, so nothing
/// writes; an older copy of the same folder is replaced. Returns what was copied.
pub fn copy_data(home: &Path, copy: &Path) -> Result<Vec<PathBuf>> {
    match std::fs::remove_dir_all(copy) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let files = data_files(home)?;
    for file in &files {
        let to = copy.join(file);
        std::fs::create_dir_all(to.parent().expect("a file in a folder"))?;
        let from = rusqlite::Connection::open(home.join(file))?;
        let mut into = rusqlite::Connection::open(&to)?;
        let backup = rusqlite::backup::Backup::new(&from, &mut into)?;
        backup.run_to_completion(256, std::time::Duration::ZERO, None)?;
    }
    Ok(files)
}

/// Puts the databases of `copy` back (the server is stopped): each one's `-wal` and `-shm`
/// files, which belong to the database that is being replaced, are deleted first, then the copy
/// is written beside it and renamed over it. Returns what was put back.
pub fn restore_data(copy: &Path, home: &Path) -> Result<Vec<PathBuf>> {
    let files = data_files(copy)?;
    for file in &files {
        let target = home.join(file);
        let side = |suffix: &str| {
            let mut name = target.file_name().expect("a file name").to_owned();
            name.push(suffix);
            target.with_file_name(name)
        };
        for stale in [side("-wal"), side("-shm")] {
            match std::fs::remove_file(&stale) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        let partial = side(".restoring");
        std::fs::copy(copy.join(file), &partial)?;
        std::fs::rename(&partial, &target)?;
    }
    Ok(files)
}

/// Deletes every older copy in `updates/`, keeping only `keep` (the last one made).
pub fn prune_data_copies(home: &Path, keep: &str) -> Result<()> {
    let updates = home.join("updates");
    let Ok(entries) = std::fs::read_dir(&updates) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        if entry.file_name() != keep {
            let path = entry.path();
            if path.is_dir() {
                std::fs::remove_dir_all(path)?;
            } else {
                std::fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(path: &Path) -> Vec<String> {
        let conn = rusqlite::Connection::open(path).unwrap();
        let mut stmt = conn.prepare("SELECT v FROM t ORDER BY v").unwrap();
        stmt.query_map([], |row| row.get(0))
            .unwrap()
            .map(std::result::Result::unwrap)
            .collect()
    }

    fn database(path: &Path, rows: &[&str]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.execute_batch("CREATE TABLE IF NOT EXISTS t (v TEXT)")
            .unwrap();
        for row in rows {
            conn.execute("INSERT INTO t VALUES (?1)", [row]).unwrap();
        }
    }

    #[test]
    fn the_helper_writes_the_phase_and_the_words_even_when_the_schema_is_newer() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::open(home.path()).unwrap();
        store.set_update_mode(UpdateMode::Notify).unwrap();
        store
            .set_update_phase(&UpdatePhase::Restarting {
                version: "0.2.0".into(),
            })
            .unwrap();
        drop(store);
        // The new version migrated the database: `Store::open` of this one refuses it now.
        rusqlite::Connection::open(home.path().join("instance.sqlite"))
            .unwrap()
            .pragma_update(None, "user_version", 9999)
            .unwrap();
        assert!(Store::open(home.path()).is_err());

        let done = UpdatePhase::Done {
            version: "0.2.0".into(),
        };
        write_update_outcome(
            home.path(),
            &HelperOutcome {
                phase: &done,
                words: Some(("Updated to 0.2.0.", false)),
                skip: None,
            },
        )
        .unwrap();
        let conn = rusqlite::Connection::open(home.path().join("instance.sqlite")).unwrap();
        let row: (String, String, Option<String>, String) = conn
            .query_row(
                "SELECT phase, result, error, mode FROM update_state",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            row,
            (
                "done: 0.2.0".into(),
                "Updated to 0.2.0.".into(),
                None,
                "notify".into()
            )
        );
        // A bad ending says so, and skips the version.
        write_update_outcome(
            home.path(),
            &HelperOutcome {
                phase: &UpdatePhase::Idle,
                words: Some(("0.2.0 did not start, so zerohead went back to 0.1.4.", true)),
                skip: Some("0.2.0"),
            },
        )
        .unwrap();
        let row: (String, Option<String>, Option<String>) = conn
            .query_row("SELECT phase, error, skip FROM update_state", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!(
            row,
            (
                "idle".into(),
                Some("0.2.0 did not start, so zerohead went back to 0.1.4.".into()),
                Some("0.2.0".into())
            )
        );
    }

    fn finished_at(store: &Store) -> Option<i64> {
        store.update_state().unwrap().finished_at
    }

    #[test]
    fn the_time_an_update_ended_is_written_with_its_words_and_forgotten_with_them() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::open(home.path()).unwrap();
        assert_eq!(finished_at(&store), None);
        // The helper: every outcome that has words says when.
        let before = now_ms();
        let done = UpdatePhase::Done {
            version: "0.2.0".into(),
        };
        write_update_outcome(
            home.path(),
            &HelperOutcome {
                phase: &UpdatePhase::Trial {
                    version: "0.2.0".into(),
                },
                words: None,
                skip: None,
            },
        )
        .unwrap();
        assert_eq!(
            finished_at(&store),
            None,
            "a phase with no words ends nothing"
        );
        for (phase, words) in [
            (&done, ("Updated to 0.2.0.", false)),
            (
                &UpdatePhase::Idle,
                ("0.2.0 did not start, so zerohead went back to 0.1.4.", true),
            ),
        ] {
            store.record_update_check(&check(1, "Up to date.")).unwrap();
            assert_eq!(finished_at(&store), None);
            write_update_outcome(
                home.path(),
                &HelperOutcome {
                    phase,
                    words: Some(words),
                    skip: None,
                },
            )
            .unwrap();
            let at = finished_at(&store).expect("the helper says when it ended");
            assert!(at >= before && at <= now_ms(), "{at}");
        }
        // The server's own ends (the update did not finish) say it too.
        store
            .set_update_end(
                "The update to 0.2.0 did not finish.",
                Some("The update to 0.2.0 did not finish."),
                42,
            )
            .unwrap();
        assert_eq!(finished_at(&store), Some(42));
        assert_eq!(
            store.update_state().unwrap().error.as_deref(),
            Some("The update to 0.2.0 did not finish.")
        );
        // Whatever else is said afterwards is not about that update: a check, or a refusal.
        store
            .set_update_result("zerohead is updating.", None)
            .unwrap();
        assert_eq!(finished_at(&store), None);
        store.set_update_end("Updated to 0.3.0.", None, 7).unwrap();
        store.record_update_check(&check(9, "Up to date.")).unwrap();
        assert_eq!(finished_at(&store), None);
    }

    #[test]
    fn the_trials_cap_ends_it_with_its_words_in_one_step_and_only_while_on_trial() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::open(home.path()).unwrap();
        let trial = UpdatePhase::Trial {
            version: "0.2.0".into(),
        };
        let done = UpdatePhase::Done {
            version: "0.2.0".into(),
        };
        store.set_update_phase(&trial).unwrap();
        assert!(
            store
                .end_update_phase(&trial, &done, "Updated to 0.2.0.", 42)
                .unwrap()
        );
        let state = store.update_state().unwrap();
        assert_eq!(state.phase, done);
        assert_eq!(state.result.as_deref(), Some("Updated to 0.2.0."));
        assert_eq!(state.error, None);
        assert_eq!(state.finished_at, Some(42));
        // The helper went back first: its words stay.
        let words = "0.2.0 did not start, so zerohead went back to 0.1.4.";
        store.set_update_phase(&UpdatePhase::Idle).unwrap();
        store.set_update_end(words, Some(words), 7).unwrap();
        assert!(
            !store
                .end_update_phase(&trial, &done, "Updated to 0.2.0.", 42)
                .unwrap()
        );
        let state = store.update_state().unwrap();
        assert_eq!(state.phase, UpdatePhase::Idle);
        assert_eq!(state.result.as_deref(), Some(words));
        assert_eq!(state.finished_at, Some(7));
    }

    fn check(at: i64, result: &str) -> UpdateCheck {
        UpdateCheck {
            at,
            result: result.into(),
            error: None,
            available: None,
            available_notes: None,
        }
    }

    fn now_ms() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
    }

    #[test]
    fn the_install_and_every_company_database_is_copied_and_put_back() {
        let home = tempfile::tempdir().unwrap();
        let (instance, one, two) = (
            home.path().join("instance.sqlite"),
            home.path().join("companies/a/company.sqlite"),
            home.path().join("companies/b/company.sqlite"),
        );
        database(&instance, &["i1"]);
        database(&one, &["a1", "a2"]);
        database(&two, &["b1"]);
        // A memory repository and a run log are not copied.
        std::fs::write(home.path().join("companies/a/notes.md"), "x").unwrap();
        let copy = data_copy_dir(home.path(), "0.1.4");
        assert_eq!(copy, home.path().join("updates/0.1.4"));
        let copied = copy_data(home.path(), &copy).unwrap();
        assert_eq!(
            copied,
            [
                PathBuf::from("instance.sqlite"),
                PathBuf::from("companies/a/company.sqlite"),
                PathBuf::from("companies/b/company.sqlite"),
            ]
        );
        assert_eq!(rows(&copy.join("companies/a/company.sqlite")), ["a1", "a2"]);
        assert!(!copy.join("companies/a/notes.md").exists());

        // What the new version does to them, with its -wal and -shm beside them.
        database(&instance, &["i2"]);
        database(&one, &["a3"]);
        std::fs::remove_file(&two).unwrap();
        database(&two, &["changed"]);
        let wal = home.path().join("instance.sqlite-wal");
        std::fs::write(&wal, "stale journal").unwrap();
        std::fs::write(home.path().join("instance.sqlite-shm"), "stale").unwrap();

        let back = restore_data(&copy, home.path()).unwrap();
        assert_eq!(back.len(), 3);
        assert_eq!(rows(&instance), ["i1"]);
        assert_eq!(rows(&one), ["a1", "a2"]);
        assert_eq!(rows(&two), ["b1"]);
        assert!(!wal.exists() && !home.path().join("instance.sqlite-shm").exists());
        assert!(std::fs::read_dir(home.path()).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .contains("restoring")
        }));
    }

    #[test]
    fn only_the_last_copy_is_kept_and_a_second_copy_of_one_version_replaces_the_first() {
        let home = tempfile::tempdir().unwrap();
        database(&home.path().join("instance.sqlite"), &["x"]);
        for old in ["0.1.3", "0.1.4"] {
            copy_data(home.path(), &data_copy_dir(home.path(), old)).unwrap();
        }
        prune_data_copies(home.path(), "0.1.4").unwrap();
        let kept: Vec<_> = std::fs::read_dir(home.path().join("updates"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(kept, ["0.1.4"]);
        // The same version again: whatever an earlier try left is gone, the new copy is whole.
        let copy = data_copy_dir(home.path(), "0.1.4");
        std::fs::write(copy.join("stray"), "x").unwrap();
        copy_data(home.path(), &copy).unwrap();
        assert!(!copy.join("stray").exists());
        assert_eq!(rows(&copy.join("instance.sqlite")), ["x"]);
    }

    #[test]
    fn a_folder_with_no_databases_copies_nothing() {
        let home = tempfile::tempdir().unwrap();
        let copy = home.path().join("updates/0.1.4");
        assert!(copy_data(home.path(), &copy).unwrap().is_empty());
    }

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
                available_notes: None,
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
                available_notes: None,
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
                available_notes: None,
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

    #[test]
    fn release_notes_round_trip_promote_on_done_and_dismiss() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let notes = vec![ReleaseNoteEntry {
            version: "0.15.0".into(),
            date: Some("2026-12-11".into()),
            notes: "### Added\n- Changelog.".into(),
        }];
        store
            .record_update_check(&UpdateCheck {
                at: 100,
                result: "0.15.0 is available.".into(),
                error: None,
                available: Some("0.15.0".into()),
                available_notes: Some(notes.clone()),
            })
            .unwrap();
        let state = store.update_state().unwrap();
        assert_eq!(state.available_notes.as_deref(), Some(notes.as_slice()));
        assert_eq!(state.installed_notes, None);

        // Trial -> Done promotes available_notes to installed_notes and clears available_notes.
        let trial = UpdatePhase::Trial {
            version: "0.15.0".into(),
        };
        let done = UpdatePhase::Done {
            version: "0.15.0".into(),
        };
        store.set_update_phase(&trial).unwrap();
        assert!(
            store
                .end_update_phase(&trial, &done, "Updated to 0.15.0.", 200)
                .unwrap()
        );
        let state = store.update_state().unwrap();
        assert_eq!(state.available_notes, None);
        assert_eq!(state.installed_notes.as_deref(), Some(notes.as_slice()));

        // A subsequent UpToDate check clears available_notes without touching installed_notes.
        store
            .record_update_check(&check(300, "Up to date."))
            .unwrap();
        let state = store.update_state().unwrap();
        assert_eq!(state.installed_notes.as_deref(), Some(notes.as_slice()));

        // Dismiss records seen_notes_version.
        store.dismiss_update_notes("0.15.0").unwrap();
        assert_eq!(
            store.update_state().unwrap().seen_notes_version.as_deref(),
            Some("0.15.0")
        );

        // Helper write_update_outcome on Done also promotes available_notes -> installed_notes.
        let next = vec![ReleaseNoteEntry {
            version: "0.16.0".into(),
            date: None,
            notes: "### Fixed\n- Helper.".into(),
        }];
        store
            .record_update_check(&UpdateCheck {
                at: 400,
                result: "0.16.0 is available.".into(),
                error: None,
                available: Some("0.16.0".into()),
                available_notes: Some(next.clone()),
            })
            .unwrap();
        write_update_outcome(
            dir.path(),
            &HelperOutcome {
                phase: &UpdatePhase::Done {
                    version: "0.16.0".into(),
                },
                words: Some(("Updated to 0.16.0.", false)),
                skip: None,
            },
        )
        .unwrap();
        let state = store.update_state().unwrap();
        assert_eq!(state.available_notes, None);
        assert_eq!(state.installed_notes.as_deref(), Some(next.as_slice()));
    }
}
