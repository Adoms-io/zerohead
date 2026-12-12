//! What the owner configures: connectors, their credentials, who may use what, and what
//! needs approval. Everything is checked when it is built, so the rest of the crate can
//! assume it is sound.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::net::IpAddr;
use std::time::Duration;

use http::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::composio::{ComposioTarget, validate_composio_key};
use crate::secret::{MIN_SECRET_LEN, Redactor, Secret};

/// Every tool that comes from a connector is exposed under a name that starts with this.
/// zerohead's own tools must never start with it.
pub const TOOL_PREFIX: &str = "x_";

/// The longest exposed tool name. Agent CLIs add `mcp__zerohead__` in front (15 characters),
/// and the tightest model API allows 64 in total.
pub const MAX_EXPOSED_NAME: usize = 48;

const MAX_SLUG: usize = 12;
const MAX_ID: usize = 64;
const MAX_NAME: usize = 64;
const MAX_URL: usize = 2048;
const MAX_SECRET: usize = 8192;
const MAX_HEADERS: usize = 16;
const MAX_HEADER_VALUE: usize = 1024;

/// Headers the connection sets itself. Neither a credential nor an extra header may use them.
const TRANSPORT_HEADERS: [&str; 9] = [
    "accept",
    "connection",
    "content-length",
    "content-type",
    "host",
    "last-event-id",
    "mcp-protocol-version",
    "mcp-session-id",
    "transfer-encoding",
];

/// Headers that carry credentials. They may only be set through the credential, never as an
/// extra header, because extra headers are stored and shown in the clear.
const CREDENTIAL_HEADERS: [&str; 3] = ["authorization", "cookie", "proxy-authorization"];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("the connector ID must be 1 to 64 characters with no control characters")]
    Id,
    #[error(
        "the connector's short name must be 1 to 12 lowercase letters and digits, starting with a letter"
    )]
    Slug,
    #[error("the connector's name must be 1 to 64 characters with no control characters")]
    Name,
    #[error("the address must be an https:// URL, or http:// for this computer only")]
    Url,
    #[error(
        "the address must not contain a user name, a password, a query string or a fragment: put the credential in the credential field"
    )]
    UrlCarriesSecret,
    #[error("this connector needs a credential")]
    CredentialMissing,
    #[error("this connector takes no credential")]
    CredentialUnexpected,
    #[error(
        "the credential must be 8 to 8192 printable ASCII characters, with no space at either end"
    )]
    Credential,
    #[error("a bearer token must not contain spaces")]
    BearerToken,
    #[error("`{0}` cannot be used as a header name here")]
    HeaderName(String),
    #[error("the value of header `{0}` must be 1 to 1024 printable ASCII characters")]
    HeaderValue(String),
    #[error("at most 16 extra headers")]
    TooManyHeaders,
    #[error("two connectors share the ID `{0}`")]
    DuplicateId(String),
    #[error("two connectors share the short name `{0}`")]
    DuplicateSlug(String),
}

/// How the credential is sent to the server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthScheme {
    /// No credential: an open server, usually on this computer.
    #[default]
    None,
    /// `Authorization: Bearer <credential>`.
    Bearer,
    /// `<name>: <credential>`, for servers that take an API key in a header of their own.
    Header { name: String },
}

/// Which calls need the owner's approval, by the tool's name on the outside server.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "tools", rename_all = "snake_case")]
pub enum ApprovalRule {
    /// Every call. The default, so a new connector is safe before anyone has reviewed it.
    #[default]
    Always,
    /// No call.
    Never,
    /// Only the named tools.
    Only(BTreeSet<String>),
    /// Every tool except the named ones. A tool the server adds or renames later needs
    /// approval, which is what makes this the rule to pair with a whole-connector grant.
    AllExcept(BTreeSet<String>),
}

impl ApprovalRule {
    pub fn needs_approval(&self, tool: &str) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Only(tools) => tools.contains(tool),
            Self::AllExcept(tools) => !tools.contains(tool),
        }
    }
}

/// The part of a connector that is not secret. This is what the server stores and shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorConfig {
    /// The server's ID for this connector. Grants and records refer to it.
    pub id: String,
    /// The short name inside tool names: `x_<slug>_<tool>`. Unique within a company.
    pub slug: String,
    /// The name people see.
    pub name: String,
    /// The outside server's Streamable HTTP address.
    pub url: String,
    #[serde(default)]
    pub auth: AuthScheme,
    /// Extra headers that are not secret, such as a server's read-only switch.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default)]
    pub approval: ApprovalRule,
    /// Outside tool names disabled by the owner. Empty by default (all tools enabled).
    #[serde(default)]
    pub disabled_tools: BTreeSet<String>,
}

impl ConnectorConfig {
    /// True unless the owner explicitly disabled `tool` on this connector.
    pub fn is_tool_enabled(&self, tool: &str) -> bool {
        !self.disabled_tools.contains(tool)
    }
}

fn enabled_by_default() -> bool {
    true
}

/// A checked connector together with its credential, as the gateway uses it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connector {
    config: ConnectorConfig,
    credential: Option<Secret>,
    composio: Option<ComposioTarget>,
}

impl Connector {
    pub fn new(config: ConnectorConfig, credential: Option<Secret>) -> Result<Self, ConfigError> {
        check_id(&config.id)?;
        if !valid_slug(&config.slug) {
            return Err(ConfigError::Slug);
        }
        if !valid_label(&config.name, MAX_NAME) {
            return Err(ConfigError::Name);
        }
        check_url(&config.url)?;
        match (&config.auth, &credential) {
            (AuthScheme::None, None) => {}
            (AuthScheme::None, Some(_)) => return Err(ConfigError::CredentialUnexpected),
            (_, None) => return Err(ConfigError::CredentialMissing),
            (scheme, Some(secret)) => {
                let value = secret.expose();
                let printable = value.bytes().all(|b| (0x20..=0x7E).contains(&b));
                if !(MIN_SECRET_LEN..=MAX_SECRET).contains(&value.len())
                    || !printable
                    || value.starts_with(' ')
                    || value.ends_with(' ')
                {
                    return Err(ConfigError::Credential);
                }
                match scheme {
                    AuthScheme::Bearer if value.contains(' ') => {
                        return Err(ConfigError::BearerToken);
                    }
                    AuthScheme::Header { name } => check_header_name(name, false)?,
                    _ => {}
                }
            }
        }
        if config.headers.len() > MAX_HEADERS {
            return Err(ConfigError::TooManyHeaders);
        }
        for (name, value) in &config.headers {
            check_header_name(name, true)?;
            if let AuthScheme::Header { name: auth } = &config.auth
                && auth.eq_ignore_ascii_case(name)
            {
                return Err(ConfigError::HeaderName(name.clone()));
            }
            let printable = value.bytes().all(|b| (0x20..=0x7E).contains(&b));
            if value.is_empty() || value.len() > MAX_HEADER_VALUE || !printable {
                return Err(ConfigError::HeaderValue(name.clone()));
            }
        }
        Ok(Self {
            config,
            credential,
            composio: None,
        })
    }

    /// Builds a Composio toolkit connector. Its credential is the install's Composio project API
    /// key so every redactor and argument check automatically scrubs it alongside MCP credentials.
    pub fn new_composio(
        mut config: ConnectorConfig,
        target: ComposioTarget,
        api_key: Secret,
    ) -> Result<Self, ConfigError> {
        check_id(&config.id)?;
        if !valid_slug(&config.slug) {
            return Err(ConfigError::Slug);
        }
        if !valid_label(&config.name, MAX_NAME) {
            return Err(ConfigError::Name);
        }
        if !valid_label(&target.toolkit, MAX_NAME)
            || !valid_label(&target.version, MAX_NAME)
            || !valid_label(&target.user_id, MAX_ID)
        {
            return Err(ConfigError::Name);
        }
        validate_composio_key(&api_key)?;
        config.url.clear();
        config.auth = AuthScheme::None;
        config.headers.clear();
        Ok(Self {
            config,
            credential: Some(api_key),
            composio: Some(target),
        })
    }

    /// A Composio toolkit reached through the CLI. There is no project key to seal or redact:
    /// the CLI holds the sign-in (`plan/28`).
    pub fn new_composio_cli(
        mut config: ConnectorConfig,
        target: ComposioTarget,
    ) -> Result<Self, ConfigError> {
        check_id(&config.id)?;
        if !valid_slug(&config.slug) {
            return Err(ConfigError::Slug);
        }
        if !valid_label(&config.name, MAX_NAME) {
            return Err(ConfigError::Name);
        }
        if !valid_label(&target.toolkit, MAX_NAME)
            || !valid_label(&target.version, MAX_NAME)
            || !valid_label(&target.user_id, MAX_ID)
        {
            return Err(ConfigError::Name);
        }
        config.url.clear();
        config.auth = AuthScheme::None;
        config.headers.clear();
        Ok(Self {
            config,
            credential: None,
            composio: Some(target),
        })
    }

    pub fn composio(&self) -> Option<&ComposioTarget> {
        self.composio.as_ref()
    }

    pub fn config(&self) -> &ConnectorConfig {
        &self.config
    }

    pub(crate) fn credential(&self) -> Option<&Secret> {
        self.credential.as_ref()
    }

    /// The headers that go on every request besides the bearer token: the credential when it
    /// travels in a header of its own, then the extra headers.
    pub(crate) fn request_headers(&self) -> Vec<(HeaderName, HeaderValue)> {
        let mut headers = Vec::new();
        let mut push = |name: &str, value: &str, secret: bool| {
            // Both parsed when the connector was built, so neither can fail here.
            if let (Ok(name), Ok(mut value)) = (
                HeaderName::from_bytes(name.as_bytes()),
                HeaderValue::from_str(value),
            ) {
                value.set_sensitive(secret);
                headers.push((name, value));
            }
        };
        if let (AuthScheme::Header { name }, Some(secret)) = (&self.config.auth, &self.credential) {
            push(name, secret.expose(), true);
        }
        for (name, value) in &self.config.headers {
            push(name, value, false);
        }
        headers
    }

    pub(crate) fn bearer(&self) -> Option<&Secret> {
        match self.config.auth {
            AuthScheme::Bearer => self.credential.as_ref(),
            _ => None,
        }
    }
}

fn check_id(id: &str) -> Result<(), ConfigError> {
    if valid_label(id, MAX_ID) {
        Ok(())
    } else {
        Err(ConfigError::Id)
    }
}

fn valid_label(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max && !text.chars().any(char::is_control)
}

fn valid_slug(slug: &str) -> bool {
    slug.len() <= MAX_SLUG
        && slug.starts_with(|c: char| c.is_ascii_lowercase())
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

fn check_url(text: &str) -> Result<(), ConfigError> {
    if text.len() > MAX_URL {
        return Err(ConfigError::Url);
    }
    let url = reqwest::Url::parse(text).map_err(|_| ConfigError::Url)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ConfigError::UrlCarriesSecret);
    }
    let host = url.host_str().ok_or(ConfigError::Url)?;
    let address = host.trim_start_matches('[').trim_end_matches(']');
    let loopback = host.eq_ignore_ascii_case("localhost")
        || address.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    match url.scheme() {
        "https" => Ok(()),
        // A credential must not cross a network in the clear.
        "http" if loopback => Ok(()),
        _ => Err(ConfigError::Url),
    }
}

fn check_header_name(name: &str, extra: bool) -> Result<(), ConfigError> {
    let lower = name.to_ascii_lowercase();
    let reserved = TRANSPORT_HEADERS.contains(&lower.as_str())
        || lower.starts_with("mcp-")
        || (extra && CREDENTIAL_HEADERS.contains(&lower.as_str()));
    if reserved || HeaderName::from_bytes(name.as_bytes()).is_err() {
        return Err(ConfigError::HeaderName(name.to_owned()));
    }
    Ok(())
}

/// What one grant covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "tools", rename_all = "snake_case")]
pub enum GrantScope {
    /// Every tool the connector has, including ones its server adds later.
    Connector,
    /// Only these tools, by their names on the outside server.
    Tools(BTreeSet<String>),
}

/// The owner letting one agent use a connector. Without a grant an agent sees and can call
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub agent_id: String,
    pub connector_id: String,
    pub scope: GrantScope,
}

/// One company's connectors and grants as they are right now. The server builds this from
/// its database for every request, so a change the owner makes applies to the next call.
#[derive(Debug, Clone)]
pub struct Access {
    connectors: Vec<Connector>,
    grants: Vec<Grant>,
    outside_calls_need_approval: bool,
}

impl Default for Access {
    fn default() -> Self {
        Self {
            connectors: Vec::new(),
            grants: Vec::new(),
            outside_calls_need_approval: true,
        }
    }
}

impl Access {
    pub fn new(connectors: Vec<Connector>, grants: Vec<Grant>) -> Result<Self, ConfigError> {
        let mut ids = HashSet::new();
        let mut slugs = HashSet::new();
        for connector in &connectors {
            let config = connector.config();
            if !ids.insert(config.id.as_str()) {
                return Err(ConfigError::DuplicateId(config.id.clone()));
            }
            if !slugs.insert(config.slug.as_str()) {
                return Err(ConfigError::DuplicateSlug(config.slug.clone()));
            }
        }
        Ok(Self {
            connectors,
            grants,
            outside_calls_need_approval: true,
        })
    }

    /// Sets whether outside calls marked as needing approval must stop for the owner (`true`,
    /// default) or run right away (`false`).
    pub fn with_approval_required(mut self, required: bool) -> Self {
        self.outside_calls_need_approval = required;
        self
    }

    /// Whether connector approval rules ask the owner before calling.
    pub fn outside_calls_need_approval(&self) -> bool {
        self.outside_calls_need_approval
    }

    pub fn connectors(&self) -> &[Connector] {
        &self.connectors
    }

    pub(crate) fn by_slug(&self, slug: &str) -> Option<&Connector> {
        self.connectors.iter().find(|c| c.config().slug == slug)
    }

    pub(crate) fn by_id(&self, id: &str) -> Option<&Connector> {
        self.connectors.iter().find(|c| c.config().id == id)
    }

    /// Whether `agent_id` holds a grant on the connector that covers anything. A grant that
    /// names no enabled tools covers nothing, so it reaches nothing: the server is not contacted
    /// and the credential is not sent for it.
    pub(crate) fn reaches(&self, agent_id: &str, connector_id: &str) -> bool {
        let Some(connector) = self.by_id(connector_id) else {
            return false;
        };
        let config = connector.config();
        if !config.enabled {
            return false;
        }
        self.grants.iter().any(|g| {
            g.agent_id == agent_id
                && g.connector_id == connector_id
                && match &g.scope {
                    GrantScope::Connector => true,
                    GrantScope::Tools(tools) => tools.iter().any(|t| config.is_tool_enabled(t)),
                }
        })
    }

    /// Whether `agent_id` may use `tool` of the connector.
    pub fn allows(&self, agent_id: &str, connector_id: &str, tool: &str) -> bool {
        let Some(connector) = self.by_id(connector_id) else {
            return false;
        };
        let config = connector.config();
        if !config.enabled || !config.is_tool_enabled(tool) {
            return false;
        }
        self.grants
            .iter()
            .filter(|g| g.agent_id == agent_id && g.connector_id == connector_id)
            .any(|g| match &g.scope {
                GrantScope::Connector => true,
                GrantScope::Tools(tools) => tools.contains(tool),
            })
    }

    /// If `agent_id`'s grants on `connector_id` only name specific tools (never the whole
    /// connector), returns those enabled tool names. Returns `None` if a whole-connector grant
    /// applies.
    pub(crate) fn granted_tool_names(
        &self,
        agent_id: &str,
        connector_id: &str,
    ) -> Option<Vec<String>> {
        let Some(config) = self.by_id(connector_id).map(Connector::config) else {
            return Some(Vec::new());
        };
        if !config.enabled {
            return Some(Vec::new());
        }
        let mut names = BTreeSet::new();
        for grant in self
            .grants
            .iter()
            .filter(|g| g.agent_id == agent_id && g.connector_id == connector_id)
        {
            match &grant.scope {
                GrantScope::Connector => return None,
                GrantScope::Tools(tools) => {
                    for tool in tools {
                        if config.is_tool_enabled(tool) {
                            names.insert(tool.clone());
                        }
                    }
                }
            }
        }
        Some(names.into_iter().collect())
    }

    /// Redacts the credential of every connector of the company, not just the one in use, so
    /// an agent cannot learn one connector's credential through another.
    pub(crate) fn redactor(&self) -> Redactor {
        Redactor::new(self.connectors.iter().filter_map(Connector::credential))
    }
}

/// The exposed name of a connector's tool, or `None` when the tool's name cannot be exposed:
/// empty, longer than fits, or with characters outside `A-Z a-z 0-9 _ -`.
pub(crate) fn exposed_name(slug: &str, tool: &str) -> Option<String> {
    let fits = TOOL_PREFIX.len() + slug.len() + 1 + tool.len() <= MAX_EXPOSED_NAME;
    (valid_tool(tool) && fits).then(|| format!("{TOOL_PREFIX}{slug}_{tool}"))
}

pub(crate) fn valid_tool(tool: &str) -> bool {
    !tool.is_empty()
        && tool
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Splits an exposed name into the connector's short name and the tool's own name. A short
/// name has no underscore, so the first one after the prefix always ends it.
pub(crate) fn split_exposed(name: &str) -> Option<(&str, &str)> {
    if name.len() > MAX_EXPOSED_NAME {
        return None;
    }
    let (slug, tool) = name.strip_prefix(TOOL_PREFIX)?.split_once('_')?;
    (valid_slug(slug) && valid_tool(tool)).then_some((slug, tool))
}

/// Whether a tool name belongs to a connector. The server routes these to the gateway and
/// everything else to its own tools.
pub fn is_connector_tool(name: &str) -> bool {
    name.starts_with(TOOL_PREFIX)
}

/// Every bound on time and size. The defaults are the design's; tests shrink them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Reaching the server and agreeing on a protocol version.
    pub connect_timeout: Duration,
    /// Reading the server's tool list.
    pub list_timeout: Duration,
    /// One tool call, from sending it to the last byte of its answer.
    pub call_timeout: Duration,
    /// Tools kept from one connector. The rest are refused.
    pub max_tools: usize,
    /// Connector tools one agent sees in total, across all its connectors.
    pub max_tools_per_agent: usize,
    /// Pages of a tool list that are followed.
    pub max_list_pages: usize,
    /// A description is cut to this many bytes.
    pub max_description_bytes: usize,
    /// A tool whose argument schema is larger than this is refused.
    pub max_schema_bytes: usize,
    /// A result is cut to this many bytes of text.
    pub max_result_bytes: usize,
    /// One message from the server. A larger one fails the request and is never held whole.
    pub max_message_bytes: usize,
    /// The arguments of one call. Larger ones are refused without calling.
    pub max_arguments_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(15),
            list_timeout: Duration::from_secs(15),
            call_timeout: Duration::from_secs(60),
            max_tools: 5_000,
            max_tools_per_agent: 5_000,
            max_list_pages: 100,
            max_description_bytes: 1024,
            max_schema_bytes: 16 * 1024,
            max_result_bytes: 64 * 1024,
            max_message_bytes: 1024 * 1024,
            max_arguments_bytes: 256 * 1024,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposed_names_split_back_into_the_same_parts() {
        assert_eq!(
            exposed_name("github", "create_pull_request").as_deref(),
            Some("x_github_create_pull_request")
        );
        assert_eq!(
            split_exposed("x_github_create_pull_request"),
            Some(("github", "create_pull_request"))
        );
        // A tool that starts with an underscore still splits at the first one.
        assert_eq!(split_exposed("x_a__b"), Some(("a", "_b")));
        for bad in [
            "task_create",
            "x_",
            "x__tool",
            "x_Slug_tool",
            "x_slug_",
            "x_slug",
        ] {
            assert_eq!(split_exposed(bad), None, "{bad}");
        }
    }

    fn config(url: &str) -> ConnectorConfig {
        ConnectorConfig {
            id: "c1".into(),
            slug: "github".into(),
            name: "GitHub".into(),
            url: url.into(),
            auth: AuthScheme::Bearer,
            headers: BTreeMap::new(),
            enabled: true,
            approval: ApprovalRule::default(),
            disabled_tools: BTreeSet::new(),
        }
    }

    fn build(config: ConnectorConfig) -> Result<Connector, ConfigError> {
        Connector::new(config, Some(Secret::new("tok_ABCDEFGHIJKLMNOP")))
    }

    #[test]
    fn an_address_must_be_https_or_this_computer_and_carry_no_secret() {
        for good in [
            "https://api.example.test/mcp/",
            "http://127.0.0.1:8000/mcp",
            "http://localhost:8000/mcp",
            "http://[::1]:8000/mcp",
            "HTTPS://Example.Test",
        ] {
            assert!(build(config(good)).is_ok(), "{good}");
        }
        for bad in [
            "http://example.test/mcp",
            "http://192.168.1.10/mcp",
            "http://localhost.example.test/mcp",
            "ftp://example.test/",
            "file:///etc/passwd",
            "example.test/mcp",
            "",
        ] {
            assert_eq!(build(config(bad)).unwrap_err(), ConfigError::Url, "{bad}");
        }
        for leaky in [
            "https://user:pass@example.test/mcp",
            "https://token@example.test/mcp",
            "https://example.test/mcp?api_key=abc",
            "https://example.test/mcp#frag",
        ] {
            assert_eq!(
                build(config(leaky)).unwrap_err(),
                ConfigError::UrlCarriesSecret,
                "{leaky}"
            );
        }
    }

    #[test]
    fn a_short_name_is_lowercase_letters_and_digits() {
        for good in ["a", "github", "g2", "abcdefghijkl"] {
            let mut c = config("https://e.test");
            c.slug = good.into();
            assert!(build(c).is_ok(), "{good}");
        }
        for bad in [
            "",
            "GitHub",
            "git_hub",
            "git-hub",
            "2g",
            "abcdefghijklm",
            "gité",
        ] {
            let mut c = config("https://e.test");
            c.slug = bad.into();
            assert_eq!(build(c).unwrap_err(), ConfigError::Slug, "{bad}");
        }
    }

    #[test]
    fn a_credential_must_match_the_scheme_and_be_long_enough_to_redact() {
        let plain = config("https://e.test");
        let with = |secret: &str| Connector::new(plain.clone(), Some(Secret::new(secret)));
        assert_eq!(with("short").unwrap_err(), ConfigError::Credential);
        assert_eq!(
            with("has a\nnewline in it\n").unwrap_err(),
            ConfigError::Credential
        );
        assert_eq!(with(" leading-space").unwrap_err(), ConfigError::Credential);
        assert_eq!(
            with("clé-secrète-longue").unwrap_err(),
            ConfigError::Credential
        );
        assert_eq!(
            with("two words here").unwrap_err(),
            ConfigError::BearerToken
        );
        assert_eq!(
            Connector::new(plain.clone(), None).unwrap_err(),
            ConfigError::CredentialMissing
        );
        let mut open = plain.clone();
        open.auth = AuthScheme::None;
        assert_eq!(
            Connector::new(open, Some(Secret::new("tok_ABCDEFGHIJKLMNOP"))).unwrap_err(),
            ConfigError::CredentialUnexpected
        );
        // A header credential may contain spaces, as in `Basic dXNlcjpwYXNz`.
        let mut header = plain.clone();
        header.auth = AuthScheme::Header {
            name: "Authorization".into(),
        };
        assert!(Connector::new(header, Some(Secret::new("Basic dXNlcjpwYXNz"))).is_ok());
        // No error text above could hold a credential: the errors carry no such field.
        assert!(!format!("{:?}", with("short").unwrap_err()).contains("short"));
    }

    #[test]
    fn headers_cannot_take_over_the_connection_or_smuggle_a_credential() {
        for (name, extra_ok, auth_ok) in [
            ("X-MCP-Readonly", true, true),
            ("X-Api-Key", true, true),
            ("Authorization", false, true),
            ("Cookie", false, true),
            ("Host", false, false),
            ("Content-Type", false, false),
            ("Accept", false, false),
            ("Mcp-Session-Id", false, false),
            ("Mcp-Method", false, false),
            ("bad name", false, false),
            ("", false, false),
        ] {
            let mut extra = config("https://e.test");
            extra.headers.insert(name.into(), "v".into());
            assert_eq!(build(extra).is_ok(), extra_ok, "extra header {name:?}");
            let mut auth = config("https://e.test");
            auth.auth = AuthScheme::Header { name: name.into() };
            assert_eq!(build(auth).is_ok(), auth_ok, "credential header {name:?}");
        }
        let mut bad_value = config("https://e.test");
        bad_value.headers.insert("X-A".into(), "line\nbreak".into());
        assert_eq!(
            build(bad_value).unwrap_err(),
            ConfigError::HeaderValue("X-A".into())
        );
        // The same header cannot be both the credential and an extra.
        let mut twice = config("https://e.test");
        twice.auth = AuthScheme::Header {
            name: "X-Api-Key".into(),
        };
        twice.headers.insert("x-api-key".into(), "v".into());
        assert_eq!(
            build(twice).unwrap_err(),
            ConfigError::HeaderName("x-api-key".into())
        );
    }

    #[test]
    fn grants_are_per_agent_and_add_up() {
        let connector = build(config("https://e.test")).unwrap();
        let grant = |agent: &str, scope: GrantScope| Grant {
            agent_id: agent.into(),
            connector_id: "c1".into(),
            scope,
        };
        let tools =
            |names: &[&str]| GrantScope::Tools(names.iter().map(|n| n.to_string()).collect());
        let access = Access::new(
            vec![connector],
            vec![
                grant("a", tools(&["read"])),
                grant("a", tools(&["search"])),
                grant("b", GrantScope::Connector),
                Grant {
                    agent_id: "c".into(),
                    connector_id: "other".into(),
                    scope: GrantScope::Connector,
                },
            ],
        )
        .unwrap();
        assert!(access.allows("a", "c1", "read") && access.allows("a", "c1", "search"));
        assert!(!access.allows("a", "c1", "write"));
        assert!(access.allows("b", "c1", "anything"));
        assert!(!access.allows("c", "c1", "read") && !access.reaches("c", "c1"));
        assert!(!access.allows("nobody", "c1", "read"));
        // Names are exact: no patterns, no case folding.
        assert!(!access.allows("a", "c1", "READ") && !access.allows("a", "c1", "*"));
    }

    #[test]
    fn a_stored_connector_reads_back_and_fills_in_safe_defaults() {
        let stored = r#"{"id":"c1","slug":"gh","name":"GitHub","url":"https://e.test"}"#;
        let config: ConnectorConfig = serde_json::from_str(stored).unwrap();
        assert_eq!(config.auth, AuthScheme::None);
        assert_eq!(config.approval, ApprovalRule::Always);
        assert!(config.enabled);
        let full = ConnectorConfig {
            auth: AuthScheme::Header {
                name: "X-Api-Key".into(),
            },
            approval: ApprovalRule::AllExcept(["read".to_owned()].into()),
            ..config
        };
        let text = serde_json::to_string(&full).unwrap();
        assert!(
            text.contains(r#""auth":{"type":"header","name":"X-Api-Key"}"#),
            "{text}"
        );
        assert!(
            text.contains(r#""approval":{"type":"all_except","tools":["read"]}"#),
            "{text}"
        );
        assert_eq!(
            serde_json::from_str::<ConnectorConfig>(&text).unwrap(),
            full
        );
        let grant = Grant {
            agent_id: "a".into(),
            connector_id: "c1".into(),
            scope: GrantScope::Connector,
        };
        assert_eq!(
            serde_json::to_string(&grant).unwrap(),
            r#"{"agent_id":"a","connector_id":"c1","scope":{"type":"connector"}}"#
        );
    }

    #[test]
    fn a_grant_that_names_no_tools_reaches_nothing() {
        let connector = Connector::new(
            ConnectorConfig {
                id: "c1".into(),
                slug: "s".into(),
                name: "S".into(),
                url: "https://example.test/mcp".into(),
                auth: AuthScheme::None,
                headers: BTreeMap::new(),
                enabled: true,
                approval: ApprovalRule::Never,
                disabled_tools: BTreeSet::new(),
            },
            None,
        )
        .unwrap();
        let grant = |scope| Grant {
            agent_id: "a".into(),
            connector_id: "c1".into(),
            scope,
        };
        let reach = |scopes: Vec<GrantScope>| {
            let grants = scopes.into_iter().map(grant).collect();
            let access = Access::new(vec![connector.clone()], grants).unwrap();
            (access.reaches("a", "c1"), access.allows("a", "c1", "read"))
        };
        assert_eq!(
            reach(vec![GrantScope::Tools(BTreeSet::new())]),
            (false, false)
        );
        assert_eq!(reach(vec![]), (false, false));
        let read = GrantScope::Tools(BTreeSet::from(["read".to_owned()]));
        assert_eq!(reach(vec![read.clone()]), (true, true));
        assert_eq!(reach(vec![GrantScope::Connector]), (true, true));
        // An empty grant beside another changes nothing.
        assert_eq!(
            reach(vec![GrantScope::Tools(BTreeSet::new()), read]),
            (true, true)
        );
    }

    #[test]
    fn odd_tool_names_are_refused_not_altered() {
        let long = "a".repeat(MAX_EXPOSED_NAME);
        for bad in ["", "a.b", "a/b", "a b", "naïve", "tool\n", long.as_str()] {
            assert_eq!(exposed_name("s", bad), None, "{bad:?}");
        }
        // The longest name that fits, and one more character that does not.
        let fits = "a".repeat(MAX_EXPOSED_NAME - 4);
        assert_eq!(
            exposed_name("s", &fits).map(|n| n.len()),
            Some(MAX_EXPOSED_NAME)
        );
        assert_eq!(exposed_name("s", &format!("{fits}a")), None);
    }

    #[test]
    fn disabled_tools_are_blocked_in_allows_reaches_and_granted_tool_names() {
        let connector = Connector::new(
            ConnectorConfig {
                id: "c1".into(),
                slug: "s".into(),
                name: "S".into(),
                url: "https://example.test/mcp".into(),
                auth: AuthScheme::None,
                headers: BTreeMap::new(),
                enabled: true,
                approval: ApprovalRule::Never,
                disabled_tools: BTreeSet::from(["write".to_owned()]),
            },
            None,
        )
        .unwrap();
        // Whole-connector grant: read allowed, write disabled.
        let access_whole = Access::new(
            vec![connector.clone()],
            vec![Grant {
                agent_id: "a".into(),
                connector_id: "c1".into(),
                scope: GrantScope::Connector,
            }],
        )
        .unwrap();
        assert!(access_whole.reaches("a", "c1"));
        assert!(access_whole.allows("a", "c1", "read"));
        assert!(!access_whole.allows("a", "c1", "write"));
        assert_eq!(access_whole.granted_tool_names("a", "c1"), None);

        // Tools grant naming ONLY disabled tools reaches nothing.
        let access_only_disabled = Access::new(
            vec![connector.clone()],
            vec![Grant {
                agent_id: "a".into(),
                connector_id: "c1".into(),
                scope: GrantScope::Tools(BTreeSet::from(["write".to_owned()])),
            }],
        )
        .unwrap();
        assert!(!access_only_disabled.reaches("a", "c1"));
        assert!(!access_only_disabled.allows("a", "c1", "write"));
        assert_eq!(
            access_only_disabled.granted_tool_names("a", "c1"),
            Some(vec![])
        );

        // Tools grant mixing enabled and disabled tools filters out disabled tools.
        let access_mixed = Access::new(
            vec![connector],
            vec![Grant {
                agent_id: "a".into(),
                connector_id: "c1".into(),
                scope: GrantScope::Tools(BTreeSet::from(["read".to_owned(), "write".to_owned()])),
            }],
        )
        .unwrap();
        assert!(access_mixed.reaches("a", "c1"));
        assert!(access_mixed.allows("a", "c1", "read"));
        assert!(!access_mixed.allows("a", "c1", "write"));
        assert_eq!(
            access_mixed.granted_tool_names("a", "c1"),
            Some(vec!["read".to_owned()])
        );
    }
}
