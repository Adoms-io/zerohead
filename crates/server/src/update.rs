//! The server's side of updating itself (`plan/10` §2, §5 and §6, milestone 4): the daily check,
//! the `update.*` methods and `update.changed`, the hold that keeps runs from being cut short, the
//! trial a freshly updated server starts on, and the request `zerohead update` writes while the
//! service runs.
//!
//! **Up to the swap only.** An update downloads and checks the release, waits for a moment with no
//! run going (the engine's hold, `zerohead_engine::Engine::hold_for_update`), and then records the
//! phase `ready`, deletes the downloaded program, lifts the hold and says that this version cannot
//! finish an update yet. The swap, the helper and the restart are milestone 5.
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
use zerohead_core::{RpcError, UpdateMode, UpdatePhase, UpdateSetModeParams, UpdateStatus, now_ms};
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
    /// Whether automatic mode goes on from a check that found a release to downloading it and
    /// waiting for a gap. **Off until milestone 5**: with no swap, doing it would download, hold
    /// and delete the release every day for nothing, so automatic mode stops after the check
    /// and records the version as available. `update.apply` by the owner is not affected.
    pub auto_applies: bool,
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
        }
    }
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
    let (result, error, available) = match outcome {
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
    store.record_update_check(&UpdateCheck {
        at: now_ms(),
        result: failure.to_string(),
        error: skip.is_none().then(|| failure.to_string()),
        available: skip.is_none().then(|| version.to_string()),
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
    shutdown: CancellationToken,
}

impl Updates {
    pub(crate) fn new(
        store: Arc<Store>,
        engine: Engine,
        harnesses: Arc<Harnesses>,
        options: UpdateOptions,
        shutdown: CancellationToken,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            engine,
            harnesses,
            options,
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
            UpdatePhase::Checking
            | UpdatePhase::Downloading { .. }
            | UpdatePhase::Waiting { .. }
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
        self.options.why_not.clone()
    }

    pub(crate) fn status(&self) -> Result<UpdateStatus, RpcError> {
        self.status_reader().read(&self.store)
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
        let ended = self.update_to_ready(hold_at_once).await;
        // The words come first: whoever follows the update reads them when the phase leaves its
        // step.
        if let Err(words) = ended {
            let store = self.store.clone();
            let _ = blocking(move || store.set_update_result(&words, Some(&words))).await;
        }
        // Whatever happened, the phase does not stay on a step nobody is doing.
        let store = self.store.clone();
        let phase = blocking(move || store.update_state().map(|state| state.phase)).await;
        if phase.is_ok_and(|phase| phase.is_going()) {
            self.set_phase(UpdatePhase::Idle).await;
        } else {
            self.announce().await;
        }
    }

    /// The steps of `plan/10` §5 up to the swap. `Err` carries the words of a step that failed.
    async fn update_to_ready(&self, hold_at_once: bool) -> Result<(), String> {
        let updater = self
            .options
            .updater
            .clone()
            .ok_or_else(|| self.why_not().unwrap_or_else(|| SOURCE_BUILD.to_owned()))?;
        let dir = self
            .options
            .program
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_owned)
            .ok_or_else(|| "zerohead could not find its own program file.".to_owned())?;

        // Ask again for the release itself: a check keeps only its words.
        let asked = updater.clone();
        let outcome = blocking(move || asked.check()).await;
        let store = self.store.clone();
        let skipped = {
            let outcome = outcome.clone();
            blocking(move || record_outcome(&store, &outcome)).await
        }
        .map_err(|error| error.to_string())?;
        let release: Release = match outcome {
            Outcome::Available(release) if !skipped => release,
            Outcome::Available(release) => {
                return Err(format!(
                    "{} was skipped: its last download could not be used. zerohead tries again \
                     when a later release appears.",
                    release.version()
                ));
            }
            Outcome::UpToDate => {
                self.set_phase(UpdatePhase::Idle).await;
                return Ok(());
            }
            other => return Err(other.to_string()),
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
                return Err(failure_words(&self.store));
            }
        };
        // The downloaded program is deleted on every way out of here: this milestone never swaps.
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
        // Milestone 5 swaps the program here, still holding. For now: the download is deleted and
        // the hold lifted before `ready` is said, so whoever reads `ready` finds both done.
        drop(downloaded);
        drop(installs);
        drop(hold);
        self.set_phase(UpdatePhase::Ready { version }).await;
        Ok(())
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

/// What a failed download left on the state, said as the one sentence the owner sees.
fn failure_words(store: &Store) -> String {
    store
        .update_state()
        .ok()
        .and_then(|state| state.result)
        .unwrap_or_else(|| "The download failed.".to_owned())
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
        let running = env!("CARGO_PKG_VERSION").to_owned();
        let running_version = semver::Version::parse(&running).ok();
        let available = state.available.clone().filter(|found| {
            semver::Version::parse(found).is_ok_and(|found| {
                running_version
                    .as_ref()
                    .is_none_or(|running| found > *running)
                    && !is_skipped(&state.skip, &found)
            })
        });
        let last_error = state
            .error
            .clone()
            .filter(|_| now_ms() - state.checked_ok_at.unwrap_or(self.started_at) > A_WEEK_MS);
        let detail = match &state.phase {
            UpdatePhase::Ready { version } => Some(ready_words(version)),
            _ => None,
        };
        let runs_going = match state.phase {
            UpdatePhase::Waiting { .. } => self.waiting_on,
            _ => 0,
        };
        Ok(UpdateStatus {
            mode: state.effective_mode(),
            running,
            available,
            phase: state.phase,
            runs_going,
            checked_at: state.checked_at,
            result: state.result,
            last_error,
            detail,
            can_update: self.why_not.is_none(),
            why_not: self.why_not,
        })
    }
}

/// What an update that stopped at `ready` says (this milestone has no swap).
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
                        let _ = blocking(move || {
                            store.change_update_phase(&expected, &UpdatePhase::Done { version })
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
        // Until milestone 5 has a swap, automatic mode stops at the check (`auto_applies`).
        Ok(Outcome::Available(_))
            if matches!(mode, Ok(UpdateMode::Auto)) && updates.options.auto_applies =>
        {
            // The status says whether it is skipped; a skipped release is not downloaded.
            let available = updates.status().map(|status| status.available.is_some());
            if available.unwrap_or(false)
                && let Err(error) = updates.begin(false).await
            {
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
            "automatic mode stops at the check until milestone 5"
        );
    }
}
