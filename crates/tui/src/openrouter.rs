//! OpenRouter (`plan/15`): the install's key (`openrouter.*`), which agents use it, and the words.
//! The screen is Settings → OpenRouter (`settings.rs`, `settings_ui.rs`); Team's agent form has
//! Use OpenRouter (`team.rs`) and Home says when agents wait for the key (`state.rs`).
//!
//! The rules of which agent uses OpenRouter are the engine's (`crates/engine/src/openrouter.rs`)
//! and the app's (`web/src/lib/openrouter.ts`). Only a computer of API level 13 has any of this.

use serde_json::Value;
use zerohead_core::rpc::Empty;
use zerohead_core::{
    AdapterKind, Credential, OpenRouterSetKeyParams, OpenRouterSetKeyResult, OpenRouterStatus,
    OpenRouterTestKeyResult,
};

use crate::client::RpcClient;

/// From this level a computer keeps an OpenRouter key (`OPENROUTER_API_LEVEL` in the app).
pub const OPENROUTER_API_LEVEL: u32 = 13;

/// The variable Pi and OpenCode read the key from; an agent's own value wins.
pub const KEY_VAR: &str = "OPENROUTER_API_KEY";
const PREFIX: &str = "openrouter/";

/// The call an `openrouter.*` press sends. The key is in `SetKey` and nowhere else.
#[derive(Debug, Clone, PartialEq)]
pub enum OpenRouterCall {
    Load,
    SetKey(Credential),
    Test,
    Remove,
}

/// What a call was, without the key, for its answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenRouterAsked {
    Load,
    SetKey,
    Test,
    Remove,
}

impl OpenRouterCall {
    pub fn asked(&self) -> OpenRouterAsked {
        match self {
            OpenRouterCall::Load => OpenRouterAsked::Load,
            OpenRouterCall::SetKey(_) => OpenRouterAsked::SetKey,
            OpenRouterCall::Test => OpenRouterAsked::Test,
            OpenRouterCall::Remove => OpenRouterAsked::Remove,
        }
    }
}

pub async fn execute(client: &RpcClient, call: OpenRouterCall) -> Result<OpenRouterStatus, String> {
    let answer = match call {
        OpenRouterCall::Load => client.call("openrouter.status", &Empty {}).await,
        OpenRouterCall::SetKey(api_key) => client
            .call::<_, OpenRouterSetKeyResult>(
                "openrouter.set_key",
                &OpenRouterSetKeyParams { api_key },
            )
            .await
            .map(|r| r.status),
        OpenRouterCall::Test => client
            .call::<_, OpenRouterTestKeyResult>("openrouter.test_key", &Empty {})
            .await
            .map(|r| r.status),
        OpenRouterCall::Remove => client.call("openrouter.remove_key", &Empty {}).await,
    };
    answer.map_err(crate::format_tui_error)
}

/// The OpenRouter model an agent of this kind runs, as saved, or `None` when it does not use
/// OpenRouter.
pub fn model_slug(kind: AdapterKind, config: &Value) -> Option<&str> {
    let text = |key: &str| config.get(key).and_then(Value::as_str);
    match kind {
        AdapterKind::Pi => match text("provider") {
            Some("openrouter") => Some(text("model").unwrap_or("")),
            Some(_) => None,
            None => text("model").and_then(|m| m.strip_prefix(PREFIX)),
        },
        AdapterKind::Opencode => text("model").and_then(|m| m.strip_prefix(PREFIX)),
        _ => None,
    }
}

/// Whether a run of this agent needs the computer's key: it uses OpenRouter, with no key of its own.
pub fn needs_install_key(kind: AdapterKind, config: &Value) -> bool {
    let own = config
        .get("env")
        .and_then(Value::as_object)
        .is_some_and(|env| env.contains_key(KEY_VAR));
    model_slug(kind, config).is_some() && !own
}

/// Whether OpenRouter can run through this tool.
pub fn routes(kind: AdapterKind) -> bool {
    matches!(kind, AdapterKind::Pi | AdapterKind::Opencode)
}

/// Why a model name is not one OpenRouter takes (the app's words), or `None`.
pub fn slug_problem(slug: &str) -> Option<&'static str> {
    if slug.is_empty() {
        return Some("Name a model, such as anthropic/claude-sonnet-4-5.");
    }
    if slug.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Some("A model name has no spaces.");
    }
    if slug.starts_with('-') {
        return Some("A model name cannot start with -.");
    }
    match slug.split_once('/') {
        Some((vendor, model)) if !vendor.is_empty() && !model.is_empty() => None,
        _ => Some("A model name looks like vendor/model, such as anthropic/claude-sonnet-4-5."),
    }
}

/// The settings that run this tool on an OpenRouter model (`model` cleaned of the prefix), or
/// with OpenRouter off, over the ones it has.
pub fn set_openrouter(kind: AdapterKind, provider: &mut String, model: &mut String, on: bool) {
    let bare = model
        .trim()
        .strip_prefix(PREFIX)
        .unwrap_or(model.trim())
        .to_owned();
    match kind {
        AdapterKind::Pi => {
            *provider = if on {
                "openrouter".into()
            } else {
                String::new()
            };
            *model = bare;
        }
        _ => *model = if on { format!("{PREFIX}{bare}") } else { bare },
    }
}

/// "Pi · OpenRouter · anthropic/claude-sonnet-4-5".
pub fn line(label: &str, slug: &str) -> String {
    [label, "OpenRouter", slug]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// How a run on OpenRouter counts toward the budgets (the app's `limitNote(..., {openrouter})`).
pub fn limit_words(kind: AdapterKind) -> String {
    let tool = if kind == AdapterKind::Pi {
        "Pi"
    } else {
        "OpenCode"
    };
    format!(
        "Counts toward your budgets when {tool} reports a price. Usage with no price stays unpriced (never $0), and a run with no usage report is charged an estimate."
    )
}

/// The words of the key's state: "Set" or "Not set".
pub fn state_words(status: &OpenRouterStatus) -> &'static str {
    if status.key.set { "Set" } else { "Not set" }
}

pub const INTRO: &str = "Run Pi and OpenCode agents on models from OpenRouter with one key. zerohead seals the key on this computer, passes it only in each run's environment, and never writes it to your tool folders.";
pub const OPENCODE_FIRST: &str =
    "If you saved an OpenRouter key inside OpenCode itself, OpenCode uses that key first.";
pub const REMOVE_TITLE: &str = "Remove the OpenRouter key?";
pub const REMOVE_BODY: &str = "Agents using OpenRouter will wait until you add a key again.";
/// Home's need, and its line under it.
pub const NEED_TITLE: &str = "OpenRouter key is not set";

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn which_agents_use_openrouter_as_the_engine_says() {
        let pi = AdapterKind::Pi;
        let oc = AdapterKind::Opencode;
        assert_eq!(
            model_slug(pi, &json!({"provider": "openrouter", "model": "a/b"})),
            Some("a/b")
        );
        assert_eq!(
            model_slug(pi, &json!({"model": "openrouter/a/b"})),
            Some("a/b")
        );
        assert_eq!(
            model_slug(
                pi,
                &json!({"provider": "openai", "model": "openrouter/a/b"})
            ),
            None
        );
        assert_eq!(
            model_slug(oc, &json!({"model": "openrouter/a/b"})),
            Some("a/b")
        );
        assert_eq!(model_slug(oc, &json!({"model": "a/b"})), None);
        assert_eq!(
            model_slug(AdapterKind::ClaudeCode, &json!({"model": "openrouter/a/b"})),
            None
        );
        assert!(needs_install_key(oc, &json!({"model": "openrouter/a/b"})));
        assert!(!needs_install_key(
            oc,
            &json!({"model": "openrouter/a/b", "env": {"OPENROUTER_API_KEY": {"set": true}}})
        ));
    }

    #[test]
    fn model_names() {
        assert_eq!(slug_problem("anthropic/claude-sonnet-4-5"), None);
        assert_eq!(slug_problem("@preset/mine"), None);
        for bad in ["", "a b/c", "-x/y", "noslash", "/b", "a/"] {
            assert!(slug_problem(bad).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn switching_openrouter_on_and_off() {
        let (mut provider, mut model) = (String::new(), "openrouter/a/b".to_owned());
        set_openrouter(AdapterKind::Pi, &mut provider, &mut model, true);
        assert_eq!((provider.as_str(), model.as_str()), ("openrouter", "a/b"));
        set_openrouter(AdapterKind::Pi, &mut provider, &mut model, false);
        assert_eq!((provider.as_str(), model.as_str()), ("", "a/b"));
        set_openrouter(AdapterKind::Opencode, &mut provider, &mut model, true);
        assert_eq!(model, "openrouter/a/b");
        set_openrouter(AdapterKind::Opencode, &mut provider, &mut model, false);
        assert_eq!(model, "a/b");
        assert_eq!(line("Pi", "a/b"), "Pi · OpenRouter · a/b");
    }
}
