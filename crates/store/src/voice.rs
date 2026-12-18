//! Shared install-level voice transcription settings in `instance.sqlite` (API level 53).
//!
//! Only the sealed form of the API key is stored; this crate never opens or prints it. On first
//! read, when `voice_config` has no row yet, [`Store::get_voice_config`] transparently falls back
//! to the most recently updated `chat_bridges` row with `voice_mode != 'off'` so upgrading users
//! keep working without reconfiguring.

use rusqlite::{OptionalExtension, params};
use zerohead_core::{
    ChatBridgeConfig, ChatVoiceMode, DEFAULT_VOICE_PROVIDER, VoiceMode, VoiceStatus, now_ms,
};

use crate::{Result, Store};

/// Stored install-level voice configuration. Never sent directly to a client.
#[derive(Clone, PartialEq, Eq)]
pub struct StoredVoiceConfig {
    pub mode: VoiceMode,
    pub provider: String,
    pub whisper_path: Option<String>,
    pub api_url: Option<String>,
    pub api_key_sealed: Option<String>,
    pub updated_at: i64,
}

impl std::fmt::Debug for StoredVoiceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredVoiceConfig")
            .field("mode", &self.mode)
            .field("provider", &self.provider)
            .field("whisper_path", &self.whisper_path)
            .field("api_url", &self.api_url)
            .field("api_key_set", &self.api_key_sealed.is_some())
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

impl Default for StoredVoiceConfig {
    fn default() -> Self {
        Self {
            mode: VoiceMode::Off,
            provider: DEFAULT_VOICE_PROVIDER.to_owned(),
            whisper_path: None,
            api_url: None,
            api_key_sealed: None,
            updated_at: 0,
        }
    }
}

impl StoredVoiceConfig {
    pub fn to_status(&self, whisper_detected: bool) -> VoiceStatus {
        VoiceStatus {
            mode: self.mode,
            provider: self.provider.clone(),
            whisper_path: self.whisper_path.clone(),
            api_url: self.api_url.clone(),
            api_key_set: self.api_key_sealed.is_some(),
            whisper_detected,
        }
    }
}

/// Values to persist into `voice_config` (row `id = 1`).
#[derive(Clone, PartialEq, Eq)]
pub struct VoiceConfigWrite {
    pub mode: VoiceMode,
    pub provider: String,
    pub whisper_path: Option<String>,
    pub api_url: Option<String>,
    pub api_key_sealed: Option<String>,
}

impl std::fmt::Debug for VoiceConfigWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceConfigWrite")
            .field("mode", &self.mode)
            .field("provider", &self.provider)
            .field("whisper_path", &self.whisper_path)
            .field("api_url", &self.api_url)
            .field("api_key_set", &self.api_key_sealed.is_some())
            .finish()
    }
}

impl Store {
    /// Returns the explicit install-level `voice_config` row (`id = 1`), if one has been saved,
    /// without falling back to legacy `chat_bridges` rows.
    pub fn get_explicit_voice_config(&self) -> Result<Option<StoredVoiceConfig>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT mode, provider, whisper_path, api_url, api_key_sealed, updated_at
             FROM voice_config WHERE id = 1",
            [],
            |row| {
                let mode_raw: String = row.get(0)?;
                let mode = VoiceMode::from_str_name(&mode_raw).unwrap_or(VoiceMode::Off);
                Ok(StoredVoiceConfig {
                    mode,
                    provider: row.get(1)?,
                    whisper_path: row.get(2)?,
                    api_url: row.get(3)?,
                    api_key_sealed: row.get(4)?,
                    updated_at: row.get(5)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    /// Returns the install-level voice configuration, falling back to `chat_bridges` when
    /// `voice_config` has no row yet.
    pub fn get_voice_config(&self) -> Result<StoredVoiceConfig> {
        if let Some(cfg) = self.get_explicit_voice_config()? {
            return Ok(cfg);
        }
        let conn = self.conn();

        // Legacy fallback: inspect `chat_bridges` for any configured voice setting using a
        // deterministic order independent of routine polling updates to `updated_at`.
        let mut stmt = conn.prepare(
            "SELECT config_json, voice_api_key_sealed, updated_at
             FROM chat_bridges
             ORDER BY enabled DESC, platform ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        for entry in rows {
            let (config_json, voice_api_key_sealed, updated_at) = entry?;
            let Ok(bridge_cfg) = serde_json::from_str::<ChatBridgeConfig>(&config_json) else {
                continue;
            };
            if bridge_cfg.voice_mode != ChatVoiceMode::Off {
                return Ok(StoredVoiceConfig {
                    mode: bridge_cfg.voice_mode.into(),
                    provider: DEFAULT_VOICE_PROVIDER.to_owned(),
                    whisper_path: bridge_cfg.whisper_path,
                    api_url: bridge_cfg.voice_api_url,
                    api_key_sealed: voice_api_key_sealed,
                    updated_at,
                });
            }
        }
        Ok(StoredVoiceConfig::default())
    }

    /// Upserts the singleton `voice_config` row (`id = 1`).
    pub fn set_voice_config(&self, write: &VoiceConfigWrite) -> Result<StoredVoiceConfig> {
        self.writable()?;
        self.conn().execute(
            "INSERT INTO voice_config (
                 id, mode, provider, whisper_path, api_url, api_key_sealed, updated_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (id) DO UPDATE SET
                 mode = excluded.mode,
                 provider = excluded.provider,
                 whisper_path = excluded.whisper_path,
                 api_url = excluded.api_url,
                 api_key_sealed = excluded.api_key_sealed,
                 updated_at = excluded.updated_at",
            params![
                write.mode.as_str(),
                write.provider,
                write.whisper_path,
                write.api_url,
                write.api_key_sealed,
                now_ms(),
            ],
        )?;
        self.get_voice_config()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::ChatPlatform;

    #[test]
    fn voice_config_defaults_round_trips_and_redacts_debug() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let initial = store.get_voice_config().unwrap();
        assert_eq!(initial.mode, VoiceMode::Off);
        assert_eq!(initial.provider, DEFAULT_VOICE_PROVIDER);
        assert!(!initial.to_status(false).api_key_set);

        let saved = store
            .set_voice_config(&VoiceConfigWrite {
                mode: VoiceMode::Api,
                provider: DEFAULT_VOICE_PROVIDER.to_owned(),
                whisper_path: None,
                api_url: Some("https://api.example.com/v1/audio/transcriptions".into()),
                api_key_sealed: Some("v1.sealed-secret-blob".into()),
            })
            .unwrap();
        assert_eq!(saved.mode, VoiceMode::Api);
        assert!(saved.to_status(true).api_key_set);
        assert!(saved.to_status(true).whisper_detected);
        assert!(!format!("{saved:?}").contains("v1.sealed-secret-blob"));
    }

    #[test]
    fn voice_config_falls_back_to_chat_bridges_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let legacy_cfg = ChatBridgeConfig {
            voice_mode: ChatVoiceMode::Local,
            whisper_path: Some("/usr/local/bin/whisper-cli".into()),
            ..Default::default()
        };
        store
            .upsert_chat_bridge_credentials(
                ChatPlatform::Telegram,
                None,
                None,
                None,
                Some("v1.legacy-key"),
                Some(&legacy_cfg),
            )
            .unwrap();

        let fallback = store.get_voice_config().unwrap();
        assert_eq!(fallback.mode, VoiceMode::Local);
        assert_eq!(
            fallback.whisper_path.as_deref(),
            Some("/usr/local/bin/whisper-cli")
        );
        assert_eq!(fallback.api_key_sealed.as_deref(), Some("v1.legacy-key"));
        assert!(store.get_explicit_voice_config().unwrap().is_none());

        // Explicit write overrides fallback (including turning voice off).
        store
            .set_voice_config(&VoiceConfigWrite {
                mode: VoiceMode::Off,
                provider: DEFAULT_VOICE_PROVIDER.to_owned(),
                whisper_path: None,
                api_url: None,
                api_key_sealed: None,
            })
            .unwrap();
        let overridden = store.get_voice_config().unwrap();
        assert_eq!(overridden.mode, VoiceMode::Off);
        assert_eq!(overridden.api_key_sealed, None);
    }

    #[test]
    fn legacy_fallback_ordering_is_deterministic_and_independent_of_updated_at() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let slack_cfg = ChatBridgeConfig {
            voice_mode: ChatVoiceMode::Local,
            whisper_path: Some("/slack/whisper".into()),
            ..Default::default()
        };
        let tg_cfg = ChatBridgeConfig {
            voice_mode: ChatVoiceMode::Local,
            whisper_path: Some("/tg/whisper".into()),
            ..Default::default()
        };
        // Insert Slack first, then Telegram (Telegram gets a newer updated_at).
        store
            .upsert_chat_bridge_credentials(
                ChatPlatform::Slack,
                None,
                None,
                None,
                None,
                Some(&slack_cfg),
            )
            .unwrap();
        store
            .upsert_chat_bridge_credentials(
                ChatPlatform::Telegram,
                None,
                None,
                None,
                None,
                Some(&tg_cfg),
            )
            .unwrap();
        let picked = store.get_voice_config().unwrap();
        assert_eq!(picked.whisper_path.as_deref(), Some("/slack/whisper"));

        // Touch Telegram updated_at to be strictly greater; Slack still wins deterministically.
        store
            .conn()
            .execute(
                "UPDATE chat_bridges SET updated_at = 9999999999999 WHERE platform = 'telegram'",
                [],
            )
            .unwrap();
        let picked2 = store.get_voice_config().unwrap();
        assert_eq!(picked2.whisper_path.as_deref(), Some("/slack/whisper"));

        // Disable Slack; enabled Telegram now wins.
        store
            .conn()
            .execute(
                "UPDATE chat_bridges SET enabled = 0 WHERE platform = 'slack'",
                [],
            )
            .unwrap();
        let picked3 = store.get_voice_config().unwrap();
        assert_eq!(picked3.whisper_path.as_deref(), Some("/tg/whisper"));
    }
}
