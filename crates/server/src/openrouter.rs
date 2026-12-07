//! The install's OpenRouter key (`plan/15`): `openrouter.*` and the `openrouter.changed` event.
//!
//! The key is read apart from the other fields before anything parses them, checked with
//! OpenRouter, sealed under `<data dir>/connector.key` and never sent back: not in an answer, an
//! event, an error, a log or the activity log. Setting, testing and removing it is done on the
//! computer itself; a remote session sees only whether a key is set.

use std::sync::Arc;
use std::sync::Mutex as StdMutex;

use serde_json::Value;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use zerohead_connectors as zc;
use zerohead_core::{
    Actor, AgentStatus, OpenRouterSetKeyResult, OpenRouterStatus, OpenRouterTestKeyResult,
    OpenRouterWaiting, OpenRouterWaitingParams, OpenRouterWaitingResult, RpcError, now_ms,
};
use zerohead_engine::OpenRouterKeySource;
use zerohead_engine::openrouter::needs_install_key;
use zerohead_store::{Store, StoreError};

use crate::AppState;
use crate::composio::{blocking, take_api_key};
use crate::connectors::ConnectorRuntime;
use crate::rpc::{self, Failure, Outcome};

const LOCAL_ONLY: &str = "Do this on the computer itself.";
const REFUSED_NEW: &str = "OpenRouter refused that key. Check the key and try again.";
const REFUSED_SAVED: &str = "OpenRouter refused the saved key. Replace it in Settings.";
const UNREACHABLE: &str = "OpenRouter could not be reached. Try again later.";

/// The client and the channel of `openrouter.changed`.
pub(crate) struct OpenRouterRuntime {
    client: StdMutex<zc::OpenRouterClient>,
    changes: broadcast::Sender<OpenRouterStatus>,
}

impl OpenRouterRuntime {
    pub(crate) fn new() -> Result<Self, String> {
        Ok(Self {
            client: StdMutex::new(zc::OpenRouterClient::new(&zc::Limits::default())?),
            changes: broadcast::channel(16).0,
        })
    }

    /// Sends the key checks to a stand-in on loopback. Tests only.
    #[cfg(feature = "test-openrouter")]
    pub(crate) fn point_at(&self, base_url: String) -> Result<(), String> {
        let client = zc::OpenRouterClient::for_test(base_url, &zc::Limits::default())?;
        *self.client.lock().unwrap_or_else(|e| e.into_inner()) = client;
        Ok(())
    }

    fn client(&self) -> zc::OpenRouterClient {
        self.client
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<OpenRouterStatus> {
        self.changes.subscribe()
    }

    fn notify(&self, status: OpenRouterStatus) {
        let _ = self.changes.send(status);
    }
}

/// Dispatches an `openrouter.*` method.
pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    mut raw: Value,
    remote: bool,
    cancel: &CancellationToken,
) -> Outcome<Value> {
    match method {
        "openrouter.status" => rpc::result(status(state).await?),
        "openrouter.set_key" | "openrouter.remove_key" | "openrouter.test_key" if remote => {
            Err(RpcError::conflict(LOCAL_ONLY).into())
        }
        "openrouter.set_key" => {
            let key = take_api_key(&mut raw)?
                .ok_or_else(|| RpcError::invalid("paste your OpenRouter key"))?;
            rpc::result(set_key(state, key.into_string(), cancel).await?)
        }
        "openrouter.remove_key" => rpc::result(remove_key(state).await?),
        "openrouter.test_key" => rpc::result(test_key(state, cancel).await?),
        "openrouter.waiting" => {
            let p: OpenRouterWaitingParams = rpc::params(raw)?;
            let store = state.store.clone();
            rpc::result(blocking(move || waiting(&store, &p)).await?)
        }
        _ => Err(RpcError::invalid(format!("unknown method `{method}`")).into()),
    }
}

async fn status(state: &AppState) -> Outcome<OpenRouterStatus> {
    let store = state.store.clone();
    blocking(move || Ok(store.get_openrouter_config()?.to_status())).await
}

async fn set_key(
    state: &AppState,
    typed: String,
    cancel: &CancellationToken,
) -> Outcome<OpenRouterSetKeyResult> {
    let typed = zeroize::Zeroizing::new(typed);
    if let Some(problem) = zc::openrouter_key_problem(typed.trim()) {
        return Err(RpcError::invalid(problem).into());
    }
    let secret = zc::Secret::new(typed.trim());
    drop(typed);
    match state.openrouter.client().check_key(&secret, cancel).await {
        zc::KeyCheck::Accepted => {}
        zc::KeyCheck::Refused => return Err(RpcError::invalid(REFUSED_NEW).into()),
        zc::KeyCheck::Unreachable => return Err(RpcError::invalid(UNREACHABLE).into()),
    }
    let saving = state.clone();
    let status = blocking(move || {
        let vault = saving.connectors.key()?;
        let sealed = zc::seal_openrouter_key(&vault, &secret).map_err(|error| {
            tracing::error!(%error, "could not seal the OpenRouter key");
            RpcError::internal("could not store the OpenRouter key")
        })?;
        // A run that waited more than a week for the key is not what the owner means to start
        // by saving it, so those go before the key is stored and no pass can start one. Saving
        // wakes nothing: the scheduler starts the rest on its next pass. Replacing a key that
        // was already set drops nothing: nothing was waiting for it.
        if saving
            .store
            .get_openrouter_config()?
            .api_key_sealed
            .is_none()
            && let Err(error) = drop_stale_wakeups(&saving.store, now_ms())
        {
            tracing::error!(%error, "could not drop old wake-ups waiting for the OpenRouter key");
        }
        Ok(saving.store.set_openrouter_key(&sealed, now_ms())?)
    })
    .await?;
    state.openrouter.notify(status.clone());
    Ok(OpenRouterSetKeyResult { status })
}

async fn remove_key(state: &AppState) -> Outcome<OpenRouterStatus> {
    let store = state.store.clone();
    let status = blocking(move || Ok(store.clear_openrouter_key()?)).await?;
    state.openrouter.notify(status.clone());
    Ok(status)
}

async fn test_key(
    state: &AppState,
    cancel: &CancellationToken,
) -> Outcome<OpenRouterTestKeyResult> {
    let opening = state.clone();
    let secret = blocking(move || {
        let Some(sealed) = opening.store.get_openrouter_config()?.api_key_sealed else {
            return Ok(None);
        };
        let vault = opening.connectors.key()?;
        zc::open_openrouter_secret(&vault, &sealed)
            .map(Some)
            .map_err(|_| {
                Failure(RpcError::internal(
                    "the saved OpenRouter key could not be opened; replace it in Settings",
                ))
            })
    })
    .await?;
    let Some(secret) = secret else {
        return Ok(OpenRouterTestKeyResult {
            ok: false,
            status: status(state).await?,
        });
    };
    let (verified_at, error) = match state.openrouter.client().check_key(&secret, cancel).await {
        zc::KeyCheck::Accepted => (Some(now_ms()), None),
        zc::KeyCheck::Refused => (None, Some(REFUSED_SAVED)),
        zc::KeyCheck::Unreachable => (None, Some(UNREACHABLE)),
    };
    let store = state.store.clone();
    let status = blocking(move || Ok(store.set_openrouter_key_check(verified_at, error)?)).await?;
    state.openrouter.notify(status.clone());
    Ok(OpenRouterTestKeyResult {
        ok: error.is_none(),
        status,
    })
}

/// The engine's way to the key: opened from `instance.sqlite` with `connector.key` for each run
/// that needs it. A key that cannot be read is an error, and no such run starts.
pub(crate) fn key_source(
    store: Arc<Store>,
    connectors: Arc<ConnectorRuntime>,
) -> OpenRouterKeySource {
    Arc::new(move || {
        let config = store
            .get_openrouter_config()
            .map_err(|error| format!("could not read the OpenRouter settings: {error}"))?;
        let Some(sealed) = config.api_key_sealed else {
            return Ok(None);
        };
        let vault = connectors.key().map_err(|error| error.message)?;
        zc::open_openrouter_key(&vault, &sealed)
            .map(Some)
            .map_err(|_| "the saved OpenRouter key could not be opened".to_owned())
    })
}

/// The active agents of a company that wait for the install's key, with their pending wake-ups.
/// Empty while a key is set.
fn waiting(store: &Store, p: &OpenRouterWaitingParams) -> Outcome<OpenRouterWaitingResult> {
    if store.get_openrouter_config()?.api_key_sealed.is_some() {
        return Ok(OpenRouterWaitingResult { agents: Vec::new() });
    }
    let db = store.company(&p.company_id).map_err(|error| match error {
        StoreError::NotFound(what) => Failure(RpcError::not_found(what)),
        other => Failure::from(other),
    })?;
    let wakeups = db.pending_wakeups()?;
    let agents = db
        .list_agents()?
        .into_iter()
        .filter(|agent| {
            agent.status == AgentStatus::Active
                && needs_install_key(agent.adapter, &agent.adapter_config)
        })
        .map(|agent| OpenRouterWaiting {
            runs: wakeups.iter().filter(|w| w.agent_id == agent.id).count() as u32,
            agent_id: agent.id,
        })
        .collect();
    Ok(OpenRouterWaitingResult { agents })
}

/// Drops the pending wake-ups, in every company, of agents that need the install's key and were
/// made more than seven days before `now`, and says so in each company's activity log.
pub(crate) fn drop_stale_wakeups(store: &Store, now: i64) -> Result<usize, StoreError> {
    const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
    let mut dropped = 0;
    for company in store.list_companies()? {
        let db = store.company(&company.id)?;
        let agents = db.list_agents()?;
        for wakeup in db.pending_wakeups()? {
            if now - wakeup.created_at <= WEEK_MS {
                continue;
            }
            let Some(agent) = agents.iter().find(|agent| {
                agent.id == wakeup.agent_id
                    && needs_install_key(agent.adapter, &agent.adapter_config)
            }) else {
                continue;
            };
            db.drop_wakeup(&wakeup.id)?;
            db.add_activity(
                &Actor::System,
                "wakeup.dropped",
                "agent",
                agent.id.as_str(),
                serde_json::json!({
                    "reason": "It waited more than 7 days for an OpenRouter key.",
                    "task_id": wakeup.task_id,
                }),
            )?;
            dropped += 1;
        }
    }
    Ok(dropped)
}
