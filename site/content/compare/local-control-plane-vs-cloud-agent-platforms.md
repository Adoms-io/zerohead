---
title: Local control plane vs. cloud-hosted agent platforms
description: An honest architectural comparison between running AI agents locally with zerohead and delegating them to a cloud-hosted agent platform.
seo:
  title: Local AI agent control plane vs. cloud agent platforms · zerohead
---

When you move beyond single interactive prompts to running multiple AI agents over days or weeks, the first architectural decision is **where the control plane lives**: on your own computer, or on a vendor's cloud servers.

Both architectures solve real problems and carry real tradeoffs. This page lays out how zerohead's local-first model compares with cloud-hosted agent platforms — including where a cloud platform is the better choice.

## Side-by-side architectural comparison

| Dimension | Local control plane (zerohead) | Cloud-hosted agent platforms |
|---|---|---|
| **Where the server runs** | Single Rust binary on your computer (Linux `x86_64`, Apple Silicon macOS, Windows 10/11 `x64`) | Vendor-managed cloud infrastructure |
| **Data & memory storage** | Local SQLite files and git repositories in your data folder | Vendor cloud database and storage |
| **Model & tool billing** | Uses your existing signed-in agent CLIs (Claude Code, Antigravity, Codex, OpenCode, Cursor, Pi), OpenRouter key, or local scripts/HTTP | Often requires API keys uploaded to vendor servers, platform credit markups, or seat subscriptions |
| **Secrets & credentials** | Sealed locally with a key on your computer; never uploaded to a third-party control plane | Stored in vendor secret managers or OAuth vaults |
| **Access to local repositories** | Direct access to local Git folders, per-task Git worktrees, and local tools; optional Docker or SSH sandboxes | Requires GitHub/cloud repo access and remote build environments |
| **Uptime when laptop sleeps** | Stops when your machine shuts down or logs out (unless hosted on an always-on home/office box or Linux with `loginctl enable-linger`) | Runs 24/7 regardless of whether your computer is on |
| **Phone & remote access** | Optional end-to-end encrypted zerohead Connect relay (`connect.zerohead.app`) or optional Chat bridge (Telegram, Slack, WhatsApp) with zero open ports | Native cloud web dashboard and hosted integrations |
| **Process isolation by default** | No OS sandbox by default (agents run as your user unless you configure Docker/SSH project sandboxes or adapter sandboxes) | Typically runs each task in ephemeral cloud containers/VMs |
| **Multi-user team administration** | Designed for a single owner managing a company of agents | Built for multi-human organizations with SSO, RBAC, and shared billing |

## Where a local control plane fits best

Choose a local control plane like zerohead when:

- **You already pay for CLI subscriptions and local tools.** zerohead drives the command-line agents already installed and signed in on your machine ([Claude Code](/docs/agents/claude-code) and [Antigravity](/docs/agents/antigravity) are the most actively tested; [Codex](/docs/agents/codex), [OpenCode](/docs/agents/opencode), [Cursor](/docs/agents/cursor), and [Pi](/docs/agents/pi) are built in, less tested) instead of asking you to duplicate accounts or pay per-run cloud markup.
- **You want your repos, memory, and keys to stay on your machine.** Company memory is plain Markdown inside a local git repository where every commit is inspectable and reversible, and connector credentials are sealed with a local key that never leaves your computer.
- **You want strict spend boundaries.** zerohead never retries failed runs by itself, checks monthly dollar budgets and subscription windows fail-closed before every run, stops a company if spend cannot be recorded, and lets you gate outside tool calls per call.
- **You want zero-infrastructure portability.** One MIT-licensed binary installs for your user without `sudo`, runs a web app and terminal UI (`zerohead tui`), and exports companies as secret-stripped archives you can import paused-first on another machine.

## Where a cloud-hosted agent platform fits better

A cloud-hosted platform is usually the better fit when:

- **You need guaranteed 24/7 availability without keeping a machine running.** If your only computer is a laptop you close every evening and you rely on overnight webhooks or continuous background jobs, a cloud service stays online without you maintaining a dedicated box.
- **Multiple human teammates need shared access, SSO, and per-person RBAC.** zerohead is built around one owner steering a company of agents (from desktop, terminal, or paired devices), not multi-tenant enterprise user management.
- **You want ephemeral cloud sandboxes without managing Docker or SSH.** zerohead runs agents directly as your local user by default (with optional per-project [Docker or SSH sandboxes](/docs/using-zerohead/worktrees)). If you never want agent processes touching a local machine at all, managed cloud sandboxes remove that local setup step.

## A note on hybrid privacy

Even with a local control plane, opting into external services changes your trust boundary. zerohead makes those boundaries explicit in its [Privacy policy](/privacy):

- **zerohead Connect** encrypts traffic end to end between your paired device and your computer; the relay carries ciphertext only.
- **Optional Chat bridge** (Telegram, Slack, WhatsApp) transmits alerts and replies through those chat providers' servers without end-to-end encryption (use **Titles only** to omit body snippets).
- **Outside AI providers and connectors** talk directly from your computer under your own accounts and keys.

## Next steps

- [Zerohead vs. raw terminal tabs and cron scripts](/compare/zerohead-vs-terminal-tabs-and-cron-scripts)
- [Budget-safe agent runs](/use-cases/budget-safe-agent-runs)
- [Worktrees and sandboxes](/docs/using-zerohead/worktrees)
- [Install zerohead](/docs/get-started/install)
