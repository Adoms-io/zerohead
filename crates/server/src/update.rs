//! The server's side of updating itself (`plan/10` §2, §5 and §6, milestone 4): the daily check,
//! the `update.*` methods and `update.changed`, the hold that keeps runs from being cut short, the
//! trial a freshly updated server starts on, and the request `zerohead update` writes while the
//! service runs.
//!
//! **Applying (milestone 5).** An update downloads and checks the release, waits for a moment with
//! no run going (the engine's hold, `zerohead_engine::Engine::hold_for_update`), hard-links the
//! program to `.zerohead.previous` and starts the helper (`zerohead update --finish`, the old
//! program, outside the unit: [`Unit::start_helper`]). The helper stops this server, copies the
//! data, swaps the program and starts the new one (`crates/cli/src/finish.rs`). The hold stays on
//! until this process stops; if the helper has not stopped it within [`UpdateTiming::helper_wait`]
//! the update is given up. A server applies an update only when it is the service's own main
//! process ([`Unit::main_pid`]).
//!
//! Nothing here creates, wakes, retries or cancels a run, and nothing here uses an agent's
//! subscription: the only things that leave this computer are the plain GETs of
//! `zerohead_update::Updater` (`plan/10` §2).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use zerohead_core::{
    ReleaseNoteEntry, RpcError, UpdateDismissNotesParams, UpdateMode, UpdatePhase,
    UpdateSetModeParams, UpdateStatus, now_ms,
};
use zerohead_engine::Engine;
use zerohead_store::{Store, StoreError, UpdateCheck};
use zerohead_update::{Failure, Outcome, Release, Updater};

use crate::harness::Harnesses;
use crate::rpc::{Failure as Refused, Outcome as Reply, params, result};

/// What a build from source says to every form of updating.
pub const SOURCE_BUILD: &str =
    "This zerohead was built from source. Update it with git pull and cargo build.";

/// What a remote device (the relay, or a local socket carried to another computer) is told when it
/// asks to change anything about updates.
pub const ON_THE_COMPUTER: &str = "Do this on the computer itself.";

/// How long a request from `zerohead update` stays worth acting on: its command stops waiting for
/// the server after 30 seconds and removes it.
const REQUEST_FRESH_MS: i64 = 30 * 1000;

/// The program kept beside the one that runs (`plan/10` §4): what the helper runs, and what a
/// rollback puts back.
pub use zerohead_update::PREVIOUS_FILE;

/// What a server that the service does not run says about updating itself (`plan/10` §4).
pub const NOT_RUN_BY_SERVICE: &str = "zerohead is not run by its service, so it cannot restart itself. If it runs as a service, run `zerohead service install` once to let it. Otherwise stop it, run `zerohead update`, and start it again.";

/// What a refused update says during the trial.
const ON_TRIAL: &str = "zerohead is finishing an update; try again in a few minutes.";

/// Said by `update.status` after a good check this long ago is the last one (`plan/10` §2): a
/// failed check is quiet until then.
const A_WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// What the server needs to check for and fetch updates. The default is no updater: a build from
/// source, or a test that does not update.
#[derive(Default)]
pub struct UpdateOptions {
    /// The updater of a release build (`Updater::new`); a test's has its own key and address.
    /// `None`: this program does not update itself and never asks.
    pub updater: Option<Arc<Updater>>,
    /// The program's own file. A download goes beside it (`.zerohead.new`), so the swap later is a
    /// rename on one file system. `None` with an updater means it could not be found.
    pub program: Option<PathBuf>,
    /// Why an update cannot be applied here, when it cannot (a folder this user cannot change).
    pub why_not: Option<String>,
    /// Whether automatic mode goes on from a check that found a release to downloading it,
    /// waiting up to an hour for a gap and holding (`plan/10` §5). A release build turns it on
    /// (`crates/cli/src/update.rs`); where the service cannot update this server it still stops at
    /// "not run by the service". `update.apply` by the owner is not affected.
    pub auto_applies: bool,
    /// The service's unit, when this program was started with one (`ZEROHEAD_SERVICE_NAME`): it
    /// applies an update itself only when the manager says this process is that unit's main
    /// process. `None`: not run by the service.
    pub unit: Option<Arc<dyn Unit>>,
    pub timing: UpdateTiming,
}

/// How long the server waits for each thing. The defaults are the ones in `plan/10`; tests make
/// them short.
#[derive(Debug, Clone)]
pub struct UpdateTiming {
    /// The first check after the server starts, so a crash loop never hammers the site.
    pub first_check: Duration,
    /// Between checks.
    pub interval: Duration,
    /// Up to this much random delay is added to each interval, so computers do not all ask at the
    /// same minute.
    pub jitter: Duration,
    /// In automatic mode, how long to wait for a moment with no run going before holding anyway.
    pub auto_wait: Duration,
    /// How often the server looks at runs going and at a request from `zerohead update`.
    pub poll: Duration,
    /// A server on trial ends the trial by itself after this long.
    pub trial_cap: Duration,
    /// How long the helper has to stop this server once it is started, before the update is
    /// given up (`plan/10` §5).
    pub helper_wait: Duration,
}

impl Default for UpdateTiming {
    fn default() -> Self {
        Self {
            first_check: Duration::from_secs(10 * 60),
            interval: Duration::from_secs(24 * 60 * 60),
            jitter: Duration::from_secs(60 * 60),
            auto_wait: Duration::from_secs(60 * 60),
            poll: Duration::from_secs(1),
            trial_cap: Duration::from_secs(3 * 60),
            helper_wait: Duration::from_secs(5 * 60),
        }
    }
}

/// The helper's start: what it is given (`zerohead update --finish --service <name> --to <version>
/// --home <data dir>`, `plan/10` §4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Helper {
    /// `.zerohead.previous`: the program that runs, linked, so a broken new one cannot break its
    /// own rollback.
    pub program: PathBuf,
    pub to: String,
    pub home: PathBuf,
}

/// The service's unit, as the server needs it. A trait so tests answer for it and never run
/// `systemctl`.
pub trait Unit: Send + Sync {
    /// The unit's name, without `.service`.
    fn name(&self) -> &str;
    /// The unit's main process id from the service manager; 0 for none.
    fn main_pid(&self) -> Result<u32, String>;
    /// Starts the helper outside the unit and returns once it is started (it stops this
    /// server, so it cannot be this server's child).
    fn start_helper(&self, helper: &Helper) -> Result<(), String>;
    /// Stops the helper (Linux: its own unit `<name>-update`, exactly; macOS: its launchd job;
    /// Windows: its scheduled task `\zerohead\<name>-update`) and returns once it is down; `Ok`
    /// when it is not running. The server gives up on a helper only after this.
    fn stop_helper(&self) -> Result<(), String>;
}

/// The helper's command line after the program: `update --finish` for this service and version,
/// and `--service-runtime` for a test service, as an argument because a Windows task gets no
/// environment of its own.
pub fn helper_args(
    service: &zerohead_runner::platform::service::Service,
    helper: &Helper,
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = [
        "update",
        "--finish",
        "--service",
        &service.name,
        "--to",
        &helper.to,
        "--home",
    ]
    .map(Into::into)
    .into();
    args.push(helper.home.clone().into_os_string());
    if service.runtime {
        args.push("--service-runtime".into());
    }
    args
}

/// The user's own service manager.
pub struct SystemUnit {
    service: zerohead_runner::platform::service::Service,
}

impl SystemUnit {
    pub fn new(service: zerohead_runner::platform::service::Service) -> Self {
        Self { service }
    }
}

impl Unit for SystemUnit {
    fn name(&self) -> &str {
        &self.service.name
    }

    fn main_pid(&self) -> Result<u32, String> {
        self.service.main_pid().map_err(|error| error.to_string())
    }

    fn start_helper(&self, helper: &Helper) -> Result<(), String> {
        use zerohead_runner::platform::service::HelperCommand;
        let mut env = Vec::new();
        // What the helper's `service install` needs to write the service as it was: the
        // terminal's `PATH` the service already has, and whether it is a test service.
        if let Some(path) = std::env::var_os("PATH") {
            env.push(("PATH".to_owned(), path));
        }
        if self.service.runtime {
            env.push(("ZEROHEAD_SERVICE_RUNTIME".to_owned(), "1".into()));
        }
        self.service
            .start_helper(&HelperCommand {
                program: helper.program.clone(),
                args: helper_args(&self.service, helper),
                env,
                log: Some(self.service.helper_log_file(&helper.home)),
            })
            .map_err(|error| error.to_string())
    }

    fn stop_helper(&self) -> Result<(), String> {
        self.service
            .stop_helper()
            .map_err(|error| error.to_string())
    }
}

/// The skip left by an update that did not finish (the helper never stopped the server): the
/// version with a build mark. It is a version that automatic updating leaves alone, exactly like a
/// rolled-back one, but the owner's Update (`update.apply`, `zerohead update`) tries it again
/// (`plan/10` §5 step 4) and forgets the mark. A rolled-back or unusable version is skipped
/// plainly, and nothing the owner presses changes that.
pub fn unfinished_skip(version: &str) -> String {
    format!("{version}+unfinished")
}

/// Forgets a skip that [`unfinished_skip`] wrote, when the owner asks for an update.
pub fn forget_unfinished_skip(store: &Store) -> Result<(), StoreError> {
    if is_unfinished(&store.update_state()?.skip) {
        store.set_update_skip(None)?;
    }
    Ok(())
}

/// Whether the skip is the one [`unfinished_skip`] wrote.
pub fn is_unfinished(skip: &Option<String>) -> bool {
    skip.as_deref()
        .and_then(|skip| semver::Version::parse(skip).ok())
        .is_some_and(|skip| skip.build.as_str() == "unfinished")
}

fn to_core_notes(notes: &[zerohead_update::ReleaseNoteEntry]) -> Option<Vec<ReleaseNoteEntry>> {
    if notes.is_empty() {
        return None;
    }
    Some(
        notes
            .iter()
            .map(|entry| ReleaseNoteEntry {
                version: entry.version.clone(),
                date: entry.date.clone(),
                notes: entry.notes.clone(),
            })
            .collect(),
    )
}

/// Writes what a check found on the update state, as `zerohead update` and the server both do.
/// Returns whether the release it found is one to leave alone (its last download could not be
/// used).
pub fn record_outcome(store: &Store, outcome: &Outcome) -> Result<bool, StoreError> {
    let state = store.update_state()?;
    let skipped = match outcome {
        Outcome::Available(release) => is_skipped(&state.skip, release.version()),
        _ => false,
    };
    // An unfinished version is left alone by automatic mode (`skipped` is true) but still offered
    // to the owner, whose Update tries it again.
    let hidden = skipped && !is_unfinished(&state.skip);
    let (result, error, available, available_notes) = match outcome {
        Outcome::UpToDate => ("Up to date.".to_owned(), None, None, None),
        Outcome::Available(release) if hidden => (
            format!("{} is available but skipped.", release.version()),
            None,
            None,
            None,
        ),
        Outcome::Available(release) => (
            outcome.to_string(),
            None,
            Some(release.version().to_string()),
            to_core_notes(release.notes()),
        ),
        // The site answered; the release is the problem, not the connection.
        Outcome::NotSigned { .. } => (outcome.to_string(), None, None, None),
        Outcome::CouldNotRead | Outcome::CouldNotReach { .. } => {
            (outcome.to_string(), Some(outcome.to_string()), None, None)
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
        available_notes,
    })?;
    Ok(skipped)
}

/// Writes why a download left nothing: a bad release is skipped until a later one appears; the
/// network's and the disk's faults are tried again.
pub fn record_failure(
    store: &Store,
    failure: &Failure,
    version: &semver::Version,
) -> Result<(), StoreError> {
    let skip = failure.skip_version().map(ToString::to_string);
    if let Some(skip) = &skip {
        store.set_update_skip(Some(skip))?;
    }
    let available_notes = if skip.is_none() {
        store.update_state()?.available_notes
    } else {
        None
    };
    store.record_update_check(&UpdateCheck {
        at: now_ms(),
        result: failure.to_string(),
        error: skip.is_none().then(|| failure.to_string()),
        available: skip.is_none().then(|| version.to_string()),
        available_notes,
    })
}

fn is_skipped(skip: &Option<String>, version: &semver::Version) -> bool {
    skip.as_deref()
        .and_then(|skip| semver::Version::parse(skip).ok())
        .is_some_and(|skip| *version <= skip)
}

fn internal(error: impl std::fmt::Display) -> RpcError {
    tracing::error!(%error, "an update request failed");
    RpcError::internal("internal error")
}

/// Runs a short database job off the async threads.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(value) => value,
        // A panic in a short job is a bug; the caller treats it like any failed job.
        Err(error) => panic!("an update job panicked: {error}"),
    }
}

/// The server's updating: one per server, shared by the methods and the supervisor.
pub(crate) struct Updates {
    store: Arc<Store>,
    engine: Engine,
    harnesses: Arc<Harnesses>,
    options: UpdateOptions,
    events: broadcast::Sender<UpdateStatus>,
    /// An update (check, download, wait) is going. One at a time.
    applying: AtomicBool,
    /// While an update waits for runs: how many are still going, for the status.
    waiting_on: std::sync::atomic::AtomicU32,
    /// When this server started, the baseline for "a week without a good answer" before any
    /// good answer.
    started_at: i64,
    /// Why the service cannot update this server (it is not the unit's main process), asked of the
    /// manager once at start: the unit's main process cannot change while this server runs.
    unit_why_not: Option<String>,
    shutdown: CancellationToken,
}

/// Asks the service manager whether this process is the unit's main process.
fn unit_why_not(unit: Option<&Arc<dyn Unit>>) -> Option<String> {
    let Some(unit) = unit else {
        return Some(NOT_RUN_BY_SERVICE.to_owned());
    };
    match unit.main_pid() {
        Ok(pid) if pid == std::process::id() => None,
        Ok(_) => Some(NOT_RUN_BY_SERVICE.to_owned()),
        Err(error) => {
            tracing::warn!(%error, "could not ask the service manager for the main process");
            Some(
                "zerohead could not ask its service manager whether it runs as the service, so it does not replace itself."
                    .to_owned(),
            )
        }
    }
}

impl Updates {
    pub(crate) async fn new(
        store: Arc<Store>,
        engine: Engine,
        harnesses: Arc<Harnesses>,
        options: UpdateOptions,
        shutdown: CancellationToken,
    ) -> Arc<Self> {
        // The manager is asked on a blocking thread: it can be slow to answer.
        let unit = options.unit.clone();
        let unit_why_not = blocking(move || unit_why_not(unit.as_ref())).await;
        Arc::new(Self {
            store,
            engine,
            harnesses,
            options,
            unit_why_not,
            events: broadcast::channel(16).0,
            applying: AtomicBool::new(false),
            waiting_on: std::sync::atomic::AtomicU32::new(0),
            started_at: now_ms(),
            shutdown,
        })
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<UpdateStatus> {
        self.events.subscribe()
    }

    /// At start, before the scheduler runs: the phase an earlier server left. A server that
    /// starts on trial starts no run until the trial ends (`plan/10` §4); anything else an
    /// earlier server was in the middle of is over, since this one is not doing it.
    pub(crate) fn on_start(&self) -> Result<bool, StoreError> {
        // A request nobody is waiting for any more (`zerohead update` gives up after
        // `REQUEST_FRESH_MS`) is not acted on by a server started later.
        self.store
            .drop_update_request_older_than(now_ms() - REQUEST_FRESH_MS)?;
        let state = self.store.update_state()?;
        match state.phase {
            UpdatePhase::Trial { .. } => {
                self.engine.set_on_trial(true);
                Ok(true)
            }
            // `Restarting` found at start: the helper never got to the trial (it stopped the old
            // server and died, or this is the old program started again), so nothing is going on.
            UpdatePhase::Checking
            | UpdatePhase::Downloading { .. }
            | UpdatePhase::Waiting { .. }
            | UpdatePhase::Restarting { .. }
            | UpdatePhase::Ready { .. } => {
                self.store.set_update_phase(&UpdatePhase::Idle)?;
                Ok(false)
            }
            UpdatePhase::Idle | UpdatePhase::Done { .. } => Ok(false),
        }
    }

    /// Runs and agent tool installs that a restart would cut.
    fn busy(&self) -> u32 {
        (self.engine.runs_going() + self.harnesses.installs_running()) as u32
    }

    /// Why this server cannot apply an update, or `None`.
    fn why_not(&self) -> Option<String> {
        if self.options.updater.is_none() {
            // A release program that could not set up its updater says why; a build from source
            // says so.
            return Some(
                self.options
                    .why_not
                    .clone()
                    .unwrap_or_else(|| SOURCE_BUILD.to_owned()),
            );
        }
        if self.options.program.is_none() && self.options.why_not.is_none() {
            return Some("zerohead could not find its own program file.".to_owned());
        }
        // The folder first: what the owner can fix there is the same whoever runs the program.
        self.options
            .why_not
            .clone()
            .or_else(|| self.unit_why_not.clone())
    }

    /// Tells every connected client the state now.
    async fn announce(&self) {
        let this = self.store.clone();
        let status = blocking({
            let updates = self.status_reader();
            move || updates.read(&this)
        })
        .await;
        match status {
            // An error only means nobody is listening.
            Ok(status) => drop(self.events.send(status)),
            Err(error) => tracing::error!(%error.message, "could not read the update state"),
        }
    }

    // `status` needs `self`; a blocking job needs `'static`. This is the small piece it reads.
    fn status_reader(&self) -> StatusReader {
        StatusReader {
            why_not: self.why_not(),
            waiting_on: self.waiting_on.load(Ordering::Relaxed),
            started_at: self.started_at,
        }
    }

    async fn set_phase(&self, phase: UpdatePhase) {
        let store = self.store.clone();
        let written = blocking(move || store.set_update_phase(&phase)).await;
        if let Err(error) = written {
            tracing::error!(%error, "could not record the update phase");
        }
        self.announce().await;
    }

    /// Asks the site now and records the answer.
    pub(crate) async fn check_now(&self) -> Result<Outcome, RpcError> {
        let Some(updater) = self.options.updater.clone() else {
            return Err(RpcError::conflict(
                self.why_not().unwrap_or_else(|| SOURCE_BUILD.to_owned()),
            ));
        };
        if self.engine.on_trial() {
            return Err(RpcError::conflict(ON_TRIAL));
        }
        if self.applying.load(Ordering::Acquire) {
            return Err(RpcError::conflict(
                "An update is going; wait for it to end.",
            ));
        }
        let outcome = tokio::task::spawn_blocking(move || updater.check())
            .await
            .map_err(internal)?;
        let store = self.store.clone();
        let recorded = {
            let outcome = outcome.clone();
            blocking(move || record_outcome(&store, &outcome)).await
        };
        recorded.map_err(internal)?;
        self.announce().await;
        Ok(outcome)
    }

    /// Starts an update: checks, downloads, waits for the runs going, and stops at `ready`
    /// (`plan/10` §5, up to the swap). It answers at once; the rest runs on a task.
    /// `hold_at_once`: the owner pressed Update, so new runs are held without waiting for a gap.
    pub(crate) async fn begin(self: &Arc<Self>, hold_at_once: bool) -> Result<(), RpcError> {
        if let Some(why) = self.why_not() {
            return Err(RpcError::conflict(why));
        }
        // On trial nothing may change the phase: it is the record that no run starts yet, and the
        // only thing that ends it is `done` or the cap (`supervise`).
        let store = self.store.clone();
        let phase = blocking(move || store.update_state().map(|state| state.phase))
            .await
            .map_err(internal)?;
        if self.engine.on_trial() || matches!(phase, UpdatePhase::Trial { .. }) {
            return Err(RpcError::conflict(ON_TRIAL));
        }
        if self.applying.swap(true, Ordering::AcqRel) {
            return Err(RpcError::conflict("An update is going already."));
        }
        let guard = Applying(self.clone());
        self.set_phase(UpdatePhase::Checking).await;
        let updates = self.clone();
        tokio::spawn(async move {
            let _applying = guard;
            updates.update(hold_at_once).await;
        });
        Ok(())
    }

    async fn update(&self, hold_at_once: bool) {
        let ended = self.update_to_the_helper(hold_at_once).await;
        // The words come first: whoever follows the update reads them when the phase leaves its
        // step.
        let failed = ended.is_err();
        match ended {
            Ok(()) => {}
            // It never began: a check or a refusal, said without a date.
            Err(Stop::Refused(words)) => {
                let store = self.store.clone();
                let _ = blocking(move || store.set_update_result(&words, Some(&words))).await;
            }
            // It began and did not finish: the end of an update, with its time.
            Err(Stop::Ended(words)) => {
                let store = self.store.clone();
                let _ =
                    blocking(move || store.set_update_end(&words, Some(&words), now_ms())).await;
            }
        }
        // Whatever happened, the phase does not stay on a step nobody is doing. `restarting` is
        // the helper's: it stays when this server is stopping (the helper goes on), and goes back
        // to `idle` only when the update was given up.
        let store = self.store.clone();
        let phase = blocking(move || store.update_state().map(|state| state.phase)).await;
        let stuck = phase.is_ok_and(|phase| {
            phase.is_going() || (failed && matches!(phase, UpdatePhase::Restarting { .. }))
        });
        if stuck {
            self.set_phase(UpdatePhase::Idle).await;
        } else {
            self.announce().await;
        }
    }

    /// The steps of `plan/10` §5 up to the helper's start and the wait for it to stop this server.
    /// `Err` carries the words of a step that failed, and whether the update had begun.
    async fn update_to_the_helper(&self, hold_at_once: bool) -> Result<(), Stop> {
        let updater = self.options.updater.clone().ok_or_else(|| {
            Stop::Refused(self.why_not().unwrap_or_else(|| SOURCE_BUILD.to_owned()))
        })?;
        let dir = self
            .options
            .program
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .ok_or_else(|| Stop::Refused("zerohead could not find its own program file.".into()))?;

        // The owner pressed Update: a version that did not finish last time is tried again.
        if hold_at_once {
            let store = self.store.clone();
            blocking(move || forget_unfinished_skip(&store))
                .await
                .map_err(|error| Stop::Refused(error.to_string()))?;
        }
        // Ask again for the release itself: a check keeps only its words.
        let asked = updater.clone();
        let outcome = blocking(move || asked.check()).await;
        let store = self.store.clone();
        let skipped = {
            let outcome = outcome.clone();
            blocking(move || record_outcome(&store, &outcome)).await
        }
        .map_err(|error| Stop::Refused(error.to_string()))?;
        let release: Release = match outcome {
            Outcome::Available(release) if !skipped => release,
            Outcome::Available(release) => {
                let store = self.store.clone();
                let unfinished = blocking(move || store.update_state())
                    .await
                    .is_ok_and(|state| is_unfinished(&state.skip));
                return Err(Stop::Refused(if unfinished {
                    format!(
                        "{} did not finish last time, so zerohead leaves it alone. Press Update \
                         to try it again.",
                        release.version()
                    )
                } else {
                    format!(
                        "{} was skipped: its last download could not be used. zerohead tries \
                         again when a later release appears.",
                        release.version()
                    )
                }));
            }
            Outcome::UpToDate => {
                self.set_phase(UpdatePhase::Idle).await;
                return Ok(());
            }
            other => return Err(Stop::Refused(other.to_string())),
        };
        let version = release.version().to_string();

        self.set_phase(UpdatePhase::Downloading {
            version: version.clone(),
        })
        .await;
        let fetched = {
            let (updater, release, dir) = (updater.clone(), release.clone(), dir.clone());
            blocking(move || updater.download(&release, &dir)).await
        };
        let fetched = match fetched {
            Ok(fetched) => fetched,
            Err(failure) => {
                let store = self.store.clone();
                let release_version = release.version().clone();
                let _ = blocking(move || record_failure(&store, &failure, &release_version)).await;
                return Err(Stop::Ended(failure_words(&self.store)));
            }
        };
        // The downloaded program is deleted on every way out of here but one: the helper has it
        // (below).
        let downloaded = RemoveOnDrop(fetched.program);

        // The phase stays `downloading` while automatic mode looks for a gap: nothing is held
        // yet, and `waiting` says runs are held.
        if !hold_at_once {
            self.wait_for_a_gap().await;
        }
        // From here nothing new starts, runs or agent tool installs. The runs going are never
        // cancelled.
        let hold = self.engine.hold_for_update().await;
        let installs = self.harnesses.hold_installs();
        // The count first, so whoever reads `waiting` never reads it with no runs going while
        // some are (nothing new can start now, so it only goes down).
        self.waiting_on.store(self.busy(), Ordering::Relaxed);
        self.set_phase(UpdatePhase::Waiting {
            version: version.clone(),
        })
        .await;
        loop {
            let busy = self.busy();
            let before = self.waiting_on.swap(busy, Ordering::Relaxed);
            if busy != before {
                self.announce().await;
            }
            if busy == 0 {
                break;
            }
            tokio::select! {
                () = tokio::time::sleep(self.options.timing.poll) => {}
                () = self.shutdown.cancelled() => {
                    self.waiting_on.store(0, Ordering::Relaxed);
                    return Ok(());
                }
            }
        }
        self.waiting_on.store(0, Ordering::Relaxed);

        // Still holding: link the program as `.zerohead.previous` and start the helper, the old
        // program, outside the unit (`plan/10` §4).
        let program =
            self.options.program.clone().ok_or_else(|| {
                Stop::Ended("zerohead could not find its own program file.".into())
            })?;
        let unit = self
            .options
            .unit
            .clone()
            .ok_or_else(|| Stop::Ended(NOT_RUN_BY_SERVICE.to_owned()))?;
        let started = {
            let (program, dir) = (program.clone(), dir.clone());
            let (unit, version, home) =
                (unit.clone(), version.clone(), self.store.root().to_owned());
            blocking(move || start_the_helper(&*unit, &program, &dir, &version, home)).await
        };
        if let Err(words) = started {
            // Nothing was stopped or swapped: the program is as it was. Not tried again by itself.
            return Err(Stop::Ended(self.give_up(&version, words).await));
        }
        self.set_phase(UpdatePhase::Restarting {
            version: version.clone(),
        })
        .await;

        // The hold stays until this process stops: the helper stops it, and a run claimed between
        // here and then would be cut by the stop.
        tokio::select! {
            () = self.shutdown.cancelled() => {
                // Stopping. Nothing is lifted or deleted: the hold must outlast the engine's own
                // shutdown, and the helper is about to rename `.zerohead.new` over the program.
                std::mem::forget(hold);
                std::mem::forget(installs);
                std::mem::forget(downloaded);
                Ok(())
            }
            () = tokio::time::sleep(self.options.timing.helper_wait) => {
                // The helper never stopped this server. The program file never changed, so the
                // next start, whenever it comes, is the old version. A helper that is only slow
                // must not stop the unit after the hold is lifted (a run could be started and
                // cut): its own unit is stopped first, then the program it would swap in is
                // deleted, then the hold goes.
                let helper = self.options.unit.clone();
                let stopped = blocking(move || helper.map(|unit| unit.stop_helper())).await;
                if let Some(Err(error)) = stopped {
                    // The helper checks for the program before it stops anything (`finish`), and
                    // it is gone below; a manager that cannot be asked is said, not waited on.
                    tracing::error!(%error, "could not stop the update helper");
                }
                drop(downloaded);
                drop(installs);
                drop(hold);
                Err(Stop::Ended(
                    self.give_up(&version, format!("The update to {version} did not finish."))
                        .await,
                ))
            }
        }
    }

    /// An update that did not go on: the version is not tried again by itself, and the words are
    /// the owner's.
    async fn give_up(&self, version: &str, words: String) -> String {
        let store = self.store.clone();
        let skip = unfinished_skip(version);
        let _ = blocking(move || store.set_update_skip(Some(&skip))).await;
        words
    }

    /// In automatic mode: waits up to the time in `UpdateTiming::auto_wait` for a moment with no
    /// run going, checking each poll. Holds nothing.
    async fn wait_for_a_gap(&self) {
        let deadline = tokio::time::Instant::now() + self.options.timing.auto_wait;
        loop {
            if self.busy() == 0 || tokio::time::Instant::now() >= deadline {
                return;
            }
            tokio::select! {
                () = tokio::time::sleep(self.options.timing.poll) => {}
                () = self.shutdown.cancelled() => return,
            }
        }
    }
}

/// Keeps the program as the previous file (replacing an older one; a hard link on macOS and
/// Linux, a copy on Windows, where the running file keeps its name) and starts the helper.
fn start_the_helper(
    unit: &dyn Unit,
    program: &Path,
    dir: &Path,
    version: &str,
    home: PathBuf,
) -> Result<(), String> {
    let previous = dir.join(PREVIOUS_FILE);
    zerohead_runner::platform::program::keep_previous(program, &previous)
        .map_err(|error| format!("Could not keep the program for a way back ({error})."))?;
    unit.start_helper(&Helper {
        program: previous,
        to: version.to_owned(),
        home,
    })
    .map_err(|error| format!("Could not start the update ({error})."))
}

/// What a failed download left on the state, said as the one sentence the owner sees.
fn failure_words(store: &Store) -> String {
    store
        .update_state()
        .ok()
        .and_then(|state| state.result)
        .unwrap_or_else(|| "The download failed.".to_owned())
}

/// Why an update stopped before the helper had the server.
enum Stop {
    /// It never began (a check failed, a version is skipped): said without a date.
    Refused(String),
    /// It began and did not finish: the end of an update, said with its time.
    Ended(String),
}

/// Gives the "an update is going" flag back, however the task ends.
struct Applying(Arc<Updates>);

impl Drop for Applying {
    fn drop(&mut self) {
        self.0.applying.store(false, Ordering::Release);
    }
}

/// Deletes the downloaded program when the update is over.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// What `status` reads besides the database, so it can run on a blocking thread.
struct StatusReader {
    why_not: Option<String>,
    waiting_on: u32,
    started_at: i64,
}

impl StatusReader {
    fn read(self, store: &Store) -> Result<UpdateStatus, RpcError> {
        let state = store.update_state().map_err(internal)?;
        let running = zerohead_core::version().to_owned();
        let running_version = semver::Version::parse(&running).ok();
        let available = state.available.clone().filter(|found| {
            semver::Version::parse(found).is_ok_and(|found| {
                running_version
                    .as_ref()
                    .is_none_or(|running| found > *running)
                    && (is_unfinished(&state.skip) || !is_skipped(&state.skip, &found))
            })
        });
        let mode = state.effective_mode();
        let available_notes = available
            .as_ref()
            .and(state.available_notes)
            .filter(|notes| !notes.is_empty());
        let installed_notes = state
            .installed_notes
            .filter(|entries| entries.first().is_some_and(|e| e.version == running));
        let whats_new_unseen = installed_notes
            .as_ref()
            .map(|_| state.seen_notes_version.as_deref() != Some(running.as_str()));
        let last_error = state
            .error
            .clone()
            .filter(|_| now_ms() - state.checked_ok_at.unwrap_or(self.started_at) > A_WEEK_MS);
        let detail = match &state.phase {
            UpdatePhase::Ready { version } => Some(ready_words(version)),
            UpdatePhase::Restarting { version } => {
                Some(format!("Restarting to finish the update to {version}."))
            }
            _ => None,
        };
        let runs_going = match state.phase {
            UpdatePhase::Waiting { .. } => self.waiting_on,
            _ => 0,
        };
        Ok(UpdateStatus {
            mode,
            running,
            available,
            available_notes,
            installed_notes,
            whats_new_unseen,
            phase: state.phase,
            runs_going,
            checked_at: state.checked_at,
            result: state.result,
            finished_at: state.finished_at,
            last_error,
            detail,
            can_update: self.why_not.is_none(),
            why_not: self.why_not,
        })
    }
}

/// What a database left at `ready` by milestone 4 says (that milestone had no swap; this one never
/// writes `ready`).
pub fn ready_words(version: &str) -> String {
    format!(
        "zerohead {version} was downloaded and checked, and no run was going, but this version \
         cannot finish an update yet. Nothing was changed."
    )
}

/// The methods. `remote`: the connection came through the relay (or a local socket carried to
/// another computer): it may see the state and nothing else.
pub(crate) async fn dispatch(
    state: &crate::AppState,
    method: &str,
    raw: serde_json::Value,
    remote: bool,
) -> Reply<serde_json::Value> {
    let updates = state.updates.clone();
    if remote && method != "update.status" {
        return Err(RpcError::conflict(ON_THE_COMPUTER).into());
    }
    let read = |updates: Arc<Updates>| async move {
        let store = updates.store.clone();
        let reader = updates.status_reader();
        blocking(move || reader.read(&store)).await
    };
    match method {
        "update.status" => result(read(updates).await?),
        "update.check" => {
            updates.check_now().await?;
            result(read(updates).await?)
        }
        "update.apply" => {
            updates.begin(true).await?;
            result(read(updates).await?)
        }
        "update.set_mode" => {
            let UpdateSetModeParams { mode } = params(raw)?;
            let store = updates.store.clone();
            blocking(move || store.set_update_mode(mode))
                .await
                .map_err(internal)?;
            updates.announce().await;
            result(read(updates).await?)
        }
        "update.dismiss_notes" => {
            let UpdateDismissNotesParams { version } = params(raw)?;
            let version = version.trim().to_owned();
            if version.is_empty() || version.len() > 64 {
                return Err(Refused(RpcError::invalid(
                    "version must be 1 to 64 characters",
                )));
            }
            let store = updates.store.clone();
            blocking(move || store.dismiss_update_notes(&version))
                .await
                .map_err(internal)?;
            updates.announce().await;
            result(read(updates).await?)
        }
        other => Err(Refused(RpcError::invalid(format!(
            "unknown method `{other}`"
        )))),
    }
}

/// The supervisor: the trial, the request `zerohead update` writes, and the daily check.
pub(crate) async fn supervise(updates: Arc<Updates>, on_trial: bool) {
    let timing = updates.options.timing.clone();
    let started = tokio::time::Instant::now();
    let mut trial_deadline = on_trial.then(|| started + timing.trial_cap);
    let mut next_check = started + timing.first_check;
    let mut tick = tokio::time::interval(timing.poll.max(Duration::from_millis(1)));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = updates.shutdown.cancelled() => return,
        }
        if let Some(deadline) = trial_deadline {
            let store = updates.store.clone();
            let phase = blocking(move || store.update_state().map(|state| state.phase)).await;
            let over = match phase {
                Ok(UpdatePhase::Trial { version }) => {
                    if tokio::time::Instant::now() >= deadline {
                        // The helper is gone or slow; this server answers, so it works.
                        let store = updates.store.clone();
                        let expected = UpdatePhase::Trial {
                            version: version.clone(),
                        };
                        // The new version runs: the update finished, as the helper's `done` says,
                        // with its words and time in the same step.
                        let _ = blocking(move || {
                            let words = format!("Updated to {version}.");
                            store.end_update_phase(
                                &expected,
                                &UpdatePhase::Done { version },
                                &words,
                                now_ms(),
                            )
                        })
                        .await;
                        true
                    } else {
                        false
                    }
                }
                // The helper wrote `done`: the trial is over.
                Ok(UpdatePhase::Done { .. }) => true,
                // Nothing else ends it before the cap: not a request, not a check, not a phase
                // some other step wrote.
                Ok(_) | Err(_) => tokio::time::Instant::now() >= deadline,
            };
            if over {
                updates.engine.set_on_trial(false);
                trial_deadline = None;
                updates.announce().await;
            }
        }
        // A request from `zerohead update` while the service runs.
        let store = updates.store.clone();
        if matches!(
            blocking(move || store.take_update_request()).await,
            Ok(true)
        ) {
            if let Err(error) = updates.begin(true).await {
                // The request is answered in words, unless an update is going: then the request
                // only follows it, and its words stay. Taking the request moved an idle phase to
                // `checking`; that goes back to `idle` (after the words are written, so whoever
                // follows the request reads them), and any other phase, the trial's above all, is
                // left alone.
                if !updates.applying.load(Ordering::Acquire) {
                    let store = updates.store.clone();
                    let words = error.message;
                    let _ = blocking(move || {
                        store.set_update_result(&words, Some(&words))?;
                        store
                            .change_update_phase(&UpdatePhase::Checking, &UpdatePhase::Idle)
                            .map(drop)
                    })
                    .await;
                }
                updates.announce().await;
            }
            continue;
        }
        if tokio::time::Instant::now() < next_check {
            continue;
        }
        next_check = tokio::time::Instant::now() + timing.interval + jitter(timing.jitter);
        // On a task of its own: a slow site must not delay taking a request.
        tokio::spawn(daily_check(updates.clone()));
    }
}

/// The daily check (`plan/10` §2): in the mode off nothing is asked, and only a release program
/// asks at all.
async fn daily_check(updates: Arc<Updates>) {
    let store = updates.store.clone();
    let mode = blocking(move || store.update_state().map(|state| state.effective_mode())).await;
    if updates.options.updater.is_none()
        || !matches!(mode, Ok(UpdateMode::Notify | UpdateMode::Auto))
    {
        return;
    }
    match updates.check_now().await {
        // Automatic mode goes on to download, wait for a gap and hold (`auto_applies`); where the
        // service cannot update this server, `begin` says why and nothing is downloaded.
        Ok(Outcome::Available(release))
            if matches!(mode, Ok(UpdateMode::Auto)) && updates.options.auto_applies =>
        {
            // A skipped release (rolled back, unusable, or unfinished: the status still offers
            // that one to the owner) is not downloaded by itself.
            let store = updates.store.clone();
            let skipped = blocking(move || store.update_state())
                .await
                .map_or(true, |state| is_skipped(&state.skip, release.version()));
            if !skipped && let Err(error) = updates.begin(false).await {
                tracing::info!(why = %error.message, "no automatic update");
            }
        }
        Ok(_) => {}
        Err(error) => tracing::info!(why = %error.message, "the daily check did not run"),
    }
}

/// A random time up to `most`.
fn jitter(most: Duration) -> Duration {
    let mut bytes = [0u8; 8];
    if most.is_zero() || getrandom::fill(&mut bytes).is_err() {
        return Duration::ZERO;
    }
    let fraction = u64::from_le_bytes(bytes) as f64 / u64::MAX as f64;
    most.mul_f64(fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refusal_the_code_says_is_the_one_the_plan_quotes() {
        let plan = include_str!("../../../plan/05-technical-design.md");
        assert!(plan.contains(NOT_RUN_BY_SERVICE), "plan/05 §7 differs");
    }

    #[test]
    fn only_an_unfinished_update_is_forgotten_by_the_owners_update() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let skip = |store: &Store| store.update_state().unwrap().skip;
        store.set_update_skip(Some("0.2.0")).unwrap();
        forget_unfinished_skip(&store).unwrap();
        assert_eq!(skip(&store).as_deref(), Some("0.2.0"), "a rollback stays");
        store
            .set_update_skip(Some(&unfinished_skip("0.2.0")))
            .unwrap();
        assert!(is_skipped(
            &skip(&store),
            &semver::Version::parse("0.2.0").unwrap()
        ));
        assert!(!is_skipped(
            &skip(&store),
            &semver::Version::parse("0.2.1").unwrap()
        ));
        forget_unfinished_skip(&store).unwrap();
        assert_eq!(skip(&store), None);
    }

    #[test]
    fn the_default_timings_are_the_ones_in_the_plan() {
        let timing = UpdateTiming::default();
        assert_eq!(timing.first_check, Duration::from_secs(10 * 60));
        assert_eq!(timing.interval, Duration::from_secs(24 * 60 * 60));
        assert_eq!(timing.jitter, Duration::from_secs(60 * 60));
        assert_eq!(timing.auto_wait, Duration::from_secs(60 * 60));
        assert_eq!(timing.poll, Duration::from_secs(1));
        assert_eq!(timing.trial_cap, Duration::from_secs(3 * 60));
        assert!(
            !UpdateOptions::default().auto_applies,
            "only a release program applies by itself (`crates/cli/src/update.rs`)"
        );
        assert_eq!(timing.helper_wait, Duration::from_secs(5 * 60));
    }
}
