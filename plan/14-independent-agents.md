# 14: Agents that work on their own

An agent that reports to the owner directly can be set to work on its own: it gets its own memory and stays outside the team.

> **Status (2026-12-07): built** (API level 10, company migration `0011`, after the archive's level 9 and migration `0010`; merged with the archive, `plan/12`, on the branch `feature/94-independent-agents-merged`): the server, the engine, the four memory tools, the `memory.*` methods with `agent_id`, the app's screens and the terminal UI's line and switch. What was decided while building is in §7. Its tool grants include Composio toolkits (`plan/11`, API level 11), granted like any other agent's. The owner, on 2026-12-07, after asking how to have several assistants that report to them directly: "if an agent is independent there should be an option where it should have independent memories and settings as well." The owner left every decision below to the build.

## 1. What exists today

An agent with no manager already reports to the owner. But every agent reads and writes the same company memory (`<company dir>/memory`, one git repository), its prompt says it works "at a company", handoff pages go to company memory, and it sits in the org tree where others can report to it.

## 2. The setting

`Agent.independent: bool` (company migration `0011_agent_independent.sql`, default false), set on `agents.create` and `agents.update`. Shown as **Works on its own**.

- Only an agent with no manager can work on its own. `agents.update` refuses a manager for an agent that works on its own, and refuses turning it on for an agent with a manager: "Bo works on its own. Turn that off before giving it a manager." (`invalid`).
- Nobody can report to an agent that works on its own (the same kind of refusal), so it stays outside the team.

## 3. What changes for an agent that works on its own

**Its own memory.** A memory repository of its own at `<company dir>/agents/<agent id>/memory` (the memory crate, opened on the agent's folder: same git history, search, proposals and Undo). For this agent:
- `memory_search`, `memory_list`, `memory_read` and `memory_write` use its own memory only; through them it cannot read company memory, and no other agent can read its memory (a property of zerohead's tools, not a file-system sandbox: §7);
- the memory quoted in its prompt comes from its own memory, under the heading "Your memory";
- the handoff page written when it finishes a task goes to its own memory (no longer: since build 115 no run writes a handoff page, `plan/06` decision 89);
- the introduction task tells it to read its own memory (empty at first) and to ask the owner what it should know.

**Its own framing.** Its prompt says it works directly for the owner through zerohead, not "at a company", and leaves out anything about the team.

**Its own settings** are the ones every agent already has, now said on its page: its own budget (the company's budget still applies to everything, because it is the owner's overall cap), its own working folder (`agents/<id>/`, as today), its own tool grants. The page suggests a budget when it has none.

**Switching.** Turning it on: company memory is unchanged; from the next run the agent uses its own memory. Turning it off: its own memory is kept and still shown on its page; the agent uses company memory again. Nothing is copied either way.

## 4. The owner's view

- **Team** shows agents that work on their own in a group of their own, "On their own", after the tree.
- **Their page** has a **Memory** section that opens their memory with the same screens as company memory (pages, a page, changes with Undo, proposals for a low-trust agent), at `/agents/:id/memory`.
- **Home** counts their proposals waiting for review with the rest.
- The New agent sheet (`plan/13`) has the **Works on its own** switch when the manager is You.
- **Terminal UI**: the agent's detail shows "Works on its own" and the edit form can switch it; its memory is read in the app.

## 5. Protocol

`API_LEVEL` 10. `Agent.independent` (omitted when false). Every `memory.*` method takes an optional `agent_id`; with it, the method works on that agent's own memory (`invalid` when the agent does not work on its own and has no memory of its own yet). Events `memory.*` carry `agent_id` when they are about an agent's own memory. The app sends `independent` and `agent_id` only at level 10 (`INDEPENDENT_API_LEVEL`). Deleting the agent (`plan/12`) removes its memory with its folder.

## 6. Tests

Engine: the prompt's framing and "Your memory" section, handoffs to its own memory (handoffs removed in build 115). Server: the four memory tools use only its own memory and cannot reach company memory (and the reverse for other agents), the `memory.*` methods with `agent_id`, the refusals of §2, switching on and off keeps both memories, the end-to-end gate. Web: the Team group, the Memory section and screens with `agent_id`, the switch on the agent's settings. Terminal: the detail line and the switch.

## 7. Decided while building (2026-12-07)

- **What isolation means.** The memory tools, the prompt's memory, the handoffs and the decision pages reach only the caller's own memory: for an agent on its own, its memory; for every other agent, company memory. Each MCP call reads the agent's setting again, so switching takes effect on the next call. This is a property of zerohead's tools, not of the file system: agents are not sandboxed, and an agent can still read another folder on the computer by path, as today.
- **Where it lives.** `MemoryRepo::open(<company dir>/agents/<agent id>)` makes `memory/`, `memory-index.sqlite` and `memory-pending/` inside the agent's own folder. It is made on the first use while the agent works on its own, never by a `memory.*` call for an agent that has none.
- **Refusals** (`invalid`), checked on the agent as it will be after the change: a manager while turning it on, "Bo has a manager. Move it to report to you before it works on its own."; a manager for an agent that works on its own, "Bo works on its own. Turn that off before giving it a manager."; someone reports to it, "Cy reports to Bo. Nobody reports to an agent that works on its own: move Cy first."; a new agent with a manager under an agent on its own, "Bo works on its own, so nobody can report to it."; `agents.create` with both `independent` and `reports_to`. `memory.*` with the `agent_id` of an unknown agent is `not_found`; of an agent that is not on its own and has no memory of its own, `invalid` ("Bo does not work on its own and has no memory of its own").
- **Decisions.** When the owner decides an approval asked by an agent on its own, the decision page goes to that agent's memory, with the rest of its memory.
- **Fail closed** (fix round). When the engine cannot read an agent's record, it writes no decision page and no handoff anywhere, never falling back to company memory. An agent's own memory is opened only after the agent is read from the company's database, on every call, so nothing is cached or made on disk for an unknown agent. Memory errors that apply to either memory say "memory", not "company memory".
- **The introduction** of an agent on its own is titled "Get to know the owner and write your instructions": its memory is empty at first, it asks the owner with `task_comment`, writes its instructions with `set_my_instructions`, sets the task to `in_review` while it waits, and saves what it learned to its memory when it is woken again.
- **Tool descriptions** stay the same for every agent ("company memory, or your own memory when you work on your own"), so switching never changes the tool list mid-session.
- **The app.** Team's group "On their own" lists them after the tree with "Works for you, with its own memory."; a manager list never offers an agent on its own. The switch is in the agent's settings form (`AgentForm`), shown only when Reports to is the owner and only at level 10. The agent's page says "Works on its own, for you", suggests a budget when it has none, and has a Memory section (pages, an amber link to what waits for review); it stays after switching off while the memory exists. Its memory uses the same screens, at `/agents/:id/memory`. A task of an agent on its own links its handoff and the pages it read inside that memory. Home and the sidebar count the proposals of agents on their own with the company's, and Read it opens that agent's review. An approval's decision page link stays for company memory only.
- **The terminal UI** shows "Works on its own" on the agent's page and the switch in the edit form (sent only at level 10); it does not show an agent's own memory, and it ignores memory events about one.
- **Proposals of an agent switched off** stay in its memory and are shown on its page, not counted on Home.
- **With the archive** (`plan/12`, merged on 2026-12-07). An archived agent that works on its own keeps its memory: the owner reads it from the agent's page and its memory screens, which say "Sol is archived. Its memory can be read; restore Sol to change it." and offer nothing that writes; the server refuses every write to it (`conflict`), and it never runs, so its memory tools are never used. Deleting it removes its memory with its folder (the engine forgets the open memory first); every `memory.*` with its `agent_id` is then `not_found`, and nothing makes the folder again. Archiving one moves nobody (nobody reports to it), and restoring an agent never gives it a manager that works on its own, even when that manager switched while it was archived. The memory screens name the agent from `agents.get`, so an archived agent's memory keeps its name; for a deleted agent they say "Sol, deleted was deleted for good, and its memory with it." and ask nothing, and its page has no Memory section. The handoff written after a run's end is recorded is skipped when the agent was archived in between, so its own memory stays as it was.
