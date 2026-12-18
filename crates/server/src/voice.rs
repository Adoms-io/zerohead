//! Shared install-level voice transcription service (API level 53).
//!
//! Enforces strict size (10 MiB), duration (5 min), and magic-byte format bounds; stores temporary
//! audio only inside a verified non-symlink `<data dir>/tmp/` directory (`0700` on Unix) behind
//! owner-only (`0600`) RAII [`TempAudioFile`] drop guards; drains subprocess pipes concurrently
//! with bounded buffers under a single overall deadline and [`CancellationToken`]; and seals API
//! keys under `<data dir>/connector.key` with AAD `["instance", "voice", "transcription_key"]`
//! (keeping read compatibility with `["instance", "chat_bridge", "transcription_key"]`).

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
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
/// Output file size cap for `ffmpeg` WAV conversion (300 s of 16 kHz mono 16-bit PCM is ~9.6 MB).
const FFMPEG_MAX_OUTPUT_BYTES: u64 = 10_000_000;
/// Duration ceiling passed to `ffmpeg -t` so oversized streams stop just past 5 minutes and are rejected.
const FFMPEG_MAX_DURATION_ARG: &str = "301";
/// Maximum wall-clock time for an entire local transcription (including any `ffmpeg` conversion).
const LOCAL_WHISPER_TIMEOUT: Duration = Duration::from_secs(120);
/// Maximum wall-clock time for an `ffprobe` duration check on compressed audio.
const FFPROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum wall-clock time for upstream OpenAI-compatible HTTP transcription.
const API_VOICE_TIMEOUT: Duration = Duration::from_secs(60);
/// Maximum wall-clock time for `whisper-cli --help` during `voice.test`.
const WHISPER_TEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum bytes retained from subprocess `stdout` (remaining bytes are drained to EOF).
const MAX_STDOUT_CAPTURE: usize = 1024 * 1024;
/// Maximum bytes retained from subprocess `stderr` (remaining bytes are drained to EOF).
const MAX_STDERR_CAPTURE: usize = 64 * 1024;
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
    #[error("voice transcription was cancelled")]
    Cancelled,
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

/// Pure-Rust WAV RIFF duration check (`data_bytes / byte_rate <= MAX_VOICE_DURATION_S`).
pub(crate) fn check_wav_duration(bytes: &[u8]) -> Result<u32, VoiceError> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(VoiceError::InvalidAudio("invalid WAV RIFF header".into()));
    }
    let mut offset = 12usize;
    let mut byte_rate: Option<u32> = None;
    let mut data_bytes: Option<u64> = None;

    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]);
        let payload_start = offset + 8;
        if id == b"fmt " {
            if size < 16 || payload_start + 16 > bytes.len() {
                return Err(VoiceError::InvalidAudio("truncated WAV fmt chunk".into()));
            }
            let br = u32::from_le_bytes([
                bytes[payload_start + 8],
                bytes[payload_start + 9],
                bytes[payload_start + 10],
                bytes[payload_start + 11],
            ]);
            if br == 0 {
                return Err(VoiceError::InvalidAudio(
                    "invalid WAV header: byte rate is zero".into(),
                ));
            }
            byte_rate = Some(br);
        } else if id == b"data" {
            data_bytes = Some(data_bytes.unwrap_or(0).saturating_add(u64::from(size)));
        }
        let padded = (size as usize).checked_add((size & 1) as usize);
        match padded.and_then(|p| payload_start.checked_add(p)) {
            Some(next) if next > offset => offset = next,
            _ => break,
        }
    }

    let br = byte_rate
        .ok_or_else(|| VoiceError::InvalidAudio("invalid WAV header: missing fmt chunk".into()))?;
    let data = data_bytes
        .ok_or_else(|| VoiceError::InvalidAudio("invalid WAV header: missing data chunk".into()))?;
    let max_bytes = u128::from(br) * u128::from(MAX_VOICE_DURATION_S);
    if u128::from(data) > max_bytes {
        return Err(VoiceError::TooLong);
    }
    Ok(u32::try_from(data / u64::from(br)).unwrap_or(MAX_VOICE_DURATION_S))
}

/// Pure-Rust FLAC `STREAMINFO` duration check (`total_samples / sample_rate <= MAX_VOICE_DURATION_S`).
pub(crate) fn check_flac_duration(bytes: &[u8]) -> Result<Option<u32>, VoiceError> {
    if bytes.len() < 42 || !bytes.starts_with(b"fLaC") {
        return Err(VoiceError::InvalidAudio(
            "invalid FLAC header: truncated STREAMINFO".into(),
        ));
    }
    let block_type = bytes[4] & 0x7F;
    let block_len = ((bytes[5] as usize) << 16) | ((bytes[6] as usize) << 8) | (bytes[7] as usize);
    if block_type != 0 || block_len < 34 {
        return Err(VoiceError::InvalidAudio(
            "invalid FLAC header: missing STREAMINFO block".into(),
        ));
    }
    let packed = u64::from_be_bytes([
        bytes[18], bytes[19], bytes[20], bytes[21], bytes[22], bytes[23], bytes[24], bytes[25],
    ]);
    let sample_rate = (packed >> 44) as u32;
    let total_samples = packed & ((1u64 << 36) - 1);
    if sample_rate == 0 {
        return Err(VoiceError::InvalidAudio(
            "invalid FLAC header: sample rate is zero".into(),
        ));
    }
    if total_samples == 0 {
        return Ok(None);
    }
    let max_samples = u128::from(sample_rate) * u128::from(MAX_VOICE_DURATION_S);
    if u128::from(total_samples) > max_samples {
        return Err(VoiceError::TooLong);
    }
    Ok(Some(
        u32::try_from(total_samples / u64::from(sample_rate)).unwrap_or(MAX_VOICE_DURATION_S),
    ))
}

/// Probes duration of a compressed audio file using `ffprobe` when installed on `PATH`.
/// Returns `Ok(None)` if `ffprobe` is absent or cannot report a numeric duration.
fn probe_compressed_duration(
    data_dir: &Path,
    format: AudioFormat,
    bytes: &[u8],
    existing_path: Option<&Path>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<Option<f64>, VoiceError> {
    if !find_in_path("ffprobe") {
        return Ok(None);
    }
    let _owned_temp;
    let probe_path = match existing_path {
        Some(p) => p,
        None => {
            _owned_temp = TempAudioFile::create(data_dir, format.ext(), bytes)?;
            _owned_temp.path()
        }
    };
    let probe_deadline = deadline.min(Instant::now() + FFPROBE_TIMEOUT);
    let mut cmd = Command::new("ffprobe");
    cmd.arg("-v")
        .arg("error")
        .arg("-show_entries")
        .arg("format=duration")
        .arg("-of")
        .arg("default=noprint_wrappers=1:nokey=1")
        .arg(probe_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    match run_command_with_deadline(cmd, probe_deadline, cancel, "ffprobe") {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Ok(dur) = text.trim().parse::<f64>()
                && dur.is_finite()
                && dur >= 0.0
            {
                if dur > f64::from(MAX_VOICE_DURATION_S) {
                    return Err(VoiceError::TooLong);
                }
                return Ok(Some(dur));
            }
            Ok(None)
        }
        Err(CommandError::Cancelled) => Err(VoiceError::Cancelled),
        Err(CommandError::TimedOut(_)) => {
            Err(VoiceError::Failed("audio duration probe timed out".into()))
        }
        Ok(_) | Err(CommandError::NotFound) | Err(CommandError::Other(_)) => Ok(None),
    }
}

/// Validates actual audio duration using pure-Rust parsers (WAV/FLAC) and `ffprobe` (compressed).
pub(crate) fn check_actual_duration(
    data_dir: &Path,
    format: AudioFormat,
    bytes: &[u8],
    existing_path: Option<&Path>,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<(), VoiceError> {
    match format {
        AudioFormat::Wav => {
            check_wav_duration(bytes)?;
            Ok(())
        }
        AudioFormat::Flac => {
            check_flac_duration(bytes)?;
            Ok(())
        }
        AudioFormat::Webm | AudioFormat::Ogg | AudioFormat::Mp4 | AudioFormat::Mp3 => {
            probe_compressed_duration(data_dir, format, bytes, existing_path, deadline, cancel)?;
            Ok(())
        }
    }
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

/// Ensures `<data dir>/tmp/` exists as a real (non-symlink) directory with `0700` on Unix.
pub(crate) fn ensure_private_tmp_dir(data_dir: &Path) -> Result<PathBuf, VoiceError> {
    let tmp_dir = data_dir.join("tmp");
    match std::fs::symlink_metadata(&tmp_dir) {
        Ok(meta) => {
            if !meta.is_dir() || meta.file_type().is_symlink() {
                return Err(VoiceError::Failed(
                    "temp directory path is not a real directory".into(),
                ));
            }
            return Ok(tmp_dir);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(VoiceError::Failed(format!(
                "could not inspect temp dir: {e}"
            )));
        }
    }

    std::fs::create_dir_all(data_dir)
        .map_err(|e| VoiceError::Failed(format!("could not create data dir: {e}")))?;

    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    match builder.create(&tmp_dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(VoiceError::Failed(format!(
                "could not create temp dir: {e}"
            )));
        }
    }

    let meta = std::fs::symlink_metadata(&tmp_dir)
        .map_err(|e| VoiceError::Failed(format!("could not verify temp dir: {e}")))?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(VoiceError::Failed(
            "temp directory path is not a real directory".into(),
        ));
    }
    Ok(tmp_dir)
}

/// RAII temp-file guard that always deletes the private audio file on drop.
pub(crate) struct TempAudioFile {
    path: PathBuf,
}

impl TempAudioFile {
    pub(crate) fn create(data_dir: &Path, ext: &str, bytes: &[u8]) -> Result<Self, VoiceError> {
        let tmp_dir = ensure_private_tmp_dir(data_dir)?;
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

/// Validates declared voice-note size and duration before downloading or staging.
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
    find_in_path(program)
}

fn find_in_path(program: &str) -> bool {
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
    let cancel = CancellationToken::new();
    transcribe_audio_with_settings(
        data_dir,
        config.voice_mode.into(),
        config.whisper_path.as_deref(),
        url,
        audio_bytes,
        api_key,
        &cancel,
    )
}

/// Transcribes `audio_bytes` using the given install-level voice settings.
///
/// Validates size, magic bytes, and actual media duration before touching `whisper-cli` or
/// upstream HTTP, enforces a single overall deadline in local mode, honors `cancel`, and always
/// cleans up any temporary files via RAII drop guards.
pub(crate) fn transcribe_audio_with_settings(
    data_dir: &Path,
    mode: VoiceMode,
    whisper_path: Option<&str>,
    api_url: Option<&str>,
    audio_bytes: &[u8],
    api_key: Option<&Zeroizing<String>>,
    cancel: &CancellationToken,
) -> Result<String, VoiceError> {
    if cancel.is_cancelled() {
        return Err(VoiceError::Cancelled);
    }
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
            let deadline = Instant::now() + LOCAL_WHISPER_TIMEOUT;
            let temp = TempAudioFile::create(data_dir, format.ext(), audio_bytes)?;
            check_actual_duration(
                data_dir,
                format,
                audio_bytes,
                Some(temp.path()),
                deadline,
                cancel,
            )?;
            let program = whisper_path
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .unwrap_or("whisper-cli");

            if matches!(format, AudioFormat::Webm | AudioFormat::Mp4) {
                let wav = transcode_to_wav(data_dir, temp.path(), deadline, cancel)?;
                return run_whisper(program, wav.path(), deadline, cancel)
                    .map_err(WhisperError::into_voice_error);
            }

            match run_whisper(program, temp.path(), deadline, cancel) {
                Ok(text) => Ok(text),
                Err(WhisperError::Failed(msg)) if format != AudioFormat::Wav => {
                    let wav = transcode_to_wav(data_dir, temp.path(), deadline, cancel).map_err(
                        |transcode_err| match transcode_err {
                            VoiceError::TooLong | VoiceError::Cancelled => transcode_err,
                            _ => VoiceError::Failed(msg),
                        },
                    )?;
                    run_whisper(program, wav.path(), deadline, cancel)
                        .map_err(WhisperError::into_voice_error)
                }
                Err(err) => Err(err.into_voice_error()),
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

            let deadline = Instant::now() + API_VOICE_TIMEOUT;
            check_actual_duration(data_dir, format, audio_bytes, None, deadline, cancel)?;
            if cancel.is_cancelled() {
                return Err(VoiceError::Cancelled);
            }

            // Build multipart body directly from `audio_bytes` with a per-request random boundary.
            let boundary = random_boundary()?;
            let mut body = Vec::with_capacity(audio_bytes.len() + 512);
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
            body.extend_from_slice(audio_bytes);
            body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(VoiceError::Failed("transcription API timed out".into()));
            }
            let auth_header = Zeroizing::new(format!("Bearer {}", secret.as_str()));
            let agent = build_http_agent(remaining);
            let mut resp = agent
                .post(url)
                .header("Authorization", auth_header.as_str())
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

fn build_http_agent(timeout: Duration) -> ureq::Agent {
    let builder = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .http_status_as_error(false)
        .max_redirects(0);
    #[cfg(not(feature = "test-chat"))]
    let builder = builder.https_only(true);
    builder.build().new_agent()
}

fn random_boundary() -> Result<String, VoiceError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| VoiceError::Failed(e.to_string()))?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("----zeroheadVoice{hex}"))
}

pub(crate) fn validate_api_url(raw: &str) -> Result<(), String> {
    if raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(
            "voice transcription API URL must not contain whitespace or control characters".into(),
        );
    }
    let parsed = url::Url::parse(raw)
        .map_err(|_| "voice transcription API URL is not a valid URL".to_owned())?;
    #[cfg(not(feature = "test-chat"))]
    if parsed.scheme() != "https" {
        return Err("voice transcription API URL must use https://".into());
    }
    #[cfg(feature = "test-chat")]
    if !matches!(parsed.scheme(), "https" | "http") {
        return Err("voice transcription API URL must use https://".into());
    }
    if parsed.host_str().is_none_or(str::is_empty) {
        return Err("voice transcription API URL must include a host".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("voice transcription API URL must not embed credentials".into());
    }
    Ok(())
}

fn transcode_to_wav(
    data_dir: &Path,
    input: &Path,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<TempAudioFile, VoiceError> {
    let out = TempAudioFile::create(data_dir, "wav", &[])?;
    let mut cmd = Command::new("ffmpeg");
    cmd.arg("-y")
        .arg("-i")
        .arg(input)
        .arg("-t")
        .arg(FFMPEG_MAX_DURATION_ARG)
        .arg("-fs")
        .arg(FFMPEG_MAX_OUTPUT_BYTES.to_string())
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
    let output = match run_command_with_deadline(cmd, deadline, cancel, "ffmpeg conversion") {
        Ok(output) => output,
        Err(CommandError::NotFound) => {
            return Err(VoiceError::Failed(
                "local transcription needs `ffmpeg` to convert this audio format to WAV; install ffmpeg or upload WAV audio".into(),
            ));
        }
        Err(CommandError::Cancelled) => return Err(VoiceError::Cancelled),
        Err(CommandError::TimedOut(msg) | CommandError::Other(msg)) => {
            return Err(VoiceError::Failed(msg));
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(VoiceError::Failed(format!(
            "could not convert audio to WAV with ffmpeg: {}",
            stderr.trim()
        )));
    }
    let meta = std::fs::metadata(out.path())
        .map_err(|e| VoiceError::Failed(format!("could not inspect converted WAV: {e}")))?;
    if meta.len() >= FFMPEG_MAX_OUTPUT_BYTES {
        return Err(VoiceError::TooLong);
    }
    let wav_bytes = std::fs::read(out.path())
        .map_err(|e| VoiceError::Failed(format!("could not read converted WAV: {e}")))?;
    check_wav_duration(&wav_bytes)?;
    Ok(out)
}

enum WhisperError {
    NotFound(String),
    Cancelled,
    TimedOut(String),
    Failed(String),
}

impl WhisperError {
    fn into_voice_error(self) -> VoiceError {
        match self {
            Self::Cancelled => VoiceError::Cancelled,
            Self::NotFound(msg) | Self::TimedOut(msg) | Self::Failed(msg) => {
                VoiceError::Failed(msg)
            }
        }
    }
}

fn run_whisper(
    program: &str,
    audio_path: &Path,
    deadline: Instant,
    cancel: &CancellationToken,
) -> Result<String, WhisperError> {
    let mut cmd = Command::new(program);
    cmd.arg("-f")
        .arg(audio_path)
        .arg("--no-timestamps")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let output =
        run_command_with_deadline(cmd, deadline, cancel, "local transcription").map_err(|err| {
            match err {
                CommandError::NotFound => WhisperError::NotFound(format!(
                    "local transcription binary `{program}` was not found"
                )),
                CommandError::Cancelled => WhisperError::Cancelled,
                CommandError::TimedOut(msg) => WhisperError::TimedOut(msg),
                CommandError::Other(msg) => WhisperError::Failed(msg),
            }
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(WhisperError::Failed(format!(
            "local transcription failed: {}",
            stderr.trim()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() {
        return Err(WhisperError::Failed(
            "transcription returned empty text".into(),
        ));
    }
    Ok(text)
}

struct CommandOutput {
    status: ExitStatus,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

enum CommandError {
    NotFound,
    Cancelled,
    TimedOut(String),
    Other(String),
}

fn drain_bounded<R: std::io::Read>(mut reader: R, cap: usize) -> Vec<u8> {
    let mut retained = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if retained.len() < cap {
                    let take = (cap - retained.len()).min(n);
                    retained.extend_from_slice(&buf[..take]);
                }
            }
        }
    }
    retained
}

/// Runs `cmd` while draining `stdout` and `stderr` concurrently on bounded reader threads so
/// output larger than the OS pipe buffer never deadlocks. Kills and reaps the child promptly on
/// `deadline` expiry or `cancel`.
fn run_command_with_deadline(
    mut cmd: Command,
    deadline: Instant,
    cancel: &CancellationToken,
    label: &str,
) -> Result<CommandOutput, CommandError> {
    if cancel.is_cancelled() {
        return Err(CommandError::Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(CommandError::TimedOut(format!("{label} timed out")));
    }
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CommandError::NotFound
        } else {
            CommandError::Other(format!("could not start {label}: {e}"))
        }
    })?;
    let stdout_handle = child
        .stdout
        .take()
        .map(|pipe| std::thread::spawn(move || drain_bounded(pipe, MAX_STDOUT_CAPTURE)));
    let stderr_handle = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || drain_bounded(pipe, MAX_STDERR_CAPTURE)));

    let status = loop {
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stdout_handle {
                let _ = h.join();
            }
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            return Err(CommandError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    return Err(CommandError::TimedOut(format!("{label} timed out")));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = stdout_handle {
                    let _ = h.join();
                }
                if let Some(h) = stderr_handle {
                    let _ = h.join();
                }
                return Err(CommandError::Other(format!("{label} wait failed: {e}")));
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok(CommandOutput {
        status,
        stdout,
        stderr,
    })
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

/// Strips `api_key` from a raw JSON payload before normal deserialization, immediately wrapping
/// the raw string in `Zeroizing` before trimming.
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
            let raw_secret = Zeroizing::new(s);
            let trimmed = Zeroizing::new(raw_secret.trim().to_owned());
            drop(raw_secret);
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
    cancel: &CancellationToken,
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
            let res = test_config(state, cancel).await?;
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

async fn test_config(state: &AppState, cancel: &CancellationToken) -> Outcome<VoiceTestResult> {
    if cancel.is_cancelled() {
        return Err(RpcError::conflict("voice check was cancelled").into());
    }
    let store = state.store.clone();
    let connectors = state.connectors.clone();
    let url_override = state.voice.api_url_override();
    let cancel = cancel.clone();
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
                let deadline = Instant::now() + WHISPER_TEST_TIMEOUT;
                match run_command_with_deadline(cmd, deadline, &cancel, "whisper check") {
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
                    Err(CommandError::Cancelled) => Ok(VoiceTestResult {
                        ok: false,
                        message: "Voice check was cancelled.".into(),
                    }),
                    Err(CommandError::NotFound) => Ok(VoiceTestResult {
                        ok: false,
                        message: format!("Local binary `{program}` was not found."),
                    }),
                    Err(CommandError::TimedOut(msg) | CommandError::Other(msg)) => {
                        Ok(VoiceTestResult {
                            ok: false,
                            message: msg,
                        })
                    }
                }
            }
            VoiceMode::Api => {
                if cancel.is_cancelled() {
                    return Ok(VoiceTestResult {
                        ok: false,
                        message: "Voice check was cancelled.".into(),
                    });
                }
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
                let auth_header = Zeroizing::new(format!("Bearer {}", key.as_str()));
                let agent = build_http_agent(Duration::from_secs(15));
                match agent
                    .get(&probe_url)
                    .header("Authorization", auth_header.as_str())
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

    fn wav_with_rate_and_data(byte_rate: u32, data_bytes: u32) -> Vec<u8> {
        let mut wav = Vec::with_capacity(44);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&36u32.to_le_bytes());
        wav.extend_from_slice(b"WAVE");
        wav.extend_from_slice(b"fmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&16000u32.to_le_bytes());
        wav.extend_from_slice(&byte_rate.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_bytes.to_le_bytes());
        wav
    }

    fn flac_with_rate_and_samples(sample_rate: u32, total_samples: u64) -> Vec<u8> {
        let mut flac = vec![0u8; 42];
        flac[0..4].copy_from_slice(b"fLaC");
        flac[4] = 0x80; // last block, type 0 (STREAMINFO)
        flac[7] = 34; // STREAMINFO length
        let packed = ((sample_rate as u64) << 44) | (total_samples & ((1u64 << 36) - 1));
        flac[18..26].copy_from_slice(&packed.to_be_bytes());
        flac
    }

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
    fn wav_and_flac_duration_checks_enforce_300s_limit() {
        // 300s exact WAV passes; 301s fails; zero byte rate fails.
        assert_eq!(
            check_wav_duration(&wav_with_rate_and_data(32_000, 9_600_000)).unwrap(),
            300
        );
        assert!(matches!(
            check_wav_duration(&wav_with_rate_and_data(32_000, 9_632_000)),
            Err(VoiceError::TooLong)
        ));
        assert!(matches!(
            check_wav_duration(&wav_with_rate_and_data(0, 100)),
            Err(VoiceError::InvalidAudio(_))
        ));

        // 300s exact FLAC passes; 301s fails; zero sample rate fails.
        assert_eq!(
            check_flac_duration(&flac_with_rate_and_samples(16_000, 4_800_000)).unwrap(),
            Some(300)
        );
        assert!(matches!(
            check_flac_duration(&flac_with_rate_and_samples(16_000, 4_816_000)),
            Err(VoiceError::TooLong)
        ));
        assert!(matches!(
            check_flac_duration(&flac_with_rate_and_samples(0, 100)),
            Err(VoiceError::InvalidAudio(_))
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
    fn validate_api_url_rejects_credentials_whitespace_and_missing_host() {
        assert!(validate_api_url("https://api.openai.com/v1/audio/transcriptions").is_ok());
        assert!(validate_api_url("https://user:pass@api.openai.com/v1").is_err());
        assert!(validate_api_url("https://user@api.openai.com/v1").is_err());
        assert!(validate_api_url("https://api.openai.com/v1 bad").is_err());
        assert!(validate_api_url("https://").is_err());
        assert!(validate_api_url("ftp://api.openai.com/v1").is_err());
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
                let dir_mode = std::fs::metadata(dir.path().join("tmp"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(dir_mode, 0o700);
                let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600);
            }
        }
        assert!(!path.exists(), "temp file must be removed on drop");
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_tmp_dir_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("tmp")).unwrap();
        assert!(ensure_private_tmp_dir(dir.path()).is_err());
        assert!(TempAudioFile::create(dir.path(), "wav", b"RIFF").is_err());
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn command_drains_large_stdout_stderr_without_deadlock_and_honors_timeout() {
        // Write > 128 KiB to both stdout and stderr (well above 64 KiB Linux pipe buffer).
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg("dd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'a'; dd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'b' >&2")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let cancel = CancellationToken::new();
        let out = run_command_with_deadline(
            cmd,
            Instant::now() + Duration::from_secs(10),
            &cancel,
            "large-output",
        )
        .ok()
        .expect("should finish without deadlocking");
        assert!(out.status.success());
        assert_eq!(out.stdout.len(), 200 * 1024);
        assert_eq!(out.stderr.len(), MAX_STDERR_CAPTURE);

        // Timeout kills and reaps sleeping process promptly.
        let mut slow = Command::new("sleep");
        slow.arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let started = Instant::now();
        let res = run_command_with_deadline(
            slow,
            Instant::now() + Duration::from_millis(120),
            &cancel,
            "slow-cmd",
        );
        assert!(matches!(res, Err(CommandError::TimedOut(_))));
        assert!(started.elapsed() < Duration::from_secs(3));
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

        // ApiKeyUpdate Debug never leaks secret, and raw untrimmed string is zeroized.
        let mut raw = serde_json::json!({ "api_key": format!("  {plain}  "), "mode": "api" });
        let extracted = take_voice_api_key(&mut raw).map_err(|f| f.0).unwrap();
        assert!(raw.get("api_key").is_none());
        assert!(!format!("{extracted:?}").contains(plain));
    }
}
