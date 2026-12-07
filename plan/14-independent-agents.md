# 14: Agents that work on their own

An agent that reports to the owner directly can be set to work on its own: it gets its own memory and stays outside the team.

> **Status (2026-12-07): approved, being built.** The owner, on 2026-12-07, after asking how to have several assistants that report to them directly: "if an agent is independent there should be an option where it should have independent memories and settings as well." The owner left every decision below to the build.

## 1. What exists today

An agent with no manager already reports to the owner. But every agent reads and writes the same company memory (`<company dir>/memory`, one git repository), its prompt says it works "at a company", handoff pages go to company memory, and it sits in the org tree where others can report to it.

## 2. The setting

`Agent.independent: bool` (company migration `0011_agent_independent.sql`, default false), set on `agents.create` and `agents.update`. Shown as **Works on its own**.

- Only an agent with no manager can work on its own. `agents.update` refuses a manager for an agent that works on its own, and refuses turning it on for an agent with a manager: "Bo works on its own. Turn that off before giving it a manager." (`invalid`).
- Nobody can report to an agent that works on its own (the same kind of refusal), so it stays outside the team.

## 3. What changes for an agent that works on its own

**Its own memory.** A memory repository of its own at `<company dir>/agents/<agent id>/memory` (the memory crate, opened on the agent's folder: same git history, search, proposals and Undo). For this agent:
- `memory_search`, `memory_list`, `memory_read` and `memory_write` use its own memory only; it cannot read company memory, and no other agent can read its memory;
- the memory quoted in its prompt comes from its own memory, under the heading "Your memory";
- the handoff page written when it finishes a task goes to its own memory;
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

Engine: the prompt's framing and "Your memory" section, handoffs to its own memory. Server: the four memory tools use only its own memory and cannot reach company memory (and the reverse for other agents), the `memory.*` methods with `agent_id`, the refusals of §2, switching on and off keeps both memories, the end-to-end gate. Web: the Team group, the Memory section and screens with `agent_id`, the switch on the agent's settings. Terminal: the detail line and the switch.
