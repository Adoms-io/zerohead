//! Why a remembered computer cannot be reached, in words (`web/src/api/problems.ts`,
//! `RemoteProblemView.tsx`, `plan/08` §4.3). The local server closes a bound `/ws` with the code
//! of the failure; every code ends up here, so nothing is left to a spinner.

/// This app's level, and the lowest level a computer must have (`web/src/api/serverInfo.ts`).
pub const APP_LEVEL: u32 = 1;
pub const MIN_SERVER_API_LEVEL: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    ComputerOffline,
    ComputerReplaced,
    ComputerUnlinked,
    Refused,
    DeviceRemoved,
    Limit,
    KeyChanged,
    ServerOutdated,
    AppOutdated,
    PassRejected,
    Lagged,
    Restarting,
    Network,
    ServiceError,
    Protocol,
    /// This computer's own zerohead server cannot be reached.
    LocalUnreachable,
}

/// `Never` stops until the owner acts; the others may be tried again with `r`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    Never,
    Later,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub kind: ProblemKind,
    pub title: String,
    pub message: String,
    pub retry: Retry,
}

fn make(kind: ProblemKind, title: &str, message: &str, retry: Retry) -> Problem {
    Problem {
        kind,
        title: title.into(),
        message: message.into(),
        retry,
    }
}

pub fn problem_of(kind: ProblemKind) -> Problem {
    use ProblemKind::*;
    match kind {
        ComputerOffline => make(
            kind,
            "Your computer is offline",
            "zerohead is not connected to Connect on that computer. Check that the computer is on, awake and online, and that zerohead is running.",
            Retry::Later,
        ),
        ComputerReplaced => make(
            kind,
            "The computer's connection was replaced",
            "The computer opened a newer connection to Connect, so the old one was closed.",
            Retry::Later,
        ),
        ComputerUnlinked => make(
            kind,
            "This computer was unlinked",
            "It is no longer linked to your account, so it cannot be reached from here. Link it again on the computer with zerohead connect, or pick another computer.",
            Retry::Never,
        ),
        Refused => make(
            kind,
            "This device was refused by the computer",
            "The computer turned this device away: it was refused or revoked in zerohead's settings. It stays refused until you allow it again, from another device in Settings → Remote access, or on the computer with zerohead connect allow.",
            Retry::Never,
        ),
        DeviceRemoved => make(
            kind,
            "This device was removed from your account",
            "It has to be registered again before it can reach a computer.",
            Retry::Never,
        ),
        Limit => make(
            kind,
            "Too many connections",
            "Connect or the computer limited the connections. Wait a while and try again.",
            Retry::Later,
        ),
        KeyChanged => make(
            kind,
            "The computer's encryption key changed",
            "This device remembers a different key for this computer, so it did not connect. If you did not unlink and link the computer again, someone may be interfering.",
            Retry::Never,
        ),
        ServerOutdated => make(
            kind,
            "zerohead on the computer is too old",
            "This app needs a newer zerohead than the one on the computer. Update zerohead on the computer, restart it, then try again.",
            Retry::Never,
        ),
        AppOutdated => make(
            kind,
            "This app is too old",
            "The zerohead on that computer needs a newer version of this app. Update zerohead here.",
            Retry::Never,
        ),
        PassRejected => make(
            kind,
            "The computer did not take this device's pass",
            "Restart zerohead on the computer, and check that its clock is right (within a few seconds of the real time). Then try again.",
            Retry::Later,
        ),
        Lagged => make(
            kind,
            "Catching up",
            "The connection fell behind and was restarted. Try again to reload what you missed.",
            Retry::Later,
        ),
        Restarting => make(
            kind,
            "zerohead on the computer is stopping",
            "It may be restarting. Try again in a moment.",
            Retry::Later,
        ),
        Network => make(
            kind,
            "Connection lost",
            "The connection to Connect dropped.",
            Retry::Later,
        ),
        ServiceError => make(
            kind,
            "Connect had a problem",
            "The service answered with an error. Try again in a moment.",
            Retry::Later,
        ),
        Protocol => make(
            kind,
            "The encrypted session failed",
            "The session with the computer could not continue. Try again for a fresh one.",
            Retry::Later,
        ),
        LocalUnreachable => make(
            kind,
            "Cannot reach this computer's zerohead server",
            "Make sure zerohead serve is running.",
            Retry::Later,
        ),
    }
}

/// What a socket was closed with, as a problem. No close frame at all is a dropped network.
pub fn classify_close(code: Option<u16>, reason: &str) -> Problem {
    use ProblemKind::*;
    let Some(code) = code else {
        return problem_of(Network);
    };
    problem_of(match code {
        4901 | 4004 => DeviceRemoved,
        4902 | 4003 => ComputerUnlinked,
        4903 | 1006 => Network,
        4904 => ServiceError,
        4002 => ComputerOffline,
        4001 | 4005 => ComputerReplaced,
        4008..=4010 => Limit,
        4401 if reason == "device_refused" => Refused,
        4401 => PassRejected,
        4400 if reason == "computer_key_mismatch" || reason == "invalid_computer_key" => KeyChanged,
        4400 => Protocol,
        1000 if reason == "events_lagged" => Lagged,
        1000 if reason == "server_stopping" => Restarting,
        1000 => Network,
        1011 => Restarting,
        _ => Protocol,
    })
}

/// `remoteProblemCopy`: the three problems that name the computer.
pub fn remote_copy(problem: &Problem, remote_name: &str) -> (String, String) {
    match problem.kind {
        ProblemKind::DeviceRemoved => (
            "Pairing was removed".into(),
            format!(
                "This computer is no longer paired with {remote_name}. Remove it in Settings → Other computers and add it again with a new pairing code."
            ),
        ),
        ProblemKind::ComputerUnlinked => (
            format!("{remote_name} was unlinked"),
            format!(
                "{remote_name} is no longer linked to Connect, so it cannot be reached from here. Link it again on that computer with zerohead connect."
            ),
        ),
        ProblemKind::KeyChanged => (
            format!("{remote_name}'s encryption key changed"),
            format!(
                "This computer remembers a different key for {remote_name}, so it did not connect. If you did not unlink and link that computer again, someone may be interfering. Remove it in Settings → Other computers and pair again only if you expected the change."
            ),
        ),
        _ => (problem.title.clone(), problem.message.clone()),
    }
}

/// A computer that is too old, or one that needs a newer app, as the app judges it.
pub fn version_problem(api_level: u32, min_app_level: u32) -> Option<Problem> {
    if api_level < MIN_SERVER_API_LEVEL {
        Some(problem_of(ProblemKind::ServerOutdated))
    } else if APP_LEVEL < min_app_level {
        Some(problem_of(ProblemKind::AppOutdated))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_close_code_of_the_proxy_has_its_words() {
        let kind = |code, reason| classify_close(Some(code), reason).kind;
        assert_eq!(kind(4901, ""), ProblemKind::DeviceRemoved);
        assert_eq!(kind(4004, "device_removed"), ProblemKind::DeviceRemoved);
        assert_eq!(kind(4902, ""), ProblemKind::ComputerUnlinked);
        assert_eq!(kind(4003, ""), ProblemKind::ComputerUnlinked);
        assert_eq!(kind(4903, ""), ProblemKind::Network);
        assert_eq!(kind(4904, ""), ProblemKind::ServiceError);
        assert_eq!(kind(4002, ""), ProblemKind::ComputerOffline);
        assert_eq!(kind(4005, ""), ProblemKind::ComputerReplaced);
        assert_eq!(kind(4009, ""), ProblemKind::Limit);
        assert_eq!(kind(4401, "device_refused"), ProblemKind::Refused);
        assert_eq!(kind(4401, "unauthorized"), ProblemKind::PassRejected);
        assert_eq!(kind(4400, "computer_key_mismatch"), ProblemKind::KeyChanged);
        assert_eq!(kind(4400, "decryption_failed"), ProblemKind::Protocol);
        assert_eq!(kind(1000, "events_lagged"), ProblemKind::Lagged);
        assert_eq!(kind(1000, "server_stopping"), ProblemKind::Restarting);
        assert_eq!(kind(1011, ""), ProblemKind::Restarting);
        assert_eq!(classify_close(None, "").kind, ProblemKind::Network);
        // What the owner has to act on is never retried by itself.
        for code in [4901, 4902, 4400] {
            let reason = if code == 4400 {
                "invalid_computer_key"
            } else {
                ""
            };
            assert_eq!(classify_close(Some(code), reason).retry, Retry::Never);
        }
    }

    #[test]
    fn a_remote_problem_names_the_computer() {
        let problem = classify_close(Some(4003), "");
        let (title, message) = remote_copy(&problem, "Home");
        assert_eq!(title, "Home was unlinked");
        assert!(message.contains("zerohead connect"));
    }

    #[test]
    fn version_problems_follow_the_apps_levels() {
        assert_eq!(
            version_problem(0, 1).map(|p| p.kind),
            Some(ProblemKind::ServerOutdated)
        );
        assert_eq!(
            version_problem(7, 2).map(|p| p.kind),
            Some(ProblemKind::AppOutdated)
        );
        assert_eq!(version_problem(7, 1), None);
    }
}
