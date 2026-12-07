# 12: Archiving and deleting an agent

How the owner retires an agent: archive it (it stops, its work is handed back, and it is deleted for good 30 days later), restore it within those 30 days, or delete it at once from the archive.

> **Status (2026-12-07): approved, being built.** The owner asked for it on 2026-12-07: "Add an archive, and once archived (scheduled for deletion in 30 days) once in archive the agent can be deleted directly as well." The owner left every decision below to the build ("build and release on your own").

## 1. What exists today

An agent is `active` or `paused` (`AgentStatus`). Nothing removes one. The agent row is referred to by tasks, task comments, wakeups, runs, costs, budgets, budget incidents, approvals, connector grants and connector calls (`crates/store/migrations/company/`), and foreign keys are on, so a row cannot simply be deleted without losing the history of what it did and spent.

## 2. The three states

| State | What it means | Shown |
|---|---|---|
| Archived | Stopped and out of the way. Can be restored for 30 days. | Team → Archived, its own page with a banner |
| Deleted | Gone for good: settings, secrets, instructions, grants, its budget and its own folder are removed. Its name stays on past runs, costs and activity, so history and spend add up. | Only as a name on past records ("Bo, deleted") |
| (Active or paused) | As today | As today |

Two new columns on `agents` (company migration `0010_agent_archive.sql`): `archived_at` and `deleted_at` (Unix ms, null). `AgentStatus` stays as it is; an archived agent keeps its status underneath, and restoring sets it to `paused`.

## 3. Archive

`agents.archive {company_id, agent_id}` answers `{agent}`.

- **Refused while a run of the agent is going**: "Bo is working. Cancel its run or wait for it to end, then archive it." (`conflict`). Nothing changes.
- In one company-database transaction:
  - `archived_at` = now;
  - every pending wakeup of the agent is dropped (activity `wakeup.dropped`);
  - every open task assigned to it (not done or cancelled) becomes unassigned, with a `system` comment "Unassigned: Bo was archived." (a `system` comment wakes nobody);
  - every agent that reports to it now reports to its manager (or to no one);
  - its pending approvals are retired, so nothing decided later wakes it;
  - activity `agent.archived`.
- Then `agent.updated` for it and for each agent whose manager changed, `task.updated` for each task.
- **An archived agent**: the scheduler never claims or creates a wakeup for it (no heartbeat), `agents.run_now` answers `conflict`, tasks cannot be assigned to it, it cannot be anyone's manager, and `agents.update` refuses everything but restore. Its connector grants and its budget stay but are inert. It is not in the sidebar, the phone's strip, Home's lines, or any picker.

## 4. Restore

`agents.restore {company_id, agent_id}` answers `{agent}`: `archived_at` = null, status `paused`, activity `agent.restored`. It wakes nothing: the owner resumes it when ready. Tasks and reports are not given back. A deleted agent cannot be restored (`not_found`).

## 5. Delete

`agents.delete {company_id, agent_id}` answers `{}`. **Only an archived agent can be deleted** (`conflict` otherwise: "Archive Bo first."). The 30-day sweep does the same.

- In one transaction: `deleted_at` = now; `instructions` emptied; `adapter_config` = `{}` (secrets gone); heartbeat null; its connector grants and its agent budget deleted; its pending wakeups (none should be left) dropped; activity `agent.deleted` with its name.
- After the transaction: its own working folder `<company dir>/agents/<agent id>/` is removed (only that folder, never a project folder), and with it the agent's own memory if it has one (`plan/14`). A folder that cannot be removed is logged and left; the agent is deleted anyway.
- Event `agent.deleted {company_id, agent_id}`.
- The row stays so runs, costs, approvals and activity keep their agent. `agents.list` leaves deleted agents out; `agents.get` answers them with `deleted_at` set so a past run can still show the name.

## 6. The 30-day sweep

The server checks each company once at start and then every hour: every agent archived more than 30 days ago is deleted as in §5. It only deletes; it starts and wakes nothing. Tests drive it with a fixed clock.

## 7. Protocol

`API_LEVEL` 9. `Agent` gains `archived_at` and `deleted_at` (optional, omitted when null). `agents.list {company_id, archived?: bool}`: without `archived` it answers active and paused agents as today; with `true` only archived ones. Methods `agents.archive`, `agents.restore`, `agents.delete`; event `agent.deleted`. The app calls them only at level 9 (`ARCHIVE_API_LEVEL`).

## 8. Screens

**Web.** On an agent's page, a quiet **Archive** action (beside Pause, not a primary button). Its confirmation says exactly what will happen, for example: "Archive Bo? Bo stops working. Its 3 open tasks become unassigned and Ada now manages Cy. Bo is deleted for good on 6 Jan; until then you can restore it." Buttons: **Archive** and **Go back**. Team ends with a collapsed **Archived (2)** row that opens the archived agents, each with "Deleted for good on 6 Jan". An archived agent's page shows that line as a banner with **Restore** and **Delete now**; Delete now opens a confirmation: "Delete Bo for good? Its settings, instructions and own files are removed now. Past runs and costs keep its name." with **Delete for good** and **Go back**. Each press sends once.

**Terminal UI.** Team shows the archived agents after the tree; an agent's detail has Archive, and for an archived one Restore and Delete now, each confirmed with the same words and starting on Go back.

**Docs.** "Companies and agents" says how to archive, restore and delete.

## 9. Tests

Store and engine: archive in one transaction (tasks unassigned, reports moved up, wakeups dropped, approvals retired), refused while running, the scheduler skips archived agents, restore is paused and wakes nothing, delete only from the archive, the sweep at 30 days and not before (fixed clock), the folder removed and project folders untouched, secrets gone after delete, `agents.list` filters. Server: the methods and events, `API_LEVEL` 9, the end-to-end gate stays green. Web: unit tests and a browser test that archives, restores, archives and deletes. Terminal: snapshots of the archived section and the confirmations.
