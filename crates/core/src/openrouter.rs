//! The owner's OpenRouter key, as clients see it (`plan/15`, API level 13).
//!
//! No type here carries the key: clients see only `{"set": true}` or `{"set": false}`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::connectors::Credential;
use crate::ids::{AgentId, CompanyId};

/// Whether the install has an OpenRouter key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenRouterKeyState {
    pub set: bool,
}

/// `openrouter.status`, and the `openrouter.changed` event's `status`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct OpenRouterStatus {
    pub key: OpenRouterKeyState,
    /// When OpenRouter last accepted the key (Unix ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<i64>,
    /// Why the last check failed, in plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `openrouter.set_key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenRouterSetKeyParams {
    /// Typed once. Read apart from the other fields, sealed with `connector.key`, never returned.
    pub api_key: Credential,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenRouterSetKeyResult {
    pub status: OpenRouterStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenRouterTestKeyResult {
    pub ok: bool,
    pub status: OpenRouterStatus,
}

/// `openrouter.waiting`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenRouterWaitingParams {
    pub company_id: CompanyId,
}

/// An active agent that runs on OpenRouter with the install's key while none is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenRouterWaiting {
    pub agent_id: AgentId,
    /// Wake-ups pending for the agent. They run when the owner adds a key, except those older
    /// than seven days, which are dropped then.
    pub runs: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct OpenRouterWaitingResult {
    pub agents: Vec<OpenRouterWaiting>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_status_never_carries_a_key_and_params_never_print_it() {
        let status = OpenRouterStatus {
            key: OpenRouterKeyState { set: true },
            verified_at: Some(1),
            error: None,
        };
        assert_eq!(
            serde_json::to_value(&status).unwrap(),
            serde_json::json!({"key": {"set": true}, "verified_at": 1})
        );
        let secret = ["made", "up", "openrouter", "key"].join("-");
        let params = OpenRouterSetKeyParams {
            api_key: Credential::new(secret.clone()),
        };
        assert!(!format!("{params:?}").contains(&secret));
    }
}
