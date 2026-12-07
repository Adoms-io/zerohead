//! Updates (`plan/10` §6, milestone 6b): the words for the state of an update, the calls
//! (`update.status`, `update.check`, `update.apply`, `update.set_mode`) and Home's line while new
//! runs are held. The screen is Settings → Updates (`settings.rs`, `settings_ui.rs`).
//!
//! The words are the app's. An update never needs the owner, so nothing here is amber. Only a
//! computer of API level 8 has any of this; below it nothing about updates is asked or shown.

use zerohead_core::rpc::Empty;
use zerohead_core::update::{UpdateMode, UpdatePhase, UpdateSetModeParams, UpdateStatus};

use crate::client::RpcClient;
use crate::state::ago_words;

/// From this level a computer has `update.*` (`UPDATE_API_LEVEL` in the app).
pub const UPDATE_API_LEVEL: u32 = 8;

/// What the terminal says when the computer stops answering while it swaps its program in.
pub const RESTARTING: &str = "Restarting to finish the update";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateCall {
    Load,
    Check,
    Apply,
    SetMode(UpdateMode),
}

pub async fn execute(client: &RpcClient, call: UpdateCall) -> Result<Box<UpdateStatus>, String> {
    let answer = match call {
        UpdateCall::Load => client.call("update.status", &Empty {}).await,
        UpdateCall::Check => client.call("update.check", &Empty {}).await,
        UpdateCall::Apply => client.call("update.apply", &Empty {}).await,
        UpdateCall::SetMode(mode) => {
            client
                .call("update.set_mode", &UpdateSetModeParams { mode })
                .await
        }
    };
    answer.map(Box::new).map_err(crate::format_tui_error)
}

/// Whether an update is going: it is not the owner's moment to check, change the mode or press
/// Update again (the computer refuses).
pub fn in_progress(status: &UpdateStatus) -> bool {
    status.phase.is_in_progress()
}

pub fn mode_words(mode: UpdateMode) -> &'static str {
    match mode {
        UpdateMode::Off => "Off",
        UpdateMode::Notify => "Notify",
        UpdateMode::Auto => "Automatic",
    }
}

pub fn mode_help(mode: UpdateMode) -> &'static str {
    match mode {
        UpdateMode::Off => "Checks and updates only when you ask.",
        UpdateMode::Notify => "Checks every day; updates only when you press Update now.",
        UpdateMode::Auto => "Checks every day and updates by itself, between runs.",
    }
}

fn runs(n: u32) -> String {
    if n == 1 {
        "1 run".into()
    } else {
        format!("{n} runs")
    }
}

/// The one line of state: what an update is doing, or what the last check found.
pub fn state_line(status: &UpdateStatus, now_ms: i64) -> String {
    match &status.phase {
        UpdatePhase::Checking => "Checking for a new version.".into(),
        UpdatePhase::Downloading { version } => format!("Updating to {version}: downloading it."),
        UpdatePhase::Waiting { version } if status.runs_going > 0 => format!(
            "Updating to {version}: waiting for {} to end.",
            runs(status.runs_going)
        ),
        UpdatePhase::Waiting { version } => format!("Updating to {version}: getting ready."),
        UpdatePhase::Ready { version } => status
            .detail
            .clone()
            .unwrap_or_else(|| format!("{version} was downloaded and checked.")),
        UpdatePhase::Restarting { .. } => format!("{RESTARTING}."),
        UpdatePhase::Trial { version } => {
            format!("Updated to {version}. Checking that it runs.")
        }
        UpdatePhase::Done { version } if !version.is_empty() => format!("Updated to {version}."),
        UpdatePhase::Done { .. } | UpdatePhase::Idle => idle_line(status, now_ms),
    }
}

fn idle_line(status: &UpdateStatus, now_ms: i64) -> String {
    if let Some(version) = status.available.as_deref() {
        return format!("{version} is available.");
    }
    // What the last check or update said when it was not "Up to date": a version that went back
    // ("0.2.0 did not start, so zerohead went back to 0.1.4."), one that did not finish, a
    // release that was not signed, a site that could not be reached.
    if let Some(result) = status
        .result
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty() && *r != "Up to date.")
    {
        return result.to_owned();
    }
    match status.checked_at {
        Some(at) => format!("Up to date, checked {}.", ago_words(at, now_ms)),
        None => "Up to date.".into(),
    }
}

/// Home's line while new runs are held for an update (`plan/10` §5). Only the `waiting` phase
/// holds them.
pub fn holding_words(status: &UpdateStatus) -> Option<String> {
    if !matches!(status.phase, UpdatePhase::Waiting { .. }) {
        return None;
    }
    let mut words = String::from("Holding new runs to update zerohead.");
    match status.runs_going {
        0 => {}
        1 => words.push_str(" 1 run is still going."),
        n => words.push_str(&format!(" {n} runs are still going.")),
    }
    Some(words)
}

#[cfg(test)]
pub(crate) mod sample {
    use super::*;

    pub fn status() -> UpdateStatus {
        UpdateStatus {
            mode: UpdateMode::Notify,
            running: "0.1.4".into(),
            available: Some("0.2.0".into()),
            phase: UpdatePhase::Idle,
            runs_going: 0,
            checked_at: Some(1_000_000),
            result: Some("0.2.0 is available.".into()),
            last_error: None,
            detail: None,
            can_update: true,
            why_not: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000 + 2 * 3_600_000;

    fn with(change: impl FnOnce(&mut UpdateStatus)) -> UpdateStatus {
        let mut status = sample::status();
        change(&mut status);
        status
    }

    #[test]
    fn every_phase_has_its_words() {
        let up_to_date = with(|s| {
            s.available = None;
            s.result = Some("Up to date.".into());
        });
        assert_eq!(
            state_line(&up_to_date, NOW),
            "Up to date, checked 2 hours ago."
        );
        assert_eq!(state_line(&sample::status(), NOW), "0.2.0 is available.");
        let waiting = |n| {
            with(|s| {
                s.phase = UpdatePhase::Waiting {
                    version: "0.2.0".into(),
                };
                s.runs_going = n;
            })
        };
        assert_eq!(
            state_line(&waiting(1), NOW),
            "Updating to 0.2.0: waiting for 1 run to end."
        );
        assert_eq!(
            state_line(&waiting(3), NOW),
            "Updating to 0.2.0: waiting for 3 runs to end."
        );
        let restarting = with(|s| {
            s.phase = UpdatePhase::Restarting {
                version: "0.2.0".into(),
            }
        });
        assert_eq!(
            state_line(&restarting, NOW),
            "Restarting to finish the update."
        );
        let done = with(|s| {
            s.running = "0.2.0".into();
            s.available = None;
            s.phase = UpdatePhase::Done {
                version: "0.2.0".into(),
            };
        });
        assert_eq!(state_line(&done, NOW), "Updated to 0.2.0.");
        let went_back = with(|s| {
            s.available = None;
            s.result = Some("0.2.0 did not start, so zerohead went back to 0.1.4.".into());
        });
        assert_eq!(
            state_line(&went_back, NOW),
            "0.2.0 did not start, so zerohead went back to 0.1.4."
        );
        let unfinished = with(|s| {
            s.available = None;
            s.result = Some("The update to 0.2.0 did not finish.".into());
        });
        assert_eq!(
            state_line(&unfinished, NOW),
            "The update to 0.2.0 did not finish."
        );
    }

    #[test]
    fn only_the_waiting_phase_holds_runs() {
        let waiting = |n| {
            with(|s| {
                s.phase = UpdatePhase::Waiting {
                    version: "0.2.0".into(),
                };
                s.runs_going = n;
            })
        };
        assert_eq!(
            holding_words(&waiting(1)).as_deref(),
            Some("Holding new runs to update zerohead. 1 run is still going.")
        );
        assert_eq!(
            holding_words(&waiting(2)).as_deref(),
            Some("Holding new runs to update zerohead. 2 runs are still going.")
        );
        assert_eq!(
            holding_words(&waiting(0)).as_deref(),
            Some("Holding new runs to update zerohead.")
        );
        assert_eq!(holding_words(&sample::status()), None);
        let downloading = with(|s| {
            s.phase = UpdatePhase::Downloading {
                version: "0.2.0".into(),
            }
        });
        assert_eq!(holding_words(&downloading), None);
    }
}
