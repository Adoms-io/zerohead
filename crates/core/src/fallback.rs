//! Automatic fallback models on quota, sign-out, or transient overload (`plan/32`, API level 33).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::model::AdapterKind;

/// Maximum number of fallback targets in a chain (1 primary + up to 5 fallbacks).
pub const MAX_FALLBACK_CHAIN: usize = 5;

/// One fallback model entry in an agent's or company's ordered fallback chain.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct FallbackTarget {
    pub adapter: AdapterKind,
    /// Model slug (`claude-sonnet-4-6`, `o3`, `anthropic/claude-sonnet-4-5`, `openrouter/...`).
    /// `None` uses the adapter's default model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional provider (used by Pi, e.g. `"openrouter"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    /// Optional reasoning/thinking effort (`off`, `minimal`, `low`, `medium`, `high`, `xhigh`, `max`, `ultra`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// How an agent resolves its fallback chain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FallbackMode {
    /// Use the agent's own `fallback_chain` if non-empty, otherwise inherit the company default.
    #[default]
    Inherit,
    /// Use only the agent's own `fallback_chain` (never inherit the company default).
    Custom,
    /// Never fall back for this agent.
    Off,
}

/// Why a run fell back to a backup target or why an adapter/model was put on cooldown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum FallbackReason {
    /// Primary adapter's subscription usage window is full.
    UsageWindow,
    /// Adapter is signed out or rejected authentication.
    AuthExpired,
    /// Provider returned transient rate-limit / quota / overloaded error (429/529).
    QuotaOverloaded,
}

/// An active install-wide cooldown on an adapter (or adapter + model).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct AdapterCooldown {
    pub adapter: AdapterKind,
    /// Empty string for adapter-wide cooldowns (`auth_expired`), or normalized model slug
    /// (`quota_overloaded`).
    pub model_key: String,
    pub reason: FallbackReason,
    pub detail: String,
    pub until_at: i64,
    pub created_at: i64,
}

/// Result of `fallback.cooldowns` and `fallback.clear_cooldown`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FallbackCooldownsResult {
    pub cooldowns: Vec<AdapterCooldown>,
}

/// Params for `fallback.clear_cooldown` (local only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct FallbackClearCooldownParams {
    pub adapter: AdapterKind,
    /// When set, clears only that model's cooldown; when omitted, clears every cooldown for the
    /// adapter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_key: Option<String>,
}
