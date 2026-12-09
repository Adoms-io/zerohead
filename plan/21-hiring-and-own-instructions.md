# 21: Hiring and own instructions

An agent can ask to hire another agent, and the owner decides. An agent can be allowed to change its own instructions after its introduction.

> **Status (2026-12-09): built** on branch `feature/110-hiring` (build 110). API level 18 and company migration `0015_hiring_own_instructions.sql`, renumbered at the merge with routines (level 17, `0014_routines.sql`). §6 lists what was decided while building.

## 1. Hiring

An agent calls the MCP tool `hire_agent` with `name`, `title`, `adapter` (one of the five agent tools: `claude_code`, `codex`, `opencode`, `cursor`, `pi`), an optional `model`, `instructions` and `reason`. The tool records an approval of kind `hire_agent` that waits for the owner, and answers: "Your request to hire Bo waits for the owner's approval." It never makes an agent.

The approval carries the request in `Approval.hire` (`HireRequest`). The kind `hire_agent` is reserved: `approval_request` refuses it, so an agent cannot pose a plain approval as a hire.

**Approve.** In one transaction the computer checks again (§2), then makes the agent: it reports to the agent that asked, it is **paused**, its memory trust is that of the agent that asked (never more), it has no heartbeat, its first instructions are the ones asked for (written by the agent that asked), its model is put in its settings, and it gets an introduction task as `agents.create {introduce: true, paused: true}` would. Its introduction therefore starts only when the owner resumes it, and the agent's page says "Bo is paused. Resume starts its introduction". The approval keeps the new agent's id (`hire.agent_id`).

**Reject.** Nothing is made.

**Waking.** A decision, either way, wakes the agent that asked once (one `approval` wakeup, as for every approval). Nothing else wakes anyone: the new agent's introduction wakeup is held by its pause. A hire approval has no task, so it never blocks one and the wakeup carries none.

## 2. Limits

Each is refused in plain words when the agent asks, and no approval is recorded:

| Limit | Words (shortened) | Test (`crates/server/tests/hiring.rs`) |
|---|---|---|
| The agent that asks is archived, deleted or works on its own | "Sol works on its own, so it has no team to hire into." | `an_agent_on_its_own_cannot_hire`, `archiving_the_asker_retires_its_hire_so_approving_makes_nothing` |
| The tool is not a connected agent tool | "Codex is not a connected agent tool, so no agent can run on it. Choose one of: Claude Code." | `a_hire_must_name_a_connected_agent_tool` |
| The company has 25 live agents, counting hires that wait | "The company has 25 agents, the most it can have, counting hires that wait for the owner." | `a_company_holds_at_most_25_agents_counting_hires_that_wait` |
| The agent has 3 hires waiting | "You already have 3 hires waiting for the owner. …" | `an_agent_may_leave_three_hires_waiting_and_ask_for_five_a_day` |
| The agent asked for 5 hires today (UTC day) | "You have asked to hire 5 agents today, the most in one day. …" | `an_agent_may_leave_three_hires_waiting_and_ask_for_five_a_day` |

On **Approve** the computer checks again that the agent that asked is still live and not on its own, that the tool is still connected, and that the company is below 25 live agents. When a check fails, the approval is answered as rejected with the reason "Not hired: <words>" (followed by "The owner's reason: …" when the owner gave one, so the agent sees both), nothing is made, and the agent that asked is still woken once (`approving_checks_again_that_the_tool_is_connected`, `approving_checks_again_that_the_company_has_room`, `approving_checks_again_that_the_asker_still_has_a_team`). Approving twice makes one agent: the second decision is a conflict (`approving_twice_at_once_makes_one_agent`).

## 3. Own instructions

A company setting, `agents_edit_own_instructions` (default off), in the new single-row table `company_settings`, read with `companies.settings` and changed with `companies.update_settings` (event `company.settings_updated`, activity `company.settings_updated`). It is the same for a local and a remote session.

Each agent has `can_edit_own_instructions`: `null` follows the company, `true` or `false` overrides it, set through `agents.update`.

When the effective value is on, `set_my_instructions` works in any run, also after the owner edited the instructions; it records the agent as author with the date, publishes `agent.updated` and writes an activity row. When it is off, the rule is the one of `plan/05` §5: only during the agent's introduction task, and never over instructions the owner wrote. Tests: `crates/server/tests/own_instructions.rs`.

## 4. Screens

- **Home and Approvals:** a hire says "Wants to hire Bo, Tester, on Claude Code." The confirmation and the approval's page show its fields (name, role, tool, model, why, first instructions). After Approve the app says "Approved. Bo is in the team, paused: resume it to start its introduction. Ada will run again once.", or the computer's "Not hired: …" and that nothing was made. Once hired, the approval links to the new agent.
- **Settings:** a switch, "Agents can change their own instructions".
- **An agent's page:** a line, "Can change its own instructions", with three choices: Company setting (On or Off), On, Off.
- **Terminal UI:** Home and Approvals say the hire in the same words; its details are the approval's readable text; deciding uses the existing dialog and says the same result. The agent's page shows the effective value (not editable there).

The app shows a hire whenever an approval carries `hire`, which only a level-18 computer sends, so that needs no level check. The switch and the agent's line are shown only at `OWN_INSTRUCTIONS_API_LEVEL` (18).

## 5. Spending safety

Hiring adds no run of its own: the request waits for the owner; the decision wakes the agent that asked once, as any approval does; the new agent is paused, so its introduction runs only after the owner resumes it. The limits of §2 keep an agent from filling the owner's Approvals.

## 6. Decided while building

1. The migration is `0015` and the API level 18 (first `0014` and 16, moved at the merge with routines).
2. Company settings are a single-row table, not columns on `companies` in `instance.sqlite`: they belong to the company's own database, which travels with it.
3. A hire approval has no task, so a finished task never leaves a hire hanging, and the decision's wakeup is a plain approval wakeup.
4. At request time the cap counts live agents plus hires that wait; on Approve it counts live agents only (the one being decided is the one being made).
5. Only the asker, the tool and the cap are checked again on Approve. The 3-waiting and 5-a-day limits are about asking, so they are checked when the agent asks.
6. "Today" is the UTC day, counted from the approvals table.
7. The hired agent's first instructions are written by the agent that asked (`agent:<id>`), so the page says "Written by Ada". The introduction rule now refuses only instructions the owner wrote, so the new agent may replace that draft during its introduction.
8. A check that fails on Approve is answered as rejected ("Not hired: …", then the owner's own reason when one was given); `decided_by` stays the owner, and the asker is woken once with the words.
9. Archiving the agent that asked retires its waiting approvals, hires included (as before); a later Approve is a conflict.
10. The hired agent has the memory trust of the agent that asked, so a low-trust agent cannot make a trusted one; it has no heartbeat, and its introduction task is titled from its role.
11. The model is checked with the tool's settings rules (`engine::agent_config`) when the agent asks; the tool is checked before the model, so an unknown tool says so first.
12. `hire_agent` checks the tool strictly, whatever `require_connected_harness` says: a hire on a tool that is not connected could never run.
