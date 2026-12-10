//! Composio: install-level project key status, toolkits, connected accounts, and tool
//! management (`plan/11-composio.md`, milestones 1–4).
//!
//! No type returned to a client carries a Composio API key or a provider API key. Clients see
//! only `{"set": true}` or `{"set": false}` in [`ComposioStatus`].

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::connectors::{Connector, ConnectorSkippedTool, ConnectorToolInfo, Credential};
use crate::ids::{CompanyId, ConnectorId};

/// Whether a secret is stored on the server (`{"set": true}` or `{"set": false}`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComposioKeyState {
    pub set: bool,
}

/// Install-level Composio configuration as clients see it. Never carries the key itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioStatus {
    pub key: ComposioKeyState,
    /// When the stored key was last verified against Composio (Unix ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_at: Option<i64>,
    /// Last verification error in plain words, if the last check failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether trigger events reach this computer (API level 12; `plan/11` §6).
    #[serde(default)]
    pub triggers: crate::triggers::TriggersStatus,
}

/// Lifecycle state of one Composio connected account inside a company.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ComposioAccountStatus {
    /// Connect Link issued; waiting for the owner to finish signing in.
    Pending,
    /// Signed in and ready for tool calls.
    Active,
    /// Sign-in expired or was revoked; Home shows it as needing the owner.
    Expired,
    /// Sign-in failed.
    Failed,
    /// Disconnected by the owner.
    #[default]
    Disconnected,
}

/// Composio-specific details on a [`Connector`] whose `kind` is `composio`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ConnectorComposio {
    /// Composio toolkit slug (e.g. `gmail`, `slack`, `googlecalendar`).
    pub toolkit: String,
    /// Pinned toolkit version.
    pub version: String,
    /// Composio connected account ID when connected or pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    pub account_status: ComposioAccountStatus,
    /// Composio `user_id` that owns this connected account (`zh-<company_id>` when signed in
    /// through zerohead, or the project account's own `user_id` when imported).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// True when this connector was imported from the owner's Composio project.
    #[serde(default)]
    pub imported: bool,
}

/// One Composio toolkit offered to connect.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioToolkit {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub auth_schemes: Vec<String>,
    pub managed_auth_schemes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    /// One of the six toolkits shown by name before searching (`plan/11` §9 Q6).
    pub featured: bool,
}

/// Summary of one Composio toolkit connector and its account for a company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioAccount {
    pub connector_id: ConnectorId,
    pub slug: String,
    pub name: String,
    pub toolkit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_account_id: Option<String>,
    pub status: ComposioAccountStatus,
    pub pinned_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
    pub enabled: bool,
}

// Method params & results

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComposioSetKeyParams {
    /// Typed once. Stripped before parsing params, sealed with `connector.key`, never returned.
    pub api_key: Credential,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComposioSetKeyResult {
    pub status: ComposioStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioTestKeyResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub status: ComposioStatus,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioToolkitsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComposioToolkitsResult {
    pub toolkits: Vec<ComposioToolkit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioConnectParams {
    pub company_id: CompanyId,
    /// Composio toolkit slug (e.g. `gmail`).
    pub toolkit: String,
    /// Reconnect this specific connector when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_id: Option<ConnectorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// For API-key toolkits only. Sent once to Composio, never stored in zerohead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<Credential>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioImportParams {
    /// Import into this company, or all companies on this computer when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<CompanyId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComposioImportResult {
    /// Connectors created by this import for the requested (or active) company list.
    pub imported: Vec<Connector>,
    /// Existing connectors whose Composio account vanished or was revoked and was marked `expired`.
    pub expired: Vec<ConnectorId>,
    /// Active remote accounts skipped during import (for example missing a `user_id` or
    /// conflicting with an existing connector).
    #[serde(default)]
    pub skipped: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioConnectResult {
    pub connector: Connector,
    /// Hosted sign-in page to open in a new tab (for OAuth / Connect Link toolkits).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connected_account_id: Option<String>,
    pub status: ComposioAccountStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioAccountsParams {
    pub company_id: CompanyId,
    /// When true, also asks Composio for current account statuses and latest toolkit versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComposioAccountsResult {
    pub accounts: Vec<ComposioAccount>,
    /// UTC month (`YYYY-MM`) of `calls_this_month`.
    pub month: String,
    /// Number of Composio tool executions sent by this company in `month`.
    pub calls_this_month: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComposioDisconnectParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioToolkitToolsParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioToolkitToolsResult {
    pub tools: Vec<ConnectorToolInfo>,
    pub skipped: Vec<ConnectorSkippedTool>,
    pub skipped_total: i64,
    pub pinned_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_version: Option<String>,
}

/// Where Composio calls go for this install (`plan/28`). `none` until a key is saved or the
/// CLI sign-in finishes. A project key and a CLI sign-in can both be stored; `calls` says which
/// one link, listings and tool calls use. Triggers always use the project key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ComposioCalls {
    #[default]
    None,
    Key,
    Cli,
}

/// What the Composio CLI sign-in is doing. `unsupported` is Windows, where the CLI is not offered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ComposioCliPhase {
    #[default]
    Missing,
    Unsupported,
    WrongVersion,
    SignedOut,
    Installing,
    Waiting,
    SignedIn,
}

/// One line of an installer that is running or has finished. Never a key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioCliInstall {
    /// The command the owner was shown, and the only text `cli_install` will run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// `running`, `succeeded` or `failed` once an install has been asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub output: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Composio's CLI on this computer (`plan/28`). No field is an API key. `login_url` is the
/// address the owner opens while a sign-in waits; it is not written to a log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioCliStatus {
    /// `linux`, `macos` or `windows`.
    pub platform: String,
    /// False on Windows: sign-in through the CLI is not offered there.
    pub offered: bool,
    pub found: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub version_ok: bool,
    /// The only CLI version this zerohead will run.
    pub needed_version: String,
    pub phase: ComposioCliPhase,
    /// Which path link, listings and tool calls use.
    pub calls: ComposioCalls,
    pub key: ComposioKeyState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// Present only while `phase` is `waiting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_url: Option<String>,
    /// Said when calls go through the CLI and a project key is also stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consumer_notice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub install: ComposioCliInstall,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ComposioCliInstallParams {
    /// The install command `cli_status` showed. Anything else is refused and nothing runs.
    pub confirm: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ComposioUpdateVersionParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
    /// Explicit version to pin, or omit to take the toolkit's latest version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composio_status_shows_set_boolean_and_never_carries_a_key() {
        let status = ComposioStatus {
            key: ComposioKeyState { set: true },
            verified_at: Some(1234),
            error: None,
            triggers: Default::default(),
        };
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value["key"], serde_json::json!({"set": true}));
        assert_eq!(value["verified_at"], 1234);
        assert!(value.get("error").is_none());
        assert_eq!(
            serde_json::from_value::<ComposioStatus>(value).unwrap(),
            status
        );
    }

    #[test]
    fn composio_key_params_never_print_secret_in_debug() {
        let secret = ["made", "up", "composio", "key", "debug"].join("-");
        let params = ComposioSetKeyParams {
            api_key: Credential::new(secret.clone()),
        };
        assert!(!format!("{params:?}").contains(&secret));
    }

    #[test]
    fn composio_import_result_defaults_skipped_to_zero() {
        let decoded: ComposioImportResult =
            serde_json::from_value(serde_json::json!({"imported": [], "expired": []})).unwrap();
        assert_eq!(decoded.skipped, 0);
    }
}
