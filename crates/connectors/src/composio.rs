//! Composio REST client (v3 / v3.1) for zerohead (`plan/11-composio.md`, `plan/26-composio-direct.md`).
//!
//! Talks only to `https://backend.composio.dev` (overridable strictly behind the test-only
//! `test-support` feature; no environment variable is read here). Uses the same HTTP discipline
//! as MCP connectors: no redirects, no proxy, bounded response sizes, per-stage timeouts,
//! cancellation tokens, no automatic retries, and secret redaction on every outside string.
//!
//! # Composio v3 / v3.1 shapes this client relies on (checked against `docs.composio.dev`)
//! - `GET /api/v3/toolkits` (`sort_by`, `include_deprecated`, `limit`, `search`, `cursor`):
//!   `{ items: [{ slug, name, meta: { description, version, available_versions } | description,
//!   version, available_versions, auth_schemes, composio_managed_auth_schemes,
//!   auth_config_details }], next_cursor | cursor }`.
//! - `GET /api/v3/toolkits/{slug}`: single toolkit object in the same shape as an item above.
//! - `GET /api/v3/auth_configs` (`toolkit_slug`, `is_composio_managed`):
//!   `{ items: [{ id, auth_scheme, is_composio_managed }] }`.
//! - `POST /api/v3/auth_configs`: returns `{ id | auth_config: { id } }`.
//! - `POST /api/v3/connected_accounts/link` (`auth_config_id`, `user_id`):
//!   returns `{ redirect_url, connected_account_id | id, expires_at }`.
//! - `POST /api/v3/connected_accounts` (`auth_config_id`, `user_id`, `connection`):
//!   returns `{ id, status, user_id, toolkit: { slug }, auth_config: { id, auth_scheme } }`.
//! - `GET /api/v3/connected_accounts` (`limit`, `cursor`, optional `user_ids`, `toolkit_slugs`):
//!   `{ items: [{ id, user_id, status, toolkit: { slug } | toolkit_slug,
//!   auth_config: { id, auth_scheme }, label | email | account_label | params.email |
//!   state.val.email }], next_cursor | cursor }`.
//! - `GET /api/v3/connected_accounts/{id}`: single account object in the same shape.
//! - `DELETE /api/v3/connected_accounts/{id}`: HTTP 2xx or 404 (already gone).
//! - `GET /api/v3/tools` (`toolkit_slug`, `toolkit_versions`, `limit`, `tool_slugs`, `search`,
//!   `cursor`): `{ items: [{ slug, name, description, input_parameters, annotations, readOnlyHint,
//!   tags, toolkit }], next_cursor | cursor }`.
//! - `POST /api/v3.1/tools/execute/{tool_slug}` (`user_id`, `connected_account_id`, `version`,
//!   `arguments`): `{ successful, data, error }`.
//! - Trigger and webhook shapes live at the top of `crates/connectors/src/composio/triggers.rs`.

use std::collections::HashSet;
use std::time::Duration;

use http::header::{ACCEPT, CONTENT_TYPE, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio_util::sync::CancellationToken;

use crate::config::{ConfigError, Limits};
use crate::secret::{MIN_SECRET_LEN, Redactor, Secret, Shape};
use crate::upstream::{Failure, FailureKind, Stage};

mod triggers;
#[cfg(feature = "test-support")]
pub use triggers::sign_composio_webhook;
pub use triggers::{
    COMPOSIO_ACCOUNT_EXPIRED_EVENT, COMPOSIO_TRIGGER_EVENT, ComposioEvent, ComposioTriggerType,
    ComposioWebhookSubscription, WEBHOOK_MAX_AGE_MS, WEBHOOK_TOLERANCE_MS, parse_composio_event,
    verify_composio_webhook, webhook_timestamp_fits,
};

/// The fixed Composio API origin in all production and release builds.
pub const COMPOSIO_BASE_URL: &str = "https://backend.composio.dev";

/// Plain-word error surfaced when Composio returns 429, 5xx, times out, or sends an unreadable answer.
pub const COMPOSIO_UNREACHABLE_MSG: &str = "Composio could not be reached. Try again later.";

/// Toolkits surfaced by name before searching (`plan/11` §9 Q6).
pub const FEATURED_TOOLKITS: &[&str] = &[
    "gmail",
    "googlecalendar",
    "slack",
    "github",
    "linear",
    "notion",
];

const MAX_KEY_LEN: usize = 8192;
const MAX_TOOLKIT_DESC: usize = 512;
const MAX_DETAIL: usize = 512;

/// What identifies one Composio toolkit connector inside [`crate::Connector`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposioTarget {
    /// Composio toolkit slug (e.g. `gmail`, `slack`, `googlecalendar`).
    pub toolkit: String,
    /// Pinned toolkit version (never implicit `latest`).
    pub version: String,
    /// Company's Composio user ID: `zh-<company_id>`.
    pub user_id: String,
    /// Connected account ID at Composio, when signed in.
    pub connected_account_id: Option<String>,
}

/// Summary of a Composio toolkit as returned by `/api/v3/toolkits`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposioToolkitInfo {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub auth_schemes: Vec<String>,
    pub managed_auth_schemes: Vec<String>,
    pub latest_version: Option<String>,
    pub available_versions: Vec<String>,
}

/// Result of `POST /api/v3/connected_accounts/link`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposioConnectLink {
    pub redirect_url: String,
    pub connected_account_id: String,
    pub expires_at: Option<String>,
}

/// Status of one connected account at Composio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComposioAccountInfo {
    pub id: String,
    pub user_id: String,
    pub toolkit_slug: String,
    /// Raw status from Composio (`ACTIVE`, `INITIATED`, `INITIALIZING`, `EXPIRED`, `FAILED`, ...).
    pub status: String,
    pub auth_config_id: Option<String>,
    pub auth_scheme: Option<String>,
    /// Optional human label (e.g. account email) when Composio includes one.
    pub label: Option<String>,
}

/// Checks a Composio API key before storing or sending it.
pub fn validate_composio_key(secret: &Secret) -> Result<(), ConfigError> {
    let value = secret.expose();
    let printable = value.bytes().all(|b| (0x20..=0x7E).contains(&b));
    if !(MIN_SECRET_LEN..=MAX_KEY_LEN).contains(&value.len())
        || !printable
        || value.starts_with(' ')
        || value.ends_with(' ')
        || value.contains(' ')
    {
        return Err(ConfigError::Credential);
    }
    Ok(())
}

/// Suggests a valid zerohead connector short name (1–12 lowercase `[a-z0-9]`, starting with a
/// letter) for a Composio toolkit slug.
pub fn suggest_composio_slug(toolkit: &str) -> String {
    let lower = toolkit.trim().to_ascii_lowercase();
    if lower == "googlecalendar" {
        return "gcalendar".to_owned();
    }
    let cleaned: String = lower
        .chars()
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        .collect();
    let trimmed = cleaned.trim_start_matches(|c: char| c.is_ascii_digit());
    if trimmed.is_empty() {
        "composio".to_owned()
    } else {
        trimmed.chars().take(12).collect()
    }
}

/// Client for Composio's v3/v3.1 REST API.
#[derive(Clone, Debug)]
pub struct ComposioClient {
    http: reqwest::Client,
    base_url: String,
    limits: Limits,
}

impl ComposioClient {
    pub fn new(limits: Limits) -> Result<Self, String> {
        let http = build_http(&limits)?;
        Ok(Self {
            http,
            base_url: COMPOSIO_BASE_URL.to_owned(),
            limits,
        })
    }

    pub(crate) fn with_http_and_base(
        http: reqwest::Client,
        base_url: String,
        limits: Limits,
    ) -> Self {
        Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            limits,
        }
    }

    #[cfg(feature = "test-support")]
    pub fn for_test(base_url: String, limits: Limits) -> Result<Self, String> {
        let http = build_http(&limits)?;
        Ok(Self::with_http_and_base(http, base_url, limits))
    }

    /// Verifies that the project API key is accepted by Composio.
    pub async fn verify_key(
        &self,
        api_key: &Secret,
        cancel: &CancellationToken,
    ) -> Result<(), Failure> {
        let url = format!("{}/api/v3/toolkits?limit=1", self.base_url);
        let redactor = Redactor::new([api_key]);
        let body = self
            .get_json(
                &url,
                api_key,
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        if !body["items"].is_array() {
            return Err(Failure::protocol(Stage::Connect, COMPOSIO_UNREACHABLE_MSG));
        }
        Ok(())
    }

    /// Lists every available toolkit across cursor pages, optionally filtered by `search`.
    pub async fn list_toolkits(
        &self,
        api_key: &Secret,
        search: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Vec<ComposioToolkitInfo>, Failure> {
        let redactor = Redactor::new([api_key]);
        let mut collected = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors: HashSet<String> = HashSet::new();
        for page in 0..self.limits.max_list_pages {
            let mut url = reqwest::Url::parse(&format!("{}/api/v3/toolkits", self.base_url))
                .map_err(|_| Failure::protocol(Stage::List, "invalid Composio address"))?;
            {
                let mut q = url.query_pairs_mut();
                q.append_pair("sort_by", "usage");
                q.append_pair("include_deprecated", "false");
                q.append_pair("limit", "100");
                if let Some(s) = search.map(str::trim).filter(|s| !s.is_empty()) {
                    q.append_pair("search", s);
                }
                if let Some(ref c) = cursor {
                    q.append_pair("cursor", c);
                }
            }
            let body = self
                .get_json(
                    url.as_str(),
                    api_key,
                    Stage::List,
                    self.limits.list_timeout,
                    &redactor,
                    cancel,
                )
                .await?;
            let items = body["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            collected.extend(
                items
                    .iter()
                    .filter_map(|item| parse_toolkit(item, &redactor)),
            );
            match advance_cursor(&body, &mut seen_cursors, page, self.limits.max_list_pages) {
                PageStep::Done => break,
                PageStep::Next(next) => cursor = Some(next),
                PageStep::TooManyPages => {
                    return Err(Failure::new_pub(
                        FailureKind::TooLarge,
                        Stage::List,
                        format!(
                            "Composio's toolkit list did not end within {} pages",
                            self.limits.max_list_pages
                        ),
                    ));
                }
            }
        }
        Ok(collected)
    }

    /// Gets one toolkit's details, including its latest version and auth schemes.
    pub async fn get_toolkit(
        &self,
        api_key: &Secret,
        slug: &str,
        cancel: &CancellationToken,
    ) -> Result<ComposioToolkitInfo, Failure> {
        let slug_clean = slug.trim().to_ascii_lowercase();
        let mut url = reqwest::Url::parse(&format!("{}/api/v3/toolkits", self.base_url))
            .map_err(|_| Failure::protocol(Stage::List, "invalid Composio address"))?;
        url.path_segments_mut()
            .map_err(|()| Failure::protocol(Stage::List, "invalid Composio address"))?
            .push(&slug_clean);
        let redactor = Redactor::new([api_key]);
        let body = self
            .get_json(
                url.as_str(),
                api_key,
                Stage::List,
                self.limits.list_timeout,
                &redactor,
                cancel,
            )
            .await?;
        parse_toolkit(&body, &redactor).ok_or_else(|| {
            Failure::protocol(Stage::List, "Composio returned an unreadable toolkit")
        })
    }

    /// Finds an existing Composio-managed auth config for `toolkit`, or creates one.
    pub async fn ensure_managed_auth_config(
        &self,
        api_key: &Secret,
        toolkit: &str,
        cancel: &CancellationToken,
    ) -> Result<String, Failure> {
        self.ensure_auth_config(api_key, toolkit, true, cancel)
            .await
    }

    /// Finds an existing API-key auth config for `toolkit`, or creates one.
    pub async fn ensure_api_key_auth_config(
        &self,
        api_key: &Secret,
        toolkit: &str,
        cancel: &CancellationToken,
    ) -> Result<String, Failure> {
        self.ensure_auth_config(api_key, toolkit, false, cancel)
            .await
    }

    async fn ensure_auth_config(
        &self,
        api_key: &Secret,
        toolkit: &str,
        managed: bool,
        cancel: &CancellationToken,
    ) -> Result<String, Failure> {
        let slug = toolkit.trim().to_ascii_lowercase();
        let redactor = Redactor::new([api_key]);
        let mut list_url =
            reqwest::Url::parse(&format!("{}/api/v3/auth_configs", self.base_url))
                .map_err(|_| Failure::protocol(Stage::Connect, "invalid Composio address"))?;
        {
            let mut q = list_url.query_pairs_mut();
            q.append_pair("toolkit_slug", &slug);
            if managed {
                q.append_pair("is_composio_managed", "true");
            }
        }
        let existing = self
            .get_json(
                list_url.as_str(),
                api_key,
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        if let Some(items) = existing["items"].as_array() {
            for item in items {
                let item_managed = item["is_composio_managed"].as_bool().unwrap_or(false);
                let scheme = item["auth_scheme"].as_str().unwrap_or("");
                let matches = if managed {
                    item_managed
                } else {
                    scheme.eq_ignore_ascii_case("API_KEY")
                        || scheme.eq_ignore_ascii_case("BEARER_TOKEN")
                };
                if matches && let Some(id) = item["id"].as_str().filter(|s| !s.is_empty()) {
                    return Ok(id.to_owned());
                }
            }
        }

        let create_url = format!("{}/api/v3/auth_configs", self.base_url);
        let payload = if managed {
            json!({
                "toolkit": { "slug": slug },
                "auth_config": {
                    "name": format!("zerohead {slug}"),
                    "type": "use_composio_managed_auth",
                }
            })
        } else {
            json!({
                "toolkit": { "slug": slug },
                "auth_config": {
                    "name": format!("zerohead {slug}"),
                    "type": "use_custom_auth",
                    "authScheme": "API_KEY",
                }
            })
        };
        let created = self
            .post_json(
                &create_url,
                api_key,
                &payload,
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        created["auth_config"]["id"]
            .as_str()
            .or_else(|| created["id"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                Failure::protocol(Stage::Connect, "Composio did not return an auth config ID")
            })
    }

    /// Creates a hosted Connect Link for the owner to sign in to a toolkit.
    pub async fn create_connect_link(
        &self,
        api_key: &Secret,
        auth_config_id: &str,
        user_id: &str,
        cancel: &CancellationToken,
    ) -> Result<ComposioConnectLink, Failure> {
        let url = format!("{}/api/v3/connected_accounts/link", self.base_url);
        let redactor = Redactor::new([api_key]);
        let payload = json!({
            "auth_config_id": auth_config_id,
            "user_id": user_id,
        });
        let body = self
            .post_json(
                &url,
                api_key,
                &payload,
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        let redirect_url = body["redirect_url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Failure::protocol(Stage::Connect, "Composio did not return a sign-in link")
            })?
            .to_owned();
        if !valid_redirect_url(&redirect_url) {
            return Err(Failure::protocol(
                Stage::Connect,
                "Composio returned an unsafe sign-in link",
            ));
        }
        let connected_account_id = body["connected_account_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                Failure::protocol(
                    Stage::Connect,
                    "Composio did not return a connected account ID",
                )
            })?
            .to_owned();
        let expires_at = body["expires_at"].as_str().map(str::to_owned);
        Ok(ComposioConnectLink {
            redirect_url,
            connected_account_id,
            expires_at,
        })
    }

    /// Connects a non-OAuth toolkit using an API key sent once to Composio.
    pub async fn connect_with_api_key(
        &self,
        api_key: &Secret,
        auth_config_id: &str,
        user_id: &str,
        provider_key: &Secret,
        cancel: &CancellationToken,
    ) -> Result<ComposioAccountInfo, Failure> {
        let url = format!("{}/api/v3/connected_accounts", self.base_url);
        let redactor = Redactor::new([api_key, provider_key]);
        let payload = json!({
            "user_id": user_id,
            "auth_config_id": auth_config_id,
            "connection": {
                "state": {
                    "authScheme": "API_KEY",
                    "val": {
                        "status": "ACTIVE",
                        "generic_api_key": provider_key.expose(),
                    }
                }
            }
        });
        let body = self
            .post_json(
                &url,
                api_key,
                &payload,
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        parse_account(&body).ok_or_else(|| {
            Failure::protocol(
                Stage::Connect,
                "Composio did not return the connected account",
            )
        })
    }

    /// Reads one connected account's status from Composio.
    pub async fn get_connected_account(
        &self,
        api_key: &Secret,
        account_id: &str,
        cancel: &CancellationToken,
    ) -> Result<ComposioAccountInfo, Failure> {
        let mut url = reqwest::Url::parse(&format!("{}/api/v3/connected_accounts", self.base_url))
            .map_err(|_| Failure::protocol(Stage::Connect, "invalid Composio address"))?;
        url.path_segments_mut()
            .map_err(|()| Failure::protocol(Stage::Connect, "invalid Composio address"))?
            .push(account_id);
        let redactor = Redactor::new([api_key]);
        let body = self
            .get_json(
                url.as_str(),
                api_key,
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        parse_account(&body)
            .ok_or_else(|| Failure::protocol(Stage::Connect, COMPOSIO_UNREACHABLE_MSG))
    }

    /// Lists connected accounts for one user (`zh-<company_id>`), following cursor pages.
    pub async fn list_connected_accounts(
        &self,
        api_key: &Secret,
        user_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<ComposioAccountInfo>, Failure> {
        self.list_connected_accounts_filtered(api_key, Some(user_id), cancel)
            .await
    }

    /// Lists every connected account in the owner's Composio project across all `user_id`s and
    /// cursor pages.
    pub async fn list_all_connected_accounts(
        &self,
        api_key: &Secret,
        cancel: &CancellationToken,
    ) -> Result<Vec<ComposioAccountInfo>, Failure> {
        self.list_connected_accounts_filtered(api_key, None, cancel)
            .await
    }

    async fn list_connected_accounts_filtered(
        &self,
        api_key: &Secret,
        user_id: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Vec<ComposioAccountInfo>, Failure> {
        let redactor = Redactor::new([api_key]);
        let mut collected = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors: HashSet<String> = HashSet::new();
        for page in 0..self.limits.max_list_pages {
            let mut url =
                reqwest::Url::parse(&format!("{}/api/v3/connected_accounts", self.base_url))
                    .map_err(|_| Failure::protocol(Stage::List, "invalid Composio address"))?;
            {
                let mut q = url.query_pairs_mut();
                q.append_pair("limit", "100");
                if let Some(uid) = user_id {
                    q.append_pair("user_ids", uid);
                }
                if let Some(ref c) = cursor {
                    q.append_pair("cursor", c);
                }
            }
            let body = self
                .get_json(
                    url.as_str(),
                    api_key,
                    Stage::List,
                    self.limits.list_timeout,
                    &redactor,
                    cancel,
                )
                .await?;
            let items = body["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            collected.extend(items.iter().filter_map(parse_account));
            match advance_cursor(&body, &mut seen_cursors, page, self.limits.max_list_pages) {
                PageStep::Done => break,
                PageStep::Next(next) => cursor = Some(next),
                PageStep::TooManyPages => {
                    return Err(Failure::new_pub(
                        FailureKind::TooLarge,
                        Stage::List,
                        format!(
                            "Composio's connected account list did not end within {} pages",
                            self.limits.max_list_pages
                        ),
                    ));
                }
            }
        }
        Ok(collected)
    }

    /// Deletes a connected account at Composio. 404 is treated as already gone.
    pub async fn delete_connected_account(
        &self,
        api_key: &Secret,
        account_id: &str,
        cancel: &CancellationToken,
    ) -> Result<(), Failure> {
        let mut url = reqwest::Url::parse(&format!("{}/api/v3/connected_accounts", self.base_url))
            .map_err(|_| Failure::protocol(Stage::Connect, "invalid Composio address"))?;
        url.path_segments_mut()
            .map_err(|()| Failure::protocol(Stage::Connect, "invalid Composio address"))?
            .push(account_id);
        let mut req = self.http.delete(url.as_str());
        req = apply_headers(req, api_key);
        let resp = send_bounded(
            req,
            Stage::Connect,
            self.limits.connect_timeout,
            cancel,
            &self.limits,
        )
        .await?;
        if resp.status == 404 || (200..300).contains(&resp.status) {
            return Ok(());
        }
        Err(status_failure(resp.status, Stage::Connect))
    }

    /// Lists raw Composio tools for a toolkit at its pinned version, following pagination up to
    /// `limits.max_list_pages`. Optionally filters by `tool_slugs` or `search`.
    pub(crate) async fn list_tools_raw(
        &self,
        api_key: &Secret,
        target: &ComposioTarget,
        tool_slugs: Option<&[String]>,
        search: Option<&str>,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, Failure> {
        let mut collected = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen_cursors: HashSet<String> = HashSet::new();
        for page in 0..self.limits.max_list_pages {
            let mut url = reqwest::Url::parse(&format!("{}/api/v3/tools", self.base_url))
                .map_err(|_| Failure::protocol(Stage::List, "invalid Composio address"))?;
            {
                let mut q = url.query_pairs_mut();
                q.append_pair("toolkit_slug", &target.toolkit);
                if !target.version.is_empty() {
                    q.append_pair("toolkit_versions", &target.version);
                }
                q.append_pair("limit", "100");
                if let Some(slugs) = tool_slugs
                    && !slugs.is_empty()
                {
                    q.append_pair("tool_slugs", &slugs.join(","));
                }
                if let Some(s) = search.map(str::trim).filter(|s| !s.is_empty()) {
                    q.append_pair("search", s);
                }
                if let Some(ref c) = cursor {
                    q.append_pair("cursor", c);
                }
            }
            let body = self
                .get_json(
                    url.as_str(),
                    api_key,
                    Stage::List,
                    self.limits.list_timeout,
                    redactor,
                    cancel,
                )
                .await?;
            let items = body["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            collected.extend(items.iter().cloned());
            match advance_cursor(&body, &mut seen_cursors, page, self.limits.max_list_pages) {
                PageStep::Done => break,
                PageStep::Next(next) => {
                    if collected.len() >= self.limits.max_tools {
                        return Err(Failure::new_pub(
                            FailureKind::TooLarge,
                            Stage::List,
                            format!(
                                "Composio's tool list exceeded {} tools",
                                self.limits.max_tools
                            ),
                        ));
                    }
                    cursor = Some(next);
                }
                PageStep::TooManyPages => {
                    if collected.len() >= self.limits.max_tools {
                        return Err(Failure::new_pub(
                            FailureKind::TooLarge,
                            Stage::List,
                            format!(
                                "Composio's tool list exceeded {} tools",
                                self.limits.max_tools
                            ),
                        ));
                    }
                    return Err(Failure::new_pub(
                        FailureKind::TooLarge,
                        Stage::List,
                        format!(
                            "Composio's tool list did not end within {} pages",
                            self.limits.max_list_pages
                        ),
                    ));
                }
            }
        }
        Ok(collected)
    }

    /// Executes one Composio tool directly via `POST /api/v3.1/tools/execute/{tool_slug}` and
    /// shapes the answer into the MCP-compatible JSON that [`crate::catalog::output`] reads.
    pub(crate) async fn execute_tool_raw(
        &self,
        api_key: &Secret,
        target: &ComposioTarget,
        tool_slug: &str,
        arguments: Map<String, Value>,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Value, Failure> {
        let Some(ref account_id) = target.connected_account_id else {
            return Err(Failure::new_pub(
                FailureKind::Unauthorized,
                Stage::Connect,
                "this toolkit is not signed in; connect or reconnect it in Connectors",
            ));
        };
        let mut url = reqwest::Url::parse(&format!("{}/api/v3.1/tools/execute", self.base_url))
            .map_err(|_| Failure::protocol(Stage::Connect, "invalid Composio address"))?;
        url.path_segments_mut()
            .map_err(|()| Failure::protocol(Stage::Connect, "invalid Composio address"))?
            .push(tool_slug);

        let payload = json!({
            "user_id": target.user_id,
            "connected_account_id": account_id,
            "version": target.version,
            "arguments": Value::Object(arguments),
        });
        let body = self
            .post_json(
                url.as_str(),
                api_key,
                &payload,
                Stage::Call,
                self.limits.call_timeout,
                redactor,
                cancel,
            )
            .await?;

        let Some(successful) = body.get("successful").and_then(Value::as_bool) else {
            return Err(Failure::protocol(Stage::Call, COMPOSIO_UNREACHABLE_MSG));
        };
        if successful {
            let data = &body["data"];
            if data.is_null() {
                Ok(json!({ "content": [], "isError": false }))
            } else {
                Ok(json!({
                    "content": [],
                    "structuredContent": data,
                    "isError": false,
                }))
            }
        } else {
            let err_val = &body["error"];
            let text = match err_val {
                Value::String(s) if !s.trim().is_empty() => s.clone(),
                Value::Null => {
                    if !body["data"].is_null() {
                        body["data"].to_string()
                    } else {
                        "Composio reported a tool error".to_owned()
                    }
                }
                other => other.to_string(),
            };
            Ok(json!({
                "content": [{ "type": "text", "text": text }],
                "isError": true,
            }))
        }
    }

    async fn get_json(
        &self,
        url: &str,
        api_key: &Secret,
        stage: Stage,
        timeout: Duration,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Value, Failure> {
        let req = apply_headers(self.http.get(url), api_key);
        let resp = send_bounded(req, stage, timeout, cancel, &self.limits).await?;
        parse_json_response(resp, stage, redactor)
    }

    #[allow(clippy::too_many_arguments)]
    async fn post_json(
        &self,
        url: &str,
        api_key: &Secret,
        payload: &Value,
        stage: Stage,
        timeout: Duration,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Value, Failure> {
        let encoded = serde_json::to_vec(payload)
            .map_err(|_| Failure::protocol(stage, "could not encode request"))?;
        let req = apply_headers(self.http.post(url), api_key)
            .header(CONTENT_TYPE, "application/json")
            .body(encoded);
        let resp = send_bounded(req, stage, timeout, cancel, &self.limits).await?;
        parse_json_response(resp, stage, redactor)
    }
}

fn build_http(limits: &Limits) -> Result<reqwest::Client, String> {
    crate::upstream::http_client(limits).map_err(|e| e.to_string())
}

fn apply_headers(req: reqwest::RequestBuilder, api_key: &Secret) -> reqwest::RequestBuilder {
    let mut key_val = HeaderValue::from_str(api_key.expose())
        .unwrap_or_else(|_| HeaderValue::from_static("invalid"));
    key_val.set_sensitive(true);
    req.header(HeaderName::from_static("x-api-key"), key_val)
        .header(ACCEPT, "application/json")
}

struct BoundedResponse {
    status: u16,
    bytes: Vec<u8>,
}

async fn send_bounded(
    req: reqwest::RequestBuilder,
    stage: Stage,
    timeout: Duration,
    cancel: &CancellationToken,
    limits: &Limits,
) -> Result<BoundedResponse, Failure> {
    let max_bytes = limits.max_message_bytes;
    let work = async {
        let mut response = req.send().await.map_err(|e| network_failure(&e, stage))?;
        let status = response.status().as_u16();
        let mut buf = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|e| network_failure(&e, stage))?
        {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(Failure::new_pub(
                    FailureKind::TooLarge,
                    stage,
                    "Composio's answer was larger than the limit",
                ));
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(BoundedResponse { status, bytes: buf })
    };

    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(Failure::new_pub(
            FailureKind::Cancelled,
            stage,
            "the call was cancelled",
        )),
        done = tokio::time::timeout(timeout, work) => match done {
            Ok(inner) => inner,
            Err(_) => Err(Failure::new_pub(
                FailureKind::TimedOut,
                stage,
                COMPOSIO_UNREACHABLE_MSG,
            )),
        }
    }
}

fn parse_json_response(
    resp: BoundedResponse,
    stage: Stage,
    redactor: &Redactor,
) -> Result<Value, Failure> {
    if resp.status == 401 || resp.status == 403 {
        return Err(Failure::new_pub(
            FailureKind::Unauthorized,
            stage,
            "Composio refused the credential: the API key or connected account is wrong or has expired",
        ));
    }
    if resp.status == 429 || (500..600).contains(&resp.status) {
        return Err(Failure::new_pub(
            FailureKind::Unreachable,
            stage,
            COMPOSIO_UNREACHABLE_MSG,
        ));
    }
    if resp.status == 404 || resp.status == 410 {
        if let Ok(val) = serde_json::from_slice::<Value>(&resp.bytes)
            && let Some(msg) = val["error"]["message"]
                .as_str()
                .or_else(|| val["error"].as_str())
                .or_else(|| val["message"].as_str())
        {
            let shown = redactor.show(msg, Shape::Line, MAX_DETAIL);
            let mut text = shown.text;
            if shown.cut {
                text.push('…');
            }
            return Err(Failure::new_pub(
                FailureKind::NotFound,
                stage,
                format!("Composio answered HTTP {}: {text}", resp.status),
            ));
        }
        // An unreadable 404 or 410 (a proxy page, say) is not Composio saying the account is gone.
        return Err(Failure::new_pub(
            FailureKind::Unreachable,
            stage,
            COMPOSIO_UNREACHABLE_MSG,
        ));
    }
    if !(200..300).contains(&resp.status) {
        // Only quote short JSON error message if present, redacted through the one door.
        if let Ok(val) = serde_json::from_slice::<Value>(&resp.bytes)
            && let Some(msg) = val["error"]["message"]
                .as_str()
                .or_else(|| val["error"].as_str())
                .or_else(|| val["message"].as_str())
        {
            let shown = redactor.show(msg, Shape::Line, MAX_DETAIL);
            let mut text = shown.text;
            if shown.cut {
                text.push('…');
            }
            return Err(Failure::new_pub(
                FailureKind::Protocol,
                stage,
                format!("Composio answered HTTP {}: {text}", resp.status),
            ));
        }
        return Err(status_failure(resp.status, stage));
    }
    serde_json::from_slice(&resp.bytes)
        .map_err(|_| Failure::protocol(stage, COMPOSIO_UNREACHABLE_MSG))
}

fn status_failure(status: u16, stage: Stage) -> Failure {
    match status {
        401 | 403 => Failure::new_pub(
            FailureKind::Unauthorized,
            stage,
            "Composio refused the credential: the API key or connected account is wrong or has expired",
        ),
        429 | 500..=599 => {
            Failure::new_pub(FailureKind::Unreachable, stage, COMPOSIO_UNREACHABLE_MSG)
        }
        400..=499 => Failure::new_pub(
            FailureKind::Protocol,
            stage,
            format!("Composio answered HTTP {status}"),
        ),
        _ => Failure::new_pub(
            FailureKind::Unreachable,
            stage,
            format!("Composio answered HTTP {status}"),
        ),
    }
}

fn network_failure(error: &reqwest::Error, stage: Stage) -> Failure {
    // A connection that never opened sent nothing, so it is not a call (nor counted as one).
    let stage = if error.is_connect() {
        Stage::Connect
    } else {
        stage
    };
    let kind = if error.is_timeout() {
        FailureKind::TimedOut
    } else {
        FailureKind::Unreachable
    };
    Failure::new_pub(kind, stage, COMPOSIO_UNREACHABLE_MSG)
}

fn parse_toolkit(raw: &Value, redactor: &Redactor) -> Option<ComposioToolkitInfo> {
    let slug = raw["slug"].as_str()?.trim().to_ascii_lowercase();
    if slug.is_empty() {
        return None;
    }
    let name = raw["name"]
        .as_str()
        .map(|s| redactor.show(s, Shape::Line, 64).text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slug.clone());
    let raw_desc = raw["meta"]["description"]
        .as_str()
        .or_else(|| raw["description"].as_str())
        .unwrap_or("");
    let shown_desc = redactor.show(raw_desc, Shape::Line, MAX_TOOLKIT_DESC);
    let mut description = shown_desc.text;
    if shown_desc.cut {
        description.push('…');
    }

    let mut auth_schemes: Vec<String> = raw["auth_schemes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    if auth_schemes.is_empty()
        && let Some(details) = raw["auth_config_details"].as_array()
    {
        for d in details {
            if let Some(m) = d["mode"].as_str()
                && !auth_schemes.iter().any(|s| s.eq_ignore_ascii_case(m))
            {
                auth_schemes.push(m.to_owned());
            }
        }
    }
    let managed_auth_schemes: Vec<String> = raw["composio_managed_auth_schemes"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let available_versions: Vec<String> = raw["available_versions"]
        .as_array()
        .or_else(|| raw["meta"]["available_versions"].as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let latest_version = raw["version"]
        .as_str()
        .or_else(|| raw["meta"]["version"].as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| available_versions.last().cloned());

    Some(ComposioToolkitInfo {
        slug,
        name,
        description,
        auth_schemes,
        managed_auth_schemes,
        latest_version,
        available_versions,
    })
}

enum PageStep {
    Done,
    Next(String),
    TooManyPages,
}

fn advance_cursor(
    body: &Value,
    seen: &mut HashSet<String>,
    page: usize,
    max_pages: usize,
) -> PageStep {
    let Some(next) = next_cursor_from(body) else {
        return PageStep::Done;
    };
    if !seen.insert(next.clone()) {
        return PageStep::Done;
    }
    if page + 1 == max_pages {
        return PageStep::TooManyPages;
    }
    PageStep::Next(next)
}

fn next_cursor_from(body: &Value) -> Option<String> {
    let raw = if let Some(nc) = body.get("next_cursor") {
        nc.as_str()
    } else {
        body.get("cursor").and_then(|c| c.as_str())
    };
    raw.map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_owned)
}

fn parse_account(raw: &Value) -> Option<ComposioAccountInfo> {
    let id = raw["id"].as_str()?.trim().to_owned();
    if id.is_empty() {
        return None;
    }
    let status = raw["status"].as_str()?.trim().to_owned();
    if status.is_empty() {
        return None;
    }
    let user_id = raw["user_id"].as_str().unwrap_or("").to_owned();
    let toolkit_slug = raw["toolkit"]["slug"]
        .as_str()
        .or_else(|| raw["toolkit_slug"].as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let auth_config_id = raw["auth_config"]["id"].as_str().map(str::to_owned);
    let auth_scheme = raw["auth_config"]["auth_scheme"]
        .as_str()
        .map(str::to_owned);
    let label = [
        raw["display_name"].as_str(),
        raw["alias"].as_str(),
        raw["label"].as_str(),
        raw["account_label"].as_str(),
        raw["email"].as_str(),
        raw["data"]["email"].as_str(),
        raw["params"]["email"].as_str(),
        raw["connection"]["state"]["val"]["email"].as_str(),
        raw["state"]["val"]["email"].as_str(),
        raw["meta"]["email"].as_str(),
        raw["state"]["val"]["username"].as_str(),
        raw["connection"]["state"]["val"]["username"].as_str(),
        raw["state"]["val"]["name"].as_str(),
        raw["word_id"].as_str(),
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|s| !s.is_empty())
    .map(str::to_owned);
    Some(ComposioAccountInfo {
        id,
        user_id,
        toolkit_slug,
        status,
        auth_config_id,
        auth_scheme,
        label,
    })
}

fn valid_redirect_url(text: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(text) else {
        return false;
    };
    match url.scheme() {
        "https" => true,
        #[cfg(feature = "test-support")]
        "http" => url.host_str().is_some_and(|h| {
            h == "127.0.0.1" || h.eq_ignore_ascii_case("localhost") || h == "[::1]"
        }),
        _ => false,
    }
}

/// Converts a raw Composio tool JSON object into the shape [`crate::catalog::catalog_composio`]
/// expects (with `name`, `description`, `inputSchema`, and `readOnlyHint`).
pub(crate) fn normalize_composio_tool(raw: &Value) -> Value {
    let name = raw["slug"]
        .as_str()
        .or_else(|| raw["tool_slug"].as_str())
        .or_else(|| raw["name"].as_str())
        .unwrap_or("");
    let description = raw["description"].as_str().unwrap_or("");
    let input_schema = if raw["input_parameters"].is_object() {
        raw["input_parameters"].clone()
    } else if raw["inputSchema"].is_object() {
        raw["inputSchema"].clone()
    } else {
        json!({"type": "object", "properties": {}})
    };
    let read_only = raw["readOnlyHint"].as_bool().unwrap_or(false)
        || raw["annotations"]["readOnlyHint"]
            .as_bool()
            .unwrap_or(false)
        || raw["tags"].as_array().is_some_and(|tags| {
            tags.iter().any(|t| {
                t.as_str().is_some_and(|s| {
                    s.eq_ignore_ascii_case("readOnlyHint")
                        || s.eq_ignore_ascii_case("read-only")
                        || s.eq_ignore_ascii_case("readonly")
                })
            })
        });
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "readOnlyHint": read_only,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A connection that never opened sent nothing: it is not a call, so it is not counted.
    #[tokio::test]
    async fn a_refused_connection_is_a_connect_failure_not_a_call() {
        // Bind, note the port, and close it again: nothing listens there now.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let error = crate::upstream::http_client(&Limits::default())
            .unwrap()
            .post(format!("http://127.0.0.1:{port}/api/v3.1/tools/execute/X"))
            .send()
            .await
            .expect_err("nothing listens on that port");
        let failure = network_failure(&error, Stage::Call);
        assert_eq!(failure.stage, Stage::Connect);
        assert_eq!(failure.kind, FailureKind::Unreachable);
        assert_eq!(failure.detail, COMPOSIO_UNREACHABLE_MSG);
    }
}
