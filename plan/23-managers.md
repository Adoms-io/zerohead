# 23. Managers manage their part of the tree

Status: decided by the owner on 2026-12-09. Not built yet.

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
