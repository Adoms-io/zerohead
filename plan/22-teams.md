# 22: Teams of agents

Agents can be grouped in teams. A team sits under an agent, inside another team, or at the top (under the owner), and its members report to the agent above it.

> **Status (2026-12-09): milestones 1 to 4 built.** Milestone 1 on branch `feature/114-teams` (build 114): teams, nesting, derived reporting, moving agents (by the owner and by the agent above), the screens in the app and the terminal UI; API level 19, company migration `0016_teams.sql`. Milestones 2 to 4 on `feature/114-teams-2`: team budgets, API level 20, company migration `0017_team_budgets.sql`; a task given to a team, API level 21, company migration `0018_team_tasks.sql`; team memory, API level 22, no migration. A fix round on the same branch (§8.13): the review's findings and the owner's three answers after milestones 2–4, API level 23. §8 lists what was decided while building.

The owner's words (2026-12-09): "Add another capability to group agents, and each group can directly be placed [under] another agent, for example design team, and developer teams (which have 2 further teams called frontend, and backend) can be placed under CTO." Later: "But also add the capability for the parent agent to move the agent into different teams."

The owner's answers: a team **organises** (Team page, sidebar, Tasks list), has a **team budget**, can be **given a task**, and has **team memory**. Reporting is **always the agent above**: no team leads. Hiring is unchanged. The agent above a team may move agents between the teams under it.

## 1. The model

- **`teams`** (company migration `0016_teams.sql`): `id`, `name`, `parent_agent_id`, `parent_team_id`, `created_at`, `updated_at`. A team sits under an agent (`parent_agent_id`), inside another team (`parent_team_id`), or at the top (neither). Never both (a `CHECK`).
- **`agents.team_id`**, nullable. An agent is in at most one team.
- **The agent above** a team is the `parent_agent_id` of the nearest team, going up from it (the team itself first), that has one. With none, it is the owner.
- **Reporting is derived.** An agent in a team has `reports_to` = the agent above its team (`null` for the owner). It is kept in the `reports_to` column, so the org tree, the agents' task scope (`task_create` "for an agent who reports directly to you", `task_get` "below you") and the prompt work as before and know nothing of teams. Every change that moves a team or a member recomputes it for every agent in a team, in the same transaction (`recompute_reports` in `crates/store/src/company/teams.rs`). Agents in no team keep `reports_to` as today.

Example: CTO Cora at the top; Design under Cora; Developers under Cora with Frontend and Backend inside it. Every member of Design, Developers, Frontend and Backend reports to Cora.

## 2. The rules

**Names.** One line, 1–80 characters, trimmed. Unique among the teams that sit in the same place, ignoring letter case, when the owner creates, renames or places a team: "There is already a team called Design there."

**No cycles.** Every change is applied in one transaction, the reporting recomputed, and then checked; a check that fails rolls everything back (`invalid`):

- a team cannot sit inside itself or inside a team within it: "Developers cannot sit inside itself or inside a team within it.";
- a team cannot sit under an agent who is in it or in a team within it: "Developers cannot sit under Bo: Bo is in Developers." (this is the same as an agent reporting to itself);
- the whole reporting tree must stay a tree, also through plain `reports_to`: "That would make Cora report, through its teams, to someone who reports to Cora."

**Agents that work on their own** (`plan/14`). They join no team, and no team sits under one: "Sol works on its own, so it is in no team." and "Sol works on its own, so no team can sit under it." Turning it on is refused while the agent is in a team or a team sits under it.

**Reports to.** `agents.update {reports_to}` is refused for an agent in a team: "Bo is in Design, so it reports to Cora. Take it out of Design to choose its manager." In one call, `team_id: null` with a `reports_to` takes it out and sets the manager. Taking an agent out of a team leaves its `reports_to` as it was (the agent above).

**Archive and delete.**

- An archived agent leaves its team (`team_id` cleared). Archived and deleted agents keep no team.
- The teams under an archived agent move to that agent's own place: inside its team, else under its manager, else the top. The reports that already move up (`plan/12`) land where the recompute puts them, so both agree.
- Deleting an agent needs it archived first, so its teams have already moved.
- Restoring an agent never puts it back in a team.

**Deleting a team.** Its members leave it and keep their `reports_to`. Its sub-teams move to its place. Its agents and sub-teams are announced.

**Hiring** (`plan/21`) is unchanged: a hired agent reports to its hirer and is in no team until someone places it.

## 3. Moving

**The owner** creates, renames, places and deletes teams, and moves agents in and out, from the Team page and the agent's page (`teams.*`, `agents.update {team_id}`), and from the terminal UI (move an agent).

**The agent above** moves agents with the zerohead tool `move_to_team {agent_id, team_id | null}`. Since `plan/23` (build 116) its reach is every agent and team below it at any depth, and it also makes, renames, moves and deletes teams; what follows is the first rule:

- "The teams under it" are the teams whose agent above is the caller (§1): those that sit under it directly, and those nested inside them without another agent between. A team under one of its members' own teams belongs to that member.
- Only agents in those teams, only into those teams, or `null` (out of the team, which leaves the agent reporting to the caller).
- Never itself. No approval.
- One transaction: the move, the recompute, and an activity row `agent.team_changed` by `agent:<id>`. It sends `agent.updated` for each agent that changed and wakes nobody.
- The zerohead CLI reaches it through `/mcp` (`zerohead agent call move_to_team --json '…'`).
- The prompt of an agent above a team lists those teams with their ids and members, so it knows what it may move.

## 4. Protocol (API level 19)

- `Team {id, name, parent_agent_id?, parent_team_id?, created_at, updated_at}`.
- `teams.list {company_id}` → `{teams}`.
- `teams.create {company_id, name, place?}` → `{team}`; `place` as for `teams.update` (left out: the top).
- `teams.update {company_id, team_id, name?, place?}` → `{team}`; `place` is `{"agent_id": …}`, `{"team_id": …}` or `{}` (the top).
- `teams.delete {company_id, team_id}` → `{}`.
- `agents.update {team_id}`: a team, or `null` for none.
- `Agent.team_id` (left out when none).
- Events `team.updated {team}` and `team.deleted {team_id}`; `agent.updated` for every agent whose team or manager changed.
- Activity: `team.created`, `team.updated`, `team.deleted`, `agent.team_changed`.

The app and the terminal UI call `teams.*` and send `team_id` only at level 19 (`TEAMS_API_LEVEL`).

## 5. Screens (milestone 1)

- **Team.** The outline shows each team as a group under the agent it sits under (or at the top, under You), its sub-teams inside it, its members inside it. A team's row says its name and its members ("Design. 2 agents, under Cora."). The page has **New team** beside **New agent**. A team's row opens its sheet: Name, Sits under (an agent, a team, or You), Delete (through `ConfirmSheet`: "Delete Design? Its 2 agents stay, reporting to Cora. Its teams move up.").
- **One agent.** The **Reports to** line of an agent in a team is plain text and says why: "Reports to Cora, through Design". A **Team** line (a menu of the teams, and No team) moves it, one `agents.update {team_id}` per save.
- **Sidebar.** Agents grouped by team, with the team's path above its agents ("Developers › Frontend"); agents in no team first.
- **Tasks**, By agent: sections grouped by team (its name as a heading), then agent.
- **Terminal UI.** Teams in the Team tree; on an agent, `m` moves it to a team (a list of the teams and No team, confirmed).

## 6. Later milestones (planned, not built)

**2. Team budget (built).** A `team` budget scope that counts this month's spend of every agent in the team and its sub-teams (as they are now, not as they were) and holds them at a hard stop, as an agent budget does. Spending safety: when membership cannot be read, no run starts. Spending → Budgets and the team on the Team page show it. API level 20.

**3. Give a task to a team (built).** `tasks.assignee_team_id`, exclusive with `assignee_agent_id`. Assigning a task to a team wakes the agent above once, with an `assignment` wakeup carrying the task; it picks a member with the task tools, and may assign it only to a member of that team or its sub-teams. A team at the top has no agent above: the task waits on the owner ("Pick an agent in Design") and counts as needing you. No loop: one wakeup per assignment, never again while the task stays with the team. API level 21.

**4. Team memory (built).** A folder per team in company memory (`teams/<team id>/`). A member's prompt lists its team's pages and those of the teams it sits in, next to company memory. Members write there with the memory tools under the same trust rules; agents outside the team do not see it in their prompt. The memory screens show the folder with the team's name. API level 22.

## 7. Open decisions (with the recommendation)

1. **Team budget when a member moves** (milestone 2): count the month's spend by the members as they are now (recommended, simple and what the brief says), or by where each run was charged. Moving an agent between teams then moves its spend.
2. **A task given to a team whose agent above is paused or archived** (milestone 3): leave it waiting on the owner (recommended), or pass it up to the next agent above.
3. **Team memory and agents above** (milestone 4): the agent above a team reads its memory too (recommended: it manages the team), or only members.
4. **Can the agent above make or rename teams under it?** Not in milestone 1 (only the owner). Recommended: keep it so; ask again if agents need it.
5. **Duplicate names after an automatic move** (§8.3): allowed today. Recommended: keep it; the owner renames.

The owner answered 1–3 on 2026-12-09 as recommended (as they are now; waits on the owner; the agent above reads and edits), and kept 4 and 5.

## 8. Decided while building

1. Derived reporting is stored in `reports_to`, recomputed in the transaction of every change (§1), so nothing that reads the org tree had to learn about teams.
2. The cycle check is made on the result, not on the request: apply, recompute, check the team tree and the reporting tree, roll back on a loop.
3. Sibling names are checked only on the owner's create, rename and place. An automatic move (archive, team delete) may leave two teams of the same name in one place; nothing is renamed by itself.
4. "The teams under" an agent are the teams whose agent above it is (§3), so a team under a member's own team is that member's to move. Widened by `plan/23`: the tools reach every team below the agent; team memory keeps this rule.
5. `save_agent` never writes `team_id`, and never changes `reports_to` of an agent in a team, so an older read cannot undo a derived manager.
6. A team row in the app is drawn at its own depth in the outline; depth is still capped at 4 in CSS (`data-depth`).
7. The sidebar and Tasks name a nested team by its path ("Developers › Frontend"), since a team with no people of its own has no heading there.
8. The terminal UI shows teams and moves an agent (`m`, through `confirm.rs`); making, renaming and deleting teams is the app's. A team's line there says "One agent, under Cora."
9. The agent's page in the app hides **Works on its own** while it is in a team, and its **Team** line is not drawn for an agent on its own.
10. **Team budget** (milestone 2). `Budget.team_id` and `BudgetIncident.budget_team_id`; one budget per team (`budgets_one_team`). Company migration `0017_team_budgets.sql` makes `budgets` and `budget_incidents` again for the new `CHECK`, the incidents' new table first so no incident is lost through `ON DELETE CASCADE`. A team budget applies to an agent whose team is the team or a team inside it (the chain of `parent_team_id`; a team under one of its members is not inside it), and counts the month's spend and unsettled runs of those agents as they are now. The team's people are read only when the company has a team budget; when they cannot be read the check fails and no run starts. Deleting a team deletes its budget in the same transaction. The agent above is not held by its team's budget. Home names no team-held agent among the things that need you (its own budget's slip would raise the wrong budget); since §8.13 it has one line per held team instead. The agent's page says "its team's monthly budget". Spending → Budgets has **By team** (the spend of the team's people now, and Set/Change), a team's sheet says "Budget: $0.50 of $2.00 this month" with a link to Spending, and the terminal UI's Budgets has a row per team after the agents.
11. **A task given to a team** (milestone 3). `tasks.assignee_team_id` (with a `CHECK` that it and `assignee_agent_id` are never both set) and `tasks.asked_agent_id`, the agent woken to pick, stored when the task is given to the team (company migration `0018_team_tasks.sql`, two `ADD COLUMN`s). The owner gives it through `tasks.create`/`tasks.update {assignee_team_id}` (both an agent and a team is `invalid`; setting one clears the other). One `assignment` wakeup goes to the agent above, only when it is active and not archived or deleted; otherwise `asked_agent_id` stays empty and the task waits on the owner. The scheduler runs that wakeup only while the task is still the team's, `asked_agent_id` is that agent, and it is still the agent above, so archiving or moving the team never wakes anyone else. When the asked agent's run ends, `asked_agent_id` is cleared: it is asked once, and a task it left with the team waits on the owner, as does a team at the top. The agent above picks with the 15th tool, `task_assign {task_id, agent_id}` (and `zerohead agent task assign`): only a task it was asked about, only a live agent in the team or a team inside it, never itself; the pick is a normal assignment that wakes that agent once. The asked agent may read and comment on the task (`task_in_scope`). Its prompt gets "## Given to your team" with the team's people. "Waits on the owner" is worked out in the app and the terminal UI (`teamTasksWaiting` in `web/src/lib/teams.ts`, `team_tasks_waiting` in `crates/tui/src/teams.rs`): open, given to a known team, and the asked agent empty, paused, archived, deleted or no longer the agent above. Home says "Pick an agent in Design." with a link to the task; Tasks counts it as waiting on you and says "Pick an agent", a team task the agent above is asked about sits under that agent and says "With its team"; the task's assignee menu offers the teams by their path (app: the task's Details and New task; terminal UI: the Details editor). The terminal UI's New task form offers no team. Deleting a team takes its tasks back to nobody.
12. **Team memory** (milestone 4). `teams` is a fifth top folder of every memory (`TOP_FOLDERS` in `crates/memory`); a page there is always `teams/<team id>/<page>.md`. The memory index version is 3, so an existing memory is indexed again once. One rule, `TeamMemory` in `crates/engine/src/memory.rs`: an agent reaches the folder of its team and of each team that team sits inside, and of every team whose agent above it is (so a member of Frontend reads Developers' pages, a member of Developers does not read Frontend's, and the manager of the agent above reads neither); an agent on its own, archived or deleted reaches none. Every other path keeps its rules. The four memory tools go through it: `memory_read` and `memory_write` (the low-trust proposal too) refuse a team folder the agent does not reach, in the same words whether or not the page is there, also for a team that does not exist; `memory_search` (asked for more, then cut to the limit) and `memory_list` leave those pages out. When the teams cannot be read the tools refuse. A run's prompt: the summary leaves out the pages the agent does not reach before it counts characters, and "## Your teams' memory" names each team it reaches with its folder and up to 30 page paths; when the teams cannot be read, no team page is shown and the run still starts. The owner reaches every folder (`memory.*`). The app (`teamMemoryPath`, `useMemoryPathWords`) and the terminal UI (`team_memory_path`) say a team's folder by its team's name ("teams/Design/brand.md") at level 22 on the pages list, a page, search, changes and proposals. Kept as they were: a deleted team's pages stay in memory, reached by no agent and seen by the owner; handoffs of a team's task stay in the company's `handoffs/`; the owner's New page offered no team folder until §8.13. The agent asked about a team's task (milestone 3) may read it, comment and pick, but not change its status.
13. **Fix round** (2026-12-09, API level 23). The review of milestones 2–4 and the owner's three answers:
    - **A spent ask is cleared where it happens.** `settle_asks` in `settle` (every team change, archive included) clears `asked_agent_id` when the asked agent is no longer the agent above its team, or is archived or deleted; restart recovery (`fail_orphaned_runs`) clears it for a run cut short. Moving the team back asks nobody again. A paused agent above keeps its pending wakeup and picks when resumed; meanwhile the apps show the owner the task, and if the owner picks first the wakeup is dropped. So the owner is asked whenever no agent will pick, and nobody extra is woken.
    - **Team changes announce what they changed.** `TeamsChanged.tasks`: deleting a team, and any ask cleared, sends `task.updated`; `Engine::announce_teams` (used by `teams.update`, `teams.delete`, `agents.update`, `move_to_team`, and archive when teams moved) also works out the budget holds again, so a team budget's holds follow at once.
    - **Team-budget holds show.** "Held, team budget used up" on agent lines and task states (app and terminal UI); the terminal UI's agent page says "Held: its team's monthly budget is spent." Home has one line per team budget that holds anyone, "Design has used up its budget, and its agents are held." with **Raise Design's budget**, opening the same Raise budget form (the owner's answer 1; the app at level 20, the terminal UI on `b`).
    - **The owner writes in a team's folder.** New page (app and terminal UI) offers each team's folder after the company's, named by its team ("teams/Design/ — Design's memory"), in company memory at level 22; it is written with `memory.write` like any page (answer 2).
    - **Budget events.** `budget.updated {budget}` after `budgets.set`, `budget.deleted {budget_id}` after `budgets.delete` and when a team or an agent is deleted with its budget, every scope (answer 3). The app updates its budgets list in place and the terminal UI its budgets; neither gates on the level, since an older computer only never sends them.
    - **The terminal UI** names a team's folder in memory changes and proposals, says "Given to Design" on a team's task, "Pick an agent" or "With its team" as its state, and counts a team's task that waits on the owner under Waiting.
