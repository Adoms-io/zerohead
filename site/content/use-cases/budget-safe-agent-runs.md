---
title: Budget-safe agent runs
description: Keep AI agent subscriptions and API bills predictable with finite non-retrying runs, fail-closed monthly budgets, per-call tool approvals, and automatic fallback models.
seo:
  title: Budget-safe AI agent runs and spend limits · zerohead
---

Every autonomous agent run spends your subscription window or your API balance. A retry bug, a runaway loop, or a noisy webhook can burn through a month of usage before you notice.

zerohead enforces spend safety at the scheduler and tool layers across every company, team, agent, assistant, and routine.

## 1. Finite runs that cannot loop on their own

Every agent works in bounded runs under hard scheduler limits ([Tasks and runs](/docs/using-zerohead/tasks-and-runs)):

- **No automatic retries:** A failed or timed-out run stays failed and posts a comment explaining why. Nothing retries it automatically.
- **No self-waking:** A finished run never wakes its own agent, and an agent's own comments or status changes never wake it.
- **Notifications and reports never wake agents:** Only your explicit decision on an approval wakes an agent once (plus Composio triggers you explicitly enable, capped at one open task per trigger and default limits of 6 tasks/hour and 30/day, max 60/day).
- **Hard runtime and frequency caps:** By default, zerohead runs at most `2` runs at once across the server (`ZEROHEAD_MAX_RUNS`), at most `12` runs per agent per rolling hour (`ZEROHEAD_RUNS_PER_HOUR`), and kills any run after `30` minutes (`ZEROHEAD_RUN_TIMEOUT_S`).
- **Routines never pile up:** Scheduled [Routines](/docs/using-zerohead/routines) skip a due time if the previous routine task is still open or if your computer was off — they never run a backlog burst when your laptop wakes.

## 2. Fail-closed monthly budgets and honest cost accounting

Under **More → Spending → Budgets** ([Budgets and approvals](/docs/using-zerohead/budgets-and-approvals)), you can set monthly UTC dollar budgets on the **company**, each **team**, and each **agent**:

- **No check, no run:** If a budget or usage check cannot be evaluated, zerohead refuses to start the run.
- **Held-back margin per run:** Each budget reserves a margin (default `$0.50`) so a run starts only when spend so far plus the margin still fits under the monthly limit.
- **Warn and hard-stop controls:** By default, zerohead warns once at `80%` and holds new runs when the limit is reached (any run already in progress finishes cleanly).
- **Unknown is never counted as `$0`:**
  - Only priced usage counts toward a dollar budget. On [OpenRouter](/docs/using-zerohead/openrouter), a run with tokens and a reported price of `0` is recorded as unpriced, never as `$0`.
  - Tools that report no price (such as Codex) never add to a dollar budget.
  - Tools whose output carries no usage report (such as Cursor) are charged the budget's held-back margin as an explicit estimate shown separately in **Costs**.
- **Unrecorded spend stops the company:** If zerohead cannot write down what a run cost, it stops that company and holds every agent until you open **Spending** and explicitly acknowledge the fault. Raising a budget does not bypass a spend fault.

## 3. Subscription usage windows and automatic fallback models

If you run agents on subscription CLIs such as Claude Code (5-hour and 7-day usage windows) or Antigravity:

- **Usage window holds:** When a subscription window reaches `100%`, zerohead holds agents using that tool until it resets rather than hammering the endpoint.
- **[Automatic fallback models](/docs/using-zerohead/fallback-models):** Configure an ordered list of up to 5 backup models at the company or per-agent level. When a primary tool hits a usage window, signs out (1-hour cooldown), or returns a transient HTTP 429/529 rate limit (15-minute cooldown or `Retry-After` up to 1 hour), zerohead runs the wakeup on the next available fallback and returns to the primary automatically as soon as it recovers.
- **Strict fallback discipline:** Fallback **never** triggers for coding errors, test failures, bad configuration, monthly budget stops, hourly run limits, or timed-out runs — and hard-stop monthly budgets are always checked before any fallback run starts. If you add an OpenRouter fallback behind a subscription tool, zerohead warns clearly that fallback runs charge your OpenRouter balance.

## 4. Per-call approvals and per-tool connector gates

Spend is not only model tokens — external side effects matter too.

- **Risky step approvals:** Any agent can call `approval_request` to pause its task and wait for your decision before taking a consequential step. Every approval decision is logged to `decisions/` in git-backed company memory.
- **Connector approval gates ([Connectors](/docs/using-zerohead/connectors)):** Outside MCP servers and Composio apps start with **Ask me before outside tool calls** enabled. When an agent invokes a gated tool, nothing is sent until you approve the exact stored arguments; each approval covers one call and expires after 24 hours.
- **Per-tool enable and disable switches:** Disable specific write tools (or bulk-disable read/write sections) on any connector so disabled tools are omitted from agent tool lists and refused fail-closed, or turn on **Granular connector control** in Settings to grant tools per agent.

## Next steps

- [Budgets and approvals documentation](/docs/using-zerohead/budgets-and-approvals)
- [Fallback models documentation](/docs/using-zerohead/fallback-models)
- [Connectors documentation](/docs/using-zerohead/connectors)
- [Local control plane vs. cloud-hosted agent platforms](/compare/local-control-plane-vs-cloud-agent-platforms)
