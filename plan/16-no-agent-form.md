# 16: No full agent form

The full agent form goes. An agent is made by the steps and changed on its own page, one line at a time.

> **Status (2026-12-08): approved by the owner, and built the same day.** The owner, on 2026-12-08, about the form **More settings** and **Edit** opened: "The full form shouldn't exist at all." Shown the list of what only that form did, with one recommended replacement per line (§1), the owner answered: "Follow the recommendations." This plan replaces `plan/13` §5. API level 14 (`paused` on `agents.create`); no migration. The terminal UI keeps its own forms.
>
> Decided while building: see §6, which ends with what the review of this build changed.
>
> **Changed later on 2026-12-08 (§7), on the owner's words about 0.6.1:** "Don't show `A program` and `A web service`... Model selection needs to be a dropdown, same for tools and maximum turns." The tool step offers only connected tools and OpenRouter again, so **the app creates agents only for a connected tool**; a program or a web service is made in the terminal UI or through the protocol, and an existing one is still shown and changed on its page. On the agent's page, a setting with a known short list is a menu. Web only: no API level, no migration. §7 ends with what the review of those menus changed (items 14 to 21).

## 1. What the form did, and where each thing goes

| Only the full form did this | Its new home |
|---|---|
| Every edit of a saved agent (**Edit**, **Edit instructions**) | Each line is edited in place on the agent's page; there is no Edit button (§2) |
| Setting a command, environment, trust or heartbeat before the first run | A switch on the last step: **Wait before its first run** (§4) |
| Creating an HTTP or process agent | Not in the app (§7, the owner's choice of 2026-12-08): the terminal UI's form (**More settings**) or the protocol makes one. ~~Two more choices on the tool step, **A program** and **A web service**~~ were built and removed the same day |
| Creating an agent while no tool is connected | As the steps do: they ask the owner to connect one first (§3) |
| Creating an agent on a computer below level 6 | The steps, without the introduction (§3) |
| **More settings** on the first step | Removed |

`AgentForm.tsx`, `AgentFormScreen.tsx`, `form.css` and their tests are deleted. The per-tool settings (`web/src/lib/agentSettings.ts`) and the secrets list (`SecretListEditor`) stay and are what the page uses.

## 2. Editing in place on the agent's page

`web/src/pages/AgentDetailPage.tsx` draws the agent's lines with `web/src/components/agent/AgentLines.tsx`. The lines are, in the page's order: **Instructions**; under **Settings**, Name, What it does, Reports to, Works on its own, Wakes (the heartbeat), Memory trust, and Budget, which is shown and set on the budgets screen; under **How it runs**, Runs on, Use OpenRouter, each setting of its tool (`agentSettings.ts`) and its Environment or Headers.

- **A line is a button.** Pressing it (or Enter on it) turns it into its field. Enter or a quiet **Save** saves it; Esc or **Cancel** puts it back. Instructions is a long field, so Enter makes a new line there and it has its own **Save** and **Cancel**; it keeps "Written by <name> on <date>".
- **One line is edited at a time.** While a line is changed and not saved, leaving the page asks the app's "Discard unsaved changes?" (`UnsavedGuard`), and so does opening another line.
- **Each save is one `agents.update` with only what changed.** A name sends `name`, a heartbeat sends `heartbeat_interval_s`. Nothing else is sent: not the status, not the settings. A save with nothing changed sends nothing and closes the line. One press sends one call.
- **A tool's setting sends the tool's whole settings**, because `agents.update` replaces `adapter_config` as a whole. They are built when the owner saves, from the agent as it is saved then plus the one line that changed, with every kept secret as `{"set": true}`. So a change to the model cannot undo a variable another device added a moment before.
- **A tool with no adapter yet** shows its saved command and model, read-only, and its settings are never sent. **Runs on** still lets the owner move it to another tool.
- **When the agent changes underneath.** If the saved value of the open line changes while it is open (`agent.updated` from another device), the line says "This changed on another device." with **Load the saved value**. The list of secrets compares the saved names. When the computer answers that a kept value is no longer saved, the same notice shows.
- **Changing what it runs on** asks first: "Change what Ada runs on?" with **Change to Codex** and **Keep Process**. For a program or a web service the line asks for the one required line (Command, Address) before the question, since the computer refuses those tools without it. Confirming is the save: one `agents.update` with the tool and its new settings. The other settings are then edited on the page.
- **Reports to** offers You and the team: nobody below the agent, nobody on their own, nobody archived. **Works on its own** shows only for an agent that reports to You, at level 10.
- **A setting with a known short list is a menu** (§7): Model, the tools lists, Pi's provider, OpenCode's agent. (Maximum turns and the two "Load my…" switches were removed on 2026-12-09, API level 16.)
- **Kept from the form:** the OpenRouter switch and its key notice, the "not connected" notice, the limit line, every hint that carries a warning ("it is not sandboxed", the address is not a secret, a saved value is never shown again, the short-value warning, Cursor's notes).
- **An archived or deleted agent's page edits nothing**: its lines are plain text.
- **No Edit button and no Edit instructions button.** Pause, Resume, Run now and Archive stay.
- **The look** is the page's own (`team.css`): no boxes, hairlines between lines, one calm column.

## 3. The steps

`web/src/components/NewAgentDialog.tsx`.

- **More settings is gone.** The first step's bottom bar has Cancel and Next.
- **The tool step offers the connected tools and OpenRouter, and nothing else** (§7). **A program** and **A web service**, which this plan first put there, are gone with their one-line questions.
- **No tool connected:** the step says "No agent tool is connected yet. Connect one first so this agent can run." with the link to Agent tools, as before. It has no card, and Create (or Next) waits.
- **Below level 6** the steps open too (the full form used to). They send no `introduce` and show no switch.

## 4. Wait before its first run

A switch on the last step, off by default, shown at level 14. Under it: "It is made paused. Its introduction starts when you resume it."

- With the switch on, `agents.create` is sent with `paused: true` and `introduce: true`. The agent is created **paused** in the same transaction as its introduction task and that task's one wakeup. The scheduler leaves a wakeup pending while its agent is not active (`crates/engine/src/scheduler.rs`), so nothing runs.
- **Resume** (`agents.update {status: "active"}`) makes no wakeup of its own. The pending one starts the introduction, once.
- After such a create the agent's page opens. It says the agent is paused and that Resume starts its introduction. "<name> is reading company memory…" does not show while it is paused.
- `paused: Option<bool>` on `AgentsCreateParams` (`crates/core/src/rpc.rs`), `NewAgent.paused` in the store. `API_LEVEL` 14.

## 5. Tests

- Unit: `web/src/pages/AgentSettings.test.tsx` (each kind of line, secrets, exact params of each save, one call per save, the stale notice, the guard, the tool change question, archived means read only), `NewAgentDialog.test.tsx` (no program and no web service whatever is connected, the switch and its gate, below level 6, no More settings); the menus in `AgentSettings.test.tsx` and `web/src/lib/agentSettings.test.ts` (§7).
- Server: `crates/server/tests/onboarding.rs` (a paused agent created with `introduce: true` has no run until it is resumed, then exactly one); the store's test that the paused agent, its task and its wakeup are made together.
- Browser: `web/e2e/agent-settings.spec.ts` is the edit-in-place spec, with pictures in both themes at desktop and phone. The specs that made their agents through the form make them through `rpc` or the steps.

## 6. Decided while building

Nobody was asked; each of these was decided in the build and is listed in its report.

**The steps**

Items 1, 2, 4, 5, 6, 23, 25, 27 and 31 speak of **A program** and **A web service**. Those two cards are gone (§7); what the items say of the rest still holds, and the tool step is still always there.

1. **The tool step is always there.** With A program and A web service there is never exactly one choice, so the step is no longer skipped, and the first step's "Runs on Claude Code" line with its limit went: the tool step says both.
2. **With no tool connected nothing is chosen for the owner.** The step says "Connect one first", and Create (or Next) waits until the owner picks A program or A web service and types its line. The two cards also show while the tools are being checked and when they could not be.
3. **Below level 4** the computer has no `harness.list`, so every CLI tool is a card, as the full form's list was.
4. **A program and a web service get the introduction too** (`introduce: true`). The line about the first run says only "Its first task is to read your company's memory and write its own instructions.": whether a script does that is the script's business.
5. **A program's card says "It runs on this computer as you; it is not sandboxed."** under its hint. A web service's address must start with `http://` or `https://` before Create is offered; the computer still refuses an address with a user name or password.
6. **The step's line under the title** is "A tool you connected on this computer, or a program or web service of your own." The address hint says "put keys in its headers", since the steps have no headers below it.
7. **With the switch on there is no "Meet <name>".** Nothing is working yet, so the agent's page opens at once.
8. **Below level 6** "Meet <name>" says "Give it a task when you are ready." and shows no working face.
9. **`paused` works without `introduce`:** the agent is simply made paused. In the store it is a field of `NewAgent`, so both ways of making an agent share one insert.

**The agent's page**

10. **Three groups, in this order:** Instructions, Settings, How it runs. One quiet sentence, "Press a line to change it.", and a pencil that shows on the line under the pointer or the focus (always, on a phone).
11. **The trust line is named "Memory trust"**, not "Memory": the page already has a Memory section for an agent's own memory.
12. **Status is not a line.** Pause and Resume are the buttons they were.
13. **A save with nothing changed sends nothing** and closes the line.
14. **Reports to, for an agent that works on its own, also sends `independent: false`** in the same call and says so under the field ("Sol stops working on its own when it reports to someone."): the computer refuses a manager for such an agent.
15. **A setting that is on or off opens as a switch with Save.** It is not flipped by one press: every change on this page is one deliberate save.
16. **Every setting of the tool is a line**, set or not. One that is not set says so quietly ("Not set", the default's name, "Off").
17. **The tool's notes** are under a closed "How Claude Code runs", so the page at rest is lines alone.
18. **Runs on:** the question no longer says "Nothing changes until you save", because confirming is the save. **Keep Process** leaves the line open with the choice still made.
19. **A stale list of secrets cannot be saved** until the saved one is loaded, since saving it would bring back a name another device removed. Any other stale line can still be saved: the notice is there, and the owner's value wins.
20. **"No saved value to keep":** the line asks the computer for the agent again. A list of secrets then starts over from what is saved; any other line keeps what was typed and can be saved again.
21. **In Instructions, Ctrl+Enter or Cmd+Enter saves**; Enter alone is a new line.

**The rest**

22. **The terminal UI is unchanged.** Its two `agents.create` calls send no `paused`; it has no switch.
23. **Browser tests** that only need an agent make it through the protocol (`createAgent` in `web/e2e/helpers.ts`: Claude Code with the fake agent as its command). `agent-settings.spec.ts` makes its program through the steps, with Wait before its first run, sets its environment on its page and then resumes it.
24. **Deleted with the form:** `AgentSettingsView.tsx` (the lines show the settings), `rowsFromConfig` and the page's `.fact*` rules, none of which anything else used, and `openOtherSettings` in the browser tests' helpers.

**From the review of the restored steps** (it was written of `ba3043e`; these are its findings that still held here)

25. **No switch on the last step until a tool is chosen.** With no agents yet the tool step is the last one. While nothing is connected or the tools are still being checked, and neither A program nor A web service is picked, that screen only asks to connect a tool: **Works on its own** and **Wait before its first run** are not drawn until a tool is chosen.
26. **Esc or Cancel between the press of Create and its answer does nothing.** `submitting` arrives a render after the press, so closing also looks at the flow's own latch. After a create that failed the flow closes as before, and on "Meet <name>" too.

**From the review of this build** (`1a1e216`)

27. **The tool cards are one tab stop, always.** While no card is chosen (nothing connected, the tools still being checked, or not known), the first card takes Tab; before, none did, and a keyboard could not reach **A program** or **A web service**.
28. **Turning Use OpenRouter off drops the model typed while it was on.** The field is hidden, and a hidden field holds nothing: off as it was saved is no change, so Save sends nothing and leaving asks nothing.
29. **After "no saved value to keep", Load the saved value asks the computer apart from the page's own query** (`useReloadAgent`). A list of secrets starts over from the answer, whether its names are the ones from before or not. An answer that does not come is said on the line ("Could not load the saved value. Try again."), and the page and what was typed stay.
30. **An agent archived while "Change what Ada runs on?" is open:** the question closes unanswered, and nothing is sent.
31. **A tool card's name takes two lines when one is too short for it** ("A web service" on a phone); it is never cut short. On a phone the remove button of a new row in the list of secrets is 44 px wide as well as tall.

## 7. Changed on 2026-12-08: only connected tools, and menus for the tool's settings

The owner, the same day, with two pictures of 0.6.1: "Don't show `A program` and `A web service`... Model selection needs to be a dropdown, same for tools and maximum turns." Nobody was asked anything further; each of these was decided in the build and is listed in its report.

**The tool step**

1. **A program and A web service are gone**, with their Command and Address questions and the "it is not sandboxed" line. The line under the title is "An agent tool you connected on this computer."
2. **The app creates agents only for a connected tool** (or OpenRouter through Pi or OpenCode). An agent that is a program or a web service is made in the terminal UI (New agent, **More settings**, Adapter) or through the protocol; once made it is shown, given work and changed line by line in the app like any other. The terminal UI and the protocol did not change.
3. **The tool step stays always there**, even with one tool connected: it says which tool and which limit, and the first step did not get its "Runs on Claude Code" line back.
4. **With no tool connected, while the tools are being checked, or when they could not be checked, the step has no card at all.** It says so (with the link to Agent tools, or Try again) and Create waits, except when the tools could not be checked: Create then still makes the agent on Claude Code, as before this plan.
5. **Runs on, on an agent's page, still lists Process and HTTP.** It must show an existing program or web service as what it is, and moving an agent there is a change to an agent, with its own question, not a create.

**The menus** (`web/src/lib/agentSettings.ts`, `AgentLines.tsx`)

6. **Model, for every tool, is a menu:** **Default** first (nothing is sent), the tool's models, then **Other model…**, which opens a text field for any id. A saved id that is on no list is in the menu as itself, chosen. The lists and where each comes from are in `agentSettings.ts` (`MODELS`), each with its source and the day it was read; no agent tool was run to find them.
7. **Maximum turns** (Claude Code) is **No limit** (nothing is sent), 5, 10, 25, 50, 100, 200, and **Other…** for any whole number above 0. A saved number off the ladder shows as itself.
8. **Model and Maximum turns use the control Reports to and Permission mode use** (`Pick`: the browser's own select with the page's chevron), so the page has one kind of single choice.
9. **Allowed tools is renamed "Tools allowed without asking"**, because that is what Claude Code's `--allowedTools` does: it names tools that run without a permission prompt and does not limit which tools exist (that is `--tools`, which zerohead never passes). Under the default permission mode (`bypassPermissions`) nothing asks, so the list allows nothing more (naming a task-tracking tool such as `TodoWrite` still turns that tool on, which its item says); under a stricter mode a run has nobody to ask, and a tool that would ask is refused unless it is on the list. The line's hint says exactly this.
10. **It is a menu to tick names in** (the app's drawn menu, a Radix menu with checkbox items): Claude Code's built-in tools that ask for permission, the read-only ones, and `mcp__zerohead` (zerohead's own tools, which also ask in a stricter mode), each with a few words. A tick keeps the menu open. A saved rule that is not a plain name (`Bash(git:*)`, `Bash(git log *)`) is its own ticked item. **Add a rule…** opens a field for one more. Saving stores the same space-separated text as before; none ticked stores nothing, and the line says "None ticked: nothing is allowed ahead of time, and the permission mode alone decides."
11. **A list that is opened and saved untouched sends nothing**, even one stored with commas: the text is rewritten only when a tick or a rule changes it. A rule typed and not yet added is added by Save.
12. **The same menus elsewhere:** Pi's **Tools allowed** and **Tools blocked** (ticks, stored with commas as Pi takes them), Pi's **Provider** and OpenCode's **OpenCode agent** (one choice with **Other…**). Command, folders, Wakes, the model under Use OpenRouter, the environment and headers stay text.
13. **What the menus send passes the engine's checks unchanged** (`crates/engine/src/agent_config.rs`): text is trimmed and never empty, a number is above 0, and nothing on a list starts with `-`.

**The fix round, the same day** (after the review of the menus; web only)

14. **What the computer would refuse is said on the line before it is sent.** `settingProblem` (`agentSettings.ts`) holds the engine's rules for one setting among the agent's others: a number of turns is plain digits above 0 that a number can hold (`0x10`, `1e2`, `40.0` and `+40` are refused), text is at most 4096 bytes, a Cursor model does not start with `-` and is on one line, a Pi provider needs a model (said on whichever of the two lines is being saved, naming the other), and an OpenRouter model is `vendor/model` however the agent came to use OpenRouter. A value that is saved already is never refused by the app.
15. **A menu leaves out what the computer would refuse for that agent, and says why under it.** A Pi agent with OpenRouter as its provider is offered no model without a vendor and no **Default**; a Pi agent with another provider is offered no **Default**; a Pi agent with no model is offered no provider. **Other…** stays, and what is typed there is checked the same way.
16. **A refusal only the computer can make is shown in the line's words** (`refusalWords`): `adapter_config.model: is too long` reads "Model is too long." No line shows `adapter_config.…:`.
17. **A bracket that never closes swallows nothing.** `splitTicks` reads such a `(` as a plain character, so a list saved that way elsewhere (the terminal and the protocol take it as text) still shows each name after it as its own item, and ticking one stores the same text with that name added. **Add a rule…** and Save refuse a rule whose brackets do not match ("The brackets in this do not match. Every ( needs its )."); the rule stays in the field to be finished.
18. **A rule that is unticked stays in the menu**, unticked and under the focus, until the line closes, and ticked again it goes back where it was. Ticking back to the names that are saved is no change, however the saved text is written, so nothing is sent.
19. **A text box opened and left empty is not a change**: choosing **Other…** or **Add a rule…** and typing nothing asks no "Discard unsaved changes?". Saving it empty is still refused.
20. **Pi's tools menu also has `grep`, `find` and `ls`**, its read-only tools that Pi leaves off by default. `powershell` (Windows only) is typed through **Add a tool or pattern…**.
21. **The tick menu is at least as wide as the button it opens from**, and never wider than the window.
