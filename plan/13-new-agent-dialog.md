# 13: A calmer New agent dialog

The New agent flow, redrawn as one small sheet instead of a full-screen, three-step wizard.

> **`plan/16-no-agent-form.md` replaces §5** (2026-12-08): the full agent form is gone. An agent is changed on its own page, line by line, and the steps have no More settings.

> **Status (2026-12-08): reversed by the owner.** The owner, on 2026-12-08: the default flow of steps "was fine"; the dialog they did not like is the one **More settings** opens (the full form, `AgentForm.tsx`). So the steps are back as they were before this plan (up to three full-screen steps, the progress line, the tool cards, the manager step, "Meet <name>" after Create). The small sheet of §2 is gone. Web only. The full form was redrawn once the same day (§5) and then removed: `plan/16` says where each thing it did went. Since `plan/16` the steps have no More settings and always have a tool step, so two lines below are no longer so, and are marked.
>
> Kept from the sheet, carried into the steps:
> - **The limit line.** Under the tool cards, one quiet line says which limit applies to the chosen tool (`limitNote(adapter)`, shared with the agent's page). *Until `plan/16`:* with one tool connected there was no tool step, so the first step said "Runs on Claude Code" and the line; now the tool step is always there.
> - **OpenRouter** (`plan/15`). At `OPENROUTER_API_LEVEL`, with Pi or OpenCode connected, OpenRouter is one more card on the tool step. Choosing it asks for the **Model** (Next and Create wait for one that looks like `vendor/model`), says "Through Pi" (a small menu when both are connected) and links to the key in Settings while it is not set. A computer with Pi alone therefore has a tool step (Pi, OpenRouter).
> - **Works on its own** (`plan/14`). A switch under **You** on the manager step, only at `INDEPENDENT_API_LEVEL`; `independent: true` is sent only with You chosen and the switch on. With nobody to report to yet there is no manager step, and the switch is on the last step. The step's last choice is named **You** ("No manager, top of the org"), as the sheet and the app's outline say it. Archived agents and agents on their own are never offered as a manager.
> - **One press, one call.** A ref latch around `agents.create`, since `submitting` arrives a render late; it stays closed once the agent exists.
> - **Focus** goes back to the control that opened the flow when the owner closes it; not when it hands over to the new agent's page or to a link out.
> - **A failed `harness.list`.** The tool step says "Could not check your tools. A new agent runs on Claude Code, and waits if it is not connected." with **Try again**, and Create sends `claude_code`.
> - **The agent's page** still says "<name> is reading company memory and writing its instructions." only while that is true (`introductionUnderway`).
> - **Only what is true.** The line about the first run ("It starts by reading your company's memory and writing its own instructions.") says "its own memory" for an agent on its own, and "It waits for your OpenRouter key. Then it reads…" or "It waits if Claude Code is not connected. Then it reads…" when the first run cannot start at once; "Meet <name>" then shows no working ring.
>
> Not kept, and why:
> - **Create with no tool connected.** The steps say "No agent tool is connected yet. Connect one first so this agent can run." with a link to Agent tools, and Create waits, as before this plan. *Since `plan/16` §7 (2026-12-08):* the step offers only connected tools and OpenRouter; **A program** and **A web service**, which `plan/16` first put there, were removed the same day.
> - **"Discard Bo?"** The steps ask the app's own "Discard unsaved changes?", as before.
> - **Reports to You by default.** The manager step starts on the first agent at the top of the org, as before.
>
> **Status (2026-12-07): approved and built** (the small sheet; reversed on 2026-12-08, above)**.** The owner, on 2026-12-07: "I still don't like the agent creation dialogue, make it modern looking and less cluttered." The owner left the design to the build. Web only; the terminal UI keeps its own form.
>
> Decided while building:
> - **No tool connected.** Create still works and sends `claude_code`, the full form's default; the agent's wake-up stays pending until a tool is connected (as for any agent of an unconnected tool). While the tools are still loading, the row says "Checking your tools…" and Create waits. When `harness.list` fails, the row says "Could not check your tools. A new agent runs on Claude Code, and waits if it is not connected." with **Try again**, and Create works (it sends `claude_code`).
> - **Reports to** is a Radix menu of the app's own menu styles: You, then the team in tree order, by name. Archived agents and agents on their own are never in it (they take no reports, as in the full form). `independent: true` is sent only with You, the switch on and the computer at `INDEPENDENT_API_LEVEL`; otherwise the key is left out.
> - **The agent's page** said nothing of its introduction. Its instructions box now says "Bo is reading company memory and writing its instructions." ("its own memory" for an agent on its own) only while that is true, read from the page's own queries so a reload says the same (`introductionUnderway` in `web/src/lib/team.ts`): the agent has no instructions, is active, not archived and not held, its tool is connected, its introduction task is open and a run of it for that task is queued or running. The introduction task is the one made with the agent, so it has the agent's `created_at`. Otherwise the box says "No instructions yet…", and the tool notice or the hold says why the agent is not running. No router state.
> - **Focus** goes back to the control that opened the sheet when the owner closes it (Radix gives it to a `Dialog.Trigger`, and the sheet has none); not when it hands over to the full form (More settings) or to the new agent's page. After a create that worked, the send latch stays closed until the sheet is gone.
> - **"Discard Bo?"** is the sheet's own question ("Discard this agent?" when only the line was typed), with Discard and Keep editing. The app's unsaved-changes guard still covers leaving by a link.
> - **One press, one call:** a ref latch as in `ConfirmSheet`, since `submitting` arrives a render late; Enter and a click together still send one `agents.create`.
> - **On a phone** every control is 44 px tall and the fields 16 px or more (the app's tap-target and zoom rules), so the chips are taller than 32 px there.
> - The tool chips keep the arrow keys of a radio group. The opening motion is the sheet's only motion; there is no closing animation.

## 1. What is there now, and what is wrong with it

`web/src/components/NewAgentDialog.tsx` covers the whole screen: a header bar with "1 of 3" and a close button, a progress line, one question per step (name and role; the tool as large square cards; the manager as large radio rows), a footer bar with More settings, Back, Cancel and Next, and a "Meet Bo" screen after Create. Three screens, two bars, a progress line, up to four buttons at once and a fourth screen afterwards, to ask four short things.

## 2. The new dialog

One centred sheet, about 440 px wide (on a phone, a sheet from the bottom, full width), over the dimmed app. Nothing else on screen. From top to bottom:

1. **Who.** The agent's face (its initial, as everywhere in the app) beside a large, borderless name field in Newsreader with the placeholder "Name". The face follows what is typed.
2. **What it does.** One borderless line under it, placeholder "What it does, in a few words".
3. **Runs on.** One row of small chips, one per connected tool (its mark and name, 32 px tall), the first one chosen. With exactly one tool connected, just the words "Runs on Claude Code". With none, "Connect a tool first" linking to Settings → Agent tools; Create still works and the agent waits for the tool (as today). Under the choice, one quiet line in `--text-muted` says which limit applies to the chosen tool (whether its price counts toward the budgets, an estimate is charged, or Claude Code's windows apply), from `limitNote(adapter)` in `web/src/lib/limitNote.ts`, which the full agent form uses too; no line for HTTP and process agents, and never amber.
4. **Reports to.** One quiet line, "Reports to **You**", that opens a small list: You, then the agents. **You** is the default. When You is chosen, one switch appears under it: **Works on its own**, "Its own memory, outside the team" (`plan/14`), off by default; it is hidden on a computer below `INDEPENDENT_API_LEVEL`.
5. **The last row.** "More settings" as a text link on the left (opens the full form, as today), **Create** on the right. No Cancel, Back or Next: the sheet closes with Esc, the close mark or a click outside, and asks "Discard Bo?" only when something was typed.

Create is enabled once there is a name and a line. Enter in either field creates when both are filled. One press sends one `agents.create {introduce: true, …}`.

**After Create** the sheet closes and the app opens the new agent's page, which says that it is reading company memory and writing its instructions (or its own memory, for an agent that works on its own) while its introduction runs. The "Meet" screen goes.

**Look.** Tokens only. Fields have no boxes: a hairline under each, brighter on focus. The sheet's corners and shadow are the app's; the only filled button is Create. Opening fades and rises 4 px in `--motion-base`; with reduced motion it just appears. The tool chips use the existing marks (`web/src/components/agent/toolIcons.tsx`).

## 3. What stays

The same `agents.create` call, `introduce: true`, the same rule that an older computer (below level 6) gets the full form, the same More settings sheet, and the same checks on name and role.

## 4. Tests

Unit tests of the dialog (defaults, You chosen by default, the switch only with You, one tool and no tool, Enter, discard only when typed, one call per press). The browser test `web/e2e/agent-onboarding.spec.ts` is rewritten for the sheet, with screenshots at phone and desktop size in both themes; the lead compares them before merging.

## 5. The full agent form (2026-12-08; removed the same day by `plan/16`)

> This section is the record of a redraw that no longer exists. `AgentForm.tsx`, `AgentFormScreen.tsx`, `form.css` and their tests are deleted; an agent is changed on its own page (`plan/16`).

`web/src/components/AgentForm.tsx`: what **More settings** opens when creating an agent, and what **Edit** opens on an agent's page. The owner's words for the old one: not modern, cluttered. For a first redraw as a smaller panel over the dimmed app, the same day: ugly, unnecessary as a dialog, congested, "muddy and dirty", not "open as mountains and sturdy". So it is not a panel. After that redraw the owner decided the full form should not exist at all (last point below); what is described here is interim.

**What was wrong.** About 22 boxed controls in one 1,500 px column inside a sheet, a bordered box inside the sheet for the tool, a hint under every field, two-column selects that cut their own text ("Trusted — writes to mem"), the instructions at the very bottom, words from the code ("Adapter", "Title", "Heartbeat interval"), red Remove buttons, and a grey panel over a dimmed page.

**The screen.** The form takes the whole window in the page's own colour, drawn as the steps are (`web/src/components/agent/AgentFormScreen.tsx`, the steps' classes from `dialog.css`, the form's own in `web/src/styles/form.css`): a close mark at the top right, one column 560 px wide, the title in Newsreader ("New agent", "Edit Ada"), each field's name above it, fields 48 px tall with 26 px between them, and a bar at the bottom that stays in place with **Cancel** and the one filled button (**Create agent** or **Save changes**). No overlay, no panel, no shadow, no box inside a box. It is still a dialog to a screen reader and the keyboard (Esc closes, focus stays inside). The shared `Sheet` is unchanged for every other screen. On a phone it is the same screen with 16 px margins; every target is 44 px or taller and every field 16 px text.

**What shows first**, in this order:

1. **Name**.
2. **What it does** (was "Title"; the steps' own words).
3. **Runs on** (was "Adapter"), with one quiet line for the limit that applies (`limitNote`), the OpenRouter key notice, and "Connect Claude Code first." when the tool is not connected. A setting the tool cannot run without shows right under it: **Command** for a program, **Address** for a web service. Where OpenRouter is offered (Pi and OpenCode at level 13), **Use OpenRouter** and the settings it rewrites (**Model**, and Pi's **Provider**) show here too, so a switch and what it changes are on the same side.
4. **Reports to**. Its first choice is **You** (was "Top of org (no manager)"), as the steps and the outline say it.
5. **Works on its own**, only with You chosen and at level 10, with what it means under it.
6. **Instructions**, the one long field.

**Other settings** is one line under those, closed on create and on edit. Inside: **Heartbeat (seconds)**, **Memory trust** and, for an agent that exists, **Status**; then the tool by name in Newsreader with its one-line summary, its other settings each with its hint, its **Environment** (or **Headers**) list, and its notes.

Decided while building:

- **Which side a setting is on never depends on what is typed.** Only on the tool, and on whether the computer offers OpenRouter. A field does not move while the owner types in it.
- **The closed line says what a closed box would hide**, never a value: "Paused · Low trust · Heartbeat 300 s · 2 variables · 2 settings". With nothing set it says only "Other settings".
- **It opens by itself for a mistake inside it** (a heartbeat that is not a number of seconds, a setting, a row of the list, and what the computer refuses about `adapter_config`), and stays closed for a mistake outside it (the name, what it does, a required setting), which gets the focus instead.
- **Closed means not drawn, not lost.** What was typed inside stays in the form and is sent. Opening or closing it is not a change (no "Discard unsaved changes?"), and it stays as it is when the tool changes.
- **It does not fade in.** The steps' short transitions are `DESIGN.md`'s exception for the New agent flow; this form also edits, so it just appears. The only motion is the switch and the chevron under the owner's own press, off under reduced motion.
- **A field that takes the focus is never under the bottom bar** (`scroll-padding-bottom` on the scrolling column).
- **One message at a time**, in the bar at the bottom, in plain text with an alert mark; no red. The "settings changed on another device" notice with **Load saved settings** is there too.
- **The list of secrets** is rows, not boxes: the name, "set", and **Replace** and **Remove** as quiet text buttons; a new row is two fields and a remove mark. No red, no dashed "None yet." box. A value is still typed into a field that hides it and that a password manager leaves alone, and a saved value is still never known to the app.
- **Selects** have no browser arrow; a chevron is drawn beside them (an element, not a `data:` image, for the hosted app's policy). **Memory trust** offers "Trusted" and "Low", and the line under it says what the chosen one means.
- **Changing the tool of a saved agent** still asks first: "Change what Ada runs on?" with **Change to Codex** and **Keep Process**.
- **Words.** "Adapter" and "Title" are gone from the screen. The hints that carry a warning are kept word for word (the address is not a secret, a saved value is never shown again, the short-value warning, Cursor's notes, "it is not sandboxed").
- **Not changed:** every setting of every tool (`agentSettings.ts`), `{"set": true}` for a kept secret, a save that did not touch the settings sending none, the unsaved-changes guard, the stale notice, the boss list (nobody below the agent, nobody on their own), one `onCreate` or `onUpdate` per press. Nothing here starts, retries or wakes a run.
- **The owner's decision, 2026-12-08, after seeing this redraw: "The full form shouldn't exist at all."** So this redraw is interim: it stays until its fields have another home, and it is not to be polished further. What replaces it is not designed yet and is a plan of its own. What only the full form does today, and so what that plan must place: creating an HTTP or process agent (the steps offer only connected tools and OpenRouter); creating an agent while no tool is connected; creating one on a computer below level 6 (it gets this form instead of the steps); setting a command, environment, memory trust or heartbeat before the first run (the steps' introduction wakes the agent at once); and every edit of a saved agent, **Edit instructions** on its page included (it opens this form; nothing on the page is edited in place yet; only Pause and Resume are there). The per-tool settings, the secrets list and their tests in this build are what editing in place would reuse.

Tests: `AgentForm.test.tsx` ("Other settings (the one disclosure)" and the old tests with the new words), `web/e2e/agent-settings.spec.ts` (closed first, every tool, both themes, phone and desktop), and `openOtherSettings` in `web/e2e/helpers.ts` for every browser test that fills the form.
