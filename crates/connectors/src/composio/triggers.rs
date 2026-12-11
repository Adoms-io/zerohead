//! Composio triggers (`plan/11` §6): trigger types, trigger instances, the project's webhook
//! subscription, the check of a webhook's signature and the reading of its payload.
//!
//! **Assumed shapes.** Every Composio address, field and header below was taken from Composio's
//! documentation as read on 2026-12-07 (`plan/11` §2) and has not been checked against the real
//! service (no test may reach it). They are kept in this one module so that a real smoke test
//! that finds a difference changes this file only:
//!
//! - `GET /api/v3/triggers_types?toolkit_slugs=<slug>` → `{items: [{slug, name, description,
//!   config}]}`, `config` being either a JSON Schema (`{type: "object", properties, required}`)
//!   or a flat map of field definitions (`{field: {type, required, ...}}`).
//! - `POST /api/v3/trigger_instances/{slug}/upsert` with
//!   `{connected_account_id, user_id?, trigger_config}` → `{trigger_id}` (or `{id}`).
//! - `PATCH /api/v3/trigger_instances/manage/{id}` with `{status: "enable" | "disable"}`.
//! - `DELETE /api/v3/trigger_instances/manage/{id}` (a 404 is "already gone").
//! - `POST /api/v3/webhook_subscriptions` with `{webhook_url, version: "V3", enabled_events}`
//!   → `{id, secret}`; `GET /api/v3/webhook_subscriptions`; `DELETE /api/v3/webhook_subscriptions/{id}`.
//! - Webhooks carry `webhook-id`, `webhook-timestamp` (seconds) and `webhook-signature`
//!   (`v1,<base64 HMAC-SHA256 of "id.timestamp.body">`, several separated by spaces). Composio's
//!   SDK signs using the raw UTF-8 secret string (including `whsec_`); we also accept Standard
//!   Webhooks base64-decoded `whsec_` keys.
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
        let toolkit_slug = toolkit.trim().to_ascii_lowercase();
        url.query_pairs_mut()
            .append_pair("toolkit_slugs", &toolkit_slug)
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
                    config: normalize_trigger_config_schema(&raw["config"]),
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
        user_id: Option<&str>,
        config: &Value,
        cancel: &CancellationToken,
    ) -> Result<String, Failure> {
        let url = self.url(
            &["api", "v3", "trigger_instances", slug, "upsert"],
            Stage::Connect,
        )?;
        let redactor = Redactor::new([api_key]);
        let mut payload = json!({
            "connected_account_id": connected_account_id,
            "trigger_config": config,
        });
        if let Some(uid) = user_id.map(str::trim).filter(|u| !u.is_empty()) {
            payload["user_id"] = Value::String(uid.to_owned());
        }
        let body = self
            .post_json(
                url.as_str(),
                api_key,
                &payload,
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await?;
        [
            &body["trigger_id"],
            &body["id"],
            &body["data"]["trigger_id"],
            &body["data"]["id"],
        ]
        .into_iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .find(|id| !id.is_empty())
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
    ///
    /// Composio allows one webhook subscription per project; only when creating one fails with an
    /// explicit duplicate/already-exists error do we list and remove existing subscription(s) and
    /// retry once so this computer receives a fresh verified signing secret without risking
    /// deleting a working subscription on an unrelated 400 validation error.
    pub async fn create_webhook_subscription(
        &self,
        api_key: &Secret,
        webhook_url: &str,
        cancel: &CancellationToken,
    ) -> Result<ComposioWebhookSubscription, Failure> {
        let url = self.url(&["api", "v3", "webhook_subscriptions"], Stage::Connect)?;
        // The address and its trailing hook token segment are both secret: never shown, even if
        // Composio quotes only the path or token.
        let address = Secret::new(webhook_url);
        let token_secret = webhook_url
            .split('?')
            .next()
            .and_then(|path| path.trim_end_matches('/').rsplit('/').next())
            .filter(|seg| !seg.is_empty())
            .map(Secret::new);
        let redactor = match token_secret.as_ref() {
            Some(tok) => Redactor::new([api_key, &address, tok]),
            None => Redactor::new([api_key, &address]),
        };
        let payload = json!({
            "webhook_url": webhook_url,
            "version": "V3",
            "enabled_events": [COMPOSIO_TRIGGER_EVENT, COMPOSIO_ACCOUNT_EXPIRED_EVENT],
        });
        let body = match self
            .post_json(
                url.as_str(),
                api_key,
                &payload,
                Stage::Connect,
                self.limits.connect_timeout,
                &redactor,
                cancel,
            )
            .await
        {
            Ok(body) => body,
            Err(first_err) if is_duplicate_subscription_error(&first_err) => {
                // Only replace an existing subscription when Composio explicitly indicates one
                // already exists; propagate cancellation/auth/delete failures instead of swallowing.
                let existing = self
                    .list_webhook_subscription_ids(api_key, &redactor, cancel)
                    .await?;
                if existing.is_empty() {
                    return Err(first_err);
                }
                for existing_id in existing {
                    self.delete_webhook_subscription(api_key, &existing_id, cancel)
                        .await?;
                }
                self.post_json(
                    url.as_str(),
                    api_key,
                    &payload,
                    Stage::Connect,
                    self.limits.connect_timeout,
                    &redactor,
                    cancel,
                )
                .await?
            }
            Err(err) => return Err(err),
        };
        let id = [&body["id"], &body["data"]["id"]]
            .into_iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|id| !id.is_empty());
        let secret = [&body["secret"], &body["data"]["secret"]]
            .into_iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|s| !s.is_empty());
        match (id, secret) {
            (Some(id), Some(secret)) => Ok(ComposioWebhookSubscription {
                id: id.to_owned(),
                secret: Secret::new(secret),
            }),
            _ => Err(Failure::protocol(Stage::Connect, COMPOSIO_UNREACHABLE_MSG)),
        }
    }

    async fn list_webhook_subscription_ids(
        &self,
        api_key: &Secret,
        redactor: &Redactor,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>, Failure> {
        let url = self.url(&["api", "v3", "webhook_subscriptions"], Stage::Connect)?;
        let body = self
            .get_json(
                url.as_str(),
                api_key,
                Stage::Connect,
                self.limits.connect_timeout,
                redactor,
                cancel,
            )
            .await?;
        let mut ids = Vec::new();
        let collect_from = |arr: &[Value], out: &mut Vec<String>| {
            for item in arr {
                if let Some(id) = item["id"].as_str().map(str::trim).filter(|s| !s.is_empty())
                    && !out.iter().any(|existing| existing == id)
                {
                    out.push(id.to_owned());
                }
            }
        };
        if let Some(items) = body["items"].as_array() {
            collect_from(items, &mut ids);
        } else if let Some(items) = body["data"]["items"].as_array() {
            collect_from(items, &mut ids);
        } else if let Some(items) = body["data"].as_array() {
            collect_from(items, &mut ids);
        } else if let Some(items) = body["subscriptions"].as_array() {
            collect_from(items, &mut ids);
        } else if let Some(items) = body["webhook_subscriptions"].as_array() {
            collect_from(items, &mut ids);
        } else if let Some(items) = body.as_array() {
            collect_from(items, &mut ids);
        } else if let Some(id) = [&body["id"], &body["data"]["id"]]
            .into_iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|s| !s.is_empty())
        {
            ids.push(id.to_owned());
        }
        Ok(ids)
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
///
/// Composio's official SDKs sign `{webhook-id}.{webhook-timestamp}.{body}` with the raw UTF-8
/// secret string (including any `whsec_` prefix). Standard Webhooks strips `whsec_` and
/// base64-decodes the remainder. We accept either derivation of the stored secret so both live
/// Composio deliveries and Standard Webhooks-compliant test payloads verify.
pub fn verify_composio_webhook(
    secret: &Secret,
    webhook_id: &str,
    timestamp: &str,
    signatures: &str,
    body: &[u8],
) -> bool {
    let raw = secret.expose();
    if raw.is_empty() {
        return false;
    }
    let mut signed = Vec::with_capacity(webhook_id.len() + timestamp.len() + body.len() + 2);
    signed.extend_from_slice(webhook_id.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(timestamp.as_bytes());
    signed.push(b'.');
    signed.extend_from_slice(body);

    let raw_key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, raw.as_bytes());
    let decoded_bytes = raw
        .strip_prefix("whsec_")
        .and_then(|encoded| {
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .ok()
        })
        .filter(|bytes| !bytes.is_empty())
        .map(zeroize::Zeroizing::new);
    let decoded_key = decoded_bytes
        .as_deref()
        .map(|bytes| ring::hmac::Key::new(ring::hmac::HMAC_SHA256, bytes));

    signatures.split_whitespace().any(|one| {
        let Some(encoded) = one.strip_prefix("v1,") else {
            return false;
        };
        let Ok(tag) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
            return false;
        };
        ring::hmac::verify(&raw_key, &signed, &tag).is_ok()
            || decoded_key
                .as_ref()
                .is_some_and(|key| ring::hmac::verify(key, &signed, &tag).is_ok())
    })
}

/// Signs a webhook as Composio's SDK does (HMAC-SHA256 with the raw UTF-8 secret), for the
/// stand-in and tests.
#[cfg(feature = "test-support")]
pub fn sign_composio_webhook(
    secret: &str,
    webhook_id: &str,
    timestamp: &str,
    body: &[u8],
) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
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
            .or_else(|| field(&metadata["connection_id"]))
    } else {
        field(&metadata["connected_account_id"])
            .or_else(|| field(&metadata["connection_id"]))
            .or_else(|| field(&data["connected_account_id"]))
    };
    Some(ComposioEvent {
        trigger_id: field(&metadata["trigger_id"])
            .or_else(|| field(&metadata["nano_id"]))
            .or_else(|| field(&payload["trigger_id"])),
        trigger_slug: field(&metadata["trigger_slug"]).or_else(|| field(&payload["trigger_slug"])),
        user_id: field(&metadata["user_id"])
            .or_else(|| field(&data["user_id"]))
            .or_else(|| field(&payload["user_id"])),
        connected_account_id,
        event_type,
        data,
        payload,
    })
}

/// Whether a `POST /api/v3/webhook_subscriptions` failure explicitly indicates a duplicate or
/// already-existing project webhook subscription (safe to replace), rather than an unrelated
/// validation error (such as an invalid URL or event list).
fn is_duplicate_subscription_error(failure: &Failure) -> bool {
    if failure.kind != crate::upstream::FailureKind::Protocol {
        return false;
    }
    let detail = failure.detail.to_ascii_lowercase();
    detail.contains("http 409")
        || detail.contains("already exists")
        || detail.contains("duplicate")
        || detail.contains("one webhook")
        || detail.contains("subscription exists")
}

/// Normalizes a trigger type's `config` field into a JSON Schema object (`type: "object"`,
/// `properties`, `required`). Composio v3 returns either a JSON Schema object or a flat map of
/// `{field_name: {type, required, description, default, ...}}`.
fn normalize_trigger_config_schema(raw: &Value) -> Value {
    const JSON_SCHEMA_META_KEYS: &[&str] = &[
        "additionalProperties",
        "items",
        "patternProperties",
        "$defs",
        "definitions",
    ];
    let is_field_def = |v: &Value| {
        v.as_object().is_some_and(|field| {
            field.get("type").is_some_and(Value::is_string)
                || field.get("description").is_some_and(Value::is_string)
                || field.get("title").is_some_and(Value::is_string)
                || field.contains_key("default")
                || field.get("required").is_some_and(Value::is_boolean)
                || field.get("enum").is_some_and(Value::is_array)
                || field.get("options").is_some_and(Value::is_array)
        })
    };

    let Some(obj) = raw.as_object() else {
        return json!({"type": "object", "properties": {}});
    };
    if obj.is_empty() {
        return json!({"type": "object", "properties": {}});
    }
    // Treat as standard JSON Schema when `properties` is an object AND either `type: "object"`
    // is declared or `properties` is not itself a flat field definition alongside other fields.
    if let Some(props) = obj.get("properties").and_then(Value::as_object) {
        let is_schema_object = obj.get("type").and_then(Value::as_str) == Some("object")
            || !is_field_def(&Value::Object(props.clone()));
        if is_schema_object {
            return raw.clone();
        }
    }
    // Do not misclassify `properties`-less JSON Schema meta-objects (`additionalProperties`,
    // `items`, `$defs`, ...) as flat trigger config fields.
    if obj
        .keys()
        .all(|k| JSON_SCHEMA_META_KEYS.contains(&k.as_str()))
        || obj.get("type").is_some_and(Value::is_string)
    {
        return raw.clone();
    }
    let looks_like_flat_fields = obj.values().all(is_field_def);
    if !looks_like_flat_fields {
        return raw.clone();
    }
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    for (name, def) in obj {
        if let Some(field) = def.as_object() {
            let mut clean = field.clone();
            if field.get("required").and_then(Value::as_bool) == Some(true) {
                required.push(Value::String(name.clone()));
            }
            // Only strip boolean `required` flags from flat field definitions; keep JSON Schema
            // `required: [...]` arrays intact on nested object properties.
            if clean.get("required").is_some_and(Value::is_boolean) {
                clean.remove("required");
            }
            properties.insert(name.clone(), Value::Object(clean));
        }
    }
    let mut schema = serde_json::Map::new();
    schema.insert("type".into(), Value::String("object".into()));
    schema.insert("properties".into(), Value::Object(properties));
    if !required.is_empty() {
        schema.insert("required".into(), Value::Array(required));
    }
    Value::Object(schema)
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

    #[test]
    fn composio_raw_utf8_whsec_signatures_verify_even_when_not_base64() {
        let secret = "whsec_not-base64_composio-secret-key!";
        let body = br#"{"type":"composio.trigger.message","metadata":{"trigger_id":"ti_1"}}"#;
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret.as_bytes());
        let mut signed = b"msg_raw.1700000000.".to_vec();
        signed.extend_from_slice(body);
        let sig = format!(
            "v1,{}",
            base64::engine::general_purpose::STANDARD.encode(ring::hmac::sign(&key, &signed))
        );
        assert!(verify_composio_webhook(
            &Secret::new(secret),
            "msg_raw",
            "1700000000",
            &sig,
            body
        ));
        assert!(!verify_composio_webhook(
            &Secret::new("whsec_wrong-key!"),
            "msg_raw",
            "1700000000",
            &sig,
            body
        ));
    }

    #[test]
    fn flat_trigger_config_map_is_normalized_to_json_schema() {
        let flat = json!({
            "channel_id": {"type": "string", "required": true, "description": "Slack channel"},
            "interval": {"type": "integer", "default": 5},
            "filter": {"type": "object", "required": ["tag"]}
        });
        let normalized = normalize_trigger_config_schema(&flat);
        assert_eq!(normalized["type"], "object");
        assert_eq!(normalized["required"], json!(["channel_id"]));
        assert_eq!(normalized["properties"]["channel_id"]["type"], "string");
        assert!(
            normalized["properties"]["channel_id"]
                .get("required")
                .is_none()
        );
        assert_eq!(normalized["properties"]["interval"]["default"], 5);
        assert_eq!(
            normalized["properties"]["filter"]["required"],
            json!(["tag"])
        );

        // A flat map with a field literally named "properties" is normalized, not misparsed.
        let named_props = json!({
            "properties": {"type": "array", "title": "Properties"},
            "database_id": {"type": "string", "required": true}
        });
        let normalized_props = normalize_trigger_config_schema(&named_props);
        assert_eq!(normalized_props["type"], "object");
        assert_eq!(normalized_props["required"], json!(["database_id"]));
        assert_eq!(
            normalized_props["properties"]["properties"]["type"],
            "array"
        );
        assert_eq!(
            normalized_props["properties"]["database_id"]["type"],
            "string"
        );

        // A properties-less JSON Schema meta-object is not misclassified as flat fields.
        let meta_only = json!({"additionalProperties": {"type": "string"}});
        assert_eq!(normalize_trigger_config_schema(&meta_only), meta_only);
    }
}
