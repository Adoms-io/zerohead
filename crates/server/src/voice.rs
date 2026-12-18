//! Shared install-level voice transcription service (API level 53).
//!
//! Enforces strict size (10 MiB), duration (5 min), and magic-byte format bounds; stores audio
//! only in `<data dir>/tmp/voice-<24hex>.<ext>` with owner-only permissions (`0600` on Unix)
//! behind an RAII [`TempAudioFile`] drop guard; and seals API keys under `<data dir>/connector.key`
//! with AAD `["instance", "voice", "transcription_key"]` (keeping read compatibility with the
//! legacy `["instance", "chat_bridge", "transcription_key"]` AAD during fallback/migration).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
#[cfg(feature = "test-chat")]
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use zerohead_connectors::{Secret, SecretKey, VaultError, open_zeroizing, seal};
use zerohead_core::{
    ChatBridgeConfig, DEFAULT_VOICE_PROVIDER, RpcError, VoiceConfigureParams, VoiceMode,
    VoiceStatus, VoiceTestResult,
};
use zerohead_store::VoiceConfigWrite;
use zeroize::Zeroizing;

use crate::AppState;
use crate::composio::blocking;
use crate::rpc::{self, Outcome};

/// Maximum accepted voice audio size (10 MiB).
pub(crate) const MAX_VOICE_BYTES: usize = 10 * 1024 * 1024;
/// Maximum accepted voice audio duration (5 minutes).
pub(crate) const MAX_VOICE_DURATION_S: u32 = 300;
/// Maximum wall-clock time for local `whisper-cli` transcription.
const LOCAL_WHISPER_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum wall-clock time for optional `ffmpeg` transcoding to WAV.
const FFMPEG_TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum wall-clock time for upstream OpenAI-compatible HTTP transcription.
const API_VOICE_TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum wall-clock time for `whisper-cli --help` during `voice.test`.
const WHISPER_TEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Default OpenAI-compatible transcription endpoint.
pub(crate) const DEFAULT_VOICE_API_URL: &str = "https://api.openai.com/v1/audio/transcriptions";

const LOCAL_ONLY: &str = "Do this on the computer itself.";
/// Current AAD context for sealing the install-level voice transcription API key.
pub(crate) const VOICE_KEY_CONTEXT: [&str; 3] = ["instance", "voice", "transcription_key"];
/// Legacy AAD context kept for transparent read fallback from `chat_bridges`.
pub(crate) const LEGACY_VOICE_KEY_CONTEXT: [&str; 3] =
    ["instance", "chat_bridge", "transcription_key"];

#[derive(Debug, thiserror::Error)]
pub(crate) enum VoiceError {
    #[error("voice transcription is turned off")]
    Disabled,
    #[error("voice audio is too large (limit is 10 MiB)")]
    TooLarge,
    #[error("voice audio is too long (limit is 5 minutes)")]
    TooLong,
    #[error("{0}")]
    InvalidAudio(String),
    #[error("{0}")]
    Failed(String),
}

/// Supported audio container formats recognized by magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AudioFormat {
    Wav,
    Webm,
    Ogg,
    Mp4,
    Flac,
    Mp3,
}

impl AudioFormat {
    pub(crate) const fn ext(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Webm => "webm",
            Self::Ogg => "ogg",
            Self::Mp4 => "m4a",
            Self::Flac => "flac",
            Self::Mp3 => "mp3",
        }
    }

    pub(crate) const fn mime(self) -> &'static str {
        match self {
            Self::Wav => "audio/wav",
            Self::Webm => "audio/webm",
            Self::Ogg => "audio/ogg",
            Self::Mp4 => "audio/mp4",
            Self::Flac => "audio/flac",
            Self::Mp3 => "audio/mpeg",
        }
    }
}

/// Sniffs supported audio container magic bytes. Rejects empty, unrecognized, SVG, and HTML data.
pub(crate) fn sniff_audio_format(bytes: &[u8]) -> Option<AudioFormat> {
    if bytes.is_empty() {
        return None;
    }
    // Reject obvious XML/SVG/HTML payloads immediately (even if preceded by whitespace/BOM).
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let first_non_ws = trimmed
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &trimmed[i..])
        .unwrap_or(&[]);
    if first_non_ws.starts_with(b"<") {
        return None;
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some(AudioFormat::Wav);
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(AudioFormat::Webm);
    }
    if bytes.starts_with(b"OggS") {
        return Some(AudioFormat::Ogg);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return Some(AudioFormat::Mp4);
    }
    if bytes.starts_with(b"fLaC") {
        return Some(AudioFormat::Flac);
    }
    if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && matches!(bytes[1], 0xFB | 0xF3 | 0xF2))
    {
        return Some(AudioFormat::Mp3);
    }
    None
}

/// Seals a voice transcription API key using the install's `connector.key`.
pub(crate) fn seal_voice_key(key: &SecretKey, api_key: &Secret) -> Result<String, VaultError> {
    seal(key, &VOICE_KEY_CONTEXT, api_key)
}

/// Opens a sealed voice transcription API key, falling back to the legacy `chat_bridge` AAD.
pub(crate) fn open_voice_key(
    key: &SecretKey,
    sealed: &str,
) -> Result<Zeroizing<String>, VaultError> {
    open_zeroizing(key, &VOICE_KEY_CONTEXT, sealed)
        .or_else(|_| open_zeroizing(key, &LEGACY_VOICE_KEY_CONTEXT, sealed))
}

/// Broadcast channel for `voice.changed` install events.
pub(crate) struct VoiceRuntime {
    changes: broadcast::Sender<VoiceStatus>,
    #[cfg(feature = "test-chat")]
    api_url_override: StdMutex<Option<String>>,
}

impl VoiceRuntime {
    pub(crate) fn new() -> Self {
        Self {
            changes: broadcast::channel(16).0,
            #[cfg(feature = "test-chat")]
            api_url_override: StdMutex::new(None),
        }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<VoiceStatus> {
        self.changes.subscribe()
    }

    fn notify(&self, status: VoiceStatus) {
        let _ = self.changes.send(status);
    }

    #[cfg(feature = "test-chat")]
    pub(crate) fn point_api_at(&self, base_url: String) {
        *self
            .api_url_override
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(base_url);
    }

    #[cfg(feature = "test-chat")]
    pub(crate) fn api_url_override(&self) -> Option<String> {
        self.api_url_override
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(not(feature = "test-chat"))]
    pub(crate) fn api_url_override(&self) -> Option<String> {
        None
    }
}

/// RAII temp-file guard that always deletes the private audio file on drop.
pub(crate) struct TempAudioFile {
    path: PathBuf,
}

impl TempAudioFile {
    pub(crate) fn create(data_dir: &Path, ext: &str, bytes: &[u8]) -> Result<Self, VoiceError> {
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
            "bin"
        } else {
            safe_ext.as_str()
        };
        let path = tmp_dir.join(format!("voice-{name}.{ext}"));
        let mut file = open_private_file(&path)?;
        // Construct the RAII guard immediately so any write/sync failure still removes the file.
        let guard = Self { path };
        if !bytes.is_empty() {
            file.write_all(bytes)
                .map_err(|e| VoiceError::Failed(format!("could not write temp audio: {e}")))?;
            file.sync_all()
                .map_err(|e| VoiceError::Failed(format!("could not sync temp audio: {e}")))?;
        }
        Ok(guard)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempAudioFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
pub(crate) fn open_private_file(path: &Path) -> Result<std::fs::File, VoiceError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| VoiceError::Failed(format!("could not open private temp file: {e}")))
}

#[cfg(not(unix))]
pub(crate) fn open_private_file(path: &Path) -> Result<std::fs::File, VoiceError> {
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .map_err(|e| VoiceError::Failed(format!("could not open private temp file: {e}")))
}

/// Removes leftover `voice-*` and `capture-stage-*` files under `<data dir>/tmp/` on startup.
pub(crate) fn sweep_orphaned_tmp_files(data_dir: &Path) {
    let tmp_dir = data_dir.join("tmp");
    let Ok(meta) = std::fs::symlink_metadata(&tmp_dir) else {
        return;
    };
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(&tmp_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_name) = entry.file_name().into_string() else {
            continue;
        };
        if !file_name.starts_with("voice-") && !file_name.starts_with("capture-stage-") {
            continue;
        }
        let Ok(emeta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if emeta.is_file()
            && !emeta.file_type().is_symlink()
            && let Err(error) = std::fs::remove_file(&path)
        {
            tracing::warn!(%error, ?path, "could not remove orphaned voice temp file");
        }
    }
}

/// Validates voice-note size and duration before downloading or staging.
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

/// Returns `true` if `whisper_path` (or `whisper-cli` on `PATH`) resolves to an existing file.
pub(crate) fn detect_whisper(whisper_path: Option<&str>) -> bool {
    let program = whisper_path
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("whisper-cli");
    let candidate = Path::new(program);
    if candidate.components().count() > 1 {
        return candidate.is_file();
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(program);
        if full.is_file() {
            return true;
        }
        #[cfg(windows)]
        {
            if full.with_extension("exe").is_file() {
                return true;
            }
        }
    }
    false
}

/// Compatibility wrapper used by Chat Bridge voice-note handlers.
pub(crate) fn transcribe_audio(
    data_dir: &Path,
    config: &ChatBridgeConfig,
    audio_bytes: &[u8],
    _ext: &str,
    api_key: Option<&Zeroizing<String>>,
    api_url_override: Option<&str>,
) -> Result<String, VoiceError> {
    let url = api_url_override.or(config.voice_api_url.as_deref());
    transcribe_audio_with_settings(
        data_dir,
        config.voice_mode.into(),
        config.whisper_path.as_deref(),
        url,
        audio_bytes,
        api_key,
    )
}

/// Transcribes `audio_bytes` using the given install-level voice settings.
///
/// Validates size and magic bytes before touching `whisper-cli` or upstream HTTP, and always
/// cleans up any temporary files via RAII drop guards.
pub(crate) fn transcribe_audio_with_settings(
    data_dir: &Path,
    mode: VoiceMode,
    whisper_path: Option<&str>,
    api_url: Option<&str>,
    audio_bytes: &[u8],
    api_key: Option<&Zeroizing<String>>,
) -> Result<String, VoiceError> {
    if audio_bytes.len() > MAX_VOICE_BYTES {
        return Err(VoiceError::TooLarge);
    }
    let format = sniff_audio_format(audio_bytes).ok_or_else(|| {
        VoiceError::InvalidAudio(
            "unsupported audio format; send WAV, WebM, Ogg, MP4/M4A, FLAC, or MP3".into(),
        )
    })?;
    match mode {
        VoiceMode::Off => Err(VoiceError::Disabled),
        VoiceMode::Local => {
            let temp = TempAudioFile::create(data_dir, format.ext(), audio_bytes)?;
            let program = whisper_path
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .unwrap_or("whisper-cli");

            if matches!(format, AudioFormat::Webm | AudioFormat::Mp4) {
                let wav = transcode_to_wav(data_dir, temp.path())?;
                return run_whisper(program, wav.path());
            }

            match run_whisper(program, temp.path()) {
                Ok(text) => Ok(text),
                Err(err) if format != AudioFormat::Wav => {
                    let wav = transcode_to_wav(data_dir, temp.path()).map_err(|_| err)?;
                    run_whisper(program, wav.path())
                }
                Err(err) => Err(err),
            }
        }
        VoiceMode::Api => {
            let secret = api_key.ok_or_else(|| {
                VoiceError::Failed("no voice transcription API key is configured".into())
            })?;
            let url = api_url
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .unwrap_or(DEFAULT_VOICE_API_URL);
            validate_api_url(url).map_err(VoiceError::Failed)?;

            let temp = TempAudioFile::create(data_dir, format.ext(), audio_bytes)?;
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
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.{}\"\r\nContent-Type: {}\r\n\r\n",
                    format.ext(),
                    format.mime(),
                )
                .as_bytes(),
            );
            body.extend_from_slice(&bytes);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

            let agent = ureq::Agent::config_builder()
                .timeout_global(Some(API_VOICE_TIMEOUT))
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
            let parsed: Value = serde_json::from_str(&resp_text)
                .map_err(|e| VoiceError::Failed(format!("invalid JSON from API: {e}")))?;
            let text = parsed
                .get("text")
                .and_then(Value::as_str)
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

fn validate_api_url(url: &str) -> Result<(), String> {
    #[cfg(not(feature = "test-chat"))]
    if !url.starts_with("https://") {
        return Err("voice transcription API URL must use https://".into());
    }
    #[cfg(feature = "test-chat")]
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("voice transcription API URL must use https://".into());
    }
    Ok(())
}

fn transcode_to_wav(data_dir: &Path, input: &Path) -> Result<TempAudioFile, VoiceError> {
    let out = TempAudioFile::create(data_dir, "wav", &[])?;
    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-y")
        .arg("-i")
        .arg(input)
        .arg("-ar")
        .arg("16000")
        .arg("-ac")
        .arg("1")
        .arg("-f")
        .arg("wav")
        .arg(out.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let output = match run_command_with_timeout(cmd, FFMPEG_TIMEOUT, "ffmpeg conversion") {
        Ok(output) => output,
        Err(SpawnOrTimeout::NotFound) => {
            return Err(VoiceError::Failed(
                "local transcription needs `ffmpeg` to convert this audio format to WAV; install ffmpeg or upload WAV audio".into(),
            ));
        }
        Err(SpawnOrTimeout::Other(msg)) => return Err(VoiceError::Failed(msg)),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(VoiceError::Failed(format!(
            "could not convert audio to WAV with ffmpeg: {}",
            stderr.trim()
        )));
    }
    Ok(out)
}

fn run_whisper(program: &str, audio_path: &Path) -> Result<String, VoiceError> {
    let mut cmd = Command::new(program);
    cmd.arg("-f")
        .arg(audio_path)
        .arg("--no-timestamps")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output = run_command_with_timeout(cmd, LOCAL_WHISPER_TIMEOUT, "local transcription")
        .map_err(|err| match err {
            SpawnOrTimeout::NotFound => VoiceError::Failed(format!(
                "local transcription binary `{program}` was not found"
            )),
            SpawnOrTimeout::Other(msg) => VoiceError::Failed(msg),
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

enum SpawnOrTimeout {
    NotFound,
    Other(String),
}

fn run_command_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    label: &str,
) -> Result<std::process::Output, SpawnOrTimeout> {
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            SpawnOrTimeout::NotFound
        } else {
            SpawnOrTimeout::Other(format!("could not start {label}: {e}"))
        }
    })?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(SpawnOrTimeout::Other(format!("{label} timed out")));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(SpawnOrTimeout::Other(format!("{label} wait failed: {e}")));
            }
        }
    }
    child
        .wait_with_output()
        .map_err(|e| SpawnOrTimeout::Other(format!("could not collect {label} output: {e}")))
}

enum ApiKeyUpdate {
    Keep,
    Clear,
    Set(Zeroizing<String>),
}

impl std::fmt::Debug for ApiKeyUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Keep => f.write_str("ApiKeyUpdate::Keep"),
            Self::Clear => f.write_str("ApiKeyUpdate::Clear"),
            Self::Set(_) => f.write_str("ApiKeyUpdate::Set([redacted])"),
        }
    }
}

/// Strips `api_key` from a raw JSON payload before normal deserialization.
fn take_voice_api_key(raw: &mut Value) -> Outcome<ApiKeyUpdate> {
    let Some(map) = raw.as_object_mut() else {
        return Ok(ApiKeyUpdate::Keep);
    };
    let Some(value) = map.remove("api_key") else {
        return Ok(ApiKeyUpdate::Keep);
    };
    match value {
        Value::Null => Ok(ApiKeyUpdate::Clear),
        Value::String(s) => {
            let trimmed = Zeroizing::new(s.trim().to_owned());
            if trimmed.is_empty() {
                Ok(ApiKeyUpdate::Clear)
            } else {
                Ok(ApiKeyUpdate::Set(trimmed))
            }
        }
        _ => Err(RpcError::invalid("`api_key` must be a string or null").into()),
    }
}

/// Dispatches `voice.*` RPC methods.
pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    mut raw: Value,
    remote: bool,
    _cancel: &CancellationToken,
) -> Outcome<Value> {
    match method {
        "voice.status" => {
            let store = state.store.clone();
            let status = blocking(move || {
                let cfg = store.get_voice_config()?;
                let detected = detect_whisper(cfg.whisper_path.as_deref());
                Ok(cfg.to_status(detected))
            })
            .await?;
            rpc::result(status)
        }
        "voice.configure" | "voice.test" if remote => Err(RpcError::conflict(LOCAL_ONLY).into()),
        "voice.configure" => {
            let status = configure(state, &mut raw).await?;
            rpc::result(status)
        }
        "voice.test" => {
            let res = test_config(state).await?;
            rpc::result(res)
        }
        _ => Err(RpcError::invalid(format!("unknown method `{method}`")).into()),
    }
}

async fn configure(state: &AppState, raw: &mut Value) -> Outcome<VoiceStatus> {
    let key_update = take_voice_api_key(raw)?;
    let params: VoiceConfigureParams = rpc::params(raw.clone())?;
    let has_key_change =
        !matches!(key_update, ApiKeyUpdate::Keep) || params.clear_api_key == Some(true);
    if params.mode.is_none()
        && params.provider.is_none()
        && params.whisper_path.is_none()
        && params.api_url.is_none()
        && !has_key_change
    {
        return Err(RpcError::invalid("specify at least one voice setting to update").into());
    }

    if let Some(provider) = &params.provider
        && provider.trim() != DEFAULT_VOICE_PROVIDER
    {
        return Err(RpcError::invalid(format!(
            "unsupported voice provider `{}`; only `{DEFAULT_VOICE_PROVIDER}` is supported",
            provider.trim()
        ))
        .into());
    }

    if let Some(Some(url)) = &params.api_url {
        let trimmed = url.trim();
        if !trimmed.is_empty() {
            validate_api_url(trimmed).map_err(RpcError::invalid)?;
        }
    }

    if let Some(Some(path)) = &params.whisper_path
        && path.contains('\0')
    {
        return Err(RpcError::invalid("`whisper_path` must not contain NUL bytes").into());
    }

    let store = state.store.clone();
    let connectors = state.connectors.clone();
    let status = blocking(move || {
        let existing = store.get_voice_config()?;
        let mode = params.mode.unwrap_or(existing.mode);
        let provider = params
            .provider
            .map(|p| p.trim().to_owned())
            .unwrap_or(existing.provider);
        let whisper_path = match params.whisper_path {
            None => existing.whisper_path,
            Some(None) => None,
            Some(Some(s)) => {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_owned())
            }
        };
        let api_url = match params.api_url {
            None => existing.api_url,
            Some(None) => None,
            Some(Some(s)) => {
                let t = s.trim();
                (!t.is_empty()).then(|| t.to_owned())
            }
        };
        let api_key_sealed = if params.clear_api_key == Some(true) {
            None
        } else {
            match key_update {
                ApiKeyUpdate::Keep => existing.api_key_sealed,
                ApiKeyUpdate::Clear => None,
                ApiKeyUpdate::Set(plain) => {
                    let vault = connectors.key()?;
                    let sealed =
                        seal_voice_key(&vault, &Secret::new(plain.as_str())).map_err(|_| {
                            RpcError::internal("could not seal voice transcription API key")
                        })?;
                    Some(sealed)
                }
            }
        };

        let saved = store.set_voice_config(&VoiceConfigWrite {
            mode,
            provider,
            whisper_path,
            api_url,
            api_key_sealed,
        })?;
        let detected = detect_whisper(saved.whisper_path.as_deref());
        Ok(saved.to_status(detected))
    })
    .await?;

    state.voice.notify(status.clone());
    Ok(status)
}

async fn test_config(state: &AppState) -> Outcome<VoiceTestResult> {
    let store = state.store.clone();
    let connectors = state.connectors.clone();
    let url_override = state.voice.api_url_override();
    blocking(move || {
        let cfg = store.get_voice_config()?;
        match cfg.mode {
            VoiceMode::Off => Ok(VoiceTestResult {
                ok: false,
                message: "Voice transcription is turned off.".into(),
            }),
            VoiceMode::Local => {
                let program = cfg
                    .whisper_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .unwrap_or("whisper-cli");
                let mut cmd = Command::new(program);
                cmd.arg("--help")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());
                match run_command_with_timeout(cmd, WHISPER_TEST_TIMEOUT, "whisper check") {
                    Ok(output) if output.status.success() => Ok(VoiceTestResult {
                        ok: true,
                        message: format!("Found working local binary `{program}`."),
                    }),
                    Ok(output) => {
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        Ok(VoiceTestResult {
                            ok: false,
                            message: format!(
                                "`{program} --help` exited with status {}: {}",
                                output.status,
                                stderr.trim()
                            ),
                        })
                    }
                    Err(SpawnOrTimeout::NotFound) => Ok(VoiceTestResult {
                        ok: false,
                        message: format!("Local binary `{program}` was not found."),
                    }),
                    Err(SpawnOrTimeout::Other(msg)) => Ok(VoiceTestResult {
                        ok: false,
                        message: msg,
                    }),
                }
            }
            VoiceMode::Api => {
                let Some(sealed) = cfg.api_key_sealed.as_deref() else {
                    return Ok(VoiceTestResult {
                        ok: false,
                        message: "No voice transcription API key is configured.".into(),
                    });
                };
                let key = match connectors
                    .key()
                    .ok()
                    .and_then(|v| open_voice_key(&v, sealed).ok())
                {
                    Some(k) => k,
                    None => {
                        return Ok(VoiceTestResult {
                            ok: false,
                            message: "Could not open the saved voice transcription API key.".into(),
                        });
                    }
                };
                let raw_url = url_override
                    .as_deref()
                    .or(cfg.api_url.as_deref())
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .unwrap_or(DEFAULT_VOICE_API_URL);
                if let Err(msg) = validate_api_url(raw_url) {
                    return Ok(VoiceTestResult {
                        ok: false,
                        message: msg,
                    });
                }
                let probe_url = raw_url
                    .strip_suffix("/audio/transcriptions")
                    .map(|base| format!("{base}/models"))
                    .unwrap_or_else(|| raw_url.to_owned());
                let agent = ureq::Agent::config_builder()
                    .timeout_global(Some(Duration::from_secs(15)))
                    .http_status_as_error(false)
                    .build()
                    .new_agent();
                match agent
                    .get(&probe_url)
                    .header("Authorization", &format!("Bearer {}", key.as_str()))
                    .call()
                {
                    Ok(resp) => {
                        let status = resp.status().as_u16();
                        if (200..300).contains(&status) {
                            Ok(VoiceTestResult {
                                ok: true,
                                message:
                                    "Voice transcription API is reachable and accepted the key."
                                        .into(),
                            })
                        } else if status == 401 || status == 403 {
                            Ok(VoiceTestResult {
                                ok: false,
                                message: "Voice transcription API rejected the API key.".into(),
                            })
                        } else if status == 405 {
                            Ok(VoiceTestResult {
                                ok: true,
                                message: "Voice transcription API endpoint is reachable.".into(),
                            })
                        } else {
                            Ok(VoiceTestResult {
                                ok: false,
                                message: format!("Voice transcription API returned HTTP {status}."),
                            })
                        }
                    }
                    Err(e) => Ok(VoiceTestResult {
                        ok: false,
                        message: format!("Could not reach voice transcription API: {e}"),
                    }),
                }
            }
        }
    })
    .await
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
    fn sniff_audio_format_accepts_known_and_rejects_bad_payloads() {
        assert_eq!(
            sniff_audio_format(b"RIFF\x24\x00\x00\x00WAVEfmt "),
            Some(AudioFormat::Wav)
        );
        assert_eq!(
            sniff_audio_format(&[0x1A, 0x45, 0xDF, 0xA3, 0x01]),
            Some(AudioFormat::Webm)
        );
        assert_eq!(sniff_audio_format(b"OggS\x00\x02"), Some(AudioFormat::Ogg));
        assert_eq!(
            sniff_audio_format(b"\x00\x00\x00\x20ftypM4A "),
            Some(AudioFormat::Mp4)
        );
        assert_eq!(
            sniff_audio_format(b"fLaC\x00\x00\x00\x22"),
            Some(AudioFormat::Flac)
        );
        assert_eq!(sniff_audio_format(b"ID3\x04\x00"), Some(AudioFormat::Mp3));
        assert_eq!(
            sniff_audio_format(&[0xFF, 0xFB, 0x90, 0x00]),
            Some(AudioFormat::Mp3)
        );
        assert_eq!(
            sniff_audio_format(&[0xFF, 0xF3, 0x00]),
            Some(AudioFormat::Mp3)
        );
        assert_eq!(
            sniff_audio_format(&[0xFF, 0xF2, 0x00]),
            Some(AudioFormat::Mp3)
        );

        assert_eq!(sniff_audio_format(b""), None);
        assert_eq!(sniff_audio_format(b"random plain text"), None);
        assert_eq!(
            sniff_audio_format(b"<svg xmlns='http://www.w3.org/2000/svg'/>"),
            None
        );
        assert_eq!(sniff_audio_format(b"  <!DOCTYPE html><html></html>"), None);
        assert_eq!(sniff_audio_format(b"<?xml version='1.0'?><svg/>"), None);
        assert_eq!(sniff_audio_format(b"RIFF\x00\x00\x00\x00WEBP"), None);
    }

    #[test]
    fn temp_audio_file_is_private_and_cleaned_up_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path;
        {
            let file = TempAudioFile::create(dir.path(), "ogg", b"OggS-fake").unwrap();
            path = file.path().to_path_buf();
            assert!(path.exists());
            assert!(
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("voice-")
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
        }
        assert!(!path.exists(), "temp file must be removed on drop");
    }

    #[test]
    fn seal_and_open_voice_key_support_legacy_aad_and_redact_debug() {
        let vault = SecretKey::generate();
        let plain = "sk-voice-secret-999";
        let sealed = seal_voice_key(&vault, &Secret::new(plain)).unwrap();
        assert!(!sealed.contains(plain));
        assert_eq!(open_voice_key(&vault, &sealed).unwrap().as_str(), plain);

        // Legacy AAD from chat_bridges still opens cleanly.
        let legacy = seal(&vault, &LEGACY_VOICE_KEY_CONTEXT, &Secret::new(plain)).unwrap();
        assert_eq!(open_voice_key(&vault, &legacy).unwrap().as_str(), plain);

        // Wrong AAD fails.
        let wrong = seal(&vault, &["instance", "other", "key"], &Secret::new(plain)).unwrap();
        assert!(open_voice_key(&vault, &wrong).is_err());

        // ApiKeyUpdate Debug never leaks secret.
        let mut raw = serde_json::json!({ "api_key": plain, "mode": "api" });
        let extracted = take_voice_api_key(&mut raw).map_err(|f| f.0).unwrap();
        assert!(raw.get("api_key").is_none());
        assert!(!format!("{extracted:?}").contains(plain));
    }
}
