//! Composio triggers on the server (`plan/11` §6): turning trigger events on and off for this
//! computer, the `triggers.*` methods, and what happens to each event that reaches the computer
//! through zerohead Connect.
//!
//! The webhook signing secret is sealed in `instance.sqlite` and never leaves the server. An
//! event is acknowledged (and so removed from Connect's queue) only once it was handled for good:
//! recorded, or refused for a reason a later try would not change (a bad signature, an unknown
//! company). An event that could not be written stays queued and comes again.

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use zerohead_connectors as zc;
use zerohead_core::{
    Actor, ComposioAccountStatus, ComposioStatus, ConnectorKind, Event, RpcError,
    TRIGGER_DEFAULT_PER_DAY, TRIGGER_DEFAULT_PER_HOUR, TriggerResult, TriggerType,
    TriggersCreateParams, TriggersDeleteParams, TriggersEventsParams, TriggersEventsResult,
    TriggersListParams, TriggersListResult, TriggersSetParams, TriggersTypesParams,
    TriggersTypesResult, TriggersUpdateParams, now_ms,
};
use zerohead_engine::TriggerDelivery;
use zerohead_store::{ComposioConnectorPatch, NewTrigger, TriggerPatch};

use crate::AppState;
use crate::composio::{blocking, open_api_key, require_key};
use crate::rpc::{self, Failure, Outcome};

/// Sealing context of the webhook subscription's signing secret.
const SECRET_CONTEXT: [&str; 2] = ["instance", "composio_webhook_secret"];
const LOCAL_ONLY: &str = "Do this on the computer itself.";
const NOT_LINKED: &str = "Triggers need this computer linked to zerohead Connect, which receives \
     events while it sleeps. Link it in Settings → Remote access first.";
const TRIGGERS_OFF: &str = "Turn on triggers in Settings → Composio first.";

/// One event as it reached the computer.
pub(crate) struct HookInput {
    pub received_at_ms: i64,
    pub webhook_id: Option<String>,
    pub webhook_timestamp: Option<String>,
    pub webhook_signature: Option<String>,
    pub body: Vec<u8>,
}

/// What became of an event: acknowledge it (handled for good) or keep it queued.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HookDone {
    Ack,
    Retry,
}

pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    raw: Value,
    remote: bool,
    cancel: &CancellationToken,
) -> Outcome<Value> {
    match method {
        "composio.set_triggers" => {
            if remote {
                return Err(RpcError::conflict(LOCAL_ONLY).into());
            }
            let p: TriggersSetParams = rpc::params(raw)?;
            rpc::result(set_triggers(state, p.on, cancel).await?)
        }
        "triggers.list" => {
            let p: TriggersListParams = rpc::params(raw)?;
            let (engine, company) = (state.engine.clone(), p.company_id);
            let triggers =
                blocking(move || Ok(engine.list_triggers(&company, p.connector_id.as_ref())?))
                    .await?;
            rpc::result(TriggersListResult { triggers })
        }
        "triggers.types" => {
            let p: TriggersTypesParams = rpc::params(raw)?;
            rpc::result(list_types(state, p, cancel).await?)
        }
        "triggers.create" => {
            let p: TriggersCreateParams = rpc::params(raw)?;
            rpc::result(create(state, &Actor::User, p, cancel).await?)
        }
        "triggers.update" => {
            let p: TriggersUpdateParams = rpc::params(raw)?;
            rpc::result(update(state, &Actor::User, p, cancel).await?)
        }
        "triggers.delete" => {
            let p: TriggersDeleteParams = rpc::params(raw)?;
            rpc::result(delete(state, &Actor::User, p, cancel).await?)
        }
        "triggers.events" => {
            let p: TriggersEventsParams = rpc::params(raw)?;
            let store = state.store.clone();
            let events = blocking(move || {
                let db = store.company(&p.company_id)?;
                let limit = p.limit.unwrap_or(50).clamp(1, 200);
                Ok(db.list_trigger_events(p.trigger_id.as_ref(), limit)?)
            })
            .await?;
            rpc::result(TriggersEventsResult { events })
        }
        _ => Err(RpcError::invalid(format!("unknown method `{method}`")).into()),
    }
}

/// The install's Composio status with whether this computer can take trigger events.
pub(crate) fn with_link(state: &AppState, mut status: ComposioStatus) -> ComposioStatus {
    status.triggers.linked = is_linked(state);
    status
}

pub(crate) fn is_linked(state: &AppState) -> bool {
    test_hooks(state).is_some() || state.connect.is_linked()
}

async fn set_triggers(
    state: &AppState,
    on: bool,
    cancel: &CancellationToken,
) -> Outcome<ComposioStatus> {
    let store = state.store.clone();
    let config = blocking(move || Ok(store.get_composio_config()?)).await?;
    let status = if on {
        let api_key = require_key(state).await?;
        if config.triggers_on {
            return Ok(with_link(state, config.to_status()));
        }
        let hook_url = match test_hooks(state) {
            Some(url) => url,
            None => {
                if !state.connect.is_linked() {
                    return Err(RpcError::conflict(NOT_LINKED).into());
                }
                state.connect.create_hook().await.map_err(|error| {
                    tracing::warn!(%error, "Connect gave no hook address");
                    RpcError::conflict("zerohead Connect could not be reached. Try again later.")
                })?
            }
        };
        let client = state.connectors.gateway.composio_client();
        let subscription = match client
            .create_webhook_subscription(&api_key, &hook_url, cancel)
            .await
        {
            Ok(subscription) => subscription,
            Err(failure) => {
                if test_hooks(state).is_none() {
                    let _ = state.connect.delete_hook().await;
                }
                return Err(RpcError::conflict(set_triggers_words(&failure)).into());
            }
        };
        let state_clone = state.clone();
        let subscription_id = subscription.id.clone();
        let stored = blocking(move || {
            let key = state_clone.connectors.key()?;
            let sealed =
                zc::seal(&key, &SECRET_CONTEXT, &subscription.secret).map_err(|error| {
                    tracing::error!(%error, "could not seal the webhook secret");
                    RpcError::internal("could not store the webhook secret")
                })?;
            Ok(state_clone
                .store
                .set_composio_triggers_on(&subscription.id, &sealed)?)
        })
        .await;
        match stored {
            Ok(status) => status,
            Err(error) => {
                // Nothing is left half on: no subscription sends to a hook this computer
                // cannot check, and no hook address stays given out.
                if let Err(failure) = client
                    .delete_webhook_subscription(&api_key, &subscription_id, cancel)
                    .await
                {
                    tracing::warn!(detail = %failure.detail, "Composio kept its webhook subscription");
                }
                if test_hooks(state).is_none() {
                    let _ = state.connect.delete_hook().await;
                }
                return Err(error);
            }
        }
    } else {
        // Off at Composio first when it can be reached; off here and at Connect in any case, so
        // no event is handled from now on.
        if let (Some(subscription), Ok(api_key)) = (
            config.webhook_subscription_id.clone(),
            require_key(state).await,
        ) {
            let client = state.connectors.gateway.composio_client();
            if let Err(failure) = client
                .delete_webhook_subscription(&api_key, &subscription, cancel)
                .await
            {
                tracing::warn!(detail = %failure.detail, "Composio kept its webhook subscription");
            }
        }
        if test_hooks(state).is_none() && state.connect.is_linked() {
            let _ = state.connect.delete_hook().await;
        }
        let store = state.store.clone();
        blocking(move || Ok(store.set_composio_triggers_off()?)).await?
    };
    let status = with_link(state, status);
    state.composio.notify(status.clone());
    Ok(status)
}

async fn composio_connector(
    state: &AppState,
    company_id: &zerohead_core::CompanyId,
    connector_id: &zerohead_core::ConnectorId,
) -> Outcome<(zerohead_core::Connector, zerohead_core::ConnectorComposio)> {
    let store = state.store.clone();
    let (company_id, connector_id) = (company_id.clone(), connector_id.clone());
    let connector = blocking(move || {
        Ok(store
            .company(&company_id)?
            .get_stored_connector(&connector_id)?
            .connector)
    })
    .await?;
    if connector.kind != ConnectorKind::Composio {
        return Err(RpcError::invalid("only a Composio app has triggers").into());
    }
    let composio = connector
        .composio
        .clone()
        .ok_or_else(|| RpcError::invalid("only a Composio app has triggers"))?;
    Ok((connector, composio))
}

pub(crate) async fn list_types(
    state: &AppState,
    p: TriggersTypesParams,
    cancel: &CancellationToken,
) -> Outcome<TriggersTypesResult> {
    let (connector, composio) = composio_connector(state, &p.company_id, &p.connector_id).await?;
    if crate::composio_cli::is_cli_connector(&connector) {
        return Err(RpcError::conflict(
            "Triggers need a Composio project key account, not one signed in through Composio's CLI.",
        )
        .into());
    }
    let api_key = require_key(state).await?;
    let client = state.connectors.gateway.composio_client();
    let types = client
        .list_trigger_types(&api_key, &composio.toolkit, cancel)
        .await
        .map_err(|failure| RpcError::conflict(composio_words(&failure)))?;
    Ok(TriggersTypesResult {
        types: types
            .into_iter()
            .map(|t| TriggerType {
                slug: t.slug,
                name: t.name,
                description: t.description,
                config: t.config,
            })
            .collect(),
    })
}

pub(crate) async fn create(
    state: &AppState,
    actor: &Actor,
    p: TriggersCreateParams,
    cancel: &CancellationToken,
) -> Outcome<TriggerResult> {
    let store = state.store.clone();
    let config = blocking(move || Ok(store.get_composio_config()?)).await?;
    if !config.triggers_on {
        return Err(RpcError::conflict(TRIGGERS_OFF).into());
    }
    let (connector, composio) = composio_connector(state, &p.company_id, &p.connector_id).await?;
    if crate::composio_cli::is_cli_connector(&connector) {
        return Err(RpcError::conflict(
            "Triggers need a Composio project key account, not one signed in through Composio's CLI.",
        )
        .into());
    }
    let account = match (&composio.account_id, composio.account_status) {
        (Some(account), ComposioAccountStatus::Active) => account.clone(),
        _ => {
            return Err(RpcError::conflict(format!("Sign in to {} first.", connector.name)).into());
        }
    };
    if !p.config.is_object() && !p.config.is_null() {
        return Err(RpcError::invalid("the trigger's settings must be an object").into());
    }
    let settings = if p.config.is_null() {
        json!({})
    } else {
        p.config.clone()
    };
    let api_key = require_key(state).await?;
    let client = state.connectors.gateway.composio_client();
    // The type's name, as Composio gives it.
    let name = client
        .list_trigger_types(&api_key, &composio.toolkit, cancel)
        .await
        .map_err(|failure| RpcError::conflict(composio_words(&failure)))?
        .into_iter()
        .find(|t| t.slug == p.slug)
        .map(|t| t.name)
        .ok_or_else(|| {
            RpcError::invalid(format!("{} has no trigger `{}`", connector.name, p.slug))
        })?;
    let user_id = match composio
        .user_id
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        Some(uid) => uid.to_owned(),
        None if composio.imported => {
            return Err(RpcError::conflict(
                "imported Composio connector is missing its account user_id",
            )
            .into());
        }
        None => crate::composio::user_id_for_company(&p.company_id),
    };
    let composio_trigger_id = client
        .create_trigger_instance(
            &api_key,
            &p.slug,
            &account,
            Some(user_id.as_str()),
            &settings,
            cancel,
        )
        .await
        .map_err(|failure| RpcError::conflict(composio_words(&failure)))?;
    let new = NewTrigger {
        connector_id: p.connector_id.clone(),
        slug: p.slug.clone(),
        name,
        composio_trigger_id: composio_trigger_id.clone(),
        config: settings,
        rule: p.rule,
        agent_id: p.agent_id.clone(),
        template: p.template.clone().filter(|t| !t.trim().is_empty()),
        per_hour: p.per_hour.unwrap_or(TRIGGER_DEFAULT_PER_HOUR),
        per_day: p.per_day.unwrap_or(TRIGGER_DEFAULT_PER_DAY),
        resume: p.resume.unwrap_or_default(),
    };
    let (engine, company, actor) = (state.engine.clone(), p.company_id.clone(), actor.clone());
    match blocking(move || Ok(engine.create_trigger_by(&actor, &company, new)?)).await {
        Ok(trigger) => Ok(TriggerResult { trigger }),
        Err(error) => {
            // Nothing is left at Composio for a trigger zerohead refused.
            let _ = client
                .delete_trigger_instance(&api_key, &composio_trigger_id, cancel)
                .await;
            Err(error)
        }
    }
}

pub(crate) async fn update(
    state: &AppState,
    actor: &Actor,
    p: TriggersUpdateParams,
    cancel: &CancellationToken,
) -> Outcome<TriggerResult> {
    let (store, company, id) = (
        state.store.clone(),
        p.company_id.clone(),
        p.trigger_id.clone(),
    );
    let patch = TriggerPatch {
        paused: p.paused,
        rule: p.rule,
        agent_id: p.agent_id,
        template: p.template.map(|t| t.filter(|text| !text.trim().is_empty())),
        per_hour: p.per_hour,
        per_day: p.per_day,
        resume: p.resume,
        release: p.release == Some(true),
    };
    // The whole change is checked before anything changes at Composio.
    let (engine, checked) = (state.engine.clone(), patch.clone());
    let (before, composio_id) = blocking(move || {
        let now = now_ms();
        engine.check_trigger_patch(&company, &id, &checked, now)?;
        let db = store.company(&company)?;
        Ok((db.get_trigger(&id, now)?, db.trigger_composio_id(&id)?))
    })
    .await?;
    if let Some(paused) = p.paused
        && paused != before.paused
    {
        let api_key = require_key(state).await?;
        state
            .connectors
            .gateway
            .composio_client()
            .set_trigger_instance_enabled(&api_key, &composio_id, !paused, cancel)
            .await
            .map_err(|failure| RpcError::conflict(composio_words(&failure)))?;
    }
    let (engine, company, id, actor) = (
        state.engine.clone(),
        p.company_id,
        p.trigger_id,
        actor.clone(),
    );
    let trigger =
        blocking(move || Ok(engine.update_trigger_by(&actor, &company, &id, patch, now_ms())?))
            .await?;
    Ok(TriggerResult { trigger })
}

pub(crate) async fn delete(
    state: &AppState,
    actor: &Actor,
    p: TriggersDeleteParams,
    cancel: &CancellationToken,
) -> Outcome<zerohead_core::rpc::Empty> {
    let (store, company, id) = (
        state.store.clone(),
        p.company_id.clone(),
        p.trigger_id.clone(),
    );
    let composio_id =
        blocking(move || Ok(store.company(&company)?.trigger_composio_id(&id)?)).await?;
    // Removed at Composio first, so no trigger keeps sending events nobody handles.
    if let Some(api_key) = {
        let state = state.clone();
        blocking(move || open_api_key(&state.store, &state.connectors).map_err(Failure)).await?
    } {
        state
            .connectors
            .gateway
            .composio_client()
            .delete_trigger_instance(&api_key, &composio_id, cancel)
            .await
            .map_err(|failure| RpcError::conflict(composio_words(&failure)))?;
    }
    let (engine, company, id, actor) = (
        state.engine.clone(),
        p.company_id,
        p.trigger_id,
        actor.clone(),
    );
    blocking(move || Ok(engine.delete_trigger_by(&actor, &company, &id)?)).await?;
    Ok(zerohead_core::rpc::Empty {})
}

/// Error words for `composio.set_triggers`: never echoes upstream error bodies (which could
/// quote an already-existing webhook subscription's live URL).
fn set_triggers_words(failure: &zc::Failure) -> String {
    tracing::warn!(
        kind = ?failure.kind,
        stage = ?failure.stage,
        "Composio webhook subscription setup failed"
    );
    if failure.kind == zc::FailureKind::Unauthorized {
        "Composio refused the stored API key. Replace it in Settings.".to_owned()
    } else {
        "Composio could not be reached. Try again later.".to_owned()
    }
}

fn composio_words(failure: &zc::Failure) -> String {
    tracing::warn!(
        kind = ?failure.kind,
        stage = ?failure.stage,
        detail = %failure.detail,
        "Composio trigger request failed"
    );
    match failure.kind {
        zc::FailureKind::Unauthorized => {
            "Composio refused the stored API key. Replace it in Settings.".to_owned()
        }
        zc::FailureKind::Protocol | zc::FailureKind::NotFound => {
            let detail = failure.detail.trim();
            if detail.is_empty() {
                "Composio could not be reached. Try again later.".to_owned()
            } else {
                detail.to_owned()
            }
        }
        _ => "Composio could not be reached. Try again later.".to_owned(),
    }
}

/// Handles one event that reached this computer: checks it, then records it once and does what
/// its trigger allows. Never starts anything for an event that fails a check.
pub(crate) async fn handle_hook(state: &AppState, input: HookInput) -> HookDone {
    let state = state.clone();
    tokio::task::spawn_blocking(move || handle_hook_blocking(&state, &input))
        .await
        .unwrap_or(HookDone::Retry)
}

fn handle_hook_blocking(state: &AppState, input: &HookInput) -> HookDone {
    let config = match state.store.get_composio_config() {
        Ok(config) => config,
        Err(error) => {
            tracing::error!(%error, "could not read the Composio settings for an event");
            return HookDone::Retry;
        }
    };
    let Some(sealed) = config.webhook_secret_sealed.filter(|_| config.triggers_on) else {
        tracing::info!("an event arrived while triggers are off; dropped");
        return HookDone::Ack;
    };
    let secret = match state
        .connectors
        .key()
        .map_err(|error| error.message)
        .and_then(|key| {
            zc::open(&key, &SECRET_CONTEXT, &sealed).map_err(|_| "unreadable".to_owned())
        }) {
        Ok(secret) => secret,
        Err(error) => {
            tracing::error!(%error, "the webhook secret could not be opened");
            return HookDone::Retry;
        }
    };
    let (Some(id), Some(timestamp), Some(signature)) = (
        input.webhook_id.as_deref(),
        input.webhook_timestamp.as_deref(),
        input.webhook_signature.as_deref(),
    ) else {
        tracing::warn!("an event without its signature headers was dropped");
        return HookDone::Ack;
    };
    if !zc::verify_composio_webhook(&secret, id, timestamp, signature, &input.body) {
        tracing::warn!("an event whose signature does not verify was dropped");
        return HookDone::Ack;
    }
    let now = now_ms();
    if !zc::webhook_timestamp_fits(timestamp, input.received_at_ms, now) {
        tracing::warn!("an event signed too far from when it arrived was dropped");
        return HookDone::Ack;
    }
    let Some(event) = zc::parse_composio_event(&input.body) else {
        tracing::warn!("an event zerohead cannot read was dropped");
        return HookDone::Ack;
    };
    let (company_ids, mut should_retry) = match resolve_event_companies(state, &event) {
        Ok(resolved) => resolved,
        Err(error) => {
            tracing::error!(%error, "could not list companies for an event");
            return HookDone::Retry;
        }
    };
    if company_ids.is_empty() {
        if should_retry {
            return HookDone::Retry;
        }
        tracing::warn!(
            event_type = %event.event_type,
            trigger_id = ?event.trigger_id,
            user_id = ?event.user_id,
            connected_account_id = ?event.connected_account_id,
            "an event for no company here was dropped"
        );
        return HookDone::Ack;
    }
    let expired_account = (event.event_type == zc::COMPOSIO_ACCOUNT_EXPIRED_EVENT)
        .then(|| event.connected_account_id.clone())
        .flatten();
    let delivery = TriggerDelivery {
        webhook_id: id.to_owned(),
        event_type: event.event_type.clone(),
        received_at: input.received_at_ms,
        composio_trigger_id: if event.event_type == zc::COMPOSIO_TRIGGER_EVENT {
            Some(event.trigger_id.clone().unwrap_or_default())
        } else {
            None
        },
        data: event.data,
        payload: event.payload,
    };
    for company_id in company_ids {
        let db = match state.store.company(&company_id) {
            Ok(db) => db,
            Err(zerohead_store::StoreError::NotFound(_)) => continue,
            Err(error) => {
                tracing::error!(%error, company_id = %company_id, "could not open a company for an event");
                should_retry = true;
                continue;
            }
        };
        match state
            .engine
            .handle_trigger_event(&company_id, &delivery, now)
        {
            Ok(handled) => {
                // Only a `webhook-id` seen for the first time marks the account: a repeat changes
                // nothing, even after the owner signed in again.
                if handled.is_some()
                    && let Some(account) = &expired_account
                {
                    mark_expired(state, &company_id, &db, account);
                }
            }
            Err(error) => {
                tracing::error!(%error, company_id = %company_id, "an event could not be recorded; it stays queued");
                should_retry = true;
            }
        }
    }
    if should_retry {
        HookDone::Retry
    } else {
        HookDone::Ack
    }
}

/// Resolves which company (or companies) own an incoming Composio event, plus whether any
/// unrelated company DB failed to open/query (so healthy companies still receive the event while
/// the caller can request a retry for the unhealthy company).
///
/// Accounts connected directly by zerohead carry `user_id = "zh-<company_id>"`, while accounts
/// imported via `composio.import` (`plan/26`) keep their existing external `user_id`. Matching by
/// `triggers.composio_trigger_id` and `connectors.composio_account_id` ensures events for imported
/// accounts route reliably alongside `zh-` accounts.
fn resolve_event_companies(
    state: &AppState,
    event: &zc::ComposioEvent,
) -> Result<(Vec<zerohead_core::CompanyId>, bool), zerohead_store::StoreError> {
    fn push_unique(matched: &mut Vec<zerohead_core::CompanyId>, id: zerohead_core::CompanyId) {
        if !matched.contains(&id) {
            matched.push(id);
        }
    }

    let mut matched = Vec::new();
    let mut had_lookup_error = false;
    let zh_company = event
        .user_id
        .as_deref()
        .and_then(|user| user.strip_prefix("zh-"))
        .filter(|id| !id.is_empty())
        .map(|id| zerohead_core::CompanyId::from(id.to_owned()));

    let companies = state.store.list_companies()?;

    // 1. For trigger messages, first match the exact company owning `composio_trigger_id`.
    if event.event_type == zc::COMPOSIO_TRIGGER_EVENT
        && let Some(trigger_id) = event.trigger_id.as_deref()
    {
        for company in &companies {
            let db = match state.store.company(&company.id) {
                Ok(db) => db,
                Err(zerohead_store::StoreError::NotFound(_)) => continue,
                Err(error) => {
                    tracing::error!(%error, company_id = %company.id, "could not open company while matching trigger_id");
                    had_lookup_error = true;
                    continue;
                }
            };
            match db.trigger_by_composio_id(trigger_id) {
                Ok(Some(_)) => push_unique(&mut matched, company.id.clone()),
                Ok(None) => {}
                Err(error) => {
                    tracing::error!(%error, company_id = %company.id, "could not query triggers while matching trigger_id");
                    had_lookup_error = true;
                }
            }
        }
        if !matched.is_empty() {
            return Ok((matched, had_lookup_error));
        }
    }

    // 2. Match by `connected_account_id` across companies (handles imported accounts on expiry
    //    events, and unmatched trigger events on imported connectors).
    if let Some(account_id) = event.connected_account_id.as_deref() {
        for company in &companies {
            let db = match state.store.company(&company.id) {
                Ok(db) => db,
                Err(zerohead_store::StoreError::NotFound(_)) => continue,
                Err(error) => {
                    tracing::error!(%error, company_id = %company.id, "could not open company while matching connected_account_id");
                    had_lookup_error = true;
                    continue;
                }
            };
            match db.has_composio_account(account_id) {
                Ok(true) => push_unique(&mut matched, company.id.clone()),
                Ok(false) => {}
                Err(error) => {
                    tracing::error!(%error, company_id = %company.id, "could not query connectors while matching connected_account_id");
                    had_lookup_error = true;
                }
            }
        }
    }

    // 3. Fall back to `zh-<company_id>` when present and known (e.g. deleted trigger on a
    //    zerohead-created account).
    if let Some(cid) = zh_company
        && companies.iter().any(|c| c.id == cid)
    {
        push_unique(&mut matched, cid);
    }

    Ok((matched, had_lookup_error))
}

/// `composio.connected_account.expired`: the connector needs the owner to sign in again, when it
/// was signed in (the same rule as `composio.accounts {refresh}` and a failed call's check).
fn mark_expired(
    state: &AppState,
    company_id: &zerohead_core::CompanyId,
    db: &zerohead_store::CompanyDb,
    account: &str,
) {
    let Ok(connectors) = db.list_connectors() else {
        return;
    };
    let Some(connector) = connectors.into_iter().find(|c| {
        c.composio.as_ref().is_some_and(|comp| {
            comp.account_id.as_deref() == Some(account)
                && comp.account_status == ComposioAccountStatus::Active
        })
    }) else {
        return;
    };
    if let Ok(updated) = db.update_composio_connector(
        &connector.id,
        ComposioConnectorPatch {
            account_status: Some(ComposioAccountStatus::Expired),
            ..ComposioConnectorPatch::default()
        },
    ) {
        let _ = db.add_activity(
            &Actor::System,
            "composio.expired",
            "connector",
            updated.id.as_str(),
            json!({"slug": updated.slug}),
        );
        state
            .engine
            .publish(company_id, Event::ConnectorUpdated { connector: updated });
    }
}

/// Only in a build with `test-composio` and with `ZEROHEAD_TEST_COMPOSIO_HOOKS=1`: the address
/// at which this server takes events itself, standing in for Connect in the browser test.
fn test_hooks(state: &AppState) -> Option<String> {
    #[cfg(feature = "test-composio")]
    {
        if std::env::var("ZEROHEAD_TEST_COMPOSIO_HOOKS").as_deref() == Ok("1") {
            return Some(format!(
                "http://127.0.0.1:{}/api/test/composio_hook",
                state.port
            ));
        }
    }
    let _ = state;
    None
}

/// The browser test's stand-in for Connect (see [`test_hooks`]): takes one event, now.
#[cfg(feature = "test-composio")]
pub(crate) async fn test_hook_route(
    axum::extract::State(state): axum::extract::State<AppState>,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::http::StatusCode {
    if test_hooks(&state).is_none() {
        return axum::http::StatusCode::NOT_FOUND;
    }
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let input = HookInput {
        received_at_ms: now_ms(),
        webhook_id: header("webhook-id"),
        webhook_timestamp: header("webhook-timestamp"),
        webhook_signature: header("webhook-signature"),
        body: body.to_vec(),
    };
    match handle_hook(&state, input).await {
        HookDone::Ack => axum::http::StatusCode::OK,
        HookDone::Retry => axum::http::StatusCode::SERVICE_UNAVAILABLE,
    }
}
