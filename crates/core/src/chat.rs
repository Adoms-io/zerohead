//! Chat-app bridge (`plan/35`, API level 40): Telegram, Slack, and WhatsApp.
//!
//! No type returned to clients ever carries a bot token, Slack token, WhatsApp secret, or
//! transcription API key. Secrets are sent once in `chat.configure`, stripped before normal
//! deserialization, sealed under `<data dir>/connector.key`, and reported only as booleans.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::connectors::Credential;
use crate::ids::{AgentId, CompanyId};

/// Supported chat platforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatPlatform {
    Telegram,
    Slack,
    Whatsapp,
}

impl ChatPlatform {
    pub const ALL: [Self; 3] = [Self::Telegram, Self::Slack, Self::Whatsapp];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Slack => "slack",
            Self::Whatsapp => "whatsapp",
        }
    }

    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "telegram" => Some(Self::Telegram),
            "slack" => Some(Self::Slack),
            "whatsapp" => Some(Self::Whatsapp),
            _ => None,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Telegram => "Telegram",
            Self::Slack => "Slack",
            Self::Whatsapp => "WhatsApp",
        }
    }
}

/// Connection state of one chat platform channel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatConnectionState {
    #[default]
    Disconnected,
    AwaitingPair,
    Connected,
    Error,
}

/// Optional voice-note transcription mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatVoiceMode {
    #[default]
    Off,
    Local,
    Api,
}

/// Destination for transcribed chat voice notes when `voice_confirm_first` is off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ChatVoiceTarget {
    #[default]
    Task,
    Note,
    NoteAndTask,
}

/// A short-lived one-time pairing code shown to the owner once so they can send `/pair <CODE>`
/// in a private DM with their bot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatPairCode {
    pub platform: ChatPlatform,
    pub code: String,
    pub expires_at: i64,
}

/// Non-secret per-channel bridge preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ChatBridgeConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Active default company for plain-text task creation and `/inbox`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_company_id: Option<CompanyId>,
    /// Default intake agent for plain-text messages with no `@Agent` prefix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_agent_id: Option<AgentId>,
    /// When true, only company name, agent name, item kind, and 120-char title are sent.
    #[serde(default)]
    pub titles_only: bool,
    /// When true, standard approvals require a typed `APPROVE <code>` reply instead of one tap.
    #[serde(default)]
    pub confirm_approvals: bool,
    /// When true, `delete_agent` approvals can be confirmed by replying `DELETE <agent name>`.
    /// Otherwise they are web-app / TUI only. One-tap Approve is never offered for `delete_agent`.
    #[serde(default)]
    pub confirm_delete_by_reply: bool,
    /// Mirror `in_review` Inbox items (off by default to reduce noise).
    #[serde(default)]
    pub in_review_notify: bool,
    /// Hourly cap for tasks created from chat (clamped 1..=30, default 10).
    #[serde(default = "default_max_tasks_per_hour")]
    pub max_tasks_per_hour: u32,
    /// Optional voice-note transcription mode (off by default).
    #[serde(default)]
    pub voice_mode: ChatVoiceMode,
    /// When true (default), voice notes echo their transcript with Save note / Create task / Cancel buttons.
    #[serde(default = "default_true")]
    pub voice_confirm_first: bool,
    /// Destination for transcribed voice notes when `voice_confirm_first` is off.
    #[serde(default)]
    pub voice_target: ChatVoiceTarget,
    /// Local `whisper-cli` / `faster-whisper` binary path when `voice_mode == local`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whisper_path: Option<String>,
    /// Optional OpenAI-compatible transcription endpoint URL when `voice_mode == api`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_api_url: Option<String>,
    /// Optional WhatsApp Meta utility template name for waking outside the 24h window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whatsapp_template_name: Option<String>,
}

fn default_true() -> bool {
    true
}

fn default_max_tasks_per_hour() -> u32 {
    10
}

impl Default for ChatBridgeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_company_id: None,
            default_agent_id: None,
            titles_only: false,
            confirm_approvals: false,
            confirm_delete_by_reply: false,
            in_review_notify: false,
            max_tasks_per_hour: 10,
            voice_mode: ChatVoiceMode::Off,
            voice_confirm_first: true,
            voice_target: ChatVoiceTarget::Task,
            whisper_path: None,
            voice_api_url: None,
            whatsapp_template_name: None,
        }
    }
}

impl ChatBridgeConfig {
    pub fn clamp(&mut self) {
        self.max_tasks_per_hour = self.max_tasks_per_hour.clamp(1, 30);
        if let Some(path) = self.whisper_path.as_mut() {
            let trimmed = path.trim().to_owned();
            if trimmed.is_empty() {
                self.whisper_path = None;
            } else {
                *path = trimmed;
            }
        }
        if let Some(url) = self.voice_api_url.as_mut() {
            let trimmed = url.trim().to_owned();
            if trimmed.is_empty() {
                self.voice_api_url = None;
            } else {
                *url = trimmed;
            }
        }
        if let Some(name) = self.whatsapp_template_name.as_mut() {
            let trimmed = name.trim().to_owned();
            if trimmed.is_empty() {
                self.whatsapp_template_name = None;
            } else {
                *name = trimmed;
            }
        }
    }
}

/// Public status of one chat platform channel. Never contains secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ChatChannelStatus {
    pub platform: ChatPlatform,
    pub state: ChatConnectionState,
    pub token_set: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_label: Option<String>,
    pub paired: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing_expires_at: Option<i64>,
    pub config: ChatBridgeConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Connect-relayed webhook URL for WhatsApp when linked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_url: Option<String>,
    pub voice_api_key_set: bool,
}

impl ChatChannelStatus {
    pub fn disconnected(platform: ChatPlatform) -> Self {
        Self {
            platform,
            state: ChatConnectionState::Disconnected,
            token_set: false,
            bot_label: None,
            paired: false,
            paired_label: None,
            pairing_expires_at: None,
            config: ChatBridgeConfig::default(),
            last_connected_at: None,
            last_error: None,
            hook_url: None,
            voice_api_key_set: false,
        }
    }
}

/// `chat.status` result and `chat.changed` event payload.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatBridgeStatus {
    pub channels: Vec<ChatChannelStatus>,
}

/// `chat.configure` params. Secret fields are extracted and stripped before normal parsing,
/// verified against the platform, sealed with `connector.key`, and never returned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct ChatConfigureParams {
    pub platform: ChatPlatform,
    /// Telegram BotFather token or Slack bot token (`xoxb-…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_token: Option<Credential>,
    /// Slack Socket Mode app-level token (`xapp-…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_token: Option<Credential>,
    /// WhatsApp Cloud API access token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access_token: Option<Credential>,
    /// WhatsApp Cloud API Phone Number ID (non-secret identifier).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone_number_id: Option<String>,
    /// WhatsApp Meta App Secret for `X-Hub-Signature-256` verification.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_secret: Option<Credential>,
    /// WhatsApp webhook verify token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_token: Option<Credential>,
    /// Optional API key for cloud voice transcription (`voice_mode == api`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_api_key: Option<Credential>,
    /// Optional non-secret preferences to update alongside credentials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config: Option<ChatBridgeConfig>,
}

/// Params targeting a single platform (`chat.remove`, `chat.pair_start`, `chat.pair_cancel`,
/// `chat.unpair`, `chat.test`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatPlatformParams {
    pub platform: ChatPlatform,
}

/// `chat.pair_start` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatPairStartResult {
    pub pair: ChatPairCode,
    pub status: ChatBridgeStatus,
}

/// `chat.set_options` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatSetOptionsParams {
    pub platform: ChatPlatform,
    pub config: ChatBridgeConfig,
}

/// `chat.test` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ChatTestResult {
    pub ok: bool,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configure_params_redact_secrets_in_debug() {
        let secret = "123456:ABC-DEF1234ghIkl-zyx57W2v1u123ew11";
        let params = ChatConfigureParams {
            platform: ChatPlatform::Telegram,
            bot_token: Some(Credential::new(secret)),
            app_token: None,
            access_token: None,
            phone_number_id: None,
            app_secret: None,
            verify_token: None,
            voice_api_key: None,
            config: None,
        };
        let printed = format!("{params:?}");
        assert!(!printed.contains(secret));
    }

    #[test]
    fn config_clamps_hourly_limit() {
        let mut cfg = ChatBridgeConfig {
            max_tasks_per_hour: 999,
            ..Default::default()
        };
        cfg.clamp();
        assert_eq!(cfg.max_tasks_per_hour, 30);

        cfg.max_tasks_per_hour = 0;
        cfg.clamp();
        assert_eq!(cfg.max_tasks_per_hour, 1);
    }

    #[test]
    fn voice_target_serde_and_missing_field_default() {
        for (variant, expected) in [
            (ChatVoiceTarget::Task, "\"task\""),
            (ChatVoiceTarget::Note, "\"note\""),
            (ChatVoiceTarget::NoteAndTask, "\"note_and_task\""),
        ] {
            assert_eq!(serde_json::to_string(&variant).unwrap(), expected);
            assert_eq!(
                serde_json::from_str::<ChatVoiceTarget>(expected).unwrap(),
                variant
            );
        }
        let cfg: ChatBridgeConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(cfg.voice_target, ChatVoiceTarget::Task);
    }
}
