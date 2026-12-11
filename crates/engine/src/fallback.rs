//! Automatic fallback models on quota, sign-out, or transient overload (`plan/32`).
//!
//! Pure failure classification, chain validation, pre-start target resolution, and install-wide
//! adapter cooldown management.

use std::collections::HashSet;

use serde_json::{Map, Value, json};
use zerohead_core::{
    Actor, AdapterCooldown, AdapterKind, Agent, CompanySettings, Event, FallbackMode,
    FallbackReason, FallbackTarget, MAX_FALLBACK_CHAIN, enum_str, now_ms,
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

/// Whether `adapter` is one of the five LLM CLI harnesses eligible for fallback.
pub fn is_harness_adapter(adapter: AdapterKind) -> bool {
    matches!(
        adapter,
        AdapterKind::ClaudeCode
            | AdapterKind::Codex
            | AdapterKind::Opencode
            | AdapterKind::Cursor
            | AdapterKind::Pi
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

/// Builds an isolated `adapter_config` JSON object for a fallback target, never copying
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

/// Effective fallback chain for `agent` given `settings`.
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
    _adapter: AdapterKind,
    error: Option<&str>,
    observed_usage_full: bool,
) -> Option<FallbackReason> {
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

    // 1. Subscription usage window full
    const USAGE_PATTERNS: &[&str] = &[
        "usage limit",
        "usage window",
        "5-hour limit",
        "5 hour limit",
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

    // 2. Authentication / signed-out failure
    const AUTH_PATTERNS: &[&str] = &[
        "not logged in",
        "not authenticated",
        "authentication required",
        "authentication failed",
        "unauthenticated",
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

    // 3. Transient provider quota / overloaded / rate limit
    const QUOTA_PATTERNS: &[&str] = &[
        "too many requests",
        "rate limit",
        "rate_limit",
        "ratelimit",
        "overloaded",
        "provider overloaded",
        "quota exceeded",
        "insufficient_quota",
        "at capacity",
        "over capacity",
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

/// Attempts to parse a `Retry-After` duration in milliseconds from an error message, clamped to
/// `[MIN_RETRY_AFTER_MS, MAX_RETRY_AFTER_MS]`.
pub fn parse_retry_after_ms(error: &str) -> Option<i64> {
    let lower = error.to_ascii_lowercase();
    for needle in ["retry-after:", "retry after ", "retry in "] {
        if let Some(pos) = lower.find(needle) {
            let rest = lower[pos + needle.len()..].trim_start();
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(secs) = digits.parse::<i64>()
                && secs > 0
            {
                let ms = secs.saturating_mul(1000);
                return Some(ms.clamp(MIN_RETRY_AFTER_MS, MAX_RETRY_AFTER_MS));
            }
        }
    }
    None
}

/// A resolved execution target for a wakeup.
#[derive(Debug, Clone)]
pub struct ResolvedTarget {
    /// Index in `[primary, fallback_1, ..., fallback_N]` (`0` = primary).
    pub target_index: u32,
    pub adapter: AdapterKind,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub config: Value,
    pub fallback_reason: Option<FallbackReason>,
    /// 1-based index in the effective fallback chain (`None` for primary).
    pub fallback_index: Option<i64>,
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

fn cooldown_covering(
    cooldowns: &[AdapterCooldown],
    adapter: AdapterKind,
    model_key: &str,
    now: i64,
) -> Option<AdapterCooldown> {
    cooldowns
        .iter()
        .filter(|cd| {
            cd.adapter == adapter
                && cd.until_at > now
                && (cd.model_key.is_empty() || cd.model_key == model_key)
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

    /// Resolves which target (primary or fallback) should run for `agent` right now.
    pub(crate) fn resolve_target(
        &self,
        db: &CompanyDb,
        agent: &Agent,
        attempted: &[u32],
        now: i64,
    ) -> Result<Resolution> {
        // Deliberately disconnected primary harness or missing primary OpenRouter key:
        // never route around an owner stop.
        if self.harness_block(agent.adapter)?.is_some() || self.openrouter_block(agent)?.is_some() {
            return Ok(Resolution::PrimaryBlocked);
        }

        let cooldowns = self.inner.store.list_adapter_cooldowns(now)?;
        let primary_model_key = model_key_from_config(&agent.adapter_config);
        let primary_model = agent
            .adapter_config
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let primary_effort = agent
            .adapter_config
            .get("effort")
            .or_else(|| agent.adapter_config.get("thinking"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let mut earliest_retry_at: Option<i64> = None;
        let mut reasons: Vec<String> = Vec::new();
        let mut primary_skip_reason: Option<FallbackReason> = None;

        // Index 0: primary
        if !attempted.contains(&0) {
            if let Some((label, resets_at)) = self.usage_hold(agent.adapter, now)? {
                primary_skip_reason = Some(FallbackReason::UsageWindow);
                earliest_retry_at = Some(earliest_retry_at.map_or(resets_at, |e| e.min(resets_at)));
                reasons.push(format!(
                    "{} ({label}) usage window is full",
                    adapter_display_name(agent.adapter)
                ));
            } else if let Some(cd) =
                cooldown_covering(&cooldowns, agent.adapter, &primary_model_key, now)
            {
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
                    target_index: 0,
                    adapter: agent.adapter,
                    model: primary_model,
                    effort: primary_effort,
                    config: agent.adapter_config.clone(),
                    fallback_reason: None,
                    fallback_index: None,
                }));
            }
        } else {
            // Primary was already tried on this wakeup and failed; infer reason from active cooldown/usage.
            if self.usage_hold(agent.adapter, now)?.is_some() {
                primary_skip_reason = Some(FallbackReason::UsageWindow);
            } else if let Some(cd) =
                cooldown_covering(&cooldowns, agent.adapter, &primary_model_key, now)
            {
                primary_skip_reason = Some(cd.reason);
            }
        }

        // Only harness adapters can fall back.
        if !is_harness_adapter(agent.adapter) {
            return Ok(match earliest_retry_at {
                Some(at) if attempted.is_empty() => Resolution::HoldUntil {
                    earliest_retry_at: at,
                    reasons,
                },
                _ => Resolution::Exhausted,
            });
        }

        let settings = db.company_settings()?;
        let chain = effective_chain(agent, &settings);
        let primary_id = target_identity(agent.adapter, &agent.adapter_config);
        let reason_for_fallback = primary_skip_reason.unwrap_or(FallbackReason::QuotaOverloaded);

        for (i, target) in chain.iter().enumerate() {
            let target_index = (i + 1) as u32;
            if attempted.contains(&target_index) {
                continue;
            }
            if !is_harness_adapter(target.adapter) {
                continue;
            }
            let cfg = target_to_config(target);
            // Skip inherited company default entry that matches this agent's primary.
            if target_identity(target.adapter, &cfg) == primary_id {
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
            if let Some(cd) = cooldown_covering(&cooldowns, target.adapter, &mk, now) {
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
                target_index,
                adapter: target.adapter,
                model: target.model.clone(),
                effort: target.effort.clone(),
                config: cfg,
                fallback_reason: Some(reason_for_fallback),
                fallback_index: Some(i64::from(target_index)),
            }));
        }

        if attempted.is_empty()
            && let Some(at) = earliest_retry_at
        {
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

    /// Records a cooldown after a classified provider failure, logs activity, broadcasts
    /// `fallback.changed`, and raises a deduplicated `adapter_auth:<adapter>` Inbox item on
    /// `FallbackReason::AuthExpired`.
    pub(crate) fn record_adapter_cooldown(
        &self,
        adapter: AdapterKind,
        model_key: &str,
        reason: FallbackReason,
        detail: &str,
        now: i64,
    ) {
        let (stored_key, duration_ms) = match reason {
            FallbackReason::AuthExpired => ("", AUTH_COOLDOWN_MS),
            FallbackReason::QuotaOverloaded => (
                model_key,
                parse_retry_after_ms(detail).unwrap_or(QUOTA_COOLDOWN_MS),
            ),
            FallbackReason::UsageWindow => return,
        };
        let until_at = now.saturating_add(duration_ms);
        if let Err(error) = self
            .inner
            .store
            .upsert_adapter_cooldown(adapter, stored_key, reason, detail, until_at, now)
        {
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
                        let body = format!(
                            "{name} is signed out. Agents with a fallback are using their backup model; others are waiting."
                        );
                        if let Ok(item) = db.upsert_adapter_auth_inbox(adapter, &title, &body, now)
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
    }

    fn broadcast_fallback_changed(&self, cooldowns: &[AdapterCooldown]) {
        if let Ok(companies) = self.inner.store.list_companies() {
            for company in companies {
                self.publish(
                    &company.id,
                    Event::FallbackChanged {
                        cooldowns: cooldowns.to_vec(),
                    },
                );
            }
        }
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
    fn never_triggers_on_coding_config_budget_timeout_or_disconnect_errors() {
        for msg in [
            "",
            "cargo test failed with exit code 101 at line 429",
            "compiler error: expected `;` on line 529",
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
    }

    #[test]
    fn parses_retry_after_clamped_to_bounds() {
        assert_eq!(
            parse_retry_after_ms("429 Too Many Requests; Retry-After: 120"),
            Some(120_000)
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
}
