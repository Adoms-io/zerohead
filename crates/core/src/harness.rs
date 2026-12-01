//! Agent harnesses: the vendors' command-line agents (Claude Code, Codex, Cursor, OpenCode, Pi)
//! as the owner sees them on this computer. A harness is installed and connected on purpose, and
//! only a connected one runs agents (`plan/05` §3, `harness.*`).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::model::AdapterKind;

/// What zerohead recorded when the owner connected a harness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessConnection {
    pub harness: AdapterKind,
    /// The program that was checked. Runs start this file unless the agent names its own `command`.
    pub path: String,
    /// What the program said to `--version`.
    pub version: String,
    pub connected_at: i64,
    /// The settings file zerohead added its entry to, when the harness has one. Disconnect
    /// removes that entry and nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_file: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum HarnessState {
    /// The program was not found on this computer.
    NotInstalled,
    /// Found, but the owner has not connected it. No agent runs through it.
    NotConnected,
    Connected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum SignIn {
    SignedIn,
    NotSignedIn,
    /// The harness has no way to say without a model run, or it did not say.
    Unknown,
}

/// What the last check of a harness found. A check runs the program's `--version` and, where the
/// harness has one, its sign-in status command. It never sends a prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessCheck {
    /// `None` when the program did not run.
    pub version: Option<String>,
    pub sign_in: SignIn,
    /// A short line from the program or about it, for the owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Why the program could not be used, when it could not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
    pub checked_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum InstallState {
    Running,
    Succeeded,
    Failed,
}

/// One install, from the owner pressing Install until it ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessInstallRun {
    pub state: InstallState,
    /// The last lines the installer printed, secrets and all that the vendor's script prints.
    pub output: Vec<String>,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<i64>,
    /// What went wrong and what to do, in words, when `state` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How a harness is installed, as shown before anything runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessInstall {
    /// Whether zerohead can run the installer on this computer.
    pub supported: bool,
    /// The exact command zerohead runs. It is the vendor's own installer.
    pub command: String,
    /// The vendor's page for it.
    pub vendor_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<HarnessInstallRun>,
}

/// One row of the Agent tools list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct HarnessInfo {
    pub harness: AdapterKind,
    /// "Claude Code"
    pub label: String,
    /// The program's name: `claude`.
    pub program: String,
    pub state: HarnessState,
    /// Where the program is: the connected one's recorded path, else the one found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The recorded version for a connected harness, else the last check's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_at: Option<i64>,
    /// The settings file that holds zerohead's entry, when Connect added one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_file: Option<String>,
    /// The last check this server made, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<HarnessCheck>,
    /// Connected, but the program is no longer where it was.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable, type = "boolean")]
    pub missing: bool,
    pub install: HarnessInstall,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_on_the_wire() {
        assert_eq!(
            crate::enum_str(&HarnessState::NotConnected),
            "not_connected"
        );
        assert_eq!(crate::enum_str(&SignIn::NotSignedIn), "not_signed_in");
        assert_eq!(crate::enum_str(&InstallState::Running), "running");
    }
}
