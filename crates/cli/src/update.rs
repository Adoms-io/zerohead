//! `zerohead update`: check for a newer signed release, replace the program, and choose how
//! zerohead updates (`plan/10` §4 and §6, milestone 3).
//!
//! This is the part that needs no server. It works on the data directory like `zerohead harness`
//! does: `update_state` in `instance.sqlite` holds the mode and what the last check found, and the
//! program's own file is replaced in place. When the installed service is running it replaces
//! nothing (updating through the service is the server's part, later milestones); it never starts
//! or stops the service.
//!
//! Everything that touches the machine, the service's state and whether a `zerohead serve`
//! answers, is behind [`Host`], so the tests answer it themselves and never run `systemctl` or
//! reach a real server.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use semver::Version;
use zerohead_core::now_ms;
use zerohead_store::{Store, UpdateCheck, UpdateMode, UpdateState};
use zerohead_update::{Outcome, Updater};

/// The program that was in place before the last update, kept beside it.
pub const PREVIOUS_FILE: &str = ".zerohead.previous";

/// What a build from source says to every form of the command.
pub const SOURCE_BUILD: &str =
    "This zerohead was built from source. Update it with git pull and cargo build.";

/// What the service is doing, as far as the update command needs to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceFacts {
    /// No unit, or no user service manager to ask: nothing runs the program for us.
    None,
    /// The unit exists and is not active.
    Stopped,
    /// The unit is active (or on its way): its server holds the program.
    Running,
    /// The service manager could not be asked.
    Unknown(String),
}

/// What the command asks of the machine.
pub trait Host {
    fn service(&self) -> ServiceFacts;
    /// Whether a `zerohead serve` answers for this data directory's address.
    fn serve_answers(&self) -> bool;
}

/// The real machine: the user's service manager, and the address `zerohead serve` answers at.
pub struct SystemHost {
    service: zerohead_runner::platform::service::Service,
    address: std::net::SocketAddr,
}

impl Host for SystemHost {
    fn service(&self) -> ServiceFacts {
        match self.service.state() {
            Ok(state) => service_facts(state),
            Err(error) => ServiceFacts::Unknown(error.to_string()),
        }
    }

    fn serve_answers(&self) -> bool {
        super::health(self.address).is_some()
    }
}

/// What the service manager's answer means for an update.
fn service_facts(state: zerohead_runner::platform::service::ServiceState) -> ServiceFacts {
    use zerohead_runner::platform::service::ServiceState;
    match state {
        ServiceState::NotInstalled | ServiceState::NoManager { .. } => ServiceFacts::None,
        // The manager's own words (`systemctl is-active`). Only a unit that is plainly down may
        // be swapped; one on its way up or down still holds the program, and a word nobody
        // knows (`unknown` is what it says when it cannot be asked) is not an answer.
        ServiceState::Installed { active, .. } => match active.as_str() {
            "inactive" | "failed" => ServiceFacts::Stopped,
            "active" | "activating" | "reloading" | "deactivating" => ServiceFacts::Running,
            other => {
                ServiceFacts::Unknown(format!("the service manager said `{other}` about the unit"))
            }
        },
    }
}

/// The real [`Env`] of this program on this machine. `service_name` and `runtime` are the
/// service's settings (`ZEROHEAD_SERVICE_NAME`, `ZEROHEAD_SERVICE_RUNTIME`).
pub fn system_env(
    home: &Path,
    address: std::net::SocketAddr,
    service_name: &str,
    runtime: bool,
) -> Result<Env> {
    let program = std::env::current_exe()
        // The file behind a symlink, wherever the system says the program is.
        .and_then(std::fs::canonicalize)
        .map_err(|error| format!("could not find the zerohead program's file ({error})"));
    let updater = Updater::new(env!("CARGO_PKG_VERSION"))?;
    let service = zerohead_runner::platform::service::Service::new(service_name, runtime)?;
    Ok(Env {
        home: home.to_owned(),
        current: env!("CARGO_PKG_VERSION").to_owned(),
        program,
        uid: own_uid().map_err(|error| error.to_string()),
        service_name: service_name.to_owned(),
        updater,
        host: Box::new(SystemHost { service, address }),
    })
}

/// Everything one run of `check` or `apply` works with.
pub struct Env {
    pub home: PathBuf,
    /// The running version.
    pub current: String,
    /// The program's own file (`std::env::current_exe()`), or why it could not be found. Only
    /// an update needs it; `--check` does not.
    pub program: Result<PathBuf, String>,
    /// This user's id, or why it could not be told. Only an update needs it.
    pub uid: Result<u32, String>,
    /// The service's unit name.
    pub service_name: String,
    pub updater: Updater,
    pub host: Box<dyn Host>,
}

pub enum Action {
    Check,
    Apply,
    Mode(UpdateMode),
}

pub fn parse_mode(word: &str) -> Result<UpdateMode, String> {
    UpdateMode::parse(word)
        .ok_or_else(|| format!("`{word}` is not a mode. Use off, notify or auto."))
}

pub fn run(
    action: Action,
    built_for_updates: bool,
    home: &Path,
    env: impl FnOnce() -> Result<Env>,
    out: &mut dyn Write,
) -> Result<()> {
    // Before anything is read or made: a build from source changes nothing.
    if !built_for_updates {
        bail!(SOURCE_BUILD);
    }
    match action {
        Action::Mode(mode) => {
            Store::open(home)?.set_update_mode(mode)?;
            writeln!(out, "Updates: {}.", mode_word(mode))?;
            Ok(())
        }
        Action::Check => check(&env()?, out),
        Action::Apply => apply(&env()?, out),
    }
}

/// `automatic` is the owner's `auto`.
fn mode_word(mode: UpdateMode) -> &'static str {
    match mode {
        UpdateMode::Auto => "automatic",
        other => other.as_str(),
    }
}

/// The line `zerohead status` prints.
pub fn status_line(built_for_updates: bool, state: &UpdateState, current: &str) -> String {
    if !built_for_updates {
        return "Updates: this zerohead was built from source and does not update itself."
            .to_owned();
    }
    let mut line = format!("Updates: {}.", mode_word(state.effective_mode()));
    // A release found earlier is news only while it is later than the program and not skipped.
    let current = Version::parse(current).ok();
    if let Some(found) = state
        .available
        .as_deref()
        .and_then(|v| Version::parse(v).ok())
        && current.is_none_or(|current| found > current)
        && !is_skipped(state, &found)
    {
        line.push_str(&format!(" {found} is available."));
    }
    line
}

fn is_skipped(state: &UpdateState, version: &Version) -> bool {
    state
        .skip
        .as_deref()
        .and_then(|skip| Version::parse(skip).ok())
        .is_some_and(|skip| *version <= skip)
}

/// Whether the program's file and its folder are this user's and writable.
pub fn can_replace(program: &Path, uid: u32) -> bool {
    let Some(dir) = program.parent() else {
        return false;
    };
    owned_and_writable(program, uid) && owned_and_writable(dir, uid)
}

#[cfg(unix)]
fn owned_and_writable(path: &Path, uid: u32) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    // The owner's write bit: the owner is this user, so it is theirs to use.
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.uid() == uid && meta.permissions().mode() & 0o200 != 0)
}

#[cfg(not(unix))]
fn owned_and_writable(_: &Path, _: u32) -> bool {
    false
}

/// This process's user id: who owns `/proc/self`.
#[cfg(unix)]
pub fn own_uid() -> Result<u32> {
    use anyhow::Context;
    use std::os::unix::fs::MetadataExt;
    Ok(std::fs::metadata("/proc/self")
        .context("could not tell which user this is")?
        .uid())
}

#[cfg(not(unix))]
pub fn own_uid() -> Result<u32> {
    bail!("zerohead has no updates for this kind of computer yet")
}

/// What one check found, and whether its version is one to leave alone.
struct Found {
    outcome: Outcome,
    skipped: bool,
}

/// Asks the site and records the answer. Prints nothing.
fn ask(env: &Env, store: &Store) -> Result<Found> {
    let outcome = env.updater.check();
    let state = store.update_state()?;
    let skipped = match &outcome {
        Outcome::Available(release) => is_skipped(&state, release.version()),
        _ => false,
    };
    let (result, error, available) = match &outcome {
        Outcome::UpToDate => ("Up to date.".to_owned(), None, None),
        Outcome::Available(release) if skipped => (
            format!("{} is available but skipped.", release.version()),
            None,
            None,
        ),
        Outcome::Available(release) => (
            outcome.to_string(),
            None,
            Some(release.version().to_string()),
        ),
        // The site answered; the release is the problem, not the connection.
        Outcome::NotSigned { .. } => (outcome.to_string(), None, None),
        Outcome::CouldNotRead | Outcome::CouldNotReach { .. } => {
            (outcome.to_string(), Some(outcome.to_string()), None)
        }
    };
    if let Some(version) = outcome.skip_version() {
        store.set_update_skip(Some(&version.to_string()))?;
    }
    store.record_update_check(&UpdateCheck {
        at: now_ms(),
        result,
        error,
        available,
    })?;
    Ok(Found { outcome, skipped })
}

fn skipped_words(version: &Version) -> String {
    format!(
        "{version} was skipped: its last download could not be used. zerohead tries again when a later release appears."
    )
}

fn check(env: &Env, out: &mut dyn Write) -> Result<()> {
    let store = Store::open(&env.home)?;
    let found = ask(env, &store)?;
    writeln!(out, "Running: {}", env.current)?;
    match &found.outcome {
        Outcome::UpToDate => {
            // The site never moves `latest/` back, so a release no later than this program is
            // this program's own version.
            writeln!(out, "Latest: {}", env.current)?;
            writeln!(out, "Up to date.")?;
        }
        Outcome::Available(release) => {
            writeln!(out, "Latest: {}", release.version())?;
            if found.skipped {
                writeln!(out, "{}", skipped_words(release.version()))?;
            } else {
                writeln!(
                    out,
                    "{} is available. Run zerohead update to install it.",
                    release.version()
                )?;
            }
        }
        Outcome::NotSigned { version } => {
            writeln!(out, "Latest: {version}")?;
            writeln!(out, "{}", found.outcome)?;
        }
        Outcome::CouldNotRead | Outcome::CouldNotReach { .. } => {
            writeln!(out, "Last error: {}", found.outcome)?;
        }
    }
    Ok(())
}

fn apply(env: &Env, out: &mut dyn Write) -> Result<()> {
    // Only an update needs these; say so before asking the network anything.
    let program = env.program.as_deref().map_err(|why| anyhow!("{why}"))?;
    let uid = *env.uid.as_ref().map_err(|why| anyhow!("{why}"))?;
    let store = Store::open(&env.home)?;
    let found = ask(env, &store)?;
    let release = match found.outcome {
        Outcome::UpToDate => {
            writeln!(out, "Up to date.")?;
            return Ok(());
        }
        Outcome::Available(release) => release,
        other => bail!("{other}"),
    };
    let version = release.version().clone();
    if found.skipped {
        bail!("{}", skipped_words(&version));
    }
    writeln!(out, "{version} is available.")?;
    match env.host.service() {
        ServiceFacts::Running => bail!(
            "The zerohead service is running, and it holds this program. Stop it first, then update, then start it again:\n  systemctl --user stop {name}\n  zerohead update\n  systemctl --user start {name}",
            name = env.service_name
        ),
        ServiceFacts::Unknown(why) => bail!(
            "Could not tell whether the zerohead service is running ({why}), so nothing was changed."
        ),
        ServiceFacts::None | ServiceFacts::Stopped => {}
    }
    if !can_replace(program, uid) {
        bail!(
            "zerohead is in a folder this user cannot change. Update it the way it was installed."
        );
    }
    let dir = program
        .parent()
        .expect("a program with a folder: can_replace said so");
    let fetched = match env.updater.download(&release, dir) {
        Ok(fetched) => fetched,
        Err(failure) => {
            let skip = failure.skip_version().map(ToString::to_string);
            if let Some(skip) = &skip {
                store.set_update_skip(Some(skip))?;
            }
            store.record_update_check(&UpdateCheck {
                at: now_ms(),
                result: failure.to_string(),
                // A bad release is an answer; the network's and the disk's faults are not.
                error: skip.is_none().then(|| failure.to_string()),
                available: skip.is_none().then(|| version.to_string()),
            })?;
            bail!("{failure}");
        }
    };
    if let Err(error) = swap(program, &fetched.program) {
        let _ = std::fs::remove_file(&fetched.program);
        bail!("{error}");
    }
    store.record_update_check(&UpdateCheck {
        at: now_ms(),
        result: format!("Updated to {version}."),
        error: None,
        available: None,
    })?;
    writeln!(out, "Updated the program to {version}.")?;
    if env.host.serve_answers() {
        writeln!(out, "Restart zerohead serve to use it.")?;
    }
    if env.host.service() == ServiceFacts::Stopped {
        writeln!(
            out,
            "Start it with systemctl --user start {}",
            env.service_name
        )?;
    }
    Ok(())
}

/// A swap that did not finish: the program itself is whole, and this says what else changed.
#[derive(Debug)]
struct SwapError {
    error: std::io::Error,
    /// The older `.zerohead.previous` was removed before the failure.
    previous_removed: bool,
}

impl std::fmt::Display for SwapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Could not put the new program in place ({}). ",
            self.error
        )?;
        if self.previous_removed {
            write!(
                f,
                "The program is unchanged, but the older copy kept as {PREVIOUS_FILE} was removed."
            )
        } else {
            write!(f, "Nothing was changed.")
        }
    }
}

/// Keeps the program as `.zerohead.previous` (a hard link, replacing an older one), then renames
/// the checked new program over it. The rename is atomic: at every moment `program` is whole.
fn swap(program: &Path, new: &Path) -> Result<(), SwapError> {
    let previous = program.with_file_name(PREVIOUS_FILE);
    let mut previous_removed = false;
    match std::fs::remove_file(&previous) {
        Ok(()) => previous_removed = true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(SwapError {
                error,
                previous_removed,
            });
        }
    }
    std::fs::hard_link(program, &previous)
        .and_then(|()| std::fs::rename(new, program))
        .map_err(|error| SwapError {
            error,
            previous_removed,
        })
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;
    use std::rc::Rc;

    use super::*;
    use crate::update_common::{Behaviour, Bucket, Release, Server, listing, program_saying};
    use zerohead_store::Store;

    const SERVICE: &str = "zerohead-test";

    struct FakeHost {
        service: ServiceFacts,
        serve: bool,
        asked: Rc<Cell<u32>>,
    }

    impl Host for FakeHost {
        fn service(&self) -> ServiceFacts {
            self.asked.set(self.asked.get() + 1);
            self.service.clone()
        }
        fn serve_answers(&self) -> bool {
            self.serve
        }
    }

    /// A made-up bucket and server, a program in a temporary folder and a data folder.
    struct Fixture {
        bucket: Bucket,
        server: Server,
        programs: tempfile::TempDir,
        home: tempfile::TempDir,
    }

    impl Fixture {
        fn new(release: Option<Release>) -> Fixture {
            let bucket = Bucket::new();
            if let Some(release) = release {
                bucket.publish(release);
            }
            let server = Server::start(bucket.dir.path());
            let programs = tempfile::tempdir().unwrap();
            let program = programs.path().join("zerohead");
            std::fs::write(&program, program_saying("0.1.4")).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            Fixture {
                bucket,
                server,
                programs,
                home: tempfile::tempdir().unwrap(),
            }
        }

        fn program(&self) -> PathBuf {
            self.programs.path().join("zerohead")
        }

        fn env(&self, service: ServiceFacts, serve: bool) -> Env {
            self.env_as(service, serve, own_uid())
        }

        fn env_as(&self, service: ServiceFacts, serve: bool, uid: u32) -> Env {
            Env {
                home: self.home.path().to_owned(),
                current: "0.1.4".into(),
                program: Ok(self.program()),
                uid: Ok(uid),
                service_name: SERVICE.into(),
                updater: self
                    .server
                    .updater("0.1.4", &[self.bucket.key.public])
                    .with_tuning(self.server.quick()),
                host: Box::new(FakeHost {
                    service,
                    serve,
                    asked: Rc::default(),
                }),
            }
        }

        fn go(&self, action: Action, env: Env) -> (Result<()>, String) {
            let mut out = Vec::new();
            let result = run(action, true, self.home.path(), || Ok(env), &mut out);
            (result, String::from_utf8(out).unwrap())
        }

        fn says(&self, path: &Path) -> String {
            let output = std::process::Command::new(path)
                .arg("--version")
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }

        fn state(&self) -> UpdateState {
            Store::open(self.home.path())
                .unwrap()
                .update_state()
                .unwrap()
        }

        fn archive_requests(&self) -> usize {
            self.server
                .requests()
                .iter()
                .filter(|path| path.ends_with(".tar.gz"))
                .count()
        }
    }

    fn own_uid() -> u32 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/proc/self").unwrap().uid()
    }

    fn err(result: Result<()>) -> String {
        result.expect_err("expected a refusal").to_string()
    }

    #[test]
    fn a_good_update_leaves_a_whole_new_program_and_keeps_the_old_one() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert!(said.contains("Updated the program to 0.2.0."), "{said}");
        assert!(!said.contains("Restart zerohead serve"), "{said}");
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.2.0");
        let previous = fixture.programs.path().join(".zerohead.previous");
        assert_eq!(fixture.says(&previous), "zerohead 0.1.4");
        assert_eq!(
            listing(fixture.programs.path()),
            [".zerohead.previous", "zerohead"]
        );
        let mode = std::fs::metadata(fixture.program())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "executable");
        let state = fixture.state();
        assert_eq!(state.available, None);
        assert_eq!(state.error, None);
        assert_eq!(state.result.as_deref(), Some("Updated to 0.2.0."));
    }

    #[test]
    fn an_older_previous_program_is_replaced_by_the_one_just_swapped_out() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        std::fs::write(fixture.programs.path().join(".zerohead.previous"), "old").unwrap();
        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        let previous = fixture.programs.path().join(".zerohead.previous");
        assert_eq!(fixture.says(&previous), "zerohead 0.1.4");
    }

    #[test]
    fn a_running_serve_is_told_to_restart() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, true));
        result.unwrap();
        assert!(said.contains("Updated the program to 0.2.0."), "{said}");
        assert!(said.contains("Restart zerohead serve to use it."), "{said}");
    }

    #[test]
    fn a_stopped_service_is_named_and_never_started() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::Stopped, false));
        result.unwrap();
        assert!(
            said.contains("Start it with systemctl --user start zerohead-test"),
            "{said}"
        );
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.2.0");
    }

    #[test]
    fn a_running_service_is_never_swapped() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::Running, true));
        let said = err(result);
        assert!(
            said.contains("systemctl --user stop zerohead-test"),
            "{said}"
        );
        assert!(said.contains("zerohead update"), "{said}");
        assert!(
            said.contains("systemctl --user start zerohead-test"),
            "{said}"
        );
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
        assert_eq!(listing(fixture.programs.path()), ["zerohead"]);
        assert_eq!(fixture.archive_requests(), 0, "nothing was downloaded");
    }

    #[test]
    fn a_service_that_cannot_be_asked_is_not_swapped_either() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let env = fixture.env(ServiceFacts::Unknown("it broke".into()), false);
        let said = err(fixture.go(Action::Apply, env).0);
        assert!(said.contains("it broke"), "{said}");
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
        assert_eq!(fixture.archive_requests(), 0);
    }

    #[test]
    fn a_folder_this_user_cannot_change_is_refused_in_words() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let strange = own_uid() + 1;
        let env = fixture.env_as(ServiceFacts::None, false, strange);
        let said = err(fixture.go(Action::Apply, env).0);
        assert!(
            said.contains(
                "zerohead is in a folder this user cannot change. Update it the way it was installed."
            ),
            "{said}"
        );
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
        assert_eq!(listing(fixture.programs.path()), ["zerohead"]);
        assert_eq!(fixture.archive_requests(), 0);
    }

    #[test]
    fn a_read_only_folder_is_refused_in_words() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let dir = fixture.programs.path();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let refusal = err(result);
        assert!(
            refusal.contains("a folder this user cannot change"),
            "{refusal}"
        );
        assert!(
            said.contains("0.2.0 is available."),
            "it still says what it found: {said}"
        );
        assert_eq!(listing(dir), ["zerohead"]);
        assert_eq!(fixture.archive_requests(), 0);
    }

    #[test]
    fn a_program_that_is_not_this_users_or_writable_cannot_be_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("zerohead");
        std::fs::write(&program, "x").unwrap();
        assert!(can_replace(&program, own_uid()));
        assert!(!can_replace(&program, own_uid() + 1));
        assert!(!can_replace(&dir.path().join("missing"), own_uid()));
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert!(
            !can_replace(&program, own_uid()),
            "the file itself must be writable"
        );
    }

    #[test]
    fn a_release_nobody_signed_changes_nothing_and_is_skipped() {
        let mut release = Release::good("0.2.0");
        release.no_statement = true;
        let fixture = Fixture::new(Some(release));
        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        let said = err(result);
        assert!(
            said.contains(
                "The download of 0.2.0 is not signed by zerohead, so nothing was changed."
            ),
            "{said}"
        );
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
        assert_eq!(listing(fixture.programs.path()), ["zerohead"]);
        assert_eq!(fixture.state().skip.as_deref(), Some("0.2.0"));
        assert_eq!(fixture.archive_requests(), 0);
    }

    #[test]
    fn an_archive_that_differs_from_the_signed_one_is_skipped_and_not_downloaded_again() {
        let mut release = Release::good("0.2.0");
        release.swap_archive_after_signing = Some(b"not the signed archive".to_vec());
        let fixture = Fixture::new(Some(release));
        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        assert!(err(result).contains("not signed by zerohead"));
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
        assert_eq!(listing(fixture.programs.path()), ["zerohead"]);
        assert_eq!(fixture.state().skip.as_deref(), Some("0.2.0"));
        assert_eq!(fixture.archive_requests(), 1);

        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        assert!(err(result).contains("skipped"), "said so");
        assert_eq!(fixture.archive_requests(), 1, "not downloaded again");

        // A later release is tried.
        fixture.bucket.publish(Release::good("0.3.0"));
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert!(said.contains("Updated the program to 0.3.0."), "{said}");
    }

    #[test]
    fn a_failure_to_connect_is_not_skipped_and_is_tried_again() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        fixture
            .server
            .behave("latest/linux-x86_64", Behaviour::Status(500));
        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        assert!(err(result).contains("Could not reach"));
        let state = fixture.state();
        assert_eq!(state.skip, None);
        assert!(
            state
                .error
                .as_deref()
                .is_some_and(|e| e.contains("Could not reach"))
        );
        assert_eq!(state.checked_ok_at, None);
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");

        let file = crate::update_common::file_name("0.2.0");
        fixture.server.behave(
            "latest/linux-x86_64",
            Behaviour::Slow(std::time::Duration::ZERO),
        );
        fixture
            .server
            .behave(&format!("releases/0.2.0/{file}"), Behaviour::CutShort);
        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        assert!(err(result).contains("Could not reach"), "a cut download");
        assert_eq!(
            fixture.state().skip,
            None,
            "the network's fault is not the release's"
        );
        assert_eq!(listing(fixture.programs.path()), ["zerohead"]);
    }

    #[test]
    fn up_to_date_says_so_and_changes_nothing() {
        let fixture = Fixture::new(Some(Release::good("0.1.4")));
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert!(said.contains("Up to date."), "{said}");
        assert_eq!(listing(fixture.programs.path()), ["zerohead"]);
        assert_eq!(fixture.archive_requests(), 0);
    }

    #[test]
    fn check_says_what_would_happen_records_it_and_changes_no_program() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let (result, said) = fixture.go(Action::Check, fixture.env(ServiceFacts::Running, true));
        result.unwrap();
        assert!(said.contains("0.1.4"), "the running version: {said}");
        assert!(said.contains("0.2.0"), "the latest: {said}");
        assert!(
            said.contains("0.2.0 is available. Run zerohead update to install it."),
            "{said}"
        );
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
        assert_eq!(listing(fixture.programs.path()), ["zerohead"]);
        assert_eq!(fixture.archive_requests(), 0);
        let state = fixture.state();
        assert_eq!(state.available.as_deref(), Some("0.2.0"));
        assert!(state.checked_at.is_some() && state.checked_ok_at.is_some());
        assert_eq!(state.result.as_deref(), Some("0.2.0 is available."));
    }

    #[test]
    fn check_runs_in_every_mode_and_reports_up_to_date() {
        let fixture = Fixture::new(Some(Release::good("0.1.4")));
        let store = Store::open(fixture.home.path()).unwrap();
        store.set_update_mode(UpdateMode::Off).unwrap();
        drop(store);
        let (result, said) = fixture.go(Action::Check, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert!(said.contains("Up to date."), "{said}");
        let state = fixture.state();
        assert_eq!(state.mode, Some(UpdateMode::Off), "the mode is kept");
        assert_eq!(state.result.as_deref(), Some("Up to date."));
    }

    #[test]
    fn check_says_the_error_when_the_site_cannot_be_reached() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        fixture
            .server
            .behave("latest/linux-x86_64", Behaviour::Status(503));
        let (result, said) = fixture.go(Action::Check, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert!(said.contains("Last error: Could not reach"), "{said}");
        assert!(fixture.state().error.is_some());
    }

    #[test]
    fn check_reports_a_skipped_version_as_skipped() {
        let mut release = Release::good("0.2.0");
        release.swap_archive_after_signing = Some(b"nope".to_vec());
        let fixture = Fixture::new(Some(release));
        let _ = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        let (result, said) = fixture.go(Action::Check, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert!(said.contains("0.2.0 was skipped"), "{said}");
        assert!(!said.contains("Run zerohead update"), "{said}");
        assert_eq!(fixture.state().available, None);
    }

    #[test]
    fn check_names_a_release_that_is_not_signed() {
        let mut release = Release::good("0.2.0");
        release.signer = Some(crate::update_common::Key::new());
        let fixture = Fixture::new(Some(release));
        let (result, said) = fixture.go(Action::Check, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert!(said.contains("is not signed by zerohead"), "{said}");
        assert_eq!(fixture.state().skip.as_deref(), Some("0.2.0"));
    }

    #[test]
    fn up_to_date_check_names_the_running_and_the_latest_version() {
        let fixture = Fixture::new(Some(Release::good("0.1.4")));
        let (result, said) = fixture.go(Action::Check, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert!(said.contains("Running: 0.1.4"), "{said}");
        assert!(said.contains("Latest: 0.1.4"), "{said}");
        assert!(said.contains("Up to date."), "{said}");
    }

    #[test]
    fn check_needs_neither_the_programs_file_nor_the_user() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let mut env = fixture.env(ServiceFacts::None, false);
        env.program = Err("could not find the zerohead program's file (gone)".into());
        env.uid = Err("could not tell which user this is".into());
        let (result, said) = fixture.go(Action::Check, env);
        result.unwrap();
        assert!(said.contains("0.2.0 is available."), "{said}");

        // An update does, and says so before it asks the network for anything.
        let mut env = fixture.env(ServiceFacts::None, false);
        env.program = Err("could not find the zerohead program's file (gone)".into());
        let before = fixture.server.requests().len();
        let said = err(fixture.go(Action::Apply, env).0);
        assert!(
            said.contains("could not find the zerohead program's file"),
            "{said}"
        );
        let mut env = fixture.env(ServiceFacts::None, false);
        env.uid = Err("could not tell which user this is".into());
        let said = err(fixture.go(Action::Apply, env).0);
        assert!(said.contains("could not tell which user this is"), "{said}");
        assert_eq!(fixture.server.requests().len(), before, "nothing was asked");
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
    }

    #[test]
    fn every_state_of_the_unit_is_running_stopped_or_cannot_be_asked() {
        use zerohead_runner::platform::service::ServiceState;
        let installed = |active: &str| ServiceState::Installed {
            unit: PathBuf::from("/unit"),
            active: active.to_owned(),
            enabled: "enabled".to_owned(),
        };
        for state in ["active", "activating", "reloading", "deactivating"] {
            assert_eq!(
                service_facts(installed(state)),
                ServiceFacts::Running,
                "{state}"
            );
        }
        for state in ["inactive", "failed"] {
            assert_eq!(
                service_facts(installed(state)),
                ServiceFacts::Stopped,
                "{state}"
            );
        }
        // `systemctl is-active` cannot be run, prints nothing, or says a word nobody knows.
        for state in ["unknown", "", "maintenance", "Active"] {
            assert!(
                matches!(service_facts(installed(state)), ServiceFacts::Unknown(_)),
                "`{state}` is not a state to swap on"
            );
        }
        assert_eq!(
            service_facts(ServiceState::NotInstalled),
            ServiceFacts::None
        );
        assert_eq!(
            service_facts(ServiceState::NoManager {
                unit: PathBuf::from("/unit"),
                reason: "no user manager".into()
            }),
            ServiceFacts::None
        );
    }

    #[test]
    fn a_swap_that_fails_says_exactly_what_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let new = dir.path().join(".zerohead.new");
        std::fs::write(&new, "new").unwrap();
        let previous = dir.path().join(PREVIOUS_FILE);

        // The older copy is removed, then the link fails (there is no program to link).
        std::fs::write(&previous, "old").unwrap();
        let lost = swap(&dir.path().join("zerohead"), &new).unwrap_err();
        let said = lost.to_string();
        assert!(said.contains("removed"), "{said}");
        assert!(!said.contains("Nothing was changed."), "{said}");
        assert!(!previous.exists());

        // The older copy cannot be removed (a folder is in its place): nothing was touched.
        std::fs::create_dir(&previous).unwrap();
        std::fs::write(previous.join("keeps it"), "x").unwrap();
        let program = dir.path().join("zerohead");
        std::fs::write(&program, "program").unwrap();
        let kept = swap(&program, &new).unwrap_err().to_string();
        assert!(kept.contains("Nothing was changed."), "{kept}");
        assert!(previous.join("keeps it").exists());
        assert_eq!(std::fs::read_to_string(&program).unwrap(), "program");
    }

    #[test]
    fn a_symlinked_program_keeps_its_link_and_the_file_behind_it_is_replaced() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        // `~/bin/zerohead` -> `<programs>/zerohead`, as an install by hand may be.
        let bin = tempfile::tempdir().unwrap();
        let link = bin.path().join("zerohead");
        std::os::unix::fs::symlink(fixture.program(), &link).unwrap();
        // What `std::env::current_exe()` answers: the file behind the link.
        let mut env = fixture.env(ServiceFacts::None, false);
        env.program = Ok(std::fs::canonicalize(&link).unwrap());
        let (result, _) = fixture.go(Action::Apply, env);
        result.unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_link(&link).unwrap(), fixture.program());
        assert_eq!(fixture.says(&link), "zerohead 0.2.0");
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.2.0");
        assert_eq!(
            fixture.says(&fixture.programs.path().join(PREVIOUS_FILE)),
            "zerohead 0.1.4"
        );
        assert_eq!(listing(bin.path()), ["zerohead"], "nothing beside the link");
    }

    #[test]
    fn a_stale_new_or_download_file_beside_the_program_does_not_get_in_the_way() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        // What a crashed update leaves behind.
        std::fs::write(fixture.programs.path().join(".zerohead.new"), "half").unwrap();
        std::fs::write(fixture.programs.path().join(".zerohead.download"), "half").unwrap();
        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        result.unwrap();
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.2.0");
        assert_eq!(
            listing(fixture.programs.path()),
            [".zerohead.previous", "zerohead"],
            "the stale files are gone, not left or renamed in"
        );
    }

    #[test]
    fn mode_is_written_and_read_back_in_a_temporary_home() {
        let home = tempfile::tempdir().unwrap();
        for (mode, words) in [
            (UpdateMode::Off, "Updates: off."),
            (UpdateMode::Notify, "Updates: notify."),
            (UpdateMode::Auto, "Updates: automatic."),
        ] {
            let mut out = Vec::new();
            let never = || -> Result<Env> { panic!("a mode needs no network or program") };
            run(Action::Mode(mode), true, home.path(), never, &mut out).unwrap();
            assert!(String::from_utf8(out).unwrap().contains(words));
            let state = Store::open(home.path()).unwrap().update_state().unwrap();
            assert_eq!(state.mode, Some(mode));
        }
    }

    #[test]
    fn a_source_build_refuses_every_form_in_its_words_and_changes_nothing() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        for action in [Action::Check, Action::Apply, Action::Mode(UpdateMode::Off)] {
            let mut out = Vec::new();
            let never = || -> Result<Env> { panic!("a source build asks for nothing") };
            let result = run(action, false, fixture.home.path(), never, &mut out);
            assert_eq!(
                err(result),
                "This zerohead was built from source. Update it with git pull and cargo build."
            );
            assert!(out.is_empty());
        }
        assert_eq!(
            listing(fixture.home.path()),
            Vec::<String>::new(),
            "no database made"
        );
        assert!(fixture.server.requests().is_empty());
    }

    #[test]
    fn the_status_line_follows_the_state() {
        let blank = UpdateState::unset();
        let line = |state: &UpdateState| status_line(true, state, "0.1.4");
        assert_eq!(line(&blank), "Updates: automatic.");
        let mut state = blank.clone();
        state.available = Some("0.2.0".into());
        assert_eq!(line(&state), "Updates: automatic. 0.2.0 is available.");
        state.mode = Some(UpdateMode::Off);
        state.available = None;
        assert_eq!(line(&state), "Updates: off.");
        state.mode = Some(UpdateMode::Notify);
        assert_eq!(line(&state), "Updates: notify.");
        // What was found is not news once the program is that version, or when it was skipped.
        state.available = Some("0.1.4".into());
        assert_eq!(line(&state), "Updates: notify.");
        state.available = Some("0.2.0".into());
        state.skip = Some("0.2.0".into());
        assert_eq!(line(&state), "Updates: notify.");
        assert_eq!(
            status_line(false, &blank, "0.1.4"),
            "Updates: this zerohead was built from source and does not update itself."
        );
    }

    #[test]
    fn the_modes_are_read_from_the_command_line_words() {
        assert_eq!(parse_mode("off"), Ok(UpdateMode::Off));
        assert_eq!(parse_mode("auto"), Ok(UpdateMode::Auto));
        assert!(
            parse_mode("automatic")
                .unwrap_err()
                .contains("off, notify or auto")
        );
    }
}
