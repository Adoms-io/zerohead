# 37. Display changelog and release notes on updating

Status: proposed (not built). Builds on `plan/10` (auto-update, signed releases, `crates/update`, `update_state`, `UpdatesCard.tsx`, `UpdateNotice.tsx`, `crates/tui/src/updates.rs`) and `plan/07` (`SafeMarkdown`, plain-text non-amber update UI).

## 1. Why

Today zerohead tells the owner **that** an update exists (`0.15.0 is available.`) or **that** an update finished (`Updated to 0.15.0 on 11 Dec.`), but never **what changed**:

- **Before updating:** An owner in `notify` mode—or looking at Settings → Updates—sees only a version number. Without knowing what bug fixes, features, or breaking changes are inside, they either hesitate to press **Update now** or have to leave the app to look up GitHub.
- **After updating:** An owner in `auto` mode wakes up to a new version with no summary of what landed while they were away.
- **Why not fetch GitHub Releases from the client?** zerohead's privacy and trust model (`plan/10` §2–§3, `PRODUCT.md`) forbids unverified third-party network calls from user machines. Every byte an updater acts on must come from `https://zerohead.app/download` and be verified by zerohead's Ed25519 release key.

This plan adds **signed, tamper-proof release notes** to the existing release pipeline and displays them cleanly before and after updating across the web app, TUI, and CLI.

---

## 2. Where release notes live & how they stay signed

### 2.1 Authoring (`CHANGELOG.md`)

Release notes are authored in a root `CHANGELOG.md` using standard versioned sections:

```markdown
## [0.15.0] - 2026-12-11
### Added
- ...
### Fixed
- ...
```

At release time, a new script `scripts/release-notes.sh <version> <out_dir>` reads `CHANGELOG.md` and produces two files:

1. `releases/<version>/notes.json` — a JSON array of up to the **10 most recent releases** up to and including `<version>`, in reverse chronological order:
   ```json
   [
     {
       "version": "0.15.0",
       "date": "2026-12-11",
       "notes": "### Added\n- ...\n### Fixed\n- ..."
     },
     {
       "version": "0.14.0",
       "date": "2026-12-09",
       "notes": "..."
     }
   ]
   ```
   - **Fallback when `CHANGELOG.md` lacks `<version>`:** `scripts/release-notes.sh` falls back to git commit subjects since the previous `v*` tag (excluding merge commits) so a release never ships with empty notes.
   - **Hard size caps:** Each version's `notes` string is capped at **16 KiB** (and 200 lines); the entire `notes.json` file is capped at **64 KiB**. Anything beyond the cap is truncated cleanly at a line boundary with a trailing `…` line.
2. `notes-current.md` — the single `<version>` section, used by the `notes` job in `.github/workflows/release.yml` when creating the GitHub Release so GitHub and in-app notes stay identical.

### 2.2 Why a separate `.signed` file (backwards compatibility)

`crates/update/src/statement.rs` parses `zerohead-<version>-<platform>.tar.gz.signed` with a **strict 7-line match**:

```rust
let [head, key, platform, version, file, sha256, signature] = lines.as_slice() else {
    return None;
};
```

Adding a `notes_sha256=` line to the archive `.signed` file would cause every already-installed zerohead binary (`0.2.0` through current) to reject the new release as `"not signed by zerohead"`.

Therefore, **archive `.signed` statements stay untouched**. Instead, `scripts/release-sign.sh` produces one platform-independent signed statement per release:

```text
releases/<version>/notes.json.signed

zerohead release notes
key=<first 16 lowercase hex characters of the SHA-256 of the public key>
version=<version>
file=notes.json
sha256=<the notes.json SHA-256>
signature=<base64 of the Ed25519 signature of every line above, newlines included>
```

- Signed by the exact same `RELEASE_SIGNING_KEY` in the `sign` job (`environment: release`).
- `scripts/release-upload.sh` uploads `releases/<version>/notes.json` and `releases/<version>/notes.json.signed` as **immutable** objects (`max-age=31536000, immutable`) before `latest/<platform>`.
- `site/worker/download.js` serves `.json` with `content-type: application/json; charset=utf-8` (and `.signed` as `text/plain; charset=utf-8`, already supported).

### 2.3 Multi-version jumps

Because `releases/<version>/notes.json` bundles up to the last 10 versions in one immutable, signed file:

- When a computer running `0.12.0` checks and finds `0.15.0`, `crates/update` fetches `releases/0.15.0/notes.json.signed` and `releases/0.15.0/notes.json` in a single request pair, verifies the Ed25519 signature and SHA-256, and filters entries to `running < entry.version <= target` (`0.15.0`, `0.14.0`, `0.13.0`).
- No mutable index file is needed in R2, and no N-request loop per intermediate version is needed.
- If a computer jumps more than 10 versions, it displays the latest 10 and appends a quiet note: `"Earlier releases omitted."`

---

## 3. Where the changelog is shown

All update UI remains **plain text, no amber** (`DESIGN.md`: amber is only for what needs the owner's action now; updates never need the owner).

### 3.1 Before updating

1. **Web app — `UpdateNotice.tsx`** (notify mode top bar):
   - Keeps the calm single-line bar: `"zerohead 0.15.0 is available."`
   - When `available_notes` is non-empty, adds a quiet `"What's new"` button next to `Update` that expands an inline panel below the bar (or opens a lightweight sheet) rendering the filtered versions via `SafeMarkdown`. Never auto-expanded so the top bar stays compact.
2. **Web app — Settings → Updates (`UpdatesCard.tsx`)**:
   - When `available_notes` is non-empty, renders a collapsible `"What's new in 0.15.0"` (or `"What's new in 0.13.0–0.15.0"`) disclosure directly beneath the state line, plus a compact scrollable notes preview inside an `"Update now"` confirmation sheet (or inline above the button when expanded) so the owner can review changes right before applying.
3. **TUI — Settings → Updates (`crates/tui/src/updates.rs`, `settings_ui.rs`)**:
   - Adds `[n] What's new` when `available_notes` is present, opening a scrollable plain-text popup (control characters stripped via `clean()`, wrapped with `wrap_plain`).
   - Also shows a brief truncated preview inside the existing `Update now` confirmation overlay (`Overlay::ConfirmUpdate`).
4. **CLI — `zerohead update --check` & `zerohead update`**:
   - `--check` prints the verified notes (plain text, sanitized) below `"0.15.0 is available."` when present.
   - `zerohead update` prints the notes before applying (or before handing off to the running server).

### 3.2 After updating ("What's new in 0.x.y")

#### Tradeoff: Dismissible banner vs. Inbox item

| Option | Pros | Cons |
|---|---|---|
| **A. Dismissible per-version banner (Home + Settings → Updates)** | Matches `update_state`'s scope (`instance.sqlite`, install-wide). Never touches `company.sqlite`, never repeats across multiple companies, and never triggers pushes or wakes. | Adds one quiet banner to Home until dismissed. |
| **B. Quiet non-pushing Inbox item (`plan/29`)** | Unified "to read" feed on Inbox. | Blurs host maintenance with company/agent work; `inbox_items` lives in `company.sqlite`, so a multi-company owner would see duplicate items in every company. |

**Recommendation: Option A.** Store `seen_notes_version` in `instance.sqlite` (`update_state`) so dismissing `"What's new in 0.15.0"` on one client (web or TUI) dismisses it for the whole install.

- **Home:** After a successful update (`phase` is `done` or `idle` with `installed_notes` present and `seen_notes_version != running`), Home shows one quiet, dismissible card/banner: `"Updated to 0.15.0 — What's new"` with an expand toggle and a `×` dismiss button (`update.dismiss_notes`).
- **Settings → Updates:** Keeps a `"What's new in 0.15.0"` disclosure link for the currently running version even after the Home banner is dismissed.
- **Remote sessions (`Session::remote`):** Can view `available_notes` and `installed_notes` read-only. Calling `update.dismiss_notes` from a remote session follows `plan/10` §6 (`ON_THE_COMPUTER` refusal, or web falls back to `localStorage` dismissal for that browser so remote users can still close the banner).

---

## 4. Safety & privacy invariants

1. **Ed25519 signature required:** `notes.json` is never parsed or stored until `notes.json.signed` verifies against `keys::BUILT_IN`, `version` matches the target release, and `sha256` matches `notes.json`.
2. **Graceful fallback (never blocks updates):** If `notes.json` or `notes.json.signed` returns `404` (e.g., older releases before this plan), or if `notes.json` fails signature/size checks, `Updater::check` **still returns `Outcome::Available(Release)`** with `notes: None`! Release notes are strictly informational; a missing or malformed `notes.json` logs a warning and omits the notes rather than blocking security or bugfix updates.
3. **Strict limits:**
   - `notes.json.signed`: max **4 KiB** (`Tuning::max_small`), timeout 30s.
   - `notes.json`: max **64 KiB** (`Tuning::max_notes`), timeout 30s, redirects not followed.
   - Per-release `notes`: max **16 KiB** and **200 lines**.
4. **Rendering safety:**
   - **Web:** Rendered exclusively through `SafeMarkdown` (`web/src/components/memory/SafeMarkdown.tsx`), which strips raw HTML, sanitizes link schemes via `safeExternalUrl`, and blocks `<img>` external fetches.
   - **TUI & CLI:** Stripped of ANSI escape sequences and control characters (`clean()` in `crates/tui/src/memory_ui.rs`) before wrapping/printing.
5. **Privacy:** Zero new domains or third-party APIs. Fetched from `https://zerohead.app/download/releases/<version>/notes.json(.signed)` with `User-Agent: zerohead` only.
6. **Spending safety:** Fetching, reading, or dismissing release notes never creates a wakeup, starts a run, holds runs, or touches budgets.

---

## 5. Data model & protocol (`API_LEVEL = 33`)

### 5.1 `crates/update`

- New `NotesStatement` parser in `crates/update/src/statement.rs` for `zerohead release notes`.
- `ReleaseNoteEntry { pub version: String, pub date: Option<String>, pub notes: String }`.
- `Release` gains `notes: Vec<ReleaseNoteEntry>` (empty when `404` or unverified).
- `Updater::check` fetches `notes.json.signed` and `notes.json` only after the archive `.signed` statement verifies, filters entries to `self.current < entry.version <= release.version`, and enforces the 16 KiB / 64 KiB caps.

### 5.2 `crates/store` (`instance` migration `0016_update_changelog.sql`)

```sql
ALTER TABLE update_state ADD COLUMN available_notes TEXT;
ALTER TABLE update_state ADD COLUMN installed_notes TEXT;
ALTER TABLE update_state ADD COLUMN seen_notes_version TEXT;
```

- When `record_outcome` records an `Available` release, it writes `available_notes` (JSON of `Vec<ReleaseNoteEntry>`, or `NULL` if empty). When `UpToDate` or cleared, `available_notes` is set to `NULL`.
- When an update completes (`trial` → `done` or `finish.rs` writes `done`), `installed_notes` is populated from `available_notes` (filtered to `previous_version < v <= new_version`) and `available_notes` is cleared.
- `dismiss_notes(version)` sets `seen_notes_version = version`.

### 5.3 `crates/core` & `crates/server`

- `crates/core/src/connect.rs`: bump `API_LEVEL` from `32` to `33`.
- `crates/core/src/update.rs`:
  ```rust
  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
  #[ts(export, optional_fields)]
  pub struct ReleaseNoteEntry {
      pub version: String,
      pub date: Option<String>,
      pub notes: String,
  }
  ```
  Add optional fields to `UpdateStatus`:
  - `available_notes: Option<Vec<ReleaseNoteEntry>>`
  - `installed_notes: Option<Vec<ReleaseNoteEntry>>`
  - `whats_new_unseen: Option<bool>` (true when `installed_notes` is non-empty and `seen_notes_version.as_deref() != Some(&running)`)
- New RPC method: `update.dismiss_notes` (`{ version: String }`) → returns `UpdateStatus` and broadcasts `update.changed`.
- Client gating: `UPDATE_NOTES_API_LEVEL = 35` in `web/src/api/serverInfo.ts` and `crates/tui/src/updates.rs`. Older servers (< 35) omit the fields and clients hide `"What's new"`.

> **Built:** Implemented end-to-end on branch `feature/37-update-changelog` at `API_LEVEL = 35` with instance migration `crates/store/migrations/instance/0017_update_changelog.sql` (following Plan 31 at level 33 and Plan 32 at level 34 / `0016_adapter_cooldowns.sql`). In the TUI Settings -> Updates and Home screens, the **What's new** shortcut is `[w]` (instead of `[n]`) because `[n]` is already bound to `UpdateMode::Notify` in Settings -> Updates and `New task` on Home; `[x]` dismisses the post-update banner.

---

## 6. Milestones

| | What | Checked by |
|---|---|---|
| M1 | **Release pipeline & signing**: `CHANGELOG.md` template, `scripts/release-notes.sh` (with 16 KiB / 64 KiB caps and git-log fallback), `scripts/release-sign.sh` (`notes.json.signed`), `scripts/release-upload.sh` (immutable upload), `site/worker/download.js` (`.json` content type), `.github/workflows/release.yml` (`notes` job reuses extracted notes). | `scripts/test-release-upload.sh` covering `notes.json` + `.signed`; `release-sign.sh` test verified with `openssl`; `actionlint`. |
| M2 | **`crates/update`**: `NotesStatement` parser, `Updater::check` fetching & verifying `notes.json(.signed)`, multi-version filtering (`current < v <= target`), size caps, graceful `404` and bad-signature fallbacks. | Unit tests with loopback server and runtime Ed25519 key: valid multi-version jump, `404` fallback, tampered `notes.json`, bad signature, oversized body. |
| M3 | **Store, core & server (`API_LEVEL = 33`)**: `instance/0016_update_changelog.sql`, `ReleaseNoteEntry` & `UpdateStatus` fields, `available_notes` → `installed_notes` promotion on update completion, `update.dismiss_notes` RPC, remote refusal rule. | Store migration & round-trip tests; server RPC tests for `update.status` and `update.dismiss_notes`; e2e gate. |
| M4 | **Web UI**: `UPDATE_NOTES_API_LEVEL = 33`, `UpdateNotice.tsx` `"What's new"` toggle, `UpdatesCard.tsx` pre-update & post-update disclosures, Home dismissible `"Updated to … — What's new"` banner, `SafeMarkdown` rendering, `localStorage` fallback for remote sessions. | Web unit tests (`updates.test.ts`, component tests with hostile Markdown proving `SafeMarkdown` sanitization); both themes and 360 px. |
| M5 | **TUI & CLI**: `crates/tui/src/updates.rs` & `settings_ui.rs` (`[n] What's new` scrollable popup with `clean()`, `ConfirmUpdate` preview, Home post-update banner & dismiss); `crates/cli/src/update.rs` (`--check` and `update` printing sanitized notes). | TUI snapshot tests at 80×24 and 120×40; CLI unit tests with loopback server. |
| M6 | **Docs**: Update the site's Updates docs page (`site/content/`) to mention signed release notes and `CHANGELOG.md` in the releasing section. | `pnpm --dir site check` and link check. |

---

## 7. Open decisions (with recommended defaults)

1. **Should `CHANGELOG.md` be required on release, or allow git-log fallback?**
   - *Recommended default:* **Allow git-log fallback** in `scripts/release-notes.sh` (with a CI warning if `## [<version>]` is missing), so an urgent patch release is never blocked on formatting.
2. **Where should the post-update "What's new" banner appear?**
   - *Recommended default:* **Home (dismissible per-version via `instance.sqlite`) + Settings → Updates (persistent disclosure for the running version)**, and **not** in Inbox (`plan/29`), keeping host updates separate from company/agent work.
3. **Should `update.dismiss_notes` be allowed from remote sessions (`Session::remote`)?**
   - *Recommended default:* **Keep all `update.*` mutations local-only** (`ON_THE_COMPUTER`, matching `plan/10` §6), and let remote web/TUI sessions dismiss the banner locally in `localStorage` / session state.
4. **How many past versions should `notes.json` bundle for multi-version jumps?**
   - *Recommended default:* **Up to 10 versions** (64 KiB total cap, 16 KiB per version), which covers months of releases in one immutable, signed fetch.
