//! Telegram Bot API client and long-polling loop (`plan/35` §2.1, Milestones 1–2).
//!
//! Uses outbound HTTPS long-polling (`getUpdates`) with zero inbound ports and zero Connect link.
//! In tests, `base_url` points at a loopback stand-in server so real Telegram is never contacted.

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

pub(crate) const DEFAULT_TELEGRAM_BASE_URL: &str = "https://api.telegram.org";

#[derive(Debug, Clone)]
pub(crate) struct InlineButton {
    pub label: String,
    pub callback_data: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TelegramUser {
    pub id: i64,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub first_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TelegramChat {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TelegramVoice {
    pub file_id: String,
    #[serde(default)]
    pub duration: Option<u32>,
    #[serde(default)]
    pub file_size: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TelegramReplyRef {
    pub message_id: i64,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TelegramMessage {
    pub message_id: i64,
    pub chat: TelegramChat,
    #[serde(default)]
    pub from: Option<TelegramUser>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub reply_to_message: Option<TelegramReplyRef>,
    #[serde(default)]
    pub voice: Option<TelegramVoice>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TelegramCallbackQuery {
    pub id: String,
    pub from: TelegramUser,
    #[serde(default)]
    pub message: Option<TelegramMessage>,
    #[serde(default)]
    pub data: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TelegramUpdate {
    pub update_id: i64,
    #[serde(default)]
    pub message: Option<TelegramMessage>,
    #[serde(default)]
    pub callback_query: Option<TelegramCallbackQuery>,
}

#[derive(Debug, Deserialize)]
struct TgEnvelope<T> {
    ok: bool,
    result: Option<T>,
    description: Option<String>,
}

#[derive(Clone)]
pub(crate) struct TelegramClient {
    base_url: String,
    token: String,
}

impl TelegramClient {
    pub(crate) fn new(base_url: Option<&str>, token: String) -> Self {
        let base = base_url
            .unwrap_or(DEFAULT_TELEGRAM_BASE_URL)
            .trim_end_matches('/')
            .to_owned();
        Self {
            base_url: base,
            token,
        }
    }

    fn endpoint(&self, method: &str) -> String {
        format!("{}/bot{}/{}", self.base_url, self.token, method)
    }

    fn agent(timeout_s: u64) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(timeout_s)))
            .http_status_as_error(false)
            .build()
            .new_agent()
    }

    fn post_json<T: for<'de> Deserialize<'de>>(
        &self,
        method: &str,
        body: &Value,
        timeout_s: u64,
    ) -> Result<T, String> {
        let mut resp = Self::agent(timeout_s)
            .post(&self.endpoint(method))
            .header("Content-Type", "application/json")
            .send(serde_json::to_vec(body).map_err(|e| e.to_string())?)
            .map_err(|e| format!("Telegram {method} request failed: {e}"))?;
        let status = resp.status().as_u16();
        let text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("Telegram {method} unreadable body: {e}"))?;
        let env: TgEnvelope<T> = serde_json::from_str(&text)
            .map_err(|e| format!("Telegram {method} invalid JSON (HTTP {status}): {e}"))?;
        if env.ok
            && let Some(result) = env.result
        {
            return Ok(result);
        }
        Err(env
            .description
            .unwrap_or_else(|| format!("Telegram {method} failed (HTTP {status})")))
    }

    /// `GET /getMe` — verifies the bot token and returns `@username` (or first name).
    pub(crate) fn get_me(&self) -> Result<String, String> {
        let user: TelegramUser = self.post_json("getMe", &json!({}), 15)?;
        if let Some(u) = user.username.filter(|s| !s.is_empty()) {
            Ok(format!("@{u}"))
        } else {
            Ok(user
                .first_name
                .unwrap_or_else(|| format!("bot:{}", user.id)))
        }
    }

    /// `POST /deleteWebhook` with `drop_pending_updates: false`.
    pub(crate) fn delete_webhook(&self) -> Result<(), String> {
        let _: bool = self.post_json(
            "deleteWebhook",
            &json!({ "drop_pending_updates": false }),
            15,
        )?;
        Ok(())
    }

    /// `POST /getUpdates` long-poll.
    pub(crate) fn get_updates(
        &self,
        offset: Option<i64>,
        timeout_s: u64,
    ) -> Result<Vec<TelegramUpdate>, String> {
        let mut payload = json!({
            "timeout": timeout_s,
            "allowed_updates": ["message", "callback_query"],
        });
        if let Some(off) = offset {
            payload["offset"] = json!(off);
        }
        self.post_json("getUpdates", &payload, timeout_s.saturating_add(15))
    }

    /// `POST /sendMessage` — returns the sent `message_id` as a string.
    pub(crate) fn send_message(
        &self,
        chat_id: &str,
        text: &str,
        buttons: &[InlineButton],
        reply_to_message_id: Option<&str>,
    ) -> Result<String, String> {
        let mut payload = json!({
            "chat_id": chat_id,
            "text": text,
        });
        if !buttons.is_empty() {
            let rows: Vec<Value> = buttons
                .chunks(2)
                .map(|row| {
                    Value::Array(
                        row.iter()
                            .map(|b| {
                                json!({
                                    "text": b.label,
                                    "callback_data": b.callback_data,
                                })
                            })
                            .collect(),
                    )
                })
                .collect();
            payload["reply_markup"] = json!({ "inline_keyboard": rows });
        }
        if let Some(reply_id) = reply_to_message_id
            && let Ok(num) = reply_id.parse::<i64>()
        {
            payload["reply_parameters"] = json!({ "message_id": num });
        }
        let sent: TelegramMessage = self.post_json("sendMessage", &payload, 20)?;
        Ok(sent.message_id.to_string())
    }

    /// `POST /editMessageText` — updates a bridged message in place and strips inline buttons.
    pub(crate) fn edit_message(
        &self,
        chat_id: &str,
        message_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let msg_id = message_id
            .parse::<i64>()
            .map_err(|_| format!("invalid Telegram message_id `{message_id}`"))?;
        let payload = json!({
            "chat_id": chat_id,
            "message_id": msg_id,
            "text": text,
            "reply_markup": { "inline_keyboard": [] },
        });
        let _: Value = self.post_json("editMessageText", &payload, 20)?;
        Ok(())
    }

    /// `POST /answerCallbackQuery` — acknowledges a button tap.
    pub(crate) fn answer_callback_query(
        &self,
        callback_query_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let payload = json!({
            "callback_query_id": callback_query_id,
            "text": text,
        });
        let _: bool = self.post_json("answerCallbackQuery", &payload, 15)?;
        Ok(())
    }

    /// Downloads a voice note via `getFile` + `/file/bot<token>/<file_path>`, enforcing `max_bytes`.
    pub(crate) fn download_file(&self, file_id: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
        #[derive(Deserialize)]
        struct TgFile {
            file_path: Option<String>,
            file_size: Option<usize>,
        }
        let info: TgFile = self.post_json("getFile", &json!({ "file_id": file_id }), 15)?;
        if info.file_size.is_some_and(|n| n > max_bytes) {
            return Err("voice note exceeds 10 MiB limit".into());
        }
        let file_path = info
            .file_path
            .ok_or_else(|| "Telegram did not return a file_path".to_owned())?;
        let url = format!("{}/file/bot{}/{}", self.base_url, self.token, file_path);
        let mut resp = Self::agent(30)
            .get(&url)
            .call()
            .map_err(|e| format!("Telegram file download failed: {e}"))?;
        if !(200..300).contains(&resp.status().as_u16()) {
            return Err(format!(
                "Telegram file download returned HTTP {}",
                resp.status().as_u16()
            ));
        }
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(max_bytes as u64 + 1)
            .read_to_vec()
            .map_err(|e| format!("Telegram file read failed: {e}"))?;
        if bytes.len() > max_bytes {
            return Err("voice note exceeds 10 MiB limit".into());
        }
        Ok(bytes)
    }
}
