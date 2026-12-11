//! How an install updates itself, as clients see it (`plan/10` §6): the owner's mode, the phase
//! of an update, and the status `update.status` answers and `update.changed` carries.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// The version this program reports (`--version`, `/api/health`, `auth.login`, the updater's own
/// version). It is the package version, always, except in a program built for the end-to-end run of
/// updating (`scripts/test-update.sh`), where the feature `test-version` lets that program say
/// another one. A release build never has the feature (`scripts/check-release-features.sh`).
pub fn version() -> &'static str {
    #[cfg(feature = "test-version")]
    if let Some(version) = TEST_VERSION.get() {
        return version;
    }
    env!("CARGO_PKG_VERSION")
}

#[cfg(feature = "test-version")]
static TEST_VERSION: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Only with the feature `test-version`: the version this program reports from now on. Call once,
/// at the start of `main`.
#[cfg(feature = "test-version")]
pub fn set_test_version(version: &str) {
    let _ = TEST_VERSION.set(version.to_owned());
}

/// How the install updates itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum UpdateMode {
    /// Only when the owner asks.
    Off,
    /// Checks every day; installs only when the owner presses Update.
    Notify,
    /// Checks every day and installs by itself.
    Auto,
}

impl UpdateMode {
    pub fn as_str(self) -> &'static str {
        match self {
            UpdateMode::Off => "off",
            UpdateMode::Notify => "notify",
            UpdateMode::Auto => "auto",
        }
    }

    pub fn parse(word: &str) -> Option<UpdateMode> {
        match word {
            "off" => Some(UpdateMode::Off),
            "notify" => Some(UpdateMode::Notify),
            "auto" => Some(UpdateMode::Auto),
            _ => None,
        }
    }
}

/// What an update is doing. Kept as text in `update_state.phase` (`UpdatePhase::to_text`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "state", rename_all = "snake_case")]
#[ts(export)]
pub enum UpdatePhase {
    /// Nothing is going on.
    Idle,
    /// Asking the site for a release.
    Checking,
    /// Downloading and checking this version. In automatic mode it stays here while it looks for
    /// a moment with no run going: nothing is held yet.
    Downloading { version: String },
    /// Downloaded; new runs are held, and the update waits for the runs going to end.
    Waiting { version: String },
    /// Downloaded and checked and no run was going. Milestone 4 stopped here; since milestone 5 the
    /// server goes on to `Restarting`, and only a database an older server left says `ready`.
    Ready { version: String },
    /// The helper was started (`plan/10` §4): the server holds new runs until its process stops,
    /// and the helper stops it, copies the data, swaps the program and starts the new one.
    Restarting { version: String },
    /// The new program started and is on trial: it starts no run until the update is `Done`.
    Trial { version: String },
    /// The trial is over.
    Done { version: String },
}

impl UpdatePhase {
    /// Whether the server is working on an update: it is `Checking`, `Downloading` or `Waiting`.
    pub fn is_going(&self) -> bool {
        matches!(
            self,
            UpdatePhase::Checking | UpdatePhase::Downloading { .. } | UpdatePhase::Waiting { .. }
        )
    }

    /// Whether an update is in the helper's hands or on trial: it has not ended yet. `Checking`,
    /// `Downloading` and `Waiting` are the server's own steps ([`is_going`](Self::is_going)).
    pub fn is_in_progress(&self) -> bool {
        self.is_going()
            || matches!(
                self,
                UpdatePhase::Restarting { .. } | UpdatePhase::Trial { .. }
            )
    }

    /// The text kept in the database: `idle`, `checking`, or `<name>: <version>`.
    pub fn to_text(&self) -> String {
        match self {
            UpdatePhase::Idle => "idle".to_owned(),
            UpdatePhase::Checking => "checking".to_owned(),
            UpdatePhase::Downloading { version } => format!("downloading: {version}"),
            UpdatePhase::Waiting { version } => format!("waiting: {version}"),
            UpdatePhase::Ready { version } => format!("ready: {version}"),
            UpdatePhase::Restarting { version } => format!("restarting: {version}"),
            UpdatePhase::Trial { version } => format!("trial: {version}"),
            UpdatePhase::Done { version } => format!("done: {version}"),
        }
    }

    /// The reverse of [`to_text`](Self::to_text). `None` for words this program does not know.
    pub fn from_text(text: &str) -> Option<UpdatePhase> {
        match text.trim() {
            "idle" => return Some(UpdatePhase::Idle),
            "checking" => return Some(UpdatePhase::Checking),
            // The helper may write a bare `done`.
            "done" => {
                return Some(UpdatePhase::Done {
                    version: String::new(),
                });
            }
            _ => {}
        }
        let (name, version) = text.split_once(':')?;
        let version = version.trim().to_owned();
        match name.trim() {
            "downloading" => Some(UpdatePhase::Downloading { version }),
            "waiting" => Some(UpdatePhase::Waiting { version }),
            "ready" => Some(UpdatePhase::Ready { version }),
            "restarting" => Some(UpdatePhase::Restarting { version }),
            "trial" => Some(UpdatePhase::Trial { version }),
            "done" => Some(UpdatePhase::Done { version }),
            _ => None,
        }
    }
}

/// One release's verified changelog entry (`plan/37` §5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ReleaseNoteEntry {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub notes: String,
}

/// `update.status`, and what the other `update.*` methods answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct UpdateStatus {
    pub mode: UpdateMode,
    /// The version of the program that runs.
    pub running: String,
    /// A later release whose signed statement verified, when one was found and is not skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available: Option<String>,
    /// Verified release notes for the available update (`running < v <= available`), if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_notes: Option<Vec<ReleaseNoteEntry>>,
    /// Verified release notes for the update that installed `running`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_notes: Option<Vec<ReleaseNoteEntry>>,
    /// True when `installed_notes` is non-empty and the owner has not dismissed this version's
    /// "What's new" banner yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whats_new_unseen: Option<bool>,
    pub phase: UpdatePhase,
    /// How many runs (and agent tool installs) are still going while an update waits for them.
    /// Only counted while the phase is `waiting`; 0 in every other phase. New runs and installs
    /// are held from `waiting` (once the update holds them) through `restarting`, until the
    /// program is replaced, and through the trial of the new version after it.
    pub runs_going: u32,
    /// When the last check ended (ms since the epoch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    /// The last check's words, such as "Up to date.".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    /// Why checks fail, said only after a week without a good answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// When the update that `result` tells about ended (ms since the epoch): it finished, went
    /// back or did not finish. Absent for any other result, and on a computer that does not
    /// record it (an older zerohead). Optional, so `API_LEVEL` did not change for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    /// More words about the phase, when it needs them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// False for a build from source, a folder this user cannot change, or a server the service
    /// does not run; `why_not` says which.
    pub can_update: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why_not: Option<String>,
}

/// `update.set_mode`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateSetModeParams {
    pub mode: UpdateMode,
}

/// `update.dismiss_notes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct UpdateDismissNotesParams {
    pub version: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phase_survives_the_database_text() {
        let version = "0.2.0".to_owned();
        for phase in [
            UpdatePhase::Idle,
            UpdatePhase::Checking,
            UpdatePhase::Downloading {
                version: version.clone(),
            },
            UpdatePhase::Waiting {
                version: version.clone(),
            },
            UpdatePhase::Ready {
                version: version.clone(),
            },
            UpdatePhase::Restarting {
                version: version.clone(),
            },
            UpdatePhase::Trial {
                version: version.clone(),
            },
            UpdatePhase::Done {
                version: version.clone(),
            },
        ] {
            assert_eq!(UpdatePhase::from_text(&phase.to_text()), Some(phase));
        }
        assert_eq!(
            UpdatePhase::from_text("trial:0.2.0"),
            Some(UpdatePhase::Trial { version })
        );
        assert_eq!(UpdatePhase::from_text("swapping: 1"), None);
    }
}
