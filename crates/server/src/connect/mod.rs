//! zerohead Connect on the computer: keeps the relay connection of a linked install, serves each
//! verified device session with the same request handling as `/ws`, lets the owner refuse a
//! device locally, and carries notifications to Connect devices through the service.
//!
//! Connect is off until the owner links the install (`zerohead connect`). A server whose data
//! directory has no link file makes no outbound connection. The link file is the local truth: a
//! running server re-reads it every half second and starts, stops or swaps the link when the
//! linked computer changes, so `zerohead disconnect` cuts the computer off even when the service
//! cannot be reached. Nothing here starts a run or wakes an agent, and losing the relay never
//! touches the engine. The proxy forwards an owner's request to another computer and does not
//! wake an agent on this one.

pub mod stored;

pub(crate) mod pairing;
pub(crate) mod proxy;
pub(crate) mod remote;
pub(crate) mod remotes;
pub(crate) mod remotes_store;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, broadcast, mpsc};
use zerohead_core::rpc::{ConnectDeviceParams, ConnectStatusResult};
use zerohead_core::{
    ConnectAccount, ConnectDevice, ConnectStatus, DeviceId, PushSubscription, RelayState,
    RemoteComputer, RemoteId, RpcError, now_ms,
};
use zerohead_link::{
    ComputerLink, ConnectConfig, DevicePins, Link, LinkStatus, PushKeys, PushOutcome, Session,
    SessionCloser, Urgency,
};
use zerohead_store::{Store, StoredSubscription, UNNAMED_CONNECT_DEVICE};

use crate::AppState;
use crate::rpc::{Failure, Outcome};

/// How often a running server re-reads the link file, the link's state and the refusals.
const RECONCILE_EVERY: Duration = Duration::from_millis(500);
/// Status changes closer together than this make one `connect.changed` and one write.
const PUBLISH_DEBOUNCE: Duration = Duration::from_millis(200);
/// How long a refusal waits for its sessions' closes before it answers anyway. A socket task in
/// the middle of a write the network is not taking (up to the link's 30-second write limit) has
/// not read the close yet; the frame it is writing may still go out after the answer, nothing
/// after it does.
const CLOSE_WAIT: Duration = Duration::from_secs(1);
/// The setting naming the computer the Connect entries in the device list belong to.
const ENTRIES_SETTING: &str = "connect_entries_for";
/// How long the name lookup after a new device's first session may take.
const NAME_LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
/// Where a running server leaves its Connect status for `zerohead connect status`.
pub const STATUS_SETTING: &str = "connect_status";
const PUSH_TTL: u32 = 86_400;

/// The link that is running: the service and the credential, for pushes and name lookups.
struct Active {
    cfg: ConnectConfig,
    computer: ComputerLink,
}

struct Live {
    connect_device_id: String,
    closer: Option<SessionCloser>,
}

struct Inner {
    service_url: Option<String>,
    computer_id: Option<String>,
    account: Option<ConnectAccount>,
    relay: RelayState,
    detail: Option<String>,
    retry_at: Option<i64>,
    active: Option<Arc<Active>>,
    sessions: HashMap<u64, Live>,
    next_session: u64,
    /// The pairing code on show (never the code itself), and its watcher.
    pairing: Option<pairing::Pairing>,
}

/// The install's Connect state, shared by the supervisor, the sessions and the methods.
pub(crate) struct Connect {
    home: PathBuf,
    /// The service the app offers to link to (`Config::connect_url`).
    default_url: String,
    /// Held while the app links this computer (`connect.account`).
    linking: tokio::sync::Mutex<()>,
    store: Arc<Store>,
    events: broadcast::Sender<ConnectStatus>,
    /// Full snapshots of remembered computers. Sent only to local signed-in connections.
    remote_events: broadcast::Sender<Vec<RemoteComputer>>,
    /// A remembered computer was removed. Proxied sockets for that id close.
    removed: broadcast::Sender<RemoteId>,
    /// One add, rename, or remove at a time, so two of them cannot both redeem and both save.
    remotes_gate: tokio::sync::Mutex<()>,
    /// Refused Connect device IDs, read by the link as sockets open. The database is the truth;
    /// this copy is refreshed from it every [`RECONCILE_EVERY`].
    refused: Arc<Mutex<HashSet<String>>>,
    inner: Mutex<Inner>,
    /// Set by every status change; the publisher turns a burst of them into one event.
    dirty: Notify,
    /// How often the refusals were read from the database (for tests).
    pub(crate) refusal_reads: AtomicUsize,
}

impl Connect {
    pub(crate) fn new(home: PathBuf, store: Arc<Store>, default_url: String) -> Self {
        Self {
            home,
            default_url,
            linking: tokio::sync::Mutex::new(()),
            store,
            events: broadcast::channel(64).0,
            remote_events: broadcast::channel(64).0,
            removed: broadcast::channel(16).0,
            remotes_gate: tokio::sync::Mutex::new(()),
            refused: Arc::new(Mutex::new(HashSet::new())),
            inner: Mutex::new(Inner {
                service_url: None,
                computer_id: None,
                account: None,
                relay: RelayState::NotLinked,
                detail: None,
                retry_at: None,
                active: None,
                sessions: HashMap::new(),
                next_session: 1,
                pairing: None,
            }),
            dirty: Notify::new(),
            refusal_reads: AtomicUsize::new(0),
        }
    }

    /// Sends `count` copies of the current status at once, without yielding (for the test that
    /// a connection falling behind these events stays open). On a blocking thread.
    pub(crate) fn flood_status_for_tests(&self, count: usize) {
        if let Ok(status) = self.status() {
            for _ in 0..count {
                let _ = self.events.send(status.clone());
            }
        }
    }

    /// `connect.changed` events, for every signed-in connection.
    pub(crate) fn subscribe(&self) -> broadcast::Receiver<ConnectStatus> {
        self.events.subscribe()
    }

    /// `remotes.changed` snapshots. The socket sends one only to a local signed-in connection.
    pub(crate) fn subscribe_remotes(&self) -> broadcast::Receiver<Vec<RemoteComputer>> {
        self.remote_events.subscribe()
    }

    /// Replaces what every local signed-in connection is showing. A lagged receiver keeps going:
    /// the next snapshot is the whole list.
    pub(crate) fn publish_remotes(&self, remotes: Vec<RemoteComputer>) {
        let _ = self.remote_events.send(remotes);
    }

    /// Told when a remembered computer is removed, before the row is deleted.
    pub(crate) fn subscribe_removed(&self) -> broadcast::Receiver<RemoteId> {
        self.removed.subscribe()
    }

    pub(crate) fn publish_removed(&self, id: RemoteId) {
        let _ = self.removed.send(id);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn refused(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.refused
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The status as the app sees it. Reads the database: call it on a blocking thread.
    pub(crate) fn status(&self) -> zerohead_store::Result<ConnectStatus> {
        let computer_id = self.lock().computer_id.clone();
        let stored = self.store.list_connect_devices(computer_id.as_deref())?;
        let inner = self.lock();
        let mut open: HashMap<&str, u32> = HashMap::new();
        for live in inner.sessions.values() {
            *open.entry(live.connect_device_id.as_str()).or_default() += 1;
        }
        let devices = stored
            .into_iter()
            .map(|device| ConnectDevice {
                sessions: open
                    .get(device.connect_device_id.as_str())
                    .copied()
                    .unwrap_or(0),
                connect_device_id: device.connect_device_id,
                device_id: device.device_id,
                name: device.name,
                refused: device.refused,
                first_seen_at: device.first_seen_at,
                last_seen_at: device.last_seen_at,
            })
            .collect();
        Ok(ConnectStatus {
            linked: inner.computer_id.is_some(),
            service_url: inner.service_url.clone(),
            computer_id: inner.computer_id.clone(),
            account: inner.account.clone(),
            relay: inner.relay,
            detail: inner.detail.clone(),
            retry_at: inner.retry_at,
            devices,
            pairing: inner.pairing.as_ref().map(|p| p.state.clone()),
        })
    }

    /// Asks for a `connect.changed` (and a record for the CLI); a burst makes one.
    fn publish_blocking(&self) {
        self.dirty.notify_one();
    }

    /// Leaves the status for the CLI, and sends `connect.changed` when `announce` is set.
    fn record_blocking(&self, announce: bool) {
        match self.status() {
            Ok(status) => {
                if let Ok(json) = serde_json::to_string(&status)
                    && let Err(error) = self.store.set_setting(STATUS_SETTING, &json)
                {
                    tracing::warn!(%error, "could not record the Connect status");
                }
                if announce {
                    // An error only means nobody is listening.
                    let _ = self.events.send(status);
                }
            }
            Err(error) => tracing::error!(%error, "could not read the Connect status"),
        }
    }

    async fn publish(self: &Arc<Self>) {
        self.dirty.notify_one();
    }

    async fn record(self: &Arc<Self>, announce: bool) {
        let connect = self.clone();
        let _ = tokio::task::spawn_blocking(move || connect.record_blocking(announce)).await;
    }

    /// Closes every open session of a device with `code`, at once (`Session::close`). Each
    /// returned handle resolves once nothing more can be sent to that session.
    fn close_sessions_of(
        &self,
        connect_device_id: &str,
        code: u16,
        reason: &str,
    ) -> Vec<zerohead_link::CloseDone> {
        let mut inner = self.lock();
        let mut closed = Vec::new();
        for live in inner.sessions.values_mut() {
            if live.connect_device_id == connect_device_id
                && let Some(closer) = live.closer.take()
            {
                closed.push(closer.close(code, reason));
            }
        }
        closed
    }

    /// The link is running (the computer is linked to a service), whether or not its socket is
    /// up at this moment: hook deliveries wait in the service's queue meanwhile.
    pub(crate) fn is_linked(&self) -> bool {
        self.lock().active.is_some()
    }

    /// Asks the service for this computer's hook address (`connect/PROTOCOL.md` §12). It replaces
    /// any earlier one.
    pub(crate) async fn create_hook(&self) -> Result<String, String> {
        let active = self.lock().active.clone().ok_or("not linked")?;
        let hook = zerohead_link::create_hook(&active.cfg, &active.computer)
            .await
            .map_err(|error| error.to_string())?;
        Ok(hook.url().to_owned())
    }

    /// Removes this computer's hook address and every event still queued for it.
    pub(crate) async fn delete_hook(&self) -> Result<bool, String> {
        let active = self.lock().active.clone().ok_or("not linked")?;
        zerohead_link::delete_hook(&active.cfg, &active.computer)
            .await
            .map_err(|error| error.to_string())
    }

    /// Asks the service for a separate WhatsApp Cloud API hook address (`connect/PROTOCOL.md`
    /// §12.6) without overwriting Composio's trigger hook.
    pub(crate) async fn create_whatsapp_hook(&self, verify_token: &str) -> Result<String, String> {
        let active = self.lock().active.clone().ok_or("not linked")?;
        let hook =
            zerohead_link::create_whatsapp_hook(&active.cfg, &active.computer, verify_token)
                .await
                .map_err(|error| error.to_string())?;
        Ok(hook.url().to_owned())
    }

    /// Removes this computer's WhatsApp hook address without disturbing Composio's hook.
    pub(crate) async fn delete_whatsapp_hook(&self) -> Result<bool, String> {
        let active = self.lock().active.clone().ok_or("not linked")?;
        zerohead_link::delete_whatsapp_hook(&active.cfg, &active.computer)
            .await
            .map_err(|error| error.to_string())
    }

    fn set_relay(&self, relay: RelayState, detail: Option<String>, retry_at: Option<i64>) -> bool {
        let mut inner = self.lock();
        let changed = inner.relay != relay || inner.detail != detail || inner.retry_at != retry_at;
        inner.relay = relay;
        inner.detail = detail;
        inner.retry_at = retry_at;
        changed
    }
}

/// The link's view of this computer's devices: pins kept in the database (and a copy here),
/// and the refusals.
struct Pins {
    keys: Mutex<HashMap<String, Vec<u8>>>,
    refused: Arc<Mutex<HashSet<String>>>,
    /// New pins, written to the database by another task: the link calls `pin` on its socket
    /// task, which must not wait on the database.
    writes: mpsc::UnboundedSender<(String, Vec<u8>)>,
}

impl DevicePins for Pins {
    fn get(&self, device_id: &str) -> Option<Vec<u8>> {
        self.keys
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(device_id)
            .cloned()
    }

    fn pin(&self, device_id: &str, public_key: &[u8]) {
        self.keys
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(device_id.to_owned())
            .or_insert_with(|| public_key.to_vec());
        // Once per device. A failure to store it keeps the pin for this process only.
        let _ = self
            .writes
            .send((device_id.to_owned(), public_key.to_vec()));
    }

    fn is_refused(&self, device_id: &str) -> bool {
        self.refused
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(device_id)
    }
}

struct Running {
    link: Link,
    accept: tokio::task::JoinHandle<()>,
    hooks: tokio::task::JoinHandle<()>,
}

impl Running {
    /// Stops the link. Every session it carried ends with it.
    async fn stop(self) {
        self.accept.abort();
        self.hooks.abort();
        self.link.shutdown().await;
    }
}

/// Keeps the install's link in step with its link file until the server stops.
pub(crate) async fn supervise(state: AppState) {
    let connect = state.connect.clone();
    let publisher = tokio::spawn(publish_changes(state.clone()));
    let mut running: Option<Running> = None;
    // What the link file said last time: the service and computer, or why it could not be used.
    let mut identity: Option<String> = None;
    let mut first = true;
    let mut tick = tokio::time::interval(RECONCILE_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            () = state.shutdown.cancelled() => break,
        }
        // The first look only records the status for the CLI: an install that is not linked
        // has nothing to announce.
        let record = std::mem::take(&mut first);
        let mut changed = false;

        let home = connect.home.clone();
        let loaded = tokio::task::spawn_blocking(move || stored::load(&home))
            .await
            .unwrap_or_else(|error| Err(format!("could not read the link file: {error}")));
        let next = match &loaded {
            Ok(None) => None,
            Ok(Some(link)) => Some(format!(
                "{}|{}",
                link.service_url, link.computer.computer_id
            )),
            Err(error) => Some(format!("error|{error}")),
        };
        // Started with nothing linked: the install may have been unlinked while the server was
        // stopped, so the Connect entries left from that link go now. One read of a setting
        // when there is nothing to do.
        if record && next.is_none() {
            let store = connect.store.clone();
            match tokio::task::spawn_blocking(move || keep_entries_for(&store, None)).await {
                Ok(Ok(removed)) => {
                    for device in removed {
                        let _ = state.revoked.send(device);
                    }
                }
                Ok(Err(error)) => {
                    tracing::error!(%error, "could not remove Connect devices from the list")
                }
                Err(_) => {}
            }
        }
        if next != identity {
            identity = next;
            changed = true;
            if let Some(previous) = running.take() {
                previous.stop().await;
            }
            {
                let mut inner = connect.lock();
                inner.active = None;
                inner.service_url = None;
                inner.computer_id = None;
                inner.account = None;
                // A code belongs to the link it was asked for.
                inner.pairing = None;
            }
            // The device list holds Connect entries of one computer only: the server removes
            // them when the link goes or names another computer (also one changed while the
            // server was stopped), before the new link can accept a session.
            let entries_for = match &loaded {
                Ok(None) => Some(None),
                Ok(Some(link)) => Some(Some(link.computer.computer_id.clone())),
                Err(_) => None,
            };
            if let Some(entries_for) = entries_for {
                let store = connect.store.clone();
                let removed = tokio::task::spawn_blocking(move || {
                    keep_entries_for(&store, entries_for.as_deref())
                })
                .await;
                match removed {
                    Ok(Ok(removed)) => {
                        for device in removed {
                            let _ = state.revoked.send(device);
                        }
                    }
                    Ok(Err(error)) => {
                        tracing::error!(%error, "could not remove Connect devices from the list")
                    }
                    Err(_) => {}
                }
            }
            match loaded {
                Ok(None) => {
                    connect.set_relay(RelayState::NotLinked, None, None);
                }
                Err(error) => {
                    tracing::error!(%error, "Connect is not running");
                    connect.set_relay(RelayState::Failed, Some(error), None);
                }
                Ok(Some(link)) => match start(&state, link).await {
                    Ok(started) => running = Some(started),
                    Err(error) => {
                        tracing::error!(%error, "Connect could not start");
                        connect.set_relay(RelayState::Failed, Some(error), None);
                    }
                },
            }
        }

        if let Some(current) = &running {
            let (relay, detail, retry_at) = match current.link.status() {
                LinkStatus::Connecting => (RelayState::Connecting, None, None),
                LinkStatus::Online => (RelayState::Online, None, None),
                LinkStatus::Offline { retry_in } => (
                    RelayState::Offline,
                    Some("the relay cannot be reached".to_owned()),
                    // Rounded to the second, so the status does not change on every look.
                    Some((now_ms() + retry_in.as_millis() as i64) / 1000 * 1000),
                ),
                LinkStatus::Unlinked => (
                    RelayState::Unlinked,
                    Some("the service says this computer is no longer linked; run `zerohead connect --relink`".to_owned()),
                    None,
                ),
                LinkStatus::Replaced => (
                    RelayState::Replaced,
                    Some("another computer connected with this computer's credential; restart `zerohead serve` to connect again, or relink".to_owned()),
                    None,
                ),
            };
            // An offline link's retry time moves with every attempt; only a state change counts.
            let state_changed = connect.lock().relay != relay;
            if connect.set_relay(relay, detail, retry_at) && state_changed {
                changed = true;
            }
            if matches!(relay, RelayState::Unlinked | RelayState::Replaced) {
                // Stopped for good: the link does not reconnect, and neither does this loop
                // until the link file names another computer.
                if let Some(stopped) = running.take() {
                    stopped.stop().await;
                }
                connect.lock().active = None;
            }
        }

        // Refusals matter only to a running link; an install that is not linked reads
        // nothing but its link file.
        let store = connect.store.clone();
        let refusals = if running.is_some() {
            connect.refusal_reads.fetch_add(1, Ordering::Relaxed);
            tokio::task::spawn_blocking(move || store.connect_refused())
                .await
                .ok()
        } else {
            None
        };
        if let Some(Ok(refused)) = refusals {
            let added: Vec<String> = {
                let mut current = connect.refused();
                let added = refused.difference(&current).cloned().collect();
                if *current != refused {
                    *current = refused;
                    changed = true;
                }
                added
            };
            // Refused from the CLI: close what is open now.
            for device in added {
                connect.close_sessions_of(&device, 4401, zerohead_link::DEVICE_REFUSED);
            }
        }

        if changed {
            connect.publish().await;
        } else if record {
            connect.record(false).await;
        }
    }
    if let Some(current) = running {
        current.stop().await;
    }
    publisher.abort();
}

/// Removes the Connect entries from the device list unless they belong to `computer_id`, and
/// notes whose they are now. Returns the removed entries.
fn keep_entries_for(
    store: &Store,
    computer_id: Option<&str>,
) -> zerohead_store::Result<Vec<DeviceId>> {
    let owner = store.get_setting(ENTRIES_SETTING)?;
    if owner.as_deref() == computer_id && computer_id.is_some() {
        return Ok(Vec::new());
    }
    // Nothing linked, and no entries were ever made for a link: nothing to remove or write.
    if computer_id.is_none() && owner.as_deref().unwrap_or("").is_empty() {
        return Ok(Vec::new());
    }
    let removed = store.remove_connect_devices_from_list()?;
    store.set_setting(ENTRIES_SETTING, computer_id.unwrap_or(""))?;
    Ok(removed)
}

/// Turns each burst of status changes into one `connect.changed` and one record for the CLI.
async fn publish_changes(state: AppState) {
    let connect = state.connect.clone();
    loop {
        tokio::select! {
            () = connect.dirty.notified() => {}
            () = state.shutdown.cancelled() => return,
        }
        tokio::time::sleep(PUBLISH_DEBOUNCE).await;
        connect.record(true).await;
    }
}

async fn start(state: &AppState, link: stored::StoredLink) -> Result<Running, String> {
    let url = stored::service_url(&link.service_url)?;
    let cfg = ConnectConfig::new(url).map_err(|error| error.to_string())?;
    let store = state.store.clone();
    let (keys, refused) = tokio::task::spawn_blocking(move || {
        Ok::<_, zerohead_store::StoreError>((store.connect_pins()?, store.connect_refused()?))
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| error.to_string())?;
    let connect = state.connect.clone();
    // Refusals are in place before the first socket can open.
    *connect.refused() = refused;
    let (writes, mut pending) = mpsc::unbounded_channel::<(String, Vec<u8>)>();
    let store = state.store.clone();
    tokio::spawn(async move {
        while let Some((device, key)) = pending.recv().await {
            let store = store.clone();
            let stored =
                tokio::task::spawn_blocking(move || store.pin_connect_device(&device, &key)).await;
            if !matches!(stored, Ok(Ok(()))) {
                tracing::error!("could not store a Connect device's key");
            }
        }
    });
    let pins = Arc::new(Pins {
        keys: Mutex::new(keys),
        refused: connect.refused.clone(),
        writes,
    });
    let (handle, mut sessions, mut hooks) =
        Link::start_with_hooks(cfg.clone(), link.computer.clone(), link.keys.clone(), pins);
    let active = Arc::new(Active {
        cfg,
        computer: link.computer.clone(),
    });
    {
        let mut inner = connect.lock();
        inner.active = Some(active.clone());
        inner.service_url = Some(link.service_url.clone());
        inner.computer_id = Some(link.computer.computer_id.clone());
        inner.account = Some(ConnectAccount {
            user_id: link.account.id.clone(),
            email: link.account.email.clone(),
            name: link.account.name.clone(),
        });
    }
    connect.set_relay(RelayState::Connecting, None, None);
    let hook_state = state.clone();
    // Trigger events, one at a time in the order they came; each acknowledged only when it was
    // handled for good (`crate::triggers`).
    let hooks = tokio::spawn(async move {
        while let Some(delivery) = hooks.recv().await {
            if crate::chat::maybe_handle_whatsapp_hook(
                &hook_state,
                delivery.received_at_ms,
                &delivery.body,
                delivery.webhook_signature.as_deref(),
            )
            .await
            {
                delivery.ack();
                continue;
            }
            let input = crate::triggers::HookInput {
                received_at_ms: delivery.received_at_ms,
                webhook_id: delivery.webhook_id.clone(),
                webhook_timestamp: delivery.webhook_timestamp.clone(),
                webhook_signature: delivery.webhook_signature.clone(),
                body: delivery.body.clone(),
            };
            if crate::triggers::handle_hook(&hook_state, input).await
                == crate::triggers::HookDone::Ack
            {
                delivery.ack();
            }
        }
    });
    let state = state.clone();
    let accept = tokio::spawn(async move {
        // Never waits on anything but the next session: each one is served on its own task.
        while let Some(session) = sessions.recv().await {
            tokio::spawn(serve_session(state.clone(), active.clone(), session));
        }
    });
    Ok(Running {
        link: handle,
        accept,
        hooks,
    })
}

/// One verified session, from the link to the end.
async fn serve_session(state: AppState, active: Arc<Active>, session: Session) {
    let connect = state.connect.clone();
    let (parts, closer) = session.split();
    let connect_device_id = parts.device_id.clone();
    if connect.refused().contains(&connect_device_id) {
        closer.close(4401, zerohead_link::DEVICE_REFUSED);
        return;
    }
    let store = state.store.clone();
    let id = connect_device_id.clone();
    let computer_id = active.computer.computer_id.clone();
    let device =
        match tokio::task::spawn_blocking(move || store.connect_session_opened(&id, &computer_id))
            .await
        {
            Ok(Ok(Some(device))) => device,
            Ok(Ok(None)) => {
                closer.close(4401, zerohead_link::DEVICE_REFUSED);
                return;
            }
            Ok(Err(error)) => {
                tracing::error!(%error, "could not record a Connect session");
                closer.close(1011, "internal_error");
                return;
            }
            Err(_) => {
                closer.close(1011, "internal_error");
                return;
            }
        };
    let session_id = {
        let mut inner = connect.lock();
        let id = inner.next_session;
        inner.next_session += 1;
        inner.sessions.insert(
            id,
            Live {
                connect_device_id: connect_device_id.clone(),
                closer: Some(closer),
            },
        );
        id
    };
    // Refused between the check above and now: the refusal could not see this session yet.
    if connect.refused().contains(&connect_device_id) {
        connect.close_sessions_of(&connect_device_id, 4401, zerohead_link::DEVICE_REFUSED);
    }
    connect.publish().await;
    if device.name == UNNAMED_CONNECT_DEVICE {
        tokio::spawn(look_up_names(connect.clone(), active));
    }

    let ((code, reason), transport) = remote::serve(&state, device.id, parts).await;

    let closer = connect
        .lock()
        .sessions
        .remove(&session_id)
        .and_then(|live| live.closer);
    if let Some(closer) = closer {
        closer.close(code, reason);
    }
    drop(transport);
    let store = state.store.clone();
    let _ =
        tokio::task::spawn_blocking(move || store.connect_device_seen(&connect_device_id)).await;
    connect.publish().await;
}

/// Learns the names devices were registered under. Never decides whether a session is accepted.
async fn look_up_names(connect: Arc<Connect>, active: Arc<Active>) {
    let listed = tokio::time::timeout(
        NAME_LOOKUP_TIMEOUT,
        zerohead_link::list_account_devices(&active.cfg, &active.computer),
    )
    .await;
    let devices = match listed {
        Ok(Ok(devices)) => devices,
        Ok(Err(error)) => {
            tracing::warn!(%error, "could not look up Connect device names");
            return;
        }
        Err(_) => return,
    };
    let names: Vec<(String, String)> = devices.into_iter().map(|d| (d.id, d.name)).collect();
    let store = connect.store.clone();
    if let Ok(Ok(true)) =
        tokio::task::spawn_blocking(move || store.name_connect_devices(&names)).await
    {
        connect.publish().await;
    }
}

// Methods. They run on a blocking thread, like every method in `rpc`.

fn connect_device_id(raw: &str) -> Outcome<String> {
    let id = raw.trim();
    if id.is_empty() || id.len() > 64 {
        return Err(RpcError::invalid("connect_device_id must be 1 to 64 characters").into());
    }
    Ok(id.to_owned())
}

pub(crate) fn status(state: &AppState) -> Outcome<ConnectStatusResult> {
    Ok(ConnectStatusResult {
        status: state.connect.status()?,
        server: Some(crate::server_info()),
        default_service_url: Some(state.connect.offered_service()),
    })
}

/// Refuses a device on this computer: its open sessions close with `4401` now, its later ones
/// are turned away as they open, and it leaves the device list.
fn refuse_blocking(state: &AppState, connect_device_id: &str) -> Outcome<()> {
    let removed = state.store.refuse_connect_device(connect_device_id)?;
    state.connect.refused().insert(connect_device_id.to_owned());
    let closing =
        state
            .connect
            .close_sessions_of(connect_device_id, 4401, zerohead_link::DEVICE_REFUSED);
    // Answer once the sessions are closed (nothing more can reach them), or after one second.
    if !closing.is_empty()
        && let Ok(runtime) = tokio::runtime::Handle::try_current()
    {
        runtime.block_on(async {
            let _ = tokio::time::timeout(CLOSE_WAIT, async {
                for done in closing {
                    done.wait().await;
                }
            })
            .await;
        });
    }
    if let Some(device) = removed {
        // An error only means there are no connections to close.
        let _ = state.revoked.send(device);
    }
    state.connect.publish_blocking();
    Ok(())
}

pub(crate) fn refuse(state: &AppState, p: ConnectDeviceParams) -> Outcome<ConnectStatusResult> {
    refuse_blocking(state, &connect_device_id(&p.connect_device_id)?)?;
    status(state)
}

pub(crate) fn allow(state: &AppState, p: ConnectDeviceParams) -> Outcome<ConnectStatusResult> {
    let id = connect_device_id(&p.connect_device_id)?;
    if !state.store.allow_connect_device(&id)? {
        return Err(RpcError::not_found(format!("Connect device {id} not found")).into());
    }
    state.connect.refused().remove(&id);
    state.connect.publish_blocking();
    status(state)
}

/// `devices.revoke` on a Connect device refuses it, so it cannot come straight back with a new
/// session. `true` when `device` was a Connect device and is now refused and removed.
pub(crate) fn revoke(state: &AppState, device: &DeviceId) -> Outcome<bool> {
    let Some(connect_device_id) = state.store.refuse_connect_device_of(device)? else {
        return Ok(false);
    };
    refuse_blocking(state, &connect_device_id)?;
    Ok(true)
}

// Notifications.

/// Whether `device` reaches this computer through Connect.
fn is_connect_device(state: &AppState, device: &DeviceId) -> Outcome<bool> {
    Ok(state
        .store
        .list_devices()?
        .into_iter()
        .any(|entry| entry.id == *device && entry.connect_device_id.is_some()))
}

/// The check of `push.subscribe` for a Connect device, `None` for a paired one. The computer
/// never contacts a Connect device's endpoint (the service delivers to the endpoint the device
/// registered there, and checks it against its allowlist), so only the keys it encrypts with
/// must be sound.
pub(crate) fn check_push_subscription(
    state: &AppState,
    device: &DeviceId,
    subscription: &PushSubscription,
) -> Option<Outcome<()>> {
    match is_connect_device(state, device) {
        Ok(false) => None,
        Err(error) => Some(Err(error)),
        Ok(true) => Some(push_keys(subscription).map(drop).map_err(|message| {
            Failure(RpcError::invalid(format!(
                "not a valid push subscription: {message}"
            )))
        })),
    }
}

fn push_keys(subscription: &PushSubscription) -> Result<PushKeys, String> {
    use ct_codecs::{Base64UrlSafeNoPadding, Decoder};
    let decode = |value: &str| {
        Base64UrlSafeNoPadding::decode_to_vec(value.trim_end_matches('='), None)
            .map_err(|_| "a key is not base64url".to_owned())
    };
    if subscription.endpoint.chars().count() > 2048 {
        return Err("the endpoint is too long".into());
    }
    let endpoint =
        url::Url::parse(&subscription.endpoint).map_err(|_| "the endpoint is not a URL")?;
    if !matches!(endpoint.scheme(), "https" | "http") {
        return Err("the endpoint is not an http(s) URL".into());
    }
    let p256dh = decode(&subscription.keys.p256dh)?;
    if p256dh.len() != 65 || p256::PublicKey::from_sec1_bytes(&p256dh).is_err() {
        return Err("p256dh is not a P-256 public key".into());
    }
    if decode(&subscription.keys.auth)?.len() != 16 {
        return Err("auth is not 16 bytes".into());
    }
    Ok(PushKeys {
        endpoint,
        p256dh: subscription.keys.p256dh.clone(),
        auth: subscription.keys.auth.clone(),
    })
}

/// The Connect device IDs of the device-list entries that are Connect devices. An error means
/// the caller must not tell a Connect device from a paired one, so it sends nothing.
pub(crate) fn connect_device_ids(
    state: &AppState,
) -> zerohead_store::Result<HashMap<DeviceId, String>> {
    Ok(state
        .store
        .list_devices()?
        .into_iter()
        .filter_map(|device| device.connect_device_id.map(|id| (device.id, id)))
        .collect())
}

/// Sends one notification to a Connect device through the service: encrypted on this computer
/// for the device's subscription, delivered by the service, which never sees the text. Runs on a
/// blocking thread (the push listener's). A failure is logged and never reaches the caller.
pub(crate) fn push(
    state: &AppState,
    connect_device_id: &str,
    subscription: &StoredSubscription,
    payload: &[u8],
) {
    let Some(active) = state.connect.lock().active.clone() else {
        tracing::info!("a Connect device's notification was not sent: Connect is not running");
        return;
    };
    let keys = match push_keys(&PushSubscription {
        endpoint: subscription.endpoint.clone(),
        keys: zerohead_core::PushSubscriptionKeys {
            p256dh: subscription.p256dh.clone(),
            auth: subscription.auth.clone(),
        },
    }) {
        Ok(keys) => keys,
        Err(error) => {
            tracing::warn!(%error, "a stored Connect push subscription is not usable");
            return;
        }
    };
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let sent = runtime.block_on(zerohead_link::send_push(
        &active.cfg,
        &active.computer,
        connect_device_id,
        &keys,
        payload,
        PUSH_TTL,
        Urgency::Normal,
    ));
    match sent {
        Ok(PushOutcome::Sent { .. }) => {}
        Ok(PushOutcome::SubscriptionGone) => {
            if let Err(error) = state.store.delete_push_endpoint(&subscription.endpoint) {
                tracing::error!(%error, "could not delete a gone push subscription");
            }
        }
        Ok(PushOutcome::Rejected) => {
            tracing::warn!("the Connect service has no push subscription for a device");
        }
        Err(error) => tracing::warn!(%error, "a push through Connect failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_pin_is_handed_to_a_writer_and_never_written_on_the_callers_thread() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(dir.path()).unwrap());
        let (writes, mut pending) = mpsc::unbounded_channel();
        let pins = Pins {
            keys: Mutex::new(HashMap::new()),
            refused: Arc::new(Mutex::new(HashSet::new())),
            writes,
        };
        pins.pin("phone", &[4, 1, 2]);
        assert_eq!(pins.get("phone"), Some(vec![4, 1, 2]), "in effect at once");
        assert!(
            store.connect_pins().unwrap().is_empty(),
            "the database is not touched by `pin`"
        );
        assert_eq!(
            pending.try_recv().unwrap(),
            ("phone".to_owned(), vec![4, 1, 2])
        );
        // A pin never changes.
        pins.pin("phone", &[4, 9, 9]);
        assert_eq!(pins.get("phone"), Some(vec![4, 1, 2]));
    }
}
