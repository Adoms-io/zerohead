//! Composio: install-level project key management, toolkits, Connect Link sign-in with polling,
//! API-key sign-in, connected accounts, disconnect, and pinned toolkit versions (`plan/11`,
//! milestones 1–4).
//!
//! Secrets (the Composio project API key and any provider API key) are extracted from raw JSON
//! before typed deserialisation, sealed under `<data dir>/connector.key` (the project key) or
//! sent once to Composio (provider key), and never appear in an answer, event, log, error or
//! activity entry.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, broadcast};
use tokio_util::sync::CancellationToken;
use zerohead_connectors as zc;
use zerohead_core::{
    Actor, CompanyId, ComposioAccount, ComposioAccountStatus, ComposioAccountsParams,
    ComposioAccountsResult, ComposioConnectParams, ComposioConnectResult, ComposioDisconnectParams,
    ComposioImportParams, ComposioImportResult, ComposioSetKeyResult, ComposioStatus,
    ComposioTestKeyResult, ComposioToolkit, ComposioToolkitToolsParams, ComposioToolkitToolsResult,
    ComposioToolkitsParams, ComposioToolkitsResult, ComposioUpdateVersionParams, Connector,
    ConnectorApproval, ConnectorId, ConnectorKind, ConnectorResult, ConnectorSkippedTool,
    ConnectorToolInfo, Credential, Event, RpcError, enum_str, now_ms,
};
use zerohead_store::{ComposioConnectorPatch, NewComposioConnector, Store};

use crate::AppState;
use crate::connectors::ConnectorRuntime;
use crate::rpc::{self, Failure, Outcome};

/// Sealing context for the install-level Composio project API key in `instance.sqlite`.
const KEY_CONTEXT: [&str; 2] = ["instance", "composio_key"];
/// Default polling cadence after issuing a Connect Link.
const DEFAULT_POLL_INTERVAL: Duration = Duration::from_secs(2);
/// Maximum time zerohead polls Composio for one Connect Link sign-in (`plan/11` §4: 10 minutes).
const DEFAULT_POLL_MAX: Duration = Duration::from_secs(10 * 60);
/// Refusal message shown to a remote session trying to change install-level Composio key state.
const LOCAL_ONLY: &str = "Do this on the computer itself.";
/// How often background import/expiry sync checks Composio's project connected accounts.
const SYNC_EVERY: Duration = Duration::from_secs(60 * 60);

/// Install-level Composio runtime: broadcasts status changes and tracks active Connect Link polls.
pub(crate) struct ComposioRuntime {
    changes: broadcast::Sender<ComposioStatus>,
    polls: StdMutex<HashMap<(CompanyId, ConnectorId), (u64, CancellationToken)>>,
    import_lock: AsyncMutex<()>,
    next_poll_id: AtomicU64,
    poll_interval: Duration,
    poll_max: Duration,
    pub(crate) cli: crate::composio_cli::CliSession,
}

impl ComposioRuntime {
    pub(crate) fn new() -> Self {
        Self::with_poll(DEFAULT_POLL_INTERVAL, DEFAULT_POLL_MAX)
    }

    #[cfg(feature = "test-composio")]
    pub(crate) fn with_poll_interval(poll_interval: Duration) -> Self {
        Self::with_poll(poll_interval, DEFAULT_POLL_MAX)
    }

    #[cfg(feature = "test-composio")]
    pub(crate) fn with_poll_for_test(poll_interval: Duration, poll_max: Duration) -> Self {
        Self::with_poll(poll_interval, poll_max)
    }

    fn with_poll(poll_interval: Duration, poll_max: Duration) -> Self {
        let (changes, _) = broadcast::channel(32);
        Self {
            changes,
            polls: StdMutex::new(HashMap::new()),
            import_lock: AsyncMutex::new(()),
            next_poll_id: AtomicU64::new(1),
            poll_interval,
            poll_max,
            cli: crate::composio_cli::CliSession::default(),
        }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<ComposioStatus> {
        self.changes.subscribe()
    }

    pub(crate) fn notify(&self, status: ComposioStatus) {
        let _ = self.changes.send(status);
    }

    /// Cancels any active Connect Link poll for `(company_id, connector_id)`.
    pub(crate) fn cancel_poll(&self, company_id: &CompanyId, connector_id: &ConnectorId) {
        if let Some((_, token)) = self
            .polls
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&(company_id.clone(), connector_id.clone()))
        {
            token.cancel();
        }
    }

    /// Removes the poll entry only if it still belongs to `poll_id`.
    pub(crate) fn register_poll_public(
        &self,
        company_id: &CompanyId,
        connector_id: &ConnectorId,
    ) -> (u64, CancellationToken) {
        self.register_poll(company_id, connector_id, &CancellationToken::new())
    }

    pub(crate) fn clear_poll_public(
        &self,
        company_id: &CompanyId,
        connector_id: &ConnectorId,
        poll_id: u64,
    ) {
        self.clear_poll(company_id, connector_id, poll_id);
    }

    fn clear_poll(&self, company_id: &CompanyId, connector_id: &ConnectorId, poll_id: u64) {
        let mut guard = self.polls.lock().unwrap_or_else(|p| p.into_inner());
        let key = (company_id.clone(), connector_id.clone());
        if guard.get(&key).is_some_and(|(id, _)| *id == poll_id) {
            guard.remove(&key);
        }
    }

    fn register_poll(
        &self,
        company_id: &CompanyId,
        connector_id: &ConnectorId,
        parent: &CancellationToken,
    ) -> (u64, CancellationToken) {
        let poll_id = self.next_poll_id.fetch_add(1, Ordering::Relaxed);
        let mut guard = self.polls.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((_, prev)) = guard.remove(&(company_id.clone(), connector_id.clone())) {
            prev.cancel();
        }
        let child = parent.child_token();
        guard.insert(
            (company_id.clone(), connector_id.clone()),
            (poll_id, child.clone()),
        );
        (poll_id, child)
    }
}

/// The Composio `user_id` for one company (`plan/11` §4): no name, no email.
pub(crate) fn user_id_for_company(company_id: &CompanyId) -> String {
    format!("zh-{}", company_id.as_str())
}

/// Current UTC month as `YYYY-MM`, used as the key in `composio_usage`.
pub(crate) fn current_utc_month() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    utc_month_from_unix_secs(secs)
}

fn utc_month_from_unix_secs(secs: i64) -> String {
    // Civil date from Unix days (Howard Hinnant's algorithm, pure integer arithmetic).
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}")
}

/// Extracts `"api_key"` from raw JSON params before typed deserialisation so a parse error can
/// never quote the secret.
pub(crate) fn take_api_key(raw: &mut Value) -> Outcome<Option<Credential>> {
    let Some(map) = raw.as_object_mut() else {
        return Ok(None);
    };
    match map.remove("api_key") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(Credential::new(text))),
        Some(_) => Err(RpcError::invalid("the API key must be text").into()),
    }
}

/// Opens the install's sealed Composio project API key, if one is stored.
pub(crate) fn open_api_key(
    store: &Store,
    connectors: &ConnectorRuntime,
) -> Result<Option<zc::Secret>, RpcError> {
    let config = store.get_composio_config().map_err(|error| {
        tracing::error!(%error, "could not read Composio configuration");
        RpcError::internal("could not read Composio settings")
    })?;
    let Some(sealed) = config.api_key_sealed else {
        return Ok(None);
    };
    let key = connectors.key()?;
    let secret = zc::open(&key, &KEY_CONTEXT, &sealed).map_err(|_| {
        RpcError::internal(
            "the stored Composio API key could not be opened; replace it in Settings",
        )
    })?;
    Ok(Some(secret))
}

pub(crate) fn map_status(raw: &str) -> ComposioAccountStatus {
    map_account_status(raw)
}

fn map_account_status(raw: &str) -> ComposioAccountStatus {
    match raw.trim().to_ascii_uppercase().as_str() {
        "ACTIVE" => ComposioAccountStatus::Active,
        "INITIATED" | "INITIALIZING" | "PENDING" => ComposioAccountStatus::Pending,
        "EXPIRED" | "REVOKED" | "INACTIVE" => ComposioAccountStatus::Expired,
        "FAILED" => ComposioAccountStatus::Failed,
        _ => ComposioAccountStatus::Disconnected,
    }
}

/// Dispatches a `composio.*` method.
pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    mut raw: Value,
    remote: bool,
    cancel: &CancellationToken,
) -> Outcome<Value> {
    match method {
        "composio.status" => rpc::result(status(state).await?),
        "composio.set_key" => {
            if remote {
                return Err(RpcError::conflict(LOCAL_ONLY).into());
            }
            let api_key = take_api_key(&mut raw)?
                .ok_or_else(|| RpcError::invalid("paste your Composio API key"))?;
            rpc::result(set_key(state, api_key, cancel).await?)
        }
        "composio.remove_key" => {
            if remote {
                return Err(RpcError::conflict(LOCAL_ONLY).into());
            }
            rpc::result(remove_key(state).await?)
        }
        "composio.test_key" => {
            if remote {
                return Err(RpcError::conflict(LOCAL_ONLY).into());
            }
            rpc::result(test_key(state, cancel).await?)
        }
        "composio.toolkits" => {
            let p: ComposioToolkitsParams = rpc::params(raw)?;
            rpc::result(toolkits(state, p, cancel).await?)
        }
        "composio.connect" => {
            let provider_key = take_api_key(&mut raw)?;
            let p: ComposioConnectParams = rpc::params(raw)?;
            rpc::result(connect(state, p, provider_key, cancel).await?)
        }
        "composio.import" => {
            let p: ComposioImportParams = rpc::params(raw)?;
            rpc::result(import_rpc(state, p, cancel).await?)
        }
        "composio.accounts" => {
            let p: ComposioAccountsParams = rpc::params(raw)?;
            rpc::result(accounts(state, p, cancel).await?)
        }
        "composio.disconnect" => {
            let p: ComposioDisconnectParams = rpc::params(raw)?;
            rpc::result(disconnect(state, p, cancel).await?)
        }
        "composio.toolkit_tools" => {
            let p: ComposioToolkitToolsParams = rpc::params(raw)?;
            rpc::result(toolkit_tools(state, p, cancel).await?)
        }
        "composio.update_version" => {
            let p: ComposioUpdateVersionParams = rpc::params(raw)?;
            rpc::result(update_version(state, p, cancel).await?)
        }
        "composio.cli_status" => rpc::result(crate::composio_cli::status(state).await?),
        "composio.cli_login" => rpc::result(crate::composio_cli::login(state, remote).await?),
        "composio.cli_logout" => rpc::result(crate::composio_cli::logout(state, remote).await?),
        "composio.cli_install" => {
            if remote {
                return Err(RpcError::conflict("Do this on the computer itself.").into());
            }
            let p: zerohead_core::ComposioCliInstallParams = rpc::params(raw)?;
            rpc::result(crate::composio_cli::install(state, &p.confirm, remote).await?)
        }
        m if m == "composio.set_triggers" || m.starts_with("triggers.") => {
            crate::triggers::dispatch(state, method, raw, remote, cancel).await
        }
        _ => Err(RpcError::invalid(format!("unknown method `{method}`")).into()),
    }
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Outcome<T> + Send + 'static,
) -> Outcome<T> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        tracing::error!(%error, "a Composio task panicked");
        Failure(RpcError::internal("internal error"))
    })?
}

pub(crate) async fn status(state: &AppState) -> Outcome<ComposioStatus> {
    let store = state.store.clone();
    let status = blocking(move || Ok(store.get_composio_config()?.to_status())).await?;
    Ok(crate::triggers::with_link(state, status))
}

async fn set_key(
    state: &AppState,
    api_key: Credential,
    cancel: &CancellationToken,
) -> Outcome<ComposioSetKeyResult> {
    let raw = api_key.into_string();
    // Composio also issues Connect keys (`ck_`, for MCP clients) and user keys
    // (`uak_`); neither works with the project API. Say which key is needed
    // without sending this one anywhere or echoing it.
    let trimmed = raw.trim_start();
    let kind = if trimmed.starts_with("ck_") {
        Some("a Composio Connect key (ck_…), which is for MCP clients")
    } else if trimmed.starts_with("uak_") {
        Some("a Composio user key (uak_…)")
    } else {
        None
    };
    if let Some(kind) = kind {
        return Err(RpcError::invalid(format!(
            "That is {kind}, not a project key. zerohead needs the API key of a project on \
             the Composio platform, which starts with ak_: open your project on the Composio \
             platform, then its Settings, and copy it from API Keys."
        ))
        .into());
    }
    let secret = zc::Secret::new(raw);
    zc::validate_composio_key(&secret).map_err(|_| {
        RpcError::invalid(
            "the Composio API key must be 8 to 8192 printable characters with no spaces",
        )
    })?;

    // Verify with Composio before storing so a mistyped key is caught immediately.
    let client = state.connectors.gateway.composio_client();
    if let Err(failure) = client.verify_key(&secret, cancel).await {
        let message = if failure.kind == zc::FailureKind::Unauthorized {
            "Composio refused that API key. Check the key and try again.".to_owned()
        } else {
            format!(
                "Could not verify the API key with Composio: {}",
                failure.detail
            )
        };
        return Err(RpcError::invalid(message).into());
    }

    let state_clone = state.clone();
    let status = blocking(move || {
        let key = state_clone.connectors.key()?;
        let sealed = zc::seal(&key, &KEY_CONTEXT, &secret).map_err(|error| {
            tracing::error!(%error, "could not seal the Composio API key");
            RpcError::internal("could not store the Composio API key")
        })?;
        Ok(state_clone.store.set_composio_key(sealed, now_ms())?)
    })
    .await?;
    let status = crate::triggers::with_link(state, status);
    state.composio.notify(status.clone());
    Ok(ComposioSetKeyResult { status })
}

async fn remove_key(state: &AppState) -> Outcome<ComposioStatus> {
    // Triggers go with the key: off at Composio and at Connect while the key still works.
    let store = state.store.clone();
    if blocking(move || Ok(store.get_composio_config()?.triggers_on)).await? {
        let cancel = state.shutdown.child_token();
        let _ = crate::triggers::dispatch(
            state,
            "composio.set_triggers",
            json!({"on": false}),
            false,
            &cancel,
        )
        .await;
    }
    let store = state.store.clone();
    let status = blocking(move || Ok(store.clear_composio_key()?)).await?;
    let status = crate::triggers::with_link(state, status);
    state.composio.notify(status.clone());
    Ok(status)
}

async fn test_key(state: &AppState, cancel: &CancellationToken) -> Outcome<ComposioTestKeyResult> {
    let state_clone = state.clone();
    let secret = blocking(move || {
        open_api_key(&state_clone.store, &state_clone.connectors).map_err(Failure)
    })
    .await?;
    let Some(secret) = secret else {
        let st = status(state).await?;
        return Ok(ComposioTestKeyResult {
            ok: false,
            detail: Some("No Composio API key is set.".to_owned()),
            status: st,
        });
    };

    let client = state.connectors.gateway.composio_client();
    let (ok, detail, verified_at) = match client.verify_key(&secret, cancel).await {
        Ok(()) => (true, None, Some(now_ms())),
        Err(failure) => {
            let msg = if failure.kind == zc::FailureKind::Unauthorized {
                "Composio refused the stored API key. Replace it in Settings.".to_owned()
            } else {
                failure.detail
            };
            (false, Some(msg), None)
        }
    };

    let store = state.store.clone();
    let err_for_db = detail.clone();
    let st = blocking(move || Ok(store.set_composio_key_check(verified_at, err_for_db)?)).await?;
    let st = crate::triggers::with_link(state, st);
    state.composio.notify(st.clone());
    Ok(ComposioTestKeyResult {
        ok,
        detail,
        status: st,
    })
}

pub(crate) async fn require_key(state: &AppState) -> Outcome<zc::Secret> {
    let state_clone = state.clone();
    let secret = blocking(move || {
        open_api_key(&state_clone.store, &state_clone.connectors).map_err(Failure)
    })
    .await?;
    secret.ok_or_else(|| RpcError::invalid("Add your Composio API key in Settings first.").into())
}

async fn toolkits(
    state: &AppState,
    p: ComposioToolkitsParams,
    cancel: &CancellationToken,
) -> Outcome<ComposioToolkitsResult> {
    if crate::composio_cli::calls_use_cli(state).await? {
        return crate::composio_cli::toolkits(state, p, cancel).await;
    }
    let api_key = require_key(state).await?;
    let client = state.connectors.gateway.composio_client();
    let search = p.search.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let mut items = client
        .list_toolkits(&api_key, search, cancel)
        .await
        .map_err(|f| {
            RpcError::invalid(format!("Could not list Composio toolkits: {}", f.detail))
        })?;

    // When browsing without a search query, make sure all 6 featured toolkits appear first in order.
    if search.is_none() {
        for &slug in zc::FEATURED_TOOLKITS {
            if !items.iter().any(|t| t.slug == slug)
                && let Ok(tk) = client.get_toolkit(&api_key, slug, cancel).await
            {
                items.push(tk);
            }
        }
        items.sort_by_key(|t| {
            let pos = zc::FEATURED_TOOLKITS
                .iter()
                .position(|&f| f == t.slug)
                .unwrap_or(usize::MAX);
            (pos, t.name.to_ascii_lowercase())
        });
    }

    let toolkits = items
        .into_iter()
        .map(|t| ComposioToolkit {
            featured: zc::FEATURED_TOOLKITS.contains(&t.slug.as_str()),
            slug: t.slug,
            name: t.name,
            description: t.description,
            auth_schemes: t.auth_schemes,
            managed_auth_schemes: t.managed_auth_schemes,
            latest_version: t.latest_version,
        })
        .collect();
    Ok(ComposioToolkitsResult { toolkits })
}

async fn connect(
    state: &AppState,
    p: ComposioConnectParams,
    provider_key: Option<Credential>,
    cancel: &CancellationToken,
) -> Outcome<ComposioConnectResult> {
    let toolkit_slug = p.toolkit.trim().to_ascii_lowercase();
    if toolkit_slug.is_empty() {
        return Err(RpcError::invalid("choose a toolkit first").into());
    }
    if provider_key.is_none() && crate::composio_cli::calls_use_cli(state).await? {
        return crate::composio_cli::connect(state, p, cancel).await;
    }
    let api_key = require_key(state).await?;
    let client = state.connectors.gateway.composio_client();

    // Ensure the company exists and check if we are reconnecting an existing connector.
    let req_connector_id = p.connector_id.clone();
    let (existing, existing_slugs) = {
        let store = state.store.clone();
        let company_id = p.company_id.clone();
        let toolkit = toolkit_slug.clone();
        blocking(move || {
            let db = store.company(&company_id)?;
            let existing = if let Some(cid) = req_connector_id {
                let stored = db.get_stored_connector(&cid)?;
                if stored.connector.kind != ConnectorKind::Composio {
                    return Err(
                        RpcError::invalid("that connector is not a Composio toolkit").into(),
                    );
                }
                if !stored
                    .connector
                    .composio
                    .as_ref()
                    .is_some_and(|c| c.toolkit.eq_ignore_ascii_case(&toolkit))
                {
                    return Err(RpcError::invalid(
                        "that connector belongs to a different Composio toolkit",
                    )
                    .into());
                }
                Some(stored)
            } else {
                db.find_composio_connector_by_toolkit(&toolkit)?
            };
            let slugs: Vec<String> = db.list_connectors()?.into_iter().map(|c| c.slug).collect();
            Ok((existing, slugs))
        })
        .await?
    };

    let tk_info = client
        .get_toolkit(&api_key, &toolkit_slug, cancel)
        .await
        .map_err(|f| {
            RpcError::invalid(format!(
                "Could not read toolkit `{toolkit_slug}` from Composio: {}",
                f.detail
            ))
        })?;
    let user_id = match existing
        .as_ref()
        .and_then(|s| s.connector.composio.as_ref())
    {
        Some(comp) => match comp
            .user_id
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
        {
            Some(u) => u.to_owned(),
            None if comp.imported => {
                return Err(RpcError::invalid(
                    "imported Composio connector is missing its account user_id",
                )
                .into());
            }
            None => user_id_for_company(&p.company_id),
        },
        None => user_id_for_company(&p.company_id),
    };

    // Pin the version Composio actually reports; refuse cleanly if Composio reports none.
    let version = match existing
        .as_ref()
        .and_then(|s| s.connector.composio.as_ref())
    {
        Some(comp) => comp.version.clone(),
        None => tk_info
            .latest_version
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| {
                RpcError::invalid(format!(
                    "Composio did not report a version for {}. Try again later.",
                    tk_info.name
                ))
            })?,
    };

    // Determine whether this connect uses an API key or a hosted Connect Link.
    let uses_api_key = provider_key.is_some();
    if !uses_api_key
        && tk_info.managed_auth_schemes.is_empty()
        && tk_info
            .auth_schemes
            .iter()
            .any(|s| s.eq_ignore_ascii_case("API_KEY"))
        && !tk_info
            .auth_schemes
            .iter()
            .any(|s| s.eq_ignore_ascii_case("OAUTH2"))
    {
        return Err(RpcError::invalid(format!(
            "{} uses an API key; paste its API key to connect.",
            tk_info.name
        ))
        .into());
    }

    let auth_config_id = match existing
        .as_ref()
        .and_then(|s| s.composio_auth_config_id.clone())
    {
        Some(id) => id,
        None => if uses_api_key {
            client
                .ensure_api_key_auth_config(&api_key, &toolkit_slug, cancel)
                .await
        } else {
            client
                .ensure_managed_auth_config(&api_key, &toolkit_slug, cancel)
                .await
        }
        .map_err(|f| {
            RpcError::invalid(format!(
                "Could not prepare Composio sign-in for {}: {}",
                tk_info.name, f.detail
            ))
        })?,
    };

    let (redirect_url, connected_account_id, account_status) =
        if let Some(provider_cred) = provider_key {
            if provider_cred.expose().trim().is_empty() {
                return Err(RpcError::invalid("paste the app's API key").into());
            }
            let provider_secret = zc::Secret::new(provider_cred.into_string());
            let acct = client
                .connect_with_api_key(
                    &api_key,
                    &auth_config_id,
                    &user_id,
                    &provider_secret,
                    cancel,
                )
                .await
                .map_err(|f| {
                    RpcError::invalid(format!(
                        "Could not connect {} with that API key: {}",
                        tk_info.name, f.detail
                    ))
                })?;
            (None, acct.id, map_account_status(&acct.status))
        } else {
            let link = client
                .create_connect_link(&api_key, &auth_config_id, &user_id, cancel)
                .await
                .map_err(|f| {
                    RpcError::invalid(format!(
                        "Could not create a sign-in link for {}: {}",
                        tk_info.name, f.detail
                    ))
                })?;
            (
                Some(link.redirect_url),
                link.connected_account_id,
                ComposioAccountStatus::Pending,
            )
        };

    let display_name = p
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tk_info.name)
        .to_owned();

    let (connector, created) = {
        let store = state.store.clone();
        let company_id = p.company_id.clone();
        let toolkit = toolkit_slug.clone();
        let account_id = connected_account_id.clone();
        let ac_id = auth_config_id.clone();
        let req_slug = p.slug.clone();
        blocking(move || {
            let db = store.company(&company_id)?;
            if let Some(prev) = existing {
                let updated = db.update_composio_connector(
                    &prev.connector.id,
                    ComposioConnectorPatch {
                        account_id: Some(Some(account_id)),
                        account_status: Some(account_status),
                        auth_config_id: Some(Some(ac_id)),
                        retire_approvals: true,
                        ..ComposioConnectorPatch::default()
                    },
                )?;
                let _ = db.add_activity(
                    &Actor::User,
                    "composio.reconnected",
                    "connector",
                    updated.id.as_str(),
                    json!({"toolkit": toolkit, "status": enum_str(&account_status)}),
                );
                Ok((updated, false))
            } else {
                let slug = pick_unique_slug(req_slug.as_deref(), &toolkit, &existing_slugs)?;
                let created = db.create_composio_connector(NewComposioConnector {
                    id: ConnectorId::new(),
                    slug,
                    name: display_name,
                    toolkit: toolkit.clone(),
                    version,
                    account_id: Some(account_id),
                    account_status,
                    auth_config_id: Some(ac_id),
                    user_id: None,
                    imported: false,
                    approval: ConnectorApproval::Always,
                })?;
                let _ = db.add_activity(
                    &Actor::User,
                    "composio.connected",
                    "connector",
                    created.id.as_str(),
                    json!({"toolkit": toolkit, "status": enum_str(&account_status)}),
                );
                Ok((created, true))
            }
        })
        .await?
    };

    if created {
        state.engine.publish(
            &p.company_id,
            Event::ConnectorCreated {
                connector: connector.clone(),
            },
        );
    } else {
        state.engine.publish(
            &p.company_id,
            Event::ConnectorUpdated {
                connector: connector.clone(),
            },
        );
    }

    if account_status == ComposioAccountStatus::Pending {
        spawn_connect_poller(
            state.clone(),
            p.company_id.clone(),
            connector.id.clone(),
            connected_account_id.clone(),
        );
    }

    Ok(ComposioConnectResult {
        connector,
        redirect_url,
        connected_account_id: Some(connected_account_id),
        status: account_status,
    })
}

pub(crate) fn pick_unique_slug(
    requested: Option<&str>,
    toolkit: &str,
    existing_slugs: &[String],
) -> Outcome<String> {
    if let Some(slug) = requested.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(slug.to_owned());
    }
    let base = zc::suggest_composio_slug(toolkit);
    if !existing_slugs.iter().any(|s| s == &base) {
        return Ok(base);
    }
    for n in 2..=99 {
        let suffix = n.to_string();
        let prefix: String = base.chars().take(12 - suffix.len()).collect();
        let candidate = format!("{prefix}{suffix}");
        if !existing_slugs.iter().any(|s| s == &candidate) {
            return Ok(candidate);
        }
    }
    Err(RpcError::conflict("could not pick a free short name for this toolkit").into())
}

fn spawn_connect_poller(
    state: AppState,
    company_id: CompanyId,
    connector_id: ConnectorId,
    account_id: String,
) {
    let (poll_id, token) =
        state
            .composio
            .register_poll(&company_id, &connector_id, &state.shutdown);
    let interval = state.composio.poll_interval;
    let deadline = Instant::now() + state.composio.poll_max;
    tokio::spawn(async move {
        let client = state.connectors.gateway.composio_client();
        loop {
            tokio::select! {
                biased;
                () = token.cancelled() => {
                    state.composio.clear_poll(&company_id, &connector_id, poll_id);
                    return;
                }
                () = tokio::time::sleep(interval) => {}
            }
            let at_deadline = Instant::now() >= deadline;
            let api_key = {
                let s = state.clone();
                match tokio::task::spawn_blocking(move || open_api_key(&s.store, &s.connectors))
                    .await
                {
                    Ok(Ok(Some(k))) => k,
                    _ => {
                        finish_poll(
                            &state,
                            &company_id,
                            &connector_id,
                            &account_id,
                            ComposioAccountStatus::Failed,
                            poll_id,
                        )
                        .await;
                        return;
                    }
                }
            };
            match client
                .get_connected_account(&api_key, &account_id, &token)
                .await
            {
                Ok(info) => {
                    let mapped = map_account_status(&info.status);
                    if mapped == ComposioAccountStatus::Active {
                        finish_poll(
                            &state,
                            &company_id,
                            &connector_id,
                            &account_id,
                            ComposioAccountStatus::Active,
                            poll_id,
                        )
                        .await;
                        return;
                    }
                    // A sign-in that was never finished is never marked `expired` (Home's amber
                    // "sign in again" is strictly for a confirmed expiry of an active account).
                    if mapped != ComposioAccountStatus::Pending || at_deadline {
                        finish_poll(
                            &state,
                            &company_id,
                            &connector_id,
                            &account_id,
                            ComposioAccountStatus::Failed,
                            poll_id,
                        )
                        .await;
                        return;
                    }
                }
                Err(f) if f.kind == zc::FailureKind::Cancelled => {
                    state
                        .composio
                        .clear_poll(&company_id, &connector_id, poll_id);
                    return;
                }
                Err(_) => {
                    if at_deadline {
                        finish_poll(
                            &state,
                            &company_id,
                            &connector_id,
                            &account_id,
                            ComposioAccountStatus::Failed,
                            poll_id,
                        )
                        .await;
                        return;
                    }
                    // Transient network/rate-limit/5xx error while polling: try again next tick until deadline.
                }
            }
        }
    });
}

async fn finish_poll(
    state: &AppState,
    company_id: &CompanyId,
    connector_id: &ConnectorId,
    account_id: &str,
    next_status: ComposioAccountStatus,
    poll_id: u64,
) {
    let store = state.store.clone();
    let cid = company_id.clone();
    let kid = connector_id.clone();
    let aid = account_id.to_owned();
    let updated = tokio::task::spawn_blocking(move || -> Option<zerohead_core::Connector> {
        let db = store.company(&cid).ok()?;
        let stored = db.get_stored_connector(&kid).ok()?;
        let comp = stored.connector.composio.as_ref()?;
        // Only update if this connector is still waiting on this exact connected_account_id.
        if comp.account_id.as_deref() != Some(aid.as_str()) {
            return None;
        }
        let updated = db
            .update_composio_connector(
                &kid,
                ComposioConnectorPatch {
                    account_status: Some(next_status),
                    ..ComposioConnectorPatch::default()
                },
            )
            .ok()?;
        let _ = db.add_activity(
            &Actor::System,
            "composio.account_status",
            "connector",
            updated.id.as_str(),
            json!({"toolkit": comp.toolkit, "status": enum_str(&next_status)}),
        );
        Some(updated)
    })
    .await
    .ok()
    .flatten();

    if let Some(connector) = updated {
        state
            .engine
            .publish(company_id, Event::ConnectorUpdated { connector });
    }
    state.composio.clear_poll(company_id, connector_id, poll_id);
}

async fn accounts(
    state: &AppState,
    p: ComposioAccountsParams,
    cancel: &CancellationToken,
) -> Outcome<ComposioAccountsResult> {
    let month = current_utc_month();
    let (mut connectors, calls_this_month) = {
        let store = state.store.clone();
        let company_id = p.company_id.clone();
        let month_for_db = month.clone();
        blocking(move || {
            let db = store.company(&company_id)?;
            let list: Vec<_> = db
                .list_connectors()?
                .into_iter()
                .filter(|c| c.kind == ConnectorKind::Composio)
                .collect();
            let usage = db.get_composio_usage(&month_for_db)?;
            Ok((list, usage))
        })
        .await?
    };

    let mut latest_versions: HashMap<String, String> = HashMap::new();
    if p.refresh == Some(true) && crate::composio_cli::calls_use_cli(state).await? {
        let _ =
            crate::composio_cli::refresh_accounts(state, &p.company_id, &mut connectors, cancel)
                .await;
    }
    if p.refresh == Some(true)
        && !connectors.is_empty()
        && let Ok(api_key) = require_key(state).await
    {
        let client = state.connectors.gateway.composio_client();
        if let Ok(remote_accounts) = client.list_all_connected_accounts(&api_key, cancel).await {
            for conn in &mut connectors {
                if crate::composio_cli::is_cli_connector(conn) {
                    continue;
                }
                let Some(comp) = conn.composio.as_ref() else {
                    continue;
                };
                let Some(acct_id) = comp.account_id.as_deref() else {
                    continue;
                };
                if let Some(found) = remote_accounts.iter().find(|a| a.id == acct_id) {
                    let mut next_status = map_account_status(&found.status);
                    // Only an account that was signed in can expire. A sign-in that never
                    // finished stays "Sign-in not finished" (`failed`), never `expired`.
                    if next_status == ComposioAccountStatus::Expired
                        && matches!(
                            comp.account_status,
                            ComposioAccountStatus::Pending | ComposioAccountStatus::Failed
                        )
                    {
                        next_status = ComposioAccountStatus::Failed;
                    }
                    if next_status != comp.account_status {
                        let store = state.store.clone();
                        let cid = p.company_id.clone();
                        let kid = conn.id.clone();
                        if let Ok(updated) = blocking(move || {
                            let db = store.company(&cid)?;
                            Ok(db.update_composio_connector(
                                &kid,
                                ComposioConnectorPatch {
                                    account_status: Some(next_status),
                                    ..ComposioConnectorPatch::default()
                                },
                            )?)
                        })
                        .await
                        {
                            *conn = updated.clone();
                            state.engine.publish(
                                &p.company_id,
                                Event::ConnectorUpdated { connector: updated },
                            );
                        }
                    }
                }
            }
        }
        for conn in &connectors {
            if let Some(comp) = conn.composio.as_ref()
                && !latest_versions.contains_key(&comp.toolkit)
                && let Ok(info) = client.get_toolkit(&api_key, &comp.toolkit, cancel).await
                && let Some(ver) = info.latest_version
            {
                latest_versions.insert(comp.toolkit.clone(), ver);
            }
        }
    }

    let accounts = connectors
        .into_iter()
        .filter_map(|c| {
            let comp = c.composio?;
            let latest_version = latest_versions.get(&comp.toolkit).cloned();
            Some(ComposioAccount {
                connector_id: c.id,
                slug: c.slug,
                name: c.name,
                toolkit: comp.toolkit,
                connected_account_id: comp.account_id,
                status: comp.account_status,
                pinned_version: comp.version,
                latest_version,
                enabled: c.enabled,
            })
        })
        .collect();

    Ok(ComposioAccountsResult {
        accounts,
        month,
        calls_this_month,
    })
}

async fn disconnect(
    state: &AppState,
    p: ComposioDisconnectParams,
    cancel: &CancellationToken,
) -> Outcome<ConnectorResult> {
    state.composio.cancel_poll(&p.company_id, &p.connector_id);
    let stored = {
        let store = state.store.clone();
        let company_id = p.company_id.clone();
        let connector_id = p.connector_id.clone();
        blocking(move || {
            let db = store.company(&company_id)?;
            Ok(db.get_stored_connector(&connector_id)?)
        })
        .await?
    };
    if stored.connector.kind != ConnectorKind::Composio {
        return Err(RpcError::invalid("that connector is not a Composio toolkit").into());
    }
    let mut remote_error: Option<String> = None;
    if let Some(account_id) = stored
        .connector
        .composio
        .as_ref()
        .and_then(|c| c.account_id.as_deref())
    {
        match require_key(state).await {
            Ok(api_key) => {
                let client = state.connectors.gateway.composio_client();
                if let Err(err) = client
                    .delete_connected_account(&api_key, account_id, cancel)
                    .await
                {
                    tracing::warn!(
                        connector = %stored.connector.id,
                        kind = %enum_str(&err.kind),
                        detail = %err.detail,
                        "could not delete connected account at Composio during disconnect"
                    );
                    remote_error = Some(err.detail);
                }
            }
            Err(_) => {
                tracing::warn!(
                    connector = %stored.connector.id,
                    "no Composio API key set; could not delete connected account at Composio during disconnect"
                );
                remote_error = Some(
                    "No Composio API key is set, so the connected account was not removed at Composio."
                        .to_owned(),
                );
            }
        }
    }

    let connector = {
        let store = state.store.clone();
        let company_id = p.company_id.clone();
        let connector_id = p.connector_id.clone();
        let remote_error_for_db = remote_error.clone();
        blocking(move || {
            let db = store.company(&company_id)?;
            let updated = db.update_composio_connector(
                &connector_id,
                ComposioConnectorPatch {
                    account_id: Some(None),
                    account_status: Some(ComposioAccountStatus::Disconnected),
                    retire_approvals: true,
                    ..ComposioConnectorPatch::default()
                },
            )?;
            let mut details = json!({
                "slug": updated.slug,
                "remote_deleted": remote_error_for_db.is_none(),
            });
            if let Some(err) = remote_error_for_db {
                details["remote_error"] = Value::String(err);
            }
            let _ = db.add_activity(
                &Actor::User,
                "composio.disconnected",
                "connector",
                updated.id.as_str(),
                details,
            );
            Ok(updated)
        })
        .await?
    };

    state.engine.publish(
        &p.company_id,
        Event::ConnectorUpdated {
            connector: connector.clone(),
        },
    );
    Ok(ConnectorResult { connector })
}

async fn toolkit_tools(
    state: &AppState,
    p: ComposioToolkitToolsParams,
    cancel: &CancellationToken,
) -> Outcome<ComposioToolkitToolsResult> {
    let (built, toolkit, pinned_version) = {
        let state = state.clone();
        let company_id = p.company_id.clone();
        let connector_id = p.connector_id.clone();
        blocking(move || {
            let db = state.store.company(&company_id)?;
            let stored = db.get_stored_connector(&connector_id)?;
            if stored.connector.kind != ConnectorKind::Composio {
                return Err(RpcError::invalid("that connector is not a Composio toolkit").into());
            }
            let comp = stored
                .connector
                .composio
                .as_ref()
                .ok_or_else(|| RpcError::internal("missing Composio details"))?;
            let toolkit = comp.toolkit.clone();
            let pinned_version = comp.version.clone();
            let built = state
                .connectors
                .open(&state.store, &company_id, &stored)
                .map_err(RpcError::invalid)?;
            Ok((built, toolkit, pinned_version))
        })
        .await?
    };

    let config = built.config().clone();
    let catalog = state
        .connectors
        .gateway
        .inspect_search(&built, p.search.as_deref(), cancel)
        .await
        .map_err(|f| {
            RpcError::invalid(format!("Could not list tools from Composio: {}", f.detail))
        })?;

    let latest_version = if let Ok(api_key) = require_key(state).await {
        state
            .connectors
            .gateway
            .composio_client()
            .get_toolkit(&api_key, &toolkit, cancel)
            .await
            .ok()
            .and_then(|t| t.latest_version)
    } else {
        None
    };

    let mut tools: Vec<ConnectorToolInfo> = catalog
        .tools
        .into_iter()
        .map(|tool| ConnectorToolInfo {
            exposed_name: format!("{}{}_{}", zc::TOOL_PREFIX, config.slug, tool.name),
            needs_approval: config.approval.needs_approval(&tool.name),
            name: tool.name,
            description: tool.description,
            read_only: tool.read_only,
        })
        .collect();
    // Suggest read-only tools first (`plan/11` §5), keeping deterministic order within each group.
    tools.sort_by(|a, b| {
        b.read_only
            .cmp(&a.read_only)
            .then_with(|| a.name.cmp(&b.name))
    });

    Ok(ComposioToolkitToolsResult {
        tools,
        skipped: catalog
            .skipped
            .into_iter()
            .map(|s| ConnectorSkippedTool {
                name: s.name,
                reason: enum_str(&s.reason),
            })
            .collect(),
        skipped_total: i64::try_from(catalog.skipped_total).unwrap_or(i64::MAX),
        pinned_version,
        latest_version,
    })
}

async fn update_version(
    state: &AppState,
    p: ComposioUpdateVersionParams,
    cancel: &CancellationToken,
) -> Outcome<ConnectorResult> {
    let api_key = require_key(state).await?;
    let stored = {
        let store = state.store.clone();
        let company_id = p.company_id.clone();
        let connector_id = p.connector_id.clone();
        blocking(move || {
            let db = store.company(&company_id)?;
            Ok(db.get_stored_connector(&connector_id)?)
        })
        .await?
    };
    let Some(comp) = stored.connector.composio.as_ref() else {
        return Err(RpcError::invalid("that connector is not a Composio toolkit").into());
    };
    let client = state.connectors.gateway.composio_client();
    let tk_info = client
        .get_toolkit(&api_key, &comp.toolkit, cancel)
        .await
        .map_err(|f| {
            RpcError::invalid(format!(
                "Could not check versions for {}: {}",
                stored.connector.name, f.detail
            ))
        })?;

    let target_version = match p
        .version
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(v) => {
            if !tk_info.available_versions.is_empty()
                && !tk_info.available_versions.iter().any(|a| a == v)
            {
                return Err(RpcError::invalid(format!(
                    "version `{v}` is not offered by Composio for {}",
                    stored.connector.name
                ))
                .into());
            }
            v.to_owned()
        }
        None => tk_info.latest_version.ok_or_else(|| {
            RpcError::invalid("Composio did not report a newer version for this toolkit")
        })?,
    };

    let connector = {
        let store = state.store.clone();
        let company_id = p.company_id.clone();
        let connector_id = p.connector_id.clone();
        let version = target_version.clone();
        blocking(move || {
            let db = store.company(&company_id)?;
            let updated = db.update_composio_connector(
                &connector_id,
                ComposioConnectorPatch {
                    version: Some(version.clone()),
                    retire_approvals: true,
                    ..ComposioConnectorPatch::default()
                },
            )?;
            let _ = db.add_activity(
                &Actor::User,
                "composio.version_updated",
                "connector",
                updated.id.as_str(),
                json!({"slug": updated.slug, "version": version}),
            );
            Ok(updated)
        })
        .await?
    };

    state.engine.publish(
        &p.company_id,
        Event::ConnectorUpdated {
            connector: connector.clone(),
        },
    );
    Ok(ConnectorResult { connector })
}

/// Checks Composio after an `Unauthorized` tool call failure; only when Composio confirms the
/// connected account itself is expired, revoked or inactive (a readable status), or gone (a
/// 404/410 with Composio's own JSON error), marks the connector `expired` and emits
/// `Event::ConnectorUpdated` so Home shows it as needing the owner (`plan/11` §4).
pub(crate) async fn check_and_mark_expired(
    state: &AppState,
    company_id: &CompanyId,
    connector_id: &ConnectorId,
) {
    let state_clone = state.clone();
    let cid = company_id.clone();
    let kid = connector_id.clone();
    let loaded = tokio::task::spawn_blocking(move || {
        let api_key = open_api_key(&state_clone.store, &state_clone.connectors).ok()??;
        let db = state_clone.store.company(&cid).ok()?;
        let stored = db.get_stored_connector(&kid).ok()?;
        let comp = stored.connector.composio?;
        let account_id = comp.account_id?;
        Some((api_key, account_id, comp.account_status))
    })
    .await
    .ok()
    .flatten();

    let Some((api_key, account_id, current_status)) = loaded else {
        return;
    };
    if current_status == ComposioAccountStatus::Expired {
        return;
    }
    let client = state.connectors.gateway.composio_client();
    let cancel = state.shutdown.child_token();
    let should_mark_expired = match client
        .get_connected_account(&api_key, &account_id, &cancel)
        .await
    {
        Ok(info) => map_account_status(&info.status) == ComposioAccountStatus::Expired,
        // Explicit HTTP 404 or 410 from Composio for this connected account confirms it is gone.
        // 401/403 (project key issue), 429, 5xx, timeouts and unreadable answers are NOT confirmation
        // and must leave the account status as it was.
        Err(f) => f.kind == zc::FailureKind::NotFound,
    };
    if !should_mark_expired {
        return;
    }
    let store = state.store.clone();
    let cid = company_id.clone();
    let kid = connector_id.clone();
    if let Ok(Ok(updated)) = tokio::task::spawn_blocking(move || {
        let db = store.company(&cid)?;
        let updated = db.update_composio_connector(
            &kid,
            ComposioConnectorPatch {
                account_status: Some(ComposioAccountStatus::Expired),
                ..ComposioConnectorPatch::default()
            },
        )?;
        let _ = db.add_activity(
            &Actor::System,
            "composio.expired",
            "connector",
            updated.id.as_str(),
            json!({"slug": updated.slug}),
        );
        Ok::<_, zerohead_store::StoreError>(updated)
    })
    .await
    {
        state
            .engine
            .publish(company_id, Event::ConnectorUpdated { connector: updated });
    }
}

/// Runs once at server start and every hour while a Composio project key is set:
/// imports any active project accounts and marks vanished/revoked accounts `expired`.
/// Never starts, retries, or wakes an agent run.
pub(crate) async fn sync_accounts(state: AppState) {
    loop {
        if state.shutdown.is_cancelled() {
            return;
        }
        let cancel = state.shutdown.child_token();
        if let Err(err) = import_companies(&state, None, false, &cancel).await
            && !state.shutdown.is_cancelled()
        {
            tracing::warn!(error = %err.0.message, "periodic Composio account sync could not finish");
        }
        tokio::select! {
            () = state.shutdown.cancelled() => return,
            () = tokio::time::sleep(SYNC_EVERY) => {}
        }
    }
}

async fn import_rpc(
    state: &AppState,
    p: ComposioImportParams,
    cancel: &CancellationToken,
) -> Outcome<ComposioImportResult> {
    import_companies(state, p.company_id.as_ref(), true, cancel).await
}

fn account_suffix(label: Option<&str>, index: usize) -> String {
    if let Some(lbl) = label.map(str::trim).filter(|s| !s.is_empty()) {
        return lbl.to_owned();
    }
    index.to_string()
}

fn toolkit_version(tk: &zc::ComposioToolkitInfo) -> Option<String> {
    tk.latest_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .or_else(|| tk.available_versions.last().cloned())
}

async fn import_companies(
    state: &AppState,
    target_company_id: Option<&CompanyId>,
    require_key_err: bool,
    cancel: &CancellationToken,
) -> Outcome<ComposioImportResult> {
    let _guard = tokio::select! {
        g = state.composio.import_lock.lock() => g,
        () = cancel.cancelled() => {
            return Err(RpcError::invalid("cancelled").into());
        }
    };

    let store = state.store.clone();
    let connectors = state.connectors.clone();
    let api_key = match blocking(move || Ok(open_api_key(&store, &connectors)?)).await? {
        Some(k) => k,
        None => {
            if require_key_err {
                return Err(
                    RpcError::invalid("Save your Composio API key in Settings first.").into(),
                );
            }
            return Ok(ComposioImportResult {
                imported: Vec::new(),
                expired: Vec::new(),
                skipped: 0,
            });
        }
    };

    let store = state.store.clone();
    let all_companies: Vec<CompanyId> =
        blocking(move || Ok(store.list_companies()?.into_iter().map(|c| c.id).collect())).await?;

    let target_companies: Vec<CompanyId> = match target_company_id {
        Some(id) => {
            if !all_companies.iter().any(|c| c == id) {
                return Err(RpcError::not_found(format!("no company {id}")).into());
            }
            vec![id.clone()]
        }
        None => all_companies.clone(),
    };
    if target_companies.is_empty() {
        return Ok(ComposioImportResult {
            imported: Vec::new(),
            expired: Vec::new(),
            skipped: 0,
        });
    }

    let client = state.connectors.gateway.composio_client();
    let mut seen_ids = HashSet::new();
    let mut remote_accounts = Vec::new();
    for acct in client
        .list_all_connected_accounts(&api_key, cancel)
        .await
        .map_err(|f| {
            RpcError::invalid(format!(
                "Could not list connected accounts from Composio: {}",
                f.detail
            ))
        })?
    {
        if seen_ids.insert(acct.id.clone()) {
            remote_accounts.push(acct);
        }
    }
    let remote_by_id: HashMap<&str, &zc::ComposioAccountInfo> =
        remote_accounts.iter().map(|a| (a.id.as_str(), a)).collect();

    let mut toolkit_cache: HashMap<String, zc::ComposioToolkitInfo> = HashMap::new();
    let mut imported_all = Vec::new();
    let mut expired_all = Vec::new();
    let mut skipped_all: i64 = 0;

    for company_id in target_companies {
        let existing: Vec<Connector> = {
            let store = state.store.clone();
            let cid = company_id.clone();
            blocking(move || {
                let db = store.company(&cid)?;
                Ok(db
                    .list_connectors()?
                    .into_iter()
                    .filter(|c| c.kind == ConnectorKind::Composio)
                    .collect())
            })
            .await?
        };

        // 1. Update status for existing Composio connectors whose account changed or vanished.
        for conn in &existing {
            let Some(comp) = conn.composio.as_ref() else {
                continue;
            };
            if comp.user_id.as_deref() == Some(zc::CLI_USER_ID) {
                continue;
            }
            let Some(acct_id) = comp.account_id.as_deref() else {
                continue;
            };
            let next_status = match remote_by_id.get(acct_id) {
                Some(found) => {
                    let mut st = map_account_status(&found.status);
                    if st == ComposioAccountStatus::Expired
                        && matches!(
                            comp.account_status,
                            ComposioAccountStatus::Pending | ComposioAccountStatus::Failed
                        )
                    {
                        st = ComposioAccountStatus::Failed;
                    }
                    st
                }
                None => {
                    if comp.account_status == ComposioAccountStatus::Active {
                        ComposioAccountStatus::Expired
                    } else {
                        comp.account_status
                    }
                }
            };
            if next_status != comp.account_status {
                let store = state.store.clone();
                let cid = company_id.clone();
                let kid = conn.id.clone();
                let toolkit = comp.toolkit.clone();
                let updated = blocking(move || {
                    let db = store.company(&cid)?;
                    let updated = db.update_composio_connector(
                        &kid,
                        ComposioConnectorPatch {
                            account_status: Some(next_status),
                            ..ComposioConnectorPatch::default()
                        },
                    )?;
                    let _ = db.add_activity(
                        &Actor::System,
                        if next_status == ComposioAccountStatus::Expired {
                            "composio.expired"
                        } else {
                            "composio.account_status"
                        },
                        "connector",
                        updated.id.as_str(),
                        json!({"toolkit": toolkit, "status": enum_str(&next_status)}),
                    );
                    Ok(updated)
                })
                .await?;
                if next_status == ComposioAccountStatus::Expired {
                    expired_all.push(updated.id.clone());
                }
                state
                    .engine
                    .publish(&company_id, Event::ConnectorUpdated { connector: updated });
            }
        }

        // 2. Import active accounts not yet attached to any connector in this company.
        let known_account_ids: HashSet<String> = existing
            .iter()
            .filter_map(|c| c.composio.as_ref()?.account_id.clone())
            .collect();
        let own_user_prefix = "zh-";
        let candidates: Vec<&zc::ComposioAccountInfo> = remote_accounts
            .iter()
            .filter(|a| map_account_status(&a.status) == ComposioAccountStatus::Active)
            .filter(|a| !a.toolkit_slug.trim().is_empty())
            .filter(|a| !known_account_ids.contains(&a.id))
            .filter(|a| {
                // Leave another company's zerohead-created account to that company.
                !a.user_id
                    .strip_prefix(own_user_prefix)
                    .is_some_and(|other| {
                        other != company_id.as_str()
                            && all_companies.iter().any(|c| c.as_str() == other)
                    })
            })
            .collect();

        let mut to_import = Vec::with_capacity(candidates.len());
        for acct in candidates {
            if acct.user_id.trim().is_empty() {
                tracing::warn!(
                    account_id = %acct.id,
                    toolkit = %acct.toolkit_slug,
                    "skipping imported Composio account: missing user_id"
                );
                skipped_all += 1;
                continue;
            }
            to_import.push(acct);
        }

        if to_import.is_empty() {
            continue;
        }

        for acct in &to_import {
            if !toolkit_cache.contains_key(&acct.toolkit_slug) {
                match client
                    .get_toolkit(&api_key, &acct.toolkit_slug, cancel)
                    .await
                {
                    Ok(info) => {
                        toolkit_cache.insert(acct.toolkit_slug.clone(), info);
                    }
                    Err(f) => {
                        tracing::warn!(
                            toolkit = %acct.toolkit_slug,
                            error = %f.detail,
                            "skipping imported Composio account: could not read toolkit details"
                        );
                        continue;
                    }
                }
            }
        }

        struct PendingImport {
            toolkit_slug: String,
            toolkit_name: String,
            version: String,
            account_id: String,
            user_id: String,
            auth_config_id: Option<String>,
            label: Option<String>,
        }
        let mut ready = Vec::new();
        for acct in to_import {
            let Some(tk_info) = toolkit_cache.get(&acct.toolkit_slug) else {
                skipped_all += 1;
                continue;
            };
            let Some(version) = toolkit_version(tk_info) else {
                tracing::warn!(
                    toolkit = %acct.toolkit_slug,
                    "skipping imported Composio account: toolkit reported no version"
                );
                skipped_all += 1;
                continue;
            };
            let base_name = if tk_info.name.trim().is_empty() {
                acct.toolkit_slug.clone()
            } else {
                tk_info.name.clone()
            };
            ready.push(PendingImport {
                toolkit_slug: acct.toolkit_slug.clone(),
                toolkit_name: base_name,
                version,
                account_id: acct.id.clone(),
                user_id: acct.user_id.clone(),
                auth_config_id: acct.auth_config_id.clone(),
                label: acct.label.clone(),
            });
        }
        if ready.is_empty() {
            continue;
        }

        let (created_list, skipped_in_batch, batch_err): (Vec<Connector>, i64, Option<Failure>) = {
            let store = state.store.clone();
            let cid = company_id.clone();
            blocking(move || {
                let db = store.company(&cid)?;
                let current = db.list_connectors()?;
                let mut existing_slugs: Vec<String> =
                    current.iter().map(|c| c.slug.clone()).collect();
                let mut current_account_ids: HashSet<String> = current
                    .iter()
                    .filter_map(|c| c.composio.as_ref()?.account_id.clone())
                    .collect();
                let mut toolkit_counts: HashMap<String, usize> = HashMap::new();
                let mut existing_toolkit_counts: HashMap<String, usize> = HashMap::new();
                for conn in &current {
                    if let Some(comp) = conn.composio.as_ref() {
                        *toolkit_counts.entry(comp.toolkit.clone()).or_default() += 1;
                        *existing_toolkit_counts
                            .entry(comp.toolkit.clone())
                            .or_default() += 1;
                    }
                }
                let mut pending = Vec::with_capacity(ready.len());
                let mut skipped: i64 = 0;
                for item in ready {
                    if current_account_ids.contains(&item.account_id) {
                        skipped += 1;
                        continue;
                    }
                    *toolkit_counts.entry(item.toolkit_slug.clone()).or_default() += 1;
                    pending.push(item);
                }

                let mut created = Vec::with_capacity(pending.len());
                let mut batch_err: Option<Failure> = None;
                let mut toolkit_seen = existing_toolkit_counts;
                for item in pending {
                    if current_account_ids.contains(&item.account_id) {
                        skipped += 1;
                        continue;
                    }
                    let count = toolkit_counts.get(&item.toolkit_slug).copied().unwrap_or(1);
                    let next_index = {
                        let entry = toolkit_seen.entry(item.toolkit_slug.clone()).or_default();
                        *entry += 1;
                        *entry
                    };
                    let display_name = if count > 1 {
                        format!(
                            "{} ({})",
                            item.toolkit_name,
                            account_suffix(item.label.as_deref(), next_index)
                        )
                    } else {
                        item.toolkit_name.clone()
                    };
                    let mut slug = match pick_unique_slug(None, &item.toolkit_slug, &existing_slugs)
                    {
                        Ok(s) => s,
                        Err(err) => {
                            batch_err = Some(err);
                            break;
                        }
                    };
                    let mut inserted = None;
                    for attempt in 0..2 {
                        let new_conn = NewComposioConnector {
                            id: ConnectorId::new(),
                            slug: slug.clone(),
                            name: display_name.clone(),
                            toolkit: item.toolkit_slug.clone(),
                            version: item.version.clone(),
                            account_id: Some(item.account_id.clone()),
                            account_status: ComposioAccountStatus::Active,
                            auth_config_id: item.auth_config_id.clone(),
                            user_id: Some(item.user_id.clone()),
                            imported: true,
                            approval: ConnectorApproval::Always,
                        };
                        match db.create_composio_connector(new_conn) {
                            Ok(conn) => {
                                inserted = Some(conn);
                                break;
                            }
                            Err(zerohead_store::StoreError::Conflict(msg)) => {
                                if db.has_composio_account(&item.account_id)? {
                                    tracing::warn!(
                                        account_id = %item.account_id,
                                        toolkit = %item.toolkit_slug,
                                        "skipping imported Composio account: already connected"
                                    );
                                    skipped += 1;
                                    break;
                                }
                                if attempt == 0 {
                                    existing_slugs =
                                        db.list_connectors()?.into_iter().map(|c| c.slug).collect();
                                    slug = match pick_unique_slug(
                                        None,
                                        &item.toolkit_slug,
                                        &existing_slugs,
                                    ) {
                                        Ok(s) => s,
                                        Err(err) => {
                                            batch_err = Some(err);
                                            break;
                                        }
                                    };
                                    continue;
                                }
                                tracing::warn!(
                                    account_id = %item.account_id,
                                    toolkit = %item.toolkit_slug,
                                    error = %msg,
                                    "skipping imported Composio account after conflict"
                                );
                                skipped += 1;
                                break;
                            }
                            Err(err) => {
                                batch_err = Some(err.into());
                                break;
                            }
                        }
                    }
                    if let Some(conn) = inserted {
                        existing_slugs.push(slug);
                        current_account_ids.insert(item.account_id.clone());
                        let _ = db.add_activity(
                            &Actor::System,
                            "composio.imported",
                            "connector",
                            conn.id.as_str(),
                            json!({"toolkit": item.toolkit_slug, "account_id": item.account_id}),
                        );
                        created.push(conn);
                    } else if batch_err.is_some() {
                        break;
                    }
                }
                Ok((created, skipped, batch_err))
            })
            .await?
        };

        for connector in created_list {
            state.engine.publish(
                &company_id,
                Event::ConnectorCreated {
                    connector: connector.clone(),
                },
            );
            imported_all.push(connector);
        }
        skipped_all += skipped_in_batch;
        if let Some(err) = batch_err {
            return Err(err);
        }
    }

    Ok(ComposioImportResult {
        imported: imported_all,
        expired: expired_all,
        skipped: skipped_all,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_month_formats_known_dates() {
        assert_eq!(utc_month_from_unix_secs(0), "1970-01");
        // 2026-12-07T00:00:00Z
        assert_eq!(utc_month_from_unix_secs(1_796_601_600), "2026-12");
    }
}
