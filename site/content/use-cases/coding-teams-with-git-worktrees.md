---
title: Coding teams with Git worktrees
description: Run parallel coding agents on isolated Git branches and worktrees, inspect unified diffs, merge or open pull requests cleanly, and isolate projects in Docker or SSH sandboxes.
seo:
  title: Parallel AI coding agents with Git worktrees · zerohead
---

Running two coding agents in the same working directory breaks quickly: untracked files collide, half-finished edits bleed across branches, and your own editor state gets overwritten mid-task.

zerohead solves this with first-class per-task **[Git worktrees](/docs/using-zerohead/worktrees)** and optional **Docker** or **SSH** project sandboxes, built directly into the task lifecycle in both the web app and terminal UI (`zerohead tui`).

## One branch and worktree per task

Newly added Git projects default to **Worktree** mode (existing projects keep **In place** until you switch them, and you can override workspace mode per agent or per task).

When an agent starts work on a Worktree-mode task:

1. **Isolated checkout:** Before the first run begins, zerohead creates `<company dir>/worktrees/<task-id>` on a dedicated branch named `zerohead/<task-slug>-<short-id>` off the project's base branch.
2. **State persists across rounds:** Follow-up comments, approval resumes, and manual re-runs reuse the same worktree and branch so the agent keeps its commits and in-progress edits.
3. **Fail-closed Git checks:** If a project is configured for **Worktree** mode and its `.git` directory is missing or unreadable, zerohead stops the run cleanly before starting the agent rather than silently falling back to running in place.

## Review diffs, merge, or open pull requests from the task page

Every task with a worktree displays a **Worktree** bar showing its branch name, commits ahead/behind the base branch, and uncommitted file count:

- **Unified diff viewer:** Expand **Changes** and inspect file-by-file unified diffs in the web app (without freezing the browser on large lockfiles), or press `d` in the terminal UI.
- **Clean merges:** Choose **Squash & merge** (default, prefilled with `Task #<n>: <title>`), **Merge commit**, or **Fast-forward only**. zerohead verifies that both the worktree and your main checkout are clean before merging, and aborts cleanly with the conflicting file list if a conflict occurs.
- **Open PR:** Push the task branch to `origin` and open a pull request when the GitHub CLI is installed and signed in, or get a direct compare link for your Git host.
- **Open in your editor:** Copy the branch name or local worktree path in one click if you want to inspect or finish a change locally.
- **Safe cleanup:** Merged or empty clean worktrees on finished tasks are cleaned up automatically after 24 hours (or immediately on merge). Worktrees with uncommitted files or unmerged commits are **never** deleted without your explicit confirmation — they are kept for 30 days and surfaced as a single Inbox notice.

## Add Docker or SSH sandboxes when you need process isolation

By default, zerohead adds **no OS sandbox** around agent processes on any platform — agents run with your local user permissions (on Windows specifically, Claude Code also has no built-in sandbox and requires Git for Windows).

When you want stronger filesystem, network, or process boundaries on a repository, edit the project under **More → Projects** and select an execution sandbox:

- **Docker container:** Runs each agent invocation inside a locked-down container with a read-only root filesystem, dropped Linux capabilities, and CPU, memory, and process limits. Each run works on an isolated copy of the task branch and syncs commits and edits back when the run finishes. Local repository hooks and Git configuration are never mounted into the container, and zerohead exposes only its tool endpoint with a single-run token.
- **SSH machine:** Runs the agent non-interactively on a remote host over SSH with reverse local port forwarding so the remote agent reaches zerohead's tool endpoint without opening any public inbound port.

Use **Test connection** on the project form before saving, and optionally enable **Require a Docker or SSH sandbox for low-trust agents** in **Settings → Worktrees and sandboxes** to hold low-trust agents on local-only projects.

## Pair worktrees with org structure and fallback models

For an engineering team of agents (for example, a tech lead delegating independent bug fixes or features to specialist builders):

- **Bounded concurrency:** By default, zerohead runs up to `2` runs at once across the server (`ZEROHEAD_MAX_RUNS`), `12` runs per agent per rolling hour (`ZEROHEAD_RUNS_PER_HOUR`), and stops any run after `30` minutes (`ZEROHEAD_RUN_TIMEOUT_S`).
- **Adapter choice:** [Claude Code](/docs/agents/claude-code) and [Antigravity](/docs/agents/antigravity) are the most actively tested adapters; [Codex](/docs/agents/codex), [OpenCode](/docs/agents/opencode), [Cursor](/docs/agents/cursor), and [Pi](/docs/agents/pi) are built in (less tested), alongside [Scripts and HTTP](/docs/agents/scripts-and-http).
- **Rate-limit continuity:** Configure [Fallback models](/docs/using-zerohead/fallback-models) so a coding run switches to a backup harness or model when a subscription window fills or hits a transient HTTP 429/529 limit — without ever retrying a coding or test failure in a loop.

## Next steps

- [Worktrees and sandboxes documentation](/docs/using-zerohead/worktrees)
- [Tasks and runs](/docs/using-zerohead/tasks-and-runs)
- [Zerohead vs. raw terminal tabs and cron scripts](/compare/zerohead-vs-terminal-tabs-and-cron-scripts)
- [Install zerohead](/docs/get-started/install)
