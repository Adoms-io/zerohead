//! The hold an update takes, and the trial a freshly updated server starts on (`plan/10` §4 and
//! §5).
//!
//! "No run is going" is only true at one moment unless nothing can start a run after it is read,
//! so the hold is part of the engine and is taken under the lock the scheduler holds for a whole
//! pass (`Inner::tick_lock`: plan, claim and launch). Once [`Engine::hold_for_update`] returns, no
//! pass is in the middle of claiming a wakeup, and every later pass claims nothing.
//!
//! While held or on trial the scheduler leaves the database alone: it claims no wakeup, makes no
//! heartbeat wakeup, drops none and changes none. A held wakeup stays pending, exactly as for a
//! paused agent, and runs once afterwards. `agents.run_now` answers a conflict and makes no
//! wakeup. Nothing here starts, wakes, cancels or retries a run.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::{Engine, EngineError, Inner, Result, lock};

/// What the update says about starting runs.
#[derive(Default)]
pub(crate) struct Gate {
    /// How many [`UpdateHold`]s exist.
    holds: usize,
    /// The server started on trial and the trial is not over.
    trial: bool,
}

impl Gate {
    pub(crate) fn blocked(&self) -> bool {
        self.holds > 0 || self.trial
    }
}

/// What `agents.run_now` says while no run may start.
pub const UPDATING: &str = "zerohead is updating; this run starts when it is done";

/// While this exists the engine starts no run. Dropping it lifts the hold.
pub struct UpdateHold {
    engine: Engine,
}

impl UpdateHold {
    /// How many runs are going. The runs are never cancelled for the update: each ends by itself
    /// or by its own time limit (`ZEROHEAD_RUN_TIMEOUT_S`).
    pub fn runs_going(&self) -> usize {
        self.engine.runs_going()
    }
}

impl Drop for UpdateHold {
    fn drop(&mut self) {
        let mut gate = lock(&self.engine.inner.gate);
        gate.holds = gate.holds.saturating_sub(1);
    }
}

impl Engine {
    /// Holds new runs. Waits for a scheduler pass that is in progress to finish (including the
    /// runs it claimed, which then count in [`UpdateHold::runs_going`]), then every later pass
    /// claims nothing until the returned hold is dropped.
    pub async fn hold_for_update(&self) -> UpdateHold {
        let _between_passes = self.inner.tick_lock.lock().await;
        lock(&self.inner.gate).holds += 1;
        UpdateHold {
            engine: self.clone(),
        }
    }

    /// How many runs are going, from the moment they are claimed until their end is recorded.
    pub fn runs_going(&self) -> usize {
        // Read under the lock `finish` moves a run from `active` to `ending` under, so a run is
        // never in neither.
        let active = lock(&self.inner.active);
        active.len() + self.inner.ending.load(Ordering::Acquire)
    }

    /// Whether the server is on trial after an update.
    pub fn on_trial(&self) -> bool {
        lock(&self.inner.gate).trial
    }

    /// A server that started on trial after an update starts no run until this is turned off.
    /// Call before [`Engine::start`]. Turning it on or off changes nothing else.
    pub fn set_on_trial(&self, on: bool) {
        lock(&self.inner.gate).trial = on;
    }

    /// Whether the scheduler claims nothing now: an update holds it, or the server is on trial.
    pub(crate) fn start_blocked(&self) -> bool {
        lock(&self.inner.gate).blocked()
    }

    /// For `run_now`: the gate stays locked for as long as the guard lives, so a hold cannot be
    /// taken between the check and the wakeup being made.
    pub(crate) fn run_gate(&self) -> Result<std::sync::MutexGuard<'_, Gate>> {
        let gate = lock(&self.inner.gate);
        if gate.blocked() {
            return Err(EngineError::Conflict(UPDATING.into()));
        }
        Ok(gate)
    }
}

/// A run whose end is being recorded. It counts as going until this is dropped.
pub(crate) struct Ending(Arc<Inner>);

impl Ending {
    /// Call with the `active` lock held, in the same step that removes the run from it.
    pub(crate) fn begin(inner: &Arc<Inner>) -> Ending {
        inner.ending.fetch_add(1, Ordering::AcqRel);
        Ending(inner.clone())
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.ending.fetch_sub(1, Ordering::AcqRel);
    }
}
