# How other products show an agent at work

Research for `plan/17-running-work.md`, done on 2026-12-08.

**How this was done.** Every note below comes from a public page that was fetched and read: the
product's own documentation, changelog or blog. One line comes from a search result's excerpt
only and says so. Nothing was signed in to, so no product was seen
running; each note says what its maker writes about it, not what a screen looked like on the day.
Where a page said nothing about a point, the note says so instead of guessing. Nothing about
zerohead or its owner was sent anywhere.

The products are ones where an agent works for minutes or hours while the person does something
else, which is zerohead's case.

## What they have in common

Read side by side, the pages agree on six things wherever they speak to the point (several say
nothing about tool calls, and v0 nothing about long work). These are the conventions a person
who has used any of these products will expect.

1. **One line says what the agent is doing now.** It is replaced by the next one, not added to a
   list. Linear calls these activities "ephemeral" and shows only the latest.
2. **Tool calls are small and fold.** The agent's own words carry the story. What it did between
   two messages is a short line that opens for detail ("Searching" becomes "Searched", with its
   one argument). Nobody draws a box per call.
3. **A call and its result are one thing.** Linear's action has an action, a parameter and an
   optional result on the same entry. No product shows "call" and "result: ok" as two entries.
4. **Waiting on the person is its own state, said in words, at the place where they answer.**
   Linear has `awaitingInput`; Devin and Jules stop on a plan and wait; Claude Code on the web
   keeps the question until the person comes back.
5. **The end is a result, not the last line of a log.** What changed, whether the checks passed,
   and what to do next come first; the log is behind them.
6. **The raw log exists and is one step away.** Copilot calls it the session log, Devin has the
   shell, Codex keeps terminal logs with each task. It is never the first thing shown.

## Product by product

### Linear: agent sessions

- **While running.** A session has one of six states the person sees: `pending`, `active`,
  `error`, `awaitingInput`, `complete`, `stale`. The state follows from the last activity the
  agent sent. An agent must say something within 10 seconds, so the person knows the request was
  received.
- **Tool calls.** Five kinds of activity: `thought`, `action`, `elicitation`, `response`,
  `error`. An `action` is an action word, one parameter and an optional result on the same
  entry. An ephemeral activity is replaced by the next one. A session can also carry a plan: a
  checklist whose items are pending, in progress, completed or canceled.
- **Waiting on you.** `elicitation` puts the session in `awaitingInput`; the person answers in
  the same thread.
- **Take.** The split between what the agent *said* and what it *did*; one live line; a call and
  its result as one entry; a small, fixed set of states said in words.
- **Leave.** The plan checklist, for now: zerohead's events carry no plan (see "needs a server
  change" in the plan).
- Sources: <https://linear.app/developers/agent-interaction>,
  <https://linear.app/developers/agent-best-practices>

### GitHub Copilot coding agent

- **While running.** An agents panel lists sessions. A session opens to its log and an overview
  with progress, token use and how long it has run.
- **Tool calls.** The session log shows the agent's reasoning and the tools it used. It sits
  beside Overview and Files changed; a commit links back to the log that made it.
- **Waiting on you.** A box under the log steers the agent ("Copilot implements your input after
  it finishes its current tool call"). Stop session is in the log viewer.
- **Take.** The write box under the work, and Stop on the same screen as the work. The log as
  one of two views of a session, never the only one.
- **Leave.** Steering in the middle of a run: zerohead's agents start a fresh session per run and
  cannot be given input mid-run.
- Sources:
  <https://docs.github.com/en/copilot/how-tos/copilot-on-github/use-copilot-agents/manage-and-track-agents>,
  <https://github.blog/changelog/2025-10-28-a-mission-control-to-assign-steer-and-track-copilot-coding-agent-tasks/>

### Claude Code on the web

- **While running.** Sessions are in a sidebar; one opens as a conversation that can be followed
  and steered from any device.
- **Tool calls.** The page read describes the result more than the stream: a Changes card beside
  the conversation shows lines added and removed (`+42 -18`) and opens a diff with comments in
  place.
- **Waiting on you.** "If Claude asks a question and the session sits idle, you can still answer
  when you come back." The question waits; nothing times out.
- **Take.** The result first, with what changed as a short fact line that opens for detail. A
  question that waits calmly.
- **Leave.** The diff view: zerohead's events hold which files changed, not what changed in them.
- Source: <https://code.claude.com/docs/en/claude-code-on-the-web>

### OpenAI: Codex cloud and Work

- **While running.** Each task has its own workspace and runs in the background.
- **Tool calls.** The pages read say little about the stream. A finished task is said to come
  with citations, terminal logs and test results (from a search result's excerpt of the second
  source; that page itself was not read).
- **Waiting on you.** "You can review progress, answer questions, change direction, and approve
  important actions"; where an action needs approval, the person approves or declines with
  controls on the screen.
- **Take.** Evidence with the result (the checks that were run), and the log kept with the task.
- **Leave.** Nothing else was described clearly enough to borrow.
- Sources: <https://learn.chatgpt.com/docs/cloud.md>,
  <https://openai.com/index/introducing-upgrades-to-codex/> (excerpt only),
  <https://help.openai.com/en/articles/11752874-chatgpt-agent> (the page it served is titled
  "ChatGPT Work and Codex"; the quote is from it)

### Cursor: cloud agents and the agents window

- **While running.** One window lists many agents working in parallel; each can be followed from
  the editor, the web or a phone.
- **Tool calls.** Not described in the pages read. What they stress is the proof at the end:
  artifacts (screenshots, videos, logs) showing how the agent checked its work, and a diff view.
- **Waiting on you.** Follow-ups are written to the agent in the same place.
- **Take.** A list of agents where each line says what that agent is on.
- **Leave.** Artifacts: zerohead's agents produce none.
- Sources: <https://cursor.com/blog/cloud-agents>, <https://cursor.com/docs/cloud-agent.md>,
  <https://docs.grok.com/build/agents-window/agent/agents-window.md> (where the agents window's
  documentation was found on the day)

### Devin

- **While running.** A Progress tab joins the shell, the editor and the browser into one list of
  steps. "Follow Devin" highlights each action as it happens.
- **Tool calls.** A step is a line; clicking it shows its detail, and a shell command links to the
  progress update it belongs to.
- **Waiting on you.** Devin proposes a plan and waits for approval, unless set to approve itself.
- **Take.** Steps that are one line until asked; detail behind a click.
- **Leave.** The panes for a live shell, editor and browser. zerohead has none of them and should
  not pretend to.
- Sources: <https://docs.devin.ai/work-with-devin/devin-session-tools.md>,
  <https://docs.devin.ai/release-notes/2024.md>

### Jules

- **While running.** "An activity feed as each step completes", with a short explanation of each
  change and a small diff preview per file. The person can pause at any time.
- **Tool calls.** Steps of the plan open for detail.
- **Waiting on you.** The plan is shown before any code is written and waits for "approve plan";
  it approves itself after a while ("no need to babysit").
- **Take.** A feed of finished steps with one live step, and a clear stop.
- **Leave.** Approving by timer. In zerohead an approval never decides itself, by rule.
- Sources: <https://jules.google/docs/running-tasks/>, <https://jules.google/docs/code/>,
  <https://jules.google/docs/review-plan>

### Replit Agent

- **While running.** Tasks sit on a board with the columns Drafts, Active, Ready and Done; a task
  opens as a thread with a live status.
- **Tool calls.** Not described in the page read.
- **Waiting on you.** Ready is the column for work that waits for the person, who applies or
  dismisses it.
- **Take.** When finished, the work log, the test results and a preview come together.
- **Leave.** The board. zerohead's Tasks is a list with four filters and stays one.
- Source: <https://docs.replit.com/core-concepts/agent/task-system.md>

### Factory

- **While running.** Sessions, with what they produce (diffs, documents) shown beside them. They
  can be filtered and grouped.
- **Tool calls.** Not described; the settings allow hiding the agent's to-do list, so one is
  shown by default.
- **Waiting on you.** Notifications when a session finishes or asks for input.
- **Take.** Nothing new beyond the above.
- Sources: <https://docs.factory.com/factory-app/overview.md>,
  <https://docs.factory.com/factory-app/quickstart.md>

### v0

- A builder where the person and the agent take turns beside a preview; versions of the result
  are the unit, not long background runs. The page read says nothing about showing long work.
  Nothing to take.
- Source: <https://v0.app/docs/quickstart>

## What zerohead takes

| From | What | Where in plan 17 |
|---|---|---|
| Linear, Devin | One live line that is replaced, never a growing list | The lead under the title; Home and Tasks rows |
| Linear, Copilot | The agent's words carry the story; what it did folds under them | "What happened" in passages |
| Linear | A call and its result are one entry | The raw view, one line per call |
| Linear, Claude Code on the web | Waiting is a state said in words, answered in place | The slip stays where it is; lists say what is asked |
| Claude Code on the web, Codex, Replit | The end is a result with its facts, the log behind it | The lead when finished or failed |
| Copilot, Jules | Stop sits with the work | Stop in the lead, on the task and the run |
| Copilot, Devin | The log is a second view, one step away | The run page: In words, Raw |

## What zerohead leaves

- **Boxes, pills and coloured rails around tool calls, spinners, shimmer and progress bars.**
  `DESIGN.md` has rows and hairlines, no chrome, and one piece of motion.
- **A plan checklist, a diff, test counts and a progress figure.** The events do not hold them
  today. They are listed in the plan as needing a server change, not drawn as if they existed.
- **Approvals that decide themselves** and anything that starts work without the owner's press.
- **Mid-run steering.** A run takes no input once started.
- **Boards and panes.** They add surfaces; the owner asked for less on screen.
