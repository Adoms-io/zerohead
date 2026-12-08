//! Pairing a device by code from the app (PROTOCOL.md §10), and linking this computer to Connect
//! from the app for an owner who has not yet.
//!
//! The owner signs in (or up) at the Connect service here, on this computer, so the password
//! goes from the app to this server and from this server to the service, and is read apart from
//! the other fields, never stored and never logged. The server links itself as `zerohead connect`
//! does and keeps only what that keeps. Nothing here starts a run or wakes an agent.
//!
//! The code lives in the answer to `connect.pair_start` and nowhere else: not in the status the
//! other connections and the CLI see, not in the database, not in the log. The server remembers
//! the code's ID and what became of it, which a watcher asks the service every two seconds until
//! the code is used, expires or is cancelled.

use std::time::Duration;

use serde_json::Value;
use zerohead_core::rpc::{
    ConnectAccountMode, ConnectDeviceParams, ConnectPairStartResult, ConnectStatusResult,
};
use zerohead_core::{PairingPhase, PairingState, RpcError, now_ms};
use zerohead_link::{
    AccountSession, ConnectConfig, LinkError, PairingOutcome, account_info, cancel_pairing_code,
    create_pairing_code, generate_computer_keys, pairing_status, register_computer,
    remove_paired_device, sign_in_with_password, sign_out, sign_up_with_password,
};
use zeroize::Zeroizing;

use super::{Connect, stored};
use crate::AppState;
use crate::rpc::Outcome;

/// How often the watcher asks the service about the code on show.
const WATCH_EVERY: Duration = Duration::from_secs(2);
/// How long past its expiry the watcher keeps asking, so a code used in its last seconds is seen.
const WATCH_GRACE: Duration = Duration::from_secs(30);
/// No call made for the owner waits on the service longer than this.
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// How long a new link may take to start running before `connect.account` answers anyway.
const LINK_UP_WITHIN: Duration = Duration::from_secs(5);

/// What the status keeps of the code on show.
pub(super) struct Pairing {
    id: String,
    pub(super) state: PairingState,
    watcher: tokio::task::AbortHandle,
}

impl Drop for Pairing {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

fn computer_name() -> String {
    let name = ["ZEROHEAD_COMPUTER_NAME", "COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|key| {
            std::env::var(key)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "zerohead computer".to_owned());
    name.trim().chars().take(100).collect()
}

/// What an owner is told about a refused call, in plain words.
fn refusal(error: &LinkError) -> RpcError {
    match error {
        LinkError::Refused(code) => match code.as_str() {
            "INVALID_EMAIL_OR_PASSWORD" => RpcError::invalid("The email or the password is wrong."),
            "USER_ALREADY_EXISTS" | "USER_ALREADY_EXISTS_USE_ANOTHER_EMAIL" => {
                RpcError::invalid("An account with this email already exists. Sign in instead.")
            }
            "PASSWORD_TOO_SHORT" => RpcError::invalid("Use a password of at least 8 characters."),
            "PASSWORD_TOO_LONG" => {
                RpcError::invalid("That password is too long (at most 128 characters).")
            }
            "INVALID_EMAIL" => RpcError::invalid("That does not look like an email address."),
            "rate_limited" => RpcError::conflict("Too many tries. Wait a minute and try again."),
            "too_many_paired_devices" => RpcError::conflict(
                "This computer already has the most devices it can pair. Remove one first.",
            ),
            _ => RpcError::invalid("The Connect service refused this."),
        },
        LinkError::PlanLimit => RpcError::conflict(
            "This account's plan allows no more computers. Unlink one in your Connect account first.",
        ),
        LinkError::Unlinked => {
            RpcError::conflict("The service no longer knows this computer. Link it again.")
        }
        LinkError::Request | LinkError::InvalidResponse => RpcError::internal(
            "Could not reach the Connect service. Check the connection and try again.",
        ),
        _ => RpcError::internal("The Connect service did not answer as expected."),
    }
}

/// Takes the password out of a request's params before they are read as a typed struct (the
/// error of a failed read quotes what it could not read). It must be text.
fn take_password(raw: &mut Value) -> Outcome<Zeroizing<String>> {
    let Some(map) = raw.as_object_mut() else {
        return Err(RpcError::invalid("the password is missing").into());
    };
    match map.remove("password") {
        Some(Value::String(text)) => Ok(Zeroizing::new(text)),
        _ => Err(RpcError::invalid("the password must be text").into()),
    }
}

#[derive(serde::Deserialize)]
struct AccountTarget {
    mode: ConnectAccountMode,
    email: String,
    #[serde(default)]
    name: Option<String>,
    /// "Email me news about zerohead" on a sign-up. An app that does not know it sends nothing.
    #[serde(default)]
    marketing_opt_in: Option<bool>,
}

/// `connect.account`: signs in or up at the service this computer offers, links itself, and
/// answers once the server has taken the link up (or after a few seconds, still linking).
pub(crate) async fn account(state: &AppState, mut raw: Value) -> Outcome<ConnectStatusResult> {
    let password = take_password(&mut raw)?;
    let target: AccountTarget = crate::rpc::params(raw)?;
    // One sign-in at a time: two at once would register two computers, and the second link
    // would replace the first and leave it at the service.
    let Ok(_one_at_a_time) = state.connect.linking.try_lock() else {
        return Err(
            RpcError::conflict("Another sign-in is running. Wait for it to finish.").into(),
        );
    };
    let email = target.email.trim().to_owned();
    if email.is_empty() || email.len() > 254 {
        return Err(RpcError::invalid("Enter your email address.").into());
    }
    let password_len = password.chars().count();
    if password_len == 0 {
        return Err(RpcError::invalid("Enter your password.").into());
    }
    if password_len > 128 {
        return Err(
            RpcError::invalid("That password is too long (at most 128 characters).").into(),
        );
    }
    let connect = &state.connect;
    let home = connect.home.clone();
    let existing = tokio::task::spawn_blocking(move || stored::load(&home))
        .await
        .map_err(|_| RpcError::internal("internal error"))?;
    match existing {
        Ok(Some(link)) => {
            return Err(RpcError::conflict(format!(
                "This computer is already linked to {}.",
                link.account.email
            ))
            .into());
        }
        Ok(None) => {}
        Err(error) => {
            return Err(RpcError::conflict(format!(
                "{error}. Run `zerohead disconnect` to clear it."
            ))
            .into());
        }
    }

    let url = stored::service_url(&connect.default_url).map_err(|error| {
        RpcError::invalid(format!("the Connect address is not usable: {error}"))
    })?;
    let cfg = ConnectConfig::new(url.clone())
        .map_err(|_| RpcError::invalid("the Connect address is not usable"))?;
    let signed = tokio::time::timeout(CALL_LIMIT, async {
        match target.mode {
            ConnectAccountMode::SignIn => sign_in_with_password(&cfg, &email, &password).await,
            ConnectAccountMode::SignUp => {
                let name = target
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| email.split('@').next().unwrap_or("Owner").to_owned());
                // Only a ticked box is said; the service asks the address to confirm it.
                let wants_email = target.marketing_opt_in == Some(true);
                sign_up_with_password(&cfg, &name, &email, &password, wants_email).await
            }
        }
    })
    .await
    .unwrap_or(Err(LinkError::Request));
    drop(password);
    let session = signed.map_err(|error| refusal(&error))?;
    let result = link_with(&cfg, &session, &url).await;
    // The session was for this call alone.
    let _ = tokio::time::timeout(CALL_LIMIT, sign_out(&cfg, &session)).await;
    drop(session);
    let stored_link = result?;

    let home = connect.home.clone();
    tokio::task::spawn_blocking(move || stored::save(&home, &stored_link))
        .await
        .map_err(|_| RpcError::internal("internal error"))?
        .map_err(|error| {
            tracing::error!(%error, "could not store the Connect link");
            RpcError::internal("could not store the link on this computer")
        })?;
    // The supervisor takes the file up within half a second; wait for it, so the answer says so.
    let started = tokio::time::Instant::now();
    while started.elapsed() < LINK_UP_WITHIN && connect.lock().active.is_none() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    status(state).await
}

async fn link_with(
    cfg: &ConnectConfig,
    session: &AccountSession,
    url: &url::Url,
) -> Outcome<stored::StoredLink> {
    let call = async {
        let account = account_info(cfg, session).await?;
        let keys = generate_computer_keys();
        let computer = register_computer(cfg, session, &computer_name(), &keys).await?;
        Ok::<_, LinkError>(stored::StoredLink {
            service_url: url.as_str().trim_end_matches('/').to_owned(),
            computer,
            keys,
            account,
            linked_at: now_ms(),
        })
    };
    tokio::time::timeout(CALL_LIMIT, call)
        .await
        .unwrap_or(Err(LinkError::Request))
        .map_err(|error| refusal(&error).into())
}

async fn status(state: &AppState) -> Outcome<ConnectStatusResult> {
    let state = state.clone();
    tokio::task::spawn_blocking(move || super::status(&state))
        .await
        .map_err(|_| RpcError::internal("internal error"))?
}

/// `connect.pair_start`: a new code on show. The previous one stops working.
pub(crate) async fn start(state: &AppState) -> Outcome<ConnectPairStartResult> {
    let connect = state.connect.clone();
    // A link taken up a moment ago may not be running yet.
    let started = tokio::time::Instant::now();
    let active = loop {
        if let Some(active) = connect.lock().active.clone() {
            break active;
        }
        if started.elapsed() >= LINK_UP_WITHIN {
            return Err(RpcError::invalid(
                "This computer is not linked to Connect yet. Sign in first.",
            )
            .into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let created = tokio::time::timeout(
        CALL_LIMIT,
        create_pairing_code(&active.cfg, &active.computer),
    )
    .await
    .unwrap_or(Err(LinkError::Request))
    .map_err(|error| match error {
        // A service from before pairing has no such route.
        LinkError::Rejected => RpcError::conflict("This Connect service cannot pair devices yet."),
        other => refusal(&other),
    })?;

    let id = created.id.clone();
    let expires_at = created.expires_at;
    let watcher =
        tokio::spawn(watch(state.clone(), active.clone(), id.clone(), expires_at)).abort_handle();
    let waiting = PairingState {
        phase: PairingPhase::Waiting,
        expires_at,
        device_name: None,
        connect_device_id: None,
    };
    // Replacing the entry stops the previous watcher (`Drop`).
    connect.lock().pairing = Some(Pairing {
        id: id.clone(),
        state: waiting,
        watcher,
    });
    connect.publish().await;

    let service_url = connect
        .lock()
        .service_url
        .clone()
        .unwrap_or_else(|| connect.default_url.clone());
    let code = created.code.clone();
    let status = {
        let state = state.clone();
        tokio::task::spawn_blocking(move || state.connect.status())
            .await
            .map_err(|_| RpcError::internal("internal error"))??
    };
    Ok(ConnectPairStartResult {
        // A fragment, not a query: the browser never sends it to the service, so the code is not in
        // any request or log there.
        link_url: format!("{service_url}/#code={code}"),
        code,
        expires_at,
        service_url,
        status,
    })
}

/// Asks the service what became of the code until it is used, expires or is cancelled.
async fn watch(
    state: AppState,
    active: std::sync::Arc<super::Active>,
    id: String,
    expires_at: i64,
) {
    let connect = state.connect.clone();
    loop {
        tokio::select! {
            () = tokio::time::sleep(WATCH_EVERY) => {}
            () = state.shutdown.cancelled() => return,
        }
        let asked = tokio::time::timeout(
            CALL_LIMIT,
            pairing_status(&active.cfg, &active.computer, &id),
        )
        .await;
        let gone = || PairingState {
            phase: PairingPhase::Expired,
            expires_at,
            device_name: None,
            connect_device_id: None,
        };
        let past = now_ms() > expires_at + WATCH_GRACE.as_millis() as i64;
        let next = match asked {
            Ok(Ok(progress)) => match progress.status {
                PairingOutcome::Pending => past.then(gone),
                PairingOutcome::Redeemed => Some(PairingState {
                    phase: PairingPhase::Paired,
                    expires_at,
                    device_name: progress.device.as_ref().map(|d| d.name.clone()),
                    connect_device_id: progress.device.map(|d| d.id),
                }),
                PairingOutcome::Expired => Some(gone()),
            },
            // The service does not know the code, or no longer the computer: nothing more to
            // learn.
            Ok(Err(LinkError::Rejected | LinkError::Unlinked)) => Some(gone()),
            // Could not ask this time: ask again, until the code is long past.
            Ok(Err(_)) | Err(_) => past.then(gone),
        };
        if let Some(next) = next {
            {
                let mut inner = connect.lock();
                match inner.pairing.as_mut() {
                    // Still the code on show.
                    Some(current) if current.id == id => current.state = next,
                    _ => return,
                }
            }
            connect.publish().await;
            return;
        }
    }
}

/// `connect.pair_cancel`: the code on show stops working and leaves the status.
pub(crate) async fn cancel(state: &AppState) -> Outcome<ConnectStatusResult> {
    let connect = state.connect.clone();
    let shown = connect.lock().pairing.take();
    if let Some(shown) = shown {
        let still_open = shown.state.phase == PairingPhase::Waiting;
        let active = connect.lock().active.clone();
        if still_open && let Some(active) = active {
            // Best effort: the code expires by itself in ten minutes.
            let _ = tokio::time::timeout(
                CALL_LIMIT,
                cancel_pairing_code(&active.cfg, &active.computer, &shown.id),
            )
            .await;
        }
        drop(shown);
        connect.publish().await;
    }
    status(state).await
}

/// `connect.remove_device`: refuses the device here (which wins at once and keeps it out), and
/// asks the service to delete it if it was paired with a code, so its credential stops working.
pub(crate) async fn remove_device(
    state: &AppState,
    p: ConnectDeviceParams,
) -> Outcome<ConnectStatusResult> {
    let id = super::connect_device_id(&p.connect_device_id)?;
    {
        let state = state.clone();
        let id = id.clone();
        tokio::task::spawn_blocking(move || super::refuse_blocking(&state, &id))
            .await
            .map_err(|_| RpcError::internal("internal error"))??;
    }
    let active = state.connect.lock().active.clone();
    let mut deleted = false;
    if let Some(active) = active {
        match tokio::time::timeout(
            CALL_LIMIT,
            remove_paired_device(&active.cfg, &active.computer, &id),
        )
        .await
        {
            Ok(Ok(true)) => deleted = true,
            // Not one of this computer's paired devices: it stays refused, which is the removal.
            Ok(Ok(false)) => {}
            _ => tracing::warn!(
                "a device was refused here but could not be removed at the Connect service"
            ),
        }
    }
    if deleted {
        // The service has deleted it, so its credential works nowhere: nothing is left to refuse.
        let state = state.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(error) = state.store.forget_connect_device(&id) {
                tracing::error!(%error, "could not forget a removed Connect device");
            }
            state.connect.refused().remove(&id);
            state.connect.publish_blocking();
        })
        .await
        .map_err(|_| RpcError::internal("internal error"))?;
    }
    status(state).await
}

impl Connect {
    /// What `connect.status` says the owner may link to.
    pub(super) fn offered_service(&self) -> String {
        self.default_url.clone()
    }
}

/// The async methods of the app's Connect screens. The caller has checked that the device that
/// asks still exists.
pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    raw: Value,
    remote: bool,
) -> Outcome<Value> {
    // A device that came through the relay may take access away but not hand it out: a code or a
    // link made from there would outlive the removal of that device.
    if remote && matches!(method, "connect.account" | "connect.pair_start") {
        return Err(RpcError::conflict("Do this on the computer itself.").into());
    }
    match method {
        "connect.account" => crate::rpc::result(account(state, raw).await?),
        "connect.pair_start" => crate::rpc::result(start(state).await?),
        "connect.pair_cancel" => crate::rpc::result(cancel(state).await?),
        "connect.remove_device" => {
            crate::rpc::result(remove_device(state, crate::rpc::params(raw)?).await?)
        }
        other => Err(RpcError::invalid(format!("unknown method `{other}`")).into()),
    }
}
