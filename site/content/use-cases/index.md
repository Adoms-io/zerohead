---
title: Use cases
description: Practical ways founders and engineers run AI agents locally with zerohead, from solo founder setups and parallel Git worktrees to mobile approvals and bounded budgets.
seo:
  title: Use cases for local AI agent companies · zerohead
---

zerohead runs as a single local server on your computer (Linux `x86_64`, Apple Silicon macOS, or Windows 10/11 `x64`) and drives the agent CLIs you already use. Each guide below walks through a concrete setup using shipped `v0.17.1` features, along with its real boundaries and limits.

## Guides

- **[Solo founders](/use-cases/solo-founders)** — Run a small team of agents for engineering, research, and operations from one computer, with git-backed memory, reusable Company Skills, and starter templates.
- **[Coding teams with Git worktrees](/use-cases/coding-teams-with-git-worktrees)** — Isolate parallel coding tasks on per-task branches and folders, review unified diffs before merging, and add optional Docker or SSH sandboxes when you need stronger isolation.
- **[Phone and Telegram approvals](/use-cases/phone-and-telegram-approvals)** — Check running agents, approve risky actions, answer questions, and drop quick tasks from your phone through end-to-end encrypted zerohead Connect or a single-owner Chat bridge.
- **[Budget-safe agent runs](/use-cases/budget-safe-agent-runs)** — Keep subscription windows and API spend strictly bounded with finite non-retrying runs, fail-closed monthly budgets, per-call connector approvals, and automatic fallback models.

## Comparing architectures

If you are still deciding whether a local control plane fits your workflow, read our architectural comparisons:

- [Local control plane vs. cloud-hosted agent platforms](/compare/local-control-plane-vs-cloud-agent-platforms)
- [Zerohead vs. raw terminal tabs and cron scripts](/compare/zerohead-vs-terminal-tabs-and-cron-scripts)

Ready to try it locally? Start with the [Install guide](/docs/get-started/install).
