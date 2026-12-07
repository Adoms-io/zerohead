# 13: A calmer New agent dialog

The New agent flow, redrawn as one small sheet instead of a full-screen, three-step wizard.

> **Status (2026-12-07): approved and built.** The owner, on 2026-12-07: "I still don't like the agent creation dialogue, make it modern looking and less cluttered." The owner left the design to the build. Web only; the terminal UI keeps its own form.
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
