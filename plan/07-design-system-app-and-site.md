# 07: Design system, app redesign and website

This is the design for zerohead's new look, the app screens built on it, and the website with its docs. The owner chose the direction on 2026-11-30 after five rounds of mockups. Built so far: step 1 (the `design/` package), step 2 (the app shell, the agents' state and Home) and step 6 (`site/`, deployed at `https://zerohead.app`) of §7; the rest is not built yet. Since 2026-11-30 the site's words say "install", never "build" (the owner: users "just have to install"): see §5.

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
- **Tasks:** filter words (Open, Waiting on you, Finished, All), then rows: agent face, title, task number with agent and project, state in words with a dot, cost.
- **One task:** a crumb (Tasks / 14), the title, one meta row (agent, state, project, cost so far; the mockup's "of $2.00" is dropped, because a task has no budget of its own), an approval card when one is pending (the reason in a sentence and the exact command or arguments), then "What happened" as plain sentences with times, links to the raw log, the changed files and the memory pages read, and a docked box to write to the agent.
- **Team:** the org tree as an outline (each agent: face, name, role, what it does now, its manager), then one agent's page (instructions, adapter and settings, budget, recent runs).
- **Memory:** pages as a list with search, then one page (rendered Markdown, its history of commits, who changed what, Undo; proposals waiting for review).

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

- "What happened" and the latest step on Home are built from the run's structured events, never from raw output: the owner's request, each tool call said in words ("Read the memory page Login flow", "Changed 2 files", "Ran the tests"), the agent's own message lines, and the live step last. Phase 3 writes the mapping for each adapter's events; anything it cannot say in words shows as "Working". The raw log stays behind "Show the raw log".
- No event codes, JSON or diff headers on a main screen.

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
- Two sentences of the approved mockup changed when the site was built, because the code does not back them yet: the agents line first dropped Cursor (there was no Cursor adapter in that branch); it is back since the adapter landed ("Claude Code, Codex, OpenCode, Cursor, Pi, or any script or HTTP service. So far only Claude Code has been run for real."), and "Hand them tasks" says "You can watch each run live in its log, and cancel it." instead of "in plain sentences, with the raw log one click away" (the plain-sentence history is §3's "What happened", not built yet). Put the second one back when it becomes true. The words live in `site/content/home.yml`.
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
3. **Tasks and one task.**
4. **Team and Memory**, drawn first and shown to the owner, then built. The drawings were approved on 2026-12-01; not built yet.
5. **The other screens** (Runs, Projects, Spending, Connectors, Activity, Settings) and the phone layout, checked at 360 px.
6. **`site/`.** Home page, docs with the first pages, then a trial of Nuxt Studio on its own deployment.

The owner said to build on 2026-11-30. The server's seen mark for failed runs (§2) is built beside step 1 and used by step 2, which also added `runs.list {unseen_failed: true}` so the app can ask for the failed runs not yet seen.

Step 2, as built: the state is computed in the app (`web/src/lib/agentsState.ts`, fed by `useAgentsState`) from `agents.list`, `approvals.list` (pending), `memory.proposals`, `budgets.list`, `runs.list` (the newest 100) and `runs.list {unseen_failed: true}`, all kept current by events. An approval card says "<Agent> asks: <its title>.", because an approval's title is the agent's own words and cannot be turned into a verb phrase safely. "Approve" on Home opens the approval's own confirmation (with the details and the optional reason) in a sheet; nothing is decided by the card. After the decision, Home says what it did ("Approved. Ada will run again once.") until the owner leaves Home. Failed runs count, and are marked seen, only on a computer of `api_level` 2 or more (`plan/05` §9); an older one has no seen mark, so that source is left out. The spend line's month follows the calendar while the tab is open. Opening a failed run, or its task, marks it seen. The latest step under "Running now" is the run log's own one-line summary of its latest text or tool line (pid, session, usage and stderr lines are skipped; nothing left reads "Working"), until phase 3 writes the mapping per adapter. "Finished today" uses this device's day. Setup steps live in the app: an agent, a task, a memory page, and notifications on in this browser (or "Not now", kept in this browser).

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
- Team, Memory and the screens under More are not drawn.
