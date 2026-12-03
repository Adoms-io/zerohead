//! `remotes.*`: the computers this install remembers.
//!
//! Listing, renaming, and removing are local file IO. Adding redeems a pairing code at the
//! configured Connect service, then stores the device. The code is taken out of the raw params
//! before anything is parsed, and neither it nor the device credential is logged or returned.
//! A session that came through the relay is refused before any of that work.

use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio::sync::broadcast;
use zerohead_core::rpc::{
    Empty, RemoteResult, RemotesListResult, RemotesRemoveParams, RemotesRenameParams,
};
use zerohead_core::{RemoteBinding, RemoteComputer, RemoteId, RpcError, now_ms};
use zerohead_link::{
    ConnectConfig, DeviceChannel, DeviceError, DeviceKeys, DeviceLink, LinkError,
    delete_paired_device_self, generate_device_keys, redeem_pairing_code,
};
use zeroize::Zeroizing;

use super::remotes_store::{self, StoredRemote};
use super::stored;
use crate::AppState;
use crate::rpc::{self, Failure, Outcome};

const CALL_LIMIT: Duration = Duration::from_secs(20);
const TOO_MANY: &str =
    "That computer already has 8 paired devices. Remove one on that computer first.";
const BAD_CODE: &str = "That code is not valid or has expired.";
const RATE_LIMITED: &str = "Too many tries. Wait a minute and try again.";
const ALREADY: &str = "That computer is already in this list. Remove it first.";
const ON_THE_COMPUTER: &str = "Manage remembered computers on the computer itself.";
const NAME_LIMIT: &str = "The name must be between 1 and 100 characters.";
pub(crate) const NOT_IN_LIST: &str = "That computer is not in this list.";
const UNREACHABLE: &str =
    "Could not reach the Connect service. Check the connection and try again.";

#[derive(Deserialize)]
struct AddFields {
    #[serde(default)]
    name: Option<String>,
}

enum Commit {
    Stored {
        added: RemoteComputer,
        all: Vec<RemoteComputer>,
    },
    /// This computer was already remembered. The caller deletes the device just redeemed.
    Duplicate(StoredRemote),
    /// Redeemed, but the file could not be updated. The caller deletes the new device.
    Failed(StoredRemote),
}

/// `remotes.list`, `add_by_code`, `rename`, and `remove`.
pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    mut raw: Value,
    remote: bool,
) -> Outcome<Value> {
    if remote {
        return Err(RpcError::conflict(ON_THE_COMPUTER).into());
    }
    match method {
        "remotes.list" => rpc::result(listed(state).await?),
        "remotes.add_by_code" => rpc::result(add_by_code(state, &mut raw).await?),
        "remotes.rename" => rpc::result(rename(state, raw).await?),
        "remotes.remove" => rpc::result(remove(state, raw).await?),
        _ => Err(RpcError::invalid(format!("unknown method `{method}`")).into()),
    }
}

async fn listed(state: &AppState) -> Outcome<RemotesListResult> {
    let state = state.clone();
    joined(tokio::task::spawn_blocking(move || list(&state)).await)?
}

/// `remotes.list`.
pub(crate) fn list(state: &AppState) -> Outcome<RemotesListResult> {
    let stored = load(state)?;
    Ok(RemotesListResult {
        remotes: stored.iter().map(StoredRemote::projected).collect(),
        local_name: local_name(),
    })
}

pub(crate) fn load(state: &AppState) -> Outcome<Vec<StoredRemote>> {
    remotes_store::load(&state.connect.home).map_err(|error| {
        tracing::error!(%error, "could not read remembered computers");
        RpcError::internal("internal error").into()
    })
}

/// This computer's own name, for the switcher: `ZEROHEAD_COMPUTER_NAME`, then `COMPUTERNAME`,
/// then `HOSTNAME`, then "This computer". Trimmed, at most 100 characters.
pub(crate) fn local_name() -> String {
    let name = ["ZEROHEAD_COMPUTER_NAME", "COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|key| {
            std::env::var(key)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "This computer".to_owned());
    let trimmed: String = name.trim().chars().take(100).collect();
    if trimmed.is_empty() {
        "This computer".to_owned()
    } else {
        trimmed
    }
}

async fn add_by_code(state: &AppState, raw: &mut Value) -> Outcome<RemoteResult> {
    let code = take_code(raw)?;
    let fields: AddFields = rpc::params(raw.take())?;
    let chosen = match fields.name {
        Some(name) => Some(display_name(&name)?),
        None => None,
    };
    if code_is_blank(&code) {
        return Err(RpcError::conflict(BAD_CODE).into());
    }

    let _gate = state.connect.remotes_gate.lock().await;
    // A file that cannot be read fails here, before the code is redeemed.
    let home = state.connect.home.clone();
    joined(tokio::task::spawn_blocking(move || load_home(&home)).await)??;
    let cfg = service(state)?;
    let keys = generate_device_keys();
    let device_name = local_name();
    let linked = tokio::time::timeout(
        CALL_LIMIT,
        redeem_pairing_code(&cfg, &code, &device_name, &keys),
    )
    .await
    .unwrap_or(Err(LinkError::Request))
    .map_err(|error| add_refusal(&error))?;
    drop(code);

    let stored = StoredRemote {
        id: RemoteId::new(),
        name: chosen.unwrap_or_else(|| fallback_name(&linked.computer_name)),
        computer_id: linked.computer_id.clone(),
        computer_public_key: linked.computer_public_key.clone(),
        device_id: linked.device_id.clone(),
        private_key: keys.private_key_bytes().to_vec(),
        public_key: keys.public_key.clone(),
        credential: linked.credential.clone(),
        added_at: now_ms(),
        last_connected_at: None,
    };
    let home = state.connect.home.clone();
    let commit = joined(tokio::task::spawn_blocking(move || commit_add(home, stored)).await)??;
    match commit {
        Commit::Stored { added, all } => {
            state.connect.publish_remotes(all);
            Ok(RemoteResult { remote: added })
        }
        Commit::Duplicate(stored) => {
            forget_at_service(&cfg, &stored).await;
            Err(RpcError::conflict(ALREADY).into())
        }
        Commit::Failed(stored) => {
            forget_at_service(&cfg, &stored).await;
            Err(RpcError::internal("internal error").into())
        }
    }
}

fn commit_add(home: std::path::PathBuf, stored: StoredRemote) -> Outcome<Commit> {
    let mut remotes = match remotes_store::load(&home) {
        Ok(remotes) => remotes,
        Err(error) => {
            tracing::error!(%error, "could not read remembered computers");
            return Ok(Commit::Failed(stored));
        }
    };
    if remotes
        .iter()
        .any(|existing| existing.computer_id == stored.computer_id)
    {
        return Ok(Commit::Duplicate(stored));
    }
    remotes.push(stored);
    if let Err(error) = remotes_store::save(&home, &remotes) {
        tracing::error!(%error, "could not store a remembered computer");
        let stored = remotes.pop().expect("the computer was just pushed");
        return Ok(Commit::Failed(stored));
    }
    let added = remotes
        .last()
        .expect("the computer was just stored")
        .projected();
    let all = remotes.iter().map(StoredRemote::projected).collect();
    Ok(Commit::Stored { added, all })
}

async fn rename(state: &AppState, raw: Value) -> Outcome<RemoteResult> {
    let params: RemotesRenameParams = rpc::params(raw)?;
    let name = display_name(&params.name)?;
    let _gate = state.connect.remotes_gate.lock().await;
    let home = state.connect.home.clone();
    let id = params.remote_id.clone();
    let all = joined(tokio::task::spawn_blocking(move || rename_stored(&home, &id, name)).await)??;
    let remote = all
        .iter()
        .find(|remote| remote.id == params.remote_id)
        .expect("the renamed computer is in the list")
        .clone();
    state.connect.publish_remotes(all);
    Ok(RemoteResult { remote })
}

fn rename_stored(
    home: &std::path::Path,
    id: &RemoteId,
    name: String,
) -> Outcome<Vec<RemoteComputer>> {
    let mut remotes = load_home(home)?;
    let Some(remote) = remotes.iter_mut().find(|remote| remote.id == *id) else {
        return Err(RpcError::not_found(NOT_IN_LIST).into());
    };
    remote.name = name;
    let all = remotes.iter().map(StoredRemote::projected).collect();
    remotes_store::save(home, &remotes).map_err(|error| -> Failure {
        tracing::error!(%error, "could not store a remembered computer");
        RpcError::internal("internal error").into()
    })?;
    Ok(all)
}

async fn remove(state: &AppState, raw: Value) -> Outcome<Empty> {
    let params: RemotesRemoveParams = rpc::params(raw)?;
    let _gate = state.connect.remotes_gate.lock().await;
    let home = state.connect.home.clone();
    let id = params.remote_id.clone();
    let stored = joined(tokio::task::spawn_blocking(move || take_stored(&home, &id)).await)??;
    let Some(stored) = stored else {
        return Err(RpcError::not_found(NOT_IN_LIST).into());
    };
    // Proxied sockets close before the service call, so a slow delete cannot leave one open.
    state.connect.publish_removed(params.remote_id.clone());
    match service(state) {
        Ok(cfg) => forget_at_service(&cfg, &stored).await,
        Err(Failure(error)) => {
            tracing::warn!(%error, "could not remove the paired device at the Connect service");
        }
    }
    let home = state.connect.home.clone();
    let id = params.remote_id;
    let all = joined(tokio::task::spawn_blocking(move || forget_stored(&home, &id)).await)??;
    state.connect.publish_remotes(all);
    Ok(Empty {})
}

fn take_stored(home: &std::path::Path, id: &RemoteId) -> Outcome<Option<StoredRemote>> {
    let remotes = load_home(home)?;
    Ok(remotes.into_iter().find(|remote| remote.id == *id))
}

fn forget_stored(home: &std::path::Path, id: &RemoteId) -> Outcome<Vec<RemoteComputer>> {
    let mut remotes = load_home(home)?;
    let before = remotes.len();
    remotes.retain(|remote| remote.id != *id);
    if remotes.len() == before {
        // Removed by a racing caller that held the gate first. Nothing left to do.
        return Ok(remotes.iter().map(StoredRemote::projected).collect());
    }
    remotes_store::save(home, &remotes).map_err(|error| -> Failure {
        tracing::error!(%error, "could not store a remembered computer");
        RpcError::internal("internal error").into()
    })?;
    Ok(remotes.iter().map(StoredRemote::projected).collect())
}

fn load_home(home: &std::path::Path) -> Outcome<Vec<StoredRemote>> {
    remotes_store::load(home).map_err(|error| {
        tracing::error!(%error, "could not read remembered computers");
        RpcError::internal("internal error").into()
    })
}

async fn forget_at_service(cfg: &ConnectConfig, remote: &StoredRemote) {
    let link = device_link(remote);
    match tokio::time::timeout(CALL_LIMIT, delete_paired_device_self(cfg, &link)).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            tracing::warn!(%error, "could not remove the paired device at the Connect service");
        }
        Err(_) => {
            tracing::warn!("could not remove the paired device at the Connect service");
        }
    }
}

/// What opening a channel to a remembered computer did.
pub(crate) enum Opened {
    /// No row with this id.
    Missing,
    /// The file could not be read.
    Unreadable,
    /// The row was removed while the dial was in progress. Any channel is already closed.
    Removed,
    Failed(DeviceError),
    Ready {
        channel: DeviceChannel,
        binding: RemoteBinding,
        removed: broadcast::Receiver<RemoteId>,
    },
}

/// Dials `remote_id` without holding the remotes gate across the network.
///
/// The removal receiver is subscribed first, so a remove during the dial is not missed.
/// `last_connected_at` is updated only when the row is still there after the dial.
pub(crate) async fn open_channel(state: &AppState, remote_id: &RemoteId) -> Opened {
    let mut removed = state.connect.subscribe_removed();
    let home = state.connect.home.clone();
    let id = remote_id.clone();
    let stored = match tokio::task::spawn_blocking(move || find_stored(&home, &id)).await {
        Ok(Ok(Some(stored))) => stored,
        Ok(Ok(None)) => return Opened::Missing,
        _ => return Opened::Unreadable,
    };
    if removal_seen(&mut removed, remote_id) {
        return Opened::Removed;
    }
    let cfg = match service(state) {
        Ok(cfg) => cfg,
        Err(_) => return Opened::Failed(DeviceError::Link(LinkError::Request)),
    };
    let keys = match DeviceKeys::from_raw(stored.private_key.clone(), stored.public_key.clone()) {
        Ok(keys) => keys,
        Err(_) => return Opened::Failed(DeviceError::Link(LinkError::Protocol)),
    };
    let link = device_link(&stored);
    let binding = RemoteBinding {
        id: stored.id.clone(),
        name: stored.name.clone(),
        connect_device_id: stored.device_id.clone(),
    };
    drop(stored);
    let channel = match DeviceChannel::connect(&cfg, &link, &keys).await {
        Ok(channel) => channel,
        Err(error) => return Opened::Failed(error),
    };
    if removal_seen(&mut removed, remote_id) {
        channel.close().await;
        return Opened::Removed;
    }
    if !touch_connected(state, remote_id).await {
        channel.close().await;
        return Opened::Removed;
    }
    if removal_seen(&mut removed, remote_id) {
        channel.close().await;
        return Opened::Removed;
    }
    Opened::Ready {
        channel,
        binding,
        removed,
    }
}

fn find_stored(home: &std::path::Path, id: &RemoteId) -> Outcome<Option<StoredRemote>> {
    let remotes = load_home(home)?;
    Ok(remotes.into_iter().find(|remote| remote.id == *id))
}

fn removal_seen(removed: &mut broadcast::Receiver<RemoteId>, id: &RemoteId) -> bool {
    loop {
        match removed.try_recv() {
            Ok(found) if &found == id => return true,
            Ok(_) => continue,
            Err(broadcast::error::TryRecvError::Empty) => return false,
            Err(broadcast::error::TryRecvError::Lagged(_))
            | Err(broadcast::error::TryRecvError::Closed) => return true,
        }
    }
}

/// Sets `last_connected_at` when the row is still there. Returns `false` when the row is gone
/// (removed concurrently during the dial), so the caller closes the channel instead of opening a
/// proxy. A failed save is logged and still returns `true`.
async fn touch_connected(state: &AppState, id: &RemoteId) -> bool {
    let _gate = state.connect.remotes_gate.lock().await;
    let home = state.connect.home.clone();
    let id = id.clone();
    let updated = tokio::task::spawn_blocking(move || mark_connected(&home, &id)).await;
    match updated {
        Ok(Ok(Some(all))) => {
            state.connect.publish_remotes(all);
            true
        }
        Ok(Ok(None)) => false,
        Ok(Err(error)) => {
            tracing::error!(%error, "could not record the last connection");
            true
        }
        Err(error) => {
            tracing::error!(%error, "could not record the last connection");
            true
        }
    }
}

fn mark_connected(
    home: &std::path::Path,
    id: &RemoteId,
) -> Result<Option<Vec<RemoteComputer>>, String> {
    let mut remotes = remotes_store::load(home)?;
    let Some(remote) = remotes.iter_mut().find(|remote| remote.id == *id) else {
        return Ok(None);
    };
    remote.last_connected_at = Some(now_ms());
    let all = remotes.iter().map(StoredRemote::projected).collect();
    remotes_store::save(home, &remotes).map_err(|error| error.to_string())?;
    Ok(Some(all))
}

fn device_link(remote: &StoredRemote) -> DeviceLink {
    DeviceLink {
        device_id: remote.device_id.clone(),
        computer_id: remote.computer_id.clone(),
        computer_name: remote.name.clone(),
        computer_public_key: remote.computer_public_key.clone(),
        credential: remote.credential.clone(),
    }
}

fn service(state: &AppState) -> Outcome<ConnectConfig> {
    let url = stored::service_url(&state.connect.offered_service()).map_err(|error| {
        RpcError::invalid(format!("the Connect address is not usable: {error}"))
    })?;
    ConnectConfig::new(url)
        .map_err(|_| RpcError::invalid("the Connect address is not usable").into())
}

/// Takes `code` out before the other fields are parsed, so a parse error cannot quote it.
fn take_code(raw: &mut Value) -> Outcome<Zeroizing<String>> {
    let Some(map) = raw.as_object_mut() else {
        return Err(RpcError::invalid("the code is missing").into());
    };
    match map.remove("code") {
        Some(Value::String(text)) => Ok(Zeroizing::new(text)),
        Some(_) => Err(RpcError::invalid("the code must be text").into()),
        None => Err(RpcError::invalid("the code is missing").into()),
    }
}

fn code_is_blank(code: &str) -> bool {
    code.chars()
        .all(|character| character.is_whitespace() || character == '-')
}

fn display_name(raw: &str) -> Outcome<String> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count == 0 || count > 100 {
        return Err(RpcError::invalid(NAME_LIMIT).into());
    }
    Ok(trimmed.to_owned())
}

fn fallback_name(computer_name: &str) -> String {
    let trimmed: String = computer_name.trim().chars().take(100).collect();
    if trimmed.is_empty() {
        "Another computer".to_owned()
    } else {
        trimmed
    }
}

fn add_refusal(error: &LinkError) -> RpcError {
    match error {
        LinkError::Refused(code) if code == "too_many_paired_devices" => {
            RpcError::conflict(TOO_MANY)
        }
        LinkError::Refused(code) if code == "rate_limited" => RpcError::conflict(RATE_LIMITED),
        LinkError::Refused(_) => RpcError::conflict(BAD_CODE),
        LinkError::Request | LinkError::InvalidResponse => RpcError::internal(UNREACHABLE),
        _ => RpcError::internal("The Connect service did not answer as expected."),
    }
}

fn joined<T>(result: Result<T, tokio::task::JoinError>) -> Outcome<T> {
    result.map_err(|error| {
        tracing::error!(%error, "a remembered-computer handler panicked");
        RpcError::internal("internal error").into()
    })
}
