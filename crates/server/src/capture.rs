//! Connect-safe chunked Quick Capture RPCs (`capture.*` and `people.resolve`, API level 53).
//!
//! Reuses the chunked RPC staging architecture of `crate::attachments`: audio chunks arrive as
//! base64 slices of up to 512 KiB, are appended sequentially to an owner-only (`0600`) staging file
//! under `<data dir>/tmp/capture-stage-<24hex>.tmp`, and are removed immediately via RAII drop
//! guards on finish, abort, idle expiry, or error.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use ct_codecs::{Base64, Decoder as _};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use zerohead_core::{
    Actor, CAPTURE_AUDIO_CHUNK_BYTES, CaptureAudioAbortParams, CaptureAudioAbortResult,
    CaptureAudioChunkParams, CaptureAudioChunkResult, CaptureAudioFinishParams,
    CaptureAudioFinishResult, CaptureAudioStartParams, CaptureAudioStartResult,
    CaptureCreateParams, CaptureCreateResult, CaptureHandoffMode, CompanyId, Event,
    PeopleResolutionResult, PeopleResolveParams, PeopleResolveResult, PersonMatchCandidate,
    RpcError, TaskKind, TaskPriority, TaskStatus, VoiceMode, now_ms,
};
use zerohead_engine::memory::{author_for_user, to_core_change};
use zerohead_memory::{
    DEFAULT_MAX_CANDIDATES, NoteFrontmatter, PersonFrontmatter, PersonResolution,
    derive_note_title, resolve_mentions, resolve_person, validate_path,
};
use zerohead_store::NewTask;

use crate::AppState;
use crate::composio::blocking;
use crate::rpc::{self, Access, Outcome};
use crate::voice::{
    MAX_VOICE_BYTES, MAX_VOICE_DURATION_S, VoiceError, open_private_file, open_voice_key,
    sniff_audio_format, transcribe_audio_with_settings,
};

/// Maximum concurrent staged audio uploads per install.
const MAX_CAPTURE_SESSIONS: usize = 4;
/// Idle staged uploads are automatically reaped after 5 minutes.
const CAPTURE_IDLE_TIMEOUT: Duration = Duration::from_secs(300);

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

struct CaptureSession {
    company_id: Option<CompanyId>,
    total_bytes: u64,
    received_bytes: u64,
    duration_s: Option<u32>,
    file: Option<File>,
    staging: StagedCaptureFile,
    updated_at: Instant,
}

struct CaptureInner {
    sessions: HashMap<String, CaptureSession>,
}

/// Manages active chunked Quick Capture audio staging sessions for the install.
pub(crate) struct CaptureUploadManager {
    inner: StdMutex<CaptureInner>,
}

pub(crate) struct FinishedCapture {
    pub company_id: Option<CompanyId>,
    pub duration_s: Option<u32>,
    pub staging: StagedCaptureFile,
}

impl CaptureUploadManager {
    pub(crate) fn new() -> Self {
        Self {
            inner: StdMutex::new(CaptureInner {
                sessions: HashMap::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CaptureInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn begin(
        &self,
        data_dir: &Path,
        company_id: Option<CompanyId>,
        total_bytes: u64,
        duration_s: Option<u32>,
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
        sweep_expired_locked(&mut inner, CAPTURE_IDLE_TIMEOUT);
        if inner.sessions.len() >= MAX_CAPTURE_SESSIONS {
            return Err(RpcError::conflict(
                "too many active audio uploads (limit is 4); finish or abort one first",
            )
            .into());
        }

        let tmp_dir = data_dir.join("tmp");
        std::fs::create_dir_all(&tmp_dir)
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
    ) -> Outcome<CaptureAudioChunkResult> {
        if data.is_empty() {
            return Err(RpcError::invalid("audio chunk cannot be empty").into());
        }
        if data.len() > CAPTURE_AUDIO_CHUNK_BYTES as usize {
            return Err(RpcError::invalid("audio chunk exceeds 512 KiB limit").into());
        }
        let mut inner = self.lock();
        sweep_expired_locked(&mut inner, CAPTURE_IDLE_TIMEOUT);
        let Some(session) = inner.sessions.get_mut(upload_id) else {
            return Err(RpcError::not_found("audio upload session not found").into());
        };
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
            return Err(RpcError::conflict("audio upload session is already closed").into());
        };
        file.write_all(data)
            .map_err(|_| RpcError::internal("could not write audio chunk"))?;
        session.received_bytes = next;
        session.updated_at = Instant::now();
        Ok(CaptureAudioChunkResult {
            received_bytes: next,
        })
    }

    pub(crate) fn take_finished(&self, upload_id: &str) -> Outcome<FinishedCapture> {
        let mut inner = self.lock();
        sweep_expired_locked(&mut inner, CAPTURE_IDLE_TIMEOUT);
        let Some(mut session) = inner.sessions.remove(upload_id) else {
            return Err(RpcError::not_found("audio upload session not found").into());
        };
        if session.received_bytes != session.total_bytes {
            // Drop guard unlinks the incomplete staging file.
            return Err(RpcError::invalid(format!(
                "incomplete audio upload: received {} of {} bytes",
                session.received_bytes, session.total_bytes
            ))
            .into());
        }
        if let Some(file) = session.file.take() {
            let _ = file.sync_all();
        }
        Ok(FinishedCapture {
            company_id: session.company_id,
            duration_s: session.duration_s,
            staging: session.staging,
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
pub(crate) async fn dispatch(state: &AppState, method: &str, raw: Value) -> Outcome<Value> {
    match method {
        "capture.audio_start" => {
            let p: CaptureAudioStartParams = rpc::params(raw)?;
            let st = state.clone();
            let res = blocking(move || audio_start(&st, p)).await?;
            rpc::result(res)
        }
        "capture.audio_chunk" => {
            let p: CaptureAudioChunkParams = rpc::params(raw)?;
            let decoded = Base64::decode_to_vec(p.data_base64.as_bytes(), None)
                .map_err(|_| RpcError::invalid("`data_base64` is not valid base64"))?;
            let captures = state.captures.clone();
            let upload_id = p.upload_id;
            let offset = p.offset;
            let res = blocking(move || captures.write_chunk(&upload_id, offset, &decoded)).await?;
            rpc::result(res)
        }
        "capture.audio_finish" => {
            let p: CaptureAudioFinishParams = rpc::params(raw)?;
            let st = state.clone();
            let res = blocking(move || audio_finish(&st, p)).await?;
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
    let voice_cfg = state.store.get_voice_config()?;
    if voice_cfg.mode == VoiceMode::Off {
        return Err(RpcError::conflict(
            "voice transcription is turned off; enable it in voice settings first",
        )
        .into());
    }
    if let Some(cid) = &p.company_id {
        state.store.get_company(cid)?;
    }
    state.captures.begin(
        state.store.root(),
        p.company_id,
        p.total_bytes,
        p.duration_s,
    )
}

fn audio_finish(
    state: &AppState,
    p: CaptureAudioFinishParams,
) -> Outcome<CaptureAudioFinishResult> {
    let finished = state.captures.take_finished(&p.upload_id)?;
    let _staging_guard = finished.staging;
    let audio_bytes = std::fs::read(_staging_guard.path())
        .map_err(|_| RpcError::internal("could not read staged audio"))?;
    if sniff_audio_format(&audio_bytes).is_none() {
        return Err(RpcError::invalid(
            "unsupported audio format; send WAV, WebM, Ogg, MP4/M4A, FLAC, or MP3",
        )
        .into());
    }
    let voice_cfg = state.store.get_voice_config()?;
    if voice_cfg.mode == VoiceMode::Off {
        return Err(RpcError::conflict("voice transcription is turned off").into());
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
    )
    .map_err(|err| match err {
        VoiceError::Disabled => RpcError::conflict(err.to_string()),
        VoiceError::TooLarge | VoiceError::TooLong | VoiceError::InvalidAudio(_) => {
            RpcError::invalid(err.to_string())
        }
        VoiceError::Failed(msg) => RpcError::internal(msg),
    })?;
    // Delete staged audio before running people resolution.
    drop(_staging_guard);

    let company_id = p.company_id.or(finished.company_id);
    let people_matches = if let Some(cid) = company_id {
        let (repo, _) = rpc::open_memory(state, &cid, None, Access::Read)?;
        let people = repo.list_people_meta().map_err(rpc::memory_err(&repo))?;
        resolve_mentions(&people, &transcript, DEFAULT_MAX_CANDIDATES)
            .into_iter()
            .map(to_core_resolution)
            .collect()
    } else {
        Vec::new()
    };

    Ok(CaptureAudioFinishResult {
        transcript,
        duration_s: finished.duration_s,
        people_matches,
    })
}

fn capture_create(state: &AppState, p: CaptureCreateParams) -> Outcome<CaptureCreateResult> {
    if p.text.trim().is_empty() {
        return Err(RpcError::invalid("`text` cannot be empty").into());
    }
    let source = p.source.trim();
    if source.is_empty() || source.contains(['\r', '\n']) || source.chars().count() > 64 {
        return Err(RpcError::invalid("`source` must be a non-empty single-line string").into());
    }
    if p.audio_duration_s.is_some_and(|d| d > MAX_VOICE_DURATION_S) {
        return Err(RpcError::invalid("`audio_duration_s` exceeds 5 minutes").into());
    }

    let mut people_paths = Vec::new();
    for raw_path in p.people_paths.unwrap_or_default() {
        let validated = validate_path(&raw_path)
            .map_err(|_| RpcError::invalid(format!("invalid person path: {raw_path}")))?;
        if !validated.starts_with("people/") {
            return Err(RpcError::invalid(format!(
                "`people_paths` entries must live under `people/`: {raw_path}"
            ))
            .into());
        }
        if !people_paths.contains(&validated) {
            people_paths.push(validated);
        }
    }

    let mut new_people = Vec::new();
    for cp in p.create_people.unwrap_or_default() {
        let name = cp.name.trim();
        if name.is_empty() || name.contains(['\r', '\n']) {
            return Err(
                RpcError::invalid("each created person requires a single-line `name`").into(),
            );
        }
        new_people.push((
            PersonFrontmatter {
                name: name.to_owned(),
                aliases: cp.aliases.unwrap_or_default(),
                email: cp.email,
                phone: cp.phone,
                role: cp.role,
                handles: cp.handles.unwrap_or_default(),
            },
            cp.notes,
        ));
    }

    let db = state.store.company(&p.company_id)?;
    let handoff_agent = match &p.handoff_agent_id {
        Some(agent_id) => Some(db.get_agent(agent_id)?),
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
        tags: p
            .tags
            .unwrap_or_default()
            .into_iter()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
            .collect(),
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
    let task_id = if let Some(agent) = handoff_agent {
        let body = format!(
            "Captured note: `{}`\n\n{}",
            written.note_path,
            p.text.trim()
        );
        if agent.independent && handoff_mode == CaptureHandoffMode::AssistantThread {
            let existing = db.list_chat_threads(Some(&agent.id), false)?;
            if let Some(summary) = existing.first() {
                let (thread, comment) = db.send_chat_message(&summary.id, &body)?;
                let id = thread.id.clone();
                state
                    .engine
                    .publish(&p.company_id, Event::TaskUpdated { task: thread });
                state
                    .engine
                    .publish(&p.company_id, Event::CommentCreated { comment });
                Some(id)
            } else {
                let (thread, comment) = db.create_chat_thread(&agent.id, &body, Some(&title))?;
                let id = thread.id.clone();
                state
                    .engine
                    .publish(&p.company_id, Event::TaskCreated { task: thread });
                state
                    .engine
                    .publish(&p.company_id, Event::CommentCreated { comment });
                Some(id)
            }
        } else {
            let new_task = NewTask {
                title,
                description: body,
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: true,
                assignee_agent_id: Some(agent.id),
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
                .create_task_with_uploads(&p.company_id, new_task, &[])?;
            Some(task.id)
        }
    } else {
        None
    };

    Ok(CaptureCreateResult {
        note_path: written.note_path,
        revision: written.revision,
        created_people: written.created_people,
        task_id,
    })
}

fn people_resolve(state: &AppState, p: PeopleResolveParams) -> Outcome<PeopleResolveResult> {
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

    #[test]
    fn staging_enforces_cap_offsets_size_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = CaptureUploadManager::new();

        // Fill up to MAX_CAPTURE_SESSIONS.
        let mut ids = Vec::new();
        for _ in 0..MAX_CAPTURE_SESSIONS {
            let started = mgr
                .begin(dir.path(), None, 8, Some(1))
                .map_err(|f| f.0)
                .unwrap();
            assert_eq!(started.chunk_size, CAPTURE_AUDIO_CHUNK_BYTES);
            ids.push(started.upload_id);
        }
        // 5th session is rejected.
        assert!(mgr.begin(dir.path(), None, 8, Some(1)).is_err());

        // Abort one and confirm its temp file is removed.
        let aborted_id = ids.pop().unwrap();
        let aborted_path = dir
            .path()
            .join("tmp")
            .join(format!("capture-stage-{aborted_id}.tmp"));
        assert!(aborted_path.exists());
        assert!(mgr.abort(&aborted_id));
        assert!(!aborted_path.exists());

        // Offset mismatch and overflow rejected.
        let active = &ids[0];
        assert!(mgr.write_chunk(active, 4, b"abcd").is_err());
        assert_eq!(
            mgr.write_chunk(active, 0, b"abcd")
                .map_err(|f| f.0)
                .unwrap()
                .received_bytes,
            4
        );
        assert!(mgr.write_chunk(active, 4, b"efghi").is_err());
        assert_eq!(
            mgr.write_chunk(active, 4, b"efgh")
                .map_err(|f| f.0)
                .unwrap()
                .received_bytes,
            8
        );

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
}
