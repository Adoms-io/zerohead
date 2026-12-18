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
use zerohead_core::{UpdatePhase, now_ms};
use zerohead_store::{Store, UpdateCheck, UpdateMode, UpdateState};
use zerohead_update::{Outcome, Updater};

/// The program that was in place before the last update, kept beside it.
pub use zerohead_update::PREVIOUS_FILE;

/// What a build from source says to every form of the command.
pub const SOURCE_BUILD: &str = zerohead_server::update::SOURCE_BUILD;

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
    fn serve_answers(&self) -> bool {
        self.server_version().is_some()
    }
    /// The version `/api/health` answers at the address, `None` when nothing answers.
    fn server_version(&self) -> Option<String>;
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

    fn server_version(&self) -> Option<String> {
        let body = super::health(self.address)?;
        // Something answered; a body that is not zerohead's says no version.
        Some(
            serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .and_then(|health| health.get("version")?.as_str().map(str::to_owned))
                .unwrap_or_default(),
        )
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
        .and_then(zerohead_runner::platform::canonicalize)
        .map_err(|error| format!("could not find the zerohead program's file ({error})"));
    let updater = make_updater()?;
    let service = zerohead_runner::platform::service::Service::new(service_name, runtime)?;
    Ok(Env {
        home: home.to_owned(),
        current: zerohead_core::version().to_owned(),
        program,
        uid: own_uid().map_err(|error| error.to_string()),
        service_name: service_name.to_owned(),
        status_command: super::service::System::THIS.status_command(&service),
        helper_log: super::service::System::THIS.helper_log_words(&service, home),
        updater,
        host: Box::new(SystemHost { service, address }),
        follow: Follow::default(),
    })
}

/// The updater of this program: the release's (`Updater::new`), or, in a program built for the end-to-end
/// run of updating (feature `test-update`, never in a release), the one the program's own
/// trailer names (`crates/cli/src/test_update.rs`).
fn make_updater() -> Result<Updater, zerohead_update::SetupError> {
    #[cfg(feature = "test-update")]
    if let Some(test) = super::test_update::settings() {
        return Ok(Updater::for_test(&test.version, &test.url, &[test.key]));
    }
    Updater::new(zerohead_core::version())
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
    /// The command that shows the service (`systemctl --user status <name>` on Linux).
    pub status_command: String,
    /// Where the update helper's log is, in words.
    pub helper_log: String,
    pub updater: Updater,
    pub host: Box<dyn Host>,
    /// How `zerohead update` follows a running service.
    pub follow: Follow,
}

/// How `zerohead update` follows the service it asked to update (`plan/10` §6).
#[derive(Debug, Clone, Copy)]
pub struct Follow {
    /// How often it looks at the state.
    pub every: std::time::Duration,
    /// How long the service has to take the request before the command gives up.
    pub answer_within: std::time::Duration,
    /// How long, once the service is restarting, the new version has to answer: the helper stops
    /// the service (up to 60 seconds), copies the data and gives the new version 60 seconds.
    pub restart_within: std::time::Duration,
}

impl Default for Follow {
    fn default() -> Self {
        Self {
            every: std::time::Duration::from_millis(500),
            answer_within: std::time::Duration::from_secs(30),
            restart_within: std::time::Duration::from_secs(4 * 60),
        }
    }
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
        && (zerohead_server::update::is_unfinished(&state.skip) || !is_skipped(state, &found))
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
fn owned_and_writable(path: &Path, _: u32) -> bool {
    changeable_by_this_user(path)
}

/// Windows has no owner bit to read: a folder is this user's to change when a file can be made in
/// it (`%LOCALAPPDATA%\Programs\zerohead` is; `Program Files` is not without administrator rights),
/// and a file when it is not read-only. The probe has a name of its own each time (two checks at
/// once never meet) and is removed at once.
#[cfg(any(not(unix), test))]
fn changeable_by_this_user(path: &Path) -> bool {
    static PROBES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => {
            let probe = path.join(format!(
                ".zerohead.write-check-{}-{}",
                std::process::id(),
                PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let made = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&probe)
                .is_ok();
            if made {
                let _ = std::fs::remove_file(&probe);
            }
            made
        }
        Ok(meta) => !meta.permissions().readonly(),
        Err(_) => false,
    }
}

/// This process's user id.
#[cfg(unix)]
pub fn own_uid() -> Result<u32> {
    use anyhow::Context;
    zerohead_runner::platform::current_uid().context("could not tell which user this is")
}

/// Windows has no user id; [`owned_and_writable`] asks the folder itself.
#[cfg(not(unix))]
pub fn own_uid() -> Result<u32> {
    Ok(0)
}

/// What one check found, and whether its version is one to leave alone.
struct Found {
    outcome: Outcome,
    skipped: bool,
}

/// Asks the site and records the answer. Prints nothing.
fn ask(env: &Env, store: &Store) -> Result<Found> {
    let outcome = env.updater.check();
    let skipped = zerohead_server::update::record_outcome(store, &outcome)?;
    Ok(Found { outcome, skipped })
}

fn skipped_words(version: &Version) -> String {
    format!(
        "{version} was skipped: its last download could not be used. zerohead tries again when a later release appears."
    )
}

fn sanitize_plain_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\x1b' => {
                // Strip ANSI CSI (`\x1b[...`) or OSC (`\x1b]...`) sequences cleanly.
                match chars.peek().copied() {
                    Some('[') => {
                        chars.next();
                        for c in chars.by_ref() {
                            if ('@'..='~').contains(&c) {
                                break;
                            }
                        }
                    }
                    Some(']') => {
                        chars.next();
                        while let Some(c) = chars.next() {
                            if c == '\x07' {
                                break;
                            }
                            if c == '\x1b' && chars.peek() == Some(&'\\') {
                                chars.next();
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            '\t' => out.push_str("    "),
            '\n' | '\r' => {}
            c if c.is_control() => {}
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            '\u{feff}' => {}
            c => out.push(c),
        }
    }
    out
}

fn print_notes(out: &mut dyn Write, notes: &[zerohead_update::ReleaseNoteEntry]) -> Result<()> {
    if notes.is_empty() {
        return Ok(());
    }
    writeln!(out)?;
    for (idx, entry) in notes.iter().enumerate() {
        if idx > 0 {
            writeln!(out)?;
        }
        let ver = sanitize_plain_line(&entry.version);
        let header = match entry.date.as_deref() {
            Some(date) => format!("What's new in {ver} ({}):", sanitize_plain_line(date)),
            None => format!("What's new in {ver}:"),
        };
        writeln!(out, "{header}")?;
        for line in entry.notes.lines() {
            writeln!(out, "{}", sanitize_plain_line(line))?;
        }
    }
    if notes.len() >= zerohead_update::MAX_NOTE_ENTRIES {
        writeln!(out, "Earlier releases omitted.")?;
    }
    Ok(())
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
                print_notes(out, release.notes())?;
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
    // The owner runs Update: a version that did not finish last time is tried again.
    zerohead_server::update::forget_unfinished_skip(&store)?;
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
    print_notes(out, release.notes())?;
    match env.host.service() {
        // The service's own server does it: it waits for the runs going and never cuts one
        // short (`plan/10` §5). This command only asks and follows.
        ServiceFacts::Running => return follow_service(env, &store, out),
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
            zerohead_server::update::record_failure(&store, &failure, &version)?;
            bail!("{failure}");
        }
    };
    if let Err(error) = swap(program, &fetched.program) {
        let _ = std::fs::remove_file(&fetched.program);
        bail!("{error}");
    }
    let words = format!("Updated to {version}.");
    let at = now_ms();
    store.record_update_check(&UpdateCheck {
        at,
        result: words.clone(),
        error: None,
        available: None,
        available_notes: None,
    })?;
    // The end of an update, with its time, as the helper writes it.
    store.set_update_end(&words, None, at)?;
    let core_notes: Vec<zerohead_core::ReleaseNoteEntry> = release
        .notes()
        .iter()
        .map(|entry| zerohead_core::ReleaseNoteEntry {
            version: entry.version.clone(),
            date: entry.date.clone(),
            notes: entry.notes.clone(),
        })
        .collect();
    store.set_installed_update_notes(&core_notes)?;
    writeln!(out, "Updated the program to {version}.")?;
    if env.host.serve_answers() {
        writeln!(out, "Restart zerohead serve to use it.")?;
    }
    if env.host.service() == ServiceFacts::Stopped {
        // `service install` writes the unit again with the name the server needs to update
        // itself (a unit written before that has none) and starts it. It is said, not run: the
        // owner stopped the service, and starting it is theirs to do.
        let name = if env.service_name == "zerohead" {
            String::new()
        } else {
            format!(" --name {}", env.service_name)
        };
        writeln!(
            out,
            "Start it with zerohead service{name} install. That also lets it update itself from then on."
        )?;
    }
    Ok(())
}

/// Writes the request for the running service and follows its state, printing each step, until
/// the update ends. Pressing Ctrl-C stops the waiting, not the update: the service goes on.
fn follow_service(env: &Env, store: &Store, out: &mut dyn Write) -> Result<()> {
    store.request_update(now_ms())?;
    writeln!(
        out,
        "Asked the zerohead service to update. It goes on if you stop waiting (Ctrl-C)."
    )?;
    let asked = std::time::Instant::now();
    let mut said: Option<String> = None;
    loop {
        std::thread::sleep(env.follow.every);
        let state = store.update_state()?;
        if state.requested_at.is_some() {
            if asked.elapsed() >= env.follow.answer_within {
                // Nobody took it: do not leave a request that a server started later would act on.
                store.take_update_request()?;
                bail!(
                    "The zerohead service did not answer, so nothing was changed. Is it running? \
                     ({})",
                    env.status_command
                );
            }
            continue;
        }
        let words = match &state.phase {
            UpdatePhase::Checking => Some("Checking for a release.".to_owned()),
            UpdatePhase::Downloading { version } => Some(format!("Downloading {version}.")),
            UpdatePhase::Waiting { version } => Some(format!(
                "Waiting for the runs going to end before updating to {version}. New runs wait."
            )),
            UpdatePhase::Ready { version } => Some(zerohead_server::update::ready_words(version)),
            UpdatePhase::Restarting { version } | UpdatePhase::Trial { version } => Some(format!(
                "Restarting zerohead to finish the update to {version}."
            )),
            UpdatePhase::Done { .. } | UpdatePhase::Idle => state.result.clone(),
        };
        if let Some(words) = words
            && said.as_deref() != Some(words.as_str())
        {
            writeln!(out, "{words}")?;
            said = Some(words);
        }
        // From here the server is stopped and started again by the helper: this command's own
        // connection to the database ends with the old program's file, so it asks the new
        // server instead (`follow_restart`).
        if let UpdatePhase::Restarting { version } | UpdatePhase::Trial { version } = &state.phase {
            return follow_restart(env, version, out);
        }
        if !state.phase.is_going() {
            return match state.error {
                Some(error) if !matches!(state.phase, UpdatePhase::Ready { .. }) => {
                    Err(anyhow!("{error}"))
                }
                _ => Ok(()),
            };
        }
    }
}

/// Waits for the update to end after the service was handed to the helper: the new version answers
/// `/api/health` (done), or the helper gave up or went back (the state says so in words). The
/// database is opened afresh each time: a rollback puts the file back, and the new version may
/// have migrated it past what this older program reads, in which case only the answer counts.
fn follow_restart(env: &Env, version: &str, out: &mut dyn Write) -> Result<()> {
    let started = std::time::Instant::now();
    loop {
        std::thread::sleep(env.follow.every);
        if env.host.server_version().as_deref() == Some(version) {
            writeln!(out, "Updated to {version}.")?;
            return Ok(());
        }
        if let Ok(store) = Store::open_read_only(&env.home)
            && let Ok(state) = store.update_state()
            && state.phase == UpdatePhase::Idle
            && let Some(error) = state.error
        {
            // The helper went back to the old version, or the server was never stopped.
            return Err(anyhow!("{error}"));
        }
        if started.elapsed() >= env.follow.restart_within {
            bail!(
                "zerohead did not answer as {version} in time. `zerohead status` says what runs; \
                 {} has the helper's log.",
                env.helper_log
            );
        }
    }
}

/// The helper of an update (`zerohead update --finish`, `plan/10` §4), run by the server outside
/// its unit. Everything is checked before the first thing is stopped.
pub fn finish_command(home: &Path, service_name: &str, runtime: bool, to: &str) -> Result<()> {
    use anyhow::Context;
    let service = zerohead_runner::platform::service::Service::new(service_name, runtime)?;
    // Windows: the helper's task has no other place for what it says.
    zerohead_runner::platform::service::write_output_to(&service.helper_log_file(home))
        .context("could not open the helper's log")?;
    let finished = finish_for(home, &service, to);
    // Last of all, whatever happened: Windows deletes the helper's own scheduled task, which the
    // process that runs it outlives (seen on Windows 11). Nothing elsewhere.
    let _ = service.forget_helper();
    finished
}

fn finish_for(
    home: &Path,
    service: &zerohead_runner::platform::service::Service,
    to: &str,
) -> Result<()> {
    use anyhow::Context;
    let service_name = service.name.as_str();
    Version::parse(to).with_context(|| format!("`{to}` is not a version"))?;
    let exe = std::env::current_exe()
        .and_then(zerohead_runner::platform::canonicalize)
        .context("could not find the helper's own file")?;
    let dir = exe.parent().context("the helper's file has no folder")?;
    let program = dir.join(zerohead_update::PROGRAM_FILE);
    if !dir.join(zerohead_update::NEW_FILE).is_file() {
        bail!(
            "there is no downloaded program ({}) to install, so nothing was changed",
            dir.join(zerohead_update::NEW_FILE).display()
        );
    }
    let unit = super::service::unit_settings(service)?
        .with_context(|| format!("no service called {service_name} is installed"))?;
    let address = super::local_address(
        unit.bind.unwrap_or(super::service::DEFAULT_BIND),
        unit.port.unwrap_or(super::service::DEFAULT_PORT),
    );
    let plan = super::finish::Plan {
        home: home.to_owned(),
        program,
        from: zerohead_core::version().to_owned(),
        to: to.to_owned(),
        health_wait: std::time::Duration::from_secs(60),
        poll: std::time::Duration::from_millis(250),
    };
    let machine = super::finish::SystemMachine {
        service: service.clone(),
        address,
    };
    super::finish::finish(&plan, &machine, &mut std::io::stdout()).map(drop)
}

/// The service's unit when this program was started by one: the service names itself
/// (`--service-name` or `ZEROHEAD_SERVICE_NAME`, written by `zerohead service install`), and says
/// when it is a test one. A terminal's `zerohead serve` has neither.
fn unit_of(
    service: Option<zerohead_runner::platform::service::Service>,
) -> Option<std::sync::Arc<dyn zerohead_server::update::Unit>> {
    #[cfg(feature = "test-update")]
    if let Some(unit) = test_unit() {
        return Some(unit);
    }
    Some(std::sync::Arc::new(
        zerohead_server::update::SystemUnit::new(service?),
    ))
}

/// Only with the feature `test-update` (never in a release), and only in a program with the test
/// trailer that is told `ZEROHEAD_TEST_UPDATE_FAKE_UNIT=1`: the browser test of the app
/// (`web/e2e/updates.spec.ts`) has a server that says it is the service's main process, so
/// Update now is accepted and waits for the runs going, and a helper that does nothing, so no
/// service manager is ever asked and the program is never swapped. The server waits for the
/// helper, and the test stops it.
#[cfg(feature = "test-update")]
fn test_unit() -> Option<std::sync::Arc<dyn zerohead_server::update::Unit>> {
    struct FakeUnit;
    impl zerohead_server::update::Unit for FakeUnit {
        fn name(&self) -> &str {
            "zerohead-e2e"
        }
        fn main_pid(&self) -> Result<u32, String> {
            Ok(std::process::id())
        }
        fn start_helper(&self, _: &zerohead_server::update::Helper) -> Result<(), String> {
            Ok(())
        }
        fn stop_helper(&self) -> Result<(), String> {
            Ok(())
        }
    }
    (super::test_update::settings().is_some()
        && std::env::var("ZEROHEAD_TEST_UPDATE_FAKE_UNIT").as_deref() == Ok("1"))
    .then(|| std::sync::Arc::new(FakeUnit) as std::sync::Arc<dyn zerohead_server::update::Unit>)
}

/// The options a serving release program gives the server (`plan/10` §2 and §4): its updater, its
/// own file and, when it cannot replace itself, why. A build from source has none of it.
pub fn server_options(
    built_for_updates: bool,
    service: Option<zerohead_runner::platform::service::Service>,
) -> zerohead_server::update::UpdateOptions {
    use zerohead_server::update::UpdateOptions;
    if !built_for_updates {
        return UpdateOptions::default();
    }
    let program = std::env::current_exe()
        .and_then(zerohead_runner::platform::canonicalize)
        .ok();
    let updater = make_updater();
    let why_not = match (&program, own_uid(), &updater) {
        // A release program that cannot set up its updater says so; it is not a source build.
        (_, _, Err(error)) => Some(format!(
            "zerohead could not set up checking for updates: {error}"
        )),
        (Some(program), Ok(uid), _) if can_replace(program, uid) => None,
        (Some(_), Ok(_), _) => Some(
            "zerohead is in a folder this user cannot change. Update it the way it was installed."
                .to_owned(),
        ),
        _ => Some("zerohead could not find its own program file.".to_owned()),
    };
    UpdateOptions {
        updater: updater.ok().map(std::sync::Arc::new),
        program,
        why_not,
        // Automatic mode goes on from a check to downloading, waiting for a gap and holding; where
        // the service cannot update this server `begin` says why and nothing is downloaded.
        auto_applies: true,
        unit: unit_of(service),
        timing: Default::default(),
    }
}

/// A swap that did not finish: the program itself is whole, and this says what else changed.
#[derive(Debug)]
struct SwapError(zerohead_runner::platform::program::SwapError);

impl std::fmt::Display for SwapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Could not put the new program in place ({}). ",
            self.0.error
        )?;
        if self.0.previous_removed {
            write!(
                f,
                "The program is unchanged, but the older copy kept as {PREVIOUS_FILE} was removed."
            )
        } else {
            write!(f, "Nothing was changed.")
        }
    }
}

/// Keeps the program as the previous file, then puts the checked new program in its place
/// (`zerohead_runner::platform::program::swap`: a hard link and an atomic rename on macOS and
/// Linux, two renames on Windows). At every moment `program` is whole.
fn swap(program: &Path, new: &Path) -> Result<(), SwapError> {
    zerohead_runner::platform::program::swap(program, new, &program.with_file_name(PREVIOUS_FILE))
        .map_err(SwapError)
}

// Unix: the fakes are shell scripts (`#!/bin/sh`), as in `crates/update/tests/download.rs`.
#[cfg(all(test, unix))]
mod tests {
    /// Windows' check, on a folder of this system: a folder that takes a new file is changeable,
    /// a read-only file is not, and two checks at once both see the truth.
    #[test]
    fn windows_asks_the_folder_itself_whether_it_takes_a_file() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        assert!(super::changeable_by_this_user(dir.path()));
        let both = std::thread::scope(|scope| {
            let one = scope.spawn(|| super::changeable_by_this_user(dir.path()));
            let two = scope.spawn(|| super::changeable_by_this_user(dir.path()));
            one.join().unwrap() && two.join().unwrap()
        });
        assert!(both, "two checks at once");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "no probe left"
        );
        let file = dir.path().join("zerohead");
        std::fs::write(&file, "x").unwrap();
        assert!(super::changeable_by_this_user(&file));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
        assert!(!super::changeable_by_this_user(&file));
        assert!(!super::changeable_by_this_user(&dir.path().join("missing")));
    }

    use std::cell::Cell;
    use std::os::unix::fs::PermissionsExt;
    use std::rc::Rc;

    use super::*;
    use crate::update_common::{Behaviour, Bucket, Release, Server, listing, program_saying};
    use zerohead_store::Store;

    const SERVICE: &str = "zerohead-test";

    /// What `/api/health` answers, shared with a fake helper that "starts the new version".
    type Answering = std::sync::Arc<std::sync::Mutex<Option<String>>>;

    struct FakeHost {
        service: ServiceFacts,
        serve: bool,
        asked: Rc<Cell<u32>>,
        answering: Answering,
    }

    impl Host for FakeHost {
        fn service(&self) -> ServiceFacts {
            self.asked.set(self.asked.get() + 1);
            self.service.clone()
        }
        fn serve_answers(&self) -> bool {
            self.serve
        }
        fn server_version(&self) -> Option<String> {
            self.answering.lock().unwrap().clone()
        }
    }

    /// A made-up bucket and server, a program in a temporary folder and a data folder.
    struct Fixture {
        bucket: Bucket,
        server: Server,
        programs: tempfile::TempDir,
        home: tempfile::TempDir,
        answering: Answering,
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
                answering: Answering::default(),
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
                status_command: format!("systemctl --user status {SERVICE}"),
                helper_log: format!("`journalctl --user -u {SERVICE}-update`"),
                updater: self
                    .server
                    .updater("0.1.4", &[self.bucket.key.public])
                    .with_tuning(self.server.quick()),
                host: Box::new(FakeHost {
                    service,
                    serve,
                    asked: Rc::default(),
                    answering: self.answering.clone(),
                }),
                follow: Follow {
                    every: std::time::Duration::from_millis(20),
                    answer_within: std::time::Duration::from_secs(5),
                    restart_within: std::time::Duration::from_secs(5),
                },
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
        zerohead_runner::platform::current_uid().unwrap()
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
        // Said with its time, as the helper says it.
        let ended = state.finished_at.expect("the end of an update has a time");
        assert!((now_ms() - 60_000..=now_ms()).contains(&ended), "{ended}");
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
        // A unit written before the service named itself (every 0.1.x install) has to be written
        // again once, or the server never updates itself; `service install` does that and starts
        // it, so this says that command and starts nothing (`plan/10` §10).
        assert!(
            said.contains("Start it with zerohead service --name zerohead-test install"),
            "{said}"
        );
        assert!(
            said.contains("update itself from then on"),
            "the words say why: {said}"
        );
        assert!(!said.contains("systemctl --user start"), "{said}");
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.2.0");
    }

    #[test]
    fn an_update_that_did_not_finish_is_tried_again_when_the_owner_runs_update() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        Store::open(fixture.home.path())
            .unwrap()
            .set_update_skip(Some(&zerohead_server::update::unfinished_skip("0.2.0")))
            .unwrap();
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        result.unwrap_or_else(|error| panic!("{error:#}"));
        assert!(said.contains("Updated the program to 0.2.0."), "{said}");
        assert_eq!(fixture.state().skip, None);
    }

    #[test]
    fn a_rolled_back_version_stays_skipped_for_the_owner_too() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        Store::open(fixture.home.path())
            .unwrap()
            .set_update_skip(Some("0.2.0"))
            .unwrap();
        let (result, _) = fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        assert!(err(result).contains("skipped"));
        assert_eq!(fixture.archive_requests(), 0);
    }

    struct NoPush;

    impl zerohead_server::PushTransport for NoPush {
        fn send(&self, _: &zerohead_server::PushMessage) -> Result<u16, String> {
            Err("tests do not contact push services".into())
        }
    }

    /// The service's unit as the manager says it: this process is its main one. Starting the
    /// helper runs `helper` on a thread of its own, which plays what the helper does.
    struct FakeUnit {
        helper: std::sync::Arc<dyn Fn() + Send + Sync>,
    }

    impl zerohead_server::update::Unit for FakeUnit {
        fn name(&self) -> &str {
            SERVICE
        }
        fn main_pid(&self) -> Result<u32, String> {
            Ok(std::process::id())
        }
        fn start_helper(&self, _: &zerohead_server::update::Helper) -> Result<(), String> {
            let helper = self.helper.clone();
            std::thread::spawn(move || helper());
            Ok(())
        }
        fn stop_helper(&self) -> Result<(), String> {
            Ok(())
        }
    }

    /// A real server on the fixture's data folder, updating from the fixture's stand-in site.
    fn serve(
        fixture: &Fixture,
        rt: &tokio::runtime::Runtime,
        helper: impl Fn() + Send + Sync + 'static,
    ) -> zerohead_server::Server {
        use zerohead_server::update::{UpdateOptions, UpdateTiming};
        let config = zerohead_server::Config {
            home: fixture.home.path().to_owned(),
            bind: std::net::Ipv4Addr::LOCALHOST.into(),
            port: 0,
            web_dir: Some(fixture.home.path().join("no-web-app")),
            allowed_hosts: Vec::new(),
            engine: Default::default(),
            push: Some(std::sync::Arc::new(NoPush)),
            connect_url: None,
            update: UpdateOptions {
                updater: Some(std::sync::Arc::new(
                    fixture
                        .server
                        .updater("0.1.4", &[fixture.bucket.key.public])
                        .with_tuning(fixture.server.quick()),
                )),
                program: Some(fixture.program()),
                why_not: None,
                auto_applies: false,
                unit: Some(std::sync::Arc::new(FakeUnit {
                    helper: std::sync::Arc::new(helper),
                })),
                timing: UpdateTiming {
                    first_check: std::time::Duration::from_secs(3600),
                    poll: std::time::Duration::from_millis(30),
                    ..UpdateTiming::default()
                },
            },
            harness: zerohead_server::harness::HarnessOptions {
                home: Some(fixture.home.path().join("home")),
                search: Some(Vec::new()),
                ..Default::default()
            },
            composio_cli: zerohead_server::ComposioCliOptions {
                search_path: false,
                ..Default::default()
            },
            max_runs_override: None,
        };
        rt.block_on(zerohead_server::Server::start(config)).unwrap()
    }

    /// What the helper does to the state, as the real one does: `trial`, the new version
    /// answering, then `done`.
    fn helper_that_succeeds(home: PathBuf, answering: Answering) -> impl Fn() + Send + Sync {
        move || {
            use zerohead_store::{HelperOutcome, write_update_outcome};
            std::thread::sleep(std::time::Duration::from_millis(150));
            let trial = UpdatePhase::Trial {
                version: "0.2.0".into(),
            };
            let phase = |phase: &UpdatePhase, words| {
                write_update_outcome(
                    &home,
                    &HelperOutcome {
                        phase,
                        words,
                        skip: None,
                    },
                )
                .unwrap();
            };
            phase(&trial, None);
            std::thread::sleep(std::time::Duration::from_millis(150));
            *answering.lock().unwrap() = Some("0.2.0".into());
            let done = UpdatePhase::Done {
                version: "0.2.0".into(),
            };
            phase(&done, Some(("Updated to 0.2.0.", false)));
        }
    }

    #[test]
    fn a_running_service_is_asked_and_followed_through_the_restart_to_the_new_version() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = serve(
            &fixture,
            &rt,
            helper_that_succeeds(fixture.home.path().to_owned(), fixture.answering.clone()),
        );
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::Running, true));
        result.unwrap();
        assert!(said.contains("0.2.0 is available."), "{said}");
        assert!(
            said.contains("Asked the zerohead service to update."),
            "{said}"
        );
        assert!(said.contains("Downloading 0.2.0."), "{said}");
        assert!(
            said.contains("Restarting zerohead to finish the update to 0.2.0."),
            "{said}"
        );
        assert!(said.contains("Updated to 0.2.0."), "{said}");
        // Each step once, in order.
        let at = |step: &str| said.find(step).unwrap_or_else(|| panic!("{step}: {said}"));
        assert!(at("Asked") < at("Downloading") && at("Downloading") < at("Restarting"));
        assert!(at("Restarting") < at("Updated to 0.2.0."));
        assert_eq!(said.matches("Downloading 0.2.0.").count(), 1, "{said}");
        // The server linked the program for the helper and left the swap to it.
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
        assert_eq!(
            listing(fixture.programs.path()),
            [".zerohead.new", ".zerohead.previous", "zerohead"]
        );
        assert_eq!(
            fixture.archive_requests(),
            1,
            "the server downloaded it, once"
        );
        assert_eq!(fixture.state().requested_at, None, "the request was taken");
        rt.block_on(server.shutdown());
    }

    #[test]
    fn a_rolled_back_update_is_said_in_the_words_the_helper_wrote_and_the_command_fails() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let home = fixture.home.path().to_owned();
        let answering = fixture.answering.clone();
        let server = serve(&fixture, &rt, move || {
            use zerohead_store::{HelperOutcome, write_update_outcome};
            std::thread::sleep(std::time::Duration::from_millis(200));
            // The old version is back, and answers as itself.
            *answering.lock().unwrap() = Some("0.1.4".into());
            write_update_outcome(
                &home,
                &HelperOutcome {
                    phase: &UpdatePhase::Idle,
                    words: Some(("0.2.0 did not start, so zerohead went back to 0.1.4.", true)),
                    skip: Some("0.2.0"),
                },
            )
            .unwrap();
        });
        let (result, said) = fixture.go(Action::Apply, fixture.env(ServiceFacts::Running, true));
        assert_eq!(
            err(result),
            "0.2.0 did not start, so zerohead went back to 0.1.4."
        );
        assert!(said.contains("Restarting zerohead"), "{said}");
        assert!(!said.contains("Updated to 0.2.0."), "{said}");
        assert_eq!(fixture.state().skip.as_deref(), Some("0.2.0"));
        rt.block_on(server.shutdown());
    }

    #[test]
    fn a_new_version_that_never_answers_ends_the_wait_in_words() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let rt = tokio::runtime::Runtime::new().unwrap();
        let server = serve(&fixture, &rt, || {});
        let mut env = fixture.env(ServiceFacts::Running, true);
        env.follow.restart_within = std::time::Duration::from_millis(400);
        let said = err(fixture.go(Action::Apply, env).0);
        assert!(said.contains("did not answer as 0.2.0 in time"), "{said}");
        assert!(
            said.contains("journalctl --user -u zerohead-test-update"),
            "{said}"
        );
        rt.block_on(server.shutdown());
    }

    #[test]
    fn a_running_service_that_never_answers_leaves_no_request_behind() {
        let fixture = Fixture::new(Some(Release::good("0.2.0")));
        let mut env = fixture.env(ServiceFacts::Running, true);
        env.follow.answer_within = std::time::Duration::from_millis(300);
        let said = err(fixture.go(Action::Apply, env).0);
        assert!(
            said.contains("The zerohead service did not answer"),
            "{said}"
        );
        assert_eq!(
            fixture.state().requested_at,
            None,
            "no request is left to act on later"
        );
        assert_eq!(fixture.says(&fixture.program()), "zerohead 0.1.4");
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
        // An update that did not finish is still offered: the owner's Update tries it again.
        state.skip = Some(zerohead_server::update::unfinished_skip("0.2.0"));
        assert_eq!(line(&state), "Updates: notify. 0.2.0 is available.");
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

    #[test]
    fn check_and_apply_print_sanitized_release_notes() {
        let mut release = Release::good("0.2.0");
        release.notes = Some(vec![zerohead_update::ReleaseNoteEntry {
            version: "0.2.0".into(),
            date: Some("2026-12-11".into()),
            notes: "### Added\n- \x1b[31mSafe\x1b[0m\x1b]0;evil\x07\u{202e} notes.".into(),
        }]);
        let fixture = Fixture::new(Some(release));
        let (check_res, check_out) =
            fixture.go(Action::Check, fixture.env(ServiceFacts::None, false));
        check_res.unwrap();
        assert!(check_out.contains("0.2.0 is available."), "{check_out}");
        assert!(
            check_out.contains("What's new in 0.2.0 (2026-12-11):"),
            "{check_out}"
        );
        assert!(check_out.contains("- Safe notes."), "{check_out}");
        assert!(
            !check_out.contains('\x1b'),
            "no escape sequences: {check_out:?}"
        );
        assert!(
            !check_out.contains('\u{202e}'),
            "no bidi overrides: {check_out:?}"
        );

        let (apply_res, apply_out) =
            fixture.go(Action::Apply, fixture.env(ServiceFacts::None, false));
        apply_res.unwrap();
        assert!(
            apply_out.contains("What's new in 0.2.0 (2026-12-11):"),
            "{apply_out}"
        );
        assert!(
            apply_out.contains("Updated the program to 0.2.0."),
            "{apply_out}"
        );
        let state = fixture.state();
        assert_eq!(state.installed_notes.as_ref().map(|n| n.len()), Some(1));
        assert_eq!(state.installed_notes.as_ref().unwrap()[0].version, "0.2.0");
    }
}
