//! Composio triggers (`plan/11` §6): trigger types, trigger instances, the project's webhook
//! subscription, the check of a webhook's signature and the reading of its payload.
//!
//! **Assumed shapes.** Every Composio address, field and header below was taken from Composio's
//! documentation as read on 2026-12-07 (`plan/11` §2) and has not been checked against the real
//! service (no test may reach it). They are kept in this one module so that a real smoke test
//! that finds a difference changes this file only:
//!
//! - `GET /api/v3/triggers_types?toolkit_slugs=<slug>` → `{items: [{slug, name, description,
//!   config}]}`, `config` being the JSON schema of the type's config form.
//! - `POST /api/v3/trigger_instances/{slug}/upsert` with `{connected_account_id, trigger_config}`
//!   → `{trigger_id}` (or `{id}`).
//! - `PATCH /api/v3/trigger_instances/manage/{id}` with `{status: "enable" | "disable"}`.
//! - `DELETE /api/v3/trigger_instances/manage/{id}` (a 404 is "already gone").
//! - `POST /api/v3/webhook_subscriptions` with `{webhook_url, enabled_events}` → `{id, secret}`;
//!   `DELETE /api/v3/webhook_subscriptions/{id}`.
//! - Webhooks are signed as Standard Webhooks: `webhook-id`, `webhook-timestamp` (seconds) and
//!   `webhook-signature` (`v1,<base64 HMAC-SHA256 of "id.timestamp.body">`, several separated by
//!   spaces), the secret being `whsec_<base64>` or plain text.
//! - The payload: `{id, type, timestamp, metadata: {trigger_slug, trigger_id,
//!   connected_account_id, user_id, log_id}, data}`; `composio.connected_account.expired` names
//!   the account in `data.id` (or `data.connected_account_id`, or `metadata`).

use base64::Engine as _;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{
    COMPOSIO_UNREACHABLE_MSG, ComposioClient, apply_headers, parse_json_response, send_bounded,
    status_failure,
};
use crate::secret::{Redactor, Secret};
use crate::upstream::{Failure, Stage};

/// The events zerohead subscribes to.
pub const COMPOSIO_TRIGGER_EVENT: &str = "composio.trigger.message";
pub const COMPOSIO_ACCOUNT_EXPIRED_EVENT: &str = "composio.connected_account.expired";
/// How far a signed timestamp may be from when Connect received the event (Composio's SDKs use
/// the same 300 s).
pub const WEBHOOK_TOLERANCE_MS: i64 = 300_000;
/// An event Connect received longer ago than this is refused: its `webhook-id` may have been
/// forgotten (`plan/11` §6 keeps ids 7 days).
pub const WEBHOOK_MAX_AGE_MS: i64 = 7 * 86_400_000;

/// One trigger type of a toolkit.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposioTriggerType {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub config: Value,
}

/// The project's webhook subscription. `secret` never leaves the computer.
#[derive(Debug)]
pub struct ComposioWebhookSubscription {
    pub id: String,
    pub secret: Secret,
}

/// A webhook's payload, read.
#[derive(Debug, Clone, PartialEq)]
pub struct ComposioEvent {
    pub event_type: String,
    pub trigger_id: Option<String>,
    pub trigger_slug: Option<String>,
    pub user_id: Option<String>,
    pub connected_account_id: Option<String>,
    pub data: Value,
    pub payload: Value,
}

impl ComposioClient {
    pub async fn list_trigger_types(
        &self,
        api_key: &Secret,
        toolkit: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<ComposioTriggerType>, Failure> {
        let mut url = self.url(&["api", "v3", "triggers_types"], Stage::List)?;
        url.query_pairs_mut()
            .append_pair("toolkit_slugs", toolkit)
            .append_pair("limit", "100");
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
        let items = body["items"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        Ok(items
            .iter()
            .filter_map(|raw| {
                let slug = raw["slug"].as_str()?.trim().to_owned();
                if slug.is_empty() {
                    return None;
                }
                Some(ComposioTriggerType {
                    name: text(&raw["name"], 120).unwrap_or_else(|| slug.clone()),
                    description: text(&raw["description"], 512).unwrap_or_default(),
                    config: match &raw["config"] {
                        Value::Object(_) => raw["config"].clone(),
                        _ => json!({"type": "object", "properties": {}}),
                    },
                    slug,
                })
            })
            .collect())
    }

    /// Makes a trigger instance at Composio and answers its id.
    pub async fn create_trigger_instance(
        &self,
        api_key: &Secret,
        slug: &str,
        connected_account_id: &str,
        config: &Value,
        cancel: &CancellationToken,
    ) -> Result<String, Failure> {
        let url = self.url(
            &["api", "v3", "trigger_instances", slug, "upsert"],
            Stage::Connect,
        )?;
        let redactor = Redactor::new([api_key]);
        let body = self
            .post_json(
                url.as_str(),
                api_key,
                &json!({"connected_account_id": connected_account_id, "trigger_config": config}),
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        body["trigger_id"]
            .as_str()
            .or_else(|| body["id"].as_str())
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Failure::protocol(Stage::Connect, COMPOSIO_UNREACHABLE_MSG))
    }

    /// Turns a trigger instance on or off at Composio.
    pub async fn set_trigger_instance_enabled(
        &self,
        api_key: &Secret,
        trigger_id: &str,
        enabled: bool,
        cancel: &CancellationToken,
    ) -> Result<(), Failure> {
        let url = self.url(
            &["api", "v3", "trigger_instances", "manage", trigger_id],
            Stage::Connect,
        )?;
        let body = json!({"status": if enabled { "enable" } else { "disable" }});
        let req = apply_headers(self.http.patch(url.as_str()), api_key)
            .header(http::header::CONTENT_TYPE, "application/json")
            .body(body.to_string());
        let resp = send_bounded(
            req,
            Stage::Connect,
            self.limits.connect_timeout,
            cancel,
            &self.limits,
        )
        .await?;
        parse_json_response(resp, Stage::Connect, &Redactor::new([api_key])).map(|_| ())
    }

    /// Removes a trigger instance at Composio. One already gone is removed.
    pub async fn delete_trigger_instance(
        &self,
        api_key: &Secret,
        trigger_id: &str,
        cancel: &CancellationToken,
    ) -> Result<(), Failure> {
        let url = self.url(
            &["api", "v3", "trigger_instances", "manage", trigger_id],
            Stage::Connect,
        )?;
        self.delete(url, api_key, cancel).await
    }

    /// Sets the project's webhook address and answers the subscription and its signing secret.
    pub async fn create_webhook_subscription(
        &self,
        api_key: &Secret,
        webhook_url: &str,
        cancel: &CancellationToken,
    ) -> Result<ComposioWebhookSubscription, Failure> {
        let url = self.url(&["api", "v3", "webhook_subscriptions"], Stage::Connect)?;
        // The address carries the hook's own token: never shown, even if Composio quotes it.
        let address = Secret::new(webhook_url);
        let redactor = Redactor::new([api_key, &address]);
        let body = self
            .post_json(
                url.as_str(),
                api_key,
                &json!({
                    "webhook_url": webhook_url,
                    "enabled_events": [COMPOSIO_TRIGGER_EVENT, COMPOSIO_ACCOUNT_EXPIRED_EVENT],
                }),
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        let id = body["id"].as_str().filter(|id| !id.trim().is_empty());
        let secret = body["secret"].as_str().filter(|s| !s.trim().is_empty());
        match (id, secret) {
            (Some(id), Some(secret)) => Ok(ComposioWebhookSubscription {
                id: id.to_owned(),
                secret: Secret::new(secret),
            }),
            _ => Err(Failure::protocol(Stage::Connect, COMPOSIO_UNREACHABLE_MSG)),
        }
    }

    pub async fn delete_webhook_subscription(
        &self,
        api_key: &Secret,
        subscription_id: &str,
        cancel: &CancellationToken,
    ) -> Result<(), Failure> {
        let url = self.url(
            &["api", "v3", "webhook_subscriptions", subscription_id],
            Stage::Connect,
        )?;
        self.delete(url, api_key, cancel).await
    }

    fn url(&self, segments: &[&str], stage: Stage) -> Result<reqwest::Url, Failure> {
        let mut url = reqwest::Url::parse(&self.base_url)
            .map_err(|_| Failure::protocol(stage, "invalid Composio address"))?;
        url.path_segments_mut()
            .map_err(|()| Failure::protocol(stage, "invalid Composio address"))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    async fn delete(
        &self,
        url: reqwest::Url,
        api_key: &Secret,
        cancel: &CancellationToken,
    ) -> Result<(), Failure> {
        let req = apply_headers(self.http.delete(url.as_str()), api_key);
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
}

/// Whether a webhook was signed with the subscription's secret. Constant-time.
pub fn verify_composio_webhook(
    secret: &Secret,
    webhook_id: &str,
    timestamp: &str,
    signatures: &str,
    body: &[u8],
) -> bool {
    let raw = secret.expose();
    let key_bytes = match raw.strip_prefix("whsec_") {
        Some(encoded) => match base64::engine::general_purpose::STANDARD.decode(encoded) {
            Ok(bytes) => zeroize::Zeroizing::new(bytes),
            Err(_) => return false,
        },
        None => zeroize::Zeroizing::new(raw.as_bytes().to_vec()),
    };
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &key_bytes);
    let mut signed = Vec::with_capacity(webhook_id.len() + timestamp.len() + body.len() + 2);
    signed.extend_from_slice(webhook_id.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(timestamp.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(body);
    signatures.split_whitespace().any(|one| {
        let Some(encoded) = one.strip_prefix("v1,") else {
            return false;
        };
        let Ok(tag) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
            return false;
        };
        ring::hmac::verify(&key, &signed, &tag).is_ok()
    })
}

/// Signs a webhook as Composio would, for the stand-in and tests.
#[cfg(feature = "test-support")]
pub fn sign_composio_webhook(
    secret: &str,
    webhook_id: &str,
    timestamp: &str,
    body: &[u8],
) -> String {
    let key_bytes = match secret.strip_prefix("whsec_") {
        Some(encoded) => base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("a base64 secret"),
        None => secret.as_bytes().to_vec(),
    };
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &key_bytes);
    let mut signed = Vec::new();
    signed.extend_from_slice(webhook_id.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(timestamp.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(body);
    let tag = ring::hmac::sign(&key, &signed);
    format!(
        "v1,{}",
        base64::engine::general_purpose::STANDARD.encode(tag.as_ref())
    )
}

/// Whether the signed timestamp (seconds) fits when Connect received the event, and the event is
/// not too old to be checked against the ids kept.
pub fn webhook_timestamp_fits(timestamp: &str, received_at_ms: i64, now_ms: i64) -> bool {
    let Ok(seconds) = timestamp.trim().parse::<i64>() else {
        return false;
    };
    let Some(signed_ms) = seconds.checked_mul(1000) else {
        return false;
    };
    signed_ms.abs_diff(received_at_ms) <= WEBHOOK_TOLERANCE_MS.unsigned_abs()
        && now_ms
            .checked_sub(received_at_ms)
            .is_some_and(|age| age <= WEBHOOK_MAX_AGE_MS)
}

/// Reads a webhook's payload. `None` when it is not JSON or has no `type`.
pub fn parse_composio_event(body: &[u8]) -> Option<ComposioEvent> {
    let payload: Value = serde_json::from_slice(body).ok()?;
    let event_type = payload["type"].as_str()?.trim().to_owned();
    if event_type.is_empty() {
        return None;
    }
    let metadata = &payload["metadata"];
    let data = payload.get("data").cloned().unwrap_or(Value::Null);
    let field = |value: &Value| {
        value
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let connected_account_id = if event_type == COMPOSIO_ACCOUNT_EXPIRED_EVENT {
        field(&data["id"])
            .or_else(|| field(&data["connected_account_id"]))
            .or_else(|| field(&metadata["connected_account_id"]))
    } else {
        field(&metadata["connected_account_id"])
    };
    Some(ComposioEvent {
        trigger_id: field(&metadata["trigger_id"]),
        trigger_slug: field(&metadata["trigger_slug"]),
        user_id: field(&metadata["user_id"]).or_else(|| field(&data["user_id"])),
        connected_account_id,
        event_type,
        data,
        payload,
    })
}

fn text(value: &Value, max: usize) -> Option<String> {
    let text = value.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(max).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made_up_secret() -> String {
        format!(
            "whsec_{}",
            base64::engine::general_purpose::STANDARD
                .encode(["made", "up", "signing", "key"].join("-"))
        )
    }

    fn sign(secret: &str, id: &str, ts: &str, body: &[u8]) -> String {
        let key_bytes = base64::engine::general_purpose::STANDARD
            .decode(secret.strip_prefix("whsec_").unwrap())
            .unwrap();
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, &key_bytes);
        let mut signed = format!("{id}.{ts}.").into_bytes();
        signed.extend_from_slice(body);
        format!(
            "v1,{}",
            base64::engine::general_purpose::STANDARD.encode(ring::hmac::sign(&key, &signed))
        )
    }

    #[test]
    fn a_signature_made_with_the_secret_is_accepted_and_nothing_else_is() {
        let secret = made_up_secret();
        let body = br#"{"type":"composio.trigger.message"}"#;
        let good = sign(&secret, "msg_1", "1700000000", body);
        let key = Secret::new(secret.clone());
        assert!(verify_composio_webhook(
            &key,
            "msg_1",
            "1700000000",
            &good,
            body
        ));
        // Several signatures, one good (a secret being rotated).
        let several = format!("v1,AAAA {good}");
        assert!(verify_composio_webhook(
            &key,
            "msg_1",
            "1700000000",
            &several,
            body
        ));
        // Any change refuses it.
        assert!(!verify_composio_webhook(
            &key,
            "msg_2",
            "1700000000",
            &good,
            body
        ));
        assert!(!verify_composio_webhook(
            &key,
            "msg_1",
            "1700000001",
            &good,
            body
        ));
        assert!(!verify_composio_webhook(
            &key,
            "msg_1",
            "1700000000",
            &good,
            b"{}"
        ));
        assert!(!verify_composio_webhook(
            &key,
            "msg_1",
            "1700000000",
            "",
            body
        ));
        assert!(!verify_composio_webhook(
            &key,
            "msg_1",
            "1700000000",
            "v2,abc",
            body
        ));
        let other = Secret::new(format!(
            "whsec_{}",
            base64::engine::general_purpose::STANDARD.encode("other")
        ));
        assert!(!verify_composio_webhook(
            &other,
            "msg_1",
            "1700000000",
            &good,
            body
        ));
    }

    #[test]
    fn the_timestamp_is_checked_against_when_connect_received_it() {
        let received = 1_700_000_000_000;
        // Queued for two days while the computer slept: still fine.
        assert!(webhook_timestamp_fits(
            "1700000100",
            received,
            received + 2 * 86_400_000
        ));
        assert!(!webhook_timestamp_fits("1700000301", received, received));
        assert!(!webhook_timestamp_fits("1699999699", received, received));
        assert!(!webhook_timestamp_fits(
            "1700000000",
            received,
            received + 8 * 86_400_000
        ));
        assert!(!webhook_timestamp_fits("soon", received, received));
    }

    #[test]
    fn extreme_times_are_refused_without_overflowing() {
        for (timestamp, received, now) in [
            ("9223372036854775", i64::MIN, 0),
            ("-9223372036854775", i64::MAX, i64::MAX),
            ("1700000000", i64::MIN, i64::MAX),
            ("1700000000", 1_700_000_000_000, i64::MIN),
        ] {
            assert!(!webhook_timestamp_fits(timestamp, received, now));
        }
    }

    #[test]
    fn payloads_are_read_for_their_trigger_account_and_data() {
        let event = parse_composio_event(
            br#"{"id":"e1","type":"composio.trigger.message","timestamp":"2026-12-07T10:00:00Z",
                "metadata":{"trigger_slug":"GMAIL_NEW_GMAIL_MESSAGE","trigger_id":"ti_1",
                "connected_account_id":"ca_1","user_id":"zh-c1","log_id":"log_1"},
                "data":{"subject":"Hi"}}"#,
        )
        .unwrap();
        assert_eq!(event.trigger_id.as_deref(), Some("ti_1"));
        assert_eq!(event.user_id.as_deref(), Some("zh-c1"));
        assert_eq!(event.connected_account_id.as_deref(), Some("ca_1"));
        assert_eq!(event.data["subject"], "Hi");

        let expired = parse_composio_event(
            br#"{"type":"composio.connected_account.expired","data":{"id":"ca_9","user_id":"zh-c1"}}"#,
        )
        .unwrap();
        assert_eq!(expired.connected_account_id.as_deref(), Some("ca_9"));
        assert_eq!(expired.user_id.as_deref(), Some("zh-c1"));
        assert_eq!(expired.trigger_id, None);

        assert!(parse_composio_event(b"not json").is_none());
        assert!(parse_composio_event(br#"{"data":{}}"#).is_none());
    }
}
