# 35. Chat-app bridge (Telegram, Slack, WhatsApp)

Status: built 2026-12-11 (API level 40, instance migration `0018_chat_bridge.sql`, Connect migration `0007_whatsapp_hooks.sql`, 165 RPCs). Telegram, Slack, WhatsApp, and optional voice-note transcription are verified against loopback stand-ins (`crates/server/tests/chat_bridge.rs` and unit tests); none have been run against live Telegram, Slack, or Meta Cloud API servers. Builds on `plan/29` (the owner's Inbox and routine notifications), `plan/27` (live notifications and `crates/server/src/live.rs`), and `plan/11` / `connect/PROTOCOL.md` §12 (HPKE-sealed hook deliveries for WhatsApp only).

## 1. Why

Today an owner who is away from their desk has two ways to reach zerohead:

- **Web Push alerts** (`plan/27`, `plan/29` §6) tell them that an approval, question, decision, or routine result is waiting, and open the hosted web app (`connect.zerohead.app`) when tapped.
- **The hosted web app** gives full control over the relay, but answering a one-line question, tapping **Approve**, or dropping a quick task still means opening a browser tab, waiting for the E2EE channel to reconnect, navigating to the item, and typing there.

When the owner is on their phone, they already live in a chat app. They want to:

- See **Needs you** items and routine results directly in a 1:1 chat with their own bot.
- Tap an inline button to approve/reject, pick a decision option, or assign a team task.
- Swipe-reply to a message to answer an agent's question or comment on a task.
- Send a plain message (or voice note) to drop a new task or check `/status` — without opening the web app.

At the same time, zerohead's core model stays intact: **zerohead runs locally on the owner's computer, opens no inbound ports, holds secrets only under `<data dir>/connector.key`, and never starts or retries runs without an explicit owner action.**

## 2. Architecture: local-first, transport by transport

Each chat platform has a different connection model. zerohead supports them in order of least infrastructure first:

| Milestone | Platform | Inbound path | Public port or Connect needed? | Owner credentials sealed locally |
|---|---|---|---|---|
| 1 | **Telegram** | Local HTTPS long-polling (`getUpdates`) straight from `zerohead serve` | **No** (outbound HTTPS only) | BotFather bot token |
| 2 | **Slack** | Slack Socket Mode (outbound-only WebSocket) straight from `zerohead serve` | **No** (outbound WSS + HTTPS only) | Slack app-level token (`xapp-…`) + bot token (`xoxb-…`) |
| 3 | **WhatsApp** | WhatsApp Cloud API webhook via Connect's HPKE-sealed hook path (`connect/PROTOCOL.md` §12) | **Connect link required** (no port on the home computer) | Meta Cloud API access token, Phone Number ID, App Secret (HMAC verify), Verify Token |

### 2.1 Telegram (Milestone 1 — zero infra)

- The owner creates their own bot with `@BotFather` (takes ~30 seconds) and pastes the bot token in **Settings → Chat bridge** (or `zerohead chat telegram set-token`).
- `zerohead serve` verifies the token with `GET /getMe`, deletes any stale webhook (`POST /deleteWebhook` with `drop_pending_updates: false`), seals the token in `instance.sqlite` under `<data dir>/connector.key` (`crates/connectors/src/vault.rs`, AAD context `["instance", "chat_bridge", "telegram", "bot_token"]`), and starts one background polling task (`getUpdates` with `timeout=30`, `allowed_updates=["message","callback_query"]`).
- **Offset persistence:** the last processed `update_id + 1` is stored in `instance.sqlite` after handling, so restarts never replay old commands or drop updates sent while the computer was briefly offline (Telegram retains updates for 24 hours).
- **Single-owner binding (pairing handshake):** pasting a token alone does **not** activate the bridge. zerohead generates a short-lived one-time pairing code (same 10-character alphabet and 10-minute lifetime as `connect/PROTOCOL.md` §10.4, stored only as a SHA-256 hash in `instance.sqlite`). The owner opens a private DM with their bot and sends `/pair <CODE>`.
  - zerohead verifies the code in constant time, confirms `chat.type == "private"`, records `(chat_id, user_id, username)` as the **only** allowed peer, expires the code, and replies `"Paired with zerohead on <computer name>."`.
  - Before pairing, every non-matching message is silently dropped. After pairing, every update whose `chat.id` or `from.id` does not match the bound pair — including any group, supergroup, or channel — is silently dropped with zero reply.

### 2.2 Slack (Milestone 2 — outbound-only Socket Mode)

- The owner creates a private Slack app from a one-click zerohead App Manifest (shipped in Settings and docs) with Socket Mode enabled and minimal bot scopes (`im:history`, `im:read`, `im:write`, `chat:write`, `files:read` only if voice notes are enabled).
- The owner pastes the `xapp-…` token and `xoxb-…` token on the computer itself; zerohead verifies them (`auth.test` + `apps.connections.open`) and seals both under `connector.key`.
- Pairing uses the same `/pair <CODE>` flow in a DM with the bot, binding `(team_id, user_id, dm_channel_id)` as the sole allowed peer.
- Interactive actions (Block Kit buttons) arrive over the same Socket Mode WebSocket and are acknowledged (`envelope_id`) immediately before running local store writes.

### 2.3 WhatsApp Cloud API (Milestone 3 — Connect-relayed signed hook)

WhatsApp Cloud API does not support long-polling or outbound WebSockets; Meta requires a public HTTPS webhook.

- **Reusing Connect (`connect/PROTOCOL.md` §12):** rather than opening a port on the owner's computer, a computer linked to Connect requests a dedicated hook endpoint (`/hooks/wa/<computer_id>/<token>`).
  - **Verification `GET`:** Meta's one-time webhook setup sends `GET ?hub.mode=subscribe&hub.verify_token=…&hub.challenge=…`. Connect stores only the SHA-256 of the verify token for that hook (set by the computer over `POST /v1/computers/me/wa-hook`) and answers `hub.challenge` when the hash matches, without waking the computer.
  - **Event `POST`:** identical to Composio hooks in `connect/PROTOCOL.md` §12.2–§12.4 — Connect reads the raw body (capped at 1 MiB) and the `X-Hub-Signature-256` header, HPKE-seals them immediately to the computer's registered public key `pkR` with `received_at`, queues ciphertext in the computer's Durable Object (same 1,000-delivery / 72-hour cap), and delivers over the relay socket (`HOOK` / `HOOK_ACK`).
  - **Verification on the computer:** `zerohead serve` decrypts the delivery, checks `X-Hub-Signature-256` in constant time against the owner's locally sealed Meta App Secret (so Connect cannot forge messages), checks `received_at` freshness, dedupes by WhatsApp `message.id`, and enforces the paired `wa_id` (E.164 phone number) allowlist.
- **Outbound:** sent directly from `zerohead serve` to `https://graph.facebook.com/v21.0/<phone_number_id>/messages` using interactive reply buttons (up to 3 buttons; 4-option decisions fall back to an interactive list message).
- **24-hour window caveat:** WhatsApp restricts free-form outbound messages outside a 24-hour customer-service window unless a pre-approved template is used. The bridge surfaces this plainly in Settings and lets the owner configure an optional Meta utility template name (e.g. `zerohead_alert`) for waking the window when needed.

## 3. Outbound: what crosses the bridge

The bridge subscribes to the same `broadcast::Receiver<Published>` event stream and Inbox state as `crates/server/src/live.rs`, and **never** starts, wakes, or retries any agent run.

### 3.1 What is sent by default

| Inbox / event source | Sent to chat? | Inline buttons |
|---|---|---|
| `InboxItemKind::Approval` (standard: external action, etc.) | Yes | **Approve**, **Reject** (subject to §5 high-risk guard) |
| `InboxItemKind::Approval` (`delete_agent`, or high-risk) | Yes | None or **Open in app** + typed confirmation instructions (§5) |
| `InboxItemKind::Question` (blocked task or `flag_for_owner`) | Yes | None — owner swipe-replies to answer |
| `InboxItemKind::Decision` (`flag_for_owner` with 2–4 options) | Yes | One button per option (2–4 buttons) |
| `InboxItemKind::TeamTask` (waiting for owner to pick an agent) | Yes | Up to 6 buttons for active agents in that team (or reply `@name` / open in app if larger) |
| `InboxItemKind::Review` (`flag_for_owner`) | Yes | **Mark read** (swipe-reply comments on the task) |
| `InboxItemKind::RoutineResult` | Only when `RoutineNotify::EachTime` (`plan/29` §5) | **Mark read** (swipe-reply comments on the task) |
| `InboxItemKind::RoutinePaused` | Yes | **Mark read** |
| `InboxItemKind::FailedRun` | Yes (under existing failure throttle) | **Mark read** |
| `InboxItemKind::ExpiredAccount` | Yes | **Mark read** (links to reconnect on computer/app) |
| `InboxItemKind::Note` | **No** (matches `plan/29` §6: notes never push) | — |
| `InboxItemKind::InReview` | **Off by default** (optional toggle in Settings; avoids noise for every PR/review) | — |

### 3.2 Message shape, deduplication, and in-place sync

- **One message per Inbox item:** a local `chat_deliveries` table (in `instance.sqlite`, keyed by `(channel, company_id, inbox_item_id)`) records `external_message_id`, `task_id`, `approval_id`, `kind`, and `resolved_at`.
  - Startup rule (same as `live.rs`'s `AlertBook` on startup): items already open before the bridge was paired are **not** flooded on connect; the owner can inspect them with `/inbox`. Items created while the bridge was paired but temporarily offline *are* delivered once when connectivity returns (bounded to the 20 newest open items, with a `"…and N more — send /inbox"` summary line).
- **Multi-company labeling:** if the install has more than one company, every outbound message starts with `[CompanyName]`. With one company, the prefix is omitted to keep messages clean.
- **In-place resolution sync:** when an item closes from *any* surface (answered in the web app, approved in the TUI, task closed, or answered in chat), the bridge edits the original chat message (Telegram `editMessageText` / `editMessageReplyMarkup`, Slack `chat.update`) to remove the inline buttons and append a one-line footer (e.g. `✓ Approved` or `✓ Answered`). This prevents stale buttons from lying around in chat history.
- **Truncation & formatting:** titles and excerpts are clipped cleanly (default 800 chars of body, respecting Telegram's 4,096-char limit and escaping Markdown/HTML safely). When **Titles only (no body snippets)** is enabled in Settings (§5), only the company name, agent name, item kind, and 120-char title are sent.

## 4. Inbound: acting from chat

Every inbound action goes through the exact same `Engine` and `CompanyDb` methods used by `crates/server/src/rpc.rs` and `crates/server/src/governance.rs`, with `Actor::User`. Nothing bypasses budgets, spend faults, hourly run limits, or connected-harness checks.

### 4.1 Inline button taps

Each inline button carries a short opaque callback token (`cb:<16-char base64url>`), stored in `chat_callbacks` in `instance.sqlite` with `(token, channel, company_id, action_kind, target_id, payload_json, expires_at, consumed_at)` — never raw JSON or trusting arbitrary IDs from the wire (Telegram also caps `callback_data` at 64 bytes).

- **Idempotent & atomic:** handling a callback updates `consumed_at` in one `IMMEDIATE` transaction (`WHERE token = ?1 AND consumed_at IS NULL`). Double-tapping a button answers `"Already handled."` and changes nothing.
- **Approve / Reject:** calls `Engine::decide_approval(company_id, approval_id, decision, None)`. If the approval was already decided, reports its existing outcome and strips the buttons.
- **Decision option:** calls `CompanyDb::answer_inbox_item(item_id, Some(choice), None, now)` and publishes `Event::InboxUpdated`, `Event::CommentCreated`, and `Event::TaskUpdated` (exact path of `inbox_answer` in `crates/server/src/rpc.rs`), waking the agent once.
- **Team task pick:** assigns the task to the chosen active agent in that team through the normal task update path (`tasks.update`), clearing `assignee_team_id` / `asked_agent_id`, closing the `team_task:<id>` Inbox item, and creating one `assignment` wakeup.
- **Mark read:** calls `CompanyDb::mark_inbox_read(Some(item_id), None, None, now)` and publishes `Event::InboxUpdated` (wakes nobody).

### 4.2 Replying to a bridged message

When the owner uses the chat app's native reply (`reply_to_message` in Telegram, thread reply in Slack, `context.id` in WhatsApp):

1. Look up `(channel, replied_message_id)` in `chat_deliveries`.
2. **Linked to an open `question` or `decision` Inbox item:** call `answer_inbox_item(item_id, None, Some(text), now)` (exact path of `inbox_answer`), mark the delivery resolved, edit the original message, and reply `"Sent to <Agent> on #<number>."`.
3. **Linked to a pending approval awaiting typed confirmation (§5):** verify the confirmation phrase and execute `decide_approval`.
4. **Linked to a task** (a `routine_result`, `review`, `in_review`, `failed_run`, an already-answered question, or a task the owner created earlier via chat): add an owner comment (`Actor::User`) on that task via the standard comment path (waking the task's assignee once) and confirm `"Commented on #<number>."`.
5. **Linked to a non-task item** (e.g. `expired_account`, `routine_paused`): reply `"This item has no task to reply to — open zerohead to handle it."` and change nothing.

### 4.3 Plain messages and slash commands

When the owner sends a top-level message (not a reply):

- **`/status`** — read-only summary built from the same `load()` picture as `crates/server/src/live.rs`: active runs with their current step, count of Needs you / unread Inbox items, and any holds (budgets, spend faults, disconnected tools). Wakes nobody.
- **`/inbox`** — lists up to 10 open **Needs you** items (with short numbers or re-sent cards on `/inbox <n>`) plus unread count. Wakes nobody.
- **`/companies`** and **`/use <name>`** — lists companies and switches the chat's active default company (stored per channel in `instance.sqlite`).
- **`/pause <agent>`** and **`/resume <agent>`** — calls `set_agent_status_as(None, &agent_id, …)` (same as the owner pausing/resuming in the app).
- **`/help`** — prints the short command list and current default company/agent.
- **Quick task creation (any non-command text):**
  - Routing prefix:
    - `@AgentName <text>` (case-insensitive prefix match against live agents in the active company; ambiguous matches reply with the choices and create nothing).
    - `@TeamName <text>` (gives the task to that team, following `plan/22` milestone 3).
    - Plain `<text>` with no `@` prefix routes to the **default intake agent** configured in **Settings → Chat bridge** (defaults to the sole top-level non-independent agent if there is one; otherwise requires either picking a default in Settings or using `@name` so nothing guesses blindly).
  - First line (clipped to 120 chars) becomes `title`; full text becomes `description` (if multi-line). Created with `Actor::User`, `TaskStatus::Todo`, `TaskPriority::Medium`, which inserts one `assignment` wakeup.
  - The bot replies `"Created #<number> for <Agent>: <title>"` and stores that reply message ID in `chat_deliveries` linked to `task_id`, so a follow-up swipe-reply immediately comments on `#<number>`.

### 4.4 Voice notes (Milestone 4 — optional)

Voice notes are disabled by default and enabled explicitly in **Settings → Chat bridge → Voice notes**:

- **Local transcription (recommended default when enabled):** runs a user-installed local binary (`whisper-cli` / `whisper.cpp` or `faster-whisper`, configured by path and checked like harnesses) against the downloaded audio file. Zero audio leaves the machine beyond the chat provider that already carried the voice note.
- **API transcription (opt-in alternative):** sends the audio to a user-chosen provider (OpenAI Whisper or Groq) using an API key the owner pastes and zerohead seals under `connector.key` (`["instance", "chat_bridge", "transcription_key"]`).
- **Bounds & cleanup:** reject attachments over 10 MiB or 5 minutes before downloading; write to a private temp file inside `<data dir>/tmp/` (mode `0600`) and delete immediately after transcription (even on error).
- **Confirmation before spending:** by default, when a top-level voice note is transcribed, the bot replies with the transcript (`"Heard: \"…\""`) and **Create task** / **Cancel** buttons so a garbled voice note never triggers an unwanted run. Owners who want hands-free dictation can switch to **Create immediately** in Settings. A voice-note *reply* to an open question follows the same confirm-first default.

## 5. Security, spending safety, and privacy

### 5.1 Security invariants

1. **Strict single-owner allowlist:** every inbound update/event/callback is checked against the paired `(channel, chat_id, user_id)` before parsing commands or touching any company DB. Unmatched peers get **no response** (silent drop) and a rate-limited local warning log.
2. **Private DM only:** group chats, channels, and supergroups are rejected unconditionally in Milestone 1–3 (`chat.type != "private"` on Telegram, non-IM channels on Slack). Adding multi-user or group support is explicitly out of scope; zerohead is a single-owner control plane.
3. **High-risk action guard:** an accidental pocket-tap in Telegram must never cause irreversible harm.
   - `delete_agent` approvals (`DELETE_AGENT_KIND`): **never** given a one-tap Approve button. The chat message summarizes the request and tells the owner to approve in the web app (or, if the owner enables typed chat confirmation, reply `DELETE <agent name>` to that message).
   - `hire_agent` approvals (`HIRE_AGENT_KIND`) and `external_action` approvals: one-tap Approve by default, with a Settings toggle **Require typed confirmation for approvals** (reply `APPROVE <4-char code>`) for owners who want extra friction.
   - Pairing, changing tokens, removing tokens, and changing high-risk guard settings **refuse remote Connect sessions** (`Conflict`, `"Do this on the computer itself."`), matching `connect.pair_start`, `composio.set_key`, and `openrouter.set_key`. Disabling or pausing the bridge stays allowed remotely (taking access away from a distance is always safe).
4. **Secrets at rest and on the wire:** every bot token, Slack app/bot token, WhatsApp access token, Meta App Secret, and transcription API key is stripped before RPC param deserialization, sealed via `crates/connectors/src/vault.rs` (`XChaCha20Poly1305` under `<data dir>/connector.key`) with a channel-specific AAD context, and never returned to any client, event, or log (`{"set": true}` only).
5. **No prompt injection via chat bridge metadata:** untrusted external strings (such as a stranger's username) never reach any database or agent. Even for the owner's own messages, voice transcripts and replies go into normal user task/comment fields as `Actor::User`.

### 5.2 Spending safety

- Outbound mirroring, in-place message edits, `/status`, `/inbox`, `/companies`, and **Mark read** never start, wake, or retry any run.
- Inbound actions that *do* wake an agent (task creation, reply/answer, approval decision) reuse the existing store/engine paths, so budgets, usage windows, spend faults, hourly run caps, and connected-harness checks apply unchanged.
- **Inbound rate limit & dedupe:** at most **10 new tasks per hour** created via chat bridge (configurable 1–30) and strict deduplication by platform update/event ID (`update_id` / `envelope_id` / `message.id`, retained 7 days), so a flaky network or platform redelivery never creates duplicate tasks or runs.
- During an update hold (`plan/10`), inbound commands still record their task or answer, and the wakeup waits until the hold ends, matching triggers (`plan/11`).

### 5.3 Privacy disclosure

Unlike zerohead Connect — which is end-to-end encrypted (HPKE) between the owner's phone and computer — **messages sent through Telegram Bot API, Slack, or WhatsApp Cloud API are readable by those platforms' servers** (Telegram Bot API does not support Secret Chats; Slack stores workspace messages; Meta processes WhatsApp Cloud API payloads).

- **Settings → Chat bridge** displays a plain one-paragraph notice before enabling any channel, stating exactly what leaves the computer (company name, agent names, Inbox titles, and — unless **Titles only** is on — short body excerpts and the owner's replies).
- A **Titles only (no body snippets)** switch is offered per channel for owners who want only the 120-char headline sent to the chat app while reading full details in zerohead.
- The site's privacy page and a new docs page (`Chat bridge`) document the same boundary clearly, alongside `PRODUCT.md`'s list of optional outbound connections.

## 6. Storage, protocol, and UI

### 6.1 Storage (new `instance.sqlite` migration)

All bridge state belongs to the install (not one company), because one bot serves all of the owner's companies:

- `chat_channels`: one row per provider (`telegram`, `slack`, `whatsapp`), storing `enabled`, `config_json` (non-secret metadata: bot username, bound `chat_id` / `user_id` / `wa_id`, `default_company_id`, `default_agent_id`, `titles_only`, `confirm_approvals`, `confirm_voice`, `in_review_notify`, `max_tasks_per_hour`), `secrets_sealed` (JSON map sealed as one blob with `connector.key`), `cursor` (e.g. Telegram `update_offset`), `last_connected_at`, `last_error`, `updated_at`.
- `chat_pairing_codes`: `channel`, `code_hash` (SHA-256), `expires_at`, `used_at`, `created_at`.
- `chat_deliveries`: `(id, channel, company_id, inbox_item_id, task_id, approval_id, kind, external_chat_id, external_message_id, resolved_at, created_at)` — indexed by `(channel, external_message_id)` for O(1) reply lookup and `(channel, company_id, inbox_item_id)` for deduplication and in-place edits; pruned after 30 days (matching `INBOX_READ_RETENTION_MS`).
- `chat_callbacks`: `(token, channel, company_id, action_kind, target_id, payload_json, expires_at, consumed_at, created_at)` — pruned after 7 days.
- `chat_inbound_seen`: `(channel, external_event_id, created_at)` — deduplication table, pruned after 7 days.

### 6.2 RPC methods and events (new `API_LEVEL`)

- `chat.status` — returns every channel's state (`disconnected` | `awaiting_pair` | `connected` | `error`), bound peer label (e.g. `@alice`), active default company/agent, settings, and `token: {set: bool}` (never secrets).
- `chat.configure` (computer-local only for secrets) — sets/replaces tokens (verifying with the provider before sealing), updates non-secret preferences (`default_company_id`, `default_agent_id`, `titles_only`, `confirm_approvals`, `in_review_notify`, `max_tasks_per_hour`, `enabled`).
- `chat.pair_start` (computer-local only) — generates and returns one 10-minute pairing code for a channel.
- `chat.unpair` / `chat.remove` — clears the bound peer or removes tokens and stops the poller/socket (allowed remotely for emergency disconnect).
- `chat.test` — sends one test message (`"zerohead is connected."`) to the paired chat; wakes nobody.
- Event: `chat.changed` — emitted on connection state changes, pairing completion, or errors.

### 6.3 Screens and CLI

- **Web app:** **Settings → Chat bridge** with one card per channel (Telegram first; Slack and WhatsApp added in Milestones 2–3). Shows setup steps (open `@BotFather` → paste token → send `/pair CODE`), connection status, paired user, default company & intake agent pickers, privacy toggle (**Titles only**), high-risk confirmation toggle, **Send test message**, and **Disconnect**.
- **CLI:** `zerohead chat status`, `zerohead chat telegram setup`, `zerohead chat unpair <channel>` (so headless Linux servers can set up Telegram without a browser).
- **Terminal UI:** Settings → Chat bridge entry showing status, pair code, and disconnect (gated at the new `API_LEVEL`).

## 7. Defaults and open decisions

Each item below has a recommended default. The owner can override any of them before Milestone 1 starts:

1. **First platform:** *Recommended:* **Telegram** first (zero infra, local long-polling, best inline button UX, native reply threading), then **Slack Socket Mode**, then **WhatsApp via Connect hooks**.
2. **One bot for all companies vs. one bot per company:** *Recommended:* **One bot per install** across all companies, prefixing messages with `[CompanyName]` when the install has >1 company and using `/use <company>` for plain-text task creation. (Creating a separate BotFather bot per company adds setup friction; per-company bots can always be added later if needed.)
3. **Default behavior for plain (non-reply) messages:** *Recommended:* **Create a task** for the configured default intake agent (or `@Agent` / `@Team` prefix), refusing with a helpful hint if no default agent is set and no `@` prefix is given. *Alternative:* require `/task <text>` so stray messages never create tasks.
4. **High-risk approvals in chat:** *Recommended:* `delete_agent` approvals **never** have a one-tap Approve button (web app only by default, or opt-in typed `DELETE <name>` confirmation). Standard approvals (`external_action`, `hire_agent`) allow one-tap Approve with an optional Settings toggle for typed confirmation.
5. **Body snippets over chat:** *Recommended:* include clipped body excerpts (up to 800 chars) by default so questions and routine briefings are actually readable on a phone, with a prominent privacy notice and a one-click **Titles only** toggle in Settings.
6. **Voice note confirmation:** *Recommended:* **Confirm first** (echo transcript + **Create task / Cancel** buttons) by default, with a **Create immediately** option in Settings; local `whisper.cpp` preferred over cloud API when installed.

## 8. Milestones

| # | What | Proves |
|---|---|---|
| 1 | **Core bridge + Telegram (outbound & pairing):** `instance.sqlite` migration, `connector.key` token sealing, `getUpdates` long-poller in `crates/server/src/chat/`, `/pair <CODE>` single-owner handshake, outbound mirroring of Inbox **Needs you** + `RoutineNotify::EachTime` + in-place edit on resolution. Loopback stand-in Telegram Bot API for tests. | An Inbox question or routine result arrives in Telegram with zero inbound ports and zero Connect link; strangers are silently dropped; restarting `zerohead serve` never replays old alerts. |
| 2 | **Telegram inbound actions:** idempotent `chat_callbacks` inline buttons (Approve/Reject, decision options, team task pick, Mark read), high-risk `delete_agent` guard, swipe-reply answering questions & commenting on tasks, `/status`, `/inbox`, `/use`, `/pause`/`/resume`, quick task creation with `@agent`/`@team` routing and hourly cap. | The owner can approve an action, pick a decision option, answer a blocked agent, and drop a new task entirely from Telegram, with every budget and spending-safety rule enforced. |
| 3 | **Web Settings, CLI, TUI & docs (for Telegram):** `chat.*` RPCs at a new `API_LEVEL`, Settings → Chat bridge screen with privacy notice and **Titles only** toggle, `zerohead chat` CLI commands, TUI Settings view, and site docs + privacy page update. | End-to-end setup works from both browser and headless CLI; remote sessions cannot swap tokens or start pairing. |
| 4 | **Slack Socket Mode:** outbound-only Socket Mode client + Block Kit buttons/replies reusing the exact same router, `chat_deliveries`, `chat_callbacks`, and pairing allowlist, plus one-click Slack App Manifest. | Same interactive workflow in a Slack DM with zero public webhook. |
| 5 | **WhatsApp Cloud API via Connect hooks:** Connect `/hooks/wa/:computerId/:token` (`GET` verify + HPKE-sealed `POST`), local `X-Hub-Signature-256` verification, Cloud API sender + interactive buttons/lists. | WhatsApp messages reach a home computer without opening ports and without Connect ever reading plaintext or holding the Meta App Secret. |
| 6 | **Voice note transcription (optional):** local `whisper.cpp` / `faster-whisper` runner and opt-in API provider behind `connector.key`, bounded temp-file handling, and confirm-first task/reply flow. | Sending a mobile voice note transcribes locally and turns into a confirmed task or reply with zero lingering audio files. |
