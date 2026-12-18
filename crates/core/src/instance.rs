//! Install-wide settings shared across all companies (API level 53).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Default number of agent runs allowed to be active at once across the install.
pub const DEFAULT_MAX_RUNS: u32 = 2;

/// Minimum user-configurable concurrent agent run limit.
pub const MIN_MAX_RUNS: u32 = 1;

/// Maximum user-configurable concurrent agent run limit.
pub const MAX_MAX_RUNS: u32 = 64;

/// Where the effective `max_runs` limit came from for the running server process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum MaxRunsSource {
    /// No saved setting or startup override; using the default limit.
    Default,
    /// Loaded from or updated in the install's saved settings (`instance.sqlite`).
    Setting,
    /// Overridden for this process by the `--max-runs` CLI flag.
    Flag,
    /// Overridden for this process by the `ZEROHEAD_MAX_RUNS` environment variable.
    Env,
}

/// Install-wide settings returned by `instance.settings` and `instance.settings_changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InstanceSettings {
    /// Effective concurrent agent run limit for this server process.
    pub max_runs: u32,
    /// Default limit used when no saved setting or startup override is set.
    pub default_max_runs: u32,
    /// Minimum limit accepted by `instance.update_settings`.
    pub min_max_runs: u32,
    /// Maximum limit accepted by `instance.update_settings`.
    pub max_max_runs: u32,
    /// Where `max_runs` came from.
    pub max_runs_source: MaxRunsSource,
}

/// Result of `instance.settings` and `instance.update_settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InstanceSettingsResult {
    pub settings: InstanceSettings,
}

/// Params of `instance.update_settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InstanceSettingsUpdateParams {
    pub max_runs: u32,
}
