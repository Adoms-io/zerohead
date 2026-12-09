# 24. One task's page: the answer in the middle, the history as a map

Status: approved by the owner on 2026-12-10 with the recommended choices (§7). It is web only and needs no server change. The terminal UI keeps its task screen for now.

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
