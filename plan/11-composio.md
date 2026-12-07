# 11: Composio: tools, sign-in and triggers

How zerohead uses Composio to reach many outside apps: the owner signs in to an app once, agents get that app's tools under the same grants and approvals as today's connectors, and events from those apps (a new email, a new issue) reach zerohead as triggers that can start work under limits the owner sets.

> **Status (2026-12-08): milestones 1–7 built.** Milestone 7, the terminal UI's screens, was built on 2026-12-08 in `crates/tui` only (no protocol, `API_LEVEL` or migration change); its decisions are in "Implementation decisions (milestone 7)" below. The owner asked for it on 2026-12-04 ("use Composio for extensive access… and Composio triggers for events"), asked for this plan on 2026-12-07, triggers included, and the same day said to implement it and release without further approval; every recommendation of §9 is taken. Milestones 1–4 (owner's Composio project key in Settings, Connect Link and API-key sign-in with background polling, direct Composio tool execution in the gateway with pinned versions and monthly call counts, web screens, retired Slack/Google MCP presets, and site docs page) are built at `API_LEVEL` 11 and verified against a loopback stand-in Composio server (nothing has been run against real Composio yet). Milestones 5–6 (triggers) are built at `API_LEVEL` 12: the hook address and encrypted queue on Connect (migration 0005, `connect/PROTOCOL.md` §12), delivery to the computer through the relay, the signature check, triggers that record or create a task with every limit of §6 in the engine (company migration 0013, instance migration 0011), and the app's screens; their decisions are in "Implementation decisions (milestones 5–6)" below, and they too are verified only against stand-ins. What Composio offers was read from its documentation on 2026-12-07 (§2). Merged with the archive (`plan/12`, API level 9, company migration 0010) and agents on their own (`plan/14`, API level 10, company migration 0011), so Composio's migrations are company 0012 and instance 0010: a Composio connector is a connector, so an archived or deleted agent gets no Composio grant (`get_working_agent`) and no run to see or call its tools, its pending Composio approvals are retired with its others on archive (and `approval_run` refuses them), deleting it removes its Composio grants with its other grants, and an agent on its own is granted Composio tools like any other (`crates/server/tests/composio.rs`).

## 1. What exists today

- **Connectors** (`crates/connectors`, `crates/connectors/DESIGN.md`): a generic MCP gateway. The owner registers an outside MCP server (Streamable HTTP) with a static credential, sealed in `company.sqlite` under `<data dir>/connector.key`. Agents see its tools as `x_<slug>_<tool>`, only where the owner granted them. A tool can need the owner's approval for each call (`external_action` approvals, run once with `approval_run`). Every call leaves a record. Presets: GitHub works; Slack and Google Workspace wait on an OAuth sign-in zerohead does not have.
- **Left out on purpose** (DESIGN.md §11): OAuth sign-in, and "webhooks and events from services", because they would start runs.
- **Spending safety** (AGENTS.md): nothing that only reports may wake an agent; only an approval decision does, once. Wakeups come from an assignment, a comment by someone else, a heartbeat, a manual run, an approval decision or a reopened task (`plan/05`, "Wakeups"). Every wakeup goes through the scheduler, which checks budgets, usage windows, spend faults, the hourly limit and the connected harness.
- **Connect** (`connect/`, `crates/link`): each linked computer keeps one outbound WebSocket to the relay on Cloudflare (a Durable Object per computer). It is the only public address a computer at home has.

## 2. What Composio offers (from its documentation, 2026-12-07)

| Piece | What it is |
|---|---|
| Project and API key | An isolated project scopes API keys, connected accounts, auth configs and webhook settings. Calls carry the project key in `x-api-key`. Keys can be limited by permission area. |
| Auth config | How one toolkit (app) signs in: `OAUTH2`, `API_KEY`, `BEARER_TOKEN` or `BASIC`. "Composio managed auth" uses Composio's own OAuth apps, so nobody registers a Slack or Google app. |
| Connected account | One user's stored tokens for one toolkit, linked to a `user_id` we choose. Composio refreshes OAuth tokens. A **Connect Link** (`redirect_url`) is a page where the person signs in to the app. |
| Tools | Tools for "2,000+ apps" (its home page), each with a slug (`GITHUB_LIST_STARGAZERS`) and a JSON schema. `POST /api/v3.1/tools/execute/{slug}` runs one for a `user_id`. Toolkit versions can be pinned; `latest` needs an explicit opt-in. Direct execution has **no** Composio-side policy: the caller decides what may run. |
| Tool Router (sessions) | A session for one user gives an MCP address (`https://…/tool_router/v3/<session>/mcp`) with meta-tools: search tools, manage connections, execute several tools. Sessions can enable or restrict tools. |
| Triggers | A trigger instance watches one event type (`GITHUB_COMMIT_EVENT`, `GMAIL_NEW_GMAIL_MESSAGE`) on one connected account, with a config the type declares. Some poll (default every 2 minutes), some use the app's webhook. |
| Event delivery | One webhook address per project; Composio POSTs every event there, signed (`webhook-id`, `webhook-timestamp`, `webhook-signature`: HMAC-SHA256 over `id.timestamp.body`, 300 s tolerance in its SDKs), with retries. The address must be public. `subscribe()` streams over a WebSocket (Pusher) with no public address, but Composio calls it "only for basic prototyping". Its CLI can forward events to a local address. |
| Lifecycle events | `composio.connected_account.expired` arrives at the same webhook, so zerohead can ask the owner to sign in again. |
| Price | Free "Hobby" plan: 100,000 tool calls a month (up to 20,000 through Composio-managed apps), 3 members; a third-party comparison adds 50,000 trigger events a month. Pro is $29 a month, then $0.0003 a call. Meta-tools such as tool search are free. To check again before building. |

## 3. Shape of the work

Three parts, built in this order: **sign-in and tools** (useful by themselves, no rule changes), then **triggers that only record**, then **triggers that start work** (the one rule change, §6).

## 4. Composio account and sign-in

- **Whose Composio account.** The owner's own (recommended, §9 Q1). The owner makes a free Composio project and pastes its API key into Settings → Composio. The key is sealed like a connector credential (`connector.key`), read apart from other fields, never sent to a client, log, event or error; the app sees `{"set": true}`. Composio then holds the owner's app tokens in the owner's own Composio account, not in zerohead's.
- **One Composio user per company.** `user_id` is `zh-<company id>`: no name, no email. Each company's connected accounts are its own.
- **Signing in to an app.** The owner picks a toolkit (Gmail, Slack, GitHub, Linear, Notion…). The server asks Composio for a Connect Link with the managed auth config and answers the link to the app, which opens it in a new tab. The owner signs in at the app's own page. The server polls the connected account (every 2 seconds, for at most 10 minutes, with one last check at the end) and says "Gmail is connected". A sign-in still not finished then ends `failed`, shown as "Sign-in not finished" with Start sign-in again, never `expired`, and never on Home. Apps that take an API key instead get a masked field, sent once.
- **Expiry.** `connected_account.expired` (by webhook, §6) or a failed call that Composio confirms marks the account expired. Home shows it as needing the owner ("Gmail needs you to sign in again"), with Reconnect.
- **What replaces what.** Slack and Google Workspace become Composio toolkits, and their two waiting presets go (recommended, §9 Q3). GitHub keeps its preset (GitHub's own MCP server with a token) and is also offered through Composio. The generic MCP gateway stays for any MCP server.

## 5. Tools through Composio

**Recommended: direct execution behind zerohead's own rules** (§9 Q2). The gateway gets a second kind of connector, `composio`, beside `mcp`:

- A Composio connector is one toolkit of one company (slug from the toolkit, `x_gmail_send_email`), with its pinned toolkit version and the tools the owner enabled.
- **Listing** asks Composio for the toolkit's tools at the pinned version, through the same cleaning, prefix and size caps as MCP tools (DESIGN.md §5–6). A toolkit can have hundreds of tools, so the owner picks tools when granting (the grant already names tools); nothing is offered until picked. Read-only tools could be suggested first (to check: whether Composio marks them).
- **Calling** is `POST /api/v3.1/tools/execute/{slug}` with `user_id` and the agent's arguments, through the same order as today: grant, approval rule, `external_action` approval, `approval_run`, call record, redaction, time limit, no retry. The key goes only on that request.
- **Why not the Tool Router's MCP address**, though it is less code (the gateway already speaks MCP): its meta-tools run other tools by name inside one call, so a grant and a per-tool approval would see "execute" and not "send an email", and its manage-connections tool lets an agent start a sign-in. zerohead's grants and approvals would stop meaning what they say.
- **Versions.** A toolkit's version is pinned when it is added. A newer version is shown on its page and taken only when the owner presses Update, so a tool's schema never changes under a grant.
- **Cost.** Composio calls are counted per company and month and shown beside connectors. They are not dollars on a budget (the free plan covers them); a spend in Composio's paid plan is the owner's to watch at Composio.

## 6. Triggers

### What a trigger is in zerohead

A **trigger** is a Composio trigger instance (type, config, connected account) plus the owner's rule for what an event does:

| Rule | What an event does |
|---|---|
| **Record** (the default) | It appears in the trigger's event list and in Activity. Nothing wakes. |
| **Create a task** | It creates one task, assigned to the agent the owner chose, from a template the owner wrote ("New email from {from}: {subject}"). The event's data goes into the task's description quoted as data from outside, capped in size, never as instructions. The task wakes its agent the usual way (an `assignment` wakeup), so every budget, usage window, spend fault, hourly limit and connected-harness check applies unchanged. |

The trigger's config form is drawn from the JSON schema Composio declares for its type.

### The rule change, and its limits

Today nothing that only reports may wake an agent. A trigger set to **Create a task** is an outside event that starts a run; it needs the owner's yes (§9 Q4) and these limits, all in the engine, not the app:

- **One open task per trigger.** While a task the trigger created is open, new events are added to it as notes that wake nobody, and the agent sees them on its next run. A burst of 200 emails is one task, not 200 runs.
- **A cap per trigger:** at most 6 tasks an hour and 30 a day (owner can lower or raise, never past 60 a day). At the cap, the trigger stops creating tasks, keeps recording, and Home shows it as needing the owner ("Gmail: new email reached its limit of 30 tasks today"). It resumes only when the owner says so or the next day starts, as the owner chose.
- **No loops from an agent's own actions.** An agent that posts to Slack can fire a "new Slack message" trigger. The open-task rule and the cap bound this whatever happens; on top, an event whose Composio log points to a call zerohead made in the last minutes is recorded and not turned into a task (to check: whether the payload or log ID makes this possible).
- **Duplicates.** Each event is handled once, by its `webhook-id` (kept 7 days).
- **Paused agent, paused trigger.** A paused agent keeps its pending wakeup as today; a trigger the owner pauses records nothing.
- **When a check cannot be made, nothing starts.** A database error, an unknown company or agent, or a cap that cannot be read: the event is recorded as not handled.

### How events reach a computer at home

Composio POSTs to one public address per project; a computer at home has none. **Recommended: through Connect** (§9 Q5):

1. When the owner turns triggers on, the server (which must be linked to Connect) asks the service for a hook address, `https://connect.zerohead.app/hooks/<computer id>/<random 32-byte token>`, and sets it as the project's webhook subscription at Composio. The signing secret Composio returns stays on the computer.
2. The Worker accepts a POST only on a live token, caps the body (1 MiB), and does not read it: it **encrypts the raw body and the three signature headers to the computer's public key at once** (the HPKE keys Connect already uses), records when it arrived, and stores only the ciphertext in the computer's Durable Object (at most 1,000 events, 72 hours). It answers Composio 200.
3. When the computer is online (now or later), the relay hands the events over the existing socket. The computer decrypts, checks the signature with its secret, and checks the timestamp against the arrival time the Worker recorded (so an event queued while the computer was asleep is not refused as old), then removes it from the queue.

The service never keeps an event in the clear and cannot forge one (it has no signing secret). It does see that events arrive, how big they are and when. A computer not linked to Connect cannot use triggers; it says so.

**The other way:** the server opens Composio's WebSocket (`subscribe()`, Pusher) itself, with no Connect. Nothing passes through zerohead's service, but Composio calls it prototyping only, its protocol is not documented for clients outside its SDKs, and events while the computer is off are lost.

### Trigger events in the app

Settings → Connectors → a Composio toolkit → **Triggers**: list (type, account, rule, today's count against the cap, last event), Add (type, config form, rule, agent, template, caps), Pause, Remove, and each trigger's event list (time, a one-line summary, the raw event one click away, what it did: recorded, added to task #12, created task #13, held by its cap, not handled and why).

## 7. Protocol and screens

- New methods (`API_LEVEL` 11 for milestones 1–4, 12 for triggers): `composio.status`, `composio.set_key`, `composio.remove_key`, `composio.toolkits`, `composio.connect {toolkit}` (answers the link), `composio.accounts`, `composio.disconnect`, `triggers.list`, `triggers.types {toolkit}`, `triggers.create`, `triggers.update`, `triggers.delete`, `triggers.events`; events `composio.changed`, `trigger.event`. Composio connectors reuse `connectors.*` for grants, approvals and the call log. A remote session sees them and cannot set the key (as with updates).
- Migrations: company `0012_composio.sql` and `0013_triggers.sql`, instance `0010_composio.sql` (and `0011` for triggers if needed), Connect `0005_hooks.sql`. Tables in `company.sqlite`: Composio connectors and their enabled tools beside `connectors`; `triggers`; `trigger_events` (status, the task it touched, the webhook ID); `instance.sqlite`: the sealed key, the webhook secret, the hook token.
- Connect: the hook route and the encrypted queue in the computer's Durable Object, one migration, `connect/PROTOCOL.md` section for hook delivery.
- Screens: web app first (Settings → Composio, the toolkit page with Connect and tool picker, Triggers); the terminal UI after, with the same words; site docs page "Composio".

## 8. Milestones

| # | What | Proves | Status |
|---|---|---|---|
| 1 | Composio key in Settings, sealed; test it; list toolkits | The key never reaches a client | Built (2026-12-07) |
| 2 | Sign in to a toolkit by Connect Link; accounts, expiry, Reconnect | Gmail or Slack signs in with no app of our own | Built (2026-12-07) |
| 3 | Composio tools in the gateway: listing, grants with a tool picker, approvals, call records, pinned versions | An agent sends an email only after the owner approves it | Built (2026-12-07) |
| 4 | Web screens for 1–3, site docs, Slack and Google presets retired | — | Built (2026-12-07) |
| 5 | Hook address on Connect, encrypted queue, delivery to the computer, signature check, triggers that **record** | Events arrive while the computer sleeps and nothing wakes | Built (2026-12-07) |
| 6 | Triggers that **create a task**: open-task rule, caps, Home's line at the cap, loop check | A burst of events makes one task and one run | Built (2026-12-07) |
| 7 | Terminal UI screens | — | Built (2026-12-08) |

### Implementation decisions (milestones 1–4, 2026-12-07)

- **Composio v3/v3.1 endpoints relied on** (checked against `docs.composio.dev` on 2026-12-07): `GET /api/v3/toolkits` (`sort_by=usage`, `include_deprecated=false`, `limit`, `search`), `GET /api/v3/toolkits/{slug}`, `GET/POST /api/v3/auth_configs` (`use_composio_managed_auth` for OAuth toolkits, `use_custom_auth` with `API_KEY` for API-key toolkits), `POST /api/v3/connected_accounts/link` (`{auth_config_id, user_id}`), `POST /api/v3/connected_accounts` (API-key connection), `GET/DELETE /api/v3/connected_accounts/{id}`, `GET /api/v3/connected_accounts?user_ids=...`, `GET /api/v3/tools` (`toolkit_slug`, `toolkit_versions`, `tool_slugs`, `search`, `limit`, `cursor`), and `POST /api/v3.1/tools/execute/{tool_slug}` (`{user_id, connected_account_id, version, arguments}`).
- **Fixed base URL in release builds:** `https://backend.composio.dev` is hardcoded in `crates/connectors/src/composio.rs`; overriding it is compiled only behind `zerohead-connectors/test-support` (for Rust tests) and `zerohead-server/test-composio` + `zerohead/test-composio` (loopback-only `ZEROHEAD_TEST_COMPOSIO_URL` for Playwright E2E), all guarded by `scripts/check-release-features.sh`.
- **Single `connectors` table:** `company/0012_composio.sql` extends `connectors` with `kind` (`mcp` | `composio`) and `composio_*` columns (unique index on `(composio_toolkit)` for Composio rows) plus `composio_usage (month, call_count)`, so grants, approvals, call records and unique slugs work uniformly across both kinds. `instance/0010_composio.sql` stores the sealed Composio project key in `composio_config`.
- **Tool names and large toolkits:** Composio tool slugs are preserved unchanged (`x_<slug>_<tool_slug>`, obeying `DESIGN.md` §5); `googlecalendar` (14 chars > `MAX_SLUG = 12`) maps to `gcalendar`. To support toolkits with more than 128 tools without raising `Limits::max_tools`, `Gateway::tools_for` passes `tool_slugs` for `GrantScope::Tools` grants and `Gateway::call` verifies the single tool via `tool_slugs={tool}`.
- **Key verification and remote sessions:** `composio.set_key` verifies the key against Composio before sealing; `composio.test_key` re-verifies the stored key. `composio.set_key`, `composio.remove_key`, and `composio.test_key` refuse remote sessions (`Conflict`, `"Do this on the computer itself."`), matching `update.*`.
- **Expiry detection and approval retirement:** On an HTTP 401/403 during tool execution, the server checks `GET /api/v3/connected_accounts/{id}` to confirm the account itself expired before marking it `expired` (decided in the fix round: confirmation is a readable status `EXPIRED`, `INACTIVE` or `REVOKED`, or a 404/410 with Composio's own JSON error; a 401 there, a 429, a 5xx, a timeout or an unreadable answer leaves the account as it was, and the call is a tool error, "Composio could not be reached. Try again later."; only calls that reached Composio's execute are counted; a toolkit for which Composio reports no version is refused rather than pinned to a made-up one) and emitting `connector.updated` (which surfaces `"<Name> needs you to sign in again."` on Home). Reconnecting, disconnecting, or updating the pinned version retires unused approvals for that connector.

Tests use a stand-in Composio server on loopback (tools, execute, connect links, accounts, trigger types, signed webhook posts), like the stand-in MCP server, and keys made at run time. No test contacts Composio. A real smoke test (one toolkit, one call, one trigger) runs only when the owner asks, with the owner's own key.

### Implementation decisions (milestones 5–6, 2026-12-07)

Where §6 left a detail open, it was decided as follows.

- **Composio's trigger API is assumed, in one place.** Every endpoint and shape the triggers rely on (`GET /api/v3/triggers_types`, `POST /api/v3/trigger_instances/{slug}/upsert`, `PATCH` and `DELETE /api/v3/trigger_instances/manage/{id}`, `POST` and `DELETE /api/v3/webhook_subscriptions`, the Standard Webhooks headers `webhook-id`, `webhook-timestamp`, `webhook-signature`, the event types `composio.trigger.message` and `composio.connected_account.expired`, and the event's `metadata.trigger_id`) is written down at the top of `crates/connectors/src/composio/triggers.rs`, the only module that reads them. The stand-in follows the same shapes; the real smoke test (§8) is where they are checked against Composio.
- **Turning triggers on** (`composio.set_triggers {on}`, only on the computer itself) needs the key and a computer linked to Connect. It asks Connect for a hook address, creates one webhook subscription at Composio for the two event types, and seals the secret Composio answers with (`instance/0011_triggers.sql`, context `composio_webhook_secret`); if Composio refuses, the hook is deleted again, and if the secret cannot be sealed or written, both the subscription and the hook are undone. Turning off (after a confirmation in the app) deletes the subscription at Composio (best effort) and the hook at Connect, which drops events waiting there. Removing the key turns triggers off first. Triggers stay in the company and work again when triggers are turned back on.
- **The hook on Connect:** a body up to 1,000,000 bytes and each signature header up to 1,024 bytes; at most 1,000 deliveries and 72 hours per computer, a full queue answers 429 (Composio tries again); the arrival time is sealed with the body, so the service cannot change it; a new hook replaces the old one, and deleting the hook or unlinking the computer empties the queue. A computer asks for deliveries by opening its relay socket with `X-Zerohead-Hooks: 1` and gets at most 16 at a time.
- **Taking an event:** the signature is checked in constant time against the sealed secret (several signatures in one header are allowed); the timestamp must be within 5 minutes of the sealed arrival time, and an event that arrived more than 7 days ago is refused. Dedupe is by `webhook-id` in `trigger_events`, kept 30 days, a change from the 7 days §6 said: the same rows are the trigger's event history the owner reads, and a longer window drops nothing a shorter one would keep. The computer acknowledges a delivery after it is recorded, or when no retry could change the answer (a bad signature, an unknown company or trigger, an unreadable body: dropped, and logged); it does not acknowledge on a database error or a secret it cannot open, so the event comes again on the next connection.
- **Caps:** the hour is a rolling 60 minutes, the day is the UTC day. Both caps are 0 to 60 (the hourly cap is also never over 60). At a cap the trigger is held, keeps recording (outcome `held_by_cap`) and Home shows it. **Wait for me** (the default) holds until the owner presses "Let it create tasks again" (`triggers.update {release: true}`), which also stops the earlier tasks counting; **Start again** holds while the window is still full, so an hourly hold ends within the hour and a daily one when the UTC day starts. Home shows every held trigger, either way; release works for both. Letting a trigger go never lifts the ceiling: whatever the owner releases, a trigger makes at most 60 tasks in one UTC day, and the count shown for today is every task it made since the day began.
- **The open task:** while the task a trigger made is open (not done or cancelled), each new event is a note on it, written by `system`, which wakes nobody (`plan/05` §7). At most 50 notes per task; after that events are only recorded, with a detail that says so.
- **The task:** created by `system`, assigned to the trigger's agent, priority medium, kind work. Its title is the owner's template with `{field}` filled from the event's top-level data (text, numbers, yes/no; an unknown field stays as written), on one line and at most 200 characters; without a template it is "<trigger>: new event". The description says the data is from outside zerohead and is to be read as data, not as instructions, then quotes it in a fenced JSON block longer than any run of backticks in it, cut at 8,000 bytes (a note at 4,000). The whole event is kept in `trigger_events`, cut at 64 KiB. A **Create a task** trigger needs an agent, and an agent that is archived or deleted when an event comes makes the event `not_handled`.
- **What an event may do, in order** (one transaction): a **Record** trigger records it; a trigger whose connector is missing or switched off, or whose account is not `active`, records it as `not_handled` ("The connector is off." / "The app's sign-in has expired." / "The app's sign-in is not finished.") and makes no task; the loop check comes next, then the note on the open task, then the agent, the hold and the caps. So an agent's own action is never added to its open task as a note.
- **Activity:** each event of a **Record** trigger writes one Activity row (`trigger.event`, by `system`, with the trigger, the outcome and the summary). An event of a **Create a task** trigger is in Activity through what it did (the task created, the note added), and otherwise only in the trigger's event list, so a burst of held events does not fill Activity.
- **Holds:** only a **Create a task** trigger that is not paused shows a hold, on Home and on its app's page; switching a trigger to **Record** clears its hold, and a hold at another cap starts its own time.
- **The loop check** is a heuristic (Composio's event has no link to the call that caused it): after each Composio call an agent makes, the ids in its answer (keys `id`, `ts`, `*_id`, `*Id`, `*ID`, text of 6 characters or more, two levels deep) are kept for 10 minutes (500 per company, in memory); an event whose data carries one of them is recorded as `own_action` and makes no task. The open-task rule and the caps bound loops whatever this misses.
- **When a check cannot be made**, nothing is created: the event is recorded as `not_handled` ("zerohead could not check this event, so it started nothing.") if the database allows it, and otherwise left unacknowledged.
- **A paused trigger** is paused at Composio too, and an event that still comes is not recorded.
- **Account expiry:** a `composio.connected_account.expired` event marks the matching Composio connector expired only when it is active, as the expiry check of milestone 2 does, and only when its `webhook-id` is new (it is recorded first, so a repeat changes nothing), and Home asks the owner to reconnect.
- **Changing a trigger** (`triggers.update`) checks the whole change before it pauses or resumes the trigger at Composio, so a change refused in part changes nothing anywhere.
- **During an update hold** an event still makes its task (the event is recorded and acknowledged); the task's `assignment` wakeup waits, like every other, and runs once when the hold ends.
- **The browser test's stand-in for Connect:** a build with `test-composio` and `ZEROHEAD_TEST_COMPOSIO_HOOKS=1` gives Composio the server's own `/api/test/composio_hook`; `scripts/check-release-features.sh` already refuses `test-composio` in a release.

### Implementation decisions (milestone 7, 2026-12-08)

The terminal UI (`crates/tui`: `composio.rs`, `composio_app.rs`, `composio_ui.rs`, `triggers.rs`) uses the web app's words. Where the web app's way did not fit a terminal, it was decided as follows.

- **Keys.** Settings → Composio is `i` (`c` is already the company picker); there `s` sets the key, `t` tests it, `x` removes it and `g` turns triggers on or off (off, and removing the key, ask first; a question starts on **Go back**). On an app's page: `i` connect again, `d` disconnect (asks), `u` update (only when Composio has a newer version; otherwise a notice), `t` the tools again, `n` add a trigger, and on a trigger's row `e` change, `p` pause or turn on, `y` let it create tasks again (once per hold), `x` remove (asks), Enter or Space its events (20 at a time). `C` on an app says it has no credential to replace, so the computer switcher does not take it there. No movement letter is a shortcut.
- **Connecting.** New connector lists Composio apps first, then MCP servers; with no key set it offers "Open Settings → Composio" instead and asks Composio nothing. `/` opens a search line, sent with Enter (a read, so not held). Choosing an app opens its own step, where focus starts on **Back** and Tab reaches **Connect**, so the Enter that chose the app cannot connect it. An API-key app's key is typed masked and gone once sent; after a refusal it must be typed again.
- **The sign-in link** is drawn whole (wrapped, never cut) for the owner to open in a browser; the terminal opens nothing. It is never in a log, Debug output or saved state, and it goes when the sign-in ends. The sign-in is followed by `connector.updated`, as the app does. With a pending account and no link: "Waiting for sign-in. Press i for a new sign-in link."
- **The grant picker.** A Composio grant starts on "Only the tools I pick". Up and Down move, Space picks, typing filters, Ctrl-A picks the read-only tools, Ctrl-X clears; nothing picked says "Pick at least one tool, or grant the whole connector." The page itself has no tools filter.
- **Triggers.** Changing a trigger uses the add form's labels, sends only what changed ("Nothing has changed." otherwise) and cannot change its config, as in the app. The Enter that chose a trigger type is held. The notices after a write are the terminal's own: "Added <name>.", "<name> is saved.", "<name> is paused.", "<name> is on again.", "<name> can create tasks again.", "Trigger removed. The tasks it made stay."
- **Home.** The company snapshot keeps the whole `connectors.list` answer (it holds no credential) and, at level 12, asks one `triggers.list`; a failure of either leaves Home quiet and the company complete. Expired accounts (enabled, sorted by name) and held triggers come after approvals and before held agents, as in the app, and Enter opens that app's page with reads only. `connector.*` and `trigger.*` events keep them current; the `trigger.*` events now also reach an open app's page.
- **Gates.** Nothing Composio below level 11 and nothing about triggers below level 12; a remote session sees the state and gets "Do this on the computer itself." for the key and the triggers switch.

## 9. Questions for the owner

Each has a recommendation. **Answered 2026-12-07: all recommendations taken** ("Implement the composio things as well", with "build and release on your own, without my approval").

1. **Whose Composio account?** Recommended: the owner's own free project and key, pasted into Settings. Other: zerohead runs one Composio project for everyone (no key to paste, but zerohead would hold every user's app tokens and pay for their calls).
2. **How agents call Composio tools?** Recommended: direct execution behind zerohead's grants and approvals (§5). Other: the Tool Router's MCP address through today's gateway (less code, but per-tool grants and approvals stop working).
3. **Slack and Google presets?** Recommended: replace both with Composio toolkits; keep the GitHub preset.
4. **May a trigger start work?** Recommended: yes, only when the owner sets a trigger to "Create a task", with the limits of §6 (one open task per trigger, 6 an hour and 30 a day by default, held at the cap until the owner says so). This changes the rule "nothing that only reports may wake an agent", which AGENTS.md and `plan/05` would then say.
5. **How events reach the computer?** Recommended: through Connect, encrypted to the computer on arrival (§6), so triggers need a linked computer. Other: Composio's WebSocket from the computer itself.
6. **First toolkits to show by name?** Recommended: Gmail, Google Calendar, Slack, GitHub, Linear, Notion; every other toolkit by search.
7. **Pricing words.** Recommended: the docs say the free Composio plan is the owner's own and what it covers, and link to Composio's pricing; zerohead shows the month's call count, not a price.
