//! Connectors: outside MCP servers, re-exposed to a company's agents under zerohead's rules.
//!
//! An owner registers an outside MCP server with a company. zerohead connects to it as a
//! client, holds its credential, and offers its tools to the company's agents through
//! zerohead's own tool endpoint: nothing unless granted, an approval flag per tool, size
//! caps on everything the server says, and a record of every call. `DESIGN.md` has the
//! reasoning; this crate is the library, with no database, no server methods and no
//! knowledge of runs. Those come in through [`Access`] and go out through [`CallReport`].
//!
//! - [`Gateway::tools_for`] lists what one agent may see.
//! - [`Gateway::call`] handles a call an agent made; [`Gateway::call_approved`] makes one the
//!   owner approved, at most once: the caller marks the approval used before the call.
//! - [`Gateway::inspect`] shows the owner what a connector's server offers.
//! - [`seal`] and [`open`] keep credentials encrypted at rest.
//! - [`presets`] are GitHub as data; Slack, Google Workspace and other OAuth apps come
//!   through Composio, a second connector kind ([`ComposioClient`]).

mod catalog;
mod composio;
mod composio_cli;
mod config;
mod gateway;
mod openrouter;
mod presets;
mod secret;
mod upstream;
mod vault;

pub use catalog::{
    Catalog, CatalogTool, ExposedTool, SkipReason, SkippedTool, ToolOutput, arguments_digest,
};
#[cfg(feature = "test-support")]
pub use composio::sign_composio_webhook;
pub use composio::{
    COMPOSIO_ACCOUNT_EXPIRED_EVENT, COMPOSIO_BASE_URL, COMPOSIO_TRIGGER_EVENT, ComposioAccountInfo,
    ComposioClient, ComposioConnectLink, ComposioEvent, ComposioTarget, ComposioToolkitInfo,
    ComposioTriggerType, ComposioWebhookSubscription, FEATURED_TOOLKITS, WEBHOOK_MAX_AGE_MS,
    WEBHOOK_TOLERANCE_MS, parse_composio_event, suggest_composio_slug, validate_composio_key,
    verify_composio_webhook, webhook_timestamp_fits,
};
pub use composio_cli::{
    CLI_INSTALL_COMMAND, CLI_USER_ID, Cli as ComposioCli, CliConnectLink, CliError, LOGIN_WAIT,
    LoginStart, PINNED_CLI_VERSION, locate as locate_composio_cli, platform_name,
    redact as redact_cli, sign_in_offered, version_ok, version_words,
};
pub use config::{
    Access, ApprovalRule, AuthScheme, ConfigError, Connector, ConnectorConfig, Grant, GrantScope,
    Limits, MAX_EXPOSED_NAME, TOOL_PREFIX, is_connector_tool,
};
pub use gateway::{
    ApprovalRequest, CallOutcome, CallRecord, CallReport, CallRequest, CallStatus, Denial, Gateway,
    GatewayError, Listing, Problem,
};
pub use openrouter::{
    KeyCheck, OpenRouterClient, OpenRouterModel, open_openrouter_key, open_openrouter_secret,
    openrouter_key_problem, parse_openrouter_models, seal_openrouter_key,
};
pub use presets::{Preset, PresetServer, PresetStatus, presets};
pub use secret::{MIN_SECRET_LEN, Secret};
pub use upstream::{Failure, FailureKind, Stage};
pub use vault::{SecretKey, VaultError, open, open_zeroizing, seal};
