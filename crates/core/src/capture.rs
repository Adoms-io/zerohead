//! Shared install-level voice transcription and Quick Capture RPC types (API level 53).
//!
//! No type returned to clients ever carries a transcription API key. Keys are sent once in
//! `voice.configure`, stripped from raw JSON before deserialization, sealed under
//! `<data dir>/connector.key`, and reported only as `api_key_set: bool`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::chat::ChatVoiceMode;
use crate::connectors::Credential;
use crate::ids::{AgentId, CompanyId, TaskId};

/// Default (and currently only) API voice transcription provider.
pub const DEFAULT_VOICE_PROVIDER: &str = "openai_compatible";

/// Default chunk size (512 KiB) for `capture.audio_chunk` uploads.
pub const CAPTURE_AUDIO_CHUNK_BYTES: u32 = 524_288;

/// Install-level voice transcription mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum VoiceMode {
    #[default]
    Off,
    Local,
    Api,
}

impl VoiceMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Local => "local",
            Self::Api => "api",
        }
    }

    pub fn from_str_name(s: &str) -> Option<Self> {
        match s {
            "off" => Some(Self::Off),
            "local" => Some(Self::Local),
            "api" => Some(Self::Api),
            _ => None,
        }
    }
}

impl From<ChatVoiceMode> for VoiceMode {
    fn from(mode: ChatVoiceMode) -> Self {
        match mode {
            ChatVoiceMode::Off => Self::Off,
            ChatVoiceMode::Local => Self::Local,
            ChatVoiceMode::Api => Self::Api,
        }
    }
}

impl From<VoiceMode> for ChatVoiceMode {
    fn from(mode: VoiceMode) -> Self {
        match mode {
            VoiceMode::Off => Self::Off,
            VoiceMode::Local => Self::Local,
            VoiceMode::Api => Self::Api,
        }
    }
}

/// `voice.status` result and `voice.changed` install event payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct VoiceStatus {
    pub mode: VoiceMode,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub whisper_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_url: Option<String>,
    pub api_key_set: bool,
    pub whisper_detected: bool,
}

impl Default for VoiceStatus {
    fn default() -> Self {
        Self {
            mode: VoiceMode::Off,
            provider: DEFAULT_VOICE_PROVIDER.to_owned(),
            whisper_path: None,
            api_url: None,
            api_key_set: false,
            whisper_detected: false,
        }
    }
}

/// `voice.configure` params (local-only).
///
/// `api_key` is removed from the raw JSON payload before normal deserialization, wrapped in
/// `Zeroizing<String>`, and never logged or echoed back. Passing `null` or `""` clears the stored
/// key; omitting it keeps the existing key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct VoiceConfigureParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<VoiceMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(
        default,
        deserialize_with = "crate::rpc::patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    pub whisper_path: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::rpc::patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<String>")]
    pub api_url: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "crate::rpc::patch",
        skip_serializing_if = "Option::is_none"
    )]
    #[ts(optional = nullable, as = "Option<Credential>")]
    pub api_key: Option<Option<Credential>>,
    /// Explicitly clears any saved transcription API key when `true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_api_key: Option<bool>,
}

/// `voice.test` result (local-only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct VoiceTestResult {
    pub ok: bool,
    pub message: String,
}

/// `capture.audio_start` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CaptureAudioStartParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<CompanyId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub total_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<u32>,
}

/// `capture.audio_start` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CaptureAudioStartResult {
    pub upload_id: String,
    pub chunk_size: u32,
}

/// `capture.audio_chunk` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CaptureAudioChunkParams {
    pub upload_id: String,
    pub offset: u64,
    pub data_base64: String,
}

/// `capture.audio_chunk` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CaptureAudioChunkResult {
    pub received_bytes: u64,
}

/// `capture.audio_finish` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CaptureAudioFinishParams {
    pub upload_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub company_id: Option<CompanyId>,
}

/// One candidate match returned by the 3-tier people resolver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct PersonMatchCandidate {
    pub path: String,
    pub slug: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    pub confidence: f64,
    /// `"exact"`, `"trigram"`, or `"phonetic"`.
    pub tier: String,
    pub matched_field: String,
    pub matched_value: String,
}

/// Per-query result from the 3-tier people resolver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PeopleResolutionResult {
    pub query: String,
    pub candidates: Vec<PersonMatchCandidate>,
    pub requires_disambiguation: bool,
}

/// `capture.audio_finish` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CaptureAudioFinishResult {
    pub transcript: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<u32>,
    pub people_matches: Vec<PeopleResolutionResult>,
}

/// `capture.audio_abort` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CaptureAudioAbortParams {
    pub upload_id: String,
}

/// `capture.audio_abort` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct CaptureAudioAbortResult {
    pub aborted: bool,
}

/// A new `people/<slug>.md` page requested alongside `capture.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CaptureCreatePerson {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aliases: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handles: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// How `capture.create` hands off a captured note when `handoff_agent_id` is given.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum CaptureHandoffMode {
    #[default]
    Task,
    AssistantThread,
}

/// `capture.create` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CaptureCreateParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub text: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_duration_s: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub people_paths: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disambiguation_pending: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create_people: Option<Vec<CaptureCreatePerson>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_mode: Option<CaptureHandoffMode>,
}

/// `capture.create` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct CaptureCreateResult {
    pub note_path: String,
    pub revision: String,
    pub created_people: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    /// Populated if the note committed to memory but a post-commit handoff failed unexpectedly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff_error: Option<String>,
}

/// `people.resolve` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct PeopleResolveParams {
    pub company_id: CompanyId,
    pub queries: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `people.resolve` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct PeopleResolveResult {
    pub results: Vec<PeopleResolutionResult>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_configure_params_redact_api_key_in_debug() {
        let secret = "sk-test-super-secret-voice-key";
        let params = VoiceConfigureParams {
            mode: Some(VoiceMode::Api),
            api_key: Some(Some(Credential::new(secret.to_owned()))),
            ..Default::default()
        };
        assert!(!format!("{params:?}").contains(secret));
    }

    #[test]
    fn voice_status_never_contains_secret_fields() {
        let status = VoiceStatus {
            mode: VoiceMode::Api,
            api_key_set: true,
            ..Default::default()
        };
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["api_key_set"], true);
        assert!(json.get("api_key").is_none());
        assert!(json.get("api_key_sealed").is_none());
    }
}
