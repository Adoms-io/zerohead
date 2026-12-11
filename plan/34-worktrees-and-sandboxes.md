# 34. Per-task Git worktrees and optional sandboxes

Status: built 2026-12-11 (API level 34 on branch `feature/34-worktrees-and-sandboxes`, company migration `0029_task_worktrees.sql`). Builds on the runner and scheduler (`crates/runner`, `crates/engine/src/scheduler.rs`), delivery architecture (`plan/03`), cross-platform support (`plan/19`), and the redrawn task page (`plan/24`).

## 1. Why

Today, every run on a project starts directly in `project.path` (`Engine::brief` in `crates/engine/src/scheduler.rs`):

- **Parallel agents collide.** Two agents working on two tasks in the same repo edit the same files, fight over git branches and `.git/index.lock`, and commit each other's partial changes.
- **Agent edits mix with the owner's checkout.** If the owner is editing locally in the same repo, an agent run can overwrite or commit the owner's uncommitted work, and unfinished edits from Task #12 leak into Task #13.
- **Reviewing and landing code is manual.** The task page shows what the agent said (`plan/24`), not the actual diff on its branch, and there is no one-click way to merge, open a PR, or cleanly discard a task's changes.
- **Untrusted or unattended runs have no isolation seam.** `Project.environment` already exists in `crates/core/src/model.rs` (currently only `"local"`), and `plan/03` plans per-project execution environments, but `crates/runner` has no driver boundary separating *which agent CLI runs* from *where it runs*.

This plan splits into two clean phases:

- **Phase 1:** Automatic per-task Git worktrees, with diff review and Merge / Open PR / Discard controls right on the task page. Works natively with zero extra dependencies beyond `git`.
- **Phase 2:** An optional `EnvironmentDriver` seam in `crates/runner` for Docker/container sandboxes and remote SSH workspaces, keeping zerohead's single-binary, local-first install untouched.

---

## 2. Phase 1 — Automatic per-task Git worktrees

### 2.1 Configuration (`in_place` vs `worktree`)

Add `WorkspaceMode` (`in_place` | `worktree`) with a simple override chain:

1. **Task** (`tasks.workspace_mode`, optional; locked once a worktree is created)
2. **Agent** (`agents.workspace_mode`, optional; e.g. a read-only auditor can stay `in_place`)
3. **Project** (`projects.workspace_mode`, plus `projects.base_branch` — optional, auto-detected from `origin/HEAD` or current default branch when omitted)
4. **Company** (`CompanySettings.default_workspace_mode`, default `worktree` for newly created git projects)

Rules:

- **No surprise changes on upgrade:** existing projects migrate with `workspace_mode = 'in_place'` so existing setups keep working unchanged until the owner flips them to **Worktree**.
- **New projects:** when the owner adds a project folder that is a git repository, the UI defaults to **Worktree** and shows the detected base branch. Non-git folders stay `in_place` (setting `worktree` on a non-git folder is refused with plain words: *"This folder is not a git repository, so it cannot use per-task worktrees."*).
- **No silent downgrade:** if a project is configured for `worktree` and its `.git` directory is missing or corrupt when a run starts, the run fails cleanly before starting the agent rather than silently running `in_place`.
- **Tasks without a project** keep using `<company dir>/agents/<agent-id>` as today.

### 2.2 Directory layout and branch naming

Worktrees live inside the company's own folder (`plan/04`), keeping every company self-contained:

```text
<data dir>/companies/<company-id>/
  company.sqlite
  memory/
  agents/<agent-id>/
  worktrees/<task-id>/
```

- **Branch name:** `zerohead/<task-slug>-<short-id>`
  - `<task-slug>`: task title lowercased to ASCII `[a-z0-9-]`, repeated dashes collapsed, trimmed to 32 chars (falls back to `task-<number>`).
  - `<short-id>`: first 8 lowercase characters of `task.id` (unique across tasks, avoids case-insensitive ref collisions on macOS/Windows).
  - Validated with `git check-ref-format --branch` before creation.
- **Base commit:** created via `git worktree add -b <branch> <worktree-path> <base-ref>` from the project's `base_branch` commit (never copying dirty uncommitted files from the owner's main checkout). The exact resolved `base_branch` and `base_commit` SHA are stored on the worktree record.

### 2.3 Data model (company migration `0027_task_worktrees.sql`)

```sql
ALTER TABLE projects ADD COLUMN workspace_mode TEXT NOT NULL DEFAULT 'in_place';
ALTER TABLE projects ADD COLUMN base_branch TEXT;
ALTER TABLE agents ADD COLUMN workspace_mode TEXT;
ALTER TABLE tasks ADD COLUMN workspace_mode TEXT;
ALTER TABLE runs ADD COLUMN worktree_branch TEXT;

CREATE TABLE task_worktrees (
    task_id       TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    project_id    TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    path          TEXT NOT NULL,
    branch        TEXT NOT NULL,
    base_branch   TEXT NOT NULL,
    base_commit   TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'active', -- active | merged | discarded | missing
    pr_url        TEXT,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    cleaned_at    INTEGER
);
```

### 2.4 Lifecycle and reuse across runs

- **Prepared in `Engine::launch`, not `Engine::plan`:** `plan()` runs synchronously under `tick_lock` (`crates/engine/src/scheduler.rs`). Creating a worktree runs inside `spawn_blocking` in `launch()`, *before* `start_adapter` and *before* `mark_started`, so:
  - A slow `git worktree add` never stalls planning for other companies or tasks.
  - A failed worktree setup fails cleanly with zero spend and never records `started_at` or an estimated charge.
- **Per-project git mutex:** `Engine` holds a `HashMap<ProjectId, Arc<Mutex<()>>>` serializing `git worktree add`, `remove`, `prune`, and `merge` calls against the same repo so two tasks starting in the same tick never race on `.git/index.lock` or `.git/worktrees/`.
- **Reused across all runs of a task:** follow-up owner comments, approval resumes, manual `run_now`, and re-assignments all reuse `<company dir>/worktrees/<task-id>` and its branch, preserving commits and uncommitted progress. Because `tasks.checkout_run_id` already ensures at most one active run per task, two runs never touch the same worktree concurrently.
- **Self-healing if the folder vanished:** if `task_worktrees` is `active` and the branch still exists in the repo, but the folder was removed outside zerohead, zerohead runs `git worktree prune` and re-attaches `git worktree add <path> <branch>` before starting the run.
- **Prompt framing (`crates/engine/src/prompt.rs`):** when a run uses a worktree, `## Your task` adds two plain lines:
  > Workspace: isolated git worktree on branch `zerohead/<slug>-<id>` (from `<base_branch>`). Commit your changes on this branch; do not check out `<base_branch>` or force-push.

### 2.5 Safe cleanup and retention

**Invariant: zerohead never deletes uncommitted files or unmerged commits without explicit owner confirmation.**

Before removing any worktree, zerohead inspects:
1. `git status --porcelain` (tracked modifications and untracked files), and
2. `git rev-list --count <base_branch>..<branch>` (commits not reachable from `base_branch`).

Retention rules (run during a periodic daily sweep, never interrupting an active run):

| Worktree state | Automatic cleanup |
|---|---|
| Task `done` or `cancelled`, `status = 'merged'`, clean working tree | Worktree directory removed automatically (immediately after Merge if the owner leaves "Clean up worktree" ticked, else after 24 hours). |
| Task `done` or `cancelled`, zero unmerged commits, clean working tree | Worktree directory and empty branch removed after 24 hours. |
| Task `done` or `cancelled`, **dirty files or unmerged commits remain** | **Never auto-deleted.** Kept for 30 days; after 30 days, marked stale and surfaced as one `to_read` Inbox notice (*"3 finished tasks still have unmerged worktrees"*) so the owner can merge or explicitly discard them. |
| Project deleted | Refuses or warns if active dirty/unmerged worktrees remain; owner confirms before removing folders. |

---

## 3. Task page diff and branch actions

Fits into the redrawn task page (`plan/24`) as a **Changes** section beside the answer and history map, and as a `d` Diff view in the terminal UI.

### 3.1 Diff and status view (`tasks.worktree_diff`)

Read-only RPC returning:

- `branch`, `base_branch`, `base_commit`, `ahead`, `behind`, `pr_url`, `status`, `path`
- `dirty_count` (modified + untracked files)
- `files`: list of `{ path, status: A|M|D|R, insertions, deletions, binary, untracked }` (capped at 200 files)
- `patch`: unified diff against `base_commit` (plus working-tree changes clearly separated), capped at 512 KiB per response with per-file lazy fetch (`tasks.worktree_file_diff { task_id, path }`) so large lockfiles never freeze the browser or bloat Connect relay traffic.

### 3.2 Owner actions

All actions run on explicit owner press and **never wake or start an agent** unless the owner explicitly comments or presses Run.

1. **Merge into `<base>` (`tasks.worktree_merge`)**
   - Strategies: **Squash & merge** (recommended default; commit message prefilled with `Task #<n>: <title>`), **Merge commit (`--no-ff`)**, or **Fast-forward only**.
   - **Pre-flight checks (fail closed, never clobber):**
     - Refuses if the task's worktree has uncommitted changes (tells the owner how many files are dirty).
     - Refuses if the owner's main checkout at `project.path` has uncommitted changes or is currently on a different branch than `base_branch` (or performs a clean merge check with `git merge-tree --write-tree` when Git ≥ 2.38 and updates `<base>` only when safe).
     - On merge conflict: aborts cleanly without leaving conflict markers in `project.path` and returns the list of conflicting file paths (offering a one-click **"Ask `<agent>` to rebase onto `<base>`"** comment/wakeup if the owner chooses).
   - On success: marks `task_worktrees.status = 'merged'`, records `task.worktree_merged` activity, and removes the worktree folder + local branch if "Clean up worktree" is ticked (default on).
2. **Open PR (`tasks.worktree_open_pr`)**
   - Pushes `zerohead/<slug>-<id>` to `origin` (`GIT_TERMINAL_PROMPT=0` so it never hangs; uses the owner's configured git credentials/SSH agent).
   - Creates the PR using `gh pr create` when `gh` is installed and authenticated (capturing and storing `pr_url`), or returns the host's compare URL (`https://github.com/<org>/<repo>/compare/<base>...<branch>`) for one-click opening in the browser.
   - Never runs automatically when a run finishes — only when the owner clicks **Open PR**.
3. **Discard worktree (`tasks.worktree_discard { force: bool }`)**
   - With `force: false`, returns `{ dirty_files, unmerged_commits }` when work would be lost so the UI shows `ConfirmSheet` (*"Discard 3 uncommitted files and 2 unmerged commits on `zerohead/fix-auth-a1b2c3d4`?"*).
   - With `force: true` (or when clean and merged), removes the worktree folder, prunes git metadata, deletes the local branch, and sets `status = 'discarded'`.
4. **Copy path / branch:** one-click copy of `<worktree-path>` and `zerohead/<slug>-<id>` so the owner can open an editor or test locally.

---

## 4. Phase 2 — Optional sandboxes (`EnvironmentDriver`)

Phase 2 builds the execution-environment boundary promised in `plan/03` ("Where agents run") while keeping zerohead a single binary that needs neither Docker nor SSH to install or run.

### 4.1 The `EnvironmentDriver` seam (`crates/runner`)

Today each adapter in `crates/runner` (`ClaudeCode`, `Codex`, `Opencode`, `Cursor`, `Pi`, `Process`) builds a `tokio::process::Command` and hands it directly to `process::start`.

Refactor the launch boundary into two clean halves:

1. **`AgentAdapter`** builds a platform-neutral **`ExecPlan`**:
   - `program`, `args`, `env`, `stdin_prompt`, `cwd`
   - `private_files`: per-run secret files (e.g. `mcp.json`, `session.json` from `mcp_file.rs`)
   - `timeout`, `secrets` (for output redaction), and the adapter's stream `Parser`
2. **`EnvironmentDriver`** executes an `ExecPlan` and returns a `RunHandle` plus an opaque **`RuntimeHandle`** for crash recovery:

```rust
#[async_trait]
pub trait EnvironmentDriver: Send + Sync {
    fn kind(&self) -> EnvironmentKind; // Local | Docker | Ssh
    async fn check(&self) -> Result<(), RunnerError>;
    async fn prepare_workspace(&self, ctx: &WorkspaceCtx) -> Result<PreparedWorkspace, RunnerError>;
    async fn start(&self, plan: ExecPlan, workspace: &PreparedWorkspace) -> Result<RunHandle, RunnerError>;
    async fn sync_back(&self, workspace: &PreparedWorkspace) -> Result<(), RunnerError>;
    async fn kill_orphaned(&self, handle: &str) -> Result<bool, RunnerError>;
}
```

- **`LocalDriver`** (default): identical to today's `platform::command` + `process_wrap` + `ProcessStartedAt` crash recovery. Zero added latency or dependencies.
- **`DockerDriver`** (optional): drives the installed `docker` (or `podman`) CLI — no Docker daemon SDK compiled into zerohead.
- **`SshDriver`** (optional): drives the system `ssh` client (`BatchMode=yes`, `ServerAliveInterval=30`, `ExitOnForwardFailure=yes`) against a user-configured host and remote repo path.
- (`WslDriver` on Windows plugs into the same trait later without touching any adapter.)

### 4.2 Container isolation (`DockerDriver`)

- **Project environment config** (`projects.environment = 'docker'`, `projects.environment_config` JSON):
  - `image`: e.g. `zerohead-agent:latest` or any user image containing the agent CLI and toolchain.
  - `network`: `"bridge"` (default, needed for LLM API calls) or `"none"` (for local-model / offline runs).
  - `memory_mb` (default 4096), `cpus` (default 2.0), `pids_limit` (default 256).
  - `extra_mounts`: optional explicit read-only mounts (never `~/.ssh`, `~/.aws`, or `$HOME` by default).
- **Hardening flags always applied:**
  - `--rm --init --read-only --tmpfs /tmp:rw,noexec,nosuid,size=512m`
  - `--cap-drop=ALL --security-opt=no-new-privileges`
  - `--user <uid>:<gid>` (non-root)
  - `--env-file <private 0600 file>` (removed as soon as the container starts; secrets never appear in `docker run` args)
  - Labels: `--label zerohead.run_id=<run-id>` and `--label zerohead.company_id=<company-id>`
- **Solving the git worktree `.git` pointer problem inside containers:**
  - A host git worktree's `.git` file points to `<project.path>/.git/worktrees/<task-id>`. Mounting the parent repo's `.git` writable inside an untrusted container would let the agent tamper with host git hooks (`.git/hooks`), git config, or other branches.
  - **Clean solution:** for containerized runs on a worktree, `DockerDriver::prepare_workspace` creates a lightweight isolated repo copy (e.g. `git clone --no-hardlinks --branch <branch> <host-worktree> <container-workspace>`) mounted at `/workspace`. When the run ends, `sync_back` fetches new commits from `<container-workspace>` back onto the host task branch (and copies any uncommitted patch if the run ended dirty) without ever exposing host `.git/hooks` or `.git/config` to the container.
- **Orphan recovery:** `DockerDriver` emits `RunEvent::Started` with the container ID (stored in `run_processes` with `kind = 'docker'`), so `Engine::recover()` kills orphaned containers via `docker rm -f <container-id>` after a server crash, matching `kill_process_tree`.
- **Optional low-trust policy:** `CompanySettings.low_trust_requires_sandbox: bool` (default `false` so existing installs are unaffected; when `true`, a `Low`-trust agent assigned to a `local` project stays held with a clear reason until moved to a `docker` or `ssh` project).

### 4.3 MCP reachability and security across boundaries

Today zerohead serves `/mcp` on `127.0.0.1:<port>` (`crates/server/src/lib.rs`) authenticated by a per-run random bearer token (`new_token()`), revoked the instant `finish()` removes the `ActiveRun`. A container's `127.0.0.1` cannot reach the host's `127.0.0.1`, and binding the whole zerohead server to `0.0.0.0` would expose the web app and RPCs to the LAN.

**Secure MCP bridge design:**

1. **Dedicated MCP-only listener (started lazily only when a `Docker` run starts):**
   - Serves **only** `/mcp` — never `/`, `/ws`, `/api`, or pairing routes.
   - Still enforces the existing per-run 256-bit bearer token (`ActiveRun.token`), scoped strictly to that single run's agent and revoked immediately on run end or cancellation.
   - **macOS & Windows (Docker Desktop / OrbStack):** binds `127.0.0.1:<ephemeral-mcp-port>`, reached from inside the container as `http://host.docker.internal:<ephemeral-mcp-port>/mcp`.
   - **Linux (Docker Engine):** inspects the Docker bridge gateway IP (e.g. `172.17.0.1` via `docker network inspect bridge`), binds `<bridge-ip>:<ephemeral-mcp-port>` (never `0.0.0.0`), and passes `--add-host=host.docker.internal:host-gateway` to `docker run`.
   - Private MCP config (`mcp.json`) is bind-mounted read-only into the container at `/run/zerohead/mcp.json` and unlinked on drop.
2. **Remote SSH workspaces (`SshDriver`):**
   - Uses SSH reverse loopback forwarding: `ssh -R 127.0.0.1:0:127.0.0.1:<mcp-port> ...` (parsing the dynamically allocated remote port).
   - The remote agent reaches `http://127.0.0.1:<remote-port>/mcp` with the same per-run bearer token. Nothing binds publicly on either machine, and the tunnel closes automatically when the SSH process exits.
3. **`ZEROHEAD_BIN` inside containers / SSH:**
   - Unless the container image or remote host provides `zerohead` (or the owner enables bind-mounting a matching Linux static binary read-only), `ZEROHEAD_BIN` is omitted and `prompt.rs` omits `CLI_NOTE` (just as it already does for `AdapterKind::Http`), relying on native MCP over HTTP.

## 5. Cross-platform nuances (Linux, macOS, Windows)

Following `plan/03` and `plan/19`:

| Concern | Handling |
|---|---|
| **Windows path prefixes** | Pass every worktree path through `platform::plain_path` (strip `\\?\`) before handing it to `git`, agent CLIs, or Docker `-v`. Never construct paths with string concatenation. |
| **Windows long paths** | Pass `-c core.longpaths=true` to `git worktree add` on Windows so deep trees (e.g. `node_modules`) do not fail checkout. |
| **Windows file locks on cleanup** | Wrap `git worktree remove` and directory deletion in a short retry loop (5 tries, 150–500 ms backoff) to ride out Defender/indexer or closing child handles (`plan/03`). |
| **Line endings (`.gitattributes`)** | Unlike `crates/memory` (which forces `core.autocrlf=false`), project worktrees **never** override `core.autocrlf` so diffs respect the repository's own line-ending configuration. |
| **Git isolation vs credentials** | Always set `GIT_TERMINAL_PROMPT=0` and `LC_ALL=C` so git never hangs on interactive prompts. Keep user git config (`user.name`, `user.email`, credential helpers, `SSH_AUTH_SOCK`) for merges and `Open PR` pushes, falling back to `zerohead` author identity only if unset. |
| **Case-insensitive filesystems** | On macOS and Windows, branch slugs are strictly lowercase ASCII + `<short-id>` to prevent ref collisions (`zerohead/fix-a` vs `zerohead/Fix-A`). |
| **Container runtime detection** | Check `docker info` (respecting `DOCKER_HOST` and current context) so Docker Desktop, OrbStack, Colima, and native Linux Docker Engine all work without hardcoded socket paths. |

## 6. Protocol, UI, and docs

### Protocol (new API levels: Phase 1 `WORKTREES_API_LEVEL`, Phase 2 `ENVIRONMENTS_API_LEVEL`)

- `projects.create` / `projects.update`: add `workspace_mode?`, `base_branch?`, and (Phase 2) `environment`, `environment_config?`.
- `projects.inspect_git { path }` → `{ is_git_repo, default_branch?, dirty? }` (used by the New Project form to default `workspace_mode` and prefill `base_branch`).
- `agents.update`, `tasks.create`, `tasks.update`: optional `workspace_mode?`.
- `tasks.worktree_diff { company_id, task_id }` and `tasks.worktree_file_diff { company_id, task_id, path }`.
- `tasks.worktree_merge { company_id, task_id, strategy, commit_message?, cleanup? }`.
- `tasks.worktree_open_pr { company_id, task_id, title?, body?, draft? }`.
- `tasks.worktree_discard { company_id, task_id, force }`.
- `environments.check { kind, config }` (Phase 2: verifies `docker` or `ssh` reachability before saving).
- Events: `task.worktree_updated { task_id, worktree }`.

### Web app and Terminal UI

- **Project settings:** Workspace mode (**Worktree** / **In place**), Base branch, and (Phase 2) Environment (**This computer** / **Docker container** / **SSH machine**) with a **Test connection** check.
- **Task page (`plan/24`):** branch pill (`zerohead/fix-auth-a1b2c3d4 · +42 -11`), expandable **Changes** diff view, and **Merge into `main`**, **Open PR**, **Discard**, and **Copy path** buttons.
- **Terminal UI (`crates/tui`):** branch badge on the task header, `d` to view the file list and unified diff, `M` to merge (with confirmation), and `X` to discard (with dirty/unmerged warning).
- **Site docs (`site/`):** new pages for **Worktrees** (how branches, merging, and cleanup work) and **Sandboxes** (Docker and SSH setup, security model, and why neither is required).

## 7. Safety, privacy, and spending safety

- **No clobbering:** merges refuse when the task worktree or main checkout is dirty; conflicts abort cleanly; unmerged/dirty worktrees are never auto-deleted.
- **No silent pushes or wakes:** viewing diffs, merging, opening a PR, discarding a worktree, or running the cleanup sweep never starts, wakes, or retries any agent run.
- **Container boundary:** the MCP bridge listener never exposes the zerohead UI/API, binds only to loopback or the Docker bridge IP (never `0.0.0.0`), and uses single-run bearer tokens revoked on run exit. Host `.git/hooks` are never mounted into containers.
- **Local-first:** zerohead's binary, install scripts, and default local projects require zero container runtime or cloud service.

## 8. Open decisions (with recommendations)

1. **Default workspace mode for newly created git projects:** `worktree` (**Recommended** — prevents parallel agent collisions out of the box, while existing projects migrate as `in_place`), or `in_place` until the owner opts in.
2. **Default merge strategy:** **Squash & merge** (**Recommended** — one clean commit per task referencing `Task #<n>`), with Merge commit and Fast-forward available in the dropdown.
3. **Unmerged worktree retention:** never auto-delete; keep 30 days then flag in Inbox (**Recommended** — zero risk of losing agent work), or auto-delete after 30 days.
4. **Docker git workspace mechanism:** isolated clone synced back to the host task branch on finish (**Recommended** — blocks `.git/hooks` escape completely), or bind-mounting the host `.git` directory.
5. **Low-trust sandbox enforcement:** opt-in `low_trust_requires_sandbox` toggle defaulting to off (**Recommended** — preserves zero-Docker installs), or required by default whenever Docker is detected.

## 9. Milestones

### Phase 1 — Per-task Git worktrees

1. **Worktree manager (`crates/engine/src/worktrees.rs`):** git detection, branch slugging, per-project mutex, `prepare`, `reuse`, `diff`, `file_diff`, `merge` (clean conflict abort), `open_pr`, and safe `discard` with Windows `plain_path`, `core.longpaths`, and delete retries. Full integration tests with temporary git repos (including parallel runs on two tasks in one repo).
2. **Store and scheduler wiring (`crates/store`, `crates/engine`):** migration `0027_task_worktrees.sql`, `Engine::launch` workspace preparation before `mark_started`, prompt branch notice, periodic safe cleanup sweep, and 30-day stale-worktree Inbox notice.
3. **Server RPCs and events (`crates/server`):** `projects.inspect_git`, `tasks.worktree_*` RPCs, `task.worktree_updated` event, and `WORKTREES_API_LEVEL`.
4. **Web app and Terminal UI:** Project workspace settings, Task page Changes/Diff section with Merge / Open PR / Discard controls and `ConfirmSheet`, TUI diff/merge/discard views, and Worktrees docs page.

### Phase 2 — Optional sandboxes (`EnvironmentDriver`)

5. **`EnvironmentDriver` refactor (`crates/runner`):** extract `ExecPlan` and `LocalDriver` so all 7 existing adapters run through `LocalDriver` with all existing runner tests green and zero behavior change.
6. **MCP bridge listener (`crates/server`):** lazy MCP-only listener scoped to loopback / Docker bridge IP with per-run token auth and revocation tests.
7. **`DockerDriver` (`crates/runner`):** isolated worktree clone + `sync_back`, hardened container flags, container ID orphan recovery in `Engine::recover()`, and tests against a stand-in `docker` program (plus opt-in real-Docker smoke test).
8. **`SshDriver`, policy, UI, and docs:** `ssh -R` reverse-forwarded MCP, `environments.check`, optional `low_trust_requires_sandbox` hold, Web/TUI environment settings, and Sandboxes docs page.
