# 23. Managers manage their part of the tree

> **Status (2026-12-09): built** on branch `feature/116-managers` (build 116). API level 24 and company migration `0020_delete_requests.sql`. §8 lists what was decided while building.

The owner's words (2026-12-09): "a managing agent can also delete or archive the sub agent that it has control over and also add the tools for managing of the team for the main agent so they can move the agents around and stuff. So that means if someone is three layers above and someone from first layer can ask second layer and then they can forward it to the third layer that they want to move to another team for example and then they should be allowed to move things like that should work."

## 1. The owner's answers

1. **Reach: everyone below it.** A managing agent acts on any agent below it, at any depth. Its teams are any team below it, at any depth. Today it only reaches the teams directly under it (`plan/22` §8.4).
2. **Removing.** An agent archives an agent below it at once. Archiving can be undone. Deleting for good is a request that waits for the owner's approval on Home and in Approvals, like a hire (`plan/21`).
3. **Team tools.** For the teams below it, an agent can:
   - create a team;
   - rename a team;
   - move a whole team to another place;
   - delete a team;
   - restore an agent below it that was archived.

## 2. Below an agent

`below(A)` is the set of agents whose chain of `reports_to` reaches A. It never contains A itself. Reporting is already derived from teams and kept in `reports_to` (`plan/22` §8.1), so one walk of `reports_to` covers teams and plain reports alike.

`teams_below(A)` is every team whose agent above is A or is in `below(A)`. It also includes every team inside such a team.

An archived or deleted agent is never in `below` and never acts. An agent that works on its own reports to the owner and has no one below it, so this changes nothing for it.

The rules about loops stay as they are: `settle` recomputes reporting in each transaction and refuses a loop. A tool call that would make a loop is refused with the store's words, and nothing changes.

## 3. Tools (the server's `/mcp`, so the agent CLI gets them too)

Every tool:
- needs no approval, except `delete_agent`;
- wakes nobody;
- is written to the activity log with the agent as the actor;
- sends the same events as the owner's matching method.

Every refusal names what the caller can reach, the way `move_to_team` does today ("The teams below you: …").

| Tool | What it does | Limits |
|---|---|---|
| `move_to_team {agent_id, team_id?}` (widened) | Moves an agent in `below(A)` into a team in `teams_below(A)`. Leaving out `team_id` takes the agent out of its team. | The agent cannot be A. Taking an agent out of its team keeps it reporting to the agent above that team, as today. |
| `team_create {name, parent_agent_id? \| parent_team_id?}` | Makes a team. | It is placed under A, under an agent in `below(A)`, or inside a team in `teams_below(A)`, never at the top. Sibling names are checked as for the owner. |
| `team_update {team_id, name?, parent_agent_id? \| parent_team_id?}` | Renames a team in `teams_below(A)`, or moves it to a new place. | The new place follows the same rule as `team_create`. |
| `team_delete {team_id}` | Deletes a team in `teams_below(A)`. | Its people and the teams inside it move up, as for the owner. Its budget and its tasks follow the owner's rules (`plan/22` §8.10, §8.11). |
| `agent_archive {agent_id, reason}` | Archives an agent in `below(A)` with the existing archive (`plan/12`). | It stops the agent, unassigns its open tasks and moves its reports up. Its routines pause. It cannot archive A. The reason goes in the activity log. |
| `agent_restore {agent_id}` | Restores an archived agent. | Only an agent whose kept `reports_to` is A or an agent in `below(A)`. It comes back paused, as today. It never restarts work by itself. |
| `delete_agent {agent_id, reason}` | Raises an approval of kind `delete_agent` for an agent in `below(A)`. The agent may be archived or not. | Approve deletes it with the owner's delete, after checking again in one transaction: the agent still exists and the asker is still active and still above it. Reject changes nothing. The decision wakes the asker once, as a hire's does. At most 3 such requests per asker wait at a time, and none for an agent that already has one waiting. |

`task_assign` and the scope of `task_get` keep their rules.

`task_create` still gives work only to the asker's direct reports. A request travels down the chain one manager at a time, and each manager can act on its own part of the tree. The top agent can also act directly, because its reach covers everyone below it.

## 4. The owner's side

- **Approvals:** an approval of kind `delete_agent` shows the agent's name and its role, the asker and the reason. Approve is a confirmation, as for a hire, on Home and in Approvals. The app shows it whenever an approval carries `delete` (no level check). The terminal UI shows it too.
- **The record:** every action in §3 is in the activity log by the agent's name. Home needs no new line: archiving already shows the agent in Team's Archived row with its delete date.

## 5. Protocol

API level 24:
- the tools above;
- the approval kind `delete_agent`, with `Approval.delete {agent_id, name, title}`;
- `Actor::Agent` on the team and archive activity rows.

There is no company migration unless the build needs one. Approvals already hold their kind and a JSON payload.

## 6. Spending safety

Nothing here starts a run.
- Archive stops one.
- Restore leaves the agent paused.
- A delete approval wakes only the asker, once.
- Team changes refresh the budget holds through `Engine::announce_teams`, as the owner's changes do.

## 7. Tests

- The store's `below` and `teams_below`, with three layers and a loop attempt.
- Each tool's scope from the server: allowed at depth 3, refused one step outside, refused on itself.
- The delete approval: approve, reject, re-check after a move, and the cap.
- The fake agent's scenario that moves an agent two layers down.
- A web test for the delete approval card.

## 8. Decided while building

1. **A migration after all.** Approvals had typed columns (`external`, `hire`), not a generic payload, so `0020_delete_requests.sql` adds `approvals.delete_agent`, JSON `{agent_id, name, title}` as the agent was when asked (`Approval.delete`, `DeleteRequest`). The kind `delete_agent` is reserved: `approval_request` refuses it, as it refuses `hire_agent`.
2. **One reach, read in the change's transaction.** `Reach` in `crates/store/src/company/teams.rs` is `below(A)` (live agents whose `reports_to` chain reaches A) and `teams_below(A)` (teams whose agent above is A or one of them, which covers the teams inside them). Every tool's check reads it in the same `IMMEDIATE` transaction as its change. `teams_led_by` is unchanged and still decides team memory (`plan/22` §8.12) and nothing else here.
3. **An archived agent is reached by its kept manager.** Archiving leaves an agent's own `reports_to` as it was, so `agent_restore` and `delete_agent` accept an archived agent whose kept manager is the caller or below it (`Reach::covers`).
4. **`team_create` with no place** puts the team under the caller. `{}` (the top) is refused. `team_update` with no place only renames.
5. **Approving a delete of a live agent** archives it and deletes it in one transaction (the owner's delete needs it archived), as the owner, with "Deleted on Cora's request." as the archive's reason. When it is working, the decision is refused as the archive refuses it ("Tim is working. …") and the approval stays pending, so the owner can approve again later. A failed re-check (the agent is already deleted, the asker is archived or deleted, or the agent is no longer below it) answers it rejected with "Not deleted: …", followed by the owner's own reason when given, and the asker is still woken once.
6. **"The asker is still active"** is read as live: not archived and not deleted. A paused asker's request can still be approved; its wakeup waits for its resume, as every approval's does.
7. **The cap** is 3 delete requests waiting per asker (`MAX_PENDING_DELETES`, `crates/engine/src/managers.rs`), and one waiting per agent across all askers. The general limit of 5 waiting approvals per agent still applies.
8. **The delete approval's details are the reason itself**, and its title "Delete Tim"; it has no task, so it blocks none.
9. **The owner's `teams.*` and the tools share one engine path** (`Engine::create_team`, `update_team`, `delete_team` with an optional caller), so both send the same events, a team's `budget.deleted` included.
10. **The prompt's "## Your teams"** now lists every team below the agent, each with where it sits when not directly under it ("Lab, under Tim", "Frontend, inside Developers"), and one paragraph naming the tools. It is drawn only when a team is below the agent; an agent with plain reports and no team finds the tools in its tool list.
11. **Refusals name the reach**: "Zed is not below you. The agents below you: …", "… is not a team below you. The teams below you: …", and for restore "The archived agents you can restore: …". An agent's name is said when it exists, its id otherwise.
12. **A manager can lift a team-budget hold** by deleting the team or moving its people out: the plan gives it those tools without approval, so this follows. Every such change works out the holds again (`Engine::announce_teams`); nothing starts a run.
13. **The fake agent's scenario `move_team`** calls `move_to_team` once with the agent and team from its environment (`crates/server/tests/managers.rs` moves an agent two layers down with it).
14. **"What happened"** says a `delete_agent` call as "Asked you to delete an agent." in the app and the terminal UI. The other new tools are said as an unknown tool is, as `move_to_team` was.
15. **Approve on the delete of a working agent** is refused as `invalid` ("Dee is working. Cancel its run or wait for it to end. Then approve again."), not `conflict`: the app and the terminal UI read a `conflict` on `approvals.decide` as "already decided". The request stays pending, and nothing is archived. The terminal UI's approve dialog and the approval's page say what a delete removes, as Home's line does.

## 9. Build 120: pause, resume, and delete without asking (API level 28)

The owner asked on 2026-12-10 for managers to pause, resume, archive and delete the agents below them.

1. **`agent_pause` and `agent_resume`** take `agent_id` and an optional `reason`. They work on a live agent in the caller's `reach.below`, never on the caller itself. The owner's status-only `agents.update` and these tools go through one path (`CompanyDb::set_agent_status_as`, `Engine::set_agent_status` / `set_agent_status_by`). The tools log `agent.paused` and `agent.resumed` with the actor `agent:<id>`. Neither tool starts a run. After a resume, pending work runs as it does after the owner's resume. The refusals: "You cannot pause yourself.", "Tim is already paused.", "Dee is archived. Restore it first.", "Zed is not below you. …".
2. **`agents_delete_without_approval`** is a company setting, off by default (migration `0024_delete_without_approval.sql`). With it on, `delete_agent` archives the agent if it is live and deletes it, in one transaction. This is the same path as Approve on a delete request (`archive_and_delete_in`). The activity records the reason and `without_approval`. With the setting off, a delete is a request for the owner, as before.
3. The switch sits in Settings → Hiring as "Managers delete agents below them without asking you", shown only at level 28. The terminal UI shows neither company switch.
4. The prompt names the new tools to every agent with agents below it, even one with no teams: "Pause or archive only when the work calls for it; delete only an agent that will never be needed again."
