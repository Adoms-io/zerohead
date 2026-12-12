# 44. Chat Media Attachments (Images, Videos, and Rich Links)

Status: design (targets `API_LEVEL = 44`, company migration `0031_attachments.sql`, instance migration `0020_standalone_chat_attachments.sql`; Plans 41–43 reserve `API_LEVEL = 41..43`, company migration `0030`, and instance migration `0019`). Builds on `plan/05` (MCP & `/ws` protocol), `plan/07` (design system), `plan/24` (task page), `plan/31` (Personal Assistants), `plan/34` (worktrees & sandboxes), and `plan/42` (Standalone Chat).

---

## 1. Why

Today, when an agent generates a chart, takes a browser screenshot, records a short demo clip, or references a relevant web page, it can only paste a local filesystem path (`/tmp/chart.png`) or a bare URL into its reply:

- **Raw paths are dead ends.** On the local web app, browsers cannot open `file://` paths; over zerohead Connect (phone or another computer), a path on the home machine is completely unreachable; and if the agent wrote to `/tmp/` or a per-task git worktree (`plan/34`) that is later swept, the artifact vanishes.
- **`SafeMarkdown` intentionally blocks external `<img>` tags.** `web/src/components/memory/SafeMarkdown.tsx` renders Markdown `![alt](url)` as a plain text link so untrusted agent-authored Markdown cannot force the browser to fetch external URLs (preventing tracking pixels, IP leakage, and SSRF-via-browser). That security invariant **must never be relaxed**.
- **Videos and rich links have no first-class representation.** Agents have no structured way to present a playable clip or a clean link card with title and caption alongside their answer.

**Goal:** Give agents a safe, durable way to attach **images**, **videos**, and **rich links** directly to chat turns and task runs — and render them inline in `/assistants`, `/tasks/:taskId`, and `/chat` (`plan/42`) over **both** localhost and hosted zerohead Connect (`https://connect.zerohead.app`) without weakening `SafeMarkdown` or Connect's strict Content-Security-Policy.

---

## 2. Attachment Model & Storage

### 2.1 Attachment Kinds, Magic-Byte Allowlist, and Size Caps

Define `AttachmentId` (UUIDv7 newtype in `crates/core/src/ids.rs`) and `crates/core/src/attachments.rs`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AttachmentKind {
    Image,
    Video,
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct Attachment {
    pub id: AttachmentId,
    /// Present for company-scoped attachments (Assistants and Tasks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub comment_id: Option<CommentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_id: Option<AgentId>,
    /// Present for install-level Standalone Chat attachments (`plan/42`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chat_id: Option<StandaloneChatId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_id: Option<StandaloneChatMessageId>,
    pub kind: AttachmentKind,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub caption: Option<String>,
    /// Canonical MIME type derived from magic-byte sniffing (`None` for `Link`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mime_type: Option<String>,
    /// Exact byte size on disk (`None` for `Link`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub bytes: Option<u64>,
    /// Validated `http://` or `https://` URL (`Some` only for `Link`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    pub created_at: i64,
}
```

#### Strict format & validation table

File extensions and caller-supplied MIME types are **never trusted**. Every `image` and `video` file is sniffed by magic bytes on the opened file descriptor before copying:

| Kind | Allowed Formats | Magic Bytes | Canonical MIME | Stored Ext | Max File Size |
|---|---|---|---|---|---|
| `image` | PNG | `\x89PNG\r\n\x1a\n` (bytes 0..8) | `image/png` | `png` | **10 MiB** |
| `image` | JPEG | `\xFF\xD8\xFF` (bytes 0..3) | `image/jpeg` | `jpg` | **10 MiB** |
| `image` | WebP | `RIFF` (0..4) + `WEBP` (8..12) | `image/webp` | `webp` | **10 MiB** |
| `image` | GIF | `GIF87a` or `GIF89a` (0..6) | `image/gif` | `gif` | **10 MiB** |
| `video` | MP4 | `ftyp` (4..8) + major brand in `{isom, iso2, avc1, mp41, mp42, M4V , dash, msnv}` (8..12) | `video/mp4` | `mp4` | **50 MiB** |
| `video` | MOV (QuickTime) | `ftyp` (4..8) + major brand `qt  ` (8..12) | `video/quicktime` | `mov` | **50 MiB** |
| `video` | WebM | `\x1A\x45\xDF\xA3` (0..4) + `webm` DocType within first 64 bytes | `video/webm` | `webm` | **50 MiB** |
| `link` | `http://` or `https://` URL | Parsed via `url::Url`; max 2,048 chars; rejects credentials (`user:pass@`), control chars, non-`http(s)` schemes (`javascript:`, `data:`, `file:`, `vbscript:`) | `None` | — | — |

**Explicitly rejected:**
- **SVG (`image/svg+xml`) is strictly disallowed** — SVG can embed `<script>`, `<foreignObject>`, and event handlers (`onload`), creating an XSS vector if ever opened directly. Agents that generate SVG diagrams must rasterize to PNG/WebP before attaching.
- Empty (`0`-byte) files, HTML, PDF, executables, SQLite databases, archives, and any file whose magic bytes do not match the declared `kind`.
- **No server-side URL fetching for `link` attachments:** zerohead never performs an HTTP request to scrape OpenGraph titles or favicons, eliminating SSRF and internal network probing.

### 2.2 Company-Scoped Storage (`company/0031_attachments.sql`)

Covers both **Personal Assistants (`/assistants`, `TaskKind::Chat`)** and **Tasks (`/tasks/:taskId`)**, since both are backed by `tasks`, `runs`, and `comments` in `company.sqlite`.

```sql
CREATE TABLE attachments (
    id          TEXT PRIMARY KEY,
    task_id     TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    run_id      TEXT REFERENCES runs(id) ON DELETE SET NULL,
    comment_id  TEXT REFERENCES comments(id) ON DELETE SET NULL,
    agent_id    TEXT REFERENCES agents(id) ON DELETE SET NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('image', 'video', 'link')),
    title       TEXT NOT NULL,
    caption     TEXT,
    mime_type   TEXT,
    file_name   TEXT,
    bytes       INTEGER,
    sha256      TEXT,
    url         TEXT,
    created_at  INTEGER NOT NULL,
    CHECK (
        (kind = 'link' AND url IS NOT NULL AND file_name IS NULL AND mime_type IS NULL AND bytes IS NULL)
        OR
        (kind IN ('image', 'video') AND url IS NULL AND file_name IS NOT NULL AND mime_type IS NOT NULL AND bytes > 0)
    )
);

CREATE INDEX idx_attachments_task
    ON attachments (task_id, created_at ASC, id ASC);

CREATE INDEX idx_attachments_run
    ON attachments (run_id, created_at ASC, id ASC)
    WHERE run_id IS NOT NULL;

CREATE INDEX idx_attachments_comment
    ON attachments (comment_id, created_at ASC, id ASC)
    WHERE comment_id IS NOT NULL;
```

- **Disk location:** `<company dir>/attachments/<attachment-id>.<ext>` (Unix mode `0600`).
- **Durability:** Files are copied atomically (stream-write to `<company dir>/attachments/.tmp-<id>`, `sync_all`, rename to `<id>.<ext>`) before inserting the SQLite row; if the DB insert fails, the file is unlinked. Attachments survive `/tmp/` cleanup and per-task git worktree deletion (`plan/34`).
- **Company templates & export (`plan/36`):** Company bundles exclude `attachments/` (just as they exclude `runs/` and `worktrees/`), keeping bundles small and free of binary runtime artifacts.
- **Cleanup:** Deleting a single attachment via `attachments.delete` removes both the DB row and `<company dir>/attachments/<file_name>`. Deleting a company removes `<company dir>` recursively.

### 2.3 Standalone Chat Storage (`instance/0020_standalone_chat_attachments.sql`)

Integrates seamlessly with `plan/42` (Standalone Chat, stored in `instance.sqlite`):

```sql
CREATE TABLE standalone_chat_attachments (
    id          TEXT PRIMARY KEY,
    chat_id     TEXT NOT NULL REFERENCES standalone_chats(id) ON DELETE CASCADE,
    message_id  TEXT NOT NULL REFERENCES standalone_chat_messages(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('image', 'video', 'link')),
    title       TEXT NOT NULL,
    caption     TEXT,
    mime_type   TEXT,
    file_name   TEXT,
    bytes       INTEGER,
    sha256      TEXT,
    url         TEXT,
    created_at  INTEGER NOT NULL,
    CHECK (
        (kind = 'link' AND url IS NOT NULL AND file_name IS NULL AND mime_type IS NULL AND bytes IS NULL)
        OR
        (kind IN ('image', 'video') AND url IS NULL AND file_name IS NOT NULL AND mime_type IS NOT NULL AND bytes > 0)
    )
);

CREATE INDEX idx_standalone_chat_attachments_chat
    ON standalone_chat_attachments (chat_id, created_at ASC, id ASC);

CREATE INDEX idx_standalone_chat_attachments_message
    ON standalone_chat_attachments (message_id, created_at ASC, id ASC);
```

- **Disk location:** `<data dir>/chats/<chat-id>/attachments/<attachment-id>.<ext>` (Unix mode `0600`).
- **Cleanup:** `standalone_chat.delete` already removes `<data dir>/chats/<chat-id>/` recursively and cascades the DB rows. Detaching a standalone chat from a company (`plan/42` §3) preserves all chat attachments because they belong to the chat, not the company.

---

## 3. Agent Capability

### 3.1 MCP Tool `attach_media` (Company Agents: Assistants & Tasks)

Add `attach_media` to `TOOLS` in `crates/server/src/mcp.rs` and document it in `crates/engine/src/prompt.rs` (both `how_to_chat` and `how_to_work`).

#### Arguments

```json
{
  "kind": { "type": "string", "enum": ["image", "video", "link"] },
  "path": { "type": "string", "description": "Local file path for image or video." },
  "url": { "type": "string", "description": "http:// or https:// URL for link." },
  "title": { "type": "string", "description": "Short display title (max 200 chars)." },
  "caption": { "type": "string", "description": "Optional caption (max 1000 chars)." },
  "task_id": { "type": "string", "description": "Optional; defaults to the current run's task." },
  "comment_id": { "type": "string", "description": "Optional comment on task_id to bind the attachment to." }
}
```

Required: `["kind"]`. Validation requires `path` (and forbids `url`) for `image`/`video`, and requires `url` (and forbids `path`) for `link`.

#### Authorization, Caps, and Path Hardening (`crates/server/src/attachments.rs`)

1. **Task scope & authorization:**
   - Resolve `task_id = args.task_id.or_else(|| self.context.task_id.clone())`. If `None`, return an error (`"task_id is required when no task woke this run"`).
   - Run `self.task_in_scope(&task_id)?` (exact same reach check as `task_comment`).
   - If `comment_id` is supplied, verify that comment exists on `task_id` in `company.sqlite`.
2. **Per-run rate & size caps:**
   - Maximum **10 attachments per `run_id`** (`MAX_ATTACHMENTS_PER_RUN = 10`).
   - Maximum **100 MiB total media bytes per `run_id`** (`MAX_MEDIA_BYTES_PER_RUN = 100 * 1024 * 1024`).
   - Checked against `attachments` in `company.sqlite` before reading any bytes from disk.
3. **Filesystem & symlink security (defense-in-depth):**
   - Reject paths containing NUL bytes or empty strings.
   - If `path` is relative, resolve it against the run's working directory (recorded on `RunContext`, e.g., agent home, project path, or per-task worktree).
   - **Reject symlinks on the target file** (`std::fs::symlink_metadata` must report `is_file()` and `!is_symlink()`). On Unix, open with `O_NOFOLLOW | O_NONBLOCK` (preventing FIFO/device hangs and symlink swap races).
   - Canonicalize the parent directory and check against an **explicit sensitive-path deny-list**:
     - Reject `<zerohead data dir>` **except** the current agent's own workspace (`<company dir>/agents/<agent-id>/`), the current task's worktree (`<company dir>/worktrees/<task-id>/`), and any configured project path of the current company. This unconditionally blocks `instance.sqlite*`, `company.sqlite*`, `*.key`, `connect-remotes.json`, other companies' directories, and other agents' private directories.
     - Reject `~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.config/gcloud`, `/etc`, `/proc`, `/sys`, `/dev`.
   - **TOCTOU-safe single-handle validation:** Using the already-opened `File`, check `fstat` (`is_file()` and `len > 0 && len <= max_for_kind`), read the first 64 bytes to verify magic bytes match `kind`, then stream-copy at most `max_for_kind + 1` bytes (aborting if the file grew past the cap mid-read) into `<company dir>/attachments/.tmp-<id>` while computing SHA-256, `sync_all`, and atomically rename to `<attachment-id>.<ext>`.
   - Because magic-byte validation requires an exact PNG/JPEG/WebP/GIF/MP4/WebM/MOV signature, non-media files (`.sqlite`, `.key`, `.env`, `.svg`, `.html`) can never be attached regardless of path.
4. **Sanitized text fields:**
   - `title`: trimmed, single-line, no control characters, max 200 chars; defaults to the source file's basename (for media) or `host + path` (for link).
   - `caption`: trimmed, no disallowed control characters (newlines/tabs allowed), max 1,000 chars.
5. **Sandboxed runs (`plan/34` Docker/SSH):**
   - In v1, `attach_media` reads host-accessible paths (local runs, agent directories, worktrees, `/tmp`). For Docker/SSH sandboxed runs where container paths are isolated until `sync_back`, agents can attach `link`s immediately; container-side binary upload over MCP is explicitly deferred to v2 so MCP payload sizes remain bounded.
6. **Structured tool result & real-time event:**
   - Returns JSON text to the agent:
     ```json
     {
       "attachment_id": "019...",
       "kind": "image",
       "title": "Q4 Revenue",
       "mime_type": "image/png",
       "bytes": 145210
     }
     ```
   - Broadcasts `Event::AttachmentCreated { attachment }` on the company event bus so open `/assistants` and `/tasks/:taskId` tabs render the attachment immediately while the run is still active.

#### Prompt guidance (`crates/engine/src/prompt.rs`)

Add one concise bullet to both `how_to_chat` and `how_to_work`:

> - When you create an image (PNG, JPEG, WebP, GIF) or video (MP4, WebM, MOV) or want to share a notable web link, call `attach_media` so the owner sees it inline in the chat or task instead of only a file path. Convert SVG diagrams to PNG before attaching.

### 3.2 Standalone Chat Attachment Handling (`plan/42` Compatibility)

In `plan/42`, Standalone Chat enforces **`RunSpec.mcp = None`** (zero `ZEROHEAD_MCP_URL`, zero bearer token, zero MCP server exposure) whether independent or connected to a company. Preserving that invariant is essential.

#### Design comparison

| Option | Security & Complexity | Verdict |
|---|---|---|
| **A. Minimal media-only MCP server for Standalone Chat** | Breaks `RunSpec.mcp = None`, requires minting/revoking a new non-agent MCP bearer token scope, and expands HTTP attack surface. | Rejected |
| **B. Post-turn `zerohead-attach` block with strict workspace confinement** | Preserves `RunSpec.mcp = None`, zero token minting, works across all 6 harnesses, and restricts file reads strictly to `<data dir>/chats/<chat-id>/`. | **Recommended** |

#### How Option B works in `StandaloneChatRuntime`

1. Standalone Chat's system prompt tells the model: when it saves an image or video inside its current working directory (`<data dir>/chats/<chat-id>/`) or wants to attach a rich link card, it may include a fenced `zerohead-attach` block at the end of its reply (one JSON object per line, or a JSON array):
   ````markdown
   ```zerohead-attach
   {"kind": "image", "path": "revenue-chart.png", "title": "Revenue Chart", "caption": "2026 monthly"}
   {"kind": "link", "url": "https://docs.example.com/api", "title": "API Reference"}
   ```
   ````
2. When `StandaloneChatRuntime` finalizes an assistant message (`status = 'complete'`):
   - Extracts and strips all `zerohead-attach` fenced blocks from the stored prose `content`.
   - Validates up to **10 entries per turn** (`<= 100 MiB` total) through the **exact same media validator** as `attach_media` (magic bytes, size caps, URL validation).
   - **Strict workspace confinement:** For `image`/`video`, `path` must resolve strictly inside `<data dir>/chats/<chat-id>/` after canonicalizing the parent directory, with **zero `..` traversal and zero symlinks** (`O_NOFOLLOW`). Standalone Chat can never read any file outside its own scratch directory.
   - Copies valid files into `<data dir>/chats/<chat-id>/attachments/<attachment-id>.<ext>`, inserts rows into `standalone_chat_attachments` bound to `message_id`, and includes the resulting `attachments` in `InstallEvent::StandaloneChatUpdated` (or emits `InstallEvent::StandaloneChatAttachmentCreated`).
   - Invalid entries are logged as warnings and skipped without failing the reply.

---

## 4. Media Delivery: Local HTTP, Encrypted Connect `/ws`, and CSP

Media must work reliably in all three modes:
1. **Local browser** (`http://127.0.0.1:<port>`): fast, zero base64 overhead, full HTTP `Range` video scrubbing.
2. **Hosted zerohead Connect** (`https://connect.zerohead.app`): E2EE over the Connect relay, respecting Connect's strict CSP and 1 MiB E2EE frame cap (`MAX_DEVICE_PLAINTEXT_BYTES = 1,048,552` bytes in `crates/link/src/device.rs`).
3. **Remembered remote computer** (local server proxying `/ws` to another computer via Connect): uses the same `/ws` RPC path as hosted Connect.

### 4.1 Local HTTP Endpoint (with Auth Cookie + HTTP `Range`)

Browsers cannot attach an `Authorization: Bearer <token>` header to `<img src>` or `<video src>` requests, and putting the long-lived device token in a query string (`?token=...`) would leak it into browser history and logs.

**Solution: Scoped `HttpOnly` media session cookie + authenticated HTTP routes:**

1. **`POST /api/attachments/session`** (local HTTP only):
   - Accepts `Authorization: Bearer <device_token>` (sent by the web app via `fetch()` once on local connect and refreshed before expiry).
   - Verifies the device token against `Store` (same check as `auth.login`).
   - Responds `204 No Content` with:
     ```http
     Set-Cookie: zh_media=<hmac_cookie>; HttpOnly; SameSite=Strict; Path=/api/attachments/; Max-Age=900
     ```
   - Cookie payload: `base64url(device_id || "." || exp_unix_s || "." || hmac_sha256(boot_ephemeral_key, device_id || exp))`.
   - `boot_ephemeral_key` is a 32-byte random key generated once per server start in `AppState` (never written to disk). On every media GET, the server verifies the HMAC, checks `exp > now`, and checks `device_exists(&device_id)` so revoking a device invalidates media access immediately.
2. **Media GET routes** (registered in `crates/server/src/lib.rs`, protected by existing `check_host_origin` middleware):
   - `GET /api/attachments/company/{company_id}/{attachment_id}`
   - `GET /api/attachments/chat/{chat_id}/{attachment_id}`
   - Validates the `zh_media` cookie (returns `401 Unauthorized` if missing/invalid/expired/revoked).
   - Looks up the attachment row in `company.sqlite` or `instance.sqlite` (rejects `kind == Link` with `404`).
   - Opens `<dir>/attachments/<file_name>` using the DB's validated `file_name` (never user path input).
   - **Full single-range HTTP `Range: bytes=start-end` support** (`206 Partial Content`, `Accept-Ranges: bytes`, `Content-Range: bytes start-end/total`, `416 Range Not Satisfiable` on invalid ranges) so `<video>` seeks and scrubs smoothly without downloading the entire file first.
   - **Strict security headers on every response:**
     ```http
     Content-Type: <canonical_mime_type>
     Content-Security-Policy: default-src 'none'; sandbox
     X-Content-Type-Options: nosniff
     Cross-Origin-Resource-Policy: same-origin
     Referrer-Policy: no-referrer
     Cache-Control: private, max-age=3600
     Content-Disposition: inline; filename="<sanitized_title>.<ext>"
     ```
     (When `?download=1` is present, switches `Content-Disposition` to `attachment; filename="<sanitized_title>.<ext>"`.)

### 4.2 Encrypted `/ws` RPCs (Connect + Remote + Local Fallback)

Bump `API_LEVEL` in `crates/core/src/connect.rs` to **`44`** (`MIN_APP_LEVEL` remains `1`).

| Method | Kind (`methodKinds.ts`) | Remote allowed? | Params | Result |
|---|---|---|---|---|
| `attachments.list` | Read | Yes | `{ company_id: CompanyId, task_id: TaskId, run_id?: RunId }` | `{ attachments: Attachment[] }` |
| `attachments.read` | Read | Yes | `{ company_id?: CompanyId, chat_id?: StandaloneChatId, attachment_id: AttachmentId, offset?: u64, limit?: u32 }` | `{ data_base64: String, mime_type: String, offset: u64, bytes_read: u64, total_bytes: u64, done: bool }` |
| `attachments.delete` | Mutating | Yes | `{ company_id?: CompanyId, chat_id?: StandaloneChatId, attachment_id: AttachmentId }` | `{ deleted: bool }` |
| `standalone_chat.attachments` | Read | Yes | `{ chat_id: StandaloneChatId, message_id?: StandaloneChatMessageId }` | `{ attachments: Attachment[] }` |

#### Chunking & Relay Budget Details

- **Chunk size cap:** `attachments.read` clamps `limit` to **`524_288` bytes (512 KiB)** raw. Base64 expansion (`4/3`) produces ~699 KiB plus ~200 bytes of JSON envelope — comfortably under Connect's `MAX_DEVICE_PLAINTEXT_BYTES = 1,048,552` bytes (1 MiB) and local `/ws`'s 2 MiB frame limit.
- **Concurrency & cancellation:** In `crates/server/src/ws.rs`, `attachments.read` runs on `spawn_blocking` (bounded to avoid blocking the WS event loop, similar to `connectors.test` / `runs.log`).
- **Client assembly & memory safety (`web/src/lib/useAttachmentMedia.ts`):**
  - On **local** connections (`!hosted && !isRemote`), `useAttachmentMedia` ensures the `zh_media` cookie is active (calling `POST /api/attachments/session` on connect and transparently refreshing once on `401`) and returns the direct `/api/attachments/...` URL for `<img>` and `<video>`.
  - On **hosted Connect** and **remembered remote** connections, `useAttachmentMedia` fetches chunks via `attachments.read`, decodes each base64 chunk to `Uint8Array`, constructs `new Blob(chunks, { type: mime_type })`, and calls `URL.createObjectURL(blob)`.
  - **Leak prevention:** A bounded in-memory LRU cache (e.g., max 40 object URLs or 64 MiB total) owns all created `blob:` URLs and calls `URL.revokeObjectURL(url)` on eviction, computer switch (`selectComputer`), sign-out, and component unmount.
  - **Mobile/relay bandwidth protection for videos:** Images (≤ 10 MiB) load automatically when scrolled into view (`IntersectionObserver`). Videos over Connect/remote render a click-to-load poster card (**"Load video · 8.4 MB"**) with a chunk progress bar and Cancel button (capped at **25 MiB** over Connect relay to prevent browser memory pressure; files > 25 MiB show a clear note that full playback is available locally).

### 4.3 Hosted Connect CSP Update (`connect/src/hosted-app.ts`)

Currently, `connect/src/hosted-app.ts` sends:
```ts
"img-src 'self'",
```
and omits `media-src` (which falls back to `default-src 'none'`).

Update `contentSecurityPolicy()` in `connect/src/hosted-app.ts`:
```ts
"img-src 'self' blob:",
"media-src 'self' blob:",
```

**Why `blob:` only (and NOT `data:` or `https:`):**
- `blob:` URLs can only be minted by our own first-party script from bytes verified and delivered over the authenticated E2EE Connect session.
- Untrusted external URLs and inline `data:` URIs remain completely blocked by CSP.
- `SafeMarkdown.tsx` continues to block all `<img>` tags in Markdown — zero regression to tracking-pixel or XSS protection.
- Update `connect/test/hosted-app.test.ts` to assert both directives and verify zero CSP violations in `connect/scripts/interop-browser.ts`.

### 4.4 Real-Time Events

- **Company event (`Event` in `crates/core/src/event.rs`):**
  - `#[serde(rename = "attachment.created")] AttachmentCreated { attachment: Attachment }`
  - `#[serde(rename = "attachment.deleted")] AttachmentDeleted { attachment_id: AttachmentId, task_id: TaskId }`
- **Install event (`InstallEvent` in `crates/core/src/connect.rs`, for Standalone Chat):**
  - `#[serde(rename = "standalone_chat.attachment_created")] StandaloneChatAttachmentCreated { chat_id: StandaloneChatId, attachment: Attachment }`
  - `#[serde(rename = "standalone_chat.attachment_deleted")] StandaloneChatAttachmentDeleted { chat_id: StandaloneChatId, attachment_id: AttachmentId }`

---

## 5. Web UI Visualization (`web/`)

Feature-gated behind `ATTACHMENTS_API_LEVEL = 44` and `hasAttachments(connection.server)` in `web/src/api/serverInfo.ts`.

### 5.1 Shared Components (`web/src/components/attachments/`)

1. **`AttachmentGallery.tsx`:**
   - Accepts `attachments: Attachment[]` and scope (`{ companyId } | { chatId }`).
   - Groups cleanly into three compact sub-rows (omitting empty groups):
     - **Images:** Responsive grid (`grid-cols-1 sm:grid-cols-2 lg:grid-cols-3`, single image capped cleanly at `max-w-lg`) with rounded `--border` frame, `--surface-subtle` background, lazy loading (`IntersectionObserver`), optional title & caption below. Clicking opens `AttachmentLightbox`.
     - **Videos:** Stacked inline `<video controls preload="metadata" playsInline>` cards with title, file size badge, optional caption, and a **Download** button. Over Connect/remote, renders a clean click-to-load card with progress bar and cancel button.
     - **Links:** Clean horizontal card(s) with external-link icon, bold `title`, muted hostname badge (`new URL(url).hostname`), optional `caption`, and `target="_blank" rel="noopener noreferrer"` (double-checked on the client with `safeExternalUrl` so non-`http(s)` URLs never become clickable).
   - Handles loading skeletons and error fallback states ("Could not load image · Retry") gracefully without breaking the turn layout.
2. **`AttachmentLightbox.tsx`:**
   - Full-resolution modal (`role="dialog" aria-modal="true"`, focus-trapped, dark translucent backdrop).
   - Keyboard navigation: `Esc` closes, `ArrowLeft` / `ArrowRight` steps through sibling images in the same turn.
   - Header displays `title`, file size, and **Download** + **Close** buttons; footer displays `caption` if present.

### 5.2 Page Integrations

1. **`web/src/pages/AssistantsPage.tsx`:**
   - Fetch `useTaskAttachments(activeCompanyId, selectedThreadId)` when `hasAttachments(connection.server)`.
   - Inside `AssistantRunTurn`, filter attachments where `a.run_id === run.id` and render `<AttachmentGallery />` directly below `<SafeMarkdown content={replyText} />` (and above the `"What <agent> did"` fold).
   - Also render any attachments linked to `comment.id` on owner/comment turns, and any task-level attachments with `run_id == null && comment_id == null` at the appropriate chronological point.
2. **`web/src/pages/TaskDetailPage.tsx` & `web/src/components/TaskComments.tsx`:**
   - Fetch `useTaskAttachments(activeCompanyId, taskId)` when `hasAttachments(connection.server)`.
   - In the main answer column, render `<AttachmentGallery />` for attachments belonging to the currently selected round's runs directly below the round's answer `<SafeMarkdown>`.
   - In `TaskComments.tsx`, render `<AttachmentGallery />` inline below any comment that has `comment_id`-linked attachments.
   - Link attachments also surface cleanly alongside the task's `links` rail without duplicating identical URLs.
3. **`web/src/pages/StandaloneChatPage.tsx` (`plan/42`):**
   - Fetch `useStandaloneChatAttachments(selectedChatId)` when `hasAttachments(connection.server)`.
   - Inside each assistant message turn, render `<AttachmentGallery />` for attachments where `a.message_id === message.id` directly below `<SafeMarkdown content={message.content} />`.

---

## 6. TUI & Documentation

### 6.1 Terminal UI (`crates/tui/src/`)

- When `api_level >= 44`, fetch `attachments.list` (for Tasks and Assistants) and `standalone_chat.attachments` (for Standalone Chat), and update live on `attachment.created` / `attachment.deleted` / `standalone_chat.attachment_*` events.
- Render compact, scannable attachment summary lines beneath each turn/answer:
  - `[Image] Q4 Revenue (142 KB) — Generated from CSV`
  - `[Video] Demo walkthrough (4.2 MB)`
  - `[Link] API Reference — docs.example.com`
- Provide an **Attachments** overlay (`a` key when a task/chat has attachments) listing each attachment with its kind, size, caption, and:
  - For `link`: URL + `o` to open in the default browser (local) or `y` to copy URL.
  - For `image`/`video`: local path on disk (`<company dir>/attachments/<id>.<ext>` or `<data dir>/chats/<chat-id>/attachments/<id>.<ext>`) + `o` to open with the OS viewer (`xdg-open` / `open` / `cmd /c start`) when connected locally (disabled with a clear note when viewing a remote computer).

### 6.2 Docs & `AGENTS.md`

- Add `site/content/docs/2.using-zerohead/23.media-attachments.md` covering:
  - Supported formats (PNG, JPEG, WebP, GIF; MP4, WebM, MOV; `http`/`https` links) and size caps (10 MiB image, 50 MiB video, 10 per run).
  - Why SVG and external Markdown `<img>` URLs remain blocked (XSS & tracking-pixel protection).
  - How playback works locally (direct HTTP with `Range` scrubbing) vs over zerohead Connect (E2EE chunked transfer, click-to-load videos).
- Cross-link from `site/content/docs/2.using-zerohead/16.assistants.md`, `2.tasks-and-runs.md`, and `22.chat.md` (`plan/42`).
- Update `AGENTS.md` Status section when implemented.

---

## 7. Phased Milestones & Verification Plan

1. **Milestone 1 — Core Types, Validation & Store (`crates/core`, `crates/store`):**
   - Add `AttachmentId` (`ids.rs`), `crates/core/src/attachments.rs`, `Event::{AttachmentCreated, AttachmentDeleted}`, `InstallEvent::{StandaloneChatAttachmentCreated, StandaloneChatAttachmentDeleted}`, and bump `API_LEVEL = 44`.
   - Add `crates/store/migrations/company/0031_attachments.sql` and `crates/store/migrations/instance/0020_standalone_chat_attachments.sql` plus store CRUD + per-run count/bytes helpers.
   - **Verify:** unit tests for migrations, `CHECK` constraints, cascade deletes, and `ts-rs` type export.
2. **Milestone 2 — Media Validator, MCP `attach_media` & Standalone Chat Parser (`crates/server`, `crates/engine`):**
   - Implement `crates/server/src/attachments.rs` (magic-byte sniffer for PNG/JPEG/WebP/GIF/MP4/WebM/MOV, SVG rejection, `O_NOFOLLOW` + symlink rejection, sensitive-directory deny-list, atomic copy + SHA-256, URL validator).
   - Wire `attach_media` in `crates/server/src/mcp.rs` and prompt instructions in `crates/engine/src/prompt.rs`.
   - Wire post-turn `zerohead-attach` extraction + `<data dir>/chats/<chat-id>/` workspace confinement in `crates/server/src/standalone_chat.rs` (`plan/42`).
   - **Verify:** unit & integration tests proving:
     - Valid PNG/JPEG/WebP/GIF/MP4/WebM/MOV and `https://` links succeed and copy to durable storage.
     - SVG, HTML, `.sqlite`, `.key`, 0-byte, oversized (>10 MiB image / >50 MiB video), symlink-escape, `~/.ssh`, `javascript:` URL, and >10-per-run calls are rejected.
     - Cross-company / out-of-scope `task_id` is rejected; `AttachmentCreated` event is broadcast.
     - Standalone Chat rejects `../` and symlinks escaping `<data dir>/chats/<chat-id>/` while preserving `RunSpec.mcp = None`.
3. **Milestone 3 — Local HTTP Range Delivery, `/ws` RPCs & Connect CSP (`crates/server`, `connect/`):**
   - Add `POST /api/attachments/session` (`zh_media` `HttpOnly` cookie), `GET /api/attachments/company/{company_id}/{attachment_id}`, and `GET /api/attachments/chat/{chat_id}/{attachment_id}` with HTTP `Range` (`206 Partial Content`) and strict security headers (`CSP: default-src 'none'; sandbox`, `nosniff`, `CORP: same-origin`).
   - Add `attachments.list`, `attachments.read` (512 KiB max chunk), `attachments.delete`, and `standalone_chat.attachments` in `crates/server/src/rpc.rs` (all allowed on remote Connect sessions).
   - Update `connect/src/hosted-app.ts` CSP (`img-src 'self' blob:`, `media-src 'self' blob:`) and `connect/test/hosted-app.test.ts`.
   - **Verify:** server tests for cookie auth, revoked-device rejection, `206 Partial Content` byte ranges, `416` invalid range, security headers, chunked `attachments.read` round-trip under Connect's 1 MiB frame limit, and `connect/` Vitest suite.
4. **Milestone 4 — Web UI (`web/`):**
   - Regenerate TypeScript bindings (`ts-rs`), update `methodKinds.ts`, `serverInfo.ts` (`ATTACHMENTS_API_LEVEL = 44`), `events.ts`, `hooks.ts`.
   - Implement `useAttachmentMedia.ts` (local cookie + remote chunked `Blob` + LRU `revokeObjectURL`), `AttachmentGallery.tsx`, and `AttachmentLightbox.tsx`.
   - Integrate into `AssistantsPage.tsx`, `TaskDetailPage.tsx`, `TaskComments.tsx`, and `StandaloneChatPage.tsx` (`plan/42`).
   - **Verify:** Vitest tests (`SafeMarkdown` still blocks external `<img>`, `AttachmentGallery` renders image/video/link, lightbox keyboard controls, blob URL cleanup on unmount, `api_level < 44` graceful fallback), `npm run build`, and Playwright E2E at desktop (`1280×800`) and phone (`360×780`) in dark and light themes (plus Connect hosted CSP check).
5. **Milestone 5 — TUI & Docs (`crates/tui`, `site/`, `AGENTS.md`):**
   - Render attachment summaries and `a` overlay in TUI for Tasks, Assistants, and Standalone Chat.
   - Write `site/content/docs/2.using-zerohead/23.media-attachments.md`, cross-link existing docs, and update `AGENTS.md`.
   - **Verify:** `cargo test --workspace`, `cargo clippy --workspace --all-targets`, and `site/` build check.

---

## 8. Decisions & Out-of-Scope Boundaries

1. **No user-upload composer in v1:** This plan focuses on **agent-to-owner** attachments (the owner's request). Adding owner-to-agent drag-and-drop image uploads in the composer can cleanly reuse the same `attachments` / `standalone_chat_attachments` tables and `attachments.read` / HTTP delivery pipeline in a follow-up plan.
2. **No SVG inline rendering:** SVG is rejected at ingest to keep XSS surface at zero; agents convert diagrams to PNG/WebP before calling `attach_media`.
3. **No server-side link previews (OpenGraph scraping):** Link cards display the agent-supplied `title`, `caption`, and parsed hostname only, avoiding SSRF and unsolicited outbound network requests.
4. **No binary upload over MCP for Docker/SSH sandboxes in v1:** Sandboxed runs can attach `link`s or files inside host-synced worktrees; inline base64 MCP upload for isolated containers is deferred to a future milestone if needed.
