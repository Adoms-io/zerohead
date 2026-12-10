# 27. Live notifications: what the agents are doing, on the phone too

Planned 2026-12-10 at the owner's request, for later. Not built.

## 1. Why

Today a push is sent only when something goes wrong or waits: an approval is requested, a run fails or times out, a budget incident, a usage limit, a spend fault (`crates/server/src/push.rs`, `notice_for`; `plan/05` §7 "Web Push"). Each one is a new notification. Nothing tells the owner, away from the app, that the agents are working and on what. The tab does (`plan/07` §2: the working favicon and Home's sentence in the title, `useAgentsStateTab`), but only while a browser tab is open.

The owner asked for:

- one notification that stays, and is updated in place as the agents work and say what they are doing, the way the favicon and the title follow the state;
- more context on a phone, where the tab is not seen;
- notifications for more than approvals.

## 2. What the platforms allow

Checked against the Web Notifications and Push APIs. Each line needs confirming again on real devices before building.

- **A web app cannot make a truly persistent notification.** Android's "ongoing" notifications, which the user cannot swipe away, are only for native apps. The closest a web app gets is one notification with a fixed `tag`: each new one with the same tag replaces the old one in place. `renotify: false` and `silent: true` make the replacement quiet, so the phone does not buzz on every update. The owner can still swipe it away, and the next update brings it back.
- **`requireInteraction: true`** keeps it on screen on desktop Chrome and Edge until it is closed. Android and iOS ignore it.
- **iOS** shows Web Push only for an app added to the Home Screen (iOS 16.4 or newer). Tags replace in place there too. Every push must show a notification (`userVisibleOnly`), which suits us: each update is visible.
- **Closing it** when the agents go quiet needs the service worker (`registration.getNotifications({tag})`, then `close()`). The Declarative Web Push shape the server sends today is shown by the browser itself, without the service worker, so it cannot close anything. The live notification therefore uses a plain payload that `push-sw.js` handles. Approvals and failures keep the declarative shape.
- **Rate.** Push services throttle senders that push too often, and every push costs the phone's battery. Updates must be coalesced (§4).
- **Buttons** (`actions`) work on Android and desktop, not on iOS. Use them only to open a page, never to approve or decide: a decision is confirmed in the app (`ApproveSheet`, `ConfirmSheet`).

## 3. What it says

One live notification per device per company, tag `live:<company id>`.

- **Title**: Home's sentence, the same words as the tab title (`homeSentence` / `tabTitle` in `web/src/lib/agentsState.ts`), e.g. "3 agents working" or "Ada needs you".
- **Body**, up to about four short lines, the newest change first:
  - each working agent and its live step: "Ada · Editing landing.md", "Bo · Reading memory: pricing". This is the same step the rows on Home show (`latestStep` in `web/src/lib/whatHappened.ts`; the server has it as the run's last event `summary`);
  - what needs the owner, counted: "1 approval, 1 question waiting";
  - "+2 more" when it does not fit.
- **Tap**: Home, or the one task when only one thing is going on.
- **When everything is quiet**: the notification closes. Optionally, setting B in §5, it is replaced once by "All done · 4 tasks finished today" and closed on the next tap or after a while.

Phones cut the body to two to four lines, so the server orders the lines by what matters: needs first, then the agents working. Each line is cut to its width.

## 4. When it updates

The server already publishes every event the app reads. A listener beside `push::listen` keeps the live summary per company and sends an update only when the summary's words change. It sends at most one update per company every 30 seconds, plus one at once when something new needs the owner. A run that changes its step every second therefore costs one push every 30 seconds, not one per step. When a device has nothing to replace, because no live notification is showing and nothing is working, no push is sent.

The live notification never wakes, starts or retries anything (AGENTS.md "Spending safety"). Like every push today, a failed send is logged and changes nothing.

## 5. More kinds of notification

These are separate notifications, as today: each one alerts once, beside the live one. Each is a choice per device (§6):

| Kind | Today | Proposed |
|---|---|---|
| Approval requested (outside call, hire, delete, agent's own) | yes | yes, with the hire's or delete's words |
| Run failed or timed out | yes, at most one per agent per hour | yes |
| Budget incident, usage limit, spend fault | yes | yes |
| An agent blocked a task with a question for you | no | yes ("Ada asks: …"), opens the task |
| A task is done or in review | no | optional, off by default; one per task |
| A team's task waits for you to pick an agent | no | yes |
| A Composio account expired, a trigger held at its cap | no | yes |
| A tool is not connected, or the OpenRouter key is missing, while work waits | no | yes, once per cause |
| A memory proposal waits for review | no | optional |
| An agent hired or deleted without asking (the company settings) | no | optional, so the owner hears about it |
| An update waits for a restart (notify mode) | no | yes |

Most of these are the same "needs you" list Home and the favicon already use (`needs` in `web/src/lib/agentsState.ts`). The server needs that list itself to push it, so the rules move to (or are mirrored in) Rust, with one fixture-based test keeping the words in both in step. This is the same approach as the event fixtures `whatHappened.ts` already uses.

## 6. Settings

Settings → Notifications (`NotificationsCard.tsx`), per device, since a phone and a laptop want different things:

- **Live status**: on or off. Recommended on for a phone and off for a desktop with the app open; the default is on.
- **Alert me about**: the kinds in §5, ticked by default as the "Proposed" column says.
- Stored with the push subscription (`push_subscriptions` gains a `prefs` column). The server filters before it sends, so a muted kind is never sent at all.

A remote device through Connect gets the same choices; its pushes go through `POST /v1/push/send` encrypted as today (`plan/05` §9), so the service still sees no text.

## 7. Privacy

The live notification carries agent names, task titles and the live step, all of which today's pushes carry too. They go straight from the computer to the push service, or encrypted through Connect. Nothing new reaches zerohead's services. The privacy page's sentence on notifications should mention the live notification in the same pull request.

## 8. Milestones

1. **Server summary**: the live summary in Rust (Home's sentence, the needs list and the working steps), its words tested against the app's with fixtures; the coalescing listener; the plain payload with `tag`, `silent` and `renotify: false`; closing when quiet. A fake `PushTransport` test checks that a burst of steps makes one push per 30 seconds, that a quiet company sends nothing, and that nothing is woken.
2. **Service worker**: `push-sw.js` handles the live payload (show, replace, close), keeps the declarative path for everything else, and opens Home or the task on a tap. Test it on Android Chrome, iOS from the Home Screen, and desktop Chrome, Edge and Safari.
3. **More kinds** (§5), each with its own rule for when it fires once and its test.
4. **Settings** (§6): the `prefs` column (migration), the switches, and the server's filter.
5. **Docs**: the site's notifications page and the privacy page.

## 9. Open questions for the owner

1. Should the live notification also show on desktop, where the tab already shows the state? Recommended: on for phones, off by default on desktop.
2. Is "All done" (§3) wanted, or should the notification just disappear when work ends? Recommended: just disappear.
3. Should "task done or in review" be on by default? Recommended: off, since agents finish many tasks.
