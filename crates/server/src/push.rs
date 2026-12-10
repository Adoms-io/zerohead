//! Web Push: VAPID, RFC 8291 encryption, and a sender tests can replace.
//!
//! A failed send never fails the operation that caused it. A subscription the push service
//! reports as gone (404 or 410) is deleted. Nothing here contacts a push service unless a
//! subscription is stored.

use std::collections::HashMap;
use std::time::Duration;

use ct_codecs::{Base64UrlSafeNoPadding, Encoder};
use sad_web_push::{
    ContentEncoding, SubscriptionInfo, VapidSignatureBuilder, WebPushMessageBuilder,
};
use serde_json::json;
use tokio::sync::broadcast;
use zerohead_core::{AgentId, BudgetIncidentKind, DeviceId, Event, RunStatus, enum_str, now_ms};
use zerohead_engine::Published;
use zerohead_store::{StoredSubscription, VAPID_PRIVATE_SETTING};

use crate::AppState;
use crate::rpc::{self, Failure};

const TTL: u32 = 86_400;
/// A push payload is limited to about 4 KB, so the text in it is kept short.
const MAX_NOTICE_CHARS: usize = 200;
const MAX_FIELD_CHARS: usize = 2048;
const VAPID_SUBJECT: &str = "mailto:zerohead@localhost";
/// At most one push for failed or timed-out runs per agent in this long.
const FAILURE_PUSH_WINDOW_MS: i64 = 60 * 60 * 1000;

/// Keeps a failing agent from pushing once per failed run. The first failure pushes; the ones
/// that follow within the hour are counted; the first one after the hour pushes again and says
/// how many were held.
#[derive(Default)]
pub(crate) struct FailureLimiter {
    agents: HashMap<AgentId, (i64, u32)>,
}

impl FailureLimiter {
    /// `Some(n)`: push now, with `n` failures held since the last push. `None`: hold this one.
    fn admit(&mut self, agent: &AgentId, now: i64) -> Option<u32> {
        let Some((pushed_at, held)) = self.agents.get_mut(agent) else {
            self.agents.insert(agent.clone(), (now, 0));
            return Some(0);
        };
        if now.saturating_sub(*pushed_at) >= FAILURE_PUSH_WINDOW_MS {
            let missed = std::mem::take(held);
            *pushed_at = now;
            Some(missed)
        } else {
            *held += 1;
            None
        }
    }
}

/// One encrypted notification, ready for an HTTP POST.
#[derive(Clone, Debug)]
pub struct PushMessage {
    pub endpoint: String,
    pub ttl: u32,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

/// Sends one message. `Ok` is the HTTP status, including 404 and 410. `Err` is a transport failure.
pub trait PushTransport: Send + Sync {
    fn send(&self, message: &PushMessage) -> Result<u16, String>;
}

/// HTTPS sender. It is not called unless a subscription exists.
pub struct UreqPush;

impl PushTransport for UreqPush {
    fn send(&self, message: &PushMessage) -> Result<u16, String> {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .https_only(true)
            .max_redirects(0)
            .build()
            .new_agent();
        let mut request = agent.post(&message.endpoint);
        for (name, value) in &message.headers {
            request = request.header(name, value);
        }
        match request.send(message.body.as_slice()) {
            Ok(response) => Ok(response.status().as_u16()),
            Err(ureq::Error::StatusCode(code)) => Ok(code),
            Err(error) => Err(error.to_string()),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Notice {
    pub title: String,
    pub body: String,
    pub navigate: String,
}

pub(crate) async fn listen(state: AppState, mut events: broadcast::Receiver<Published>) {
    loop {
        tokio::select! {
            () = state.shutdown.cancelled() => break,
            received = events.recv() => {
                match received {
                    Ok(published) => {
                        if let Some(notice) = notice_for(&state, &published.event) {
                            // A slow push service must not hold up the next event.
                            let state = state.clone();
                            drop(tokio::task::spawn_blocking(move || {
                                deliver(&state, &notice, None);
                            }));
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(missed)) => {
                        tracing::warn!(missed, "the push listener fell behind and dropped events; some notifications were not sent");
                        continue;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

fn notice_for(state: &AppState, event: &Event) -> Option<Notice> {
    match event {
        Event::ApprovalRequested { approval } => Some(Notice {
            title: "Approval needed".into(),
            body: approval.title.clone(),
            navigate: format!("/approvals/{}", approval.id),
        }),
        Event::RunFinished { run } => {
            let (title, navigate) = match run.status {
                RunStatus::Failed => ("Run failed", format!("/runs/{}", run.id)),
                RunStatus::TimedOut => ("Run timed out", format!("/runs/{}", run.id)),
                _ => return None,
            };
            let held = state
                .run_failures
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .admit(&run.agent_id, now_ms())?;
            let body = run
                .error
                .as_deref()
                .and_then(|error| error.lines().find(|line| !line.trim().is_empty()))
                .unwrap_or("The run did not finish.");
            let body = failure_body(body, held);
            Some(Notice {
                title: title.into(),
                body,
                navigate,
            })
        }
        Event::BudgetFaultRaised { .. } => Some(Notice {
            title: "Spend could not be recorded".into(),
            body: "Runs are held in a company until you acknowledge it.".into(),
            navigate: "/budgets".into(),
        }),
        Event::BudgetIncident { incident } => {
            let body = match incident.kind {
                BudgetIncidentKind::Warning => {
                    format!("Spending passed the warning line in {}.", incident.month)
                }
                BudgetIncidentKind::Stop => {
                    format!("Spending reached the monthly limit in {}.", incident.month)
                }
                BudgetIncidentKind::Blocked => {
                    format!("A run was not started in {}.", incident.month)
                }
            };
            Some(Notice {
                title: "Budget incident".into(),
                body,
                navigate: "/budgets".into(),
            })
        }
        Event::UsageLimited {
            adapter,
            label,
            used_pct,
            resets_at,
        } => {
            let fingerprint = usage_fingerprint(label, *used_pct, resets_at);
            let key = enum_str(adapter).to_owned();
            let mut notices = state
                .usage_notices
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if notices.get(&key) == Some(&fingerprint) {
                return None;
            }
            notices.insert(key, fingerprint);
            Some(Notice {
                title: "Usage limit".into(),
                body: format!("{} {label} is full.", enum_str(adapter)),
                navigate: "/usage".into(),
            })
        }
        Event::UsageCleared { adapter } => {
            state
                .usage_notices
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(enum_str(adapter).as_str());
            None
        }
        _ => None,
    }
}

/// At most `max` characters, ending in an ellipsis when cut.
fn short_to(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let cut: String = text.chars().take(max - 1).collect();
    format!("{cut}…")
}

/// At most [`MAX_NOTICE_CHARS`] characters, ending in an ellipsis when cut.
fn short(text: &str) -> String {
    short_to(text, MAX_NOTICE_CHARS)
}

/// Formats a run-failure notice body so a long error line never clips the suppressed-failure count.
fn failure_body(error_line: &str, held: u32) -> String {
    let suffix = match held {
        0 => return short(error_line),
        1 => " (1 more failed run since the last notice.)".to_owned(),
        n => format!(" ({n} more failed runs since the last notice.)"),
    };
    let room = MAX_NOTICE_CHARS.saturating_sub(suffix.chars().count());
    format!("{}{suffix}", short_to(error_line, room))
}

fn usage_fingerprint(label: &str, used_pct: f32, resets_at: &Option<i64>) -> String {
    match resets_at {
        Some(at) => format!("{label}|{used_pct}|{at}"),
        None => format!("{label}|{used_pct}|none"),
    }
}

/// An alert (approval, failure, question, …) goes to every subscription. The live notification
/// goes only to devices that asked for it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Audience {
    Everyone,
    LiveOnly,
}

/// Sends `notice` to every subscription, or only `only_device` when set.
fn deliver(state: &AppState, notice: &Notice, only_device: Option<&DeviceId>) {
    let payload = json!({
        "web_push": 8030,
        "notification": {
            "title": short(&notice.title),
            "body": short(&notice.body),
            "navigate": notice.navigate,
        }
    })
    .to_string();
    deliver_payload(state, &payload, Audience::Everyone, only_device);
}

/// The live notification (`plan/27`): a plain payload the service worker shows, replaces or
/// closes. `silent` and `renotify: false` keep the replacement quiet. It never wakes a run.
pub(crate) fn deliver_live(
    state: &AppState,
    company_id: &zerohead_core::CompanyId,
    close: bool,
    title: &str,
    body: &str,
    navigate: &str,
) {
    let tag = format!("live:{company_id}");
    let payload = if close {
        json!({ "live": true, "tag": tag, "close": true }).to_string()
    } else {
        json!({
            "live": true,
            "tag": tag,
            "silent": true,
            "renotify": false,
            "notification": {
                "title": short_to(title, MAX_NOTICE_CHARS),
                "body": short_to(body, 600),
                "navigate": navigate,
            }
        })
        .to_string()
    };
    deliver_payload(state, &payload, Audience::LiveOnly, None);
}

/// One alert, to every subscription. A failed send is logged and changes nothing.
pub(crate) fn send_notice(state: &AppState, notice: &Notice) {
    deliver(state, notice, None);
}

/// Sends `payload` to the subscriptions in `audience`.
fn deliver_payload(
    state: &AppState,
    payload: &str,
    audience: Audience,
    only_device: Option<&DeviceId>,
) {
    let subscriptions = match state.store.list_push_subscriptions() {
        Ok(subscriptions) => subscriptions,
        Err(error) => {
            tracing::error!(%error, "could not list push subscriptions");
            return;
        }
    };
    let subscriptions: Vec<_> = subscriptions
        .into_iter()
        .filter(|subscription| only_device.is_none_or(|device| subscription.device_id == *device))
        .filter(|subscription| audience != Audience::LiveOnly || subscription.live)
        .collect();
    if subscriptions.is_empty() {
        return;
    }
    let private_key = match vapid_private(state) {
        Ok(key) => key,
        Err(error) => {
            tracing::error!(%error, "could not load the VAPID key");
            return;
        }
    };
    // Fail closed: without knowing which devices are Connect devices, a Connect device's
    // subscription (whose endpoint the computer never checked) could go to the direct sender.
    let connect_devices = match crate::connect::connect_device_ids(state) {
        Ok(devices) => devices,
        Err(error) => {
            tracing::error!(%error, "could not list devices; this notification was not sent");
            return;
        }
    };
    for subscription in subscriptions {
        // A Connect device's notification goes through the service, encrypted here.
        if let Some(connect_device_id) = connect_devices.get(&subscription.device_id) {
            crate::connect::push(state, connect_device_id, &subscription, payload.as_bytes());
            continue;
        }
        let message = match build_message(&private_key, &subscription, payload.as_bytes()) {
            Ok(message) => message,
            Err(error) => {
                tracing::warn!(endpoint = %subscription.endpoint, %error, "could not build a push message");
                continue;
            }
        };
        match state.push.send(&message) {
            Ok(404 | 410) => {
                if let Err(error) = state.store.delete_push_endpoint(&subscription.endpoint) {
                    tracing::error!(%error, "could not delete a gone push subscription");
                }
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(endpoint = %subscription.endpoint, %error, "push send failed");
            }
        }
    }
}

pub(crate) fn public_key(state: &AppState) -> rpc::Outcome<zerohead_core::PushPublicKeyResult> {
    let private_key = vapid_private(state).map_err(|error| {
        tracing::error!(%error, "could not load the VAPID key");
        zerohead_core::RpcError::internal("internal error")
    })?;
    let public_key = VapidSignatureBuilder::from_base64_no_sub(&private_key)
        .map_err(|error| {
            tracing::error!(%error, "stored VAPID key is not usable");
            zerohead_core::RpcError::internal("internal error")
        })?
        .get_public_key();
    Ok(zerohead_core::PushPublicKeyResult {
        public_key: base64url(&public_key),
    })
}

pub(crate) fn subscribe(
    state: &AppState,
    device: &DeviceId,
    params: zerohead_core::PushSubscribeParams,
) -> rpc::Outcome<zerohead_core::PushLiveResult> {
    let subscription = params.subscription;
    if let Some(checked) = crate::connect::check_push_subscription(state, device, &subscription) {
        checked?;
        state
            .store
            .upsert_push_subscription(device, &subscription, params.live)?;
        return Ok(live_result(state, &subscription.endpoint));
    }
    if !subscription.endpoint.starts_with("https://") {
        return Err(zerohead_core::RpcError::invalid("a push endpoint must use https").into());
    }
    let fields = [
        &subscription.endpoint,
        &subscription.keys.p256dh,
        &subscription.keys.auth,
    ];
    if fields.iter().any(|field| field.is_empty()) {
        return Err(zerohead_core::RpcError::invalid(
            "a push subscription needs an endpoint and p256dh and auth keys",
        )
        .into());
    }
    if fields
        .iter()
        .any(|field| field.chars().count() > MAX_FIELD_CHARS)
    {
        return Err(zerohead_core::RpcError::invalid("a push subscription is too long").into());
    }
    let private_key = vapid_private(state).map_err(|error| {
        tracing::error!(%error, "could not load the VAPID key");
        zerohead_core::RpcError::internal("internal error")
    })?;
    let stored = StoredSubscription {
        id: zerohead_core::PushSubscriptionId::from("check"),
        device_id: device.clone(),
        endpoint: subscription.endpoint.clone(),
        p256dh: subscription.keys.p256dh.clone(),
        auth: subscription.keys.auth.clone(),
        live: false,
    };
    build_message(&private_key, &stored, b"{}").map_err(|_| {
        Failure(zerohead_core::RpcError::invalid(
            "the subscription is not a valid https push subscription",
        ))
    })?;
    state
        .store
        .upsert_push_subscription(device, &subscription, params.live)?;
    Ok(live_result(state, &subscription.endpoint))
}

pub(crate) fn set_live(
    state: &AppState,
    device: &DeviceId,
    params: zerohead_core::PushSetLiveParams,
) -> rpc::Outcome<zerohead_core::PushLiveResult> {
    let changed = state.store.set_device_push_live(device, params.live)?;
    if changed == 0 {
        return Err(
            zerohead_core::RpcError::invalid("this device has no push subscription").into(),
        );
    }
    Ok(zerohead_core::PushLiveResult { live: params.live })
}

fn live_result(state: &AppState, endpoint: &str) -> zerohead_core::PushLiveResult {
    let live = state
        .store
        .list_push_subscriptions()
        .ok()
        .and_then(|rows| rows.into_iter().find(|row| row.endpoint == endpoint))
        .is_some_and(|row| row.live);
    zerohead_core::PushLiveResult { live }
}

pub(crate) fn unsubscribe(
    state: &AppState,
    device: &DeviceId,
    params: zerohead_core::PushUnsubscribeParams,
) -> rpc::Outcome<zerohead_core::rpc::Empty> {
    state
        .store
        .delete_push_subscriptions(device, params.endpoint.as_deref())?;
    Ok(zerohead_core::rpc::Empty {})
}

pub(crate) fn test(state: &AppState, device: &DeviceId) -> rpc::Outcome<zerohead_core::rpc::Empty> {
    let has_one = state
        .store
        .list_push_subscriptions()?
        .into_iter()
        .any(|subscription| subscription.device_id == *device);
    if !has_one {
        return Err(
            zerohead_core::RpcError::invalid("this device has no push subscription").into(),
        );
    }
    // Queued, like every other push: a slow push service must not hold up the reply.
    let state = state.clone();
    let device = device.clone();
    drop(tokio::task::spawn_blocking(move || {
        deliver(
            &state,
            &Notice {
                title: "Test".into(),
                body: "Push is working.".into(),
                navigate: "/".into(),
            },
            Some(&device),
        );
    }));
    Ok(zerohead_core::rpc::Empty {})
}

fn vapid_private(state: &AppState) -> Result<String, String> {
    if let Some(stored) = state
        .store
        .get_setting(VAPID_PRIVATE_SETTING)
        .map_err(|error| error.to_string())?
    {
        return Ok(stored);
    }
    let generated = generate_private_key()?;
    state
        .store
        .ensure_setting(VAPID_PRIVATE_SETTING, &generated)
        .map_err(|error| error.to_string())
}

fn generate_private_key() -> Result<String, String> {
    for _ in 0..32 {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
        if p256::SecretKey::from_slice(&bytes).is_ok() {
            return Ok(base64url(&bytes));
        }
    }
    Err("could not generate a VAPID key".into())
}

fn build_message(
    private_key: &str,
    subscription: &StoredSubscription,
    payload: &[u8],
) -> Result<PushMessage, String> {
    let info = SubscriptionInfo::new(
        subscription.endpoint.clone(),
        subscription.p256dh.clone(),
        subscription.auth.clone(),
    );
    let mut signature = VapidSignatureBuilder::from_base64(private_key, &info)
        .map_err(|error| error.to_string())?;
    signature.add_claim("sub", VAPID_SUBJECT);
    let signature = signature.build().map_err(|error| error.to_string())?;
    let mut builder = WebPushMessageBuilder::new(&info);
    builder.set_payload(ContentEncoding::Aes128Gcm, payload);
    builder.set_vapid_signature(signature);
    builder.set_ttl(TTL);
    let message = builder.build().map_err(|error| error.to_string())?;
    let Some(payload) = message.payload else {
        return Err("push message has no payload".into());
    };
    let mut headers: Vec<(String, String)> = payload
        .crypto_headers
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    headers.push(("TTL".into(), message.ttl.to_string()));
    headers.push((
        "Content-Encoding".into(),
        payload.content_encoding.to_str().to_owned(),
    ));
    Ok(PushMessage {
        endpoint: message.endpoint.to_string(),
        ttl: message.ttl,
        body: payload.content,
        headers,
    })
}

fn base64url(bytes: &[u8]) -> String {
    Base64UrlSafeNoPadding::encode_to_string(bytes).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_failures_push_once_an_hour_per_agent_and_the_next_push_counts_the_rest() {
        let mut limiter = FailureLimiter::default();
        let ada = AgentId::from("ada");
        let bea = AgentId::from("bea");
        let hour = FAILURE_PUSH_WINDOW_MS;
        assert_eq!(limiter.admit(&ada, 1_000), Some(0));
        assert_eq!(limiter.admit(&ada, 2_000), None);
        assert_eq!(limiter.admit(&ada, 1_000 + hour - 1), None);
        assert_eq!(
            limiter.admit(&bea, 3_000),
            Some(0),
            "another agent has its own hour"
        );
        assert_eq!(limiter.admit(&ada, 1_000 + hour), Some(2), "two were held");
        assert_eq!(limiter.admit(&ada, 1_000 + hour + 1), None);
        assert_eq!(limiter.admit(&ada, 1_000 + 2 * hour), Some(1));
    }

    #[test]
    fn a_long_error_line_keeps_the_suppressed_failure_count() {
        let long = "x".repeat(250);
        let one = short(&failure_body(&long, 1));
        assert!(one.chars().count() <= MAX_NOTICE_CHARS, "{one}");
        assert!(
            one.ends_with(" (1 more failed run since the last notice.)"),
            "{one}"
        );

        let many = short(&failure_body(&long, 4));
        assert!(many.chars().count() <= MAX_NOTICE_CHARS, "{many}");
        assert!(
            many.ends_with(" (4 more failed runs since the last notice.)"),
            "{many}"
        );
        assert!(many.contains('…'), "{many}");
    }
}
