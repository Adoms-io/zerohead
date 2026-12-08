# 16: No full agent form

The full agent form goes. An agent is made by the steps and changed on its own page, one line at a time.

> **Status (2026-12-08): approved by the owner.** The owner, on 2026-12-08, about the form **More settings** and **Edit** opened: "The full form shouldn't exist at all." Shown the list of what only that form did, with one recommended replacement per line (§1), the owner answered: "Follow the recommendations." This plan replaces `plan/13` §5. API level 14 (`paused` on `agents.create`); no migration. The terminal UI keeps its own forms.
>
> Decided while building: see §6.

## 1. What the form did, and where each thing goes

| Only the full form did this | Its new home |
|---|---|
| Every edit of a saved agent (**Edit**, **Edit instructions**) | Each line is edited in place on the agent's page; there is no Edit button (§2) |
| Setting a command, environment, trust or heartbeat before the first run | A switch on the last step: **Wait before its first run** (§4) |
| Creating an HTTP or process agent | Two more choices on the tool step, **A program** and **A web service**, each asking for its one required line (§3) |
| Creating an agent while no tool is connected | As the steps do: they ask the owner to connect one first (§3) |
| Creating an agent on a computer below level 6 | The steps, without the introduction (§3) |
| **More settings** on the first step | Removed |

`AgentForm.tsx`, `AgentFormScreen.tsx`, `form.css` and their tests are deleted. The per-tool settings (`web/src/lib/agentSettings.ts`) and the secrets list (`SecretListEditor`) stay and are what the page uses.

## 2. Editing in place on the agent's page

`web/src/pages/AgentDetailPage.tsx` draws the agent's lines with `web/src/components/agent/AgentLines.tsx`. The lines are: name, what it does, reports to, works on its own, runs on, each setting of its tool (`agentSettings.ts`), its environment or headers, memory trust, heartbeat, and instructions.

- **A line is a button.** Pressing it (or Enter on it) turns it into its field. Enter or a quiet **Save** saves it; Esc or **Cancel** puts it back. Instructions is a long field, so Enter makes a new line there and it has its own **Save** and **Cancel**; it keeps "Written by <name> on <date>".
- **One line is edited at a time.** While a line is changed and not saved, leaving the page asks the app's "Discard unsaved changes?" (`UnsavedGuard`), and so does opening another line.
- **Each save is one `agents.update` with only what changed.** A name sends `name`, a heartbeat sends `heartbeat_interval_s`. Nothing else is sent: not the status, not the settings. A save with nothing changed sends nothing and closes the line. One press sends one call.
- **A tool's setting sends the tool's whole settings**, because `agents.update` replaces `adapter_config` as a whole. They are built when the owner saves, from the agent as it is saved then plus the one line that changed, with every kept secret as `{"set": true}`. So a change to the model cannot undo a variable another device added a moment before.
- **A tool with no adapter yet** shows its saved command and model, read-only, and its settings are never sent. **Runs on** still lets the owner move it to another tool.
- **When the agent changes underneath.** If the saved value of the open line changes while it is open (`agent.updated` from another device), the line says "This changed on another device." with **Load the saved value**. The list of secrets compares the saved names. When the computer answers that a kept value is no longer saved, the same notice shows.
- **Changing what it runs on** asks first: "Change what Ada runs on?" with **Change to Codex** and **Keep Process**. For a program or a web service the line asks for the one required line (Command, Address) before the question, since the computer refuses those tools without it. Confirming is the save: one `agents.update` with the tool and its new settings. The other settings are then edited on the page.
- **Reports to** offers You and the team: nobody below the agent, nobody on their own, nobody archived. **Works on its own** shows only for an agent that reports to You, at level 10.
- **Kept from the form:** the OpenRouter switch and its key notice, the "not connected" notice, the limit line, every hint that carries a warning ("it is not sandboxed", the address is not a secret, a saved value is never shown again, the short-value warning, Cursor's notes).
- **An archived or deleted agent's page edits nothing**: its lines are plain text.
- **No Edit button and no Edit instructions button.** Pause, Resume, Run now and Archive stay.
- **The look** is the page's own (`team.css`): no boxes, hairlines between lines, one calm column.

## 3. The steps

`web/src/components/NewAgentDialog.tsx`.

- **More settings is gone.** The first step's bottom bar has Cancel and Next.
- **A program and A web service** are two more cards on the tool step, always there, whatever is connected. A program sends `process` and asks for **Command**; a web service sends `http` and asks for **Address**. Each asks only for that one line, with its hint from `agentSettings.ts`. The rest is set on the agent's page. There is no limit line for these two (`limitNote`).
- **No tool connected:** the step says "No agent tool is connected yet. Connect one first so this agent can run." with the link to Agent tools, as before. A program and A web service are under it and still create.
- **Below level 6** the steps open too (the full form used to). They send no `introduce` and show no switch.

## 4. Wait before its first run

A switch on the last step, off by default, shown at level 14. Under it: "It is made paused. Its introduction starts when you resume it."

- With the switch on, `agents.create` is sent with `paused: true` and `introduce: true`. The agent is created **paused** in the same transaction as its introduction task and that task's one wakeup. The scheduler leaves a wakeup pending while its agent is not active (`crates/engine/src/scheduler.rs`), so nothing runs.
- **Resume** (`agents.update {status: "active"}`) makes no wakeup of its own. The pending one starts the introduction, once.
- After such a create the agent's page opens. It says the agent is paused and that Resume starts its introduction. "<name> is reading company memory…" does not show while it is paused.
- `paused: Option<bool>` on `AgentsCreateParams` (`crates/core/src/rpc.rs`), `NewAgent.paused` in the store. `API_LEVEL` 14.

## 5. Tests

- Unit: `AgentLines.test.tsx` (each kind of line, secrets, exact params of each save, one call per save, the stale notice, the guard, the tool change question, archived means read only), `NewAgentDialog.test.tsx` (the two cards, the switch and its gate, below level 6, no More settings).
- Server: `crates/server/tests/onboarding.rs` (a paused agent created with `introduce: true` has no run until it is resumed, then exactly one); the store's test that the paused agent, its task and its wakeup are made together.
- Browser: `web/e2e/agent-settings.spec.ts` is the edit-in-place spec, with pictures in both themes at desktop and phone. The specs that made their agents through the form make them through `rpc` or the steps.

## 6. Decided while building

(Filled in as the build goes.)
