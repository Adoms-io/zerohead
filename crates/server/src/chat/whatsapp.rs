//! WhatsApp Cloud API client & signed webhook verification (`plan/35` §2.3, Milestone 5).
//!
//! Inbound events arrive through Connect's HPKE-sealed hook relay (`connect/PROTOCOL.md` §12),
//! are verified in constant time against the locally sealed Meta App Secret
//! (`X-Hub-Signature-256: sha256=<hex>`), deduplicated by `message.id`, and checked against the
//! paired `wa_id`. Outbound messages go directly from `zerohead serve` to the Graph API.

use std::time::Duration;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::chat::telegram::InlineButton;

pub(crate) const DEFAULT_WHATSAPP_BASE_URL: &str = "https://graph.facebook.com/v21.0";

/// RFC 2104 HMAC-SHA256 using `sha2::Sha256`.
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let digest = Sha256::digest(key);
        k[..32].copy_from_slice(&digest);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut result = [0u8; 32];
    result.copy_from_slice(&out);
    result
}

/// Computes `sha256=<lowercase hex>` for a Meta webhook body.
pub(crate) fn sign_whatsapp_body(app_secret: &str, raw_body: &[u8]) -> String {
    let mac = hmac_sha256(app_secret.as_bytes(), raw_body);
    let mut hex = String::with_capacity(7 + 64);
    hex.push_str("sha256=");
    for b in mac {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// Verifies `X-Hub-Signature-256` in constant time against the locally sealed Meta App Secret.
pub(crate) fn verify_whatsapp_signature(
    app_secret: &str,
    raw_body: &[u8],
    signature_header: &str,
) -> bool {
    let expected = sign_whatsapp_body(app_secret, raw_body);
    let a = expected.as_bytes();
    let b = signature_header.trim().as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WhatsappInbound {
    Text {
        message_id: String,
        wa_id: String,
        text: String,
        reply_to_id: Option<String>,
    },
    ButtonReply {
        message_id: String,
        wa_id: String,
        callback_token: String,
        reply_to_id: Option<String>,
    },
}

/// Parses inbound messages from a WhatsApp Cloud API webhook payload.
pub(crate) fn parse_whatsapp_webhook(raw_body: &[u8]) -> Vec<WhatsappInbound> {
    let Ok(val) = serde_json::from_slice::<Value>(raw_body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let Some(entries) = val.get("entry").and_then(Value::as_array) else {
        return out;
    };
    for entry in entries {
        let Some(changes) = entry.get("changes").and_then(Value::as_array) else {
            continue;
        };
        for change in changes {
            let Some(messages) = change
                .get("value")
                .and_then(|v| v.get("messages"))
                .and_then(Value::as_array)
            else {
                continue;
            };
            for msg in messages {
                let Some(message_id) = msg.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let Some(wa_id) = msg.get("from").and_then(Value::as_str) else {
                    continue;
                };
                let reply_to_id = msg
                    .get("context")
                    .and_then(|c| c.get("id"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                let kind = msg.get("type").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "text" => {
                        if let Some(body) = msg
                            .get("text")
                            .and_then(|t| t.get("body"))
                            .and_then(Value::as_str)
                        {
                            out.push(WhatsappInbound::Text {
                                message_id: message_id.to_owned(),
                                wa_id: wa_id.to_owned(),
                                text: body.to_owned(),
                                reply_to_id,
                            });
                        }
                    }
                    "interactive" => {
                        let interactive = msg.get("interactive");
                        let token = interactive
                            .and_then(|i| i.get("button_reply").or_else(|| i.get("list_reply")))
                            .and_then(|r| r.get("id"))
                            .and_then(Value::as_str);
                        if let Some(tok) = token {
                            out.push(WhatsappInbound::ButtonReply {
                                message_id: message_id.to_owned(),
                                wa_id: wa_id.to_owned(),
                                callback_token: tok.to_owned(),
                                reply_to_id,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

/// Returns `true` if `raw_body` looks like a WhatsApp Cloud API webhook envelope.
pub(crate) fn is_whatsapp_webhook(raw_body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(raw_body)
        .ok()
        .and_then(|v| {
            v.get("object")
                .and_then(Value::as_str)
                .map(|o| o == "whatsapp_business_account")
        })
        .unwrap_or(false)
}

#[derive(Clone)]
pub(crate) struct WhatsappClient {
    base_url: String,
    access_token: String,
    phone_number_id: String,
}

impl WhatsappClient {
    pub(crate) fn new(
        base_url: Option<&str>,
        access_token: String,
        phone_number_id: String,
    ) -> Self {
        Self {
            base_url: base_url
                .unwrap_or(DEFAULT_WHATSAPP_BASE_URL)
                .trim_end_matches('/')
                .to_owned(),
            access_token,
            phone_number_id,
        }
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .new_agent()
    }

    /// Sends a message to `to_wa_id` using interactive reply buttons (1..=3 buttons), an
    /// interactive list (4+ buttons), or plain text.
    pub(crate) fn send_message(
        &self,
        to_wa_id: &str,
        text: &str,
        buttons: &[InlineButton],
        reply_to_id: Option<&str>,
    ) -> Result<String, String> {
        let mut payload = if buttons.is_empty() {
            json!({
                "messaging_product": "whatsapp",
                "to": to_wa_id,
                "type": "text",
                "text": { "body": text }
            })
        } else if buttons.len() <= 3 {
            let btns: Vec<Value> = buttons
                .iter()
                .map(|b| {
                    json!({
                        "type": "reply",
                        "reply": {
                            "id": b.callback_data,
                            "title": b.label.chars().take(20).collect::<String>(),
                        }
                    })
                })
                .collect();
            json!({
                "messaging_product": "whatsapp",
                "to": to_wa_id,
                "type": "interactive",
                "interactive": {
                    "type": "button",
                    "body": { "text": text },
                    "action": { "buttons": btns }
                }
            })
        } else {
            let rows: Vec<Value> = buttons
                .iter()
                .take(10)
                .map(|b| {
                    json!({
                        "id": b.callback_data,
                        "title": b.label.chars().take(24).collect::<String>(),
                    })
                })
                .collect();
            json!({
                "messaging_product": "whatsapp",
                "to": to_wa_id,
                "type": "interactive",
                "interactive": {
                    "type": "list",
                    "body": { "text": text },
                    "action": {
                        "button": "Choose",
                        "sections": [{ "title": "Options", "rows": rows }]
                    }
                }
            })
        };
        if let Some(reply_id) = reply_to_id {
            payload["context"] = json!({ "message_id": reply_id });
        }
        let url = format!("{}/{}/messages", self.base_url, self.phone_number_id);
        let mut resp = Self::agent()
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.access_token))
            .header("Content-Type", "application/json")
            .send(serde_json::to_vec(&payload).map_err(|e| e.to_string())?)
            .map_err(|e| format!("WhatsApp send failed: {e}"))?;
        let status = resp.status().as_u16();
        let body = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("WhatsApp response unreadable: {e}"))?;
        if !(200..300).contains(&status) {
            return Err(format!("WhatsApp API returned HTTP {status}: {body}"));
        }
        let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        Ok(parsed
            .get("messages")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|m| m.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("wa-sent")
            .to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_verification_is_exact_and_rejects_tampering() {
        let secret = "meta-app-secret-test";
        let body = br#"{"object":"whatsapp_business_account","entry":[]}"#;
        let sig = sign_whatsapp_body(secret, body);
        assert!(sig.starts_with("sha256="));
        assert!(verify_whatsapp_signature(secret, body, &sig));
        assert!(!verify_whatsapp_signature(secret, b"tampered", &sig));
        assert!(!verify_whatsapp_signature("wrong-secret", body, &sig));
    }

    #[test]
    fn parses_text_and_interactive_replies() {
        let payload = json!({
            "object": "whatsapp_business_account",
            "entry": [{
                "changes": [{
                    "value": {
                        "messages": [
                            {
                                "id": "wamid.1",
                                "from": "15551234567",
                                "type": "text",
                                "text": { "body": "/pair ABCDE-FGHIJ" }
                            },
                            {
                                "id": "wamid.2",
                                "from": "15551234567",
                                "type": "interactive",
                                "context": { "id": "wamid.0" },
                                "interactive": {
                                    "type": "button_reply",
                                    "button_reply": { "id": "cb:tok123", "title": "Approve" }
                                }
                            }
                        ]
                    }
                }]
            }]
        });
        let raw = serde_json::to_vec(&payload).unwrap();
        assert!(is_whatsapp_webhook(&raw));
        let msgs = parse_whatsapp_webhook(&raw);
        assert_eq!(msgs.len(), 2);
        assert_eq!(
            msgs[0],
            WhatsappInbound::Text {
                message_id: "wamid.1".into(),
                wa_id: "15551234567".into(),
                text: "/pair ABCDE-FGHIJ".into(),
                reply_to_id: None,
            }
        );
        assert_eq!(
            msgs[1],
            WhatsappInbound::ButtonReply {
                message_id: "wamid.2".into(),
                wa_id: "15551234567".into(),
                callback_token: "cb:tok123".into(),
                reply_to_id: Some("wamid.0".into()),
            }
        );
    }
}
