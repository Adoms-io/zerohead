//! Sealing and opening chat-bridge secrets under `<data dir>/connector.key` (`plan/35` §5.1).
//!
//! Secrets are extracted from raw JSON before normal parameter deserialization, zeroized on drop,
//! sealed with a platform-specific AAD context, and never logged or returned to any client.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zerohead_connectors::{Secret, SecretKey, VaultError, open_zeroizing, seal};
use zerohead_core::{ChatPlatform, RpcError};
use zeroize::Zeroizing;

use crate::rpc::Outcome;

/// Telegram sealed credential bundle.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct TelegramSecrets {
    pub bot_token: String,
}

impl std::fmt::Debug for TelegramSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TelegramSecrets([redacted])")
    }
}

/// Slack Socket Mode sealed credential bundle.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SlackSecrets {
    pub app_token: String,
    pub bot_token: String,
}

impl std::fmt::Debug for SlackSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SlackSecrets([redacted])")
    }
}

/// WhatsApp Cloud API sealed credential bundle.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WhatsappSecrets {
    pub access_token: String,
    pub phone_number_id: String,
    pub app_secret: String,
    pub verify_token: String,
}

impl std::fmt::Debug for WhatsappSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WhatsappSecrets([redacted])")
    }
}

const VOICE_KEY_CONTEXT: [&str; 3] = ["instance", "chat_bridge", "transcription_key"];

fn platform_context(platform: ChatPlatform) -> [&'static str; 4] {
    ["instance", "chat_bridge", platform.as_str(), "secrets"]
}

pub(crate) fn seal_json<T: Serialize>(
    key: &SecretKey,
    platform: ChatPlatform,
    value: &T,
) -> Result<String, VaultError> {
    let json = Zeroizing::new(serde_json::to_string(value).map_err(|_| VaultError::CannotSeal)?);
    let secret = Secret::new(json.as_str());
    seal(key, &platform_context(platform), &secret)
}

pub(crate) fn open_json<T: for<'de> Deserialize<'de>>(
    key: &SecretKey,
    platform: ChatPlatform,
    sealed: &str,
) -> Result<T, VaultError> {
    let plain = open_zeroizing(key, &platform_context(platform), sealed)?;
    serde_json::from_str(&plain).map_err(|_| VaultError::CannotOpen)
}

pub(crate) fn seal_voice_key(key: &SecretKey, api_key: &Secret) -> Result<String, VaultError> {
    seal(key, &VOICE_KEY_CONTEXT, api_key)
}

pub(crate) fn open_voice_key(
    key: &SecretKey,
    sealed: &str,
) -> Result<Zeroizing<String>, VaultError> {
    open_zeroizing(key, &VOICE_KEY_CONTEXT, sealed)
}

/// Removes an optional string secret field from a raw JSON object before normal deserialization.
pub(crate) fn take_secret_field(
    raw: &mut Value,
    field: &str,
) -> Outcome<Option<Zeroizing<String>>> {
    let Some(map) = raw.as_object_mut() else {
        return Ok(None);
    };
    let Some(value) = map.remove(field) else {
        return Ok(None);
    };
    match value {
        Value::Null => Ok(None),
        Value::String(s) => {
            let trimmed = s.trim().to_owned();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(Zeroizing::new(trimmed)))
            }
        }
        _ => Err(RpcError::invalid(format!("`{field}` must be a string")).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_round_trip_and_bind_to_platform() {
        let key = SecretKey::generate();
        let tg = TelegramSecrets {
            bot_token: "123456:secret-token-value".into(),
        };
        let sealed = seal_json(&key, ChatPlatform::Telegram, &tg).unwrap();
        assert!(!sealed.contains("secret-token-value"));
        let opened: TelegramSecrets = open_json(&key, ChatPlatform::Telegram, &sealed).unwrap();
        assert_eq!(opened.bot_token, tg.bot_token);
        // Wrong platform context fails.
        assert!(open_json::<TelegramSecrets>(&key, ChatPlatform::Slack, &sealed).is_err());
        // Debug never prints secret.
        assert!(!format!("{tg:?}").contains("secret-token-value"));
    }
}
