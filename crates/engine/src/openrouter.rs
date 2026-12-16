//! Agents that run on OpenRouter models through Pi or OpenCode (`plan/15`).
//!
//! There is no field that says so: an agent uses OpenRouter when its settings name it, so a hand
//! configured agent and one made by the app are the same. The app (`web/src/lib/openrouter.ts`)
//! and the terminal UI (`crates/tui/src/openrouter.rs`) mirror these rules.

use serde_json::Value;
use zerohead_core::Agent;
use zerohead_runner::AdapterKind;

use crate::{Engine, EngineError, Result};

/// What the owner is told when an agent on OpenRouter cannot start for want of a key.
pub const MISSING_KEY: &str =
    "Add your OpenRouter key first. Open Settings, then OpenRouter, and paste your key.";

/// The variable Pi and OpenCode read the key from.
pub const KEY_VAR: &str = "OPENROUTER_API_KEY";

const PREFIX: &str = "openrouter/";

/// Whether an agent of this kind with these settings runs on OpenRouter.
pub fn uses_openrouter(kind: AdapterKind, config: &Value) -> bool {
    model_slug(kind, config).is_some()
}

/// The OpenRouter model (`<vendor>/<model>` or `@preset/<name>`) such an agent runs, as saved
/// (it may still be invalid), or `None` when the agent does not use OpenRouter.
pub fn model_slug(kind: AdapterKind, config: &Value) -> Option<&str> {
    let text = |key: &str| config.get(key).and_then(Value::as_str);
    match kind {
        AdapterKind::Pi => match text("provider") {
            Some("openrouter") => Some(text("model").unwrap_or("")),
            Some(_) => None,
            None => text("model").and_then(|model| model.strip_prefix(PREFIX)),
        },
        AdapterKind::Opencode => text("model").and_then(|model| model.strip_prefix(PREFIX)),
        _ => None,
    }
}

/// Whether the agent's own `env` sets the key, which then wins over the install's key.
pub fn has_own_key(config: &Value) -> bool {
    config
        .get("env")
        .and_then(Value::as_object)
        .is_some_and(|env| env.contains_key(KEY_VAR))
}

/// Whether a run of this agent needs the install's key: it uses OpenRouter and has no key of
/// its own.
pub fn needs_install_key(kind: AdapterKind, config: &Value) -> bool {
    uses_openrouter(kind, config) && !has_own_key(config)
}

impl Engine {
    /// The words that say why this agent may not start a run for want of the install's
    /// OpenRouter key, or `None` when it may. When the key cannot be read the answer is an
    /// error and no run starts. Like the harness check, it may stop a run, never start one.
    pub fn openrouter_block(&self, agent: &Agent) -> Result<Option<String>> {
        self.openrouter_block_for_config(agent.adapter, &agent.adapter_config)
    }

    /// Same check as [`Self::openrouter_block`], evaluated against an explicit adapter config
    /// (such as one overlaid with a per-task model override).
    pub fn openrouter_block_for_config(
        &self,
        adapter: AdapterKind,
        config: &Value,
    ) -> Result<Option<String>> {
        if !needs_install_key(adapter, config) {
            return Ok(None);
        }
        match (self.inner.config.openrouter_key)() {
            Ok(Some(_)) => Ok(None),
            Ok(None) => Ok(Some(MISSING_KEY.to_owned())),
            Err(error) => Err(EngineError::Internal(format!(
                "could not read the OpenRouter key: {error}"
            ))),
        }
    }

    /// The install's key for a specific `(adapter, config)` target (primary or fallback): given to
    /// the run only in its environment.
    pub(crate) fn openrouter_key_for_target(
        &self,
        adapter: AdapterKind,
        config: &Value,
    ) -> std::result::Result<Option<zeroize::Zeroizing<String>>, String> {
        if !needs_install_key(adapter, config) {
            return Ok(None);
        }
        match (self.inner.config.openrouter_key)() {
            Ok(Some(key)) => Ok(Some(key)),
            Ok(None) => Err(MISSING_KEY.to_owned()),
            Err(_) => Err("could not read the OpenRouter key".to_owned()),
        }
    }
}

/// Why `slug` is not an OpenRouter model name, or `None` when it is one.
pub fn slug_problem(slug: &str) -> Option<&'static str> {
    if slug.is_empty() {
        return Some("an OpenRouter model is needed, such as anthropic/claude-sonnet-4-5");
    }
    if slug.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("an OpenRouter model has no spaces or line breaks");
    }
    if slug.starts_with('-') {
        return Some("an OpenRouter model cannot start with -");
    }
    match slug.split_once('/') {
        Some((vendor, model)) if !vendor.is_empty() && !model.is_empty() => None,
        _ => {
            Some("an OpenRouter model looks like vendor/model, such as anthropic/claude-sonnet-4-5")
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn which_agents_use_openrouter() {
        let pi = AdapterKind::Pi;
        let oc = AdapterKind::Opencode;
        let cases = [
            (
                pi,
                json!({"provider": "openrouter", "model": "a/b"}),
                Some("a/b"),
            ),
            (pi, json!({"provider": "openrouter"}), Some("")),
            (pi, json!({"model": "openrouter/a/b"}), Some("a/b")),
            (
                pi,
                json!({"provider": "openai", "model": "openrouter/a/b"}),
                None,
            ),
            (pi, json!({"model": "a/b"}), None),
            (oc, json!({"model": "openrouter/a/b"}), Some("a/b")),
            (oc, json!({"model": "anthropic/x"}), None),
            (oc, json!({}), None),
            (
                AdapterKind::ClaudeCode,
                json!({"model": "openrouter/a/b"}),
                None,
            ),
            (AdapterKind::Codex, json!({"model": "openrouter/a/b"}), None),
        ];
        for (kind, config, slug) in cases {
            assert_eq!(model_slug(kind, &config), slug, "{kind:?} {config}");
            assert_eq!(uses_openrouter(kind, &config), slug.is_some());
        }
    }

    #[test]
    fn an_agents_own_key_wins() {
        let mine = json!({"model": "openrouter/a/b", "env": {"OPENROUTER_API_KEY": "x"}});
        assert!(!needs_install_key(AdapterKind::Opencode, &mine));
        let theirs = json!({"model": "openrouter/a/b", "env": {"OTHER": "x"}});
        assert!(needs_install_key(AdapterKind::Opencode, &theirs));
        assert!(!needs_install_key(
            AdapterKind::Opencode,
            &json!({"model": "a/b"})
        ));
    }

    #[test]
    fn model_names() {
        for good in [
            "anthropic/claude-sonnet-4-5",
            "openrouter/auto",
            "@preset/mine",
            "deepseek/deepseek-r1:free",
        ] {
            assert_eq!(slug_problem(good), None, "{good}");
        }
        for bad in [
            "", "a b/c", "a/b\n", "-x/y", "noslash", "/b", "a/", "a/\u{7}",
        ] {
            assert!(slug_problem(bad).is_some(), "{bad:?}");
        }
    }
}
