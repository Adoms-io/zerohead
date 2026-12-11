//! Slack Socket Mode & Web API client (`plan/35` §2.2, Milestone 4).
//!
//! Uses outbound-only WebSocket (Socket Mode via `apps.connections.open`) and outbound HTTPS
//! (`chat.postMessage`, `chat.update`, `auth.test`) with zero public ports.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::chat::telegram::InlineButton;

pub(crate) const DEFAULT_SLACK_BASE_URL: &str = "https://slack.com/api";

/// One-click Slack App Manifest offered in Settings and docs.
#[cfg(test)]
pub(crate) const SLACK_APP_MANIFEST: &str = r#"{
  "display_information": {
    "name": "zerohead",
    "description": "Private bridge to your local zerohead instance"
  },
  "features": {
    "bot_user": {
      "display_name": "zerohead",
      "always_online": true
    }
  },
  "oauth_config": {
    "scopes": {
      "bot": ["im:history", "im:read", "im:write", "chat:write"]
    }
  },
  "settings": {
    "event_subscriptions": {
      "bot_events": ["message.im"]
    },
    "interactivity": {
      "is_enabled": true
    },
    "socket_mode_enabled": true
  }
}"#;

#[derive(Clone)]
pub(crate) struct SlackClient {
    base_url: String,
    app_token: String,
    bot_token: String,
}

#[derive(Debug, Deserialize)]
struct SlackBaseResp {
    ok: bool,
    #[serde(default)]
    error: Option<String>,
}

impl SlackClient {
    pub(crate) fn new(base_url: Option<&str>, app_token: String, bot_token: String) -> Self {
        Self {
            base_url: base_url
                .unwrap_or(DEFAULT_SLACK_BASE_URL)
                .trim_end_matches('/')
                .to_owned(),
            app_token,
            bot_token,
        }
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .new_agent()
    }

    fn post(&self, method: &str, token: &str, body: &Value) -> Result<Value, String> {
        let url = format!("{}/{}", self.base_url, method);
        let mut resp = Self::agent()
            .post(&url)
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json; charset=utf-8")
            .send(serde_json::to_vec(body).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Slack {method} request failed: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Slack {method} unreadable response: {e}"))?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|e| format!("Slack {method} invalid JSON (HTTP {status}): {e}"))?;
        let base: SlackBaseResp = serde_json::from_value(value.clone()).unwrap_or(SlackBaseResp {
            ok: false,
            error: Some(format!("HTTP {status}")),
        });
        if base.ok {
            Ok(value)
        } else {
            Err(base
                .error
                .unwrap_or_else(|| format!("Slack {method} failed (HTTP {status})")))
        }
    }

    /// Verifies the bot token (`auth.test`) and returns a readable bot label (`@bot (Team)`).
    pub(crate) fn auth_test(&self) -> Result<String, String> {
        let resp = self.post("auth.test", &self.bot_token, &json!({}))?;
        let user = resp
            .get("user")
            .and_then(Value::as_str)
            .unwrap_or("zerohead");
        let team = resp.get("team").and_then(Value::as_str).unwrap_or("Slack");
        Ok(format!("@{user} ({team})"))
    }

    /// Requests a Socket Mode WebSocket URL using the app-level token (`xapp-...`).
    pub(crate) fn open_socket_url(&self) -> Result<String, String> {
        let resp = self.post("apps.connections.open", &self.app_token, &json!({}))?;
        resp.get("url")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "Slack apps.connections.open returned no url".to_owned())
    }

    /// Posts a message (optionally with Block Kit buttons and/or thread_ts) and returns its `ts`.
    pub(crate) fn post_message(
        &self,
        channel: &str,
        text: &str,
        buttons: &[InlineButton],
        thread_ts: Option<&str>,
    ) -> Result<String, String> {
        let mut payload = json!({
            "channel": channel,
            "text": text,
        });
        if let Some(ts) = thread_ts {
            payload["thread_ts"] = json!(ts);
        }
        if !buttons.is_empty() {
            payload["blocks"] = build_button_blocks(text, buttons);
        }
        let resp = self.post("chat.postMessage", &self.bot_token, &payload)?;
        resp.get("ts")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| "Slack chat.postMessage returned no ts".to_owned())
    }

    /// Updates a message in place and strips interactive buttons.
    pub(crate) fn update_message(&self, channel: &str, ts: &str, text: &str) -> Result<(), String> {
        let payload = json!({
            "channel": channel,
            "ts": ts,
            "text": text,
            "blocks": [{
                "type": "section",
                "text": { "type": "mrkdwn", "text": text }
            }]
        });
        let _ = self.post("chat.update", &self.bot_token, &payload)?;
        Ok(())
    }
}

/// Builds Block Kit blocks for a message with interactive buttons, chunking into multiple
/// `actions` blocks of at most 5 elements each so Slack never rejects or truncates >5 buttons.
fn build_button_blocks(text: &str, buttons: &[InlineButton]) -> Value {
    let mut blocks = vec![json!({
        "type": "section",
        "text": { "type": "mrkdwn", "text": text }
    })];
    for chunk in buttons.chunks(5) {
        let elements: Vec<Value> = chunk
            .iter()
            .map(|b| {
                json!({
                    "type": "button",
                    "text": { "type": "plain_text", "text": b.label },
                    "action_id": b.callback_data,
                    "value": b.callback_data,
                })
            })
            .collect();
        blocks.push(json!({
            "type": "actions",
            "elements": elements
        }));
    }
    Value::Array(blocks)
}

/// Parsed inbound Slack Socket Mode envelope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SlackSocketEvent {
    /// Direct message (`channel_type == "im"`) from a human user.
    DirectMessage {
        envelope_id: String,
        channel_id: String,
        user_id: String,
        text: String,
        ts: String,
        thread_ts: Option<String>,
    },
    /// Block Kit button tap.
    BlockAction {
        envelope_id: String,
        channel_id: String,
        user_id: String,
        message_ts: String,
        callback_token: String,
    },
    /// Envelope that should simply be acknowledged and ignored (e.g. `hello`, bot echo, non-IM).
    Ignore { envelope_id: Option<String> },
}

/// Parses a raw Socket Mode JSON frame into a [`SlackSocketEvent`].
pub(crate) fn parse_socket_envelope(raw: &str) -> Option<SlackSocketEvent> {
    let val: Value = serde_json::from_str(raw).ok()?;
    let envelope_id = val
        .get("envelope_id")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let kind = val.get("type").and_then(Value::as_str).unwrap_or("");
    match kind {
        "events_api" => {
            let env_id = envelope_id?;
            let event = val.get("payload")?.get("event")?;
            if event.get("type").and_then(Value::as_str) != Some("message") {
                return Some(SlackSocketEvent::Ignore {
                    envelope_id: Some(env_id),
                });
            }
            // Enforce private DM only (`channel_type == "im"`), ignore bot echoes/subtypes.
            if event.get("channel_type").and_then(Value::as_str) != Some("im")
                || event.get("bot_id").is_some()
                || event.get("subtype").is_some()
            {
                return Some(SlackSocketEvent::Ignore {
                    envelope_id: Some(env_id),
                });
            }
            let channel_id = event.get("channel").and_then(Value::as_str)?.to_owned();
            let user_id = event.get("user").and_then(Value::as_str)?.to_owned();
            let text = event.get("text").and_then(Value::as_str)?.to_owned();
            let ts = event.get("ts").and_then(Value::as_str)?.to_owned();
            let thread_ts = event
                .get("thread_ts")
                .and_then(Value::as_str)
                .filter(|t| *t != ts)
                .map(ToOwned::to_owned);
            Some(SlackSocketEvent::DirectMessage {
                envelope_id: env_id,
                channel_id,
                user_id,
                text,
                ts,
                thread_ts,
            })
        }
        "interactive" => {
            let env_id = envelope_id?;
            let payload = val.get("payload")?;
            if payload.get("type").and_then(Value::as_str) != Some("block_actions") {
                return Some(SlackSocketEvent::Ignore {
                    envelope_id: Some(env_id),
                });
            }
            let channel_id = payload
                .get("channel")
                .and_then(|c| c.get("id"))
                .and_then(Value::as_str)?
                .to_owned();
            let user_id = payload
                .get("user")
                .and_then(|u| u.get("id"))
                .and_then(Value::as_str)?
                .to_owned();
            let message_ts = payload
                .get("message")
                .and_then(|m| m.get("ts"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let action = payload.get("actions")?.as_array()?.first()?;
            let callback_token = action
                .get("value")
                .or_else(|| action.get("action_id"))
                .and_then(Value::as_str)?
                .to_owned();
            Some(SlackSocketEvent::BlockAction {
                envelope_id: env_id,
                channel_id,
                user_id,
                message_ts,
                callback_token,
            })
        }
        _ => Some(SlackSocketEvent::Ignore { envelope_id }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_im_dm_and_drops_public_channel_messages() {
        let dm = json!({
            "envelope_id": "env-1",
            "type": "events_api",
            "payload": {
                "event": {
                    "type": "message",
                    "channel_type": "im",
                    "channel": "D123",
                    "user": "U456",
                    "text": "/status",
                    "ts": "1700.1"
                }
            }
        });
        assert_eq!(
            parse_socket_envelope(&dm.to_string()),
            Some(SlackSocketEvent::DirectMessage {
                envelope_id: "env-1".into(),
                channel_id: "D123".into(),
                user_id: "U456".into(),
                text: "/status".into(),
                ts: "1700.1".into(),
                thread_ts: None,
            })
        );

        let public_chan = json!({
            "envelope_id": "env-2",
            "type": "events_api",
            "payload": {
                "event": {
                    "type": "message",
                    "channel_type": "channel",
                    "channel": "C123",
                    "user": "U456",
                    "text": "hello",
                    "ts": "1700.2"
                }
            }
        });
        assert_eq!(
            parse_socket_envelope(&public_chan.to_string()),
            Some(SlackSocketEvent::Ignore {
                envelope_id: Some("env-2".into())
            })
        );
    }

    #[test]
    fn slack_manifest_is_valid_json_with_socket_mode() {
        let parsed: Value = serde_json::from_str(SLACK_APP_MANIFEST).unwrap();
        assert_eq!(parsed["settings"]["socket_mode_enabled"], true);
    }

    #[test]
    fn parses_block_actions_button_tap() {
        let frame = json!({
            "envelope_id": "env-3",
            "type": "interactive",
            "payload": {
                "type": "block_actions",
                "channel": { "id": "D123" },
                "user": { "id": "U456" },
                "message": { "ts": "1700.9" },
                "actions": [{ "action_id": "cb:abc", "value": "cb:abc" }]
            }
        });
        assert_eq!(
            parse_socket_envelope(&frame.to_string()),
            Some(SlackSocketEvent::BlockAction {
                envelope_id: "env-3".into(),
                channel_id: "D123".into(),
                user_id: "U456".into(),
                message_ts: "1700.9".into(),
                callback_token: "cb:abc".into(),
            })
        );
    }

    #[test]
    fn chunks_more_than_five_buttons_into_multiple_action_blocks() {
        let buttons: Vec<InlineButton> = (1..=6)
            .map(|i| InlineButton {
                label: format!("Agent {i}"),
                callback_data: format!("cb:agent{i}"),
            })
            .collect();
        let blocks = build_button_blocks("Pick an agent", &buttons);
        let arr = blocks.as_array().unwrap();
        assert_eq!(arr.len(), 3, "section + 2 actions blocks");
        assert_eq!(arr[1]["type"], "actions");
        assert_eq!(arr[1]["elements"].as_array().unwrap().len(), 5);
        assert_eq!(arr[2]["type"], "actions");
        assert_eq!(arr[2]["elements"].as_array().unwrap().len(), 1);
        assert_eq!(arr[2]["elements"][0]["value"], "cb:agent6");
    }
}
