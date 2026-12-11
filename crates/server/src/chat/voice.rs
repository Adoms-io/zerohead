//! Optional voice-note transcription seam (`plan/35` §4.4, Milestone 6).
//!
//! Enforces strict size (10 MiB) and duration (5 min) bounds, stores downloaded audio only in
//! `<data dir>/tmp/` with owner-only permissions (`0600` on Unix), and deletes the file
//! immediately via a drop guard even on error.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use zerohead_core::{ChatBridgeConfig, ChatVoiceMode};
use zeroize::Zeroizing;

/// Maximum accepted voice-note file size (10 MiB).
pub(crate) const MAX_VOICE_BYTES: usize = 10 * 1024 * 1024;
/// Maximum accepted voice-note duration (5 minutes).
pub(crate) const MAX_VOICE_DURATION_S: u32 = 300;
/// Maximum wall-clock time for local whisper transcription.
const LOCAL_WHISPER_TIMEOUT: Duration = Duration::from_secs(120);
/// Default OpenAI-compatible transcription endpoint.
pub(crate) const DEFAULT_VOICE_API_URL: &str = "https://api.openai.com/v1/audio/transcriptions";

#[derive(Debug, thiserror::Error)]
pub(crate) enum VoiceError {
    #[error("voice notes are turned off in Settings -> Chat bridge")]
    Disabled,
    #[error("voice note is too large (limit is 10 MiB)")]
    TooLarge,
    #[error("voice note is too long (limit is 5 minutes)")]
    TooLong,
    #[error("{0}")]
    Failed(String),
}

/// RAII temp-file guard that always deletes the private audio file on drop.
struct TempAudioFile {
    path: PathBuf,
}

impl TempAudioFile {
    fn create(data_dir: &Path, ext: &str, bytes: &[u8]) -> Result<Self, VoiceError> {
        let tmp_dir = data_dir.join("tmp");
        std::fs::create_dir_all(&tmp_dir)
            .map_err(|e| VoiceError::Failed(format!("could not create temp dir: {e}")))?;
        let mut rand_bytes = [0u8; 12];
        getrandom::fill(&mut rand_bytes).map_err(|e| VoiceError::Failed(e.to_string()))?;
        let name: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let safe_ext: String = ext
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect();
        let ext = if safe_ext.is_empty() {
            "ogg"
        } else {
            safe_ext.as_str()
        };
        let path = tmp_dir.join(format!("voice-{name}.{ext}"));
        let mut file = open_private_file(&path)?;
        // Construct the RAII guard immediately after opening the file so any write/sync failure
        // still deletes the temp file on drop.
        let guard = Self { path };
        file.write_all(bytes)
            .map_err(|e| VoiceError::Failed(format!("could not write temp audio: {e}")))?;
        file.sync_all()
            .map_err(|e| VoiceError::Failed(format!("could not sync temp audio: {e}")))?;
        Ok(guard)
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempAudioFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
fn open_private_file(path: &Path) -> Result<std::fs::File, VoiceError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| VoiceError::Failed(format!("could not open private temp file: {e}")))
}

#[cfg(not(unix))]
fn open_private_file(path: &Path) -> Result<std::fs::File, VoiceError> {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|e| VoiceError::Failed(format!("could not open private temp file: {e}")))
}

/// Validates voice-note size and duration before downloading.
pub(crate) fn check_voice_bounds(
    size_bytes: Option<usize>,
    duration_s: Option<u32>,
) -> Result<(), VoiceError> {
    if size_bytes.is_some_and(|n| n > MAX_VOICE_BYTES) {
        return Err(VoiceError::TooLarge);
    }
    if duration_s.is_some_and(|d| d > MAX_VOICE_DURATION_S) {
        return Err(VoiceError::TooLong);
    }
    Ok(())
}

/// Transcribes `audio_bytes` according to `config.voice_mode` (local binary or OpenAI-compatible
/// HTTP API). Always cleans up its temporary file before returning.
pub(crate) fn transcribe_audio(
    data_dir: &Path,
    config: &ChatBridgeConfig,
    audio_bytes: &[u8],
    ext: &str,
    api_key: Option<&Zeroizing<String>>,
    api_url_override: Option<&str>,
) -> Result<String, VoiceError> {
    if audio_bytes.len() > MAX_VOICE_BYTES {
        return Err(VoiceError::TooLarge);
    }
    match config.voice_mode {
        ChatVoiceMode::Off => Err(VoiceError::Disabled),
        ChatVoiceMode::Local => {
            let temp = TempAudioFile::create(data_dir, ext, audio_bytes)?;
            let program = config
                .whisper_path
                .as_deref()
                .filter(|p| !p.trim().is_empty())
                .unwrap_or("whisper-cli");
            let mut child = Command::new(program)
                .arg("-f")
                .arg(temp.path())
                .arg("--no-timestamps")
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| {
                    VoiceError::Failed(format!(
                        "could not run local transcription binary `{program}`: {e}"
                    ))
                })?;
            let deadline = Instant::now() + LOCAL_WHISPER_TIMEOUT;
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            return Err(VoiceError::Failed(
                                "local transcription timed out".into(),
                            ));
                        }
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(VoiceError::Failed(format!(
                            "local transcription wait failed: {e}"
                        )));
                    }
                }
            }
            let output = child.wait_with_output().map_err(|e| {
                VoiceError::Failed(format!("could not collect local transcription output: {e}"))
            })?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(VoiceError::Failed(format!(
                    "local transcription failed: {}",
                    stderr.trim()
                )));
            }
            let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if text.is_empty() {
                return Err(VoiceError::Failed(
                    "transcription returned empty text".into(),
                ));
            }
            Ok(text)
        }
        ChatVoiceMode::Api => {
            let secret = api_key.ok_or_else(|| {
                VoiceError::Failed("no voice transcription API key is configured".into())
            })?;
            let url = api_url_override
                .or(config.voice_api_url.as_deref())
                .unwrap_or(DEFAULT_VOICE_API_URL);
            #[cfg(not(feature = "test-chat"))]
            if !url.starts_with("https://") {
                return Err(VoiceError::Failed(
                    "voice transcription API URL must use https://".into(),
                ));
            }
            let temp = TempAudioFile::create(data_dir, ext, audio_bytes)?;
            let bytes = std::fs::read(temp.path())
                .map_err(|e| VoiceError::Failed(format!("could not read temp audio: {e}")))?;
            let boundary = "----zeroheadVoiceBoundary7MA4YWxkTrZu0gW";
            let mut body = Vec::with_capacity(bytes.len() + 512);
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\nwhisper-1\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.{ext}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            );
            body.extend_from_slice(&bytes);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

            let agent = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(60)))
                .http_status_as_error(false)
                .build()
                .new_agent();
            let mut resp = agent
                .post(url)
                .header("Authorization", &format!("Bearer {}", secret.as_str()))
                .header(
                    "Content-Type",
                    &format!("multipart/form-data; boundary={boundary}"),
                )
                .send(body.as_slice())
                .map_err(|e| VoiceError::Failed(format!("transcription API error: {e}")))?;
            let status = resp.status().as_u16();
            let resp_text = resp
                .body_mut()
                .read_to_string()
                .map_err(|e| VoiceError::Failed(format!("invalid transcription response: {e}")))?;
            if !(200..300).contains(&status) {
                return Err(VoiceError::Failed(format!(
                    "transcription API returned HTTP {status}"
                )));
            }
            let parsed: serde_json::Value = serde_json::from_str(&resp_text)
                .map_err(|e| VoiceError::Failed(format!("invalid JSON from API: {e}")))?;
            let text = parsed
                .get("text")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if text.is_empty() {
                return Err(VoiceError::Failed(
                    "transcription API returned empty text".into(),
                ));
            }
            Ok(text.to_owned())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_reject_oversized_or_overlong_voice_notes() {
        assert!(check_voice_bounds(Some(1024), Some(60)).is_ok());
        assert!(matches!(
            check_voice_bounds(Some(MAX_VOICE_BYTES + 1), Some(10)),
            Err(VoiceError::TooLarge)
        ));
        assert!(matches!(
            check_voice_bounds(Some(1024), Some(MAX_VOICE_DURATION_S + 1)),
            Err(VoiceError::TooLong)
        ));
    }

    #[test]
    fn temp_audio_file_is_private_and_cleaned_up_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path;
        {
            let file = TempAudioFile::create(dir.path(), "ogg", b"fake-audio").unwrap();
            path = file.path().to_path_buf();
            assert!(path.exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
        }
        assert!(!path.exists(), "temp file must be removed on drop");
    }
}
