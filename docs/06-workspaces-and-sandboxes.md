# 06 — Execution Environments, Sandboxes & Workspaces

This document covers where agents run (Local, SSH, Sandbox, and Plugin environments), how custom sandbox images are captured, all 10 pluggable sandbox providers, isolated Git worktrees, per-subtask workspace isolation, S3 encrypted remote workspaces for ephemeral servers, the terminal-workspace reaper with encrypted restore points, and managed runtime preview services.

---

## 1. Execution Environments

Enabled via `Settings -> Experimental -> Enable Environments` (management restricted to board operators / instance admins).

### 1.1 Environment Drivers
| Driver | How It Runs | Key Capabilities & Constraints |
|---|---|---|
| **`local`** | Direct on the Paperclip server host (default) | Zero setup; cannot be deleted on hosted instances; cannot run `low_trust_review` managed tasks. |
| **`ssh`** | Remote host over SSH (`host`, `user`, `key`, `remotePath`) | Supports classic adapters (`claude_local`, `codex_local`, `opencode_local`, etc.), Linux preinstalled provider packs (`/opt/paperclip-runner/provider-pack`), AND **Linux controller -> Apple Silicon macOS SSH native OpenCode** (`darwin-arm64` runtime bundle with verified Mach-O Node + OpenCode 1.18.34 staged privately under the remote user's home). |
| **`sandbox`** | Managed VM/container via an installed `sandbox_provider` plugin | Full isolation, reusable leases, custom sandbox images, login PTYs, required for low-trust review & unlinked channel guests. |
| **`plugin`** | Custom environment driver plugin that **hosts Paperclip Runner itself** (`supportsTasks: true`) | Forces Runner-only (no legacy adapters), requires a managed AI connection, plugin owns working directory and optional warm task reuse. |

### 1.2 Environment Selection Precedence
For any run, the intended execution environment resolves in strict order:
1. Operator-picked sandbox for a `low_trust_review` task (mandatory sandbox).
2. Instance-level policy override (**Forced Kubernetes** or **Managed Sandbox Only**).
3. Agent's `defaultEnvironmentId`.
4. Instance default environment.
5. `local` fallback.

If a task tries to reuse an existing workspace created on a **different** environment, Paperclip surfaces an explicit conflict rather than silently switching environments.

### 1.3 Custom Sandbox Images & Interactive Setup Sessions
For sandbox providers advertising `interactive template setup` + `image capture` (exemplar: Daytona):
- **Workflow**: `Environments -> Custom image -> Configure image` spins up a throwaway setup sandbox (~1 hour expiry) and opens a **browser WebSocket terminal** (or SSH fallback).
- Operator installs dependencies, signs in CLIs (or uses Daytona's login PTY: `claude setup-token`, `codex login --device-auth`, `grok login --device-auth`), and clicks **Finished**.
- **States**: `setup_starting -> setup_running -> capturing_template -> template_captured` (auto-promoted to `active`; prior becomes `superseded`) | `cancelled | expired | failed`.
- **Image Lifecycle**: `active | superseded | revoked | failed` with one-click **Rollback**, **Disable**, or **Promote**. Custom/captured images require Runner qualification (`Run test`) before serving native runs (`sandbox_snapshot_qualification_required`).

---

## 2. Sandbox Provider Plugins (All 10 Providers)

Sandbox providers ship as standalone npm plugin packages (`packages/plugins/sandbox-providers/`) implementing `environmentDriver` (`kind: "sandbox_provider"`). API keys are stored as company secrets (with optional host env fallback). Plugins declaring `environment.drivers.register` receive only an allowlist of model-provider keys, never full host env.

| Provider Key | Package | Isolation Substrate | Lease Reuse (`reuseLease`) | Notable Configuration & Security Details |
|---|---|---|---|---|
| **`boxd`** | `@paperclipai/plugin-boxd` | Isolated microVM (`*.boxd.sh`) | **Suspend / Resume** with disk, RAM, and live processes intact | `vcpu` 1/2/4/8 (4–32 GB RAM) XOR `snapshot`; Ubuntu 24.04 + Node 24/git/Docker/Claude/Codex/OpenCode; `timeoutMs=3600000`; suspend failure deletes VM; mid-run cancel stops VM. |
| **`daytona`** | `@paperclipai/plugin-daytona` | Daytona sandbox (image XOR snapshot) | **Stop / Start** gated by fingerprint sentinel `.paperclip-runtime/reusable-sandbox-lease.json` | Quota-safe defaults: `autoStopInterval=15m` (always `>= 5m` past warm idle window), `autoArchive=60m`, `autoDelete=7d`; `cpu=4`, `memory=4GiB`, `disk=10GiB`, `gpu`; `runnerLifecycleMode` + `runnerIdleTimeoutMs=300000`; supports **interactive login PTY** (`supportsLoginPty`). |
| **`cloudflare`** | `@paperclipai/plugin-cloudflare-sandbox` | Cloudflare Sandbox container behind HTTPS Bridge Worker | Requires `keepAlive: true` + `sessionStrategy: "named"` | `bridgeBaseUrl` (HTTPS) + `bridgeAuthToken`; `standard-2` container; 15 s SSE keepalives; non-streaming bridge commands prevent dropped trailing chunks. |
| **`kubernetes`** | `@paperclipai/plugin-kubernetes` | Per-company K8s namespace (`paperclip-<slug>`) + hardened pods / Kata Firecracker microVMs | Release deletes Sandbox CR / Job | Two backends: `sandbox-cr` (`kubernetes-sigs/agent-sandbox` v1alpha1, multi-exec, tar-over-exec sync `<= 8 GiB` with `realpath` + `/proc/self/fd` confinement) or `job` (`batch/v1` one-shot). Pod Security Standard `restricted`, non-root `uid 1000`, drop ALL caps, `readOnlyRootFilesystem`, `seccomp RuntimeDefault`, `kata-fc` optional. **Deny-all NetworkPolicy** + **task-scoped egress grants** (`executionWorkspaceSettings.networkEgress {allowFqdns, allowCidrs}` -> per-run `pc-<ulid>-egress`, Cilium for true FQDN enforcement). |
| **`e2b`** | `@paperclipai/plugin-e2b-sandbox` | E2B Firecracker sandbox | Fresh / template-based | `template`, `apiKey` (`E2B_API_KEY`), `timeoutMs`. |
| **`modal`** | `@paperclipai/plugin-modal` | Modal container sandbox | No native pause (`reuseLease` bills until `sandboxTimeoutMs` / `idleTimeoutMs`) | `appName`, `image`, `tokenId`/`tokenSecret`, `sandboxTimeoutMs` (`<= 24 h`). |
| **`createos`** | `@paperclipai/plugin-createos` | CreateOS sandbox | **Pause / Resume** | `apiUrl`, `shape` (`s-1vcpu-1gb`, `s-2vcpu-4gb`), `rootfs`, `region`, live `incrementalSessionOutput`, per-command `timeoutMs=300000`. |
| **`exe-dev`** | `@paperclipai/plugin-exe-dev` | exe.dev VM (HTTPS API + direct SSH to `*.exe.xyz`) | Fresh VM per run (or `exe.dev cp` from `sourceVm`) | API token + SSH private key secret; 30 s `/exec` cap; requires Node `>= 24.11`. |
| **`novita`** | `@paperclipai/plugin-novita-sandbox` | Novita Agent Sandbox | **Pause / Resume** + `autoPause` | `domain`, `template`, `secure=true`, `requestedCwd=/home/user/paperclip-workspace`. |
| **`fake-plugin`** | `@paperclipai/plugin-fake-sandbox` | Local temp directory | Test double | Private integration/acceptance testing fixture. |

### Crash-Safe Sandbox Lease Ownership
1. **Pre-Create Intent Ledger (`sandbox_creation_operations`)**: Paperclip records ownership metadata and creation intent *before* asking the cloud provider to spin up a VM — so a server crash mid-API-call can never leave an untracked, forever-billing orphan sandbox.
2. **Creation Cleanup Errors**: Drivers throw `PluginEnvironmentCreationCleanupError` carrying `accountFingerprint` and `paperclip-*` labels (`<= 16` labels) so startup sweeps cleanly destroy leaked allocations.
3. **Export-Fenced Teardown**: A sandbox holding a prepared/unsynced workspace cannot be destroyed until workspace export/snapshot completes or fails into explicit retention (`stop_and_retain` preserves files for operator recovery).

---

## 3. Project Workspaces vs. Execution Workspaces

### 3.1 Workspace Hierarchy & Modes
- **Project Workspace (`project_workspaces`)**: Baseline repository URL, local folder, or workspace-storage plugin location, base ref (`origin/main`), default runtime services, and provision/teardown commands.
  - Projects with **multiple repositories** materialize secondary repos under `.paperclip-repositories/<name>` as **Git worktrees of one shared clone per project+repo** (saving massive disk & clone time).
  - @-mentioned projects attach read/write copies under `.paperclip-repositories/<repo>-<hash>` (max 10 per run).
- **Execution Workspace (`execution_workspaces`)**: Durable per-task working copy provisioned automatically on first pickup and kept across heartbeats until closed/reaped:

| Mode | Behavior |
|---|---|
| **Isolated (New Git Worktree)** | Creates a fresh Git worktree on a new branch (e.g., `PAP-946-workspace`) off `baseRef`, runs `provisionCommand` (auto-runs `scripts/provision-worktree.sh` if present). |
| **Reuse Existing** | Allows **unrelated (non-ancestor)** tasks to share an active branch/workspace/services. |
| **Project Primary / Shared** | All runs share the project's single checkout folder. Concurrency controlled by `Auto` (parallel local/SSH, serialized in cloud sandboxes), `Serialize` (displays `"Waiting for workspace"`), or `Allow`. |
| **Task Directory (No-Repo)** | Tasks with no project/repo receive a persistent isolated folder under `<instance>/isolated-workspaces/<company>/<task>`. |

### 3.2 Mandatory Per-Subtask Workspace Isolation (`v2026.1117.0`)
- **Every child task gets its own execution workspace** on every creation path (UI, API, `create_task`, chat proposals, plugins).
- `inheritExecutionWorkspaceFromIssueId` copies **only** the project and workspace *strategy* (mode, base ref, branch template, provision/teardown commands, environment) — **never** the parent's checkout, branch, or uncommitted files.
- Any request passing an ancestor's `executionWorkspaceId` is automatically stripped; subtasks communicate changes via Git push/merge rather than racing on the parent's working tree.

### 3.3 Workspace Realization & Confinement
Environment drivers declare one of two realization modes:
- **`copy` mode**: Control plane syncs isolated workspace into sandbox -> agent edits -> control plane copies changes back (or captures S3 snapshot). **Fail-loud write guard** (Linux): any writable sandbox path outside the synced tree without an outbound restore mapping blocks launch so work is never silently discarded.
- **`in_place` mode**: Environment holds the authoritative files (`PAPERCLIP_WORKSPACE_AUTHORITATIVE_ROOT`); no copy-back step.
- **OS-Backed SQLite Merge Locks (`v2026.1012.0+`)**: Restore and agent-file collection locks use kernel-released SQLite locks under `<instance>/locks/directory-merge/*.lock.sqlite`, preventing stale lock directories after crashes.

---

## 4. Remote Task Workspaces (Encrypted S3 Snapshots for Ephemeral Servers)

Enables **stateless / volume-free web servers** (Docker, Kubernetes, Fly.io) where a server container can be destroyed and replaced without losing task files:

- **Auto-Enrollment Prerequisites**: External `DATABASE_URL` + `storage.provider = s3` + stable `PAPERCLIP_SECRETS_MASTER_KEY` + native Runner on sandbox + empty folder or remote-only Git repo (no workspace-storage plugin). `PAPERCLIP_EPHEMERAL_SERVER=true` enforces this globally.
- **Snapshot Pipeline**:
  1. Workspace files + Git checkout/index/unpushed commits (linked worktrees normalized into standalone Git storage; excluding runtime transport files, untracked `node_modules`, and Python `pyvenv.cfg` venvs) are archived.
  2. Encrypted via **worker-thread authenticated streaming crypto** (`file-crypto-pool.ts`, `<= 2` jobs, 1 MiB buffers).
  3. Uploaded via S3 multipart (`<= 4` concurrent parts, per-part `Content-MD5`) with full hash+size verification before committing `execution_workspace_snapshots` + writer epoch in PostgreSQL.
- **Timing**: Baseline saved at prepare; post-run snapshot committed *before* releasing persistence obligation at finalization.
- **Recovery & UI**:
  - Replacement server reconnects to the live sandbox OR restores the latest committed S3 snapshot into a brand-new sandbox without the old host.
  - Files panel explicitly labels **Live workspace** vs **Saved copy** (+ timestamp).
  - Unreferenced superseded snapshots retain a **7-day grace window** before deletion (requires `s3:ListBucketVersions` + `s3:DeleteObjectVersion`).
  - Local-to-remote migration CLI: `server/scripts/migrate-remote-workspaces.ts --dry-run | --apply`.

---

## 5. Terminal-Workspace Reaper, Compaction & Encrypted Restore Points

Automatically reclaims disk space once a task tree is terminal — while **never** touching any workspace with an open task, active/queued run, running runtime service, or pending recovery:

```mermaid
flowchart LR
    DONE["Task Tree Terminal (All tasks done/cancelled, no live runs/services)"]
    COMP["+1 Hour: Compaction (Delete gitignored node_modules, dist, build, .next, .turbo, target, coverage)"]
    ARCH["+1 Day: Reaper Archive (If clean & merged/delivered — proves HEAD ancestor or exact merged PR on GitHub)"]
    EXP["+24h Opt-In: Git Expiration (Save rebuild recipe if commit fetchable from upstream)"]
    RP["+3d Terminal / +7d Idle: Encrypted Restore Point (Save uncommitted, untracked, unpushed commits; exclude .env*; per-point wrapped key; 90d retention)"]
    REOPEN["On Task Reopen: Rebuild at saved commit + apply restore point (or fresh branch + expiry notice)"]

    DONE --> COMP --> ARCH --> EXP --> RP --> REOPEN
```

### Key Safety Proofs Before Destructive Cleanup
- **Delivery Proof**: Before removing a branch/worktree, the reaper verifies via GitHub (using the project's explicit background GitHub authorization, never borrowing a task's identity) that the exact recorded `HEAD` is either an ancestor of the destination branch OR matches a merged PR's final `HEAD` (handling squash merges accurately!).
- **Encrypted Restore Points (`PAPERCLIP_GIT_RESTORE_POINTS_ENABLED=true`)**: Encrypts staged/unstaged/untracked changes + unpushed commits + nested repo states with a per-point key wrapped by `PAPERCLIP_SECRETS_MASTER_KEY` (90-day retention). Explicitly skips `.env`/`.env.*`, submodules, LFS, unresolved conflicts, or trees exceeding limits (`20k` files / `64 MiB` single file / `256 MiB` total).

---

## 6. Managed Runtime Services & Tailscale HTTPS Previews

- Each project/execution workspace can define background **services** (dev servers, local DBs, watchers) and one-shot **jobs** (migrations, test suites) under `workspaceRuntime.commands`.
- Services are **manually controlled** (Start/Stop/Restart in the Services tab — never blindly started on every heartbeat) and prevent the reaper from cleaning up their worktree while running.
- **Opt-In Tailnet HTTPS Previews**: Configuring `expose: { type: "tailscale_https", hostname: "auto", publicPort: "same", failurePolicy: "fail_closed" }` asks the host's least-privilege **Tailscale HTTPS Broker** over Unix socket to publish `https://<node>.<tailnet>.ts.net:<port>` with automatic TLS verification (`Provisioning HTTPS -> HTTPS ready | HTTPS unavailable | HTTPS cleanup pending` — never downgrades to plain HTTP).
