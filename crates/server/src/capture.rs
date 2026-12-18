//! Connect-safe chunked Quick Capture RPCs (`capture.*` and `people.resolve`, API level 53).
//!
//! Reuses the chunked RPC staging architecture of `crate::attachments`: audio chunks arrive as
//! base64 slices of up to 512 KiB, are appended sequentially to an owner-only (`0600`) staging file
//! inside a verified non-symlink `<data dir>/tmp/` directory (`0700` on Unix), and are removed
//! immediately via RAII drop guards on finish, abort, idle expiry, voice-config drift, I/O error,
//! or graceful server shutdown.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use ct_codecs::{Base64, Decoder as _};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use tokio_util::sync::CancellationToken;
use zerohead_core::{
    Actor, CAPTURE_AUDIO_CHUNK_BYTES, CaptureAudioAbortParams, CaptureAudioAbortResult,
    CaptureAudioChunkParams, CaptureAudioChunkResult, CaptureAudioFinishParams,
    CaptureAudioFinishResult, CaptureAudioStartParams, CaptureAudioStartResult,
    CaptureCreateParams, CaptureCreateResult, CaptureHandoffMode, CompanyId, Event,
    PeopleResolutionResult, PeopleResolveParams, PeopleResolveResult, PersonMatchCandidate,
    RpcError, TaskId, TaskKind, TaskPriority, TaskStatus, VoiceMode, now_ms,
};
use zerohead_engine::memory::{author_for_user, to_core_change};
use zerohead_memory::{
    DEFAULT_MAX_CANDIDATES, NoteFrontmatter, PersonFrontmatter, PersonResolution,
    derive_note_title, resolve_mentions, resolve_person, validate_handle_key, validate_path,
};
use zerohead_store::{NewTask, StoredVoiceConfig};

use crate::AppState;
use crate::composio::blocking;
use crate::rpc::{self, Access, Outcome};
use crate::voice::{
    MAX_VOICE_BYTES, MAX_VOICE_DURATION_S, VoiceError, ensure_private_tmp_dir, open_private_file,
    open_voice_key, sniff_audio_format, transcribe_audio_with_settings,
};

/// Maximum concurrent staged/transcribing audio sessions per install.
const MAX_CAPTURE_SESSIONS: usize = 4;
/// Idle staged uploads are automatically reaped after 5 minutes.
const CAPTURE_IDLE_TIMEOUT: Duration = Duration::from_secs(300);
/// Exact padded base64 byte length of 512 KiB (`524_288.div_ceil(3) * 4`).
const MAX_CHUNK_BASE64_BYTES: usize = (CAPTURE_AUDIO_CHUNK_BYTES as usize).div_ceil(3) * 4;

/// Maximum number of queries accepted by `people.resolve` in one RPC call.
const MAX_RESOLVE_QUERIES: usize = 64;
/// Maximum character length of a single `people.resolve` / MCP `people_resolve` query.
pub(crate) const MAX_QUERY_CHARS: usize = 256;
/// Maximum new people created alongside a single `capture.create`.
const MAX_CREATE_PEOPLE: usize = 32;
/// Maximum `people_paths` references attached to a single `capture.create`.
const MAX_PEOPLE_PATHS: usize = 64;
/// Maximum tags attached to a single `capture.create`.
const MAX_TAGS: usize = 32;
const MAX_TAG_CHARS: usize = 64;
const MAX_TITLE_CHARS: usize = 200;
const MAX_PERSON_NAME_CHARS: usize = 120;
const MAX_PERSON_FIELD_CHARS: usize = 200;
const MAX_PERSON_NOTES_CHARS: usize = 16_384;
const MAX_PERSON_ALIASES: usize = 32;
const MAX_PERSON_HANDLES: usize = 16;
const MAX_HANDLE_KEY_CHARS: usize = 40;

const VOICE_CONFIG_CHANGED_MSG: &str =
    "voice settings changed or were disabled during upload; please upload again";

/// RAII staging file path that always unlinks on drop.
pub(crate) struct StagedCaptureFile {
    path: PathBuf,
}

impl StagedCaptureFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagedCaptureFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// RAII permit holding one of the install-wide [`MAX_CAPTURE_SESSIONS`] slots while a finished
/// upload is being transcribed and cleaned up.
pub(crate) struct CaptureSlotGuard {
    inner: Arc<StdMutex<CaptureInner>>,
    drained: Arc<tokio::sync::Notify>,
}

impl Drop for CaptureSlotGuard {
    fn drop(&mut self) {
        let is_zero = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            inner.in_flight = inner.in_flight.saturating_sub(1);
            inner.in_flight == 0
        };
        if is_zero {
            self.drained.notify_waiters();
        }
    }
}

struct CaptureSession {
    company_id: Option<CompanyId>,
    total_bytes: u64,
    received_bytes: u64,
    duration_s: Option<u32>,
    config_fingerprint: [u8; 32],
    file: Option<File>,
    staging: StagedCaptureFile,
    updated_at: Instant,
}

struct CaptureInner {
    sessions: HashMap<String, CaptureSession>,
    in_flight: usize,
    closed: bool,
}

/// Manages active chunked Quick Capture audio staging sessions for the install.
pub(crate) struct CaptureUploadManager {
    inner: Arc<StdMutex<CaptureInner>>,
    drained: Arc<tokio::sync::Notify>,
}

pub(crate) struct FinishedCapture {
    pub company_id: Option<CompanyId>,
    pub duration_s: Option<u32>,
    pub staging: StagedCaptureFile,
    pub _slot: CaptureSlotGuard,
}

impl CaptureUploadManager {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(StdMutex::new(CaptureInner {
                sessions: HashMap::new(),
                in_flight: 0,
                closed: false,
            })),
            drained: Arc::new(tokio::sync::Notify::new()),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CaptureInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Marks the manager closed, drains all active staging sessions, and immediately unlinks their
    /// backing files. Safe to call multiple times during graceful shutdown.
    pub(crate) fn shutdown(&self) {
        let drained: Vec<CaptureSession> = {
            let mut inner = self.lock();
            inner.closed = true;
            inner.sessions.drain().map(|(_, s)| s).collect()
        };
        drop(drained);
    }

    /// Returns the number of currently in-flight transcriptions holding a concurrency slot.
    pub(crate) fn in_flight_count(&self) -> usize {
        self.lock().in_flight
    }

    /// Waits up to `timeout` for all in-flight transcriptions (`in_flight == 0`) to finish and
    /// unwind their temporary files during graceful shutdown. Returns `true` if drained, or
    /// `false` if `timeout` elapsed with transcriptions still in flight.
    pub(crate) async fn wait_drained(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.drained.notified();
            // Register as a waiter before checking `in_flight` so a concurrent `notify_waiters()`
            // cannot be missed between releasing the lock and awaiting `notified`.
            tokio::pin!(notified);
            notified.as_mut().enable();
            {
                let inner = self.lock();
                if inner.in_flight == 0 {
                    return true;
                }
            }
            let Some(remaining) = deadline.checked_duration_since(tokio::time::Instant::now())
            else {
                return false;
            };
            if remaining.is_zero() || tokio::time::timeout(remaining, notified).await.is_err() {
                return false;
            }
        }
    }

    pub(crate) fn begin(
        &self,
        data_dir: &Path,
        company_id: Option<CompanyId>,
        total_bytes: u64,
        duration_s: Option<u32>,
        config_fingerprint: [u8; 32],
    ) -> Outcome<CaptureAudioStartResult> {
        if total_bytes == 0 {
            return Err(RpcError::invalid("`total_bytes` must be greater than zero").into());
        }
        if total_bytes > MAX_VOICE_BYTES as u64 {
            return Err(RpcError::invalid("voice audio is too large (limit is 10 MiB)").into());
        }
        if duration_s.is_some_and(|d| d > MAX_VOICE_DURATION_S) {
            return Err(RpcError::invalid("voice audio is too long (limit is 5 minutes)").into());
        }

        let mut inner = self.lock();
        if inner.closed {
            return Err(RpcError::conflict("server is shutting down").into());
        }
        sweep_expired_locked(&mut inner, CAPTURE_IDLE_TIMEOUT);
        if inner.sessions.len() + inner.in_flight >= MAX_CAPTURE_SESSIONS {
            return Err(RpcError::conflict(
                "too many active audio uploads (limit is 4); finish or abort one first",
            )
            .into());
        }

        let tmp_dir = ensure_private_tmp_dir(data_dir)
            .map_err(|_| RpcError::internal("could not create staging directory"))?;
        let mut rand_bytes = [0u8; 12];
        getrandom::fill(&mut rand_bytes)
            .map_err(|_| RpcError::internal("could not generate upload id"))?;
        let upload_id: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let path = tmp_dir.join(format!("capture-stage-{upload_id}.tmp"));
        let file = open_private_file(&path)
            .map_err(|_| RpcError::internal("could not create private staging file"))?;
        let staging = StagedCaptureFile { path };

        inner.sessions.insert(
            upload_id.clone(),
            CaptureSession {
                company_id,
                total_bytes,
                received_bytes: 0,
                duration_s,
                config_fingerprint,
                file: Some(file),
                staging,
                updated_at: Instant::now(),
            },
        );
        Ok(CaptureAudioStartResult {
            upload_id,
            chunk_size: CAPTURE_AUDIO_CHUNK_BYTES,
        })
    }

    pub(crate) fn write_chunk(
        &self,
        upload_id: &str,
        offset: u64,
        data: &[u8],
        current_fingerprint: Option<[u8; 32]>,
    ) -> Outcome<CaptureAudioChunkResult> {
        if data.is_empty() {
            return Err(RpcError::invalid("audio chunk cannot be empty").into());
        }
        if data.len() > CAPTURE_AUDIO_CHUNK_BYTES as usize {
            return Err(RpcError::invalid("audio chunk exceeds 512 KiB limit").into());
        }
        let mut inner = self.lock();
        if inner.closed {
            return Err(RpcError::conflict("server is shutting down").into());
        }
        sweep_expired_locked(&mut inner, CAPTURE_IDLE_TIMEOUT);
        let Some(session) = inner.sessions.get_mut(upload_id) else {
            return Err(RpcError::not_found("audio upload session not found").into());
        };
        if current_fingerprint != Some(session.config_fingerprint) {
            let _removed = inner.sessions.remove(upload_id);
            return Err(RpcError::conflict(VOICE_CONFIG_CHANGED_MSG).into());
        }
        if offset != session.received_bytes {
            return Err(RpcError::invalid(format!(
                "chunk offset mismatch: expected {}, got {offset}",
                session.received_bytes
            ))
            .into());
        }
        let next = session.received_bytes.saturating_add(data.len() as u64);
        if next > session.total_bytes || next > MAX_VOICE_BYTES as u64 {
            return Err(RpcError::invalid("audio chunk exceeds declared size").into());
        }
        let Some(file) = session.file.as_mut() else {
            let _removed = inner.sessions.remove(upload_id);
            return Err(RpcError::conflict("audio upload session is already closed").into());
        };
        if file.write_all(data).is_err() {
            // Drop the session immediately on staging I/O failure so a partial write cannot
            // corrupt `received_bytes` accounting.
            let _removed = inner.sessions.remove(upload_id);
            return Err(RpcError::internal("could not write audio chunk").into());
        }
        session.received_bytes = next;
        session.updated_at = Instant::now();
        Ok(CaptureAudioChunkResult {
            received_bytes: next,
        })
    }

    pub(crate) fn take_finished(
        &self,
        upload_id: &str,
        current_fingerprint: Option<[u8; 32]>,
    ) -> Outcome<FinishedCapture> {
        let mut inner = self.lock();
        if inner.closed {
            return Err(RpcError::conflict("server is shutting down").into());
        }
        sweep_expired_locked(&mut inner, CAPTURE_IDLE_TIMEOUT);
        let Some(mut session) = inner.sessions.remove(upload_id) else {
            return Err(RpcError::not_found("audio upload session not found").into());
        };
        if current_fingerprint != Some(session.config_fingerprint) {
            return Err(RpcError::conflict(VOICE_CONFIG_CHANGED_MSG).into());
        }
        if session.received_bytes != session.total_bytes {
            return Err(RpcError::invalid(format!(
                "incomplete audio upload: received {} of {} bytes",
                session.received_bytes, session.total_bytes
            ))
            .into());
        }
        if let Some(file) = session.file.take()
            && file.sync_all().is_err()
        {
            return Err(RpcError::internal("could not flush staged audio").into());
        }
        let actual_len = std::fs::metadata(session.staging.path())
            .map_err(|_| RpcError::internal("could not verify staged audio size"))?
            .len();
        if actual_len != session.total_bytes || actual_len != session.received_bytes {
            return Err(RpcError::internal("staged audio file size mismatch").into());
        }
        inner.in_flight += 1;
        let slot = CaptureSlotGuard {
            inner: self.inner.clone(),
            drained: self.drained.clone(),
        };
        Ok(FinishedCapture {
            company_id: session.company_id,
            duration_s: session.duration_s,
            staging: session.staging,
            _slot: slot,
        })
    }

    pub(crate) fn abort(&self, upload_id: &str) -> bool {
        let mut inner = self.lock();
        inner.sessions.remove(upload_id).is_some()
    }

    pub(crate) fn expire(&self) {
        let mut inner = self.lock();
        sweep_expired_locked(&mut inner, CAPTURE_IDLE_TIMEOUT);
    }

    #[cfg(test)]
    fn expire_with_timeout(&self, timeout: Duration) {
        let mut inner = self.lock();
        sweep_expired_locked(&mut inner, timeout);
    }
}

/// Computes a stable SHA-256 fingerprint of the effective voice configuration (excluding
/// `updated_at`) so uploads detect mid-flight config changes or disables without logging secrets.
fn voice_config_fingerprint(cfg: &StoredVoiceConfig, url_override: Option<&str>) -> [u8; 32] {
    fn feed_str(hasher: &mut Sha256, s: &str) {
        hasher.update((s.len() as u64).to_le_bytes());
        hasher.update(s.as_bytes());
    }
    fn feed_opt(hasher: &mut Sha256, opt: Option<&str>) {
        match opt {
            Some(s) => {
                hasher.update([1u8]);
                feed_str(hasher, s);
            }
            None => hasher.update([0u8]),
        }
    }
    let mut hasher = Sha256::new();
    feed_str(&mut hasher, cfg.mode.as_str());
    feed_str(&mut hasher, &cfg.provider);
    feed_opt(&mut hasher, cfg.whisper_path.as_deref());
    feed_opt(&mut hasher, url_override.or(cfg.api_url.as_deref()));
    feed_opt(&mut hasher, cfg.api_key_sealed.as_deref());
    hasher.finalize().into()
}

fn current_active_fingerprint(state: &AppState) -> Outcome<Option<(StoredVoiceConfig, [u8; 32])>> {
    let cfg = state.store.get_voice_config()?;
    if cfg.mode == VoiceMode::Off {
        return Ok(None);
    }
    let url_override = state.voice.api_url_override();
    let fp = voice_config_fingerprint(&cfg, url_override.as_deref());
    Ok(Some((cfg, fp)))
}

fn sweep_expired_locked(inner: &mut CaptureInner, timeout: Duration) {
    let now = Instant::now();
    inner
        .sessions
        .retain(|_, session| now.saturating_duration_since(session.updated_at) < timeout);
}

/// Periodically reaps idle Quick Capture staging sessions.
pub(crate) async fn expire_captures(captures: Arc<CaptureUploadManager>, stop: CancellationToken) {
    let mut timer = tokio::time::interval(Duration::from_secs(60));
    loop {
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = timer.tick() => {
                if let Err(error) = tokio::task::spawn_blocking({
                    let captures = captures.clone();
                    move || captures.expire()
                }).await {
                    tracing::warn!(%error, "capture upload expiry failed");
                }
            }
        }
    }
}

/// Dispatches `capture.*` and `people.resolve` RPC methods.
pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    raw: Value,
    cancel: &CancellationToken,
) -> Outcome<Value> {
    match method {
        "capture.audio_start" => {
            let p: CaptureAudioStartParams = rpc::params(raw)?;
            let st = state.clone();
            let res = blocking(move || audio_start(&st, p)).await?;
            rpc::result(res)
        }
        "capture.audio_chunk" => {
            let p: CaptureAudioChunkParams = rpc::params(raw)?;
            if p.data_base64.len() > MAX_CHUNK_BASE64_BYTES {
                return Err(RpcError::invalid(
                    "`data_base64` exceeds the maximum encoded 512 KiB chunk size",
                )
                .into());
            }
            let decoded = Base64::decode_to_vec(p.data_base64.as_bytes(), None)
                .map_err(|_| RpcError::invalid("`data_base64` is not valid base64"))?;
            let st = state.clone();
            let upload_id = p.upload_id;
            let offset = p.offset;
            let res = blocking(move || {
                let fp = current_active_fingerprint(&st)?.map(|(_, fp)| fp);
                st.captures.write_chunk(&upload_id, offset, &decoded, fp)
            })
            .await?;
            rpc::result(res)
        }
        "capture.audio_finish" => {
            let p: CaptureAudioFinishParams = rpc::params(raw)?;
            let st = state.clone();
            let cancel = cancel.clone();
            let res = blocking(move || audio_finish(&st, p, &cancel)).await?;
            rpc::result(res)
        }
        "capture.audio_abort" => {
            let p: CaptureAudioAbortParams = rpc::params(raw)?;
            let captures = state.captures.clone();
            let aborted = blocking(move || Ok(captures.abort(&p.upload_id))).await?;
            rpc::result(CaptureAudioAbortResult { aborted })
        }
        "capture.create" => {
            let p: CaptureCreateParams = rpc::params(raw)?;
            let st = state.clone();
            let res = blocking(move || capture_create(&st, p)).await?;
            rpc::result(res)
        }
        "people.resolve" => {
            let p: PeopleResolveParams = rpc::params(raw)?;
            let st = state.clone();
            let res = blocking(move || people_resolve(&st, p)).await?;
            rpc::result(res)
        }
        _ => Err(RpcError::invalid(format!("unknown method `{method}`")).into()),
    }
}

fn audio_start(state: &AppState, p: CaptureAudioStartParams) -> Outcome<CaptureAudioStartResult> {
    let Some((_, fp)) = current_active_fingerprint(state)? else {
        return Err(RpcError::conflict(
            "voice transcription is turned off; enable it in voice settings first",
        )
        .into());
    };
    if let Some(cid) = &p.company_id {
        state.store.get_company(cid)?;
    }
    state.captures.begin(
        state.store.root(),
        p.company_id,
        p.total_bytes,
        p.duration_s,
        fp,
    )
}

fn audio_finish(
    state: &AppState,
    p: CaptureAudioFinishParams,
    cancel: &CancellationToken,
) -> Outcome<CaptureAudioFinishResult> {
    if cancel.is_cancelled() {
        let _ = state.captures.abort(&p.upload_id);
        return Err(RpcError::conflict("voice transcription was cancelled").into());
    }
    let active = current_active_fingerprint(state)?;
    let fp = active.as_ref().map(|(_, fp)| *fp);
    let finished = state.captures.take_finished(&p.upload_id, fp)?;
    let (voice_cfg, _) = active.ok_or_else(|| RpcError::conflict(VOICE_CONFIG_CHANGED_MSG))?;
    let _slot_guard = finished._slot;
    let staging_guard = finished.staging;

    let company_id = match (finished.company_id, p.company_id) {
        (Some(started), Some(finish)) if started != finish => {
            return Err(RpcError::invalid(
                "`company_id` does not match the company used in `capture.audio_start`",
            )
            .into());
        }
        (Some(started), _) => Some(started),
        (None, Some(finish)) => Some(finish),
        (None, None) => None,
    };

    let audio_bytes = std::fs::read(staging_guard.path())
        .map_err(|_| RpcError::internal("could not read staged audio"))?;
    // Remove the staging file immediately once read into memory so it never remains on disk
    // while format sniffing or transcription runs.
    drop(staging_guard);
    if sniff_audio_format(&audio_bytes).is_none() {
        return Err(RpcError::invalid(
            "unsupported audio format; send WAV, WebM, Ogg, MP4/M4A, FLAC, or MP3",
        )
        .into());
    }
    if cancel.is_cancelled() {
        return Err(RpcError::conflict("voice transcription was cancelled").into());
    }

    let api_key = match voice_cfg.api_key_sealed.as_deref() {
        Some(sealed) => state
            .connectors
            .key()
            .ok()
            .and_then(|v| open_voice_key(&v, sealed).ok()),
        None => None,
    };
    let url_override = state.voice.api_url_override();
    let api_url = url_override.as_deref().or(voice_cfg.api_url.as_deref());
    let transcript = transcribe_audio_with_settings(
        state.store.root(),
        voice_cfg.mode,
        voice_cfg.whisper_path.as_deref(),
        api_url,
        &audio_bytes,
        api_key.as_ref(),
        cancel,
    )
    .map_err(|err| match err {
        VoiceError::Disabled | VoiceError::Cancelled => RpcError::conflict(err.to_string()),
        VoiceError::TooLarge | VoiceError::TooLong | VoiceError::InvalidAudio(_) => {
            RpcError::invalid(err.to_string())
        }
        VoiceError::Failed(msg) => RpcError::internal(msg),
    })?;

    if cancel.is_cancelled() {
        return Err(RpcError::conflict("voice transcription was cancelled").into());
    }
    let people_matches = if let Some(cid) = company_id {
        resolve_mentions_for_company(state, &cid, &transcript)?
    } else {
        Vec::new()
    };

    Ok(CaptureAudioFinishResult {
        transcript,
        duration_s: finished.duration_s,
        people_matches,
    })
}

/// Extracts candidate person mentions from `text` and resolves them against `company_id`'s
/// `people/` index using the shared 3-tier resolver.
pub(crate) fn resolve_mentions_for_company(
    state: &AppState,
    company_id: &CompanyId,
    text: &str,
) -> Outcome<Vec<PeopleResolutionResult>> {
    let (repo, _) = rpc::open_memory(state, company_id, None, Access::Read)?;
    let people = repo.list_people_meta().map_err(rpc::memory_err(&repo))?;
    Ok(resolve_mentions(&people, text, DEFAULT_MAX_CANDIDATES)
        .into_iter()
        .map(to_core_resolution)
        .collect())
}

fn check_max_chars(value: &str, max: usize, field: &str) -> Outcome<()> {
    if value.chars().count() > max {
        return Err(RpcError::invalid(format!("`{field}` exceeds {max} characters")).into());
    }
    Ok(())
}

/// Validates that capture text is non-empty and fits within the memory page size bound.
pub(crate) fn validate_capture_text(text: &str) -> Outcome<()> {
    if text.trim().is_empty() {
        return Err(RpcError::invalid("`text` cannot be empty").into());
    }
    if text.len() > zerohead_memory::MAX_PAGE_BYTES {
        return Err(RpcError::invalid(format!(
            "note text exceeds the {} KiB limit",
            zerohead_memory::MAX_PAGE_BYTES / 1024
        ))
        .into());
    }
    Ok(())
}

pub(crate) fn capture_create(
    state: &AppState,
    p: CaptureCreateParams,
) -> Outcome<CaptureCreateResult> {
    validate_capture_text(&p.text)?;
    let source = p.source.trim();
    if source.is_empty() || source.contains(['\r', '\n']) || source.chars().count() > 64 {
        return Err(RpcError::invalid("`source` must be a non-empty single-line string").into());
    }
    if p.audio_duration_s.is_some_and(|d| d > MAX_VOICE_DURATION_S) {
        return Err(RpcError::invalid("`audio_duration_s` exceeds 5 minutes").into());
    }
    if let Some(raw_title) = p.title.as_deref() {
        check_max_chars(raw_title.trim(), MAX_TITLE_CHARS, "title")?;
    }

    let raw_people_paths = p.people_paths.unwrap_or_default();
    if raw_people_paths.len() > MAX_PEOPLE_PATHS {
        return Err(RpcError::invalid(format!(
            "`people_paths` exceeds the maximum of {MAX_PEOPLE_PATHS} entries"
        ))
        .into());
    }
    let mut people_paths = Vec::with_capacity(raw_people_paths.len());
    let mut seen_people: HashSet<String> = HashSet::with_capacity(raw_people_paths.len());
    for raw_path in raw_people_paths {
        let validated = validate_path(&raw_path)
            .map_err(|_| RpcError::invalid(format!("invalid person path: {raw_path}")))?;
        if !validated.starts_with("people/") {
            return Err(RpcError::invalid(format!(
                "`people_paths` entries must live under `people/`: {raw_path}"
            ))
            .into());
        }
        if seen_people.insert(validated.clone()) {
            people_paths.push(validated);
        }
    }

    let raw_tags = p.tags.unwrap_or_default();
    if raw_tags.len() > MAX_TAGS {
        return Err(
            RpcError::invalid(format!("`tags` exceeds the maximum of {MAX_TAGS} entries")).into(),
        );
    }
    let mut tags = Vec::with_capacity(raw_tags.len());
    for tag in raw_tags {
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            check_max_chars(trimmed, MAX_TAG_CHARS, "tags[]")?;
            tags.push(trimmed.to_owned());
        }
    }

    let raw_create_people = p.create_people.unwrap_or_default();
    if raw_create_people.len() > MAX_CREATE_PEOPLE {
        return Err(RpcError::invalid(format!(
            "`create_people` exceeds the maximum of {MAX_CREATE_PEOPLE} entries"
        ))
        .into());
    }
    let mut new_people = Vec::with_capacity(raw_create_people.len());
    for cp in raw_create_people {
        let name = cp.name.trim();
        if name.is_empty() || name.contains(['\r', '\n']) {
            return Err(
                RpcError::invalid("each created person requires a single-line `name`").into(),
            );
        }
        check_max_chars(name, MAX_PERSON_NAME_CHARS, "create_people[].name")?;
        let aliases = cp.aliases.unwrap_or_default();
        if aliases.len() > MAX_PERSON_ALIASES {
            return Err(RpcError::invalid(format!(
                "`create_people[].aliases` exceeds {MAX_PERSON_ALIASES} entries"
            ))
            .into());
        }
        for alias in &aliases {
            check_max_chars(
                alias.trim(),
                MAX_PERSON_NAME_CHARS,
                "create_people[].aliases[]",
            )?;
        }
        if let Some(email) = &cp.email {
            check_max_chars(
                email.trim(),
                MAX_PERSON_FIELD_CHARS,
                "create_people[].email",
            )?;
        }
        if let Some(phone) = &cp.phone {
            check_max_chars(
                phone.trim(),
                MAX_PERSON_FIELD_CHARS,
                "create_people[].phone",
            )?;
        }
        if let Some(role) = &cp.role {
            check_max_chars(role.trim(), MAX_PERSON_FIELD_CHARS, "create_people[].role")?;
        }
        if let Some(notes) = &cp.notes {
            check_max_chars(notes, MAX_PERSON_NOTES_CHARS, "create_people[].notes")?;
        }
        let handles = cp.handles.unwrap_or_default();
        if handles.len() > MAX_PERSON_HANDLES {
            return Err(RpcError::invalid(format!(
                "`create_people[].handles` exceeds {MAX_PERSON_HANDLES} entries"
            ))
            .into());
        }
        for (k, v) in &handles {
            let kt = k.trim();
            check_max_chars(kt, MAX_HANDLE_KEY_CHARS, "create_people[].handles key")?;
            validate_handle_key(kt).map_err(RpcError::invalid)?;
            check_max_chars(
                v.trim(),
                MAX_PERSON_FIELD_CHARS,
                "create_people[].handles value",
            )?;
        }
        new_people.push((
            PersonFrontmatter {
                name: name.to_owned(),
                aliases,
                email: cp.email,
                phone: cp.phone,
                role: cp.role,
                handles,
            },
            cp.notes,
        ));
    }

    // Validate the handoff target is a live, non-archived agent BEFORE mutating memory so retries
    // cannot duplicate captures on a missing/archived/deleted agent.
    let db = state.store.company(&p.company_id)?;
    let handoff_agent = match &p.handoff_agent_id {
        Some(agent_id) => Some(db.get_working_agent(agent_id)?),
        None => None,
    };

    let title = p
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| derive_note_title(&p.text));

    let note_fm = NoteFrontmatter {
        captured_at: now_ms(),
        source: source.to_owned(),
        people: people_paths,
        tags,
        audio_duration_s: p.audio_duration_s,
        disambiguation_pending: p.disambiguation_pending.unwrap_or(false),
    };

    let (repo, scope) = rpc::open_memory(state, &p.company_id, None, Access::Write)?;
    let written = repo
        .write_capture(
            &new_people,
            note_fm,
            &title,
            &p.text,
            &author_for_user(),
            &format!("Quick capture: {title}"),
        )
        .map_err(rpc::memory_err(&repo))?;

    let change = to_core_change(written.change);
    if change.changed {
        rpc::log_memory_activity(
            &db,
            &Actor::User,
            "memory.written",
            "memory",
            &written.note_path,
            rpc::memory_details(&change.id, &scope),
        );
        state.engine.publish(&p.company_id, scope.changed(change));
    }

    let handoff_mode = p.handoff_mode.unwrap_or_default();
    let (task_id, handoff_error) = if let Some(agent) = handoff_agent {
        let body = format!(
            "Captured note: `{}`\n\n{}",
            written.note_path,
            p.text.trim()
        );
        match run_handoff(
            state,
            &db,
            &p.company_id,
            &agent,
            handoff_mode,
            &title,
            &body,
        ) {
            Ok(id) => (Some(id), None),
            Err(err) => {
                tracing::warn!(error = %err, note = %written.note_path, "post-commit capture handoff failed");
                (None, Some(err))
            }
        }
    } else {
        (None, None)
    };

    Ok(CaptureCreateResult {
        note_path: written.note_path,
        revision: written.revision,
        created_people: written.created_people,
        task_id,
        handoff_error,
    })
}

fn run_handoff(
    state: &AppState,
    db: &zerohead_store::CompanyDb,
    company_id: &CompanyId,
    agent: &zerohead_core::Agent,
    handoff_mode: CaptureHandoffMode,
    title: &str,
    body: &str,
) -> Result<TaskId, String> {
    if agent.independent && handoff_mode == CaptureHandoffMode::AssistantThread {
        let existing = db
            .list_chat_threads(Some(&agent.id), false)
            .map_err(|e| e.to_string())?;
        if let Some(summary) = existing.first() {
            let (thread, comment) = db
                .send_chat_message(&summary.id, body)
                .map_err(|e| e.to_string())?;
            let id = thread.id.clone();
            state
                .engine
                .publish(company_id, Event::TaskUpdated { task: thread });
            state
                .engine
                .publish(company_id, Event::CommentCreated { comment });
            Ok(id)
        } else {
            let (thread, comment) = db
                .create_chat_thread(&agent.id, body, Some(title))
                .map_err(|e| e.to_string())?;
            let id = thread.id.clone();
            state
                .engine
                .publish(company_id, Event::TaskCreated { task: thread });
            state
                .engine
                .publish(company_id, Event::CommentCreated { comment });
            Ok(id)
        }
    } else {
        let new_task = NewTask {
            title: title.to_owned(),
            description: body.to_owned(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            inherit_default_project: true,
            assignee_agent_id: Some(agent.id.clone()),
            assignee_team_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            blocked_by: Vec::new(),
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
        };
        let task = state
            .engine
            .create_task_with_uploads(company_id, new_task, &[])
            .map_err(|e| e.to_string())?;
        Ok(task.id)
    }
}

fn people_resolve(state: &AppState, p: PeopleResolveParams) -> Outcome<PeopleResolveResult> {
    if p.queries.len() > MAX_RESOLVE_QUERIES {
        return Err(RpcError::invalid(format!(
            "`queries` exceeds the maximum of {MAX_RESOLVE_QUERIES} entries"
        ))
        .into());
    }
    for q in &p.queries {
        check_max_chars(q, MAX_QUERY_CHARS, "queries[]")?;
    }
    let limit = p
        .limit
        .map(|l| l.clamp(1, 50) as usize)
        .unwrap_or(DEFAULT_MAX_CANDIDATES);
    let (repo, _) = rpc::open_memory(state, &p.company_id, None, Access::Read)?;
    let people = repo.list_people_meta().map_err(rpc::memory_err(&repo))?;
    let results = p
        .queries
        .iter()
        .map(|q| to_core_resolution(resolve_person(&people, q, limit)))
        .collect();
    Ok(PeopleResolveResult { results })
}

pub(crate) fn to_core_resolution(res: PersonResolution) -> PeopleResolutionResult {
    PeopleResolutionResult {
        query: res.query,
        candidates: res
            .candidates
            .into_iter()
            .map(|c| PersonMatchCandidate {
                path: c.path,
                slug: c.slug,
                name: c.name,
                email: c.email,
                role: c.role,
                confidence: c.confidence,
                tier: c.tier.to_owned(),
                matched_field: c.matched_field,
                matched_value: c.matched_value,
            })
            .collect(),
        requires_disambiguation: res.requires_disambiguation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP_A: [u8; 32] = [1u8; 32];
    const FP_B: [u8; 32] = [2u8; 32];

    #[test]
    fn staging_enforces_cap_offsets_size_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = CaptureUploadManager::new();

        // Fill up to MAX_CAPTURE_SESSIONS.
        let mut ids = Vec::new();
        for _ in 0..MAX_CAPTURE_SESSIONS {
            let started = mgr
                .begin(dir.path(), None, 8, Some(1), FP_A)
                .map_err(|f| f.0)
                .unwrap();
            assert_eq!(started.chunk_size, CAPTURE_AUDIO_CHUNK_BYTES);
            ids.push(started.upload_id);
        }
        // 5th session is rejected.
        assert!(mgr.begin(dir.path(), None, 8, Some(1), FP_A).is_err());

        // Abort one and confirm its temp file is removed.
        let aborted_id = ids.pop().unwrap();
        let aborted_path = dir
            .path()
            .join("tmp")
            .join(format!("capture-stage-{aborted_id}.tmp"));
        assert!(aborted_path.exists());
        assert!(mgr.abort(&aborted_id));
        assert!(!aborted_path.exists());

        // Offset mismatch and overflow rejected without destroying the session.
        let active = &ids[0];
        assert!(mgr.write_chunk(active, 4, b"abcd", Some(FP_A)).is_err());
        assert_eq!(
            mgr.write_chunk(active, 0, b"abcd", Some(FP_A))
                .map_err(|f| f.0)
                .unwrap()
                .received_bytes,
            4
        );
        assert!(mgr.write_chunk(active, 4, b"efghi", Some(FP_A)).is_err());
        assert_eq!(
            mgr.write_chunk(active, 4, b"efgh", Some(FP_A))
                .map_err(|f| f.0)
                .unwrap()
                .received_bytes,
            8
        );

        // Finished upload holds its concurrency slot until the FinishedCapture guard drops.
        let finished = mgr
            .take_finished(active, Some(FP_A))
            .map_err(|f| f.0)
            .unwrap();
        // Currently 2 staged + 1 in-flight = 3; 1 more fits, 2nd fails.
        let extra = mgr
            .begin(dir.path(), None, 4, Some(1), FP_A)
            .map_err(|f| f.0)
            .unwrap();
        assert!(mgr.begin(dir.path(), None, 4, Some(1), FP_A).is_err());
        drop(finished);
        let extra2 = mgr
            .begin(dir.path(), None, 4, Some(1), FP_A)
            .map_err(|f| f.0)
            .unwrap();
        ids.push(extra.upload_id);
        ids.push(extra2.upload_id);

        // Idle expiry deletes remaining staging files.
        mgr.expire_with_timeout(Duration::ZERO);
        for id in &ids {
            let p = dir
                .path()
                .join("tmp")
                .join(format!("capture-stage-{id}.tmp"));
            assert!(!p.exists(), "expired file should be unlinked");
        }
    }

    #[test]
    fn config_change_and_shutdown_unlink_staging_and_reject_new_uploads() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = CaptureUploadManager::new();

        // Fingerprint mismatch deletes session and file immediately.
        let s1 = mgr
            .begin(dir.path(), None, 8, Some(1), FP_A)
            .map_err(|f| f.0)
            .unwrap();
        let p1 = dir
            .path()
            .join("tmp")
            .join(format!("capture-stage-{}.tmp", s1.upload_id));
        assert!(p1.exists());
        assert!(
            mgr.write_chunk(&s1.upload_id, 0, b"abcd", Some(FP_B))
                .is_err()
        );
        assert!(!p1.exists());

        // Disabling voice (None fingerprint) deletes session on finish.
        let s2 = mgr
            .begin(dir.path(), None, 4, Some(1), FP_A)
            .map_err(|f| f.0)
            .unwrap();
        let p2 = dir
            .path()
            .join("tmp")
            .join(format!("capture-stage-{}.tmp", s2.upload_id));
        mgr.write_chunk(&s2.upload_id, 0, b"abcd", Some(FP_A))
            .map_err(|f| f.0)
            .unwrap();
        assert!(mgr.take_finished(&s2.upload_id, None).is_err());
        assert!(!p2.exists());

        // Shutdown drains remaining staging files and rejects new/existing operations.
        let s3 = mgr
            .begin(dir.path(), None, 8, Some(1), FP_A)
            .map_err(|f| f.0)
            .unwrap();
        let p3 = dir
            .path()
            .join("tmp")
            .join(format!("capture-stage-{}.tmp", s3.upload_id));
        assert!(p3.exists());
        mgr.shutdown();
        assert!(!p3.exists());
        assert!(mgr.begin(dir.path(), None, 4, Some(1), FP_A).is_err());
        assert!(
            mgr.write_chunk(&s3.upload_id, 0, b"abcd", Some(FP_A))
                .is_err()
        );
        assert!(mgr.take_finished(&s3.upload_id, Some(FP_A)).is_err());
    }

    #[tokio::test]
    async fn wait_drained_waits_for_in_flight_slot_guard_to_drop() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = Arc::new(CaptureUploadManager::new());
        let s = mgr
            .begin(dir.path(), None, 4, Some(1), FP_A)
            .map_err(|f| f.0)
            .unwrap();
        mgr.write_chunk(&s.upload_id, 0, b"abcd", Some(FP_A))
            .map_err(|f| f.0)
            .unwrap();
        let finished = mgr
            .take_finished(&s.upload_id, Some(FP_A))
            .map_err(|f| f.0)
            .unwrap();

        // Dropping the staging guard alone leaves the in-flight slot held.
        let slot = finished._slot;
        drop(finished.staging);

        let mgr_wait = mgr.clone();
        let waiter = tokio::spawn(async move {
            let started = std::time::Instant::now();
            assert!(mgr_wait.wait_drained(Duration::from_secs(5)).await);
            started.elapsed()
        });

        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(!waiter.is_finished());
        drop(slot);

        let elapsed = waiter.await.unwrap();
        assert!(elapsed >= Duration::from_millis(50));
        assert!(elapsed < Duration::from_secs(2));
    }
}
