# 27. Live notifications: what the agents are doing, on the phone too

Built 2026-12-10 (API level 29, instance migration `0013_live_status.sql`). Milestones 1–5 are in. Not tried on a real phone, or in iOS from the Home Screen, or in desktop Safari. The 30 second window is tested with a clock the test sets; a burst on the real listener is one push and wakes nothing.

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
- **When everything is quiet**: the notification closes. Nothing replaces it.

Phones cut the body to two to four lines, so the server orders the lines by what matters: needs first, then the agents working. Each line is cut to its width.

## 4. When it updates

The server already publishes every event the app reads. A listener beside `push::listen` keeps the live summary per company and sends an update only when the summary's words change. It sends at most one update per company every 30 seconds, plus one at once when something new needs the owner. A run that changes its step every second therefore costs one push every 30 seconds, not one per step. When a device has nothing to replace, because no live notification is showing and nothing is working, no push is sent.

The live notification never wakes, starts or retries anything (AGENTS.md "Spending safety"). Like every push today, a failed send is logged and changes nothing.

## 5. More kinds of notification

Kept small, so the phone does not become noisy. Beside today's pushes, only three new ones, because each is a thing the owner must act on:

- **An agent blocked a task with a question for you** ("Ada asks: …"), which opens the task;
- **A team's task waits for you to pick an agent**;
- **A Composio account expired**, while an agent needs it.

Everything else (tasks done, proposals, hires made without asking, held triggers) stays in the live notification's count and on Home, with no alert of its own. Each new kind fires once per cause, never again for the same task or account.

## 6. Settings

One switch per device in Settings → Notifications (`NotificationsCard.tsx`): **Live status**, on for a phone and off for a desktop, where the tab already shows the state. It is stored with the push subscription (`push_subscriptions` gains a column). There is no list of kinds to tick. The alerts in §5 are few enough to leave on.

## 7. Privacy

The live notification carries agent names, task titles and the live step, all of which today's pushes carry too. They go straight from the computer to the push service, or encrypted through Connect. Nothing new reaches zerohead's services. The privacy page's sentence on notifications should mention the live notification in the same pull request.

## 8. Milestones

1. **Server summary**: the live summary in Rust (Home's sentence, the needs list and the working steps), its words tested against the app's with fixtures; the coalescing listener; the plain payload with `tag`, `silent` and `renotify: false`; closing when quiet. A fake `PushTransport` test checks that a burst of steps makes one push per 30 seconds, that a quiet company sends nothing, and that nothing is woken.
2. **Service worker**: `push-sw.js` handles the live payload (show, replace, close), keeps the declarative path for everything else, and opens Home or the task on a tap. Test it on Android Chrome, iOS from the Home Screen, and desktop Chrome, Edge and Safari.
3. **The three new alerts** (§5), each firing once per cause, with a test.
4. **The switch** (§6): its column (migration) and the server's filter.
5. **Docs**: the site's notifications page and the privacy page.

## 9. Defaults chosen (the owner can change them)

1. The live notification is on for phones and off for desktops.
2. It closes when work ends, with no "All done" message.
3. There are no alerts for finished tasks: the live notification's count covers them.
