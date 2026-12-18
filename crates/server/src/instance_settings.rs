//! Install-wide settings state (`max_runs`), persisted in `instance.sqlite` and broadcast to
//! signed-in sessions when changed (API level 53).

use std::sync::Mutex;

use tokio::sync::broadcast;
use zerohead_core::{
    DEFAULT_MAX_RUNS, InstanceSettings, MAX_MAX_RUNS, MIN_MAX_RUNS, MaxRunsSource, RpcError,
};
use zerohead_engine::Engine;
use zerohead_store::{Store, StoreError};

/// Setting key in `instance.sqlite`'s `settings` table.
pub const MAX_RUNS_SETTING: &str = "max_runs";

/// An explicit startup override for `max_runs`, winning over `instance.sqlite` for this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaxRunsOverride {
    /// Set via the `--max-runs` CLI flag.
    Flag(usize),
    /// Set via the `ZEROHEAD_MAX_RUNS` environment variable.
    Env(usize),
}

impl MaxRunsOverride {
    pub fn value(self) -> usize {
        match self {
            Self::Flag(value) | Self::Env(value) => value,
        }
    }

    pub fn source(self) -> MaxRunsSource {
        match self {
            Self::Flag(_) => MaxRunsSource::Flag,
            Self::Env(_) => MaxRunsSource::Env,
        }
    }
}

/// Resolves the startup `max_runs` value and its source using:
/// 1. Explicit `--max-runs` / `ZEROHEAD_MAX_RUNS` override.
/// 2. Saved `instance.sqlite` setting `max_runs` (must parse as `1..=64`; invalid values warn and
///    fall back to the default).
/// 3. `default_max_runs` (from `EngineConfig.max_runs`, defaulting to `2`).
pub(crate) fn resolve_startup_max_runs(
    store: &Store,
    override_value: Option<MaxRunsOverride>,
    default_max_runs: usize,
) -> Result<(usize, MaxRunsSource), StoreError> {
    if let Some(over) = override_value {
        return Ok((over.value(), over.source()));
    }
    if let Some(raw) = store.get_setting(MAX_RUNS_SETTING)? {
        match raw.trim().parse::<u32>() {
            Ok(value) if (MIN_MAX_RUNS..=MAX_MAX_RUNS).contains(&value) => {
                return Ok((value as usize, MaxRunsSource::Setting));
            }
            _ => {
                tracing::warn!(
                    key = MAX_RUNS_SETTING,
                    value = %raw,
                    default = default_max_runs,
                    "ignoring invalid saved max_runs setting; expected integer in {MIN_MAX_RUNS}..={MAX_MAX_RUNS}"
                );
            }
        }
    }
    Ok((default_max_runs, MaxRunsSource::Default))
}

/// Serializes writes to `max_runs` and broadcasts [`InstanceSettings`] snapshots.
pub(crate) struct InstanceSettingsRuntime {
    override_source: Option<MaxRunsSource>,
    source: Mutex<MaxRunsSource>,
    events: broadcast::Sender<InstanceSettings>,
}

impl InstanceSettingsRuntime {
    pub(crate) fn new(source: MaxRunsSource, override_value: Option<MaxRunsOverride>) -> Self {
        let (events, _) = broadcast::channel(16);
        Self {
            override_source: override_value.map(MaxRunsOverride::source),
            source: Mutex::new(source),
            events,
        }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<InstanceSettings> {
        self.events.subscribe()
    }

    pub(crate) fn current(&self, engine: &Engine) -> InstanceSettings {
        let source = *self
            .source
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let max_runs = u32::try_from(engine.max_runs()).unwrap_or(u32::MAX);
        InstanceSettings {
            max_runs,
            default_max_runs: DEFAULT_MAX_RUNS,
            min_max_runs: MIN_MAX_RUNS,
            max_max_runs: MAX_MAX_RUNS,
            max_runs_source: source,
        }
    }

    pub(crate) fn update_max_runs(
        &self,
        store: &Store,
        engine: &Engine,
        max_runs: u32,
    ) -> Result<InstanceSettings, RpcError> {
        if let Some(source) = self.override_source {
            let message = match source {
                MaxRunsSource::Flag => "Runs at once is overridden by --max-runs for this process.",
                MaxRunsSource::Env => {
                    "Runs at once is overridden by ZEROHEAD_MAX_RUNS for this process."
                }
                MaxRunsSource::Default | MaxRunsSource::Setting => unreachable!(),
            };
            return Err(RpcError::conflict(message));
        }
        if !(MIN_MAX_RUNS..=MAX_MAX_RUNS).contains(&max_runs) {
            return Err(RpcError::invalid(format!(
                "max_runs must be between {MIN_MAX_RUNS} and {MAX_MAX_RUNS}"
            )));
        }
        let mut source_guard = self
            .source
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        store
            .set_setting(MAX_RUNS_SETTING, &max_runs.to_string())
            .map_err(|error| {
                tracing::error!(%error, "could not save max_runs setting");
                RpcError::internal("internal error")
            })?;
        engine.set_max_runs(max_runs as usize);
        *source_guard = MaxRunsSource::Setting;
        let settings = InstanceSettings {
            max_runs,
            default_max_runs: DEFAULT_MAX_RUNS,
            min_max_runs: MIN_MAX_RUNS,
            max_max_runs: MAX_MAX_RUNS,
            max_runs_source: MaxRunsSource::Setting,
        };
        let _ = self.events.send(settings.clone());
        Ok(settings)
    }
}
