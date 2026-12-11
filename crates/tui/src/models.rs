//! Model catalogs, effort labels, and curated fallbacks for the Terminal UI (`plan/30`).
//!
//! Gated on [`MODEL_CATALOG_API_LEVEL`] (32). Computers below that level keep using the built-in
//! fallback labels and plain model/thinking behavior.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;
use zerohead_core::AdapterKind;
use zerohead_core::harness::{
    EffortLevel, HarnessModels, ModelOption, ModelSource, OpenRouterModelsResult,
};

/// First API level that exposes `harness.models`, `openrouter.models`, `harness.models_updated`,
/// `openrouter.models_updated`, and unified `effort` across all five harnesses (`plan/30`).
pub const MODEL_CATALOG_API_LEVEL: u32 = 32;

/// Cached model catalogs for the currently shown computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelCatalogs {
    pub harnesses: HashMap<AdapterKind, HarnessModels>,
    pub openrouter: Option<OpenRouterModelsResult>,
}

impl ModelCatalogs {
    /// Returns the discovered/cached catalog for `harness`, or the built-in curated fallback.
    pub fn harness_catalog(&self, harness: AdapterKind) -> HarnessModels {
        self.harnesses
            .get(&harness)
            .cloned()
            .filter(|c| !c.models.is_empty())
            .unwrap_or_else(|| fallback_catalog(harness))
    }

    /// Returns the OpenRouter model list, falling back to the curated list when not yet fetched.
    pub fn openrouter_models(&self) -> Vec<ModelOption> {
        self.openrouter
            .as_ref()
            .filter(|r| !r.models.is_empty())
            .map(|r| r.models.clone())
            .unwrap_or_else(fallback_openrouter_models)
    }

    /// Plain-English tier & model count summary for Settings → Agent tools
    /// (e.g. `"Claude Max · 14 models"` or `"14 models"`).
    pub fn tier_summary(&self, harness: AdapterKind) -> Option<String> {
        let catalog = self.harnesses.get(&harness)?;
        let count = catalog.models.len();
        let noun = if count == 1 { "model" } else { "models" };
        let note = catalog
            .account_note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (note, catalog.source) {
            (Some(note), _) => Some(format!("{note} · {count} {noun}")),
            (None, ModelSource::Discovered) => Some(format!("{count} {noun}")),
            (None, ModelSource::Fallback) if catalog.problem.is_some() => {
                Some(format!("Built-in list · {count} {noun}"))
            }
            (None, ModelSource::Fallback) => None,
        }
    }

    /// Non-fatal discovery problem for `harness`, if any.
    pub fn catalog_problem(&self, harness: AdapterKind) -> Option<&str> {
        self.harnesses
            .get(&harness)
            .and_then(|c| c.problem.as_deref())
    }
}

/// Human-readable label for an [`EffortLevel`].
pub fn effort_label(level: EffortLevel) -> &'static str {
    match level {
        EffortLevel::Off => "Off",
        EffortLevel::Minimal => "Minimal",
        EffortLevel::Low => "Low",
        EffortLevel::Medium => "Medium",
        EffortLevel::High => "High",
        EffortLevel::Xhigh => "Extra high",
        EffortLevel::Max => "Max",
        EffortLevel::Ultra => "Ultra",
    }
}

/// Human-readable label for a raw effort string, if valid.
pub fn effort_str_label(raw: &str) -> Option<&'static str> {
    EffortLevel::from_name(raw).map(effort_label)
}

/// Resolves a saved model string against a catalog's `models`, returning the matching
/// [`ModelOption`] and, when `saved_id` was a Cursor effort-variant ID, the implied effort.
pub fn resolve_model<'a>(
    models: &'a [ModelOption],
    saved_id: &str,
) -> Option<(&'a ModelOption, Option<EffortLevel>)> {
    let trimmed = saved_id.trim();
    if trimmed.is_empty() {
        return models.iter().find(|m| m.is_default).map(|m| (m, None));
    }
    if let Some(m) = models.iter().find(|m| m.id == trimmed) {
        return Some((m, None));
    }
    if let Some(m) = models
        .iter()
        .find(|m| m.resolved_id.as_deref() == Some(trimmed))
    {
        return Some((m, None));
    }
    for m in models {
        if let Some((&effort, _)) = m
            .effort_model_ids
            .iter()
            .find(|(_, variant)| variant.as_str() == trimmed)
        {
            return Some((m, Some(effort)));
        }
    }
    None
}

/// Human-readable display label for a saved `model` string (never shows a raw alias when a label
/// is known).
pub fn model_display_label(harness: AdapterKind, models: &[ModelOption], saved_id: &str) -> String {
    let trimmed = saved_id.trim();
    if trimmed.is_empty() {
        return match models.iter().find(|m| m.is_default) {
            Some(def) => format!("Default ({})", def.label),
            None => "Default".to_owned(),
        };
    }
    if let Some((opt, _)) = resolve_model(models, trimmed) {
        return opt.label.clone();
    }
    if let Some(legacy) = legacy_model_label(harness, trimmed) {
        return legacy.to_owned();
    }
    trimmed.to_owned()
}

/// Display label for an agent's saved OpenRouter model slug.
pub fn openrouter_display_label(models: &[ModelOption], slug: &str) -> String {
    let trimmed = slug.trim();
    if trimmed.is_empty() {
        return match models.iter().find(|m| m.is_default) {
            Some(def) => format!("Default ({})", def.label),
            None => "Default".to_owned(),
        };
    }
    if let Some((opt, _)) = resolve_model(models, trimmed) {
        return opt.label.clone();
    }
    trimmed.to_owned()
}

/// Union of effort levels supported across a catalog (used when `"Other model…"` is active).
pub fn union_effort_levels(models: &[ModelOption]) -> Vec<EffortLevel> {
    let present: BTreeSet<EffortLevel> = models
        .iter()
        .flat_map(|m| m.effort_levels.iter().copied())
        .collect();
    if present.is_empty() {
        return Vec::new();
    }
    EffortLevel::ALL
        .into_iter()
        .filter(|l| present.contains(l))
        .collect()
}

/// Extracts the OpenRouter slug (without `openrouter/` prefix) if `config` routes through
/// OpenRouter, otherwise returns the raw `model` string from `config`.
pub fn config_model_for_catalog(harness: AdapterKind, config: &Value) -> (bool, Option<&str>) {
    if let Some(slug) = crate::openrouter::model_slug(harness, config) {
        return (true, Some(slug).filter(|s| !s.trim().is_empty()));
    }
    let model = config
        .get("model")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty());
    (false, model)
}

/// Human-readable label for legacy model aliases saved before discovery existed.
pub fn legacy_model_label(harness: AdapterKind, id: &str) -> Option<&'static str> {
    match (harness, id) {
        (AdapterKind::ClaudeCode, "opus") => Some("Claude Opus"),
        (AdapterKind::ClaudeCode, "sonnet") => Some("Claude Sonnet"),
        (AdapterKind::ClaudeCode, "haiku") => Some("Claude Haiku"),
        (AdapterKind::ClaudeCode, "fable") => Some("Claude Fable"),
        (AdapterKind::ClaudeCode, "sonnet[1m]") => Some("Claude Sonnet (1M context)"),
        (AdapterKind::ClaudeCode, "opus[1m]") => Some("Claude Opus (1M context)"),
        (AdapterKind::ClaudeCode, "opusplan") => Some("Claude Opus (Plan) + Sonnet"),
        (AdapterKind::Codex, "gpt-6.2-sol") => Some("GPT-6.2 Sol"),
        (AdapterKind::Codex, "gpt-6.2-astra") => Some("GPT-6.2 Astra"),
        (AdapterKind::Codex, "gpt-6-luna") => Some("GPT-6 Luna"),
        (AdapterKind::Codex, "gpt-5.6-luna") => Some("GPT-5.6 Luna"),
        (AdapterKind::Cursor, "auto") => Some("Auto"),
        (AdapterKind::Cursor, "gpt-5") => Some("GPT-5"),
        (AdapterKind::Cursor, "sonnet-4-thinking") => Some("Claude Sonnet 4 Thinking"),
        (AdapterKind::Antigravity, "gemini-4-neon") => Some("Gemini 4 Neon"),
        (AdapterKind::Antigravity, "gemini-4-carbon") => Some("Gemini 4 Carbon"),
        (AdapterKind::Antigravity, "gemini-4-hydrogen") => Some("Gemini 4 Hydrogen"),
        (AdapterKind::Antigravity, "gemini-pro-orchestrator-neon") => Some("Orchestrator (Neon)"),
        (AdapterKind::Antigravity, "gemini-pro-orchestrator") => Some("Orchestrator (Carbon)"),
        (AdapterKind::Antigravity, "gemini-pro-orchestrator-argon") => Some("Orchestrator (Argon)"),
        (AdapterKind::Antigravity, "claude-opus-5-5") => Some("Claude Opus 5.5"),
        (AdapterKind::Antigravity, "claude-sonnet-5-5") => Some("Claude Sonnet 5.5"),
        _ => None,
    }
}

/// Built-in curated fallback catalog matching `crates/runner/src/models.rs`.
pub fn fallback_catalog(harness: AdapterKind) -> HarnessModels {
    let claude_efforts = &[
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::Xhigh,
        EffortLevel::Max,
    ];
    let codex_efforts = claude_efforts;
    let opencode_efforts = &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High];
    let pi_efforts = &[
        EffortLevel::Off,
        EffortLevel::Minimal,
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::Xhigh,
        EffortLevel::Max,
    ];

    let models = match harness {
        AdapterKind::ClaudeCode => vec![
            fallback_model("opus", "Claude Opus", claude_efforts, None, true, false),
            fallback_model(
                "sonnet",
                "Claude Sonnet",
                claude_efforts,
                None,
                false,
                false,
            ),
            fallback_model("fable", "Claude Fable", claude_efforts, None, false, false),
            fallback_model("haiku", "Claude Haiku", claude_efforts, None, false, false),
        ],
        AdapterKind::Codex => vec![
            fallback_model(
                "gpt-6-luna",
                "GPT-6 Luna",
                codex_efforts,
                Some(EffortLevel::Medium),
                true,
                false,
            ),
            fallback_model(
                "gpt-5.6-luna",
                "GPT-5.6 Luna",
                codex_efforts,
                Some(EffortLevel::Medium),
                false,
                false,
            ),
        ],
        AdapterKind::Cursor => vec![
            fallback_model("auto", "Auto", &[], None, true, false),
            fallback_model("gpt-5", "GPT-5", &[], None, false, false),
            fallback_model(
                "sonnet-4-thinking",
                "Claude Sonnet 4 Thinking",
                &[],
                None,
                false,
                false,
            ),
        ],
        AdapterKind::Opencode => vec![
            fallback_model(
                "anthropic/claude-sonnet-4-5",
                "Anthropic: Claude Sonnet 4.5",
                opencode_efforts,
                None,
                true,
                false,
            ),
            fallback_model(
                "openai/gpt-5",
                "OpenAI: GPT-5",
                opencode_efforts,
                None,
                false,
                false,
            ),
        ],
        AdapterKind::Pi => vec![
            fallback_model(
                "anthropic/claude-sonnet-4-5",
                "Anthropic: Claude Sonnet 4.5",
                pi_efforts,
                None,
                true,
                false,
            ),
            fallback_model(
                "openai/gpt-5",
                "OpenAI: GPT-5",
                pi_efforts,
                None,
                false,
                false,
            ),
        ],
        AdapterKind::Antigravity => vec![
            fallback_model(
                "gemini-4-neon",
                "Gemini 4 Neon",
                &[
                    EffortLevel::Off,
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                    EffortLevel::Max,
                ],
                Some(EffortLevel::Medium),
                true,
                false,
            ),
            fallback_model(
                "gemini-4-carbon",
                "Gemini 4 Carbon",
                &[
                    EffortLevel::Off,
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                ],
                Some(EffortLevel::Medium),
                false,
                false,
            ),
            fallback_model(
                "gemini-4-hydrogen",
                "Gemini 4 Hydrogen",
                &[
                    EffortLevel::Off,
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                ],
                Some(EffortLevel::Medium),
                false,
                false,
            ),
            fallback_model(
                "gemini-pro-orchestrator-neon",
                "Orchestrator (Neon)",
                &[],
                None,
                false,
                false,
            ),
            fallback_model(
                "claude-opus-5-5",
                "Claude Opus 5.5",
                opencode_efforts,
                Some(EffortLevel::Medium),
                false,
                false,
            ),
            fallback_model(
                "claude-sonnet-5-5",
                "Claude Sonnet 5.5",
                opencode_efforts,
                Some(EffortLevel::Medium),
                false,
                false,
            ),
        ],
        AdapterKind::Http | AdapterKind::Process => Vec::new(),
    };
    HarnessModels {
        harness,
        source: ModelSource::Fallback,
        account_note: None,
        fetched_at: None,
        models,
        problem: None,
    }
}

/// Curated fallback list for OpenRouter when the live API has not been fetched yet.
pub fn fallback_openrouter_models() -> Vec<ModelOption> {
    let reasoning = &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High];
    vec![
        fallback_model(
            "anthropic/claude-sonnet-4-5",
            "Anthropic: Claude Sonnet 4.5",
            reasoning,
            None,
            true,
            false,
        ),
        fallback_model(
            "anthropic/claude-opus-4-5",
            "Anthropic: Claude Opus 4.5",
            reasoning,
            None,
            false,
            false,
        ),
        fallback_model(
            "openai/gpt-5",
            "OpenAI: GPT-5",
            reasoning,
            None,
            false,
            false,
        ),
        fallback_model(
            "google/gemini-2.5-pro",
            "Google: Gemini 2.5 Pro",
            reasoning,
            None,
            false,
            false,
        ),
    ]
}

fn fallback_model(
    id: &str,
    label: &str,
    effort_levels: &[EffortLevel],
    default_effort: Option<EffortLevel>,
    is_default: bool,
    secondary: bool,
) -> ModelOption {
    ModelOption {
        id: id.to_owned(),
        label: label.to_owned(),
        resolved_id: None,
        description: None,
        context_window: None,
        effort_levels: effort_levels.to_vec(),
        default_effort,
        effort_model_ids: BTreeMap::new(),
        is_default,
        secondary,
        subscription_note: None,
        source: ModelSource::Fallback,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_aliases_and_cursor_variants_display_human_labels() {
        let mut cursor_variants = BTreeMap::new();
        cursor_variants.insert(EffortLevel::High, "claude-opus-5-5-high".to_owned());
        let cursor_models = vec![ModelOption {
            id: "claude-opus-5-5".into(),
            label: "Claude Opus 5.5 1M".into(),
            resolved_id: None,
            description: None,
            context_window: None,
            effort_levels: vec![EffortLevel::High],
            default_effort: Some(EffortLevel::High),
            effort_model_ids: cursor_variants,
            is_default: false,
            secondary: false,
            subscription_note: None,
            source: ModelSource::Discovered,
        }];

        assert_eq!(
            model_display_label(AdapterKind::Cursor, &cursor_models, "claude-opus-5-5-high"),
            "Claude Opus 5.5 1M"
        );
        assert_eq!(
            model_display_label(AdapterKind::ClaudeCode, &[], "sonnet[1m]"),
            "Claude Sonnet (1M context)"
        );
        assert_eq!(
            model_display_label(AdapterKind::ClaudeCode, &[], "opusplan"),
            "Claude Opus (Plan) + Sonnet"
        );
        assert_eq!(
            model_display_label(AdapterKind::Codex, &[], "gpt-6.2-sol"),
            "GPT-6.2 Sol"
        );
        assert_eq!(
            model_display_label(AdapterKind::ClaudeCode, &[], "my-fine-tune"),
            "my-fine-tune"
        );
    }

    #[test]
    fn tier_summary_formats_account_note_and_count() {
        let mut catalogs = ModelCatalogs::default();
        catalogs.harnesses.insert(
            AdapterKind::ClaudeCode,
            HarnessModels {
                harness: AdapterKind::ClaudeCode,
                source: ModelSource::Discovered,
                account_note: Some("Claude Max".into()),
                fetched_at: Some(1_000),
                models: vec![fallback_model(
                    "opus",
                    "Claude Opus",
                    &[],
                    None,
                    true,
                    false,
                )],
                problem: None,
            },
        );
        assert_eq!(
            catalogs.tier_summary(AdapterKind::ClaudeCode).as_deref(),
            Some("Claude Max · 1 model")
        );
    }
}
