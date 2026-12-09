# 24. One task's page: the answer in the middle, the history as a map

Status: approved by the owner on 2026-12-10 with the recommended choices (§7), and built the same day (build 117, web only: no server change, no API level, no terminal UI change). §8 says what was decided while building. The terminal UI keeps its task screen for now.

The owner (2026-12-09): one task's page (`TaskDetailPage.tsx`) is too texty and has no coherence. You can't tell what is going on at a glance. "What happened" should become a small minimap at the top right, with the main output in the centre.

Mockup: `plan/24-mockups/task.html`. It links `design/` and has switches for the theme, desktop or phone, and waiting, running or done. Press a round in the map to see it.

## 1. What is wrong today (task #4, "Formal teams")

1. **The lead is a wall.** The lead is the agent's whole last message, shown as raw markdown (`**What I need from you**`). The three things it asks the owner to do are buried in it.
2. **No rounds.** "What happened" gives every comment and every run the same weight: 13 rows, each with "Show all". The agent's comments repeat the lead. Nothing shows the shape: you asked, it worked, it answered.
3. **No state at a glance.** Cost and time are spread over the rows. Nothing says what state the task is in, or whose move it is.

## 2. The page

**Centre column: the answer** (`--column-width`).
- Crumb and title, as today.
- **The state line:** a dot, then the state in words and whose move it is ("In review, waiting on you", "CEO is working", "Done"). Then the agent, the runs, the total cost and the total time. Stop sits on this line while a run is going, as today.
- **What it needs from you** (§3), only when the task waits on the owner.
- **The live step** while a run is going (`runLead` / `latestStep`, as today), with the water dot.
- **The newest answer**, rendered as markdown with headings, lists and code, at reading width. This is the newest output of the newest round: the comments its run wrote, or else the run's final message. Older answers are not repeated here.
- Under the answer, "› What CEO did · 1 min · $2.11" folds that round's run passages (`plan/17`'s folds of tool calls), so nothing is lost.
- Details (assignee, project, parent, and so on) stay below, as today.

**Right rail: the map** (1100 px and wider: sticky, 300 px).
- At the top: the total cost, the runs and the time.
- **What happened**, as rounds. A round is one compact button:
  - a state dot: water while its run goes, amber while it waits on you, a hollow ring when finished, the plain failure mark when failed;
  - the time and "You: <first words>";
  - under it, "CEO · 2 min · $1.96".
- The newest round is marked current. Pressing an older one shows that round in the centre: what you asked, what it answered, its fold. Above it is "Round 1 of 3 · Back to the newest". The address keeps the round (`?round=1`), so Back and a shared link work.
- **Links** (today beside the column at 1620 px and wider) move under the rounds.

**Narrower than 1100 px, and on a phone:**
- The rail becomes a "History · 3 rounds" row under the state line, 44 px high.
- It opens the same list in place, right under the row, and pushes the answer down.
- The total sits on the state line already, so the open list leaves it out.

## 3. "What it needs from you"

Shown only when the task waits on the owner: in review, an approval waiting, or a question.
- **In review:** take the newest answer. Find a heading, either a markdown heading or a line that is all bold, matching `/need from you|asks?|to do/i`. The numbered or bulleted list right under it is the asks. The card shows that list, and the answer below it leaves that part out.
- **No such heading:** no card. The answer is shown whole, and the state line still says "waiting on you".
- **An approval waiting:** the card shows the approval's title and Approve, as Home does (`ApproveSheet`).
- **A question:** the card shows the question.
- The card holds the comment box, labelled "Reply to CEO", so answering is right there. Approve and Reply keep their confirmation rules.
- It is the one amber thing on the page: `--needs-raised` with a thin `--light` edge and an amber dot. No parsing beyond the heading rule.

## 4. Rounds (`web/src/lib/whatHappened.ts`, pure)

`rounds(history)` returns `[{ asker, request, runs[], output, cost, duration, state, at }]`.
- A round opens with the owner's comment, or the task's description for the first round. It holds every run that comment caused, and the agent comments and final messages of those runs. A run that no comment caused (an approval decision, a routine, the first assignment) opens a round whose request says why ("Approved", "Routine", "Assigned").
- `state` is running, waiting, finished or failed, from the round's newest run and the task.
- `output` is the round's newest agent comment, or else its last run's final message.
- Cost is summed from the costs the page already reads (`costs.by_task` by run), and duration from the runs' start and end. Unpriced usage is never `$0`: the round says "cost unknown".
- `runLead` and `latestStep` stay as they are for the live step.

## 5. What stays

- The raw log ("Show the raw log").
- Stop and its confirmation.
- `useMarkFailedRunsSeen`.
- The Details section.
- `TaskRow` on the lists.

Nothing here calls the server more than today.

## 6. Tests

- Unit tests for `rounds()`: a first round from the description, a comment that caused two runs, an approval round, a running round, a failed round, unpriced usage.
- Unit tests for the asks: a markdown heading, a bold line, a bulleted list, no heading, a heading with no list after it.
- A page test: the state line, the card only when waiting, pressing a round, Back.
- `web/e2e/tasks.spec.ts`: pictures of a task waiting, running and done, in both themes, at desktop and phone widths (with the history open).
- `DESIGN.md` and `PRODUCT.md` hold: quiet, tokens only, amber only for the asks, 44 px targets on a phone.

## 7. Choices (the owner took the recommendation on both, 2026-12-10)

1. **Where the map sits from 1100 to 1620 px:** in the rail (recommended), or as the History row up to 1620 px.
2. **What the card holds:** the asks and the reply box (recommended), or the asks only, with the reply box staying at the end of the page.

## 8. Decided while building

1. **Rounds come from times.** A run carries no wake reason, so a round is what the owner wrote (or the description, or an approval's answer) and every run created after it until the next one. An agent's comment goes with the run that was going when it was written (its start to its end), else with the round of its time. Only the owner's comments open a round; zerohead's own notes are shown with the round they fall in ("Marked done: …"), and its note on a failed run is left out, as before.
2. **The owner's words in a row before any run are one round** (joined), so two comments sent while a wake-up waits do not make an empty round. A comment that nothing ran after (on a task that is done) is a round with no run: a plain mark, "No run", never water or amber.
3. **Who asked.** The first round's asker comes from `task.created_by`: "You" for the owner, the agent's name for an agent, none for zerohead itself (a routine's or a trigger's task). A later round is opened only by the owner's words or by an approval's answer, said as "You approved: …" or "You declined: …" with no asker. A run that nothing new caused (Run now, a reopened task) joins the round before it, since a run carries no cause.
4. **A round's cost** is its ended runs' `cost_e7`, added up: "$1.96", "$1.96+" when some run had no price, "cost unknown" when none had. A run going counts in time but not in cost. The task's total on the state line and at the top of the map stays `costs.by_task` (`taskCostWords`' short words), asked only at level 3, as before.
5. **A round's state**: starting while its newest run waits to start (a plain mark, never water); running while it goes; waiting while a request of its runs waits, or when it is the newest round of a task in review; failed when its newest run failed or timed out; finished otherwise. The plain ring is "finished" (`.dot[data-tone="done"]`). On the state line only the dot is amber; the words are plain.
6. **"In review, waiting on you" is this page's own.** Home, the Tasks list, the sidebar and the page tint still count only what `waitingTaskIds` counts (approvals, unopened failures, a team's task): changing them is out of this plan's scope.
7. **A question** has no record of its own: the card's cases are a pending approval (Home's slip, with Approve through `ApproveSheet`, Look first, the command and "and N more in the details") and the asks of an answer in review. Every pending approval of the task is in the card, and the asks of the newest answer are drawn under them when both exist.
8. **The asks heading** matches `/\b(needs? from you|asks?|to do)\b/i` on a markdown heading or a line that is all bold (`**…**` or `__…__`, a colon allowed). The word boundaries keep "### Tasks created" from turning amber. The list is the numbered or bulleted items right under it (blank lines between items and indented continuation lines kept); a heading with no list under it gives no card. Only the newest answer of a task in review is read.
9. **One write box.** It is in the card while the card shows ("Reply to Ada", with "Sending this wakes Ada."), and docked at the bottom otherwise, with the same sending rules (one send per press, Enter and Shift+Enter, touch screens, composition). On a wide screen the docked box lines up with the middle column.
10. **What the middle shows.** The newest round: its answer only. A newest round still running with no answer of its own: the last answer given ("Ada's last answer, 22:58"), with the live step above it. A newest round with no answer that is not running (nothing ran yet, or a comment on a task that is done): what the owner asked, then the last answer if there is one. An older round: what was asked, then what it answered. The answer and the request are drawn through `SafeMarkdown` (no images; links open outside).
11. **The lead stays** for a run waiting to start, a failed or timed-out run (the error's own lines and "It will not be retried automatically") and a stopped run, as the region "Now"; the live step is the same region. They show on the newest round only.
12. **Kept on purpose:** the files changed, memory pages read and written, and Handoff buttons under the fold (task-wide, as before); "Show the raw log" opens the shown round's newest run (the task's newest run for a round with no run); "No run has worked on this task yet."; the decided note after Approve; Links, now under the map (from 1100 px) or under the History row, never hidden by it.
13. **The map is one element, placed by the grid.** It sits after the state line in the page, so the History row and the list it opens are right under it below 1100 px; from 1100 px the grid puts it in a 300 px sticky column. The total at the top of the map is hidden while the list is open below 1100 px (the state line has it). The 1620 px Links rule is gone.
14. **The address:** `?round=<n>`, 1 the oldest; the newest has none; a number that is not an older round shows the newest. Pressing a round pushes the address, so Back works. The rounds are worked out with the rest of the history, only when what it reads changes, never on a press or a keystroke.
15. **`whatHappened()` returns the rounds** instead of the passages, with the lead and the files and pages as before. The earlier-run line (`earlierRun`, `Passage.inside`, `.earlier`) is gone; its style is the round's fold (`.round-fold`).
16. **The browser test** pictures the task waiting, running and done (and failed) in both themes at 1280 and 360 px, with the history open on the phone. Its `$0.0123` was stale since money rounds up to the cent; it now says `$0.02`.
17. **No empty Answer region.** The region is drawn only when it has a request, an answer or a note to show.
18. **The map scrolls on its own** from 1100 px: the sticky column is capped at the window's height, so a long history never pushes Links out of reach.
