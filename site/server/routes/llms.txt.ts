export default defineEventHandler((event) => {
  const config = useRuntimeConfig(event)
  const site = config.public.siteUrl.replace(/\/$/, '')
  const repo = config.public.repoUrl.replace(/\/$/, '')
  const appVersion = config.public.appVersion
  const installerReady = Boolean(config.installerReady)
  const macosWindowsReady = Boolean(config.macosWindowsReady)

  const summary = repo
    ? '> MIT-licensed, local-first control plane for running a company of AI agents on your own computer.'
    : '> Local-first control plane for running a company of AI agents on your own computer.'

  const optional = [
    `- [Complete LLM documentation bundle](${site}/llms-full.txt): Single-file plain-text export of zerohead docs, use cases, architectural comparisons, changelog, and privacy policy.`,
    `- [Changelog](${site}/changelog): Release history and shipped changes through v${appVersion}.`,
    `- [Build from source](${site}/docs/contributing/build-from-source): Build the Rust server and web app from source and run tests.`,
    `- [Privacy policy](${site}/privacy): What zerohead, zerohead.app, and zerohead Connect store and why.`
  ]
  if (repo) {
    optional.push(
      `- [GitHub repository](${repo}): Public MIT-licensed source code on GitHub.`,
      `- [README](${repo}/blob/main/README.md): Repository overview and development commands.`,
      `- [MIT License](${repo}/blob/main/LICENSE): Full license text.`
    )
  }
  if (installerReady) {
    optional.push(`- [Linux and macOS install script](${site}/install.sh): Inspectable shell installer.`)
  }
  if (macosWindowsReady) {
    optional.push(`- [Windows PowerShell install script](${site}/install.ps1): Inspectable PowerShell installer.`)
  }

  setHeader(event, 'content-type', 'text/plain; charset=utf-8')
  return `# zerohead

${summary}

zerohead is a single Rust server with an embedded web app and terminal UI (\`zerohead tui\`) that runs on your own computer. Agents work as employees in an org tree with roles, managers, teams, and instructions. They pick up tasks in finite runs that never retry by themselves, share git-backed Markdown company memory and Company Skills, surface only decisions and reviews in a calm Inbox, and stay inside the budgets, usage windows, fallback chains, and approval gates you set.

- **Current release:** \`v${appVersion}\` (MIT license).
- **Supported systems:** Linux (\`x86_64\`), macOS on Apple Silicon (Intel Macs are not supported), and 64-bit Windows 10/11 (\`x64\`).
- **Prerequisites:** \`git\` (Git for Windows on Windows) and at least one supported agent CLI installed and signed in.
- **Agent adapters:** Claude Code and Antigravity (\`agy\`) are the most actively tested. Codex, OpenCode, Cursor (\`cursor-agent\`), and Pi are also built in (less tested), alongside Process scripts and HTTP services.
- **Sandboxing:** zerohead adds no OS sandbox around agent processes by default (Claude Code has no built-in sandbox on Windows). Optional per-project Docker container and SSH sandboxes are supported, plus adapter-level sandbox flags where available (Codex, Antigravity).
- **Local storage & remote access:** Each company is stored locally in SQLite and a git repository in your data folder. Optional end-to-end encrypted remote access is available via zerohead Connect (\`https://connect.zerohead.app\`). Optional Chat bridge (Telegram, Slack, WhatsApp) uses those third-party chat servers without end-to-end encryption (with a **Titles only** mode to omit body snippets).

## Get started

- [Home](${site}/): Product overview, install commands, spend-safety rules, and use cases.
- [Install](${site}/docs/get-started/install): Install zerohead on Linux (\`x86_64\`), Apple Silicon macOS, or Windows 10/11 (\`x64\`), prerequisites, service setup, updates, and uninstall.
- [Pair a browser](${site}/docs/get-started/pair-a-browser): Pair a local or phone browser with a one-time code, connect over LAN, and revoke devices.
- [Your first task](${site}/docs/get-started/your-first-task): Connect an agent CLI, create a company and agent, assign a task, and set a monthly spending budget.

## Use cases

- [Use cases overview](${site}/use-cases): Practical ways founders and engineers run AI agents locally with zerohead.
- [Solo founders](${site}/use-cases/solo-founders): Run a small team of agents for engineering, research, and operations from one computer.
- [Coding teams with Git worktrees](${site}/use-cases/coding-teams-with-git-worktrees): Isolate parallel coding tasks on per-task Git branches with diff review, merge actions, and optional Docker or SSH sandboxes.
- [Phone and Telegram approvals](${site}/use-cases/phone-and-telegram-approvals): Decide approvals, answer questions, and create quick tasks from your phone via zerohead Connect or a single-owner Chat bridge.
- [Budget-safe agent runs](${site}/use-cases/budget-safe-agent-runs): Bound subscription usage and API spend with finite runs, fail-closed monthly budgets, per-call approvals, and fallback models.

## Architectural comparisons

- [Comparisons overview](${site}/compare): Honest architectural tradeoffs for local agent orchestration.
- [Local control plane vs. cloud-hosted agent platforms](${site}/compare/local-control-plane-vs-cloud-agent-platforms): Tradeoffs between running agents locally with zerohead and delegating to a cloud-hosted agent platform.
- [Zerohead vs. raw terminal tabs and cron scripts](${site}/compare/zerohead-vs-terminal-tabs-and-cron-scripts): When ad-hoc terminal sessions and shell cron jobs are enough, and when a local control plane pays off.

## Agent adapters

- [Claude Code](${site}/docs/agents/claude-code): Actively tested adapter for Claude Code CLI with permission modes, tool allow/block lists, and 5-hour/7-day usage windows.
- [Antigravity](${site}/docs/agents/antigravity): Actively tested adapter for Google Antigravity CLI (\`agy\`) with model discovery, effort levels, and optional \`--sandbox\`.
- [Codex](${site}/docs/agents/codex): Built-in adapter (less tested) for Codex CLI with workspace-write sandbox settings.
- [OpenCode](${site}/docs/agents/opencode): Built-in adapter (less tested) for OpenCode CLI with provider/model discovery and OpenRouter support.
- [Cursor](${site}/docs/agents/cursor): Built-in adapter (less tested) for \`cursor-agent\` and how zerohead configures its MCP entry.
- [Pi](${site}/docs/agents/pi): Built-in adapter (less tested) for Pi CLI signed in via provider API keys or OpenRouter.
- [Scripts and HTTP](${site}/docs/agents/scripts-and-http): Use any local script, program, or HTTP service as a zerohead agent.
- [The zerohead CLI inside a run](${site}/docs/agents/the-cli-inside-a-run): Call zerohead task, memory, and approval tools from a shell inside a run.

## Using zerohead

- [Companies and agents](${site}/docs/using-zerohead/companies-and-agents): Companies, org trees, projects, and per-agent settings.
- [Tasks and runs](${site}/docs/using-zerohead/tasks-and-runs): How tasks wake agents, finite run limits, instant dock dispatch, and why nothing retries automatically.
- [Company memory](${site}/docs/using-zerohead/company-memory): Shared Markdown pages in a git repository with reversible commits and trust-based approval.
- [Budgets and approvals](${site}/docs/using-zerohead/budgets-and-approvals): Monthly dollar limits, subscription usage windows, fail-closed budget checks, and human approvals.
- [Worktrees and sandboxes](${site}/docs/using-zerohead/worktrees): Per-task Git worktrees, diff review, merge/PR actions, and optional Docker or SSH sandboxes.
- [Connectors](${site}/docs/using-zerohead/connectors): Grant outside MCP servers and Composio apps to agents with per-tool enable/disable switches, per-call approval gates, and audit logs.
- [Composio](${site}/docs/using-zerohead/composio): Connect Gmail, Google Calendar, Slack, GitHub, Linear, Notion, and event triggers through your own Composio project.
- [OpenRouter](${site}/docs/using-zerohead/openrouter): Run Pi and OpenCode agents on OpenRouter models with one locally sealed key.
- [Fallback models](${site}/docs/using-zerohead/fallback-models): Automatically fall back to a backup model when a primary tool hits a usage window, signs out, or is rate-limited.
- [Routines](${site}/docs/using-zerohead/routines): Schedule recurring tasks on daily, weekday, or hourly intervals, one at a time.
- [Teams](${site}/docs/using-zerohead/teams): Group agents into nested teams under a manager.
- [Hiring and instructions](${site}/docs/using-zerohead/hiring-and-instructions): Let agents request new hires for your approval and maintain their own instructions.
- [Company Skills](${site}/docs/using-zerohead/skills): Store reusable playbooks in git-backed memory, load them cleanly into prompts, and improve them from run feedback.
- [Inbox and reporting up](${site}/docs/using-zerohead/inbox): Single read/unread, decision-only Inbox for questions, decisions, approvals, reviews, and manager escalations.
- [Agents on their own](${site}/docs/using-zerohead/agents-on-their-own): Run independent agents outside the team with isolated private memory.
- [Personal Assistants](${site}/docs/using-zerohead/assistants): Direct 1-on-1 chat with independent agents, private memory, and one-click promotion to tracked tasks.
- [Standalone Chat](${site}/docs/using-zerohead/chat): Install-owned continuous 1-on-1 AI chat (\`/chat\`) that works with zero companies and optional read-only company context.
- [Media attachments](${site}/docs/using-zerohead/media-attachments): Inline images (PNG/JPEG/WebP/GIF up to 10 MiB), videos (MP4/WebM/MOV up to 50 MiB), and rich links across tasks, Personal Assistants, and Standalone Chat.
- [Templates and Export](${site}/docs/using-zerohead/templates): Start from built-in company templates and export/import portable secret-stripped bundles paused-first.
- [Remote access](${site}/docs/using-zerohead/remote-access): Reach your local server from a phone through the end-to-end encrypted zerohead Connect relay.
- [Chat bridge](${site}/docs/using-zerohead/chat-bridge): Act on approvals, questions, and quick tasks from Telegram, Slack, or WhatsApp without opening inbound ports.
- [Notifications](${site}/docs/using-zerohead/notifications): Push notifications and live running-agent status to paired devices.
- [Updates](${site}/docs/using-zerohead/updates): Signed automatic updates between runs, signed release notes, and how to switch to notify-only or off.

## Reference

- [Settings](${site}/docs/reference/settings): Server environment variables, CLI flags, data folder layout, and defaults.
- [Command line](${site}/docs/reference/command-line): Complete \`zerohead\` CLI commands and flags.

## Optional

${optional.join('\n')}
`
})
