//! Agent media attachments (`plan/44`, API level 44):
//! - Magic-byte validation, symlink/path hardening, atomic copy + SHA-256
//! - Standalone Chat `zerohead-attach` block extraction
//! - Local authenticated HTTP delivery (`POST /api/attachments/session` + `GET /api/attachments/...`
//!   with HTTP `Range` support and strict security headers)
//! - Encrypted `/ws` RPC handlers (`attachments.list`, `attachments.read`, `attachments.delete`,
//!   `standalone_chat.attachments`)

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::header::{
    ACCEPT_RANGES, AUTHORIZATION, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH,
    CONTENT_RANGE, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, ORIGIN, RANGE, REFERRER_POLICY,
    SET_COOKIE,
};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use ct_codecs::{Base64, Base64UrlSafeNoPadding, Decoder, Encoder};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio_util::io::ReaderStream;
use zerohead_core::{
    Attachment, AttachmentId, AttachmentKind, AttachmentsDeleteParams, AttachmentsDeleteResult,
    AttachmentsListCompanyParams, AttachmentsListCompanyResult, AttachmentsListParams,
    AttachmentsListResult, AttachmentsReadParams, AttachmentsReadResult,
    AttachmentsUploadAbortParams, AttachmentsUploadAbortResult, AttachmentsUploadChunkParams,
    AttachmentsUploadChunkResult, AttachmentsUploadFinishParams, AttachmentsUploadFinishResult,
    AttachmentsUploadStartParams, AttachmentsUploadStartResult, CompanyId, DeviceId, Event,
    InstallEvent, MAX_ATTACHMENT_CAPTION_CHARS, MAX_ATTACHMENT_CHUNK_BYTES,
    MAX_ATTACHMENT_TITLE_CHARS, MAX_ATTACHMENT_URL_BYTES, MAX_IMAGE_ATTACHMENT_BYTES,
    MAX_VIDEO_ATTACHMENT_BYTES, MediaLibraryItem, MediaSourceKind, RpcError,
    StandaloneChatAttachmentsParams, StandaloneChatAttachmentsResult, StandaloneChatId, TaskKind,
    now_ms,
};
use zerohead_store::{NewCompanyAttachment, StoredAttachment};

use crate::AppState;
use crate::composio::blocking;
use crate::rpc::{Failure, Outcome};

/// Media session cookie name (`zh_media`).
pub const MEDIA_COOKIE_NAME: &str = "zh_media";
/// Media session cookie lifetime in seconds (15 minutes).
const MEDIA_COOKIE_MAX_AGE_SECS: i64 = 900;
/// Owner uploads kept in memory at once. A 17th start is refused until one finishes or expires.
const MAX_ACTIVE_UPLOADS: usize = 16;
/// An upload that receives no chunk for this long is deleted, including its staging file.
const UPLOAD_TTL: Duration = Duration::from_secs(15 * 60);
/// Bytes kept for magic-byte sniffing. Matches `ingest_media_file`.
const SNIFF_HEADER_LEN: usize = 64;
/// Default page size for `attachments.list_company`.
const MEDIA_LIBRARY_DEFAULT_LIMIT: u32 = 48;
/// Upper bound for `attachments.list_company`.
const MEDIA_LIBRARY_MAX_LIMIT: u32 = 100;

/// Sniffed format details from magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SniffedFormat {
    pub kind: AttachmentKind,
    pub mime_type: &'static str,
    pub ext: &'static str,
    pub max_bytes: u64,
}

/// Result of validating and copying a media file into durable attachment storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMediaFile {
    pub id: AttachmentId,
    pub mime_type: String,
    pub file_name: String,
    pub bytes: u64,
    pub sha256: String,
    pub default_title: String,
}

/// Path security policy for reading an attachment source file.
pub enum PathPolicy<'a> {
    /// Company MCP tool (`attach_media`): blocks sensitive system/home directories and restricts
    /// reads inside `<zerohead data dir>` to explicit allowed directories.
    Company {
        data_dir: &'a Path,
        allowed_in_data_dir: Vec<PathBuf>,
        run_cwd: Option<&'a Path>,
    },
    /// Standalone Chat: strictly confined to `<data dir>/chats/<chat-id>/`.
    Confined { root_dir: &'a Path },
}

/// One parsed entry from a Standalone Chat `zerohead-attach` block.
#[derive(Debug, Clone, Deserialize)]
pub struct RawAttachItem {
    pub kind: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub caption: Option<String>,
}

/// Generates a 32-byte random key at server boot for HMAC-signing `zh_media` cookies.
pub fn new_media_cookie_key() -> [u8; 32] {
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).expect("OS RNG unavailable for media cookie key");
    key
}

/// Sniffs magic bytes on the first up to 64 bytes of a file.
pub fn sniff_media(kind: AttachmentKind, header: &[u8]) -> Result<SniffedFormat, String> {
    if header.is_empty() {
        return Err("file is empty".to_owned());
    }
    // Explicitly detect SVG and reject it with a helpful message.
    if looks_like_svg(header) {
        return Err(
            "SVG attachments are not allowed for security reasons; convert the diagram to PNG or WebP before attaching"
                .to_owned(),
        );
    }
    match kind {
        AttachmentKind::Image => {
            if header.len() >= 8 && &header[0..8] == b"\x89PNG\r\n\x1a\n" {
                return Ok(SniffedFormat {
                    kind: AttachmentKind::Image,
                    mime_type: "image/png",
                    ext: "png",
                    max_bytes: MAX_IMAGE_ATTACHMENT_BYTES,
                });
            }
            if header.len() >= 3 && header[0..3] == [0xFF, 0xD8, 0xFF] {
                return Ok(SniffedFormat {
                    kind: AttachmentKind::Image,
                    mime_type: "image/jpeg",
                    ext: "jpg",
                    max_bytes: MAX_IMAGE_ATTACHMENT_BYTES,
                });
            }
            if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
                return Ok(SniffedFormat {
                    kind: AttachmentKind::Image,
                    mime_type: "image/webp",
                    ext: "webp",
                    max_bytes: MAX_IMAGE_ATTACHMENT_BYTES,
                });
            }
            if header.len() >= 6 && (&header[0..6] == b"GIF87a" || &header[0..6] == b"GIF89a") {
                return Ok(SniffedFormat {
                    kind: AttachmentKind::Image,
                    mime_type: "image/gif",
                    ext: "gif",
                    max_bytes: MAX_IMAGE_ATTACHMENT_BYTES,
                });
            }
            Err("unsupported image format; only PNG, JPEG, WebP, and GIF are allowed".to_owned())
        }
        AttachmentKind::Video => {
            if header.len() >= 12 && &header[4..8] == b"ftyp" {
                let brand = &header[8..12];
                if brand == b"qt  " {
                    return Ok(SniffedFormat {
                        kind: AttachmentKind::Video,
                        mime_type: "video/quicktime",
                        ext: "mov",
                        max_bytes: MAX_VIDEO_ATTACHMENT_BYTES,
                    });
                }
                const MP4_BRANDS: [&[u8; 4]; 8] = [
                    b"isom", b"iso2", b"avc1", b"mp41", b"mp42", b"M4V ", b"dash", b"msnv",
                ];
                if MP4_BRANDS.iter().any(|allowed| *allowed == brand) {
                    return Ok(SniffedFormat {
                        kind: AttachmentKind::Video,
                        mime_type: "video/mp4",
                        ext: "mp4",
                        max_bytes: MAX_VIDEO_ATTACHMENT_BYTES,
                    });
                }
            }
            if header.len() >= 4
                && header[0..4] == [0x1A, 0x45, 0xDF, 0xA3]
                && header.windows(4).any(|w| w == b"webm")
            {
                return Ok(SniffedFormat {
                    kind: AttachmentKind::Video,
                    mime_type: "video/webm",
                    ext: "webm",
                    max_bytes: MAX_VIDEO_ATTACHMENT_BYTES,
                });
            }
            Err("unsupported video format; only MP4, WebM, and MOV are allowed".to_owned())
        }
        AttachmentKind::Link => Err("link attachments do not accept a file path".to_owned()),
    }
}

fn looks_like_svg(header: &[u8]) -> bool {
    let text = String::from_utf8_lossy(header).to_ascii_lowercase();
    let trimmed = text.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && trimmed.contains("<svg"))
}

/// Returns true for Unicode BiDi override, isolate, and directional mark characters that can
/// spoof file names, URLs, or titles.
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{061C}'
    )
}

/// Validates an `http://` or `https://` URL without performing any network request.
pub fn validate_link_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("url is required for link attachments".to_owned());
    }
    if trimmed.len() > MAX_ATTACHMENT_URL_BYTES {
        return Err(format!(
            "url exceeds maximum length of {MAX_ATTACHMENT_URL_BYTES} bytes"
        ));
    }
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7F) || trimmed.chars().any(is_bidi_control) {
        return Err("url must not contain control characters".to_owned());
    }
    let parsed = url::Url::parse(trimmed).map_err(|_| "url is not valid".to_owned())?;
    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "unsupported url scheme `{other}`; only http:// and https:// are allowed"
            ));
        }
    }
    if parsed.host_str().is_none() {
        return Err("url must include a host".to_owned());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("url must not contain embedded credentials".to_owned());
    }
    Ok(parsed.to_string())
}

/// Derives a default display title for a validated URL (`host + path`).
pub fn default_link_title(url: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url)
        && let Some(host) = parsed.host_str()
    {
        let path = parsed.path();
        let combined = if path.is_empty() || path == "/" {
            host.to_owned()
        } else {
            format!("{host}{path}")
        };
        return sanitize_title(Some(&combined), host);
    }
    sanitize_title(Some(url), "Link")
}

/// Sanitizes a single-line attachment title (max 200 chars, no control or BiDi chars).
pub fn sanitize_title(raw: Option<&str>, fallback: &str) -> String {
    let clean = |input: &str| -> String {
        input
            .chars()
            .filter(|&c| !is_bidi_control(c))
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(MAX_ATTACHMENT_TITLE_CHARS)
            .collect()
    };
    if let Some(raw) = raw {
        let s = clean(raw);
        if !s.is_empty() {
            return s;
        }
    }
    let fb = clean(fallback);
    if fb.is_empty() {
        "Attachment".to_owned()
    } else {
        fb
    }
}

/// Sanitizes an optional caption (newlines and tabs allowed, other control and BiDi chars stripped, max 1000 chars).
pub fn sanitize_caption(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let cleaned: String = raw
        .chars()
        .filter(|&c| !is_bidi_control(c) && (!c.is_control() || c == '\n' || c == '\t'))
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_ATTACHMENT_CAPTION_CHARS)
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Validates a source file against `policy`, sniffs magic bytes on the opened FD, and atomically
/// copies it into `dest_dir/<id>.<ext>` with mode `0600` while computing SHA-256.
pub fn ingest_media_file(
    kind: AttachmentKind,
    raw_path: &str,
    policy: &PathPolicy<'_>,
    dest_dir: &Path,
    remaining_run_bytes: u64,
) -> Result<StoredMediaFile, String> {
    if raw_path.is_empty() || raw_path.contains('\0') {
        return Err("path is invalid".to_owned());
    }
    let resolved = resolve_and_check_path(raw_path, policy)?;

    // Reject symlinks on the target file before opening.
    let sym_meta = std::fs::symlink_metadata(&resolved)
        .map_err(|_| "file not found or cannot be read".to_owned())?;
    if sym_meta.file_type().is_symlink() {
        return Err("symlinks cannot be attached".to_owned());
    }
    if !sym_meta.file_type().is_file() {
        return Err("path must be a regular file".to_owned());
    }

    // Open with O_NOFOLLOW | O_NONBLOCK on Unix to prevent symlink swap races and FIFO hangs.
    let mut file = open_regular_nofollow(&resolved)?;
    let meta = file
        .metadata()
        .map_err(|_| "could not inspect file".to_owned())?;
    if !meta.is_file() {
        return Err("path must be a regular file".to_owned());
    }
    let declared_len = meta.len();
    if declared_len == 0 {
        return Err("file is empty".to_owned());
    }

    // Sniff first 64 bytes from the already-opened descriptor.
    let mut header = [0u8; 64];
    let mut header_len = 0usize;
    while header_len < header.len() {
        let n = file
            .read(&mut header[header_len..])
            .map_err(|e| format!("could not read file: {e}"))?;
        if n == 0 {
            break;
        }
        header_len += n;
    }
    let sniffed = sniff_media(kind, &header[..header_len])?;
    if declared_len > sniffed.max_bytes {
        return Err(format!(
            "file exceeds maximum size of {} MiB for {}",
            sniffed.max_bytes / (1024 * 1024),
            match kind {
                AttachmentKind::Image => "images",
                AttachmentKind::Video => "videos",
                AttachmentKind::Link => "links",
            }
        ));
    }
    if declared_len > remaining_run_bytes {
        return Err("attachment would exceed the per-run 100 MiB media limit".to_owned());
    }

    // Prepare destination directory and atomic temp file.
    std::fs::create_dir_all(dest_dir)
        .map_err(|e| format!("could not create attachments directory: {e}"))?;
    let id = AttachmentId::new();
    let file_name = format!("{}.{}", id, sniffed.ext);
    let tmp_path = dest_dir.join(format!(".tmp-{id}"));
    let final_path = dest_dir.join(&file_name);

    let copy_result = (|| -> Result<(u64, String), String> {
        let mut out = create_private_file(&tmp_path)?;
        let mut hasher = Sha256::new();
        let max_allowed = sniffed.max_bytes.min(remaining_run_bytes);

        // Write header bytes already read.
        out.write_all(&header[..header_len])
            .map_err(|e| format!("could not write attachment: {e}"))?;
        hasher.update(&header[..header_len]);
        let mut total = header_len as u64;

        // Stream remaining bytes, aborting if file grew past cap mid-read.
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file
                .read(&mut buf)
                .map_err(|e| format!("could not read file: {e}"))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > max_allowed {
                return Err("file grew past the maximum allowed attachment size".to_owned());
            }
            out.write_all(&buf[..n])
                .map_err(|e| format!("could not write attachment: {e}"))?;
            hasher.update(&buf[..n]);
        }
        if total == 0 {
            return Err("file is empty".to_owned());
        }
        out.sync_all()
            .map_err(|e| format!("could not flush attachment: {e}"))?;
        drop(out);
        std::fs::rename(&tmp_path, &final_path)
            .map_err(|e| format!("could not finalize attachment: {e}"))?;
        let digest = hasher.finalize();
        let sha256 = hex_lower(&digest);
        Ok((total, sha256))
    })();

    let (bytes, sha256) = match copy_result {
        Ok(res) => res,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    let default_title = resolved
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment")
        .to_owned();

    Ok(StoredMediaFile {
        id,
        mime_type: sniffed.mime_type.to_owned(),
        file_name,
        bytes,
        sha256,
        default_title,
    })
}

fn resolve_and_check_path(raw_path: &str, policy: &PathPolicy<'_>) -> Result<PathBuf, String> {
    let input = Path::new(raw_path);
    match policy {
        PathPolicy::Confined { root_dir } => {
            if input
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                return Err("path traversal (`..`) is not allowed".to_owned());
            }
            let candidate = if input.is_absolute() {
                input.to_path_buf()
            } else {
                root_dir.join(input)
            };
            let canonical_root = std::fs::canonicalize(root_dir)
                .map_err(|_| "chat workspace directory does not exist".to_owned())?;
            let parent = candidate
                .parent()
                .ok_or_else(|| "path must be inside the chat workspace".to_owned())?;
            let canonical_parent = std::fs::canonicalize(parent)
                .map_err(|_| "file directory does not exist".to_owned())?;
            if !canonical_parent.starts_with(&canonical_root) {
                return Err("path must stay inside the chat workspace".to_owned());
            }
            let file_name = candidate
                .file_name()
                .ok_or_else(|| "path must refer to a file".to_owned())?;
            Ok(canonical_parent.join(file_name))
        }
        PathPolicy::Company {
            data_dir,
            allowed_in_data_dir,
            run_cwd,
        } => {
            let candidate = if input.is_absolute() {
                input.to_path_buf()
            } else if let Some(cwd) = run_cwd {
                cwd.join(input)
            } else {
                return Err("relative path requires an active run working directory".to_owned());
            };
            let parent = candidate
                .parent()
                .ok_or_else(|| "path must have a parent directory".to_owned())?;
            let canonical_parent = std::fs::canonicalize(parent)
                .map_err(|_| "file directory does not exist".to_owned())?;

            // Explicit sensitive-directory deny-list.
            for denied in sensitive_denied_dirs() {
                if let Ok(canon_denied) = std::fs::canonicalize(&denied)
                    && canonical_parent.starts_with(&canon_denied)
                {
                    return Err("reading from this directory is not allowed".to_owned());
                } else if canonical_parent.starts_with(&denied) {
                    return Err("reading from this directory is not allowed".to_owned());
                }
            }

            // Inside <zerohead data dir>, only allow the current agent dir, task worktree, or company projects.
            let canon_data_dir =
                std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
            if canonical_parent.starts_with(&canon_data_dir) {
                let allowed = allowed_in_data_dir.iter().any(|dir| {
                    !dir.as_os_str().is_empty()
                        && std::fs::canonicalize(dir).ok().is_some_and(|canon| {
                            !canon.as_os_str().is_empty() && canonical_parent.starts_with(&canon)
                        })
                });
                if !allowed {
                    return Err("reading internal zerohead data files is not allowed".to_owned());
                }
            }

            let file_name = candidate
                .file_name()
                .ok_or_else(|| "path must refer to a file".to_owned())?;
            Ok(canonical_parent.join(file_name))
        }
    }
}

fn sensitive_denied_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/etc"),
        PathBuf::from("/proc"),
        PathBuf::from("/sys"),
        PathBuf::from("/dev"),
    ];
    for var in ["HOME", "USERPROFILE"] {
        if let Some(home) = std::env::var_os(var).map(PathBuf::from)
            && !home.as_os_str().is_empty()
        {
            dirs.push(home.join(".ssh"));
            dirs.push(home.join(".gnupg"));
            dirs.push(home.join(".aws"));
            dirs.push(home.join(".config").join("gcloud"));
            dirs.push(home.join(".config").join("gh"));
        }
    }
    dirs
}

fn open_regular_nofollow(path: &Path) -> Result<File, String> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open the reparse point itself rather than following it.
        opts.custom_flags(0x0020_0000);
    }
    let file = opts
        .open(path)
        .map_err(|e| format!("could not open file: {e}"))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let meta = file
            .metadata()
            .map_err(|e| format!("could not inspect file: {e}"))?;
        // FILE_ATTRIBUTE_REPARSE_POINT (0x0400) rejects symlinks and junctions on Windows.
        if meta.file_attributes() & 0x0400 != 0 {
            return Err("symlinks cannot be attached".to_owned());
        }
    }
    Ok(file)
}

fn create_private_file(path: &Path) -> Result<File, String> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
        .map_err(|e| format!("could not create attachment file: {e}"))
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Extracts and strips all fenced ```` ```zerohead-attach ```` blocks from a standalone chat reply.
pub fn extract_standalone_attach_blocks(content: &str) -> (String, Vec<RawAttachItem>) {
    let mut kept_lines: Vec<&str> = Vec::new();
    let mut items: Vec<RawAttachItem> = Vec::new();
    let mut in_block = false;
    let mut block_buf = String::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if !in_block {
            if let Some(rest) = trimmed.strip_prefix("```")
                && rest.trim().eq_ignore_ascii_case("zerohead-attach")
            {
                in_block = true;
                block_buf.clear();
                continue;
            }
            kept_lines.push(line);
        } else if trimmed == "```" {
            in_block = false;
            parse_attach_block(&block_buf, &mut items);
            block_buf.clear();
        } else {
            if !block_buf.is_empty() {
                block_buf.push('\n');
            }
            block_buf.push_str(line);
        }
    }

    // If an unclosed fence was encountered, keep its text rather than silently dropping it.
    if in_block {
        kept_lines.push("```zerohead-attach");
        for l in block_buf.lines() {
            kept_lines.push(l);
        }
    }

    let cleaned = kept_lines.join("\n").trim().to_owned();
    (cleaned, items)
}

fn parse_attach_block(block: &str, out: &mut Vec<RawAttachItem>) {
    let trimmed = block.trim();
    if trimmed.is_empty() {
        return;
    }
    if trimmed.starts_with('[')
        && let Ok(arr) = serde_json::from_str::<Vec<RawAttachItem>>(trimmed)
    {
        out.extend(arr);
        return;
    }
    if let Ok(one) = serde_json::from_str::<RawAttachItem>(trimmed) {
        out.push(one);
        return;
    }
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(one) = serde_json::from_str::<RawAttachItem>(line) {
            out.push(one);
        }
    }
}

/// Attaches the local filesystem path onto a `StoredAttachment` when appropriate (local sessions).
pub fn hydrate_attachment(
    mut stored: StoredAttachment,
    attachments_dir: &Path,
    include_local_path: bool,
) -> Attachment {
    if include_local_path && let Some(ref file_name) = stored.file_name {
        stored.attachment.local_path = Some(attachments_dir.join(file_name).display().to_string());
    }
    stored.attachment
}

// ---------------------------------------------------------------------------
// HMAC-SHA256 media session cookie (`zh_media`) & local HTTP delivery
// ---------------------------------------------------------------------------

fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..32 {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut mac = [0u8; 32];
    mac.copy_from_slice(&out);
    mac
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= std::hint::black_box(x ^ y);
    }
    std::hint::black_box(diff) == 0
}

fn mint_media_cookie(key: &[u8; 32], device_id: &DeviceId, now_secs: i64) -> String {
    let exp = now_secs + MEDIA_COOKIE_MAX_AGE_SECS;
    let payload = format!("{}.{exp}", device_id.as_str());
    let mac = hmac_sha256(key, payload.as_bytes());
    let mac_b64 = Base64UrlSafeNoPadding::encode_to_string(mac).unwrap_or_default();
    let full = format!("{payload}.{mac_b64}");
    Base64UrlSafeNoPadding::encode_to_string(full.as_bytes()).unwrap_or_default()
}

fn verify_media_cookie(key: &[u8; 32], raw_cookie: &str, now_secs: i64) -> Option<DeviceId> {
    let decoded_bytes = Base64UrlSafeNoPadding::decode_to_vec(raw_cookie, None).ok()?;
    let decoded = String::from_utf8(decoded_bytes).ok()?;
    let mut parts = decoded.splitn(3, '.');
    let device_id = parts.next()?;
    let exp_str = parts.next()?;
    let mac_b64 = parts.next()?;
    if device_id.is_empty() {
        return None;
    }
    let exp: i64 = exp_str.parse().ok()?;
    if exp <= now_secs {
        return None;
    }
    let provided_mac = Base64UrlSafeNoPadding::decode_to_vec(mac_b64, None).ok()?;
    let payload = format!("{device_id}.{exp_str}");
    let expected_mac = hmac_sha256(key, payload.as_bytes());
    if !ct_eq(&provided_mac, &expected_mac) {
        return None;
    }
    Some(DeviceId::from(device_id))
}

fn extract_cookie<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    for val in headers.get_all(COOKIE) {
        let Ok(s) = val.to_str() else { continue };
        for part in s.split(';') {
            let part = part.trim();
            if let Some((k, v)) = part.split_once('=')
                && k.trim() == name
            {
                return Some(v.trim());
            }
        }
    }
    None
}

/// `POST /api/attachments/session`: validates `Authorization: Bearer <device_token>` and sets
/// the scoped `HttpOnly` `zh_media` cookie.
pub(crate) async fn post_session(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let Some(token) = token else {
        return crate::http::error(RpcError::unauthenticated("device token required"));
    };
    let store = state.store.clone();
    let device = match tokio::task::spawn_blocking(move || store.device_for_token(&token)).await {
        Ok(Ok(Some(device))) => device,
        Ok(Ok(None)) => {
            return crate::http::error(RpcError::unauthenticated("invalid device token"));
        }
        Ok(Err(err)) => return crate::http::error(RpcError::internal(err.to_string())),
        Err(err) => return crate::http::error(RpcError::internal(err.to_string())),
    };

    let now_secs = now_ms() / 1000;
    let cookie_val = mint_media_cookie(&state.media_cookie_key, &device.id, now_secs);
    let is_https = headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|o| {
            o.len() >= 8
                && o.get(..8)
                    .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
        })
        || headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|p| {
                p.split(',')
                    .next()
                    .is_some_and(|first| first.trim().eq_ignore_ascii_case("https"))
            });
    let secure_attr = if is_https { "; Secure" } else { "" };
    let set_cookie = format!(
        "{MEDIA_COOKIE_NAME}={cookie_val}; HttpOnly; SameSite=Strict{secure_attr}; Path=/api/attachments/; Max-Age={MEDIA_COOKIE_MAX_AGE_SECS}"
    );
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(val) = HeaderValue::from_str(&set_cookie) {
        response.headers_mut().insert(SET_COOKIE, val);
    }
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct MediaQuery {
    #[serde(default)]
    download: Option<String>,
}

/// `GET /api/attachments/company/{company_id}/{attachment_id}`
pub(crate) async fn get_company_attachment(
    State(state): State<AppState>,
    AxumPath((company_id, attachment_id)): AxumPath<(String, String)>,
    Query(query): Query<MediaQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(status) = authenticate_media_request(&state, &headers).await {
        return status.into_response();
    }
    let company_id = CompanyId::from(company_id);
    let attachment_id = AttachmentId::from(attachment_id);
    let store = state.store.clone();
    let lookup = tokio::task::spawn_blocking(move || {
        let db = store.company(&company_id)?;
        let stored = db.get_attachment(&attachment_id)?;
        let dir = store.company_attachments_dir(&company_id);
        Ok::<_, zerohead_store::StoreError>((stored, dir))
    })
    .await;

    let (stored, dir) = match lookup {
        Ok(Ok((Some(stored), dir))) => (stored, dir),
        Ok(Ok((None, _))) => return StatusCode::NOT_FOUND.into_response(),
        Ok(Err(zerohead_store::StoreError::NotFound(_))) => {
            return StatusCode::NOT_FOUND.into_response();
        }
        Ok(Err(err)) => return crate::http::error(RpcError::internal(err.to_string())),
        Err(err) => return crate::http::error(RpcError::internal(err.to_string())),
    };

    serve_stored_media(
        stored,
        dir,
        &headers,
        query.download.as_deref() == Some("1"),
    )
    .await
}

/// `GET /api/attachments/chat/{chat_id}/{attachment_id}`
pub(crate) async fn get_chat_attachment(
    State(state): State<AppState>,
    AxumPath((chat_id, attachment_id)): AxumPath<(String, String)>,
    Query(query): Query<MediaQuery>,
    headers: HeaderMap,
) -> Response {
    if let Err(status) = authenticate_media_request(&state, &headers).await {
        return status.into_response();
    }
    let chat_id = StandaloneChatId::from(chat_id);
    let attachment_id = AttachmentId::from(attachment_id);
    let store = state.store.clone();
    let lookup = tokio::task::spawn_blocking(move || {
        let stored = store.get_standalone_chat_attachment(&chat_id, &attachment_id)?;
        let dir = store.standalone_chat_attachments_dir(&chat_id)?;
        Ok::<_, zerohead_store::StoreError>((stored, dir))
    })
    .await;

    let (stored, dir) = match lookup {
        Ok(Ok((Some(stored), dir))) => (stored, dir),
        Ok(Ok((None, _))) => return StatusCode::NOT_FOUND.into_response(),
        Ok(Err(zerohead_store::StoreError::NotFound(_)))
        | Ok(Err(zerohead_store::StoreError::Invalid(_))) => {
            return StatusCode::NOT_FOUND.into_response();
        }
        Ok(Err(err)) => return crate::http::error(RpcError::internal(err.to_string())),
        Err(err) => return crate::http::error(RpcError::internal(err.to_string())),
    };

    serve_stored_media(
        stored,
        dir,
        &headers,
        query.download.as_deref() == Some("1"),
    )
    .await
}

async fn authenticate_media_request(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(), StatusCode> {
    let Some(raw) = extract_cookie(headers, MEDIA_COOKIE_NAME) else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    let now_secs = now_ms() / 1000;
    let Some(device_id) = verify_media_cookie(&state.media_cookie_key, raw, now_secs) else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    let store = state.store.clone();
    let exists = tokio::task::spawn_blocking(move || store.device_exists(&device_id)).await;
    match exists {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => Err(StatusCode::UNAUTHORIZED),
        _ => Err(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn serve_stored_media(
    stored: StoredAttachment,
    dir: PathBuf,
    headers: &HeaderMap,
    force_download: bool,
) -> Response {
    if stored.attachment.kind == AttachmentKind::Link {
        return StatusCode::NOT_FOUND.into_response();
    }
    let (Some(file_name), Some(mime_type)) = (stored.file_name, stored.attachment.mime_type) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Guard against any unexpected path separators in file_name.
    if file_name.contains('/') || file_name.contains('\\') || file_name.contains("..") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let file_path = dir.join(&file_name);
    let range_header = headers
        .get(RANGE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);

    let mut file = match tokio::fs::File::open(&file_path).await {
        Ok(f) => f,
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    let total = match file.metadata().await {
        Ok(m) => m.len(),
        Err(_) => return StatusCode::NOT_FOUND.into_response(),
    };
    if total == 0 {
        return StatusCode::NOT_FOUND.into_response();
    }

    let disposition_name = build_download_filename(&stored.attachment.title, &file_name);
    let disposition = if force_download {
        format!("attachment; filename=\"{disposition_name}\"")
    } else {
        format!("inline; filename=\"{disposition_name}\"")
    };

    let mut resp = if let Some(range_str) = range_header {
        let Some((start, end)) = parse_single_byte_range(&range_str, total) else {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            if let Ok(v) = HeaderValue::from_str(&format!("bytes */{total}")) {
                r.headers_mut().insert(CONTENT_RANGE, v);
            }
            r.headers_mut().insert(
                HeaderName::from_static("x-content-type-options"),
                HeaderValue::from_static("nosniff"),
            );
            r.headers_mut().insert(
                HeaderName::from_static("cross-origin-resource-policy"),
                HeaderValue::from_static("same-origin"),
            );
            return r;
        };
        if file.seek(SeekFrom::Start(start)).await.is_err() {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        let len = end - start + 1;
        let stream = ReaderStream::new(file.take(len));
        let mut r = Response::new(Body::from_stream(stream));
        *r.status_mut() = StatusCode::PARTIAL_CONTENT;
        if let Ok(v) = HeaderValue::from_str(&len.to_string()) {
            r.headers_mut().insert(CONTENT_LENGTH, v);
        }
        if let Ok(v) = HeaderValue::from_str(&format!("bytes {start}-{end}/{total}")) {
            r.headers_mut().insert(CONTENT_RANGE, v);
        }
        r
    } else {
        let stream = ReaderStream::new(file);
        let mut r = Response::new(Body::from_stream(stream));
        *r.status_mut() = StatusCode::OK;
        if let Ok(v) = HeaderValue::from_str(&total.to_string()) {
            r.headers_mut().insert(CONTENT_LENGTH, v);
        }
        r
    };

    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&mime_type) {
        h.insert(CONTENT_TYPE, v);
    }
    h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(
        CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    h.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    h.insert(REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(
        CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    if let Ok(v) = HeaderValue::from_str(&disposition) {
        h.insert(CONTENT_DISPOSITION, v);
    }
    resp
}

/// Parses a single HTTP `Range: bytes=start-end` header against `total` bytes.
fn parse_single_byte_range(header: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let trimmed = header.trim();
    if trimmed.len() < 6
        || !trimmed
            .get(..6)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bytes="))
    {
        return None;
    }
    let spec = &trimmed[6..];
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() {
        // Suffix range: bytes=-N
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        return Some((start, total - 1));
    }
    let start: u64 = start_s.parse().ok()?;
    if start >= total {
        return None;
    }
    let end = if end_s.is_empty() {
        total - 1
    } else {
        let parsed_end: u64 = end_s.parse().ok()?;
        if parsed_end < start {
            return None;
        }
        parsed_end.min(total - 1)
    };
    Some((start, end))
}

fn build_download_filename(title: &str, stored_file_name: &str) -> String {
    let ext = Path::new(stored_file_name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("bin");
    let trimmed_title = title.trim();
    let suffix = format!(".{ext}");
    let stripped = if trimmed_title.len() > suffix.len()
        && trimmed_title
            .get(trimmed_title.len() - suffix.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(&suffix))
    {
        &trimmed_title[..trimmed_title.len() - suffix.len()]
    } else {
        trimmed_title
    };
    let stem: String = stripped
        .chars()
        .filter(|&c| !is_bidi_control(c))
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .trim()
        .chars()
        .take(80)
        .collect();
    let stem = if stem.is_empty() {
        "attachment".to_owned()
    } else {
        stem
    };
    format!("{stem}.{ext}")
}

// ---------------------------------------------------------------------------
// Chunked owner uploads
// ---------------------------------------------------------------------------

/// In-memory owner uploads. Sessions live at most [`UPLOAD_TTL`] after the last chunk.
pub(crate) struct AttachmentUploadManager {
    inner: StdMutex<UploadInner>,
}

struct UploadInner {
    sessions: HashMap<String, UploadSession>,
}

struct PendingUpload {
    company_id: CompanyId,
    task_id: zerohead_core::TaskId,
    comment_id: Option<zerohead_core::CommentId>,
    kind: AttachmentKind,
    title: Option<String>,
    caption: Option<String>,
    file_name: Option<String>,
    total_bytes: u64,
}

struct UploadSession {
    company_id: CompanyId,
    task_id: zerohead_core::TaskId,
    comment_id: Option<zerohead_core::CommentId>,
    kind: AttachmentKind,
    title: Option<String>,
    caption: Option<String>,
    file_name: Option<String>,
    total_bytes: u64,
    received_bytes: u64,
    header: Vec<u8>,
    hasher: Sha256,
    file: Option<File>,
    staging_path: PathBuf,
    updated_at: Instant,
    sniffed_ok: bool,
}

impl AttachmentUploadManager {
    pub(crate) fn new() -> Self {
        Self {
            inner: StdMutex::new(UploadInner {
                sessions: HashMap::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, UploadInner> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn begin(&self, upload: PendingUpload, uploads_dir: &Path) -> Result<(String, u32), String> {
        let mut inner = self.lock();
        sweep_expired(&mut inner);
        if inner.sessions.len() >= MAX_ACTIVE_UPLOADS {
            return Err("full".into());
        }
        std::fs::create_dir_all(uploads_dir)
            .map_err(|e| format!("could not create upload directory: {e}"))?;
        let upload_id = AttachmentId::new().as_str().to_owned();
        let staging_path = uploads_dir.join(format!("{upload_id}.part"));
        let file = create_private_file(&staging_path)?;
        inner.sessions.insert(
            upload_id.clone(),
            UploadSession {
                company_id: upload.company_id,
                task_id: upload.task_id,
                comment_id: upload.comment_id,
                kind: upload.kind,
                title: upload.title,
                caption: upload.caption,
                file_name: upload.file_name,
                total_bytes: upload.total_bytes,
                received_bytes: 0,
                header: Vec::new(),
                hasher: Sha256::new(),
                file: Some(file),
                staging_path,
                updated_at: Instant::now(),
                sniffed_ok: false,
            },
        );
        Ok((upload_id, MAX_ATTACHMENT_CHUNK_BYTES))
    }

    fn write_chunk(
        &self,
        upload_id: &str,
        offset: u64,
        data: &[u8],
    ) -> Result<u64, ChunkWriteError> {
        let mut inner = self.lock();
        sweep_expired(&mut inner);
        let (kind, received, total, header_len, sniffed_ok) = {
            let Some(session) = inner.sessions.get(upload_id) else {
                return Err(ChunkWriteError::NotFound);
            };
            if offset != session.received_bytes {
                return Err(ChunkWriteError::Invalid(
                    "chunk offset does not match the bytes already received".into(),
                ));
            }
            if data.is_empty() {
                return Err(ChunkWriteError::Invalid("chunk is empty".into()));
            }
            if data.len() > MAX_ATTACHMENT_CHUNK_BYTES as usize {
                return Err(ChunkWriteError::Invalid(
                    "chunk exceeds the maximum chunk size".into(),
                ));
            }
            (
                session.kind,
                session.received_bytes,
                session.total_bytes,
                session.header.len(),
                session.sniffed_ok,
            )
        };
        let Some(next) = received
            .checked_add(data.len() as u64)
            .filter(|n| *n <= total)
        else {
            return Err(ChunkWriteError::Invalid(
                "chunk would exceed the declared upload size".into(),
            ));
        };
        let room = SNIFF_HEADER_LEN.saturating_sub(header_len);
        let header_extra: Vec<u8> = if room == 0 {
            Vec::new()
        } else {
            data[..room.min(data.len())].to_vec()
        };
        let sniff_now =
            !sniffed_ok && (header_len + header_extra.len() >= SNIFF_HEADER_LEN || next == total);
        if sniff_now {
            let mut header = inner
                .sessions
                .get(upload_id)
                .expect("upload session remains")
                .header
                .clone();
            header.extend_from_slice(&header_extra);
            if let Err(message) = sniff_media(kind, &header) {
                if let Some(session) = inner.sessions.remove(upload_id) {
                    drop(inner);
                    discard_session(session);
                }
                return Err(ChunkWriteError::Invalid(message));
            }
        }
        let write_result = {
            let session = inner
                .sessions
                .get_mut(upload_id)
                .expect("upload session remains");
            if !header_extra.is_empty() {
                session.header.extend_from_slice(&header_extra);
            }
            if sniff_now {
                session.sniffed_ok = true;
            }
            session
                .file
                .as_mut()
                .expect("staging file stays open until finish")
                .write_all(data)
        };
        if let Err(error) = write_result {
            if let Some(session) = inner.sessions.remove(upload_id) {
                drop(inner);
                discard_session(session);
            }
            return Err(ChunkWriteError::Invalid(format!(
                "could not write upload: {error}"
            )));
        }
        let session = inner
            .sessions
            .get_mut(upload_id)
            .expect("upload session remains");
        session.hasher.update(data);
        session.received_bytes = next;
        session.updated_at = Instant::now();
        Ok(next)
    }

    fn take(&self, upload_id: &str) -> Option<UploadSession> {
        let mut inner = self.lock();
        sweep_expired(&mut inner);
        inner.sessions.remove(upload_id)
    }

    fn abort(&self, upload_id: &str) -> bool {
        let mut inner = self.lock();
        sweep_expired(&mut inner);
        let Some(session) = inner.sessions.remove(upload_id) else {
            return false;
        };
        discard_session(session);
        true
    }
}

#[derive(Debug)]
enum ChunkWriteError {
    NotFound,
    Invalid(String),
}

fn sweep_expired(inner: &mut UploadInner) {
    let now = Instant::now();
    let expired: Vec<String> = inner
        .sessions
        .iter()
        .filter(|(_, session)| now.duration_since(session.updated_at) >= UPLOAD_TTL)
        .map(|(id, _)| id.clone())
        .collect();
    for id in expired {
        if let Some(session) = inner.sessions.remove(&id) {
            discard_session(session);
        }
    }
}

fn discard_session(mut session: UploadSession) {
    let path = session.staging_path;
    session.file.take();
    let _ = std::fs::remove_file(path);
}

fn plain_file_name(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let base = Path::new(raw)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(raw);
    let cleaned: String = base
        .chars()
        .filter(|&c| !is_bidi_control(c) && !c.is_control())
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.chars().take(MAX_ATTACHMENT_TITLE_CHARS).collect())
    }
}

fn uploads_dir(store: &zerohead_store::Store, company_id: &CompanyId) -> PathBuf {
    store.company_attachments_dir(company_id).join(".uploads")
}

// ---------------------------------------------------------------------------
// `/ws` RPC handlers
// ---------------------------------------------------------------------------

pub(crate) async fn dispatch(
    state: &AppState,
    method: &str,
    raw: serde_json::Value,
    remote: bool,
) -> Outcome<serde_json::Value> {
    match method {
        "attachments.list" => {
            let params: AttachmentsListParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_list(state, params, remote).await
        }
        "attachments.read" => {
            let params: AttachmentsReadParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_read(state, params).await
        }
        "attachments.delete" => {
            let params: AttachmentsDeleteParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_delete(state, params).await
        }
        "attachments.upload_start" => {
            let params: AttachmentsUploadStartParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_upload_start(state, params).await
        }
        "attachments.upload_chunk" => {
            let params: AttachmentsUploadChunkParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_upload_chunk(state, params).await
        }
        "attachments.upload_finish" => {
            let params: AttachmentsUploadFinishParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_upload_finish(state, params, remote).await
        }
        "attachments.upload_abort" => {
            let params: AttachmentsUploadAbortParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_upload_abort(state, params).await
        }
        "attachments.list_company" => {
            let params: AttachmentsListCompanyParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_list_company(state, params, remote).await
        }
        "standalone_chat.attachments" => {
            let params: StandaloneChatAttachmentsParams = serde_json::from_value(raw)
                .map_err(|e| Failure::from(RpcError::invalid(e.to_string())))?;
            rpc_standalone_list(state, params, remote).await
        }
        _ => Err(Failure::from(RpcError::not_found(format!(
            "unknown method `{method}`"
        )))),
    }
}

pub(crate) async fn rpc_list(
    state: &AppState,
    params: AttachmentsListParams,
    remote: bool,
) -> Outcome<serde_json::Value> {
    let store = state.store.clone();
    let attachments = blocking(move || {
        let db = store.company(&params.company_id).map_err(Failure::from)?;
        let dir = store.company_attachments_dir(&params.company_id);
        let rows = db
            .list_attachments(&params.task_id, params.run_id.as_ref())
            .map_err(Failure::from)?;
        Ok(rows
            .into_iter()
            .map(|stored| hydrate_attachment(stored, &dir, !remote))
            .collect::<Vec<_>>())
    })
    .await?;
    Ok(serde_json::to_value(AttachmentsListResult { attachments }).unwrap())
}

pub(crate) async fn rpc_standalone_list(
    state: &AppState,
    params: StandaloneChatAttachmentsParams,
    remote: bool,
) -> Outcome<serde_json::Value> {
    let store = state.store.clone();
    let attachments = blocking(move || {
        let dir = store
            .standalone_chat_attachments_dir(&params.chat_id)
            .map_err(Failure::from)?;
        let rows = store
            .list_standalone_chat_attachments(&params.chat_id, params.message_id.as_ref())
            .map_err(Failure::from)?;
        Ok(rows
            .into_iter()
            .map(|stored| hydrate_attachment(stored, &dir, !remote))
            .collect::<Vec<_>>())
    })
    .await?;
    Ok(serde_json::to_value(StandaloneChatAttachmentsResult { attachments }).unwrap())
}

pub(crate) async fn rpc_read(
    state: &AppState,
    params: AttachmentsReadParams,
) -> Outcome<serde_json::Value> {
    match (&params.company_id, &params.chat_id) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(Failure::from(RpcError::invalid(
                "provide exactly one of company_id or chat_id",
            )));
        }
        _ => {}
    }
    let offset = params.offset.unwrap_or(0);
    let limit = params
        .limit
        .unwrap_or(MAX_ATTACHMENT_CHUNK_BYTES)
        .clamp(1, MAX_ATTACHMENT_CHUNK_BYTES) as usize;
    let store = state.store.clone();
    let result = blocking(move || {
        let (stored, dir) = if let Some(company_id) = params.company_id {
            let db = store.company(&company_id).map_err(Failure::from)?;
            let stored = db
                .get_attachment(&params.attachment_id)
                .map_err(Failure::from)?
                .ok_or_else(|| Failure::from(RpcError::not_found("attachment not found")))?;
            (stored, store.company_attachments_dir(&company_id))
        } else {
            let chat_id = params.chat_id.unwrap();
            let stored = store
                .get_standalone_chat_attachment(&chat_id, &params.attachment_id)
                .map_err(Failure::from)?
                .ok_or_else(|| Failure::from(RpcError::not_found("attachment not found")))?;
            let dir = store
                .standalone_chat_attachments_dir(&chat_id)
                .map_err(Failure::from)?;
            (stored, dir)
        };

        if stored.attachment.kind == AttachmentKind::Link {
            return Err(Failure::from(RpcError::invalid(
                "link attachments have no binary content",
            )));
        }
        let (Some(file_name), Some(mime_type)) = (stored.file_name, stored.attachment.mime_type)
        else {
            return Err(Failure::from(RpcError::not_found(
                "attachment file missing",
            )));
        };
        if file_name.contains('/') || file_name.contains('\\') || file_name.contains("..") {
            return Err(Failure::from(RpcError::not_found(
                "attachment file missing",
            )));
        }
        let path = dir.join(&file_name);
        let mut file = File::open(&path)
            .map_err(|_| Failure::from(RpcError::not_found("attachment file not found on disk")))?;
        let total_bytes = file
            .metadata()
            .map_err(|e| Failure::from(RpcError::internal(e.to_string())))?
            .len();
        if offset > total_bytes {
            return Err(Failure::from(RpcError::invalid(
                "offset exceeds attachment size",
            )));
        }
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| Failure::from(RpcError::internal(e.to_string())))?;
        let to_read = (total_bytes - offset).min(limit as u64) as usize;
        let mut buf = vec![0u8; to_read];
        if to_read > 0 {
            file.read_exact(&mut buf)
                .map_err(|e| Failure::from(RpcError::internal(e.to_string())))?;
        }
        let bytes_read = buf.len() as u64;
        let done = offset + bytes_read >= total_bytes;
        let data_base64 = Base64::encode_to_string(&buf)
            .map_err(|e| Failure::from(RpcError::internal(e.to_string())))?;
        Ok(AttachmentsReadResult {
            data_base64,
            mime_type,
            offset,
            bytes_read,
            total_bytes,
            done,
        })
    })
    .await?;
    Ok(serde_json::to_value(result).unwrap())
}

pub(crate) async fn rpc_delete(
    state: &AppState,
    params: AttachmentsDeleteParams,
) -> Outcome<serde_json::Value> {
    match (&params.company_id, &params.chat_id) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(Failure::from(RpcError::invalid(
                "provide exactly one of company_id or chat_id",
            )));
        }
        _ => {}
    }
    let store = state.store.clone();
    let company_id_clone = params.company_id.clone();
    let chat_id_clone = params.chat_id.clone();
    let attachment_id = params.attachment_id.clone();
    let deleted = blocking(move || {
        if let Some(company_id) = company_id_clone {
            let db = store.company(&company_id).map_err(Failure::from)?;
            let removed = db
                .delete_attachment(&attachment_id)
                .map_err(Failure::from)?;
            if let Some(stored) = removed {
                if let Some(file_name) = stored.file_name {
                    let _ = std::fs::remove_file(
                        store.company_attachments_dir(&company_id).join(file_name),
                    );
                }
                return Ok(Some((Some(company_id), stored.attachment.task_id, None)));
            }
            Ok(None)
        } else {
            let chat_id = chat_id_clone.unwrap();
            let removed = store
                .delete_standalone_chat_attachment(&chat_id, &attachment_id)
                .map_err(Failure::from)?;
            if let Some(stored) = removed {
                if let Some(file_name) = stored.file_name
                    && let Ok(dir) = store.standalone_chat_attachments_dir(&chat_id)
                {
                    let _ = std::fs::remove_file(dir.join(file_name));
                }
                return Ok(Some((None, None, Some(chat_id))));
            }
            Ok(None)
        }
    })
    .await?;

    if let Some((company_id, task_id, chat_id)) = deleted {
        if let (Some(company_id), Some(task_id)) = (company_id, task_id) {
            state.engine.publish(
                &company_id,
                Event::AttachmentDeleted {
                    attachment_id: params.attachment_id,
                    task_id,
                },
            );
        } else if let Some(chat_id) = chat_id {
            state
                .standalone_chat
                .emit(InstallEvent::StandaloneChatAttachmentDeleted {
                    chat_id,
                    attachment_id: params.attachment_id,
                });
        }
        Ok(serde_json::to_value(AttachmentsDeleteResult { deleted: true }).unwrap())
    } else {
        Ok(serde_json::to_value(AttachmentsDeleteResult { deleted: false }).unwrap())
    }
}

pub(crate) async fn rpc_upload_start(
    state: &AppState,
    params: AttachmentsUploadStartParams,
) -> Outcome<serde_json::Value> {
    if params.kind == AttachmentKind::Link {
        return Err(Failure::from(RpcError::invalid(
            "owner uploads accept images and videos only",
        )));
    }
    if params.total_bytes == 0 {
        return Err(Failure::from(RpcError::invalid(
            "upload must contain at least one byte",
        )));
    }
    let max_bytes = match params.kind {
        AttachmentKind::Image => MAX_IMAGE_ATTACHMENT_BYTES,
        AttachmentKind::Video => MAX_VIDEO_ATTACHMENT_BYTES,
        AttachmentKind::Link => 0,
    };
    if params.total_bytes > max_bytes {
        return Err(Failure::from(RpcError::invalid(format!(
            "file exceeds maximum size of {} MiB",
            max_bytes / (1024 * 1024)
        ))));
    }
    let store = state.store.clone();
    let uploads = state.uploads.clone();
    let started = blocking(move || {
        let db = store.company(&params.company_id).map_err(Failure::from)?;
        db.get_task(&params.task_id).map_err(Failure::from)?;
        if let Some(comment_id) = &params.comment_id {
            let belongs = db
                .comment_belongs_to_task(comment_id, &params.task_id)
                .map_err(Failure::from)?;
            if !belongs {
                return Err(Failure::from(RpcError::invalid(
                    "comment does not belong to this task",
                )));
            }
        }
        let title = params.title.as_deref().and_then(|raw| {
            if raw.trim().is_empty() {
                None
            } else {
                Some(sanitize_title(Some(raw), "Attachment"))
            }
        });
        let caption = sanitize_caption(params.caption.as_deref());
        let file_name = plain_file_name(params.file_name.as_deref());
        let dir = uploads_dir(&store, &params.company_id);
        match uploads.begin(
            PendingUpload {
                company_id: params.company_id,
                task_id: params.task_id,
                comment_id: params.comment_id,
                kind: params.kind,
                title,
                caption,
                file_name,
                total_bytes: params.total_bytes,
            },
            &dir,
        ) {
            Ok((upload_id, chunk_size)) => Ok(AttachmentsUploadStartResult {
                upload_id,
                chunk_size,
            }),
            Err(message) if message == "full" => Err(Failure::from(RpcError::conflict(
                "too many uploads are in progress; finish or abort one first",
            ))),
            Err(message) => Err(Failure::from(RpcError::invalid(message))),
        }
    })
    .await?;
    Ok(serde_json::to_value(started).unwrap())
}

pub(crate) async fn rpc_upload_chunk(
    state: &AppState,
    params: AttachmentsUploadChunkParams,
) -> Outcome<serde_json::Value> {
    if params.upload_id.trim().is_empty() {
        return Err(Failure::from(RpcError::invalid("upload_id is required")));
    }
    let decoded = Base64::decode_to_vec(params.data_base64.as_bytes(), None)
        .map_err(|_| Failure::from(RpcError::invalid("chunk is not valid base64")))?;
    if decoded.is_empty() {
        return Err(Failure::from(RpcError::invalid("chunk is empty")));
    }
    if decoded.len() > MAX_ATTACHMENT_CHUNK_BYTES as usize {
        return Err(Failure::from(RpcError::invalid(
            "chunk exceeds the maximum chunk size",
        )));
    }
    let uploads = state.uploads.clone();
    let upload_id = params.upload_id;
    let offset = params.offset;
    let received_bytes =
        blocking(
            move || match uploads.write_chunk(&upload_id, offset, &decoded) {
                Ok(received_bytes) => Ok(received_bytes),
                Err(ChunkWriteError::NotFound) => Err(Failure::from(RpcError::not_found(
                    "upload not found or expired",
                ))),
                Err(ChunkWriteError::Invalid(message)) => {
                    Err(Failure::from(RpcError::invalid(message)))
                }
            },
        )
        .await?;
    Ok(serde_json::to_value(AttachmentsUploadChunkResult { received_bytes }).unwrap())
}

pub(crate) async fn rpc_upload_finish(
    state: &AppState,
    params: AttachmentsUploadFinishParams,
    remote: bool,
) -> Outcome<serde_json::Value> {
    let store = state.store.clone();
    let uploads = state.uploads.clone();
    let upload_id = params.upload_id;
    let finished = blocking(move || finish_upload(&store, &uploads, &upload_id, remote)).await?;
    state.engine.publish(
        &finished.company_id,
        Event::AttachmentCreated {
            attachment: Box::new(finished.event_attachment),
        },
    );
    Ok(serde_json::to_value(AttachmentsUploadFinishResult {
        attachment: finished.response_attachment,
    })
    .unwrap())
}

struct FinishedUpload {
    company_id: CompanyId,
    event_attachment: Attachment,
    response_attachment: Attachment,
}

fn finish_upload(
    store: &zerohead_store::Store,
    uploads: &AttachmentUploadManager,
    upload_id: &str,
    remote: bool,
) -> Outcome<FinishedUpload> {
    let Some(mut session) = uploads.take(upload_id) else {
        return Err(Failure::from(RpcError::not_found(
            "upload not found or expired",
        )));
    };
    let fail = |session: UploadSession, error: Failure| -> Outcome<FinishedUpload> {
        discard_session(session);
        Err(error)
    };
    if session.received_bytes != session.total_bytes || session.total_bytes == 0 {
        return fail(
            session,
            Failure::from(RpcError::invalid("upload is incomplete")),
        );
    }
    let sniffed = match sniff_media(session.kind, &session.header) {
        Ok(sniffed) => sniffed,
        Err(message) => return fail(session, Failure::from(RpcError::invalid(message))),
    };
    if session.total_bytes > sniffed.max_bytes {
        return fail(
            session,
            Failure::from(RpcError::invalid(format!(
                "file exceeds maximum size of {} MiB",
                sniffed.max_bytes / (1024 * 1024)
            ))),
        );
    }
    if let Some(file) = session.file.as_mut()
        && let Err(error) = file.flush().and_then(|_| file.sync_all())
    {
        return fail(
            session,
            Failure::from(RpcError::invalid(format!(
                "could not store upload: {error}"
            ))),
        );
    }
    session.file.take();
    let digest = session.hasher.clone().finalize();
    let sha256 = hex_lower(&digest);
    let id = AttachmentId::new();
    let file_name = format!("{id}.{}", sniffed.ext);
    let dest_dir = store.company_attachments_dir(&session.company_id);
    if let Err(error) = std::fs::create_dir_all(&dest_dir) {
        discard_session(session);
        return Err(Failure::from(RpcError::invalid(format!(
            "could not create attachments directory: {error}"
        ))));
    }
    let final_path = dest_dir.join(&file_name);
    if let Err(error) = std::fs::rename(&session.staging_path, &final_path) {
        discard_session(session);
        return Err(Failure::from(RpcError::invalid(format!(
            "could not store upload: {error}"
        ))));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(error) =
            std::fs::set_permissions(&final_path, std::fs::Permissions::from_mode(0o600))
        {
            let _ = std::fs::remove_file(&final_path);
            return Err(Failure::from(RpcError::invalid(format!(
                "could not store upload: {error}"
            ))));
        }
    }
    let company_id = session.company_id.clone();
    let task_id = session.task_id.clone();
    let comment_id = session.comment_id.clone();
    let db = match store.company(&company_id) {
        Ok(db) => db,
        Err(error) => {
            let _ = std::fs::remove_file(&final_path);
            return Err(Failure::from(error));
        }
    };
    if let Err(error) = db.get_task(&task_id) {
        let _ = std::fs::remove_file(&final_path);
        return Err(Failure::from(error));
    }
    if let Some(comment_id) = &comment_id {
        match db.comment_belongs_to_task(comment_id, &task_id) {
            Ok(true) => {}
            Ok(false) => {
                let _ = std::fs::remove_file(&final_path);
                return Err(Failure::from(RpcError::invalid(
                    "comment does not belong to this task",
                )));
            }
            Err(error) => {
                let _ = std::fs::remove_file(&final_path);
                return Err(Failure::from(error));
            }
        }
    }
    let title = sanitize_title(
        session.title.as_deref(),
        session.file_name.as_deref().unwrap_or("Attachment"),
    );
    let inserted = match db.insert_attachment(NewCompanyAttachment {
        id,
        task_id,
        run_id: None,
        agent_id: None,
        comment_id,
        kind: session.kind,
        title,
        caption: session.caption.clone(),
        mime_type: Some(sniffed.mime_type.to_owned()),
        file_name: Some(file_name),
        bytes: Some(session.total_bytes),
        sha256: Some(sha256),
        url: None,
    }) {
        Ok(stored) => stored,
        Err(error) => {
            let _ = std::fs::remove_file(&final_path);
            return Err(Failure::from(error));
        }
    };
    let mut response = hydrate_attachment(inserted, &dest_dir, !remote);
    let mut event_attachment = response.clone();
    event_attachment.local_path = None;
    if remote {
        response.local_path = None;
    }
    Ok(FinishedUpload {
        company_id,
        event_attachment,
        response_attachment: response,
    })
}

pub(crate) async fn rpc_upload_abort(
    state: &AppState,
    params: AttachmentsUploadAbortParams,
) -> Outcome<serde_json::Value> {
    let uploads = state.uploads.clone();
    let aborted = blocking(move || Ok(uploads.abort(&params.upload_id))).await?;
    Ok(serde_json::to_value(AttachmentsUploadAbortResult { aborted }).unwrap())
}

pub(crate) async fn rpc_list_company(
    state: &AppState,
    params: AttachmentsListCompanyParams,
    remote: bool,
) -> Outcome<serde_json::Value> {
    let store = state.store.clone();
    let listed = blocking(move || list_company_media(&store, &params, remote)).await?;
    Ok(serde_json::to_value(listed).unwrap())
}

fn list_company_media(
    store: &zerohead_store::Store,
    params: &AttachmentsListCompanyParams,
    remote: bool,
) -> Outcome<AttachmentsListCompanyResult> {
    let db = store.company(&params.company_id).map_err(Failure::from)?;
    let mut items = Vec::new();
    if params.source != Some(MediaSourceKind::StandaloneChat) {
        let dir = store.company_attachments_dir(&params.company_id);
        let rows = db.list_company_attachments().map_err(Failure::from)?;
        for row in rows {
            let source_kind = if row.task_kind == TaskKind::Chat {
                MediaSourceKind::Assistant
            } else {
                MediaSourceKind::Task
            };
            let mut attachment = hydrate_attachment(row.stored, &dir, !remote);
            if remote {
                attachment.local_path = None;
            }
            items.push(MediaLibraryItem {
                attachment,
                source_kind,
                task_number: Some(row.task_number),
                task_title: Some(row.task_title),
                agent_name: row.agent_name,
                chat_title: None,
            });
        }
    }
    let include_standalone = matches!(params.source, None | Some(MediaSourceKind::StandaloneChat))
        && params.agent_id.is_none()
        && !params.owner_only.unwrap_or(false);
    if include_standalone {
        let rows = store
            .list_standalone_chat_attachments_for_company(&params.company_id)
            .map_err(Failure::from)?;
        for row in rows {
            let chat_id = row
                .stored
                .attachment
                .chat_id
                .clone()
                .expect("standalone attachment has a chat id");
            let dir = store
                .standalone_chat_attachments_dir(&chat_id)
                .map_err(Failure::from)?;
            let mut attachment = hydrate_attachment(row.stored, &dir, !remote);
            if remote {
                attachment.local_path = None;
            }
            items.push(MediaLibraryItem {
                attachment,
                source_kind: MediaSourceKind::StandaloneChat,
                task_number: None,
                task_title: None,
                agent_name: None,
                chat_title: Some(row.chat_title),
            });
        }
    }
    assemble_media_library(items, params)
        .map_err(|message| Failure::from(RpcError::invalid(message)))
}

fn assemble_media_library(
    mut items: Vec<MediaLibraryItem>,
    params: &AttachmentsListCompanyParams,
) -> Result<AttachmentsListCompanyResult, String> {
    let query = params
        .query
        .as_deref()
        .map(str::trim)
        .filter(|query| !query.is_empty())
        .map(str::to_lowercase);
    items.retain(|item| library_item_matches(item, params, query.as_deref()));
    items.sort_by(|a, b| {
        b.attachment
            .created_at
            .cmp(&a.attachment.created_at)
            .then_with(|| b.attachment.id.as_str().cmp(a.attachment.id.as_str()))
    });
    let total_count = items.len() as u64;
    if let Some(cursor) = params.cursor.as_deref() {
        let (created_at, id) = parse_media_cursor(cursor)?;
        items.retain(|item| {
            item.attachment.created_at < created_at
                || (item.attachment.created_at == created_at && item.attachment.id.as_str() < id)
        });
    }
    let limit = params
        .limit
        .unwrap_or(MEDIA_LIBRARY_DEFAULT_LIMIT)
        .clamp(1, MEDIA_LIBRARY_MAX_LIMIT) as usize;
    let has_more = items.len() > limit;
    items.truncate(limit);
    let next_cursor = if has_more {
        items
            .last()
            .map(|item| format!("{}:{}", item.attachment.created_at, item.attachment.id))
    } else {
        None
    };
    Ok(AttachmentsListCompanyResult {
        items,
        next_cursor,
        total_count,
    })
}

fn library_item_matches(
    item: &MediaLibraryItem,
    params: &AttachmentsListCompanyParams,
    query: Option<&str>,
) -> bool {
    if let Some(kind) = params.kind
        && item.attachment.kind != kind
    {
        return false;
    }
    if params.media_only == Some(true)
        && !matches!(
            item.attachment.kind,
            AttachmentKind::Image | AttachmentKind::Video
        )
    {
        return false;
    }
    if let Some(source) = params.source
        && item.source_kind != source
    {
        return false;
    }
    if let Some(agent_id) = &params.agent_id
        && item.attachment.agent_id.as_ref() != Some(agent_id)
    {
        return false;
    }
    if params.owner_only == Some(true)
        && (item.source_kind == MediaSourceKind::StandaloneChat
            || item.attachment.agent_id.is_some())
    {
        return false;
    }
    if let Some(from_ts) = params.from_ts
        && item.attachment.created_at < from_ts
    {
        return false;
    }
    if let Some(to_ts) = params.to_ts
        && item.attachment.created_at > to_ts
    {
        return false;
    }
    if let Some(query) = query {
        let title = item.attachment.title.to_lowercase();
        let caption = item
            .attachment
            .caption
            .as_deref()
            .unwrap_or("")
            .to_lowercase();
        let task_title = item.task_title.as_deref().unwrap_or("").to_lowercase();
        let chat_title = item.chat_title.as_deref().unwrap_or("").to_lowercase();
        if !title.contains(query)
            && !caption.contains(query)
            && !task_title.contains(query)
            && !chat_title.contains(query)
        {
            return false;
        }
    }
    true
}

fn parse_media_cursor(cursor: &str) -> Result<(i64, &str), String> {
    let Some((created_at, id)) = cursor.split_once(':') else {
        return Err("cursor is not valid".into());
    };
    if created_at.is_empty() || id.is_empty() || id.contains(':') {
        return Err("cursor is not valid".into());
    }
    let created_at: i64 = created_at
        .parse()
        .map_err(|_| "cursor is not valid".to_owned())?;
    Ok((created_at, id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magic_byte_sniffer_accepts_valid_and_rejects_svg_and_bad_bytes() {
        let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        assert_eq!(
            sniff_media(AttachmentKind::Image, png).unwrap().mime_type,
            "image/png"
        );
        let jpg = b"\xFF\xD8\xFF\xE0\x00\x10JFIF";
        assert_eq!(
            sniff_media(AttachmentKind::Image, jpg).unwrap().mime_type,
            "image/jpeg"
        );
        let webp = b"RIFF\x24\x00\x00\x00WEBPVP8 ";
        assert_eq!(
            sniff_media(AttachmentKind::Image, webp).unwrap().mime_type,
            "image/webp"
        );
        let gif = b"GIF89a\x01\x00\x01\x00";
        assert_eq!(
            sniff_media(AttachmentKind::Image, gif).unwrap().mime_type,
            "image/gif"
        );
        let mp4 = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00";
        assert_eq!(
            sniff_media(AttachmentKind::Video, mp4).unwrap().mime_type,
            "video/mp4"
        );
        let mov = b"\x00\x00\x00\x14ftypqt  \x20\x05\x03\x00";
        assert_eq!(
            sniff_media(AttachmentKind::Video, mov).unwrap().mime_type,
            "video/quicktime"
        );
        let webm = b"\x1A\x45\xDF\xA3\x9F\x42\x86\x81\x01\x42\x82\x84webm";
        assert_eq!(
            sniff_media(AttachmentKind::Video, webm).unwrap().mime_type,
            "video/webm"
        );

        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
        let err = sniff_media(AttachmentKind::Image, svg).unwrap_err();
        assert!(err.contains("SVG"), "{err}");

        assert!(sniff_media(AttachmentKind::Image, b"<html>hi</html>").is_err());
        assert!(sniff_media(AttachmentKind::Image, b"SQLite format 3\0").is_err());
        assert!(sniff_media(AttachmentKind::Video, png).is_err());
    }

    #[test]
    fn url_validator_enforces_http_https_and_rejects_dangerous_schemes() {
        assert_eq!(
            validate_link_url("https://example.com/docs").unwrap(),
            "https://example.com/docs"
        );
        assert!(validate_link_url("javascript:alert(1)").is_err());
        assert!(validate_link_url("data:text/html,hi").is_err());
        assert!(validate_link_url("file:///etc/passwd").is_err());
        assert!(validate_link_url("https://user:pass@example.com").is_err());
        assert!(validate_link_url("https://example.com/\nfoo").is_err());
        assert!(validate_link_url("https://example.com/\u{202E}evil").is_err());
    }

    #[test]
    fn sanitizers_strip_bidi_controls_and_filename_avoids_doubled_ext() {
        assert_eq!(
            sanitize_title(Some("chart\u{202E}gnp.exe"), "fallback"),
            "chartgnp.exe"
        );
        assert_eq!(
            sanitize_caption(Some("hello\u{2066}world\u{2069}\u{200F}")),
            Some("helloworld".to_owned())
        );
        assert_eq!(
            build_download_filename("chart.png", "id123.png"),
            "chart.png"
        );
        assert_eq!(
            build_download_filename("CHART.PNG", "id123.png"),
            "CHART.png"
        );
        assert_eq!(
            build_download_filename("Q4 Revenue", "id123.png"),
            "Q4 Revenue.png"
        );
    }

    #[test]
    fn extract_standalone_attach_blocks_strips_fences_and_parses_items() {
        let input = "Here is the chart.\n\n```zerohead-attach\n{\"kind\":\"image\",\"path\":\"chart.png\",\"title\":\"Revenue\"}\n{\"kind\":\"link\",\"url\":\"https://example.com\",\"title\":\"Docs\"}\n```\n";
        let (cleaned, items) = extract_standalone_attach_blocks(input);
        assert_eq!(cleaned, "Here is the chart.");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, "image");
        assert_eq!(items[0].path.as_deref(), Some("chart.png"));
        assert_eq!(items[1].kind, "link");
        assert_eq!(items[1].url.as_deref(), Some("https://example.com"));
    }

    #[test]
    fn byte_range_parser_handles_standard_and_invalid_ranges() {
        assert_eq!(parse_single_byte_range("bytes=0-9", 100), Some((0, 9)));
        assert_eq!(parse_single_byte_range("BYTES=0-9", 100), Some((0, 9)));
        assert_eq!(parse_single_byte_range("bytes=50-", 100), Some((50, 99)));
        assert_eq!(parse_single_byte_range("bytes=-10", 100), Some((90, 99)));
        assert_eq!(parse_single_byte_range("bytes=0-500", 100), Some((0, 99)));
        assert_eq!(parse_single_byte_range("bytes=100-110", 100), None);
        assert_eq!(parse_single_byte_range("bytes=50-40", 100), None);
        assert_eq!(parse_single_byte_range("bytes=0-1, 2-3", 100), None);
    }

    #[test]
    fn media_cookie_round_trips_and_rejects_tampering_or_expiry() {
        let key = new_media_cookie_key();
        let device = DeviceId::from("dev-1");
        let cookie = mint_media_cookie(&key, &device, 1_000);
        assert_eq!(
            verify_media_cookie(&key, &cookie, 1_100),
            Some(device.clone())
        );
        assert_eq!(
            verify_media_cookie(&key, &cookie, 1_000 + MEDIA_COOKIE_MAX_AGE_SECS),
            None
        );
        assert_eq!(
            verify_media_cookie(&key, &format!("{cookie}x"), 1_100),
            None
        );
    }

    fn library_attachment(
        id: &str,
        created_at: i64,
        kind: AttachmentKind,
        title: &str,
        agent_id: Option<&str>,
    ) -> Attachment {
        Attachment {
            id: AttachmentId::from(id.to_owned()),
            task_id: Some(zerohead_core::TaskId::from("task".to_owned())),
            run_id: None,
            comment_id: None,
            agent_id: agent_id.map(|id| zerohead_core::AgentId::from(id.to_owned())),
            chat_id: None,
            message_id: None,
            kind,
            title: title.to_owned(),
            caption: None,
            mime_type: Some("image/png".to_owned()),
            bytes: Some(10),
            url: None,
            local_path: Some("/data/secret.png".to_owned()),
            created_at,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn library_item(
        id: &str,
        created_at: i64,
        kind: AttachmentKind,
        title: &str,
        source: MediaSourceKind,
        agent_id: Option<&str>,
        task_title: Option<&str>,
        chat_title: Option<&str>,
    ) -> MediaLibraryItem {
        let mut attachment = library_attachment(id, created_at, kind, title, agent_id);
        if source == MediaSourceKind::StandaloneChat {
            attachment.task_id = None;
            attachment.chat_id = Some(zerohead_core::StandaloneChatId::from("chat".to_owned()));
            attachment.agent_id = None;
            attachment.local_path = Some("/data/chats/secret.png".to_owned());
        }
        MediaLibraryItem {
            attachment,
            source_kind: source,
            task_number: task_title.map(|_| 7),
            task_title: task_title.map(str::to_owned),
            agent_name: agent_id.map(|_| "Ada".to_owned()),
            chat_title: chat_title.map(str::to_owned),
        }
    }

    #[test]
    fn media_library_filters_cursor_and_counts_before_the_page() {
        let items = vec![
            library_item(
                "a",
                300,
                AttachmentKind::Image,
                "Owner chart",
                MediaSourceKind::Task,
                None,
                Some("Quarterly report"),
                None,
            ),
            library_item(
                "b",
                200,
                AttachmentKind::Link,
                "Docs",
                MediaSourceKind::Assistant,
                Some("ada"),
                Some("Planning"),
                None,
            ),
            library_item(
                "c",
                100,
                AttachmentKind::Video,
                "Demo",
                MediaSourceKind::StandaloneChat,
                None,
                None,
                Some("Linked notes"),
            ),
        ];
        let params = AttachmentsListCompanyParams {
            company_id: CompanyId::from("c".to_owned()),
            kind: None,
            media_only: Some(true),
            source: None,
            agent_id: None,
            owner_only: None,
            query: None,
            from_ts: None,
            to_ts: None,
            cursor: None,
            limit: Some(1),
        };
        let page = assemble_media_library(items.clone(), &params).unwrap();
        assert_eq!(page.total_count, 2, "links are left out of media_only");
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].attachment.id.as_str(), "a");
        assert_eq!(page.next_cursor.as_deref(), Some("300:a"));

        let mut next = params.clone();
        next.cursor = page.next_cursor.clone();
        next.limit = Some(10);
        let rest = assemble_media_library(items.clone(), &next).unwrap();
        assert_eq!(rest.total_count, 2);
        assert_eq!(rest.items.len(), 1);
        assert_eq!(rest.items[0].attachment.id.as_str(), "c");
        assert!(rest.next_cursor.is_none());

        let mut owner = params.clone();
        owner.media_only = None;
        owner.owner_only = Some(true);
        owner.limit = None;
        let owners = assemble_media_library(items.clone(), &owner).unwrap();
        assert_eq!(owners.items.len(), 1);
        assert_eq!(owners.items[0].attachment.title, "Owner chart");

        let mut by_chat = params.clone();
        by_chat.media_only = None;
        by_chat.query = Some("  linked  ".into());
        by_chat.limit = Some(48);
        let found = assemble_media_library(items.clone(), &by_chat).unwrap();
        assert_eq!(found.items.len(), 1);
        assert_eq!(found.items[0].chat_title.as_deref(), Some("Linked notes"));

        let mut bad = params;
        bad.cursor = Some("not-a-cursor".into());
        assert!(assemble_media_library(items, &bad).is_err());
    }

    #[test]
    fn remote_company_library_omits_local_paths() {
        let dir = tempfile::tempdir().unwrap();
        let store = zerohead_store::Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let task = db
            .create_task(zerohead_store::NewTask {
                title: "Report".into(),
                description: String::new(),
                status: zerohead_core::TaskStatus::Todo,
                priority: zerohead_core::TaskPriority::Medium,
                kind: TaskKind::Work,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: None,
                assignee_team_id: None,
                parent_task_id: None,
                created_by: zerohead_core::Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
            })
            .unwrap();
        db.insert_attachment(zerohead_store::NewCompanyAttachment {
            id: AttachmentId::new(),
            task_id: task.id,
            run_id: None,
            comment_id: None,
            agent_id: None,
            kind: AttachmentKind::Image,
            title: "Chart".into(),
            caption: None,
            mime_type: Some("image/png".into()),
            file_name: Some("chart.png".into()),
            bytes: Some(12),
            sha256: Some("abc".into()),
            url: None,
        })
        .unwrap();
        let params = AttachmentsListCompanyParams {
            company_id: company.id.clone(),
            kind: None,
            media_only: None,
            source: None,
            agent_id: None,
            owner_only: None,
            query: None,
            from_ts: None,
            to_ts: None,
            cursor: None,
            limit: None,
        };
        let local = list_company_media(&store, &params, false)
            .unwrap_or_else(|error| panic!("local library failed: {}", error.0));
        let path = local.items[0].attachment.local_path.clone().unwrap();
        assert!(path.ends_with("chart.png"), "{path}");
        let remote = list_company_media(&store, &params, true)
            .unwrap_or_else(|error| panic!("remote library failed: {}", error.0));
        assert!(remote.items[0].attachment.local_path.is_none());
    }

    fn open_upload(
        manager: &AttachmentUploadManager,
        uploads: &Path,
        kind: AttachmentKind,
        total_bytes: u64,
        title: Option<String>,
        file_name: Option<String>,
    ) -> Result<(String, u32), String> {
        manager.begin(
            PendingUpload {
                company_id: CompanyId::from("c"),
                task_id: zerohead_core::TaskId::from("t"),
                comment_id: None,
                kind,
                title,
                caption: None,
                file_name,
                total_bytes,
            },
            uploads,
        )
    }

    #[test]
    fn upload_manager_rejects_svg_bad_offsets_and_expired_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let uploads = dir.path().join("uploads");
        let manager = AttachmentUploadManager::new();
        let png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
        let (id, chunk_size) = open_upload(
            &manager,
            &uploads,
            AttachmentKind::Image,
            png.len() as u64,
            Some("Chart".into()),
            Some("chart.png".into()),
        )
        .unwrap();
        assert_eq!(chunk_size, MAX_ATTACHMENT_CHUNK_BYTES);
        match manager.write_chunk(&id, 3, png) {
            Err(ChunkWriteError::Invalid(message)) => {
                assert!(message.contains("offset"), "{message}");
            }
            other => panic!("expected an offset error, got {other:?}"),
        }
        assert_eq!(manager.write_chunk(&id, 0, png).unwrap(), png.len() as u64);
        let staging = uploads.join(format!("{id}.part"));
        assert!(staging.is_file());

        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>";
        let (svg_id, _) = open_upload(
            &manager,
            &uploads,
            AttachmentKind::Image,
            svg.len() as u64,
            None,
            None,
        )
        .unwrap();
        match manager.write_chunk(&svg_id, 0, svg) {
            Err(ChunkWriteError::Invalid(message)) => assert!(message.contains("SVG"), "{message}"),
            other => panic!("expected SVG rejection, got {other:?}"),
        }
        assert!(!uploads.join(format!("{svg_id}.part")).exists());
        assert!(matches!(
            manager.write_chunk(&svg_id, 0, svg),
            Err(ChunkWriteError::NotFound)
        ));

        {
            let mut inner = manager.lock();
            inner.sessions.get_mut(&id).unwrap().updated_at =
                Instant::now() - UPLOAD_TTL - Duration::from_secs(1);
        }
        let (fresh, _) =
            open_upload(&manager, &uploads, AttachmentKind::Image, 4, None, None).unwrap();
        assert!(
            !staging.exists(),
            "an expired upload's staging file is removed"
        );
        assert!(!manager.abort(&id));
        assert!(manager.abort(&fresh));

        let mut ids = Vec::new();
        for _ in 0..MAX_ACTIVE_UPLOADS {
            let (upload_id, _) =
                open_upload(&manager, &uploads, AttachmentKind::Image, 4, None, None).unwrap();
            ids.push(upload_id);
        }
        let full = open_upload(&manager, &uploads, AttachmentKind::Image, 4, None, None);
        assert_eq!(full.unwrap_err(), "full");
        assert!(manager.abort(&ids[0]));
        open_upload(&manager, &uploads, AttachmentKind::Video, 4, None, None).unwrap();
    }
}
