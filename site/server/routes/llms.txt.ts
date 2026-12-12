export default defineEventHandler((event) => {
  const config = useRuntimeConfig(event)
  const site = config.public.siteUrl.replace(/\/$/, '')
  const repo = config.public.repoUrl.replace(/\/$/, '')
  const installerReady = Boolean(config.installerReady)
  const macosWindowsReady = Boolean(config.macosWindowsReady)

  const summary = repo
    ? '> Open-source, local-first control plane for running a company of AI agents on your own computer. Free under the MIT license.'
    : '> Local-first control plane for running a company of AI agents on your own computer.'

  const optional = [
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

zerohead is a single Rust server and web app that runs on your machine. Agents work as employees in an org tree with roles, managers, teams, and instructions. They pick up tasks in finite runs that never retry by themselves, share git-backed Markdown company memory, and stay inside the budgets, usage windows, and approval gates you set.

- **Supported systems:** Linux (\`x86_64\`), macOS on Apple Silicon (Intel Macs are not supported), and 64-bit Windows 10/11 (\`x64\`).
- **Prerequisites:** \`git\` (Git for Windows on Windows) and at least one supported agent CLI installed and signed in.
- **Agent adapters:** Claude Code and Antigravity (\`agy\`) are the most actively tested. Codex, OpenCode, Cursor (\`cursor-agent\`), and Pi are also built in (less tested), alongside Process scripts and HTTP services.
- **Sandboxing:** zerohead adds no OS sandbox around agent processes by default (Claude Code has no built-in sandbox on Windows). Optional per-project Docker container and SSH sandboxes are supported, plus adapter-level sandbox flags where available (Codex, Antigravity).
- **Local storage:** Each company is stored locally in SQLite and a git repository in your data folder. Optional end-to-end encrypted remote access is available via zerohead Connect (\`https://connect.zerohead.app\`).

## Get started

- [Home](${site}/): Product overview, one-line install commands, and spend-safety rules.
- [Install](${site}/docs/get-started/install): Install zerohead on Linux (\`x86_64\`), Apple Silicon macOS, or Windows 10/11 (\`x64\`), prerequisites, service setup, updates, and uninstall.
- [Pair a browser](${site}/docs/get-started/pair-a-browser): Pair a local or phone browser with a one-time code, connect over LAN, and revoke devices.
- [Your first task](${site}/docs/get-started/your-first-task): Connect an agent CLI, create a company and agent, assign a task, and set a monthly spending budget.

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
- [Tasks and runs](${site}/docs/using-zerohead/tasks-and-runs): How tasks wake agents, finite run limits, and why nothing retries automatically.
- [Company memory](${site}/docs/using-zerohead/company-memory): Shared Markdown pages in a git repository with reversible commits and trust-based approval.
- [Budgets and approvals](${site}/docs/using-zerohead/budgets-and-approvals): Monthly dollar limits, subscription usage windows, fail-closed budget checks, and human approvals.
- [Worktrees and sandboxes](${site}/docs/using-zerohead/worktrees): Per-task Git worktrees, diff review, merge/PR actions, and optional Docker or SSH sandboxes.
- [Connectors](${site}/docs/using-zerohead/connectors): Grant outside MCP servers and Composio apps to agents with per-call approval gates and audit logs.
- [Composio](${site}/docs/using-zerohead/composio): Connect Gmail, Google Calendar, Slack, GitHub, Linear, Notion, and event triggers through your own Composio project.
- [OpenRouter](${site}/docs/using-zerohead/openrouter): Run Pi and OpenCode agents on OpenRouter models with one locally sealed key.
- [Fallback models](${site}/docs/using-zerohead/fallback-models): Automatically fall back to a backup model when a primary tool hits a usage window or rate limit.
- [Routines](${site}/docs/using-zerohead/routines): Schedule recurring tasks on daily, weekday, or hourly intervals, one at a time.
- [Teams](${site}/docs/using-zerohead/teams): Group agents into nested teams under a manager.
- [Hiring and instructions](${site}/docs/using-zerohead/hiring-and-instructions): Let agents request new hires for your approval and maintain their own instructions.
- [Company Skills](${site}/docs/using-zerohead/skills): Store reusable playbooks in git-backed memory and load them into runs.
- [Inbox and reporting up](${site}/docs/using-zerohead/inbox): Single read/unread Inbox for decisions, questions, and manager escalations.
- [Agents on their own](${site}/docs/using-zerohead/agents-on-their-own): Run independent agents outside the team with isolated private memory.
- [Personal Assistants](${site}/docs/using-zerohead/assistants): Direct 1-on-1 chat with independent agents and private memory.
- [Templates and Export](${site}/docs/using-zerohead/templates): Start from built-in company templates and export/import portable bundles without secrets.
- [Remote access](${site}/docs/using-zerohead/remote-access): Reach your local server from a phone through the end-to-end encrypted zerohead Connect relay.
- [Chat bridge](${site}/docs/using-zerohead/chat-bridge): Act on approvals, questions, and tasks from Telegram, Slack, or WhatsApp without opening inbound ports.
- [Notifications](${site}/docs/using-zerohead/notifications): Push notifications and live running-agent status to paired devices.
- [Updates](${site}/docs/using-zerohead/updates): Signed automatic updates between runs and how to switch to notify-only or off.

## Reference

- [Settings](${site}/docs/reference/settings): Server environment variables, CLI flags, and defaults.
- [Command line](${site}/docs/reference/command-line): Complete \`zerohead\` CLI commands and flags.

## Optional

${optional.join('\n')}
`
})
