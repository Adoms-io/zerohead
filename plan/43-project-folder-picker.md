# 43. Project folder picker

Status: Proposed (`API_LEVEL = 43`, zero SQLite migrations). Builds on the design system (`plan/07`, `design/tokens.css`, `web/src/components/Sheet.tsx`), per-task Git worktrees (`plan/34`, `projects.inspect_git`), Company Skills folder linking (`plan/33`, `SkillsPage.tsx`), and the remote-session security boundary (`plan/05` §9).

---

## 1. Why

Today, creating or editing a project in **More → Projects** (`web/src/pages/ProjectsPage.tsx` and TUI `Screen::Projects` in `crates/tui/src/team.rs`) asks the owner to type or paste a raw absolute filesystem path:

- **Typing OS paths by hand is error-prone.** A missing leading `/`, a wrong drive letter, or a typo in a nested repo directory only fails later when checking Git or starting an agent run.
- **Browser `<input type="file" webkitdirectory>` cannot solve this.** For privacy and sandboxing, web browsers never expose real absolute OS paths from `webkitdirectory` (they only expose relative paths under the selected folder name, and cannot select an empty directory at all).
- **zerohead knows extra context per folder.** Seeing whether a directory is already a Git repository before clicking into it—or creating a new project folder right when starting a project—turns project setup into two taps instead of opening a terminal to `pwd` and copy-paste.

### Architecture decision: server-backed in-app picker vs. native OS dialog

| Option | How it works | Tradeoffs |
|---|---|---|
| **A. In-app `FolderPickerSheet` backed by local-only `fs.*` RPCs** | Server lists directories on the host (`fs.list_dirs`) and can create a folder (`fs.create_dir`). Browser renders a responsive `Sheet` with breadcrumbs, search, Git pills, and keyboard navigation. | Works identically on Linux (headless, SSH, WSL2 without X11/Wayland, `systemd --user`), macOS, and Windows (including Session 0 services). Zero external binaries, never hangs on a modal GUI subprocess, works over LAN (`--bind`), works on phones, and surfaces Git repo indicators inline. |
| **B. Native OS dialog (`fs.pick_dir` via `osascript` / PowerShell `FolderBrowserDialog` / `zenity` / `kdialog`)** | Server spawns an OS GUI picker process and reads stdout. | Fails in Windows Session 0 background services (`zerohead service install`), headless Linux / `systemd --user` without `DISPLAY`/`WAYLAND_DISPLAY`, and `--bind` LAN sessions where the browser is on another device. Triggers alarming macOS TCC/Finder automation prompts, pops behind the browser window, and cannot show zerohead Git badges or recent project parents. |
| **C. Hybrid (in-app sheet + optional `fs.pick_dir` button)** | Probes host for `osascript`/`zenity`/PowerShell and adds a second button. | Adds platform-specific subprocess probing, timeout/focus bugs, and extra failure modes when Option A already solves browsing, creating, and selecting cleanly everywhere. |

**Decision: Option A.** Implement a reusable, server-backed `FolderPickerSheet` using local-only `fs.list_dirs` and `fs.create_dir` RPCs. Keep the existing manual path `<Input>` as a secondary fallback in the UI (and the primary input when connected remotely over zerohead Connect or to an older server `< API_LEVEL 43`).

---

## 2. Security, privacy, and spending invariants

1. **Strict local-only boundary (`remote == false`):**
   - `fs.list_dirs` and `fs.create_dir` MUST NEVER expose the host filesystem over zerohead Connect or a remembered-computer proxy.
   - In `crates/server/src/rpc.rs`, both handlers check `if remote` first and return `Err(RpcError::conflict("Do this on the computer itself.").into())`, matching `projects.inspect_git`, `skills.scan`, `skills.import`, `skills.sources.*`, and `environments.check`.
   - In the web app, `ProjectsPage.tsx` currently checks `typeof __ZEROHEAD_HOSTED__ !== "undefined" && __ZEROHEAD_HOSTED__`, which misses `isRemote` (switching to another remembered computer from a local web session). Update `ProjectsPage.tsx` to use `const { hosted, isRemote } = useApi(); const localOnlyBlocked = hosted || isRemote;` (matching `SkillsPage.tsx`), so remote sessions never render local-only browse/inspect buttons.
2. **Bounded, non-recursive I/O:**
   - `fs.list_dirs` reads **one directory level only**—never recursive walks—so symlink cycles cannot loop.
   - Symlinks are checked via `fs::metadata` (`is_dir()`): symlinks to directories are traversable; broken/dangling symlinks are skipped silently without failing the request.
   - Unreadable child entries (`PermissionDenied`, transient disappearance) are skipped gracefully; only an unreadable or non-existent target `path` returns an `RpcError`.
   - Results are capped at **500 entries** (`MAX_ENTRIES = 500`), sorted deterministically, with `truncated: true` when more entries matched.
   - `has_children` uses a bounded single-level probe (at most **256** `DirEntry::file_type()` checks per child directory) so slow mounts or massive flat folders never stall the request.
   - `is_git_repo` is a single `entry_path.join(".git").exists()` metadata check—never spawning 500 `git` subprocesses. Full `projects.inspect_git` still runs once after the user picks a folder.
3. **Zero agent / budget impact:** browsing or creating folders never wakes an agent, creates a task, or reads/writes `company.sqlite` or `instance.sqlite`.
4. **No `unsafe` code:** `[workspace.lints.rust] unsafe_code = "deny"` remains strictly enforced (e.g., Windows drive discovery uses safe `std::fs` checks rather than Win32 FFI).

---

## 3. Protocol & backend (`API_LEVEL = 43`, zero migrations)

### 3.1 `crates/core`

- **Version gate (`crates/core/src/connect.rs`):** bump `API_LEVEL` to **`43`** (Plans 41 and 42 take `41` and `42`). Zero SQLite migrations in `crates/store`.
- **New types module (`crates/core/src/fs.rs`, re-exported in `crates/core/src/lib.rs`, deriving `TS` with `#[ts(export)]`):**

```rust
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsDirEntry {
    pub name: String,
    pub path: String,
    pub is_git_repo: bool,
    pub has_children: bool,
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsListDirsParams {
    /// Absolute directory path to list. When omitted or blank, starts in the user's home folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// Include dotfiles / hidden OS folders (default false).
    #[serde(default)]
    pub show_hidden: bool,
    /// Optional case-insensitive substring filter applied before the 500-entry cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsListDirsResult {
    pub current: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent: Option<String>,
    pub home: String,
    pub roots: Vec<String>,
    pub current_is_git_repo: bool,
    pub entries: Vec<FsDirEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsCreateDirParams {
    pub parent: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsCreateDirResult {
    pub entry: FsDirEntry,
}
```

- **RPC registry (`crates/core/src/rpc.rs`):**
  - Append `"fs.list_dirs"` and `"fs.create_dir"` to `METHODS` (`+2` methods).
  - Add `fs_list_dirs: MethodDef<FsListDirsParams, FsListDirsResult>` and `fs_create_dir: MethodDef<FsCreateDirParams, FsCreateDirResult>` to `Methods`.
  - Run `cargo test -p zerohead-core` to regenerate `web/src/api/generated/`.

### 3.2 `crates/server` (`crates/server/src/fs.rs` + `crates/server/src/rpc.rs`)

Both methods run inside `rpc::dispatch`, which `ws.rs` executes inside `ws::blocking` (`tokio::task::spawn_blocking`), keeping blocking filesystem calls off async worker threads.

#### Path resolution & cross-platform rules

1. **Home directory (`resolve_home_dir`):**
   - Prefer `etcetera::base_strategy::choose_native_strategy().map(|s| s.home_dir().to_path_buf())` / `std::env::home_dir()`.
   - Normalize it; if unset or not an existing directory, fall back to the first existing root (`/` on Unix, `C:\` or first enumerated drive on Windows).
2. **Target path resolution (`fs.list_dirs`):**
   - If `params.path` is `None` or `trim().is_empty()`, use `home`.
   - Otherwise require `Path::new(trimmed).is_absolute()`, rejecting relative paths with `RpcError::invalid("path must be an absolute folder path")`.
   - Verify the target exists (`RpcError::invalid("That folder does not exist.")`) and is a directory (`RpcError::invalid("That path is not a folder.")`).
3. **Path normalization (`normalize_display_path`):**
   - On Windows, strip verbatim prefixes if `canonicalize` or user input produces them: `\\?\UNC\server\share` → `\\server\share`, `\\?\C:\foo` → `C:\foo`.
   - Preserve the trailing separator on filesystem roots (`/` on POSIX, `C:\` on Windows—never emit bare `C:`, which is drive-relative on Windows) and strip redundant trailing separators on non-root paths (`/home/jawad/code`, `C:\Users\jawad`).
4. **Roots & `parent`:**
   - **POSIX (`#[cfg(unix)]`):** `roots = vec!["/".to_owned()]`. `parent` is `None` when `current == "/"`, otherwise `Path::parent()`.
   - **Windows (`#[cfg(windows)]`):** enumerate drive letters `A..=Z` in pure safe Rust by probing `Path::new(&format!("{letter}:\\")).is_dir()` (or `symlink_metadata().is_ok()`), collecting existing roots like `["C:\\", "D:\\"]`. If `current` sits on a UNC share (`\\server\share\...`) or a root not yet in `roots`, ensure `current`'s anchor root is included. `parent` is `None` when `Path::new(&current).parent().is_none()` (i.e. at `C:\` or `\\server\share`).
5. **Hidden entries, filtering, sorting, and caps:**
   - Hidden rule: entry name starts with `.` on all platforms, **plus** on Windows (`#[cfg(windows)]`) `FILE_ATTRIBUTE_HIDDEN (0x2)` or `FILE_ATTRIBUTE_SYSTEM (0x4)` via `std::os::windows::fs::MetadataExt::file_attributes()`.
   - Skip entries where `!show_hidden && is_hidden`.
   - If `query` is `Some(q)` with non-empty `q.trim()`, keep only entries whose `name.to_ascii_lowercase().contains(&q_lower)`.
   - Sort deterministically by `(name.to_ascii_lowercase(), name)`.
   - Set `truncated = entries.len() > 500`, then `entries.truncate(500)`.
   - Compute `is_git_repo` (`entry_path.join(".git").exists()`) and `has_children` (bounded `read_dir` probe up to 256 items) only on the final `<= 500` entries (or before truncation if lightweight—wait: computing `is_git_repo` and `has_children` *after* sorting & truncating to 500 avoids wasted syscalls on entries that are discarded!).
   - Also compute `current_is_git_repo = current_path.join(".git").exists()`.

#### `fs.create_dir` validation

- `parent` must be non-empty, absolute, and an existing directory.
- Trim `name`. Reject:
  - empty string, `.`, or `..`
  - any `/` or `\` character
  - any NUL (`\0`) or control character (`c.is_control()`)
  - reserved Windows filename characters (`<`, `>`, `:`, `"`, `|`, `?`, `*`) and reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, case-insensitive, with or without extension) on Windows (or uniformly for portability)
- Call `std::fs::create_dir(&target)` (never `create_dir_all`, so missing parents are never silently created).
- Map `ErrorKind::AlreadyExists` → `RpcError::conflict("A folder with that name already exists.")`; `ErrorKind::PermissionDenied` → `RpcError::conflict("Permission denied creating a folder here.")`.
- Return `FsCreateDirResult { entry: FsDirEntry { name, path, is_git_repo: false, has_children: false, hidden } }`.

---

## 4. Web UI (`web/`)

### 4.1 API capability & hooks

- **`web/src/api/serverInfo.ts`:**
  - `export const FOLDER_PICKER_API_LEVEL = 43;`
  - `export function hasFolderPicker(server: ServerInfo | null): boolean { return (server?.apiLevel ?? 0) >= FOLDER_PICKER_API_LEVEL; }`
- **`web/src/api/types.ts`:** re-export `FsDirEntry`, `FsListDirsParams`, `FsListDirsResult`, `FsCreateDirParams`, `FsCreateDirResult`.
- **`web/src/api/events.ts` & `web/src/api/hooks.ts`:**
  - `queryKeys.fsListDirs(path, showHidden, query)`
  - `useListDirs(params: FsListDirsParams, enabled: boolean)` (`useQuery` calling `client.rpc("fs.list_dirs", params)`, `retry: false` so non-existent initial paths immediately surface their error or fall back cleanly without a 3x retry delay)
  - `useCreateDir()` (`useMutation` calling `client.rpc("fs.create_dir", params)`, invalidating `["fs-list-dirs"]`)

### 4.2 `Sheet.tsx` & `FolderPickerSheet.tsx`

- **`web/src/components/Sheet.tsx`:**
  - Add optional `size?: "md" | "lg"` (`sm:max-w-lg` for `"md"`, `sm:max-w-xl` for `"lg"`). Default stays `"md"` so every existing sheet is untouched.
- **`web/src/components/FolderPickerSheet.tsx`:**
  - Props:
    - `open: boolean`
    - `onOpenChange: (open: boolean) => void`
    - `initialPath?: string`
    - `title?: string` (default `"Choose a folder"`)
    - `description?: string`
    - `recentPaths?: string[]` (deduplicated quick-jump paths passed by caller)
    - `onSelect: (path: string) => void`
  - **Initial open behavior:**
    - When `open` flips `true`, start browsing at `initialPath` if non-empty and looks absolute (`/^(\/|\\\\|[A-Za-z]:[\\/])/`), otherwise `undefined` (server opens `home`).
    - If `fs.list_dirs` fails for a stale/missing `initialPath` (e.g. editing an old project whose folder moved), show a calm inline notice (*"Could not open that folder — showing Home instead."*) and automatically fall back to `path: undefined` (`home`).
  - **Sections inside `FolderPickerSheet` (`size="lg"`):**
    1. **Quick places strip:** `Home` chip (`data.home`), root/drive chips (`data.roots`, e.g. `C:\`, `D:\` on Windows or `/` on POSIX), and up to 4 unique `recentPaths` chips (formatted compactly with full path in `title`).
    2. **Breadcrumb & Go-to-path bar:**
       - **Up** button (`ArrowUp`, `min-h-11 sm:min-h-9`, disabled when `!data?.parent`).
       - Clickable path segments parsed cross-platform (handling both POSIX `/a/b` and Windows `C:\a\b` / `\\server\share\a`).
       - **"Go to path"** toggle (`Pencil` / `CornerDownLeft`) revealing a compact monospace input where the owner can paste/type `/srv/repos` and press Enter to jump immediately (and close the input).
    3. **Toolbar:**
       - Live search input (`type="search"`, `"Filter folders…"`, resets when navigating into another folder). Filters visible `entries` instantaneously on the client; when `data?.truncated` is `true`, also triggers a debounced (~200 ms) `fs.list_dirs` query with `query` so directories with >500 children stay fully searchable.
       - **Hidden** toggle button (`Eye` / `EyeOff`, `aria-pressed={showHidden}`, default `false`).
       - **New folder** toggle button (`FolderPlus`) revealing an inline `name` input + **Create** / **Cancel** row; on success, immediately navigates into the created folder (`entry.path`) and closes the inline creator.
    4. **Directory list (`role="listbox"` / accessible button list):**
       - Scrollable container (`max-h-72 min-h-48 overflow-y-auto rounded-lg border border-[var(--border)] bg-[var(--bg)]`).
       - Every row is a `<button type="button">` with `min-h-11` (44px touch target), `FolderGit2` (if `is_git_repo`) or `Folder`, folder `name` (`truncate`), a neutral **`Git`** pill (`border border-[var(--border)] bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[11px] text-[var(--text-secondary)]`) when `is_git_repo` is true, and `ChevronRight` when `has_children` is true.
       - **Single click/tap opens the folder** (`navigateTo(entry.path)`), so desktop and mobile touch behave identically in one tap and the owner immediately sees inside the folder before confirming.
       - **Keyboard navigation:** `ArrowDown` / `ArrowUp` moves active highlight, `Enter` / `ArrowRight` opens the highlighted folder, `Backspace` / `ArrowLeft` (when filter is empty and not typing in an input) moves to `parent`, `Cmd/Ctrl+Enter` confirms `"Select this folder"`.
       - Empty states: `"No subfolders here."` or `"No folders match “…”."`.
       - Truncation note when `data.truncated` is true: `"Showing the first 500 folders. Filter to narrow results."`.
    5. **Footer:**
       - Selected path readout (`font-mono text-xs text-[var(--text-secondary)] truncate`, plus neutral `Git repository` pill when `data?.current_is_git_repo`).
       - **Cancel** (`variant="ghost"`) and **"Select this folder"** (`variant="primary"`, calls `onSelect(data.current)` and closes `FolderPickerSheet`).
  - **Radix nested dialog stacking:** `FolderPickerSheet` renders its own `<Sheet>` (`<Dialog.Root>`), which stacks cleanly above `ProjectsPage`'s Create/Edit `<Sheet>` in Radix UI: pressing `Esc` or clicking the backdrop closes only `FolderPickerSheet` and restores focus to the **Browse…** button inside the outer sheet.
  - **Design & CSP constraints (`DESIGN.md`, `AGENTS.md`):** tokens-only CSS (`var(--…)`), no hex colors, no Tailwind palette classes (`text-white`, etc.), no `--water` or `--light` on non-running/non-approval elements, and no inline `style={{ ... }}` attributes (hosted CSP compliance).

### 4.3 `ProjectsPage.tsx`

1. Replace `isRemoteSession` with `const { hosted, isRemote } = useApi(); const localOnlyBlocked = hosted || isRemote;`.
2. Add `const [pickerOpen, setPickerOpen] = useState(false);` and `const pickerSupported = hasFolderPicker(connection.server) && !localOnlyBlocked;`.
3. In the **Working folder** `<Field>`:
   - Render `[ Input (id="project-path") ]` + `[ Browse… (when pickerSupported) ]` + `[ Check folder (when worktreesSupported && !localOnlyBlocked) ]` in a responsive `flex flex-wrap sm:flex-nowrap gap-2` row (`min-h-11` touch targets).
   - Keep `<Input id="project-path" ... />` directly editable as the secondary fallback (and sole path input when `localOnlyBlocked` or `< API_LEVEL 43`).
   - Adjust the field hint when `localOnlyBlocked`: `"Type an absolute path on that computer (folder browsing is only available on the computer itself)."`
4. **On `FolderPickerSheet` selection (`handlePickedFolder(selectedPath)`):**
   - `setPath(selectedPath)`
   - Auto-fill `name` when creating and still blank: if `!editing && !name.trim()`, set `name` to `pathBasename(selectedPath)` (shared helper in `web/src/lib/paths.ts` handling both `/` and `\`, returning `""` for roots like `/` or `C:\`).
   - Immediately call `void handleInspectFolder(selectedPath)` (refactor `handleInspectFolder(targetPath = path)` so it inspects the newly selected path directly rather than reading stale React state!).
5. Compute `recentPaths` from existing `projects`: unique parent directories of `projects.map((p) => pathParent(p.path))`, deduplicated and capped at 4.
6. Leave **Remote folder path** (`id="ssh-remote-path"` when `sandboxMode === "ssh"`) as a plain text input—it points to a directory on the remote SSH machine, not the local zerohead host.

### 4.4 `SkillsPage.tsx` (reusable bonus integration)

- Inside the **Import or link a local skill folder** panel (`!scope.agentId && !localOnlyBlocked`), add a **"Browse…"** button beside the `Local folder path` input when `hasFolderPicker(connection.server) && !localOnlyBlocked`.
- Opening `FolderPickerSheet` starts from `folderPath` (if non-empty) and offers existing project paths as `recentPaths`.
- On `onSelect(selectedPath)`: set `folderPath(selectedPath)`, clear stale `scannedEntries`, and if `sourceName` is empty, derive a clean default name using `pathBasename` / last 2 segments split on `[\\/]+` (fixing the existing `.split("/")` POSIX-only assumption).

---

## 5. Terminal UI (`crates/tui`)

`crates/tui` already has `Screen::Projects` (`crates/tui/src/team.rs`, `team_ui.rs`, `state.rs`) with `ProjectFormDialog` (`Name`, `Working folder`, `Save`, `Cancel`) and `app.computers.is_remote()`.

1. Keep typed path entry as the immediate default in `ProjectFormDialog` so fast terminal keyboard entry never regresses.
2. When `!app.computers.is_remote() && app.server_api_level >= FOLDER_PICKER_API_LEVEL`:
   - Add a `Browse` trigger (`Ctrl+B` from `ProjectFormFocus::Path`, or a `ProjectFormFocus::Browse` button beside `Working folder`).
   - Pressing it opens a `FolderPicker` overlay backed by `fs.list_dirs` and `fs.create_dir` (`crates/tui/src/client.rs`, `browse.rs`):
     - `↑`/`↓` move cursor, `Enter`/`→` open folder, `Backspace`/`←` go to `parent`, `r` cycle `roots`/Home, `h` toggle hidden, `n` create subfolder, `s` select current folder, `Esc` return to `ProjectFormDialog`.
     - Selecting a folder fills `form.path` and auto-fills `form.name` if `!editing && form.name.trim().is_empty()`.
3. When `app.computers.is_remote()` or `app.server_api_level < FOLDER_PICKER_API_LEVEL`, `Browse` stays hidden and `ProjectFormDialog` behaves identically to today.

---

## 6. Verification, tests, and documentation

### Rust (`cargo test --workspace`, `cargo clippy`, `scripts/cross-lint.sh`)

- **`crates/core`:** `cargo test -p zerohead-core` updates `web/src/api/generated/` and validates `METHODS` uniqueness.
- **`crates/server/src/fs.rs` unit tests:**
  - Lists only subdirectories, sorted deterministically; skips files and broken symlinks; follows symlinked directories without looping.
  - `show_hidden = false` hides `.dotfiles` (and Windows `HIDDEN`/`SYSTEM` attributes on Windows); `show_hidden = true` includes them.
  - `query` filters case-insensitively before the 500-entry cap; `truncated = true` when >500 folders match.
  - `is_git_repo` detects both `.git` directory and `.git` worktree file; `current_is_git_repo` reflects current folder.
  - `has_children` detects subdirectories within the 256-entry probe and handles unreadable child folders gracefully.
  - `create_dir` creates a direct child, rejects empty / `.` / `..` / `/` / `\` / NUL / invalid names, and returns `Conflict` if it already exists.
  - Rejects relative paths and non-existent / file paths cleanly.
- **`crates/server/src/rpc.rs` & `crates/server/tests/api.rs`:**
  - Update `every_method_in_the_design_is_implemented` (`METHODS.len()` `+2`, handling `fs.list_dirs` accepting empty `{}` params vs `fs.create_dir` returning `Invalid` on empty `{}`).
  - Add `host_filesystem_picker_rpcs_are_refused_for_remote_sessions` verifying `fs.list_dirs` and `fs.create_dir` fail with `ErrorCode::Conflict` and `"Do this on the computer itself."` when `remote == true`.
- **Cross-platform lint:** run `scripts/cross-lint.sh` to verify `#[cfg(unix)]` / `#[cfg(windows)]` branches compile cleanly.
- **E2E gate:** run `cargo test -p zerohead-server --test e2e`.

### Web (`pnpm --dir web typecheck && pnpm --dir web test`)

- **`web/src/lib/paths.test.ts`:** `pathBasename`, `pathParent`, `splitBreadcrumbs` on POSIX (`/`, `/home/jawad/code`) and Windows (`C:\`, `C:\Users\jawad\code`, `\\server\share\repo`).
- **`web/src/components/FolderPickerSheet.test.tsx`:**
  - Opens at `initialPath` (or `home`), renders entries with `Git` pill, navigates on row click, navigates Up and via breadcrumbs / Quick places, falls back to `home` when `initialPath` fails.
  - Search filter (client-side + debounced server `query` when `truncated: true`), hidden toggle, inline **New folder** (`fs.create_dir`), manual **Go to path**, keyboard navigation (`ArrowDown`, `Enter`, `Backspace`, `Esc`), and `"Select this folder"` callback.
- **`web/src/pages/ProjectsPage.test.tsx` & `web/src/pages/Worktrees.test.tsx`:**
  - Selecting a folder via `FolderPickerSheet` sets `Working folder`, auto-fills `Name` when blank on **New project** (and preserves existing `Name` on **Edit**), and triggers `projects.inspect_git`.
  - **Browse…** button is hidden in hosted Connect mode, in local `isRemote` mode, and when server `< API_LEVEL 43`, while manual path entry remains functional.
- **`web/src/pages/Skills.test.tsx`:** **Browse…** populates `Local folder path` and derives `sourceName` cleanly for both POSIX and Windows paths.
- **Builds & design:** `pnpm --dir design check`, `pnpm --dir web build`, `pnpm --dir web build:hosted`.

### Documentation & `AGENTS.md`

- Update `site/content/docs/1.get-started/3.your-first-task.md`, `site/content/docs/2.using-zerohead/1.companies-and-agents.md`, and `site/content/docs/2.using-zerohead/18.skills.md` to describe browsing for folders (and note that remote Connect sessions type the path manually).
- Update `AGENTS.md` `Status` and `API_LEVEL` summary for level 43 in the implementation PR.

---

## 7. Implementation milestones

1. **Core protocol (`API_LEVEL = 43`):** add `crates/core/src/fs.rs`, wire `fs.list_dirs` / `fs.create_dir` into `crates/core/src/rpc.rs`, bump `API_LEVEL` in `crates/core/src/connect.rs`, and regenerate `web/src/api/generated/`.
2. **Server filesystem handlers:** implement `crates/server/src/fs.rs`, wire into `crates/server/src/rpc.rs` with `remote` gating, and pass Rust unit + `api.rs` + `cross-lint.sh` tests.
3. **Web `FolderPickerSheet` & pages:** add `FOLDER_PICKER_API_LEVEL` / hooks, `Sheet` `size` prop, `web/src/lib/paths.ts`, `FolderPickerSheet.tsx`, wire into `ProjectsPage.tsx` (with `hosted || isRemote` fix) and `SkillsPage.tsx`, and pass Vitest + web builds.
4. **TUI & docs:** add `FolderPicker` overlay to `Screen::Projects` (`crates/tui`), update `site/content/docs/` and `AGENTS.md`, and run full verification (`cargo test --workspace`, `e2e`, `web test`, `site check`).
