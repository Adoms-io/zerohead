# 29. The Inbox, and notifications for routines

Status: a note for a later build, asked for by the owner on 2026-12-11. Nothing is built. It builds on `plan/27` (live notifications) and `plan/20` (routines). The defaults in §8 are recommendations the owner can change.

## 1. Why

Three things are missing today.

- **A routine finishes in silence.** A routine makes a task at its time and the agent does it (`plan/20`), but nothing tells the owner when the result is there. A daily briefing is only useful if the owner hears about it.
- **Nothing says what the owner has and has not looked at.** Only failed runs have a seen mark (`runs.seen_at`, company migration `0008_run_seen.sql`). A finished piece of work the owner should check looks the same whether it was read or not.
- **An agent can only ask through a blocked task.** The one way to get the owner's eyes is to block a task and write a question in its result (`questions_of` in `crates/server/src/live.rs`). There is no way to say "check this before it goes out" or "you should know this" without blocking.

The owner asked for a separate view with read and unread, a tool agents can use to put something in it, not limited to questions, and a balance: not everything should ask for the owner, and nothing important should be missed.

## 2. The Inbox

One new screen, **Inbox**, that holds everything that wants the owner's eyes, in one list, newest first.

Each item has a kind, one line of words, who or what it came from, a link to its task or run, and two marks:

- **Unread / read.** Opening the item, or its task or run page, marks it read. **Mark all read** is at the top.
- **Open / done.** An item that needs an answer or a decision stays open until it is answered, even after it is read. Every other item is done once read.

The list has two parts:

- **Needs you**: open items (questions, decisions, approvals, a team task to pick an agent for). These stay at the top until they are answered.
- **To read**: unread items that need no answer (work to check, a routine's result, a note, a failed run). Read ones fold under **Earlier**, kept for 30 days.

Where it sits: in the sidebar right under Home, with the unread count beside it, and in the phone's bottom bar. Home keeps its one sentence and its lines, and its "needs you" lines link into the Inbox. The Approvals page stays for history; a pending approval is also an Inbox item.

## 3. Where items come from

Most items are made by zerohead itself, so an agent does not need to remember to flag them. Each is made once per cause and closes itself when the cause goes away.

| Cause | Kind | Closes when |
|---|---|---|
| An approval is requested | needs you | It is decided |
| A task is blocked with a question for the owner (today's detection) | needs you | The task is unblocked, done or cancelled |
| A team's task waits for the owner to pick an agent (`plan/22`) | needs you | Someone is assigned |
| An agent moves its task to **In review** | to read | Read, or the task leaves In review |
| A run fails or times out (today's failure throttle stays) | to read | Read (the same mark as `seen_at`) |
| A routine's task is done (§5) | to read | Read |
| A routine pauses itself ("Paused: Ada was archived.") | to read | Read |
| A Composio account an agent needs expired (`plan/27` §5) | to read | Read, or the account is connected again |
| An agent uses `flag_for_owner` (§4) | its kind | As in §4 |

Not items: a task done the normal way, a run that succeeded, memory proposals, a routine skipping a time because the last task is still open. These stay where they are today. Making them items would bury the ones that matter.

## 4. The agents' tool: `flag_for_owner`

For what zerohead cannot tell by itself. One MCP tool:

- `kind`: `question` (only the owner can answer), `decision` (a choice with 2 to 4 options), `review` (check this work before it goes on), or `note` (something the owner should know, such as a risk or a surprise).
- `title`: one line, up to 120 characters. `body`: up to 4,000 characters of Markdown.
- `task_id`: the run's task by default. `options`: for a decision only.
- `wait`: for a question or decision, whether the task waits for the answer. It sets the task blocked, as blocking does today.

The owner's answer is a comment on the task, by the same path as the owner's comment today, so it wakes the agent once. A decision shows its options as buttons; pressing one writes "You chose: …" as that comment.

### Not too much, not too little

The tool's description and the prompt say when to use it, in plain words:

- **Use it** when the owner's eyes change what happens next: a question only the owner can answer, a choice that costs money or can't be undone, work about to leave the company (sent, published, merged, paid), or something the owner would be upset to learn late.
- **Do not use it** for progress, for work done as asked, or for what the run's result already says.

And the server keeps limits, so a chatty agent can't flood the Inbox:

- **One open item per task per agent.** A new flag on the same task replaces the agent's older unread one instead of adding a second.
- **At most 5 unread items per agent at a time.** A sixth is refused with words the agent can act on: "The owner has 5 unread items from you. Put this in your result, or wait until they are read."
- **A `note` never sends a push.** It is only counted (§6).

The other side, so nothing is missed: everything in §3 is made without the agent, and open items stay at the top until they are answered.

## 5. Notifications for routines

A routine gets one new line, **Tell me**, with three choices:

- **Each time** (the default) — when its task is done, a push with the routine's title and the first line of the result ("Daily briefing · 3 new signups, 1 refund"), opening the task. The result is also an Inbox item.
- **Only when it needs me** — no push when it's done; a push only when its task is blocked with a question, fails, or the routine pauses itself.
- **Never** — the Inbox item only.

A routine that pauses itself always makes an Inbox item, whatever the choice, because nothing else would say that it stopped.

The push is one per task, never repeated, and sending it never starts, wakes or retries anything (AGENTS.md "Spending safety").

## 6. How it fits the notifications of `plan/27`

- **Pushes:** needs-you items push once each, as the three alerts of `plan/27` do today. `review` flags and routine results set to **Each time** push once each. Everything else (notes, In review, failed runs beyond today's alert) pushes nothing new.
- **The live notification** adds the unread count to its "waiting" line: "1 question, 3 to read".
- **The tab and the favicon** stay as they are.
- **The badge**: the Inbox's unread count is the app badge (`navigator.setAppBadge`) where the platform has it.

## 7. Safety and privacy

- Reading, marking read or done, and opening the Inbox never start, wake or retry anything. Answering uses the existing comment path, which wakes the agent once, as today.
- `flag_for_owner` makes a record only. It wakes nobody, and a refused call changes nothing.
- Items carry agent names, task titles and lines of results, as pushes already do. Nothing new reaches zerohead's services.

## 8. Defaults chosen (the owner can change them)

1. **Tell me** defaults to **Each time** for every routine, whatever its schedule (the owner's choice, 2026-12-11). An hourly routine can be switched to **Only when it needs me** on its page.
2. **At most 5 unread flags per agent**, and one open flag per task.
3. **Notes never push.**
4. **On the phone**, the bottom bar becomes Home, Inbox, Tasks, Team, More, with Memory moving under More. The other choice is to keep the bar as it is and put Inbox under More, which hides it.
5. **Read items stay 30 days** under Earlier.

## 9. Milestones

1. **Store and server**: an `inbox_items` table (company migration; kind, source, agent, task, run, routine, title, body, options, a cause key so each cause makes one item, `read_at`, `done_at`), made and closed from the causes of §3 in the same transaction as the cause. `inbox.list`, `inbox.mark_read`, `inbox.mark_all_read`, `inbox.answer`, and `inbox.updated` events. The failed-run seen mark becomes this item's read mark. A new API level.
2. **The tool**: `flag_for_owner` with its limits, its words in the prompt, and tests for replacing, the cap and the refusal.
3. **Routines**: the **Tell me** line, its push, and the item when a routine pauses itself. A test with the fixed clock that one task done makes one push.
4. **The web app**: the Inbox screen, the sidebar and bottom-bar entries with the count, the decision buttons, Mark all read, and the badge. Gated at the new API level.
5. **Notifications**: the pushes of §6 and the live notification's count, through `crates/server/src/live.rs`.
6. **The terminal UI**: an Inbox screen with the same two parts, `r` mark read and `a` answer.
7. **Docs**: a site page for the Inbox, the routines page's **Tell me**, and the notifications page.
