---
title: Solo founders
description: Run a small team of AI agents for engineering, research, and operations on your own computer with shared git memory, starter templates, and a decision-only Inbox.
seo:
  title: Run an AI agent team as a solo founder · zerohead
---

A solo founder rarely wants a complex cloud orchestration cluster or twenty open terminal tabs. You want a few reliable agents — engineering, product research, growth, or support — working inside your existing codebases and subscriptions while you check in from a desk or a phone only when a decision needs you.

zerohead is built for that workflow. One local Rust program runs on your computer, stores each company in its own SQLite file and git repository, and drives the CLI agents you already pay for.

## Start from a template instead of a blank slate

When you create a company in the web app, terminal UI (`zerohead tui`), or CLI (`zerohead company templates`), zerohead includes three built-in starter templates:

- **Solo SaaS Founder (`solo-saas-founder`):** Three agents — Ada (Chief of Staff), Bo (Full-Stack Engineer), and Cy (Growth & Support) — preloaded with starter product and launch memory, routines, and skills.
- **Software Engineering Team (`software-eng-team`):** An engineering lead with specialist builders, team memory, and monthly team budget structure.
- **Growth & Outreach Studio (`growth-outreach-studio`):** Growth lead, content writer, and research assistant with content guidelines and skills.

Every imported template or bundle starts **paused-first with zero spend**. You map each agent to your connected local tools ([Claude Code](/docs/agents/claude-code) and [Antigravity](/docs/agents/antigravity) are the most actively tested; [Codex](/docs/agents/codex), [OpenCode](/docs/agents/opencode), [Cursor](/docs/agents/cursor), and [Pi](/docs/agents/pi) are also built in, though less tested), attach your local project folders in **Projects**, set your monthly budget, and resume agents only when you are ready.

## Separate ongoing company work from quick side questions

Founders switch constantly between durable product tasks and quick 1-on-1 thinking. zerohead keeps those lanes separate so your task board stays clean:

- **Company tasks and org tree:** Assign work to a lead agent or specialist from the bottom task dock on Home, Tasks, or an agent's page. Agents work in finite runs that always end, and managers can create subtasks for direct reports.
- **[Personal Assistants](/docs/using-zerohead/assistants):** Ongoing 1-on-1 threads with independent agents inside a company, backed by private agent memory. Any useful reply can be promoted into a tracked company task in one click.
- **[Standalone Chat](/docs/using-zerohead/chat) (`/chat`):** A continuous 1-on-1 AI chat owned by your install that works even with zero companies, no MCP tools, and an optional read-only company context toggle that clears the harness session cleanly when disconnected.

## Build institutional memory that survives across sessions

Prompting agents from scratch every morning wastes time and money. In zerohead, durable knowledge lives in plain Markdown files inside a git repository per company:

- **[Company memory](/docs/using-zerohead/company-memory):** Decisions (`decisions/`), reusable playbooks (`skills/`), and verified facts (`knowledge/`). Every write is a git commit you can diff or undo in one click, and low-trust agents submit proposals for your approval before anything commits.
- **[Company Skills](/docs/using-zerohead/skills):** Reusable playbooks with optional YAML frontmatter (`when_to_use`, `triggers`, `applies_to`) loaded via a compact prompt index so agents read full skills only when relevant. After any finished run, you can rate it (`👍`/`👎`), save the workflow as a new skill, or fix an existing skill.
- **[Portable company bundles](/docs/using-zerohead/templates):** Export any company to a secret-stripped folder or `.zerohead.tar.gz` archive (with a built-in secret scanner) to back up your operating structure or move it to another machine.

## Check in on decisions, not status noise

Instead of scrolling through logs across five terminals, zerohead's **Home** and **[Inbox](/docs/using-zerohead/inbox)** separate what needs your attention from what can wait:

- **Needs you** surfaces only pending approvals, questions, 2-to-4-option decisions, and unassigned team tasks.
- **Employee escalation (`report_up`)** sends questions from sub-agents to their manager agent first, waking the manager without interrupting your Inbox.
- **Scheduled [Routines](/docs/using-zerohead/routines)** run recurring checks (daily, chosen weekdays, or every few hours) one open task at a time, with per-routine notification controls (`Each time`, `Only when it needs me`, or `Never`).
- **Inline [media attachments](/docs/using-zerohead/media-attachments)** let agents attach screenshots, short videos, or links directly to a task answer or assistant reply so you inspect visual work without hunting through `/tmp`.

## Practical boundaries to keep in mind

- **Runs happen while your computer is on and logged in:** zerohead runs as your user's background service (`systemd --user` on Linux, LaunchAgent on macOS, scheduled task on Windows). If your laptop sleeps or shuts down, scheduled routines are skipped rather than piled up into a burst when you wake it. On Linux, `loginctl enable-linger` keeps the service running after SSH logout if you choose.
- **No default OS sandbox:** By default, agents run with your user's permissions on your machine. Use per-task [Git worktrees and optional Docker or SSH sandboxes](/docs/using-zerohead/worktrees) when isolating code changes.

## Next steps

- [Install zerohead](/docs/get-started/install) on Linux (`x86_64`), Apple Silicon macOS, or Windows 10/11 (`x64`)
- [Templates and Export](/docs/using-zerohead/templates)
- [Phone and Telegram approvals](/use-cases/phone-and-telegram-approvals)
- [Budget-safe agent runs](/use-cases/budget-safe-agent-runs)
