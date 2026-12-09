# Plan 17: how running work looks

**Status: Approved 2026-12-08 with the recommended choices (every line of section 11), and built
the same day (web only, no server change, no new API level). Section 14 says what was decided
while building, in the fix round after its review, and what was left out.**

**One task's page is redrawn by plan/24 (2026-12-10): the answer in the middle, the history as
rounds in a map at the side. What this plan says of the task's lead and "What happened" holds for
the run's own page; on the task it is superseded.**

**2026-12-09, decided with the owner ("a run should always be inside a task, and a task under the
agent"): Runs left the menus.** More no longer has Runs. A run is reached from its task (What
happened, Show the raw log) or from its agent's page (Recent runs, All its runs); `/runs` and
`/runs/:id` still answer their links. A run's crumb says where it lives: Tasks / the task's number
/ when, or for a run with no task Team / the agent / when. An agent's page shows Its tasks above
Recent runs, and the Tasks list is grouped: Waiting on you, then each agent in the Team's order,
then Unassigned.

The owner's words (2026-12-08): "Also update the design of the running tasks, it looks very
weird, look at how others are building agents and use a nicer UI." The owner chose all four
screens: one task while an agent works, Home, the Tasks list, and Runs with the run log.

- The mockup: `plan/17-mockups/running.html`. Open it from the repository. Its controls switch
  the screen, the state of the work, the theme, and on a run the two views of the log.
- The research: `plan/17-mockups/research.md`.
- Pictures of the app today and of the mockup are outside the repository (section 13).

## 1. The direction in five lines

1. **The one thing that matters now sits right under the title**, in every state: the live step
   while it runs, the request when it waits on you, the result when it finished, the failure when
   it failed. Today all four are the last line of a long list.
2. **The agent's words carry the story; what it did folds under them.** Thirteen equal rows
   become four or five passages. A failed step is never folded away.
3. **Lists say what is happening, not only that something is.** A running row on Home, Tasks and
   Runs reads "Running the tests.", a waiting row reads what is asked.
4. **Runs and one run are drawn like the rest of the app**: a title sentence, rows and hairlines,
   and the log in two views, in words and raw, with a call and its result on one line.
5. **No new data and no new way to start work.** Everything comes from events the server already
   sends. Stop is the one control that moves, and it only ever ends a run.

## 2. How the app was looked at

The app was built from this branch and run on a temporary home and a free port, with Chromium
through Playwright. Five screens (Home, Tasks, Runs, one task, one run) were photographed in four
states (running, waiting on an approval, finished, failed), at 1280×800 and 390×844, in dark and
light: 80 pictures, plus the whole length of every page longer than the window.

**What made the work.** `zerohead-fake-agent` only prints "busy line N", which shows nothing of
how tool calls look. So the agents in the pictures ran **a scripted stand-in**: a shell script
that prints the lines Claude Code prints for a made-up bug fix (reading three files, a search,
edits, a failing test run, a second run) at five seconds a line. It reads no file, changes
nothing and calls no model, and it hands over to the real `zerohead-fake-agent` to ask for the
approval. No real agent CLI was run. The script lives outside the repository and is not part of
this change.

What is said below is said from the pictures.

## 3. What is wrong now

### One task (`/tasks/:id`)

- **Every line weighs the same.** "Read the task." and "Found the cause: an expired session
  cookie is never cleared…" are two rows of the same size, colour and height, each with its own
  hairline and its own time. A run of 90 seconds is 13 rows; the same minute is printed eight times
  down the left edge. The owner has to read all of it to find the two sentences that matter.
- **The newest thing is the hardest to see.** The live step is the last row. At 1280×800 it sits
  on the bottom edge, touching the write box; on a phone it is off the screen, and the page
  opens on the oldest line.
- **"Sending this wakes Ada." lies on top of the list.** The note belongs to the write box but
  floats over the last row, so the live step and the note read as one crowded block.
- **A finished task does not say what was done.** The agent's answer is row 16 of 17, below the
  fold. The top of the page says only "Finished just now".
- **A failed task hides why.** The last row says "Failed. Exited with code 1. It will not be
  retried automatically." and the error itself is behind "Show all". Nothing says what the owner
  can do next.
- **A waiting task ends with "Finished."** After the amber "Asked you to approve… Waiting for
  you." comes "Finished. Cost $0.0123.", which reads as the opposite.
- **A run cannot be stopped from here.** Stop is on the run page, behind "Show the raw log",
  which is itself below the list.

### Home (`/`)

Home is the closest to right. What is off:

- **The part that changes is the quietest.** "Ada is working on Fix the login redirect" never
  changes and is the large line; "Running the tests." is small and muted under it.
- **Every row has a button.** "Watch" on each running row and "Open" on each finished one are
  outlined buttons of the same weight; on a phone each takes a line of its own, so a row is three
  lines tall. The row could be the link.
- **A file is named differently here.** Home says `repo/tests/auth_redirect.rs` where the task
  page says `tests/auth_redirect.rs`: Home's line is made without the project's folder.
- **Finished and failed say nothing of the outcome.** A finished row reads "Task 3. Cost
  $0.3812."; the failed card reads "Failed just now. Open it to see what happened."
- **An empty section is drawn.** "Finished today: Nothing has finished today." takes two lines
  while agents are working.

### Tasks (`/tasks`)

- **A running row says only that it runs.** "Running, 1 min" at the far right; what the agent is
  doing is one click away, though Home has it.
- **A waiting row does not say what is asked.** "Waiting on you" is amber, as it should be, but
  the owner has to open the task or go Home to learn the question.
- The rest of the list is right and stays.

### Runs and one run (`/runs`, `/runs/:id`)

These two were never redrawn (`plan/07` step 5 is not built), and they look like another app.

- **One run is a wall of boxes.** Every event is a bordered box. A call and its result are two
  boxes, so reading one file is "Read" and then "Read — ok" with the body "ok". A run of 90
  seconds is 38 boxes and 2,500 pixels tall.
- **Machine lines sit in the story.** The process id, the session id and two usage-window lines
  ("five_hour: 31% used") come before the agent's first word.
- **Every line carries the full date.** "Dec 8, 09:49:21 AM", 38 times.
- **Paths are whole.** `/tmp/…/repo/src/auth/redirect.rs` where the task page says
  `src/auth/redirect.rs`.
- **The error is printed three times** on a failed run: in the header, as two stderr rows, and in
  the last box.
- **A run that ended by asking for approval says "Succeeded"** with the result "Approval
  requested.", while every other screen says the task waits on the owner.
- **"Live log"** is the heading of a run that ended hours ago.
- **The run page has no words.** The sentences of "What happened" exist only on the task page.
- **The Runs list** has two full-width select boxes above two rows, a state pill, a robot icon,
  "#3", and two bare numbers side by side ("1m 17s  1m ago"). Its title is not a sentence, and
  its column is wider than every other screen's.
- **"Cancel run"** has the heaviest outline on the screen, next to a state pill.

## 4. What others do

Ten products were read (`plan/17-mockups/research.md`, with links). Wherever their pages speak
to a point, they agree on six things:
one live line that is replaced instead of added to; tool calls that are small and fold under the
agent's own words; a call and its result as one entry; waiting on the person as its own state,
answered in place; a result at the end, not the last line of a log; and a raw log that is one
step away and never first.

zerohead already has the hard part, the plain sentences. What it lacks is the order and the
weight those products give them. What is not taken: boxes, pills and coloured rails around tool
calls, spinners and progress bars (`DESIGN.md`); plans, diffs and test counts (the events do not
hold them, section 9); anything that decides or starts work by itself.

## 5. The design

Three rules hold on every screen.

- **The lead.** One block under the title says the one thing that matters now. It is not a card,
  except when it needs the owner (the request slip, as today).
- **Passages.** Inside "What happened" a passage is one thing the agent said and, under it, what
  it did until it spoke again.
- **Rows are links.** A row of work opens that work. No button per row.

### 5.1 One task

From top to bottom: the crumb and the title (unchanged), the line of facts, the lead, "What
happened", the links, Details, and the write box docked at the bottom.

| The work is | Line of facts | The lead |
|---|---|---|
| Running | Ada's face with the water ring, "4 min", the project, and **Stop** at the right end | A water dot and the live step: "Running the tests." |
| Waiting on you | Ada's face with the amber ring, "Waiting on you" in amber, the project, the cost so far | The request slip, as today: who asks, what, why, the command, **Approve** and Look first |
| Finished | "Finished 09:54, after 5 min", the project, the cost | The agent's answer in full, and under it the links "3 files changed", "1 memory page written", "Handoff" |
| Failed | The alert icon and "Last run failed", the project | "The run failed after 3 min. Exited with code 1.", the error's last lines in the code font, and "It will not be retried automatically. Write to Ada below to have it try again." |

**What happened, in passages.**

- Each passage has one time at its left, the minute it began.
- The agent's own words are in the text colour at the size of body text. The owner's words
  ("**You** wrote: …") look the same, with "You" in bold.
- Under the words, one muted line says what the agent did before it spoke again: "Read 3 files
  and searched the code." It has a small arrow and opens in place to today's sentences, one per
  step, each with its time to the second: "Read `src/auth/redirect.rs`."
- What the agent did before its first word sits under "**Ada** started working."
- **A step that failed is never inside a fold.** It has its own line under the passage, with the
  alert icon, in plain text: "Ran the tests. It did not work."
- Folds start closed. In the pictures of a running task one is opened, to show what is inside.
  On a phone the folded line's target is 44 px tall.
- No hairline between passages. They are prose, not a list; space separates them.
- The live step is not a row of the list any more. It is the lead.
- The list ends with how the run ended: "Finished after 5 min. Cost $0.3812.", "Failed after
  3 min. Exited with code 1.", "Stopped before it finished." or "Timed out after 10 minutes."
  When the run ended by asking for approval, the amber "Asked you to approve: Run the database
  migration. Waiting for you." is the last line, and no "Finished." follows it.
- The agent's answer is the lead of a finished task and is not said a second time in the list.
- When a task has had more than one run, each earlier run is one line that opens: "09:12 **Ada**
  worked for 6 min and finished. Cost $0.2100." The newest run is shown in passages.
- "Show the raw log" stays one link away, under the list, and opens the run on its raw view.

**The write box.** The dock has the page's own colour behind it, so the list scrolls under it
and never shows through. "Sending this wakes Ada." belongs to the dock and sits on the box. The
list ends with clear space above it.

**On a phone.** The same order. The line of facts wraps; Stop keeps the right end and a 44 px
target. The lead is on the first screen in every state, which is the point: today a phone shows
the eight oldest lines. Times keep their narrow column.

Pictures: `after/task-<state>-<size>-<theme>.png`, and `-full` for the whole page.

### 5.2 Home

Home keeps its shape: the title sentence, the cards for what needs the owner, "Running now",
"Finished today", the write box.

- **A running row** is a link to its task. First line, as today: "**Ada** is working on Fix the
  login redirect". Second line: the live step, one step stronger than today (secondary text, not
  muted, 13.5 px). At the right: how long it has run. No "Watch" button.
- **A finished row** is a link to its task. "**Ada** finished Fix the login redirect", under it
  the agent's answer (the run's `result_text`, so no log is read for it), at the right the cost
  and the time. No "Open" button.
- **The failed card** says why: "**Ada**'s run on Fix the login redirect failed." and under it
  "Failed 2 minutes ago." (the word Failed in amber, as today) followed by the first line of the
  error. **Open** stays, as the one main button.
- **The request card** is unchanged.
- **"Finished today" is not drawn when nothing finished** and something else is on the screen.
  "All quiet." with nothing finished keeps its one line.
- File names are said from the project's folder, as on the task page.
- **The sidebar and the phone's strip do not change.** An agent's line under its name keeps the
  task's title: a step would flicker in a column that narrow.

On a phone a running row is two or three lines of text with the time at the right of the first;
the row is 60 px or taller, so it is its own target.

Pictures: `after/home-<state>-<size>-<theme>.png`.

### 5.3 Tasks

One change per kind of row, and nothing else.

- **A running row's second line is the live step**, "Running the tests.", in place of "Task 4.
  Ada, in Website." The face already says who, the title says what.
- **A waiting row's second line is the question**: "Ada asks: Run the database migration."
- A failed row, a finished row and a row with no agent stay as they are.
- The live step is asked only for rows that are running, with the hook Home uses, never for
  every row of the list.

Pictures: `after/tasks-<state>-<size>-<theme>.png`.

### 5.4 Runs

Redrawn in the app's own language. It stays under More.

- **A title sentence**: "Two runs are going.", "No run is going.", and "**One run** failed."
  (underlined in amber) while a failed run has not been opened. Under it, a line with what else
  happened today.
- **Filters as on Tasks**: All, Going, Failed, with their counts, then "More filters", which
  holds the two pickers for an agent and a task that fill the top of the screen today.
- **Rows with hairlines**, each a link to its run: the agent's face (water ring while it runs),
  "**Ada** on Fix the login redirect", and under it what Home would say (the live step, the
  answer, the first line of the error, or "Asked you to approve: …"). The answer and the error
  are on the run itself and the request names its run (`Approval.run_id`), so only a run that is
  going has its log read. Then the state in words
  ("Running, 4 min", "Finished, 5 min", "Failed, 3 min", "Stopped", "Timed out", and "Ended,
  4 min" for a run that ended by asking), the cost, and when it started.
- A failed run that has not been opened has an amber dot and "Failed", as on Tasks; once opened
  it is plain.
- The column is 760 px, as everywhere.

On a phone the cost and the start time drop out of the row; they are on the run.

Pictures: `after/runs-<state>-<size>-<theme>.png`.

### 5.5 One run

The same top as a task: crumb ("Runs / 8 December, 09:49"), the title "Ada on Fix the login
redirect" in Newsreader, the line of facts (state, how long, tokens, cost, "Open the task"), and
the lead.

| The run | The lead |
|---|---|
| Running | The live step with the water dot. **Stop** at the right end of the line of facts |
| Ended by asking | "It ended by asking you to approve: Run the database migration." in amber, and the link "Answer on the task". The owner answers in one place, the task (or Home) |
| Finished | The agent's answer |
| Failed | "The run failed. Exited with code 1.", the error once, and "It will not be retried automatically. Write to Ada on the task to have it try again." |

Under the lead, one switch with two views of the same events.

- **In words** (first when the run is opened from Runs): the passages of section 5.1, for this
  run alone.
- **Raw log** (first when it is opened from "Show the raw log"): every event, one line each, in
  the code font, with no box:
  - the time to the second, without the date (the date is in the crumb);
  - the tool's own name (`Read`, `Bash`, `memory_read`), then its summary: the file from the
    project's folder, the command, the pattern;
  - **a call and its result are one line.** A call that worked says nothing more. A call that
    failed says "failed" and how long it took, and its result's own line is printed under it. A
    call still going says "going" and for how long. A result that says something other than "ok"
    is printed under its call;
  - the agent's words in the body font, named by the agent;
  - stderr lines in place, named `stderr`; the end of the run as its own line.
- **Technical details**, folded, at the bottom: the run's id, the session, the process id and
  exit code, and the usage windows. They are out of the story and one click away.

The raw view follows the newest line while the run is going, until the owner scrolls up, as
today. On a phone a raw line is the time and, beside it, the name over the summary.

Pictures: `after/run-<state>-…png` (in words) and `after/run-raw-<state>-…png`.

## 6. The words

Everything is said from what `web/src/lib/whatHappened.ts` already reads. These are the new
sentences; the others are today's.

| Where | Sentence | From |
|---|---|---|
| A passage's folded line | "Read 3 files and searched the code." Each kind of step once, with its count, in the order they happened. A single step keeps today's whole sentence ("Read the task."). Names are inside the fold | The same grouping `describeRun` does today, without the list of names |
| A long folded line | "Changed 2 files, ran the tests and 1 command, and wrote the memory page Login flow." | The same |
| End of a run | "Finished after 5 min. Cost $0.3812." and "Failed after 3 min. Exited with code 1." | The run's `started_at` and `finished_at` |
| End of a run that asked | No ending line; the amber request is last | A pending approval asked in that run |
| An earlier run, folded | "**Ada** worked for 6 min and finished. Cost $0.2100." | The run |
| The lead of a failed task | "The run failed after 3 min. Exited with code 1." then the error's lines | The run's `error`, split as today's "Show all" splits it |
| What to do next | "It will not be retried automatically. Write to Ada below to have it try again." | A comment already wakes the agent, once, on the owner's press |
| Home, finished | "**Ada** finished Fix the login redirect" | Today's "worked on" |
| Runs, state | "Ended, 4 min" for a run that ended by asking | As above |
| One run, lead | "It ended by asking you to approve: …" | As above |

Money is printed as the app prints it today.

**Not said, on purpose.** The words still do not quote a tool's output (`whatHappened.ts`:
"Nothing here reads a run's raw output"). "13 passed, 1 failed" appears only in the raw view,
where the result's own line is printed. The approved picture of `plan/07` shows such a count in a
sentence; the app cannot say it today, and this plan does not pretend it can.

## 7. Where the owner acts, and how the screens link

- **Approve** and **Look first**: on Home's card and on the task's slip, as today, through the
  one confirmation (`ApproveSheet`). The run page links to the task instead of adding a third
  place.
- **Write to the agent**: the task's write box, as today. It is the only way to have a failed
  task tried again, and the failed lead says so.
- **Stop**: a plain text button at the right end of the line of facts, on the task and on the
  run, only while a run is going. It opens the app's two-button question (`ConfirmSheet`), which
  starts on Go back: "Stop Ada's run? It ends now. What it changed so far stays." with **Go
  back** and **Stop the run**. One `runs.cancel` per press. Afterwards the list says "Stopped
  before it finished." Stop replaces "Cancel run", so the button and the sentence use one word.
- **Nothing else acts.** No row, link, fold or switch starts, retries or wakes anything.

Links: a Home row, a Tasks row and "Look first" open the task. A Runs row opens the run. "Show
the raw log" on a task opens its newest run on the raw view. "Open the task", "Answer on the
task" and "Write to Ada on the task" on a run open the task. The crumbs go back to Tasks and
Runs. A failed run is marked seen only when the owner opens it or its task, as today.

## 8. The rules, kept

- **Tokens only.** The mockup links `design/tokens.css` and `design/fonts.css` and names no
  colour of its own.
- **Water only for what runs, never as text.** The water dot, the ring on a face, the sidebar's
  line. "Running, 4 min" is text in the text colour.
- **Amber only for what needs the owner.** The request, "Waiting on you", and a failed run that
  has not been opened. A failure the owner has opened is plain text with the alert icon.
- **One main button a screen.** Approve when something is asked, Open on Home's failed card,
  otherwise none. Stop is plain.
- **Rows over cards.** The only card is the one that needs the owner.
- **Motion.** One small thing is added: a fold's arrow turns in 150 ms, and not at all with
  reduced motion. Nothing else moves that does not move today.
- **The hosted app's policy.** The folds are `details` elements; no inline style, no script from
  elsewhere, no image.
- **Spending safety.** No new call can start a run. The live step on Tasks reads logs only for
  rows that are running.
- **Page tint.** Unchanged: working while something runs, the amber tint while something needs
  the owner, quiet otherwise.

## 9. What it needs

**Web only.** No change to the server, the protocol, `API_LEVEL` or the database.

- `web/src/lib/whatHappened.ts`: passages (a run's steps grouped under the agent's messages),
  the folded line's sentence, the endings with their duration, and the lead of each state. Pure
  functions with tests, read from the fixtures that exist.
- `TaskDetailPage.tsx`, `tasks.css`: the lead, the passages, Stop, the dock.
- `HomePage.tsx`, `shell.css`: rows as links, the stronger step line, the outcome lines; the
  project's folder passed to `latestStep`.
- `TasksPage.tsx`, `lib/tasks.ts`: the second line of running and waiting rows.
- `RunsPage.tsx`, `RunDetailPage.tsx`, `RunLogView.tsx`: redrawn; the raw view pairs a call with
  its result the way `describeRun` pairs them now.
- The terminal UI says the same sentences from its own copy of these rules. Its Tasks and Runs
  screens would follow in a change of their own, so the two do not drift for long.
- Browser tests: `web/e2e/tasks.spec.ts` and `home.spec.ts` look for rows and buttons this
  changes, and change with it.

### Needs a server change (not proposed here)

Each of these is something the other products show and zerohead cannot, because the events do
not hold it. None is drawn in the mockup.

| Idea | What is missing | The change |
|---|---|---|
| The agent's plan as a checklist, "3 of 5 done" | The parsers keep only a tool call's key argument, so the to-do list an agent keeps is dropped | A `Plan` event with items and their state, from the tools that carry one (Claude Code's and Codex's to-do tools) |
| What changed in a file, and "+42 −18" | Events name the file, not the change | The lines added and removed per file at the end of a run, from the project's own git |
| Pairing a call with its result for certain | Events carry no call id; calls made at once are paired by name and order | An id on `ToolCall` and `ToolResult` |
| Cost while a run is going | Claude Code prices a run only at its end | Nothing honest to show before then; left alone |
| Writing to an agent in the middle of a run | A run takes no input once started | An adapter that can; not planned |

One more idea needs no data, only a decision: saying a failed command's own last line in the
sentence ("Ran the tests. It did not work: 13 passed, 1 failed"). The event has it. The rule
that the words never quote a tool's output is `plan/07`'s, and this plan keeps it.

## 10. What this changes in earlier documents

If approved, these are edited when the screens are built, not before.

- **`DESIGN.md`, "What happened".** Today: plain sentences with times, the live step last with a
  water dot. After: passages; the live step is the lead under the title; a failed step is never
  folded.
- **`DESIGN.md`, rows.** A row of work is a link; it carries no button of its own.
- **`plan/07` §3, one task.** The order becomes facts, lead, What happened; Stop is on the task.
- **`plan/07` §3, Home.** No Watch and Open buttons; "Finished today" hidden when empty.
- **`plan/07` step 5.** Runs and one run are drawn here, ahead of the other screens under More.
- **`AGENTS.md`.** The lines on `whatHappened.ts` and the Tasks screens, when built.

## 11. The owner's choices

One per screen at most. The recommendation is drawn; the other is said, and for the task it is
drawn too.

| Screen | Recommended | The other way |
|---|---|---|
| One task | The live step is the lead, under the title, where the request and the result also sit | The live step sits on the write box, as in chat apps, with Stop beside it (mockup: "Live line", "Above the write box"; picture `after/task-running-alt-dock-…png`) |
| Home | Rows are links, no Watch or Open button | Keep the buttons |
| Runs | Keep Runs under More, redrawn | Remove the Runs list and reach a run only from its task |
| One run | Open on In words from Runs and on Raw log from "Show the raw log" | Always open on Raw log |
| Tasks | None | |

## 12. Order of work, if approved

1. `whatHappened.ts`: passages, the folded line, the endings and the leads, with tests.
2. One task: the lead, the passages, Stop, the dock. Browser test and pictures in both themes.
3. Home and Tasks: the rows.
4. One run, then Runs.
5. `DESIGN.md`, `plan/07` and `AGENTS.md`, in the same pull requests as the screens they describe.

## 13. Pictures

Outside the repository, in the build's own `screens/103/` folder (its place is in the report of
this build):

- `before/`: the app today, 112 pictures, named `<screen>-<state>-<size>-<theme>.png`, with
  `-full` for the whole length. Screens: `home`, `tasks`, `runs`, `task`, `run`. States:
  `running`, `waiting`, `finished`, `failed`.
- `after/`: the mockup, 136 pictures, with the same names, plus `run-raw-…` for the raw view and
  `task-running-alt-dock-…` for the other way of section 11.

## 14. As built (2026-12-08)

Built in the order of section 12, web only, from the events the computer already sends. The
terminal UI is not changed. The pictures of the real screens are in the build's `screens/104/`
folder, with the names of section 13.

### Where it is

- `web/src/lib/whatHappened.ts`: passages (`Passage`, `Did`), the folded line, the endings
  (`runStory`), the leads (`runLead`, `Lead`), `errorWords`, `spanWords` and the raw view's lines
  (`rawLines`). `whatHappened` returns passages and the lead.
- `web/src/components/run/`: `Story.tsx` draws passages (folds are `details`, closed), `RawLog.tsx`
  the raw view, `LiveStep.tsx` a running row's second line.
- `web/src/lib/runs.ts`: the Runs list's title, filters, a run's state and second line, one run's
  line of facts.
- The pages: `TaskDetailPage.tsx`, `HomePage.tsx`, `TasksPage.tsx`, `RunsPage.tsx`,
  `RunDetailPage.tsx`. Runs and one run fill the working area (`drawn` in `AppShell.tsx`).

### Decided while building

**What happened**

- A fold holds only calls that worked. A failed call, and one the run ended without answering,
  is its own line with the warning icon. A fold of one call is that call's sentence, with no arrow.
- A message in a passage is shortened as before (its first line, at most 180 characters, with
  "Show all"). The answer in the lead is shown whole, with its own line breaks.
- A run that reported no result leads with the last thing the agent said, but only when it did
  nothing after saying it. The message that is the lead is not said again in the list.
- The request that waits is the last line of the list, after everything its run said, with the
  later of the two times.
- An earlier run is one line that opens to its own passages. Only the newest 20 runs of a task
  have their logs read; an older one is still said, in its one line, with nothing to open.
- The line that opens a fold holds nothing that can be pressed: a memory page is named there in
  plain words, and is a link on the step inside the fold (as the mockup draws it).

**One task**

- No cost is said while a run goes (it is not known until the run ends). A done task whose newest
  run ended well says "Finished 09:54, after 5 min" and its cost without "so far".
- Stop is shown whenever a run of the task is running, whatever the lead is.
- `ConfirmSheet` starts on Go back in every place it is used (Stop, the archive, removing a key).
- The lead of a failed run shows the last 12 lines of the error.
- The other way of section 11 (the live step on the write box) is not built.

**Home**

- "Look first" on an approval's card and "Open" on a failed run's card open the task; with no task
  they open the approval and the run. On the task's own card "Look first" still opens the approval.
- A row opens its task, or the run when it has no task.
- A run that was stopped says "was stopped" (it said "was cancelled").
- A finished row's answer is at most three lines. A cost that is an estimate says "Estimated".
- "Finished today" is drawn whenever something finished, also while something needs the owner
  (section 5.2 hid it only when empty). "Nothing has finished today." is said only when the screen
  would otherwise be empty. A run that is a card is not also a row under it: one that failed, and
  one that ended by asking for an approval that still waits (it has not finished). Such a run does
  not take one of the five places either.
- The faces on Home's rows are the small ones (22 px), as the mockup.

**Tasks**

- The second line is the question for a row that waits on an approval and the live step for a row
  that runs; every other row keeps its line. The replaced line stays as the row's hover title.
- Only a row that runs reads a log, one call each.
- On a phone a row's second line wraps (Tasks, Runs, and the rows on an agent's page), three lines
  at most, as Home's rows: a question is not cut short, and a long answer on Runs stays bounded.

**Runs**

- The title leads with failures the owner has not opened, which only a computer with the seen mark
  (API level 2) can say. "Finished today" counts runs that ended well, and not one that ended by
  asking for an approval that still waits.
- With agent or task chosen under More filters and no run found, the title says "No run matches
  these filters." (the computer was asked for those runs only, so the page cannot say there are
  none at all). With no run, the title says so and no list is drawn.
- Differs from the mockup, on purpose: a failed run nobody opened has the amber ring on its face,
  as on Tasks (the mockup drew the ring on Tasks and not on Runs); More filters is on its own line
  under All, Going and Failed, as on Tasks; and a run that ended by asking keeps "Open the task"
  in its line of facts beside "Answer on the task" in the lead.
- A run that has not started says "Starting"; one that ended by asking says "Ended"; a stopped one
  "Stopped". A failure is amber until it is opened, then plain with the icon.
- All, Going and Failed are counted over the newest 100 runs. Agent and task, under More filters,
  are asked of the computer and kept in the address.
- A run with no task is titled "Ada, with no task". On a phone the cost and the start time are
  left off the row; both are on the run.
- The list marks no run seen and stops none.

**One run**

- The view is in the address: In words by default, `?view=raw` for the raw log.
- An approval is never decided on a run: the lead links to the task. While the request waits it is
  left out of the words; once decided it is said there.
- In the raw log a quick call that worked says nothing more; from two seconds it says how long;
  a failed one says "failed"; a call still going "going, 40 s"; one the run ended without
  answering "no answer". The newest 300 lines are drawn, with "Show 300 earlier" for the
  300 before them; another run's log starts at its own newest lines.
- The process, the session and the usage windows are under Technical details, with why a cost is
  an estimate. Token counts and the cost are in the line of facts, once the run has ended.

### Left out, because the computer does not send it

Everything section 9 lists as needing a server change: the agent's plan as a checklist, the size
of each change ("+42 −18"), ids that pair a call with its result (they are paired by tool name, in
order), the cost while a run goes, and what the agent is writing before it is sent. A failed
command's own output is not quoted in the sentences either: it is in the raw log, on the call's
line.
