//! Automatic fallback models on quota, sign-out, or transient overload (`plan/32`).
//!
//! Pure failure classification, chain validation, pre-start target resolution, and install-wide
//! adapter cooldown management.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use zerohead_core::model::ModelSource;
use zerohead_core::{
    Actor, AdapterCooldown, AdapterKind, Agent, CompanySettings, Event, FallbackMode,
    FallbackReason, FallbackTarget, MAX_FALLBACK_CHAIN, Task, enum_str, now_ms,
};
use zerohead_store::CompanyDb;

use crate::{Engine, EngineError, Result, agent_config, openrouter};

/// Default cooldown for authentication / signed-out failures (1 hour).
pub const AUTH_COOLDOWN_MS: i64 = 60 * 60 * 1000;
/// Default cooldown for transient 429/529 quota or overload failures (15 minutes).
pub const QUOTA_COOLDOWN_MS: i64 = 15 * 60 * 1000;
/// Maximum cooldown honoured from a parsed `Retry-After` hint (1 hour).
pub const MAX_RETRY_AFTER_MS: i64 = 60 * 60 * 1000;
/// Minimum cooldown honoured from a parsed `Retry-After` hint (10 seconds).
const MIN_RETRY_AFTER_MS: i64 = 10 * 1000;

/// Whether `adapter` is one of the LLM CLI harnesses eligible for fallback.
pub fn is_harness_adapter(adapter: AdapterKind) -> bool {
    matches!(
        adapter,
        AdapterKind::ClaudeCode
            | AdapterKind::Codex
            | AdapterKind::Opencode
            | AdapterKind::Cursor
            | AdapterKind::Pi
            | AdapterKind::Antigravity
    )
}

/// Human-friendly adapter name for Inbox items and hold reasons.
pub fn adapter_display_name(adapter: AdapterKind) -> &'static str {
    match adapter {
        AdapterKind::ClaudeCode => "Claude Code",
        AdapterKind::Codex => "Codex",
        AdapterKind::Opencode => "OpenCode",
        AdapterKind::Cursor => "Cursor",
        AdapterKind::Pi => "Pi",
        AdapterKind::Antigravity => "Antigravity",
        AdapterKind::Http => "HTTP",
        AdapterKind::Process => "Process",
    }
}

/// Normalized model key used for model-scoped cooldowns (`""` when using adapter default).
pub fn model_key_from_config(config: &Value) -> String {
    config
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default()
}

/// Maximum stored length (in characters) of a cooldown `detail` string.
const MAX_COOLDOWN_DETAIL_CHARS: usize = 240;

/// Builds a clean `adapter_config` JSON object for a cross-tool fallback target, never copying
/// primary-adapter-specific keys (`permission_mode`, `disallowed_tools`, `sandbox`, etc.).
pub fn target_to_config(target: &FallbackTarget) -> Value {
    let mut map = Map::new();
    if let Some(model) = target
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("model".to_owned(), Value::String(model.to_owned()));
    }
    if let Some(provider) = target
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("provider".to_owned(), Value::String(provider.to_owned()));
    }
    if let Some(effort) = target
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        map.insert("effort".to_owned(), Value::String(effort.to_owned()));
    }
    Value::Object(map)
}

/// Builds the execution `adapter_config` for a fallback target on `agent`.
///
/// When falling back within the SAME tool (`target.adapter == agent.adapter`), inherits the
/// primary's `adapter_config` (preserving safety/tool settings such as `disallowed_tools`,
/// `allowed_tools`, `permission_mode`, and `sandbox`) and overrides ONLY `{model, provider,
/// effort}` (clearing legacy `thinking` so Pi's effort takes effect cleanly).
///
/// When switching to a DIFFERENT tool (`target.adapter != agent.adapter`), builds a clean config
/// from `{model, provider, effort}` so incompatible adapter keys never leak across tools.
pub fn target_config_for_agent(agent: &Agent, target: &FallbackTarget) -> Value {
    if target.adapter != agent.adapter {
        return target_to_config(target);
    }
    let mut map = agent
        .adapter_config
        .as_object()
        .cloned()
        .unwrap_or_default();
    match target
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(model) => {
            map.insert("model".to_owned(), Value::String(model.to_owned()));
        }
        None => {
            map.remove("model");
        }
    }
    match target
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(provider) => {
            map.insert("provider".to_owned(), Value::String(provider.to_owned()));
        }
        None => {
            map.remove("provider");
        }
    }
    match target
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(effort) => {
            map.insert("effort".to_owned(), Value::String(effort.to_owned()));
            map.remove("thinking");
        }
        None => {
            map.remove("effort");
            map.remove("thinking");
        }
    }
    Value::Object(map)
}

/// Canonical identity tuple `(adapter, provider, model)` for duplicate / self-fallback checks.
fn target_identity(adapter: AdapterKind, config: &Value) -> (AdapterKind, String, String) {
    let provider = config
        .get("provider")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    let model = config
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_ascii_lowercase();
    (adapter, provider, model)
}

/// Stable string identity for a target stored in `wakeups.attempted_fallbacks`
/// (e.g. `"claude_code:claude-opus-4-6"` or `"pi:openrouter/anthropic/claude-sonnet-4-5"`).
pub fn target_attempt_key(adapter: AdapterKind, config: &Value) -> String {
    let (adapter, provider, model) = target_identity(adapter, config);
    if provider.is_empty() {
        format!("{}:{}", enum_str(&adapter), model)
    } else {
        format!("{}:{}/{}", enum_str(&adapter), provider, model)
    }
}

/// Scrubs common secret tokens and caps length before storing a cooldown `detail` string.
pub fn sanitize_cooldown_detail(raw: &str) -> String {
    let collapsed: String = raw
        .split_whitespace()
        .map(|tok| {
            let lower = tok.to_ascii_lowercase();
            let stripped =
                tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
            let is_secret = (stripped.starts_with("sk-") && stripped.len() >= 10)
                || stripped.starts_with("xoxb-")
                || stripped.starts_with("xoxp-")
                || stripped.starts_with("xoxa-")
                || stripped.starts_with("ghp_")
                || stripped.starts_with("gho_")
                || stripped.starts_with("ghs_")
                || stripped.starts_with("github_pat_")
                || lower.starts_with("api_key=")
                || lower.starts_with("api-key=")
                || lower.starts_with("apikey=")
                || lower.starts_with("token=")
                || lower.starts_with("authorization:");
            if is_secret { "[redacted]" } else { tok }
        })
        .collect::<Vec<_>>()
        .join(" ");
    // Also redact "Bearer <token>" pairs.
    let mut words: Vec<&str> = collapsed.split(' ').collect();
    for i in 0..words.len() {
        if words[i].eq_ignore_ascii_case("bearer") && i + 1 < words.len() {
            words[i + 1] = "[redacted]";
        }
    }
    let cleaned = words.join(" ");
    if cleaned.chars().count() <= MAX_COOLDOWN_DETAIL_CHARS {
        cleaned
    } else {
        let mut out: String = cleaned
            .chars()
            .take(MAX_COOLDOWN_DETAIL_CHARS.saturating_sub(1))
            .collect();
        out.push('…');
        out
    }
}

/// Like [`target_config_for_agent`], but inherits from a task-overridden primary config
/// (`plan/49`), so a same-tool fallback keeps the run's overrides that the target does not set.
pub fn target_config_for_agent_with_primary(
    agent: &Agent,
    target: &FallbackTarget,
    primary_config: &Value,
) -> Value {
    if target.adapter != agent.adapter {
        return target_to_config(target);
    }
    let mut map = primary_config.as_object().cloned().unwrap_or_default();
    match target
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(model) => {
            map.insert("model".to_owned(), Value::String(model.to_owned()));
        }
        None => {
            map.remove("model");
        }
    }
    match target
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(provider) => {
            map.insert("provider".to_owned(), Value::String(provider.to_owned()));
        }
        None => {
            map.remove("provider");
        }
    }
    match target
        .effort
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(effort) => {
            map.insert("effort".to_owned(), Value::String(effort.to_owned()));
            map.remove("thinking");
        }
        None => {
            map.remove("effort");
            map.remove("thinking");
        }
    }
    Value::Object(map)
}

/// Copies `agent.adapter_config` in memory and overlays any per-task model and/or effort
/// override (API level 49). Never mutates the stored agent: the task's overrides apply only to
/// this run, and each override is independent (overriding only effort keeps the agent's model;
/// overriding only model keeps the agent's effort). When `effort_override` is set, legacy
/// `thinking` is cleared so Pi's effort takes effect cleanly.
pub fn overlay_task_overrides(agent: &Agent, task: Option<&Task>) -> (Value, bool) {
    let Some(task) = task.filter(|task| {
        task.assignee_agent_id.as_ref() == Some(&agent.id)
            && task.assignee_team_id.is_none()
            && task
                .model_override_set_by
                .as_ref()
                .and_then(Actor::agent_id)
                != Some(&agent.id)
    }) else {
        return (agent.adapter_config.clone(), false);
    };
    let model_override = task
        .model_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let effort_override = task
        .effort_override
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if model_override.is_none() && effort_override.is_none() {
        return (agent.adapter_config.clone(), false);
    }
    let mut map = agent
        .adapter_config
        .as_object()
        .cloned()
        .unwrap_or_default();
    if let Some(model) = model_override {
        map.insert("model".to_owned(), Value::String(model.to_owned()));
    }
    if let Some(effort) = effort_override {
        map.insert("effort".to_owned(), Value::String(effort.to_owned()));
        map.remove("thinking");
    }
    (Value::Object(map), true)
}

pub fn effective_chain(agent: &Agent, settings: &CompanySettings) -> Vec<FallbackTarget> {
    match agent.fallback_mode.unwrap_or(FallbackMode::Inherit) {
        FallbackMode::Off => Vec::new(),
        FallbackMode::Custom => agent.fallback_chain.clone(),
        FallbackMode::Inherit => {
            if !agent.fallback_chain.is_empty() {
                agent.fallback_chain.clone()
            } else {
                settings.default_fallback_chain.clone()
            }
        }
    }
}

/// Pure classifier deciding whether a failed run should trigger fallback / cooldown.
///
/// Triggers ONLY on:
/// - `FallbackReason::UsageWindow`: full subscription usage window
/// - `FallbackReason::AuthExpired`: signed out / 401 / invalid API key
/// - `FallbackReason::QuotaOverloaded`: transient 429 / 529 / rate limit / provider overloaded
///
/// Explicitly returns `None` for tool/coding errors, bad config, cancellations, timeouts,
/// budget stops, and disconnected harnesses.
pub fn classify_failure(
    adapter: AdapterKind,
    error: Option<&str>,
    observed_usage_full: bool,
) -> Option<FallbackReason> {
    if !is_harness_adapter(adapter) {
        return None;
    }
    if observed_usage_full {
        return Some(FallbackReason::UsageWindow);
    }
    let raw = error?.trim();
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();

    // Never trigger on local config, prompt, cancellation, timeout, budget, or owner disconnect.
    const NEVER_PATTERNS: &[&str] = &[
        "invalid_config",
        "invalid config",
        "invalid_prompt",
        "invalid prompt",
        "is not connected",
        "not connected",
        "project folder",
        "monthly budget",
        "spend could not be recorded",
        "timed out",
        "run cancelled",
        "cancelled by",
        "orphaned",
    ];
    if NEVER_PATTERNS.iter().any(|p| lower.contains(p)) {
        return None;
    }

    // 0. Antigravity enforces separate 5-hour / third-party / individual quota buckets per model
    // family: classify those as model-scoped `QuotaOverloaded` rather than adapter-wide
    // `UsageWindow` holds so same-tool fallback (e.g. `claude-opus-5-5` → `gemini-4-neon`) works.
    if adapter == AdapterKind::Antigravity {
        const AGY_MODEL_QUOTA_PATTERNS: &[&str] = &[
            "5-hour",
            "5 hour",
            "five-hour",
            "five hour",
            "third-party usage limit",
            "individual quota reached",
        ];
        if AGY_MODEL_QUOTA_PATTERNS.iter().any(|p| lower.contains(p)) {
            return Some(FallbackReason::QuotaOverloaded);
        }
    }

    // 1. Subscription usage window full
    const USAGE_PATTERNS: &[&str] = &[
        "usage limit",
        "usage window",
        "5-hour limit",
        "5 hour limit",
        "five hour limit",
        "five-hour limit",
        "hit your 5-hour limit",
        "7-day limit",
        "weekly limit",
        "session limit reached",
        "hit your limit",
        "out of extra usage",
        "subscription usage is full",
    ];
    if USAGE_PATTERNS.iter().any(|p| lower.contains(p)) {
        return Some(FallbackReason::UsageWindow);
    }

    // 2. Authentication / signed-out failure (real HTTP/CLI status markers)
    const AUTH_PATTERNS: &[&str] = &[
        "not logged in",
        "not signed in",
        "run 'agy login'",
        "agy login",
        "not authenticated",
        "authentication required",
        "authentication failed",
        "authentication_error",
        "unauthenticated request",
        "login required",
        "please run /login",
        "run /login",
        "token expired",
        "session expired",
        "invalid api key",
        "invalid_api_key",
        "api key is invalid",
        "http 401",
        "status 401",
        "status: 401",
        "401 unauthorized",
        "error 401",
    ];
    if AUTH_PATTERNS.iter().any(|p| lower.contains(p)) {
        return Some(FallbackReason::AuthExpired);
    }

    // 3. Transient provider quota / overloaded / rate limit (real HTTP/CLI error markers only,
    // never loose prose substrings like "overloaded" or "at capacity" inside normal output).
    const QUOTA_PATTERNS: &[&str] = &[
        "too many requests",
        "rate_limit_error",
        "rate_limit_exceeded",
        "rate limit exceeded",
        "rate limit reached",
        "hit rate limit",
        "ratelimit",
        "overloaded_error",
        "provider overloaded",
        "model is overloaded",
        "api is overloaded",
        "server is overloaded",
        "quota exceeded",
        "quota_exceeded",
        "insufficient_quota",
        "resource_exhausted",
        "resource exhausted",
        "capacity exceeded",
        "http 429",
        "status 429",
        "status: 429",
        "error 429",
        "http 529",
        "status 529",
        "status: 529",
        "error 529",
        "529 overloaded",
        "429 too many",
    ];
    if QUOTA_PATTERNS.iter().any(|p| lower.contains(p)) {
        return Some(FallbackReason::QuotaOverloaded);
    }

    None
}

/// Attempts to parse a `Retry-After` duration in milliseconds from an error message, supporting
/// `ms`, `s`/`sec`/`seconds`, `m`/`min`/`minutes`, and `h`/`hr`/`hours`, clamped to
/// `[MIN_RETRY_AFTER_MS, MAX_RETRY_AFTER_MS]`.
pub fn parse_retry_after_ms(error: &str) -> Option<i64> {
    let lower = error.to_ascii_lowercase();
    for needle in ["retry-after:", "retry after ", "retry in "] {
        if let Some(pos) = lower.find(needle) {
            let rest = lower[pos + needle.len()..].trim_start();
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(value) = digits.parse::<i64>()
                && value > 0
            {
                let after = rest[digits.len()..].trim_start();
                let unit: String = after
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect();
                let ms = match unit.as_str() {
                    "ms" | "millisecond" | "milliseconds" => value,
                    "m" | "min" | "mins" | "minute" | "minutes" => value.saturating_mul(60_000),
                    "h" | "hr" | "hrs" | "hour" | "hours" => value.saturating_mul(3_600_000),
                    _ => value.saturating_mul(1_000),
                };
                return Some(ms.clamp(MIN_RETRY_AFTER_MS, MAX_RETRY_AFTER_MS));
            }
        }
    }
    None
}

/// A resolved execution target for a wakeup.
#[derive(Debug, Clone)]
pub struct ResolvedTarget {
    /// Canonical identity key stored in `wakeups.attempted_fallbacks`.
    pub target_key: String,
    pub adapter: AdapterKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub config: Value,
    pub fallback_reason: Option<FallbackReason>,
    /// 1-based index in the effective fallback chain (`None` for primary).
    pub fallback_index: Option<i64>,
    /// Where the model came from (`plan/49`): the agent's own setting, a task override, or the
    /// fallback chain.
    pub model_source: ModelSource,
}

/// Outcome of pre-start target resolution.
#[derive(Debug, Clone)]
pub enum Resolution {
    /// Launch this target now.
    Use(ResolvedTarget),
    /// Primary and all configured fallbacks are temporarily unavailable (usage window / cooldown).
    HoldUntil {
        earliest_retry_at: i64,
        reasons: Vec<String>,
    },
    /// Primary harness is deliberately disconnected or lacks an OpenRouter key. Never fall back.
    PrimaryBlocked,
    /// Every target in the chain has already been attempted on this wakeup.
    Exhausted,
}

pub(crate) fn cooldown_covering(
    cooldowns: &[AdapterCooldown],
    adapter: AdapterKind,
    model_key: &str,
    is_openrouter: bool,
    now: i64,
) -> Option<AdapterCooldown> {
    cooldowns
        .iter()
        .filter(|cd| {
            cd.adapter == adapter
                && cd.until_at > now
                && (cd.model_key.is_empty()
                    || cd.model_key == model_key
                    || (is_openrouter && cd.model_key == "openrouter"))
        })
        .max_by_key(|cd| cd.until_at)
        .cloned()
}

impl Engine {
    /// Validates and normalizes a fallback chain before saving it on an agent or company.
    pub fn validate_fallback_chain(
        &self,
        primary: Option<(AdapterKind, &Value)>,
        chain: &[FallbackTarget],
    ) -> Result<Vec<FallbackTarget>> {
        if chain.len() > MAX_FALLBACK_CHAIN {
            return Err(EngineError::Invalid(format!(
                "At most {MAX_FALLBACK_CHAIN} fallback models are allowed."
            )));
        }
        let primary_id = primary.map(|(adapter, cfg)| target_identity(adapter, cfg));
        let mut seen = HashSet::new();
        let mut out = Vec::with_capacity(chain.len());

        for target in chain {
            if !is_harness_adapter(target.adapter) {
                return Err(EngineError::Invalid(format!(
                    "{} cannot be used as a fallback model; pick a connected agent tool.",
                    adapter_display_name(target.adapter)
                )));
            }
            if let Some(message) = self.harness_block(target.adapter)? {
                return Err(EngineError::Invalid(message));
            }
            let normalized = FallbackTarget {
                adapter: target.adapter,
                model: target
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                provider: target
                    .provider
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                effort: target
                    .effort
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            };
            let cfg = target_to_config(&normalized);
            agent_config::check_strings(&cfg).map_err(EngineError::Invalid)?;
            agent_config::prepare(normalized.adapter, None, &cfg).map_err(EngineError::Invalid)?;
            if let Some(slug) = openrouter::model_slug(normalized.adapter, &cfg)
                && let Some(problem) = openrouter::slug_problem(slug)
            {
                return Err(EngineError::Invalid(problem.to_owned()));
            }
            let identity = target_identity(normalized.adapter, &cfg);
            if primary_id.as_ref() == Some(&identity) {
                return Err(EngineError::Invalid(
                    "A fallback model cannot duplicate the agent's primary model.".to_owned(),
                ));
            }
            if !seen.insert(identity) {
                return Err(EngineError::Invalid(
                    "Duplicate model in fallback chain.".to_owned(),
                ));
            }
            out.push(normalized);
        }
        Ok(out)
    }

    /// Resolves which target (primary or fallback) should run for `agent` right now. `task`
    /// carries the task's per-task model and effort override (`plan/49`), which is layered over
    /// the agent's own settings before resolution and never written back to the agent.
    pub(crate) fn resolve_target(
        &self,
        db: &CompanyDb,
        agent: &Agent,
        task: Option<&Task>,
        attempted: &[String],
        now: i64,
    ) -> Result<Resolution> {
        let (effective_config, task_overridden) = overlay_task_overrides(agent, task);
        // Deliberately disconnected primary harness or missing primary OpenRouter key:
        // never route around an owner stop.
        if self.harness_block(agent.adapter)?.is_some()
            || self
                .openrouter_block_for_config(agent.adapter, &effective_config)?
                .is_some()
        {
            return Ok(Resolution::PrimaryBlocked);
        }

        let cooldowns = self.inner.store.list_adapter_cooldowns(now)?;
        let primary_key = target_attempt_key(agent.adapter, &effective_config);
        let primary_model_key = model_key_from_config(&effective_config);
        let primary_is_openrouter = openrouter::uses_openrouter(agent.adapter, &effective_config);
        let primary_model = effective_config
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let primary_effort = effective_config
            .get("effort")
            .or_else(|| effective_config.get("thinking"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut earliest_retry_at: Option<i64> = None;
        let mut reasons: Vec<String> = Vec::new();
        let mut primary_skip_reason: Option<FallbackReason> = None;

        // Primary target
        if !attempted.contains(&primary_key) {
            if !is_harness_adapter(agent.adapter) {
                return Ok(Resolution::Use(ResolvedTarget {
                    target_key: primary_key.clone(),
                    adapter: agent.adapter,
                    model: primary_model.clone(),
                    effort: primary_effort.clone(),
                    config: effective_config.clone(),
                    fallback_reason: None,
                    fallback_index: None,
                    model_source: if task_overridden {
                        ModelSource::TaskOverride
                    } else {
                        ModelSource::AgentDefault
                    },
                }));
            }
            if let Some((label, resets_at)) = self.usage_hold(agent.adapter, now)? {
                primary_skip_reason = Some(FallbackReason::UsageWindow);
                earliest_retry_at = Some(earliest_retry_at.map_or(resets_at, |e| e.min(resets_at)));
                reasons.push(format!(
                    "{} ({label}) usage window is full",
                    adapter_display_name(agent.adapter)
                ));
            } else if let Some(cd) = cooldown_covering(
                &cooldowns,
                agent.adapter,
                &primary_model_key,
                primary_is_openrouter,
                now,
            ) {
                primary_skip_reason = Some(cd.reason);
                earliest_retry_at =
                    Some(earliest_retry_at.map_or(cd.until_at, |e| e.min(cd.until_at)));
                let why = match cd.reason {
                    FallbackReason::AuthExpired => "is signed out",
                    FallbackReason::QuotaOverloaded => "is rate-limited",
                    FallbackReason::UsageWindow => "usage window is full",
                };
                reasons.push(format!("{} {why}", adapter_display_name(agent.adapter)));
            } else {
                return Ok(Resolution::Use(ResolvedTarget {
                    target_key: primary_key.clone(),
                    adapter: agent.adapter,
                    model: primary_model.clone(),
                    effort: primary_effort.clone(),
                    config: effective_config.clone(),
                    fallback_reason: None,
                    fallback_index: None,
                    model_source: if task_overridden {
                        ModelSource::TaskOverride
                    } else {
                        ModelSource::AgentDefault
                    },
                }));
            }
        } else {
            // Primary was already tried on this wakeup and failed; infer reason from active cooldown/usage.
            if self.usage_hold(agent.adapter, now)?.is_some() {
                primary_skip_reason = Some(FallbackReason::UsageWindow);
            } else if let Some(cd) = cooldown_covering(
                &cooldowns,
                agent.adapter,
                &primary_model_key,
                primary_is_openrouter,
                now,
            ) {
                primary_skip_reason = Some(cd.reason);
            }
        }

        // Only harness adapters can fall back.
        if !is_harness_adapter(agent.adapter) {
            return Ok(Resolution::Exhausted);
        }

        let settings = db.company_settings()?;
        let chain = effective_chain(agent, &settings);
        let primary_id = target_identity(agent.adapter, &effective_config);
        let reason_for_fallback = primary_skip_reason.unwrap_or(FallbackReason::QuotaOverloaded);

        for (i, target) in chain.iter().enumerate() {
            if !is_harness_adapter(target.adapter) {
                continue;
            }
            let cfg = target_config_for_agent_with_primary(agent, target, &effective_config);
            // Skip inherited company default entry that matches this agent's primary.
            if target_identity(target.adapter, &cfg) == primary_id {
                continue;
            }
            let target_key = target_attempt_key(target.adapter, &cfg);
            if attempted.contains(&target_key) {
                continue;
            }
            // Skip disconnected fallback harness or missing OpenRouter key silently.
            if self.harness_block(target.adapter)?.is_some() {
                reasons.push(format!(
                    "{} is disconnected",
                    adapter_display_name(target.adapter)
                ));
                continue;
            }
            if openrouter::needs_install_key(target.adapter, &cfg)
                && self
                    .openrouter_key_for_target(target.adapter, &cfg)
                    .is_err()
            {
                reasons.push("OpenRouter key is not set".to_owned());
                continue;
            }
            if let Some((label, resets_at)) = self.usage_hold(target.adapter, now)? {
                earliest_retry_at = Some(earliest_retry_at.map_or(resets_at, |e| e.min(resets_at)));
                reasons.push(format!(
                    "{} ({label}) usage window is full",
                    adapter_display_name(target.adapter)
                ));
                continue;
            }
            let mk = model_key_from_config(&cfg);
            let target_is_openrouter = openrouter::uses_openrouter(target.adapter, &cfg);
            if let Some(cd) =
                cooldown_covering(&cooldowns, target.adapter, &mk, target_is_openrouter, now)
            {
                earliest_retry_at =
                    Some(earliest_retry_at.map_or(cd.until_at, |e| e.min(cd.until_at)));
                let why = match cd.reason {
                    FallbackReason::AuthExpired => "is signed out",
                    FallbackReason::QuotaOverloaded => "is rate-limited",
                    FallbackReason::UsageWindow => "usage window is full",
                };
                reasons.push(format!("{} {why}", adapter_display_name(target.adapter)));
                continue;
            }
            return Ok(Resolution::Use(ResolvedTarget {
                target_key,
                adapter: target.adapter,
                model: target.model.clone(),
                effort: target.effort.clone(),
                config: cfg,
                fallback_reason: Some(reason_for_fallback),
                fallback_index: Some((i + 1) as i64),
                model_source: ModelSource::Fallback,
            }));
        }

        if let Some(at) = earliest_retry_at {
            return Ok(Resolution::HoldUntil {
                earliest_retry_at: at,
                reasons,
            });
        }
        Ok(Resolution::Exhausted)
    }

    /// Lists all active install-wide adapter cooldowns.
    pub fn list_adapter_cooldowns(&self) -> Result<Vec<AdapterCooldown>> {
        Ok(self.inner.store.list_adapter_cooldowns(now_ms())?)
    }

    /// Clears an adapter's cooldown(s), broadcasts `fallback.changed`, closes any `adapter_auth`
    /// Inbox item when appropriate, refreshes holds, and returns the remaining cooldowns.
    pub fn clear_adapter_cooldown(
        &self,
        adapter: AdapterKind,
        model_key: Option<&str>,
    ) -> Result<Vec<AdapterCooldown>> {
        let now = now_ms();
        self.inner
            .store
            .clear_adapter_cooldown(adapter, model_key)?;
        let cooldowns = self.inner.store.list_adapter_cooldowns(now)?;
        self.broadcast_fallback_changed(&cooldowns);
        if model_key.is_none() || model_key == Some("") {
            self.close_adapter_auth_inbox_all(adapter, now);
        }
        for company in self.inner.store.list_companies()? {
            if let Ok(db) = self.inner.store.company(&company.id) {
                let _ = db.add_activity(
                    &Actor::User,
                    "adapter.cooldown_cleared",
                    "adapter",
                    &enum_str(&adapter),
                    json!({"adapter": adapter, "model_key": model_key}),
                );
                let _ = self.refresh_holds(&company.id, &db, now);
            }
        }
        Ok(cooldowns)
    }

    /// Clears any `auth_expired` cooldown for `adapter` (called automatically when a harness is
    /// reconnected, an OpenRouter key is saved/verified, or a run on that adapter succeeds).
    pub fn clear_auth_cooldown_for_adapter(&self, adapter: AdapterKind) {
        let now = now_ms();
        match self.inner.store.clear_auth_cooldown(adapter) {
            Ok(cleared) if cleared > 0 => {
                if let Ok(cooldowns) = self.inner.store.list_adapter_cooldowns(now) {
                    self.broadcast_fallback_changed(&cooldowns);
                }
                self.close_adapter_auth_inbox_all(adapter, now);
                if let Ok(companies) = self.inner.store.list_companies() {
                    for company in companies {
                        if let Ok(db) = self.inner.store.company(&company.id) {
                            let _ = self.refresh_holds(&company.id, &db, now);
                        }
                    }
                }
            }
            Ok(_) => {
                // Even if the cooldown already expired, close any lingering auth Inbox item.
                self.close_adapter_auth_inbox_all(adapter, now);
            }
            Err(error) => {
                tracing::warn!(%error, ?adapter, "could not clear auth cooldown");
            }
        }
    }

    /// Clears OpenRouter-specific cooldowns on Pi and OpenCode without affecting direct-provider
    /// cooldowns on those adapters.
    pub fn clear_openrouter_cooldowns(&self) {
        let now = now_ms();
        match self.inner.store.clear_openrouter_cooldowns() {
            Ok(cleared) if cleared > 0 => {
                if let Ok(cooldowns) = self.inner.store.list_adapter_cooldowns(now) {
                    self.broadcast_fallback_changed(&cooldowns);
                }
                for adapter in [AdapterKind::Pi, AdapterKind::Opencode] {
                    if !self
                        .inner
                        .store
                        .has_active_auth_cooldown(adapter, now)
                        .unwrap_or(false)
                    {
                        self.close_adapter_auth_inbox_all(adapter, now);
                    }
                }
                if let Ok(companies) = self.inner.store.list_companies() {
                    for company in companies {
                        if let Ok(db) = self.inner.store.company(&company.id) {
                            let _ = self.refresh_holds(&company.id, &db, now);
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(%error, "could not clear OpenRouter cooldowns");
            }
        }
    }

    /// Records a cooldown after a classified provider failure, logs activity, broadcasts
    /// `fallback.changed`, and raises a deduplicated `adapter_auth:<adapter>` Inbox item on
    /// `FallbackReason::AuthExpired`.
    pub(crate) fn record_adapter_cooldown(
        &self,
        adapter: AdapterKind,
        model_key: &str,
        is_openrouter: bool,
        reason: FallbackReason,
        detail: &str,
        now: i64,
    ) {
        if !is_harness_adapter(adapter) {
            return;
        }
        let (stored_key, duration_ms) = match reason {
            FallbackReason::AuthExpired => {
                let key = if is_openrouter { "openrouter" } else { "" };
                (key, AUTH_COOLDOWN_MS)
            }
            FallbackReason::QuotaOverloaded => (
                model_key,
                parse_retry_after_ms(detail).unwrap_or(QUOTA_COOLDOWN_MS),
            ),
            FallbackReason::UsageWindow => return,
        };
        let sanitized_detail = sanitize_cooldown_detail(detail);
        let until_at = now.saturating_add(duration_ms);
        if let Err(error) = self.inner.store.upsert_adapter_cooldown(
            adapter,
            stored_key,
            reason,
            &sanitized_detail,
            until_at,
            now,
        ) {
            tracing::error!(%error, ?adapter, "could not record adapter cooldown");
            return;
        }
        if let Ok(cooldowns) = self.inner.store.list_adapter_cooldowns(now) {
            self.broadcast_fallback_changed(&cooldowns);
        }
        let name = adapter_display_name(adapter);
        if let Ok(companies) = self.inner.store.list_companies() {
            for company in companies {
                if let Ok(db) = self.inner.store.company(&company.id) {
                    let _ = db.add_activity(
                        &Actor::System,
                        "adapter.cooldown_set",
                        "adapter",
                        &enum_str(&adapter),
                        json!({
                            "adapter": adapter,
                            "model_key": stored_key,
                            "reason": reason,
                            "until_at": until_at,
                        }),
                    );
                    if reason == FallbackReason::AuthExpired {
                        let title = format!("{name} is signed out");
                        let body = "Agents with a fallback use their backup; others are waiting.";
                        if let Ok(item) = db.upsert_adapter_auth_inbox(adapter, &title, body, now) {
                            self.publish(
                                &company.id,
                                Event::InboxUpdated {
                                    item: Box::new(item),
                                },
                            );
                        }
                    }
                }
            }
        }
    }

    fn broadcast_fallback_changed(&self, cooldowns: &[AdapterCooldown]) {
        self.publish(
            &zerohead_core::CompanyId::from(""),
            Event::FallbackChanged {
                cooldowns: cooldowns.to_vec(),
            },
        );
    }

    fn close_adapter_auth_inbox_all(&self, adapter: AdapterKind, now: i64) {
        if let Ok(companies) = self.inner.store.list_companies() {
            for company in companies {
                if let Ok(db) = self.inner.store.company(&company.id)
                    && let Ok(Some(item)) = db.close_adapter_auth_inbox(adapter, now)
                {
                    self.publish(
                        &company.id,
                        Event::InboxUpdated {
                            item: Box::new(item),
                        },
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_usage_auth_and_quota_failures() {
        // Usage window
        assert_eq!(
            classify_failure(AdapterKind::ClaudeCode, None, true),
            Some(FallbackReason::UsageWindow)
        );
        assert_eq!(
            classify_failure(
                AdapterKind::ClaudeCode,
                Some("You have hit your limit for the 5-hour limit"),
                false
            ),
            Some(FallbackReason::UsageWindow)
        );

        // Auth expired across adapters
        for msg in [
            "Error: Not logged in. Please run /login",
            "HTTP 401 Unauthorized: token expired",
            "Authentication required to use Cursor",
            "invalid_api_key: check your OpenRouter key",
            "Unauthenticated request",
        ] {
            assert_eq!(
                classify_failure(AdapterKind::ClaudeCode, Some(msg), false),
                Some(FallbackReason::AuthExpired),
                "expected AuthExpired for {msg:?}"
            );
        }

        // Quota / overloaded across adapters
        for msg in [
            "529 overloaded_error: Overloaded",
            "HTTP 429 Too Many Requests",
            "The model is overloaded, please try again",
            "rate limit exceeded; retry-after: 120",
            "insufficient_quota on provider",
        ] {
            assert_eq!(
                classify_failure(AdapterKind::Codex, Some(msg), false),
                Some(FallbackReason::QuotaOverloaded),
                "expected QuotaOverloaded for {msg:?}"
            );
        }
    }

    #[test]
    fn never_triggers_on_coding_config_budget_timeout_prose_or_non_harness_adapters() {
        for msg in [
            "",
            "cargo test failed with exit code 101 at line 429",
            "compiler error: expected `;` on line 529",
            "the benchmark worker looked overloaded under load",
            "rate limit middleware unit test failed",
            "queue is at capacity during stress test",
            "invalid config: unknown field foo",
            "Claude Code is not connected",
            "the project folder /tmp/missing does not exist",
            "monthly budget reached",
            "run timed out after 1800s",
            "run cancelled by owner",
            "orphaned",
            "MCP tool returned error: permission denied",
        ] {
            assert_eq!(
                classify_failure(AdapterKind::ClaudeCode, Some(msg), false),
                None,
                "must NOT trigger fallback for {msg:?}"
            );
        }

        // HTTP and Process adapters are NEVER classified even on explicit 429/401.
        assert_eq!(
            classify_failure(AdapterKind::Http, Some("HTTP 429 Too Many Requests"), false),
            None
        );
        assert_eq!(
            classify_failure(AdapterKind::Process, Some("HTTP 401 Unauthorized"), false),
            None
        );
        assert_eq!(classify_failure(AdapterKind::Http, None, true), None);
    }

    #[test]
    fn parses_retry_after_units_and_clamps_to_bounds() {
        assert_eq!(
            parse_retry_after_ms("429 Too Many Requests; Retry-After: 120"),
            Some(120_000)
        );
        assert_eq!(
            parse_retry_after_ms("Rate limited, retry after 5 minutes"),
            Some(300_000)
        );
        assert_eq!(
            parse_retry_after_ms("Rate limited, retry in 2m"),
            Some(120_000)
        );
        assert_eq!(
            parse_retry_after_ms("Rate limited, retry after 1 hour"),
            Some(3_600_000)
        );
        assert_eq!(
            parse_retry_after_ms("Rate limited, retry-after: 15000ms"),
            Some(15_000)
        );
        assert_eq!(
            parse_retry_after_ms("Rate limited, retry after 2 seconds"),
            Some(MIN_RETRY_AFTER_MS)
        );
        assert_eq!(
            parse_retry_after_ms("Rate limited, retry in 99999 seconds"),
            Some(MAX_RETRY_AFTER_MS)
        );
        assert_eq!(parse_retry_after_ms("429 overloaded"), None);
    }

    #[test]
    fn sanitizes_cooldown_detail_secrets_and_length() {
        let secret = "HTTP 401 invalid key sk-ant-secret1234567890 Bearer eyJhbGciOiJIUzI1NiJ9";
        let cleaned = sanitize_cooldown_detail(secret);
        assert!(!cleaned.contains("sk-ant-secret"));
        assert!(!cleaned.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(cleaned.contains("[redacted]"));

        let long = "x".repeat(400);
        let truncated = sanitize_cooldown_detail(&long);
        assert_eq!(truncated.chars().count(), MAX_COOLDOWN_DETAIL_CHARS);
        assert!(truncated.ends_with('…'));
    }
}
