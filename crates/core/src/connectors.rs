//! Connectors: outside MCP servers a company's agents may use. The records, the owner's method
//! params and the shape of what `/ws` answers. A credential is typed once and never sent back:
//! no type here carries one except [`Credential`], which only goes in.

use std::collections::BTreeMap;
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use ts_rs::TS;
use zeroize::Zeroizing;

use crate::composio::ConnectorComposio;
use crate::ids::*;

/// How long an approval of an outside call stays good for the repeated call: 24 hours from the
/// owner's decision. After that it authorises nothing.
pub const EXTERNAL_APPROVAL_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// The kind of an approval the server raises for an outside call. Agents cannot ask for it
/// themselves.
pub const EXTERNAL_ACTION_KIND: &str = "external_action";

/// A credential on its way in. It is never in an answer, it prints as `[redacted]`, and its
/// text is wiped from memory when it is dropped.
#[derive(Clone, TS)]
#[ts(export, type = "string")]
pub struct Credential(Zeroizing<String>);

impl Credential {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    /// The text, for sealing it. Nothing else should read it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The text, moved out, for handing to the code that seals it. The copy that is returned is
    /// the caller's to wipe; this one is wiped when `self` is dropped.
    pub fn into_string(self) -> String {
        self.0.as_str().to_owned()
    }
}

impl PartialEq for Credential {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}

impl Eq for Credential {}

impl Serialize for Credential {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Credential {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential([redacted])")
    }
}

/// How the credential is sent to the server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorAuth {
    /// No credential.
    #[default]
    None,
    /// `Authorization: Bearer <credential>`.
    Bearer,
    /// `<name>: <credential>`.
    Header { name: String },
}

/// Which calls need the owner's approval, by the tool's name on the outside server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "tools", rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorApproval {
    /// Every call. The default.
    #[default]
    Always,
    /// No call.
    Never,
    /// Only these tools.
    Only(BTreeSet<String>),
    /// Every tool except these, including tools the server adds later.
    AllExcept(BTreeSet<String>),
}

impl ConnectorApproval {
    pub fn needs_approval(&self, tool: &str) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Only(tools) => tools.contains(tool),
            Self::AllExcept(tools) => !tools.contains(tool),
        }
    }

    /// The rule that results from switching one tool's approval on or off and leaving every
    /// other tool as it was.
    pub fn with_tool(&self, tool: &str, needs_approval: bool) -> Self {
        let tool = tool.to_owned();
        match (self, needs_approval) {
            (Self::Always, true) => Self::Always,
            (Self::Always, false) => Self::AllExcept(BTreeSet::from([tool])),
            (Self::Never, true) => Self::Only(BTreeSet::from([tool])),
            (Self::Never, false) => Self::Never,
            (Self::Only(tools), true) => {
                let mut tools = tools.clone();
                tools.insert(tool);
                Self::Only(tools)
            }
            (Self::Only(tools), false) => {
                let mut tools = tools.clone();
                tools.remove(&tool);
                if tools.is_empty() {
                    Self::Never
                } else {
                    Self::Only(tools)
                }
            }
            (Self::AllExcept(tools), true) => {
                let mut tools = tools.clone();
                tools.remove(&tool);
                if tools.is_empty() {
                    Self::Always
                } else {
                    Self::AllExcept(tools)
                }
            }
            (Self::AllExcept(tools), false) => {
                let mut tools = tools.clone();
                tools.insert(tool);
                Self::AllExcept(tools)
            }
        }
    }
}

/// Whether a connector speaks MCP directly or executes tools through Composio.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorKind {
    #[default]
    Mcp,
    Composio,
}

/// One outside MCP server or Composio toolkit registered with a company. There is never a
/// credential here, only whether one is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Connector {
    pub id: ConnectorId,
    /// `mcp` (default) or `composio`.
    #[serde(default)]
    pub kind: ConnectorKind,
    /// 1 to 12 lowercase letters and digits: the middle of every tool name, `x_<slug>_<tool>`.
    pub slug: String,
    pub name: String,
    pub url: String,
    pub auth: ConnectorAuth,
    /// Extra headers that are not secret.
    pub headers: BTreeMap<String, String>,
    pub enabled: bool,
    pub approval: ConnectorApproval,
    /// Outside tool names disabled by the owner. Empty by default (every tool enabled).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    #[ts(optional = nullable)]
    pub disabled_tools: BTreeSet<String>,
    /// The preset this connector was made from, when it was.
    pub preset: Option<String>,
    /// A credential is stored. Its value is never sent.
    pub credential_set: bool,
    /// Present when `kind` is `composio`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub composio: Option<ConnectorComposio>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// What a grant covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "tools", rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorGrantScope {
    /// Every tool the connector has.
    Connector,
    /// Only these tools, by their names on the outside server.
    Tools(BTreeSet<String>),
}

/// The owner letting one agent use a connector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorGrant {
    pub agent_id: AgentId,
    pub connector_id: ConnectorId,
    pub scope: ConnectorGrantScope,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorCallStatus {
    Ok,
    ToolError,
    Denied,
    NeedsApproval,
    Failed,
    TimedOut,
    Cancelled,
}

/// The record of one attempted call. Only summaries: never full arguments, a full result or a
/// credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorCall {
    pub id: ConnectorCallId,
    pub run_id: Option<RunId>,
    pub agent_id: AgentId,
    /// The name the agent used.
    pub exposed_name: String,
    /// Unset when the name led to no connector.
    pub connector_id: Option<ConnectorId>,
    /// The tool's name on the outside server.
    pub tool: Option<String>,
    /// Unix milliseconds.
    pub started_at: i64,
    pub duration_ms: i64,
    pub status: ConnectorCallStatus,
    /// Why it was denied or failed.
    pub detail: Option<String>,
    /// The call ran on the owner's approval.
    pub approved: bool,
    /// The approval this call raised, or ran on.
    pub approval_id: Option<ApprovalId>,
    pub arguments_digest: String,
    pub arguments_summary: String,
    pub result_summary: Option<String>,
    pub result_bytes: Option<i64>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ConnectorPresetStatus {
    /// Works now with a credential the owner can paste.
    Ready,
    /// Defined, but waiting on a sign-in this version does not have.
    WaitingOnOauth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorPresetServer {
    pub slug: String,
    pub name: String,
    pub url: String,
}

/// GitHub, Slack or Google Workspace: a known server with known rules to start from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorPreset {
    pub id: String,
    pub name: String,
    pub status: ConnectorPresetStatus,
    /// Why it has that status, in a sentence or two.
    pub status_note: String,
    pub servers: Vec<ConnectorPresetServer>,
    pub auth: ConnectorAuth,
    /// What the owner has to provide.
    pub credential: String,
    pub headers: BTreeMap<String, String>,
    /// Tools that only read. The ones that need no approval to start with.
    pub read_tools: Vec<String>,
    /// Tools that change something, and need approval.
    pub write_tools: Vec<String>,
    pub docs: Vec<String>,
    pub unconfirmed: Vec<String>,
}

/// One tool of an outside server, as the owner sees it. The description is the server's own
/// words, cleaned and cut: untrusted text, to be shown as plain text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorToolInfo {
    pub name: String,
    /// What an agent calls it: `x_<slug>_<name>`.
    pub exposed_name: String,
    pub description: String,
    pub needs_approval: bool,
    /// Hint from Composio that this tool only reads. False for MCP tools.
    #[serde(default)]
    pub read_only: bool,
}

/// A tool the server offers that zerohead will not pass on, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorSkippedTool {
    pub name: String,
    pub reason: String,
}

/// Why a test could not list the server's tools. Zerohead's own wording, with no secret in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorTestError {
    /// `timed_out`, `cancelled`, `unauthorized`, `not_found`, `unreachable`, `protocol`,
    /// `too_large` or `unsupported`.
    pub kind: String,
    /// `connect`, `list` or `call`.
    pub stage: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ConnectorTestResult {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ConnectorTestError>,
    pub tools: Vec<ConnectorToolInfo>,
    pub skipped: Vec<ConnectorSkippedTool>,
    /// How many tools were refused, including those not named in `skipped`.
    pub skipped_total: i64,
}

/// What an approval of kind `external_action` is about. The arguments are shown only as the
/// redacted summary; the approval is good for exactly those arguments, by digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ExternalAction {
    pub connector_id: ConnectorId,
    pub connector_name: String,
    /// The tool's name on the outside server.
    pub tool: String,
    /// The name the agent used.
    pub exposed_name: String,
    pub arguments_summary: String,
    pub arguments_digest: String,
    /// When the approved call was made, or the approval was retired. After that it
    /// authorises nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_at: Option<i64>,
    /// An approved approval stops working then, whether or not it was used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

// Client method params and results.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsPresetsResult {
    pub presets: Vec<ConnectorPreset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsListParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsListResult {
    pub connectors: Vec<Connector>,
}

/// Adds a connector, from a preset (`preset_id`, and `preset_server` when it has several) or as
/// a custom server (`slug`, `name`, `url`, and the rest).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ConnectorsCreateParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_id: Option<String>,
    /// Which of the preset's servers, by its suggested slug. The first when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_server: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ConnectorAuth>,
    /// Typed once. Never sent back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<Credential>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    /// Defaults to every call needing approval (a preset brings its own rule).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ConnectorApproval>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ConnectorsUpdateParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A custom connector's address. A preset connector's address cannot be changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// A custom connector's authentication. Changing it to or from `none` needs a matching
    /// `credential`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ConnectorAuth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<Credential>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ConnectorApproval>,
    /// Replaces the connector's disabled tool names (`disabled_tools_json`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_tools: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsSetCredentialParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
    pub credential: Credential,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsDeleteParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsTestParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsSetToolApprovalParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
    /// The tool's name on the outside server.
    pub tool: String,
    pub needs_approval: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorResult {
    pub connector: Connector,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsGrantParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
    pub agent_id: AgentId,
    pub scope: ConnectorGrantScope,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorGrantResult {
    pub grant: ConnectorGrant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsRevokeParams {
    pub company_id: CompanyId,
    pub connector_id: ConnectorId,
    pub agent_id: AgentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ConnectorsGrantsParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_id: Option<ConnectorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ConnectorsGrantsResult {
    pub grants: Vec<ConnectorGrant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ConnectorsCallsParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_id: Option<ConnectorId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    /// Newest first. Defaults to 50, at most 500.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Return calls strictly older than this call ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<ConnectorCallId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ConnectorsCallsResult {
    pub calls: Vec<ConnectorCall>,
    /// Pass as `before` to load the next page; omitted when there are no older calls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before: Option<ConnectorCallId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn a_credential_never_prints() {
        let params = ConnectorsSetCredentialParams {
            company_id: CompanyId::from("c"),
            connector_id: ConnectorId::from("k"),
            credential: Credential::new("tok_ABCDEFGHIJKLMNOP"),
        };
        assert!(!format!("{params:?}").contains("tok_"));
        // It still reads from JSON.
        let read: ConnectorsSetCredentialParams = serde_json::from_value(serde_json::json!({
            "company_id": "c", "connector_id": "k", "credential": "tok_ABCDEFGHIJKLMNOP"
        }))
        .unwrap();
        assert_eq!(read.credential.expose(), "tok_ABCDEFGHIJKLMNOP");
    }

    #[test]
    fn switching_one_tool_leaves_every_other_tool_as_it_was() {
        let tools_that_need = |rule: &ConnectorApproval| {
            ["a", "b", "c"]
                .into_iter()
                .filter(|tool| rule.needs_approval(tool))
                .collect::<Vec<_>>()
        };
        let rules = [
            ConnectorApproval::Always,
            ConnectorApproval::Never,
            ConnectorApproval::Only(tools(&["a"])),
            ConnectorApproval::AllExcept(tools(&["a", "b"])),
        ];
        for rule in rules {
            for tool in ["a", "b", "c"] {
                for on in [true, false] {
                    let next = rule.with_tool(tool, on);
                    assert_eq!(next.needs_approval(tool), on, "{rule:?} {tool} {on}");
                    for other in ["a", "b", "c"].into_iter().filter(|other| *other != tool) {
                        assert_eq!(
                            next.needs_approval(other),
                            rule.needs_approval(other),
                            "{rule:?} {tool} {on} moved {other}"
                        );
                    }
                    let _ = tools_that_need(&next);
                }
            }
        }
        // A tool the server adds later keeps following the rule's default.
        assert!(
            ConnectorApproval::Always
                .with_tool("a", false)
                .needs_approval("new")
        );
        assert!(
            !ConnectorApproval::Never
                .with_tool("a", true)
                .needs_approval("new")
        );
        assert_eq!(
            ConnectorApproval::Only(tools(&["a"])).with_tool("a", false),
            ConnectorApproval::Never
        );
        assert_eq!(
            ConnectorApproval::AllExcept(tools(&["a"])).with_tool("a", true),
            ConnectorApproval::Always
        );
    }

    #[test]
    fn rules_and_scopes_have_the_wire_shape_the_crate_uses() {
        let rule = serde_json::to_value(ConnectorApproval::AllExcept(tools(&["a"]))).unwrap();
        assert_eq!(
            rule,
            serde_json::json!({"type": "all_except", "tools": ["a"]})
        );
        let rule = serde_json::to_value(ConnectorApproval::Always).unwrap();
        assert_eq!(rule, serde_json::json!({"type": "always"}));
        let scope = serde_json::to_value(ConnectorGrantScope::Tools(tools(&["a"]))).unwrap();
        assert_eq!(scope, serde_json::json!({"type": "tools", "tools": ["a"]}));
        let auth = serde_json::to_value(ConnectorAuth::Header {
            name: "X-Key".into(),
        })
        .unwrap();
        assert_eq!(auth, serde_json::json!({"type": "header", "name": "X-Key"}));
    }
}
