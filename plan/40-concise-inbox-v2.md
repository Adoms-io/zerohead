# 40. Concise Inbox v2: Calm, Scannable Cards and Non-Redundant Items

Status: Built 2026-12-12. Builds on `plan/29` (owner Inbox), `plan/33` (Company Skills & `RunFeedbackBar`), and PR #150 (`7058b5c3`, UUID stripping + collapsible previews). Zero SQLite migrations, zero API level bump (`API_LEVEL` stays `40`).

---

## 1. Why

Even after PR #150 removed internal UUIDs and collapsed long Markdown bodies behind 220/320-character previews, the owner still finds the Inbox too noisy and verbose. Inspecting the current web UI, TUI, store drafts, and agent prompts reveals five compounding causes:

1. **Every item with a `run_id` renders the full `RunFeedbackBar` inline** (`web/src/pages/InboxPage.tsx`, `web/src/components/skills/RunFeedbackBar.tsx`). On every collapsed `To read`, `Earlier`, and `Needs you` card, a horizontal divider (`border-t pt-3`), `"How did this run go?"` label, and 3–4 buttons (`Good`, `Needs work`, `Save as skill`, `Fix skill (N)`) appear by default—inflating card height and firing `useRunSkillContext` queries for every visible card before the owner ever opens one.
2. **Collapsed previews still pack 3–4 lines / 220–320 characters of multi-sentence prose** (`web/src/lib/inbox.ts`, `crates/tui/src/inbox.rs`) and CSS clamps to 3–4 lines (`web/src/styles/inbox.css`). Informational `To read` and `Earlier` items read like mini-essays instead of 1-line scannable rows.
3. **Titles and bodies frequently repeat each other verbatim.**
   - `inboxBodyPreview` (`web/src/lib/inbox.ts`) and `body_preview` (`crates/tui/src/inbox.rs`) do not compare `body` against `title`, so bodies like `"### Pricing decision\n\n..."` or `"Check launch post"` render right underneath the identical `<h3>` title.
   - Multiple `upsert_system_item` paths in `crates/store/src/company/inbox.rs` explicitly fall back to `task.title` for `body`, repeat connector/adapter names (`"{name} is signed out. {name} is signed out..."`, `"{connector_name} expired"` / `"Reconnect {connector_name}..."`), or copy verbose `approval.details` boilerplate (`"Tool: ... Connector: ... The arguments, as the agent gave them..."`, `"Name: {name}\nRole: ..."`) verbatim into `inbox_items.body`.
4. **Noisy boilerplate prefixes eat preview characters.** Agents commonly start `flag_for_owner` / `report_up` bodies with `Summary:`, `Status:`, `Update:`, `TL;DR:`, or `### Summary`, wasting the single preview line on label chrome.
5. **Agent guidance still permits multi-sentence summaries and long titles.** `crates/engine/src/prompt.rs` and `crates/server/src/mcp.rs` ask for `"1–2 sentence takeaway"` without steering titles to `<= ~60` chars or bodies to a single crisp sentence.

This plan makes the Inbox genuinely tight, calm, and scannable while keeping **every** action (answer, pick option, approve/reject skill proposal, `👍`/`👎` feedback + save/fix skill, open target, mark read) cleanly accessible.

---

## 2. Non-Goals & Compatibility Invariants

- **Zero SQLite migrations, zero `API_LEVEL` bump, zero wire-schema changes.** `InboxItem`, `inbox.list`, `inbox.answer`, `inbox.mark_read`, `inbox.mark_all_read`, `skills.feedback`, and `skills.run_context` keep their exact payloads.
- **Keep `/approvals/:id` (`Approval.details`) intact.** Trimming `inbox_items.body` for `external_action` and `hire_agent` approvals happens inside `record_approval_inbox` only; `approvals.details` on `Approval` (asserted by `web/e2e/connectors.spec.ts` on `ExternalActionCard.tsx`) is untouched.
- **Keep standalone `RunFeedbackBar` behavior intact.** `RunDetailPage.tsx`, `TaskDetailPage.tsx`, and the isolated `<RunFeedbackBar>` test in `web/src/pages/Skills.test.tsx` continue to render `RunFeedbackBar` as they do today.
- **Keep live push notifications and Chat Bridge routing intact.** System item title tweaks must preserve existing substrings checked by tests and formatters (e.g., `"Claude Code is signed out"` in `crates/engine/tests/fallback.rs`, `"Run failed"` / `"Run timed out"` in `crates/server/tests/governance.rs`, `RoutineResult` handling of empty body in `crates/server/src/live.rs`).

---

## 3. Design & Implementation Plan

### 3.1 Tighter Card Layout & Progressive Disclosure (`web/src/pages/InboxPage.tsx`, `web/src/styles/inbox.css`)

#### Visual hierarchy by section

1. **`To read` and `Earlier` (informational rows/cards):**
   - Tighter card density (`padding: 10px 14px`, `gap: 4px`, list `gap: 6px`; `Earlier` items stay lighter with `background: transparent`).
   - **Header row (`inbox-item-head`):** single muted meta line (`unread dot` + `kind` + `· {who}` + `· {when}`) on the left, compact `Mark read` plain action on the right when unread.
   - **Title (`inbox-item-title`):** `14px`–`15px` (`font-weight: 600`), single scannable headline.
   - **Summary (`inbox-item-preview`):** max **1 clipped line** (`-webkit-line-clamp: 1`) up to **~120 chars** when `preview` is non-empty. Omitted completely when `preview === ""` (including when the body merely repeated the title).
   - **No `RunFeedbackBar` in the collapsed card.** `RunFeedbackBar` is rendered **only when `isExpanded === true`** (inside an `.inbox-item-expanded` region), eliminating both the `"How did this run go?"` visual clutter and eager `useRunSkillContext` fetches on unexpanded items.
   - **Compact single-line footer (`inbox-item-actions`):**
     - **Details** / **Hide details** toggle (`<button type="button" className="btn btn-plain" aria-expanded={isExpanded}>`), shown whenever the item has expandable content: `truncated || hasFeedbackBar` (where `hasFeedbackBar = Boolean(item.run_id && item.kind !== "skill_proposal")`) or when `displayBody` was shortened/hidden beyond the 1-line preview.
     - Target link (`Open task`, `Open run`, `Open routine`, `Open connector`, `Open chat`, `Review in Proposals`) inline right beside **Details** on the same compact row so opening the target remains 1 click.
   - **Click-to-expand on collapsed items:** Clicking the collapsed preview or non-interactive card body toggles expansion (ignoring clicks on `a`, `button`, `textarea`, `input`, `summary`, or non-empty text selections `window.getSelection()?.toString()`), complementing the explicit keyboard-accessible **Details** button.

2. **`Needs you` (action-first cards):**
   - Slightly firmer spacing (`padding: 12px 14px`, `gap: 6px`) with the existing `--light` left accent bar (`border-left: 3px solid var(--light)`).
   - **Summary:** concise **1–2 line** preview (`-webkit-line-clamp: 2`, up to **~180 chars**), omitted when redundant with `title`.
   - **Inline primary actions remain immediately visible** without expanding:
     - `decision`: option buttons (`inbox-options`).
     - `question`: compact 2-row reply textarea + `Send` button (`inbox-reply`).
     - `skill_proposal`: `Approve` (`btn-main`) + `Reject` (`btn`) buttons.
     - `approval` / `team_task`: target link (`Open approval` / `Open task`) immediately visible.
   - **`RunFeedbackBar` moved into expanded details** (`isExpanded`) for `Needs you` items too so action controls stay front-and-center.
   - **Details** / **Hide details** toggle + secondary target link sit in a single compact `inbox-item-actions` row when `truncated`, `hasFeedbackBar`, or `target` applies.

3. **Expanded state (`isExpanded === true`):**
   - Reveals `.inbox-item-expanded`:
     - Full `<SafeMarkdown content={displayBody} className="needs-md" />` when `displayBody` is non-empty (skipping redundant re-display only if `displayBody` literally matches `displayTitle` normalized, or showing `SafeMarkdown` whenever `displayBody` adds detail).
     - `<RunFeedbackBar ... />` when `item.run_id && item.kind !== "skill_proposal"`.

4. **`RunFeedbackBar.tsx` check (`web/src/components/skills/RunFeedbackBar.tsx`):**
   - No breaking prop or DOM changes required for `RunFeedbackBar` itself—`RunDetailPage.tsx`, `TaskDetailPage.tsx`, and `Skills.test.tsx` keep exact parity.
   - In `InboxPage.tsx`, rendering `<RunFeedbackBar>` conditionally inside `{isExpanded && item.run_id && item.kind !== "skill_proposal" ? (...) : null}` means `useRunSkillContext` only mounts when the owner opens **Details**.

---

### 3.2 Smarter Preview Extraction, Boilerplate Stripping & Deduplication (`web/src/lib/inbox.ts`, `crates/tui/src/inbox.rs`)

Both `inboxBodyPreview` (`web/src/lib/inbox.ts`) and `body_preview` (`crates/tui/src/inbox.rs`) will share the exact same deterministic pipeline.

#### Updated signatures
- Web (`web/src/lib/inbox.ts`):
  ```ts
  export function inboxBodyPreview(
    body: string,
    opts?: { needsAnswer?: boolean; title?: string },
  ): InboxBodyPreview
  ```
- TUI (`crates/tui/src/inbox.rs`):
  ```rust
  fn body_preview(body: &str, title: &str, needs_answer: bool) -> (String, bool)
  ```

#### Preview limits
| Mode | `maxChars` | `maxLines` | Target shape |
|---|---:|---:|---|
| Informational (`To read`, `Earlier`, `needsAnswer = false`) | `120` | `1` | Single crisp sentence (or 1-line summary) |
| Actionable (`Needs you`, `needsAnswer = true`) | `180` | `2` | 1–2 crisp sentences / question lead |

#### Step-by-step extraction pipeline

1. **Line normalization & fence/table/HR scanning:** keep existing CommonMark §4.5 `stepFence` / `step_fence`, HR, table, indented-code, and secondary-heading detection intact.
2. **Boilerplate prefix & label-heading stripping (collapsed preview only):**
   - Strip leading case-insensitive label prefixes on prose lines when followed by `:` / `—` / `–` / `-` and content:
     - Labels: `summary`, `status`, `update`, `tl;dr`, `tldr`, `result`, `overview`, `note`, `takeaway`, `details` (after stripping inline markdown like `**Summary:**` or `TL;DR:`).
     - Regex (TS) / byte-safe prefix helper (Rust): `^(?:tl\s*;?\s*dr|summary|status|update|result|overview|note|takeaway|details)\s*[:\-–—]\s*(.+)$/i` -> emit the captured content.
   - Skip standalone label headings/lines that contain *only* one of those labels (e.g., `### Summary`, `**TL;DR:**`, `Update:`) and continue to the next prose line.
3. **Title-body deduplication:**
   - Add helper `normalizeForCompare(text: string): string` / `normalize_for_compare(text: &str) -> String`:
     - Run `stripInlineMarkdown`, strip boilerplate label prefix if any, strip trailing punctuation (`[.!?:;…—–-]+`), collapse ASCII/Unicode whitespace to single spaces, lowercase.
   - **Leading title line / heading drop:** If the first non-empty prose line (including an ATX heading like `### Pricing decision` or bold line `**Pricing decision**`) normalizes to `normalizedTitle` (or starts with `normalizedTitle` followed by punctuation/separator when there are subsequent lines), skip that redundant leading line and extract the preview from the *remaining* prose!
   - **Whole-body repeat suppression:**
     - After normalizing the body (or if no non-redundant lines remain after dropping a repeated leading line and the body has no extra fences/tables/secondary lines), if `normalizedBody === normalizedTitle` (or `normalizedBody === ""`), return `{ preview: "", truncated: false }` (TS) / `(String::new(), false)` (Rust).
     - If the body *did* have additional structured content (e.g., code fence or extra sections after a repeated title heading) and no prose remained, fall back to `"Code snippet"` / `"Diff"` / `"Table"` with `truncated: true`.
4. **First-sentence preference & word-boundary clipping:**
   - Replace stuffing `maxChars` of multiple sentences with `firstSentenceOrClip(text, maxChars, maxSentences)` (`maxSentences = isNeeds ? 2 : 1`):
     - Scan up to `maxChars` for sentence terminators (`.`, `!`, `?`) followed by whitespace or end-of-string.
     - Guard against false sentence splits: ignore `.` preceded by a single digit when followed by a digit (e.g., `v0.15.2`, `$29.99`), common abbreviations (`e.g.`, `i.e.`, `etc.`, `vs.`), or ellipses (`...`).
     - Accept a sentence boundary when the extracted lead is at least `20` chars (so tiny leads like `"Done."` can keep the short clarifying second sentence if it fits within `maxChars`).
     - If `text` exceeds `maxChars` before hitting an acceptable sentence boundary, clip at the last word boundary `clipWords` / `clip_words` with `…`.
     - Set `truncated = true` whenever the rendered preview omits content from `body` (longer text, `> maxLines`, secondary heading/section, HR, table, code fence, or stripped boilerplate/trailing sentences).
5. **TUI detail & list polish (`crates/tui/src/inbox.rs`):**
   - Pass `&display_title` into `body_preview(&display_body, &display_title, needs_answer)`.
   - When `preview.is_empty() && !truncated`, omit the body block and blank separator line in the right-hand detail pane (avoiding showing the title twice or an empty gap).
   - Keep `keybar` (`<= 72` chars before `  q Quit`) and `j`/`k`/`e`/`r`/`R`/`a`/`+`/`-`/`f` bindings unchanged.

---

### 3.3 Audit & Trim System-Generated Inbox Items (`crates/store/src/company/inbox.rs` & Callers)

Audit of every `upsert_system_item` / `upsert_skill_proposal_item` call across the codebase:

| `cause_key` / Kind | Location | Current `title` & `body` | Planned change |
|---|---|---|---|
| `team_task:<id>` (`TeamTask`) | `inbox.rs:1000-1028` | `title`: `"Pick an agent in {team_name}"`<br>`body`: `after.title` | **Keep.** Distinct and non-redundant. |
| `task_in_review:<id>` (`InReview`) | `inbox.rs:1034-1060` | `title`: `after.title`<br>`body`: `last_agent_comment` or `last_run_result` or `""` | **Dedup:** if `body` normalizes to `title`, store `""`. |
| `task_question:<id>` (`Question`) | `inbox.rs:1066-1108` & `1186-1210` (`sync_blocked_task_after_run`) | `title`: `after.title`<br>`body`: `last_agent_comment` or `last_run_result` **or `after.title`** | **Fix redundancy:** replace `.unwrap_or_else(\|\| after.title.clone())` / `task.title.clone()` with `.unwrap_or_default()` (empty `body` when there is no distinct comment/result). |
| `routine_result:<id>` (`RoutineResult`) | `inbox.rs:1117-1155` | `title`: `routine_title`<br>`body`: `last_run_result` or `last_agent_comment` **or `after.title`** | **Fix redundancy:** replace `.unwrap_or_else(\|\| after.title.clone())` with `.unwrap_or_default()`. (`after.title` is `"<routine_title> — <timestamp>"`, which duplicated `routine_title` when a routine finished silently. `crates/server/src/live.rs:781-784` already handles empty `body` cleanly.) |
| `failed_run:<id>` (`FailedRun`) | `inbox.rs:1215-1250` | `title`: `"Run failed"` / `"Run timed out"`<br>`body`: first non-empty line of `run.error` or `"The run did not finish."` | **Trim & dedup:** keep `"Run failed"` / `"Run timed out"` in `title` (asserted by `crates/server/tests/governance.rs` push tests); if `run.error` normalizes to `title` (e.g., `"Run timed out"`), store `""`; if `run.error` is `None`, use `""` (or `"No error details."` only when helpful—`""` is cleanest since kind badge + title already says `"Run failed"`). |
| `approval:<id>` (`Approval`) | `inbox.rs:1262-1283` (from `connectors.rs:1482`, `hiring.rs:369`, `managers.rs:382`, `mcp.rs:744`) | `title`: `approval.title`<br>`body`: raw `approval.details` | **Concise Inbox projection in `record_approval_inbox` (keeping `approval.details` untouched):**<br>• For `approval.external = Some(ext)`: store `ext.arguments_summary` directly (trimmed, `""` if `{}` or empty), removing the `"Tool: ... Connector: ... The arguments, as the agent gave them..."` preamble from Inbox.<br>• For `approval.hire = Some(hire)`: store `"{role} on {adapter_or_model}"` + optional `" — {reason}"`, removing `"Name: {name}"` and the 8-line settings dump from Inbox.<br>• For `approval.delete` / generic `approval_request`: store `approval.details`, or `""` if it repeats `approval.title`. |
| `routine_paused:<id>` (`RoutinePaused`) | `inbox.rs:1295-1319` (`routines.rs:666,678`) | `title`: `routine_title`<br>`body`: `"Paused: {why}"` | **Keep.** Already concise (`"Paused: Ada was archived."`). |
| `expired_account:<id>` (`ExpiredAccount`) | `inbox.rs:1331-1353` | `title`: `"{connector_name} expired"`<br>`body`: `"Reconnect {connector_name} so agents can keep using it."` | **Trim:** `body: "Reconnect to restore agent access.".to_owned()` (drops repeated `{connector_name}`). |
| `adapter_auth:<adapter>` (`Note`) | `crates/engine/src/fallback.rs:890-894` & `inbox.rs:1684-1711` | `title`: `"{name} is signed out"`<br>`body`: `"{name} is signed out. Agents with a fallback are using their backup model; others are waiting."` | **Trim:** keep `title: format!("{name} is signed out")` (asserted by `crates/engine/tests/fallback.rs:282,308`), set `body: "Agents with a fallback use their backup; others are waiting.".to_owned()`. |
| `skill_proposal:<id>` (`SkillProposal`) | `crates/server/src/mcp.rs:1673-1677` & `skills.rs:555-594` | `title`: `"{agent.name} proposed a skill change: {proposal.path}"`<br>`body`: `"{message}\n\n```markdown\n{content}\n```"` | **Trim:** set `title` to `format!("Update {}", proposal.path)` (the card meta line already shows `Skill proposal · {agent.name}`); if `proposal.message.trim()` is empty, store just the fenced markdown block without leading blank lines. |

**Store-level guard in `upsert_system_item` (`crates/store/src/company/inbox.rs:726-733`):**
- Add a lightweight `normalize_inbox_compare` helper in `inbox.rs` and clear `body` to `""` whenever `normalize_inbox_compare(&body) == normalize_inbox_compare(&title)`. This guarantees no system item ever stores a duplicate `body` equal to `title`.

---

### 3.4 Agent Prompts & MCP Guidance (`crates/engine/src/prompt.rs`, `crates/server/src/mcp.rs`)

Update the wording in three places (zero schema/parameter changes):

1. **`crates/engine/src/prompt.rs` (~line 771, `flag_for_owner` bullet):**
   - Tighten from `"Keep its title and body concise (lead with a 1–2 sentence takeaway or question) and never paste internal UUIDs into them."`
   - To: `"Keep title <= ~60 chars (short headline, no agent/status prefixes) and body to 1 short sentence unless detail is genuinely needed; never repeat the title or start with Summary:/Status:/TL;DR:, and never paste internal UUIDs."`
2. **`crates/server/src/mcp.rs` (~lines 361–364, `flag_for_owner` tool description):**
   - Tighten to explicitly ask for `<= 60` char headline `title` (no agent/status prefix) and a 1-sentence `body` (leave `body` empty when the title says everything; never repeat the title or use `Summary:`/`Status:`/`TL;DR:` prefixes).
3. **`crates/server/src/mcp.rs` (~lines 375–378, `report_up` tool description):**
   - Mirror the same concise-title / 1-sentence-body guidance so reports that route to the owner's Inbox (direct reports and independent agents) follow the same standard.

---

## 4. Test Plan

### 4.1 Existing Tests Affected / Verified

1. **`web/src/lib/inbox.test.ts`:**
   - Update `clips overly long lead paragraphs on a word boundary` (`line 195`): expected max preview length changes from `221` (`220 + "…"`) to `121` (`120 + "…"`).
   - Verify existing `keeps the actual question visible for needs-answer items` (`lines 117-135`), `summarizes fence-only bodies` (`lines 137-146`), `strips nested emphasis...` (`lines 148-168`), and `collapses long reports` (`lines 170-189`) remain passing under `120` / `180` char bounds.
2. **`web/src/pages/Inbox.test.tsx`:**
   - Update `"Show more"` / `"Show less"` button assertions (`lines 187, 192`) if renamed to `"Details"` / `"Hide details"`.
   - Verify existing tests (`needs-list`, `toread-list`, `earlier`, decision option buttons, UUID cleaning, `RoutineDetailPage` `Tell me`) remain green.
3. **`web/src/pages/Skills.test.tsx`:**
   - Unchanged (renders `<RunFeedbackBar>` standalone on `/feedback-test` and asserts `"Thumbs up"` button + `skills.feedback` mutation). Verify it continues to pass untouched.
4. **`crates/tui/src/inbox.rs` (`mod tests`):**
   - Update callers of `body_preview(body, needs_answer)` in existing test `body_preview_collapses_verbose_updates_and_e_toggles_expansion` (`lines 1942-2008`) to pass `title` (`""` or item title), and update any `220`-char length expectations to `120` / `180`.
5. **`crates/store/src/company/inbox.rs` (`mod tests`):**
   - Verify all existing tests (`open_skill_proposal_inbox_item`, `clean_inbox_label`, etc.) pass with the new trimmed system drafts.
6. **`crates/engine/tests/fallback.rs`, `crates/server/tests/inbox.rs`, `crates/server/tests/governance.rs`:**
   - Run full suites to verify `"Claude Code is signed out"`, `"Run failed"` / `"Run timed out"`, and `flag_for_owner`/`report_up` integration tests stay green.
7. **`web/e2e/connectors.spec.ts`, `web/e2e/routines.spec.ts`, `web/e2e/home.spec.ts`:**
   - Verify Playwright E2E flows (approval detail on `/approvals/:id`, routine creation & Inbox notification, Home → Inbox navigation) stay green.

### 4.2 New Tests to Add

1. **Web unit tests (`web/src/lib/inbox.test.ts`):**
   - **Title-body deduplication:**
     - Exact / case-insensitive / markdown-wrapped repeat (`title: "Check launch post"`, `body: "**Check launch post.**"`) returns `{ preview: "", truncated: false }`.
     - Leading title heading followed by content (`title: "Pricing decision"`, `body: "### Pricing decision\n\nShould we launch at $29 or $49?\n\n### Background\n- ..."`): strips the repeated heading from `preview`, surfaces `"Should we launch at $29 or $49?"`, and keeps `truncated: true`.
   - **Boilerplate prefix stripping:**
     - `"TL;DR: Fixed the auth race."` -> `"Fixed the auth race."`.
     - `"### Summary\n\n**Status:** Deployed v0.15.2 cleanly."` -> `"Deployed v0.15.2 cleanly."`.
   - **First-sentence extraction & limits:**
     - Two-sentence informational body (`"Auth check passed. Full audit logs and timings are attached in the artifact below for review over the weekend."`) stops at `"Auth check passed."` (`truncated: true`) instead of stuffing 120 chars.
     - Decimal/version guard (`"Released v0.15.2 for Linux and macOS. Smoke tests passed."`) does not split on `v0.15.2`.
     - `needsAnswer: true` clips at `<= 180` chars (`181` with `…`) and allows up to 2 short sentences.
2. **Web component tests (`web/src/pages/Inbox.test.tsx`):**
   - **Collapsed `To read` / `Earlier` omits `RunFeedbackBar` and duplicate body:** item with `run_id` and `body === title` shows no `run-feedback-bar` and no duplicate `<p>` by default; clicking **Details** reveals `run-feedback-bar` (`Thumbs up` / `Thumbs down`), and clicking **Hide details** collapses it again.
   - **Short item with `run_id` still exposes **Details**:** even when body is `<= 120` chars (`truncated: false`), `Details` toggle is present to access `RunFeedbackBar`.
   - **Needs you action-first:** `decision` / `question` / `skill_proposal` render inline buttons/reply without expanding, while `RunFeedbackBar` stays tucked inside **Details**.
3. **TUI unit tests (`crates/tui/src/inbox.rs`):**
   - `body_preview` suppresses duplicate title bodies, strips `Summary:`/`TL;DR:` prefixes, prefers the first crisp sentence up to `120` (`180` for `needs_answer`), and omits redundant body lines in `render(...)` without leaking UUIDs.
4. **Store & server unit tests (`crates/store/src/company/inbox.rs`, `crates/server/src/mcp.rs`):**
   - `sync_task_inbox` (`task_question`, `routine_result`, `task_in_review`) leaves `body` empty when there is no distinct comment/result (no `after.title` fallback repetition).
   - `record_approval_inbox` stores concise `arguments_summary` for `external_action` and concise `{role} on {tool}` for `hire_agent` in `inbox_items.body` while leaving `approvals.details` unchanged.
   - `record_expired_account_inbox` and `upsert_adapter_auth_inbox` do not repeat connector/adapter names in `body`.
   - `skill_proposal` Inbox title omits redundant agent name prefix.

---

## 5. Rollout Sequence

1. **Store & prompt tightening (`crates/store/src/company/inbox.rs`, `crates/engine/src/fallback.rs`, `crates/engine/src/prompt.rs`, `crates/server/src/mcp.rs`):** dedup guards, trimmed system drafts, concise `record_approval_inbox` projection, and updated prompt/MCP tool guidance + Rust unit tests.
2. **Preview & deduplication engine (`web/src/lib/inbox.ts`, `crates/tui/src/inbox.rs`):** 120/180-char first-sentence extraction, boilerplate stripping, title-body deduplication + unit tests.
3. **Web UI progressive disclosure & tight layout (`web/src/pages/InboxPage.tsx`, `web/src/styles/inbox.css`):** compact `To read`/`Earlier` cards, 1-line informational clamp, 2-line `Needs you` clamp, **Details** disclosure for full body + `RunFeedbackBar` + unit/component tests and E2E verification.
