# 07: Design system, app redesign and website

This is the design for zerohead's new look, the app screens built on it, and the website with its docs. The owner chose the direction on 2026-11-30 after five rounds of mockups. Built so far: step 1 (the `design/` package), step 2 (the app shell, the agents' state and Home), step 3 (Tasks and one task) and step 6 (`site/`, deployed at `https://zerohead.app`) of §7; the rest is not built yet. Since 2026-11-30 the site's words say "install", never "build" (the owner: users "just have to install"): see §5.

Three files work together:

- **`PRODUCT.md`** (repository root): what zerohead is, who it is for, its voice and its principles.
- **`DESIGN.md`** (repository root): the look. Its tokens are normative, and this document does not repeat them.
- **This document:** structure, screens, the agents' state, the website and docs, the code layout, and the order of work.

The approved pictures are in `plan/07-mockups/`: `app.html` (Home, Tasks and one task, in all four agents' states) and `site.html` (the website home page and a docs page), both clickable, plus screenshots.

## 1. What the owner asked for

These are the owner's words, in the order they were said. They decide every case this document does not cover.

- Friendlier and more intuitive than "simple sidebars and basic colors", professional, **no gradients**.
- "Something muted/dark", where "the only things that should stand out is what needs the user's attention".
- A dashboard of many panels was "too cluttered".
- "The agents state should impact the background or the whole app in some way."
- A paper texture was rejected twice ("too strong", then "remove the paper like look").
- A single centred column "feels like a website rather than an app... The agents aren't clear, task/memory/team also has no distinction... I don't mind the sidebar, and the running line on the sidebar would be a good addition".
- The genre: "something mountainous/rugged but it can also hold life, and be it's cradle". Rugged means the app is bulletproof. Holding life means the agents are useful and bring the owner's work to life. `DESIGN.md` turns this into stone, water and light.
- "In the case of needs you... keep the colour in text, but use the softer version for background change."

## 2. The agents' state

The whole app reflects one state for the selected company. When several apply, the first one wins:

| State | When (from the engine's own facts, `plan/05` §7) | What changes |
|---|---|---|
| **Stopped** | The company has a spend fault (`budgets.list` answers a `fault`, and every agent carries `AgentHold::SpendFault`), or every agent is held by the company budget (`AgentHold::BudgetReached` whose `scope` is the company) | Title "Everything is stopped." with the reason; the running line is amber (its water segment still travels while a run already going finishes); every agent shows "Held"; the way out is the first card, with the main button, and anything else that needs the owner follows it. A spend fault: **Acknowledge**, which opens a confirmation saying spend could not be recorded, with a link to Activity (raising a budget does not clear a fault). The company budget: **Raise budget**, which opens the budget form |
| **Needs you** | Any pending approval of the company (`approvals.list`, every kind, including `external_action`), any memory proposal waiting for review (`memory.proposals`), any agent of the company held by its own budget (`AgentHold::BudgetReached` whose `scope` is the agent), or any failed run not yet seen | Title "N things need you."; cards for each, at most three then "Show all N"; the running line is amber, and its water segment still travels while an agent runs |
| **Working** | At least one run of the company is running (`runs.list` and the run events the app already receives) | Title "N agents are at work."; the water segment travels down the running line; working agents' faces pulse |
| **Quiet** | None of the above | Title "All quiet."; everything still |

- `AgentHold::BudgetReserved` (a run that waits for room beside runs already going) needs nothing from the owner and is not running: it adds nothing to the count of agents at work and gets no ring. The agent's line says "Waiting for room in the budget".
- A full usage window (`AgentHold::UsageExhausted`) holds every agent of that adapter across the install until it resets. The owner can only wait, so it is not "needs you": the agent's line says "Paused until 15:20, usage window full", and Spending shows the window.
- An agent may have at most five pending approvals; there is no limit on the total, and "Show all N" lists every one.
- The page tint changes with the state, as set in `DESIGN.md`, and stays subtle.
- Everything that changes is also said in words, and every animation stops under `prefers-reduced-motion`.
- The state comes from data the app already receives: agents with their `holds`, runs, approvals, and the budget fault from `budgets.list`. The first build adds no server method for it. If the app turns out to need several requests per screen to compute it, a server-side summary is a later change.
- **Failed runs** (status `failed`; a timed-out run is not counted, a question left to the owner) count as "needs you" until the owner has opened them (the owner's answer, 2026-11-30). The server adds a seen mark: runs carry `seen_at`, and `runs.mark_seen {company_id, run_id}` sets it; opening a failed run, or the task it belongs to, marks it seen. A failed run that has not been seen is amber with the word "Failed"; once seen it is plain text with an alert icon. Marking a run seen changes nothing else and never wakes an agent. Runs that failed before the change count as seen, so an upgrade does not flood Home.

## 3. The app

### Shell

As in `DESIGN.md`, Layout: a sidebar (mark and name, company switcher, Home, Tasks, Team, Memory, the agents, spend, setup steps left, More) and a working area with one title sentence and a docked box to write in. More holds Runs, Projects, Spending, Connectors, Activity, Approvals and Settings. Approvals was added in step 2: pending approvals are on Home, but decided ones must stay reachable, and the approvals screen is where they are. Search (Ctrl K) is a button at the top right of the working area. In the first build it filters the tasks and agents the app has already loaded and asks `memory.search` for pages; no new server method. It is built in a later step; until then no search button is shown, because a control must not do nothing.

On a phone: a strip of agent faces at the top, the working area, and a bottom bar with Home, Tasks, Team, Memory and More. The running line is the 1 px line under the strip, in the state's colour (plain, or amber when something needs the owner or the company is stopped), with no moving segment; a working agent's face still pulses (`DESIGN.md`, "The running line").

### Screens

Drawn and approved (`plan/07-mockups/app.html`): Home, Tasks and one task on 2026-11-30; Team, one agent, Memory and one page on 2026-12-01 ("approved for now", so they may still change before step 4 builds them).

- **Home** is the inbox. The title says the state. Then the cards for what needs the owner (at most three, then "Show all N", which expands in place), "Running now" (each running agent with the latest step of its run as a plain sentence, the time it has run, and Watch), and "Finished today". The write box creates a task.
- **Tasks:** one sentence that says the state of the list, then filter words (Open, Waiting on you, Finished, All), then rows: agent face, title, task number with agent and project, state in words with a dot, cost. As built in step 3 (decisions marked):
  - **The title** is the sentence, in Newsreader, with counts in words up to twelve, then digits: "Two tasks wait on you." (the count underlined in amber) with "Five open, one running." under it; "Five tasks are open." with "Two running, three finished today." (or "Nothing waits on you."); "Nothing is open." with "All four tasks are finished."; "No tasks yet." with "Write one below and give it to an agent." The mockup's plain "Tasks" and "Five open. Two finished today." are replaced by this (the owner's brief for step 3). While loading it says "One moment." and "Loading your tasks.".
  - **The filter** is in the address (`?show=waiting`, `finished`, `all`; Open has none), so reload and Back keep it. Open is every task that is not done or cancelled; Finished is done or cancelled; All is every task. **Waiting on you** is a task with a pending approval (any kind, `approval.task_id`), or a failed run that the owner has not opened (`runs.list {unseen_failed}`, which only a computer of level 2 or more has; on an older one only approvals count). A timed-out run is not counted, as in §2; a hold on the task's agent is not either, because it belongs to the agent and Home shows it. A task that is finished and still has a pending approval or an unopened failed run still waits on the owner and says so (an amber row under Finished): the approval and the failure are the owner's to decide whatever the task's status. Open and Waiting on you carry a count. Status, agent and project filters of the old screen stay, under "More filters" (also in the address); the counts follow them.
  - **Order** (a decision; the mockup shows only one order): what waits on the owner first, then what runs, then the rest, each newest first.
  - **A row's state in words**, first match wins: "Waiting on you" (a pending approval, amber), "Failed" (a failed run not yet opened, amber), for a finished task "Finished 10 minutes ago" or "Cancelled", "Running, 3 min" (water dot), "Starting", the agent's hold in the sidebar's words ("Held, budget used up", amber), "Last run failed" (a failed run that was opened: plain words and an alert icon), then the task's own status ("In progress", "In review", "Blocked", "Backlog", "Next up", "Needs an agent"). The agent's face gets the amber ring for the amber ones and the water ring while it runs. The running time and the failed runs come from the company's latest 100 runs the app already holds, so a list makes no request per row.
  - **Cost of a task** is the priced spend of its runs, over every month, from one call, `costs.by_task` (`plan/05` §3, API level 3), asked only of a computer of level 3 or more. Nothing is shown when no usage was reported. "$0.38" is the sum of the priced usage; "$0.38+" says some usage has no price (the page says it in words: "$0.38 so far, and some usage has no price"); "No price" says none of its usage has one (Codex and Cursor report none). An estimate charged to a run that ended without a report counts as unpriced usage. An unknown price is never $0. Live events keep it current: a usage report or a finished run asks for it again.
  - The box at the bottom writes a task as on Home (Enter opens the new-task form with the words). Rows also say a high or urgent priority, what blocks the task and its sub-tasks.
- **One task:** a crumb (Tasks / 14), the title, one meta row (agent, state, project, cost so far; the mockup's "of $2.00" is dropped, because a task has no budget of its own), an approval card when one is pending (the reason in a sentence and the exact command or arguments), then "What happened" as plain sentences with times, links to the raw log, the changed files and the memory pages read, and a docked box to write to the agent. As built in step 3:
  - **The approval card** says "<Agent> asks: <title>." (as Home does), then the reason in one sentence and the command or arguments in the code font. For an approval the agent wrote, the command is the first fenced code block of its details and the reason the first sentence of the rest; for an outside call (`external_action`) the reason is "It calls <tool> on <connector>." and the code is the arguments exactly as stored (already redacted by the server). Nothing is made up: with no details it says "The agent gave no details.". **Approve** opens the same confirmation sheet as Home (nothing is decided by the card); **Look first** opens the approval. The mockup's Decline is not on the card: declining is in the confirmation and on the approval's page.
  - **"What happened"** is the task's whole history, oldest first: what the owner wrote (the description, else the title) and the comments of the owner and of the agents at their times, each run ("Ada started working."), what it did, how it ended, the approvals it asked for and their answers, and the live step last. Under it: "Show the raw log" (the latest run's own page; every run is listed under Details), "N files changed" and "N memory pages read" (each opens a list; the pages are links) and a link to the task's handoff page when there is one. Times show the day too when it is not today. A long message is one line with "Show all".
  - **The box at the bottom** writes a comment on the task through the same method the comment form used (`tasks.comment`), and nothing more; it says "Sending this wakes Ada." (above the box) because a comment on an assigned task wakes the agent (`plan/05`). With no agent it says "Write a comment on this task". It is the only box where one key press wakes an agent (the boxes on Home and Tasks open the new-task form and send nothing), so its keys are strict: it is a one-row `<textarea>` that grows with its text by CSS alone (`field-sizing: content`, up to a height, then it scrolls; one row where a browser lacks it; no inline style, no script-set height). With a keyboard **Enter sends and Shift+Enter starts a new line**; while a text composition is going (an input method's Enter) nothing is sent. On a touch screen (`pointer: coarse`) Enter starts a new line and only the button sends. An empty or whitespace-only text is never sent, and a second send while one is going is refused; what was written stays until the comment is saved.
  - **Layout.** Home, Tasks and one task are the screens that fill the working area themselves (the shell does not wrap them in the padded page container): they start where Home does, and their box is docked at the bottom of the working area (above the bottom bar on a phone), in view while a long list or history scrolls.
  - **Details** (a closed section) keeps every other control of the old page: title and description, status, priority, assignee, project, parent, run now, sub-tasks, blockers, the comments and the runs.
  - The page reads the logs of the task's 20 newest runs; older runs show only how they began and ended. Opening a task still marks its failed runs seen.
- **Team:** the org tree as an outline (each agent: face, name, role, what it does now, its manager), then one agent's page (instructions, adapter and settings, budget, recent runs). As built in step 4 (decisions marked):
  - **Team** (`/agents`) is the screen the title says: "Two agents need you." (the count underlined in amber, from the agents' own lines) with "Four agents in all, one working." under it; "Two agents are at work." and "Nothing needs you."; "Four agents are quiet."; "No agents yet." with "Add one, give it a role, and it picks up tasks." Counts are words up to twelve, then digits. The outline starts with a "You" row (the owner, who the top of the org reports to) and each agent is one row below its manager, older first, indented up to four levels (the depth is a `data-depth` attribute, since no inline style is allowed). A row says the face (with its ring), the name, the role with "Reports to Ada." and "Leads Bo and Cy.", what the agent does now (the sidebar's words, amber when it needs the owner), its tool and what it spent this month against its own budget ("$12.40 of $50.00", or "$12.40 this month"; a cost with no price is never shown as $0). An agent whose manager is gone, or whose chain of managers loops, is shown at the top rather than lost. The whole row opens the agent. **New agent** is the one button (the step-by-step flow, with More settings opening the full form); the old per-row buttons (Run now, Pause) moved to the agent's page.
  - **One agent** (`/agents/:id`): the crumb, the name as the title, one meta row (face and title, what it does now, tool and model, who it reports to, its spend), the buttons **Run now**, **Pause** or **Resume** and **Edit**, then, when something holds the agent, the holds as amber slips ("Why this agent is not running", with what ends it and the link to the approval or to Spending). Then **Instructions** (with "Written by <name> on <date>" until the owner edits them), the settings as facts (adapter, model, command, trust, budget, schedule; a secret shows only its name and "set"), **Recent runs** as rows in the Tasks list's words (the newest 20; running, failed, finished, with how long ago), and a closed **Details** with the agent's tasks, its direct reports and its connectors. The box at the bottom, "Give <name> a task", opens the new-task form with the agent chosen and sends nothing. The mockup's "Pause" and "Edit" are plain buttons, not amber. **A held agent** is said once, in its slips: a budget at or below its spend, a usage window, a tool that is not connected.
  - **Run now** is the existing method, once per press, with the "not connected" notice when the tool is not connected. Nothing on these screens starts, retries or wakes a run otherwise.
- **Memory:** pages as a list with search, then one page (rendered Markdown, its history of commits, who changed what, Undo; proposals waiting for review). As built in step 4:
  - **Memory** (`/memory`): the title says the state: "One page waits for your review." (the count underlined in amber) with how many pages there are, or "Twelve pages in memory." with "Your agents read them before they work.", or "Memory is empty." with what to do. Changes waiting for review are amber slips with **Read it** (three shown, then "Show all N"); the page of a proposal does not exist until it is approved, so Read it opens the proposals screen, where the diff, Approve and Reject are (each behind its confirmation, as before). Under them the filters **Pages**, **Changes** and **Waiting for review** (the old screens) and the search box (a phone-sized field, 44 px high, 16 px text). Pages are one flat list, newest change first (a page with no change last), eight shown, then "Show all N": each row has the title, the path in the code font and when it changed and by whom. The mockup's per-page count of changes is not shown: the list the server sends has no count and one call per row is not made. Search shows the pages that match with the words around the match.
  - **One page** (`/memory/page/<path>`): a crumb of the path, the title, one meta row (who changed it last, "Changed 2 hours ago", "3 changes"), **Edit** and **Delete** (a confirmation, as before), the page as rendered Markdown (images stay blocked and links go through `safeExternalUrl`, as before), and **History**: each change with who made it, when, what it did to this page ("wrote the page", "changed the page, and 1 other page"), and its message; **Show changes** opens the diff in place, **Undo** opens a confirmation ("Undo this change?") and only its button reverts, recording a new change (a conflict is said in words). Five changes are shown, then "Show all N" and "Load older". If a proposal waits for the page's path, an amber slip says so. Editing keeps its leave guard and the live "this page changed" notice.
  - **The other memory screens** (Changes, Waiting for review) keep their old tab bar until step 5; Memory and one page are drawn without it, and Memory is full-width like Tasks (`drawn` in `AppShell.tsx`).

Not drawn yet. Each is drawn in the mockup and shown to the owner before it is built:

- **Runs, Projects, Spending, Connectors, Activity, Settings:** the same rules. One title sentence, rows divided by hairlines, the state in words, raw data one click away.

Every existing feature keeps working. The redesign changes how screens look and where they sit, not what the server does.

### Words

- Titles are sentences that say the state: "Three things need you.", "Fix the login redirect".
- An agent's line in the sidebar says what it does now:

  | The agent | Its line |
  |---|---|
  | Running a task | the task's title (the mockup's "Fixing…" wording would need verbs rewritten, so the build uses the title as written) |
  | Running without a task | "Working" |
  | Waiting on an approval | "Waiting on you" (amber) |
  | Held by its own budget | "Held, budget used up" (amber) |
  | Held by the company budget | "Held, company budget used up" (amber) |
  | Held by a spend fault | "Held until you acknowledge" (amber) |
  | Paused by a usage window | "Paused until 15:20, usage window full" |
  | Waiting for room in the budget | "Waiting for room in the budget" |
  | Held by the hourly run limit (added in step 2) | "Paused until 15:20, hourly run limit" |
  | Paused by the owner (added in step 2) | its role and "paused", as in "Designer, paused" |
  | Idle | its role and "idle", as in "Designer, idle" |

  When several apply, the first row that is amber wins (spend fault, company budget, its own budget, waiting on you), then running, then the pauses that end by themselves, then idle. A held agent's run that is still finishing does not hide the hold. The time is this device's clock, with the day in front when it is not today.

- "What happened" and the latest step on Home are built from the run's structured events, never from raw output: the owner's request, each tool call said in words ("Read the memory page Login flow", "Changed 2 files", "Ran the tests"), the agent's own message lines, and the live step last. Step 3 wrote the mapping for each adapter's events (below); anything it cannot say in words shows as "Working" while the run is live and is left out afterwards. The raw log stays behind "Show the raw log".
- No event codes, JSON or diff headers on a main screen.

#### What happened: events into sentences (step 3)

One pure module, `web/src/lib/whatHappened.ts`, is used by the task page and by Home's "Running now" line (`latestStep`), so both say the same thing. A tool call is said from its name and its one-line `summary`, which each parser in `crates/runner` fills with the argument that says what the call does (`crates/runner/ADAPTER-NOTES.md`, "What a tool call's `summary` holds"). Nothing parses raw output. Past tense when the call is done, present while it is the live step ("Running the tests.").

| Sentence | Claude Code | Codex | Cursor | Pi | OpenCode (assumed) |
|---|---|---|---|---|---|
| Read `src/a.rs`. | `Read` | | `read` | `read` | `read` |
| Changed `src/a.rs`. | `Edit`, `MultiEdit`, `Write`, `NotebookEdit` | `file_change` (its paths) | `write`, `edit`, `delete` | `write`, `edit` | `write`, `edit`, `patch`, `apply_patch` |
| Searched the code for `x`. | `Grep`, `Glob` | | `grep`, `glob`, `ls` | `grep`, `find`, `ls` | `grep`, `glob`, `list` |
| Ran the tests. / Built the project. / Ran `git status --short`. | `Bash` | `command_execution` (its shell wrapper is not said) | `shell` | `bash` | `bash` |
| Read the web page `example.com`. / Searched the web for `x`. | `WebFetch`, `WebSearch` | `web_search` | | | `webfetch` |
| Started a helper: <what for>. | `Task` | | | | `task` |
| zerohead's tools (below) | `mcp__zerohead__<tool>` | `mcp__zerohead__<tool>` | `mcp__zerohead__<tool>` | none (Pi has no MCP) | `zerohead_<tool>` |

zerohead's own tools: `memory_read` "Read the memory page Login flow." (a link; the title is the page's own, else the file name said as words), `memory_search` "Searched the memory for `x`.", `memory_list` "Looked through the memory pages.", `memory_write` "Wrote the memory page …", `task_get` "Read the task.", `task_list_mine` "Looked at its tasks.", `task_comment` "Commented on the task." (on the task page the comment itself says it, at its time), `task_set_status` "Set the task to in progress.", `task_create` "Created the task: …", `approval_request` "Asked you to approve: … " (on the task page the approval itself says it, with its answer), `approval_run` "Ran the action you approved.". A connector's tool, `x_<slug>_<tool>`, is said with the connector's name: "Asked GitHub to list pull requests." Another MCP server's tool: "Used slack: post message.". Tests are recognised by their command (`cargo test`, `pnpm test`, `pytest` and the like), builds likewise; any other command is "Ran" and its first four words.

- **Folding:** only calls that are the same thing in a row (no message or other kind between, all answered and none failed) are one sentence with a count. Files read or changed, memory pages and tasks created read as a list: "Read 3 files: a.rs, b.rs, c.rs.", "Changed 5 files: a.rs, b.rs, c.rs and 2 more.", "Created 2 tasks: Fix login, Write docs."; the same file twice is one. Every other kind folds only with calls that have the same argument ("Searched the code for x 2 times."); different arguments are each their own sentence. Commands fold by what they are: "Ran the tests 2 times.", "Built the project 2 times.", "Ran 3 commands."
- **Tests and builds:** "Ran the tests." and "Built the project." are said only when the command word of one of its commands is a test or build command (`cargo test`, `pnpm --dir web test`, `cd web && pnpm test`, `FOO=1 pytest -k x`, `make`, `cargo build`, `tsc` without `--noEmit` …), after `VAR=value` prefixes, `time`, `sudo`, `cd x &&`; a word inside an argument, a message or a file name never counts (`git commit -m "make it bigger"`, `grep pytest docs/` are "Ran" and their first words). In "Ran …" an assignment shows only its name (`STRIPE_KEY=…`) and a value after `Bearer`, `--token`, `--password`, `--api-key` or `-p` is hidden; the raw log is unchanged.
- **A call that never got an answer** is not said as done and is never counted under "files changed" or "memory pages read". In a run that ended inside it: "Started changing src/a.rs. It did not finish." In a run that is still going the answer may simply not have come yet (calls made side by side), so an earlier call without one is said as going on, "Changing src/a.rs.", and the last one is the live step. Only a call that was answered and went well counts a file or a page.
- **Messages:** the agent's own words as written, one line each, a line cut at 180 characters or the first line of several, with "Show all" for the whole text. Pi's pieces and a script agent's lines are one message each time. JSON that a parser could not read (kept as text) is never a message.
- **Failures:** a failed step says "It did not work." after what it was ("Built the project. It did not work."), never the output.
- **Endings:** "Finished. Cost $0.38." (the cost when priced); "Failed. <its error as a sentence>. It will not be retried automatically." (where the runner's error is "exited with code N: <the last lines of the agent's output>", also "killed by a signal: …" and "the agent exited before it finished: …", the line says only "Failed. Exited with code N." and the output, already redacted of the agent's secrets like the raw log, is behind "Show all"; zerohead's own sentences, such as a missing program and how to install it, are said whole); "Stopped before it finished." (a run is cancelled by the owner, by pausing or removing its agent, or by a budget stop, so the words do not claim who); "Timed out after 10 minutes.". A run that sent no message of its own shows its answer once.
- **Never said:** pid, session, usage, usage windows, stderr events, a tool's output, event names, JSON. The one way output reaches the page is a failed run's error (above), behind "Show all". A tool the table does not know says nothing.
- **Not backed by a fixture** (the names are used by the documentation, and where the argument is missing the sentence falls back to "Read a file."): `Grep`, `Glob`, `WebFetch`, `MultiEdit` and `NotebookRead` of Claude Code (its captured tool list names `Read`, `Edit`, `Write`, `NotebookEdit`, `WebSearch`, `Task` and `Bash`, but no captured run calls any but `Bash`); Codex `file_change` and `web_search`; every Cursor and Pi tool (their fixtures are written from the documentation: `read`, `write`, `shell`, `bash`); every OpenCode tool (no fixture shows one; the names are its documented ones, and `zerohead_<tool>` is a guess). The fixtures behind the unit tests are the parsers' own output for those files (`web/src/lib/fixtures/events/`).

## 4. The shared design system

- **`design/`** (new, beside `web/`) holds what both the app and the website use: `tokens.css` (the colours, fonts, radii and spacing of `DESIGN.md`, as CSS custom properties), a Tailwind v4 `@theme inline` map, `fonts.css` with the three fonts as `woff2` files and their licences, and the Lucide icon names in use. Plain CSS, no build step.
- `tokens.css` keeps the names the app uses today (`--bg`, `--surface`, `--text`, `--text-secondary`, `--text-muted`, `--border`, …), so the existing uses in `web/` keep working, and adds `--surface-sidebar`, `--water`, `--light` and the per-state tints.
- `DESIGN.md`'s frontmatter and `design/tokens.css` must carry the same values. The first phase adds a check that fails when they differ, and moves the contrast test from `web/` to `design/`.
- **Components are not shared.** The app builds its own in React; the website uses Nuxt UI themed through the tokens. Both follow `DESIGN.md`'s Components section.
- `web/` and `site/` depend on it with `"@zerohead/design": "link:../design"`. No root workspace for now.
- The tokens the app uses today map like this: `--accent`, `--accent-solid` and `--accent-text` become the main button (the text colour, filled) and links (the text colour, underlined); `--accent-soft` becomes `stone-current`; `--warning*` becomes amber, used only where something needs the owner; `--danger*` and `--success*` become plain text with an icon, and destructive actions become outline buttons with a confirmation.
- Two themes, dark and light, built now (the owner's answer, 2026-11-30). `tokens.css` holds both; the theme follows the system unless the owner picks Dark or Light in Settings, which is kept in this browser. The bundled script sets the theme before the first paint; there is no inline script, so the hosted app's policy holds.

## 5. The website

Approved picture: `plan/07-mockups/site.html`.

- **Home**, top to bottom: top bar (mark, Docs, GitHub, docs search, Get started); the headline "Run a company of AI agents on your own computer.", one paragraph, Get started and Read the docs, and a status line ("Early. Free and open source under MIT." and then the installer's sentence, "It installs on Linux today." or "The installer for Linux is coming."); a picture of the app, today the designed Home (`home-needs.png`) with the caption "The new Home, as designed. It is being built now." until the built app can be shown; three sections as two-column rows ("Agents work as employees.", "Built so it cannot run away with your money.", "Yours, on your computer."); an install section ("Install it.": the one command for Linux, one sentence on what it does, one line saying macOS and Windows are coming; or, while the installer switch is off, "The installer for Linux is coming." with no command); a footer. Those words are `site/content/install/ready.yml` and `coming.yml`; `site/content/installer.yml` picks one per build, and a build without the installer does not serve `/install.sh`. The running line runs down the left of the page.
- No pricing, waitlist, testimonials, logos or numbers: there are none (`PRODUCT.md`, Evidence on Hand). Phone access is labelled as in development.
- Two sentences of the approved mockup changed when the site was built, because the code does not back them yet: the agents line first dropped Cursor (there was no Cursor adapter in that branch); it is back since the adapter landed ("Claude Code, Codex, OpenCode, Cursor, Pi, or any script or HTTP service. So far only Claude Code has been run for real."), and "Hand them tasks" says "You can watch each run live in its log, and cancel it." instead of "in plain sentences, with the raw log one click away" (the plain-sentence history is §3's "What happened"). The second one is back since step 3 was released in 0.1.1: "Each task says what happened in plain sentences, with the raw log one click away." The words live in `site/content/home.yml`.
- After review, two more: the agents line adds "So far only Claude Code has been run for real.", and "You approve what matters" says "An agent can stop and ask you before a risky step, and you can make an outside tool wait for your approval on every call." (the mockup's "Risky steps and outside tools wait for your decision, one call at a time." says more than the code: an agent asks only if it chooses to, and an outside tool waits only when the owner set it to).
- **While the repository is private** (`NUXT_PUBLIC_REPO_URL` empty, the default) the site does not claim a public source: the page description ends "The source will be published under MIT.", the status line starts "Early. The source is not public yet. It will be published under MIT.", every docs page carries a notice (about the source, not the install: a private source does not stop an install), and there are no GitHub or edit links. With the address set, the words above, the links, and a `git clone` line on Build from source. The docs open with Get started (Install, Pair a browser, Your first task); Build from source is in the last group, Contributing, for people changing zerohead; no page outside it shows a build command (`pnpm --dir site check`). The social image says nothing about the source. The two sets of words are two files, `site/content/source/private.yml` and `public.yml`; a build loads only the one its setting picks, so the other set's words are in no file of the build (`pnpm --dir site check` searches every file). `site/content/home.yml` holds the words both share.
- **Docs:** a tree on the left, the page, "On this page" on the right, previous and next, search (Ctrl K, from a static `search.json`, no server), code blocks with a copy button, and "Edit this page" (shown only when `NUXT_PUBLIC_REPO_URL` is set; the repository is private today). The tree as built: Get started (Install, Pair a browser, Your first task); Using zerohead (Companies and agents, Tasks and runs, Company memory, Budgets and approvals, Connectors, Remote access); Agents (Claude Code, Codex, OpenCode, Pi, Cursor, Scripts and HTTP); Reference (Settings, Command line); Contributing (Build from source, with running Connect yourself and making a release). `/docs` opens Install, and the old Quickstart and Build from source addresses redirect to Install and Contributing (`site/public/_redirects`). The pages are written from `README.md`, `AGENTS.md` and `plan/05`, and say only what is true.

### Stack, CMS and hosting

- **Nuxt 4** with **Nuxt UI** and **Nuxt Content**. Pages and docs are Markdown in `site/content/`, kept in git.
- **The CMS is Nuxt Studio** (free, MIT, self-hosted): it edits `site/content/` and commits to the repository. It needs a server route for sign-in, so it runs on a separate editing deployment; the public site is generated as static files. If Studio does not work on Cloudflare Workers (untested), the second choice is Decap CMS.
- **Hosting:** Cloudflare Workers static assets, plus one small Worker that answers only `/download/*` from the R2 bucket `zerohead-downloads` (`site/worker/download.js`; every other address is a static file that never runs it). The owner sets up the domain and the Cloudflare account; after that, an agent may deploy the website when the owner asks, with the access the owner set up (the owner's answer, 2026-11-30). This applies to `site/` only: Connect is still never deployed from an agent session, and agents never run `wrangler login`.
- Fonts, icons and images are files on the same address, like the app. Icons come from the Lucide collection installed locally (`@iconify-json/lucide`), rendered as inline SVG, so Nuxt UI never calls the Iconify service. Dark by default, light when the visitor's system asks for it, from the package's two token sets with no script; there is no theme switch on the site.
- The site loads nothing from another address (checked in a browser by `pnpm --dir site check`). **Content-Security-Policy, decided in step 6:** the site sends none for now. Each generated page carries two small inline scripts (an import map and `window.__NUXT__` with the public settings, both different on every build because they hold the build id) and one inline `<style>` with Nuxt UI's unused colour scales, so a strict policy would need per-build hashes. The site has no sign-in, no form and nothing from another address, so the cost is not worth it yet; revisit if the site ever gets either.
- Avoid Nitro v3, Nuxt 5 and the CSS `light-dark()` function until they are stable.

## 6. Code layout

```
design/   new: tokens.css, tailwind.css, fonts.css (+ fonts and licences), a check script
web/      the app; depends on design/
site/     new: Nuxt app; content/ holds the pages and docs; depends on design/
```

`AGENTS.md` (layout, stack and commands) and the CI file are updated in the same pull request that adds each folder. CI gets a `design` check and a `site` job (typecheck, static build, link check); a change under `design/` also runs the `web` job.

## 7. Order of work

Each step is its own branch and pull request, and each keeps the end-to-end test (`crates/server/tests/e2e.rs`), the web tests and the hosted app's policy check green.

1. **`design/` package.** Tokens, fonts, the check, and `web/` switched to the new tokens with no layout change, so the whole app turns dark in the new colours at once. The `link:` dependency needs Vite's `server.fs.allow`, a lockfile change, the CI cache path and the Connect interop build checked, and the service worker must precache the font files.
2. **App shell and Home.** Sidebar with the agents and the running line, the agents' state with its tint, the new Home.
3. **Tasks and one task.** Built, see "Step 3, as built" below.
4. **Team and Memory**, drawn first and shown to the owner, then built. Built, see "Step 4, as built" below.
5. **The other screens** (Runs, Projects, Spending, Connectors, Activity, Settings) and the phone layout, checked at 360 px.
6. **`site/`.** Home page, docs with the first pages, then a trial of Nuxt Studio on its own deployment.

The owner said to build on 2026-11-30. The server's seen mark for failed runs (§2) is built beside step 1 and used by step 2, which also added `runs.list {unseen_failed: true}` so the app can ask for the failed runs not yet seen.

Step 2, as built: the state is computed in the app (`web/src/lib/agentsState.ts`, fed by `useAgentsState`) from `agents.list`, `approvals.list` (pending), `memory.proposals`, `budgets.list`, `runs.list` (the newest 100) and `runs.list {unseen_failed: true}`, all kept current by events. An approval card says "<Agent> asks: <its title>.", because an approval's title is the agent's own words and cannot be turned into a verb phrase safely. "Approve" on Home opens the approval's own confirmation (with the details and the optional reason) in a sheet; nothing is decided by the card. After the decision, Home says what it did ("Approved. Ada will run again once.") until the owner leaves Home. Failed runs count, and are marked seen, only on a computer of `api_level` 2 or more (`plan/05` §9); an older one has no seen mark, so that source is left out. The spend line's month follows the calendar while the tab is open. Opening a failed run, or its task, marks it seen. The latest step under "Running now" was the run log's own one-line summary of its latest text or tool line (pid, session, usage and stderr lines are skipped; nothing left reads "Working"), until phase 3 wrote the mapping per adapter (replaced in step 3: Home now says it with the shared words of `web/src/lib/whatHappened.ts`). "Finished today" uses this device's day. Setup steps live in the app: an agent, a task, a memory page, and notifications on in this browser (or "Not now", kept in this browser).

Step 3, as built: Tasks and one task are redrawn after the mockup (§3 has the rules). New in the app: `web/src/lib/whatHappened.ts` (events into sentences, used by the task page and Home), `web/src/lib/tasks.ts` (filters, "Waiting on you", the state in words, the cost words, the title sentence), `costs.by_task` and API level 3 on the server (`plan/05` §3; the Tasks list leaves the cost out of an older computer), and the parsers' `summary` now holds the key argument of a tool call. The Home approval sheet moved to `web/src/components/ApproveSheet.tsx` so the task page opens the same confirmation. Home's "Running now" line now uses the shared words ("Reading the memory page Login flow.", "Running the tests."), with a full stop. The other screens keep their titles. Checked at 1280×800 and 360×780 in both themes with the real server and the fake agent: `web/e2e/tasks.spec.ts`. Fix round 1 after review: both screens start where Home does and dock their box (the shell no longer pads them); folding, "tests" and "build" and unanswered calls say only what happened (§3); the task page follows the computer's seen mark and takes its approval card from the pending approvals; the box is a textarea with strict keys (§3); a failed run's output is behind "Show all"; commands hide secrets; the card counts further code blocks; the history is described again only when what it reads changes.

Step 4, as built (web only: no server change and no `API_LEVEL` raise): Team, one agent, Memory and one memory page are redrawn after the mockup (§3 has the rules). New in the app: `web/src/lib/team.ts` (the outline, the title sentence, spend against a budget, a run's state in words), `web/src/lib/useAgentRows.ts` (the agents' lines, moved out of `AppShell.tsx` so Team uses the sidebar's own words), more rules in `web/src/lib/memory.ts` (the title sentence, pages by recency, a change in words), `web/src/components/memory/PageHistory.tsx`, `web/src/styles/team.css`, and `AgentSettingsView` restyled as facts. Team, one agent, Memory and one page fill the working area like Home (`drawn` in `AppShell.tsx`). Every existing feature stays reachable (New agent with More settings and the "Meet" screen, editing the settings and instructions, pause and resume, Run now, budgets, the runs, memory create, edit, delete, search, the change feed with diffs and Undo, proposals). Checked at 1280×800 and 360×780 in both themes with the real server and the fake agent: `web/e2e/team.spec.ts` (three agents in an org, one running, one held by a budget at its spend, a proposal from a low-trust agent, a page with two changes, Undo cancelled at its confirmation).

## 8. How each step is checked

- Screenshots at 1280×800 and 360 px wide in all four agents' states, compared with `plan/07-mockups/`. The fake agent produces working and needs you; a company budget set at or below the month's spend with hard stop produces stopped at once (`plan/05` §3, `budgets.set`).
- Contrast measured on every surface, in every state.
- Keyboard: every control reachable, focus visible.
- Reduced motion: nothing moves, and the state is still said in words.
- The hosted build (`pnpm --dir web build:hosted`) and `pnpm --dir connect interop` show no policy violation.

## 9. Questions for the owner

Answered by the owner on 2026-11-30:

1. **Light theme:** build it now (§4).
2. **Failed runs:** count as "needs you" until opened (§2).
3. **Domain:** the owner sets it up with the Cloudflare account; then the website is deployed from here (§5). Done on 2026-11-30: the website is at `https://zerohead.app`, deployed from the commit of fix round 2 with `NUXT_PUBLIC_REPO_URL` empty (the source is private). `www.zerohead.app` and `zerohead.dev` serve nothing yet.
4. **The Claude Design canvas:** kept up to date with the approved screens, beside `plan/07-mockups/`.

None open.

## 10. Later: Assistants

The owner asked on 2026-11-30 to note this for later. It is not designed and not part of the order of work in §7.

zerohead is built around a hierarchy: agents report to a manager in an org tree. The owner also wants a second section, called **Assistants** (or "Personal assistants"), where **each agent reports directly to the owner**: no manager above it and no coordinating agent in between.

What this will need when it is designed:

- A place in the sidebar beside Home, Tasks, Team and Memory.
- A decision on where assistants live: inside a company with no manager, or outside any company, with their own memory and budget.
- How the owner talks to one: most likely a conversation per assistant, not tasks handed down a tree.
- The same safety rules as every agent: runs that end, budgets, approvals, and nothing that wakes an agent except the owner's decision.

## 11. Not verified

- The mockups are HTML drawings, not the app. The phone layout was only checked for overflow, and the animations only in still pictures.
- On the live site (`zerohead.app`), Cloudflare adds its own analytics script to every page (the zone's Web Analytics setting, seen on 2026-11-30). The build itself loads nothing from another address; the live site does until the owner turns that setting off (`site/README.md`, "Deploying").
- Nuxt Studio on Cloudflare Workers is untested, and so is online editing (it needs a GitHub OAuth app and a server deployment, `site/README.md`). Studio in `pnpm --dir site dev` works: an edit in its Markdown editor was written to the file and changed only that line; an edit in the home page's form saved the right words but rewrote all of `home.yml`. Nuxt with the linked design package works.
- The screens under More are not drawn. Team and Memory are built from drawings the owner approved "for now"; the changes the mockup shows and the server does not support (a per-page count of changes in the list) are left out (§3).
- Step 3's sentences are written from the parsers and their fixtures, which are documentation examples for Cursor and Pi and nothing for OpenCode; only Claude Code and Codex have a captured run, and each calls only a shell command in it. How a real run's tools read in words has not been seen (see "Not backed by a fixture" in §3).
- The cost of a task is over all time and counts every usage report of its runs; a report that restates a running total (an adapter that reports more than once per run) would count twice, as it does in Spending.
