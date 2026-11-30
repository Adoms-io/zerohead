# 07: Design system, app redesign and website

This is the design for zerohead's new look, the app screens built on it, and the website with its docs. The owner chose the direction on 2026-11-30 after five rounds of mockups. Nothing here is built yet.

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
| **Stopped** | The company has a spend fault (`AgentHold::SpendFault`), or the company budget has stopped every agent (`AgentHold::BudgetReached` with company scope) | Title "Everything is stopped." with the reason; the running line is amber and still; every agent shows "Held"; one card with the way out (Acknowledge, or Raise budget) |
| **Needs you** | Any pending approval (every kind, including `external_action` and memory changes waiting for review), or any agent held by its own budget (`BudgetReached`, agent scope) or by a usage window (`UsageExhausted`) | Title "N things need you."; cards for each, at most three then "Show all N"; the running line is amber, and its water segment still travels while an agent runs |
| **Working** | At least one run is in progress | Title "N agents are at work."; the water segment travels down the running line; working agents' faces pulse |
| **Quiet** | None of the above | Title "All quiet."; everything still |

- `AgentHold::BudgetReserved` (a run that waits for room beside runs already going) needs nothing from the owner. It counts as working, and the agent's line says "Waiting for room in the budget".
- The page tint changes with the state, as set in `DESIGN.md`, and stays subtle.
- Everything that changes is also said in words, and every animation stops under `prefers-reduced-motion`.
- The state comes from data the app already receives: agents with their `holds`, runs, approvals, and the budget fault from `budgets.list`. The first build adds no server method for it. If the app turns out to need several requests per screen to compute it, a server-side summary is a later change.
- **Failed runs** are shown in amber with the word "Failed" in run lists and on the task, but do not count toward "needs you" in the first build, because the server has no mark for a failure the owner has already seen. Whether to add one is question 2 in §9.

## 3. The app

### Shell

As in `DESIGN.md`, Layout: a sidebar (mark and name, company switcher, Home, Tasks, Team, Memory, the agents, spend, setup steps left, More) and a working area with one title sentence and a docked box to write in. More holds Runs, Projects, Spending, Connectors, Activity and Settings. Search (Ctrl K) is a button at the top right of the working area; in the first build it searches tasks, agents and memory pages by title.

On a phone: a strip of agent faces at the top, the working area, and a bottom bar with Home, Tasks, Team, Memory and More.

### Screens

Drawn and approved (`plan/07-mockups/app.html`):

- **Home** is the inbox. The title says the state. Then the cards for what needs the owner (at most three, then "Show all N", which expands in place), "Running now" (each running agent with the last line of its run, the time it has run, and Watch), and "Finished today". The write box creates a task.
- **Tasks:** filter words (Open, Waiting on you, Finished, All), then rows: agent face, title, task number with agent and project, state in words with a dot, cost.
- **One task:** a crumb (Tasks / 14), the title, one meta row (agent, state, project, cost of its budget), an approval card when one is pending (the reason in a sentence and the exact command or arguments), then "What happened" as plain sentences with times, links to the raw log, the changed files and the memory pages read, and a docked box to write to the agent.

Not drawn yet. Each is drawn in the mockup and shown to the owner before it is built:

- **Team:** the org tree as an outline (each agent: face, name, role, what it does now, its manager), then one agent's page (instructions, adapter and settings, budget, recent runs).
- **Memory:** pages as a list with search, then one page (rendered Markdown, its history of commits, who changed what, Undo; proposals waiting for review).
- **Runs, Projects, Spending, Connectors, Activity, Settings:** the same rules. One title sentence, rows divided by hairlines, the state in words, raw data one click away.

Every existing feature keeps working. The redesign changes how screens look and where they sit, not what the server does.

### Words

- Titles are sentences that say the state: "Three things need you.", "Fix the login redirect".
- An agent's line says what it does now: "Fixing the login redirect", "Waiting on you", "Held, budget used up", "Designer, idle".
- No event codes, JSON or diff headers on a main screen.

## 4. The shared design system

- **`design/`** (new, beside `web/`) holds what both the app and the website use: `tokens.css` (the colours, fonts, radii and spacing of `DESIGN.md`, as CSS custom properties), a Tailwind v4 `@theme inline` map, `fonts.css` with the three fonts as `woff2` files and their licences, and the Lucide icon names in use. Plain CSS, no build step.
- `tokens.css` keeps the names the app uses today (`--bg`, `--surface`, `--text`, `--text-secondary`, `--text-muted`, `--border`, …), so the existing uses in `web/` keep working, and adds `--surface-sidebar`, `--water`, `--light` and the per-state tints.
- `DESIGN.md`'s frontmatter and `design/tokens.css` must carry the same values. The first phase adds a check that fails when they differ, and moves the contrast test from `web/` to `design/`.
- **Components are not shared.** The app builds its own in React; the website uses Nuxt UI themed through the tokens. Both follow `DESIGN.md`'s Components section.
- `web/` and `site/` depend on it with `"@zerohead/design": "link:../design"`. No root workspace for now.
- One theme, dark. The app's light theme is removed (question 1 in §9).

## 5. The website

Approved picture: `plan/07-mockups/site.html`.

- **Home**, top to bottom: top bar (mark, Docs, GitHub, docs search, Get started); the headline "Run a company of AI agents on your own computer.", one paragraph, Get started and Read the docs, and a status line ("Early. Free and open source under MIT. You build it from source; there is no installer yet."); a real screenshot of the app; three sections as two-column rows ("Agents work as employees.", "Built so it cannot run away with your money.", "Yours, on your computer."); "Start it." with the real commands; a footer. The running line runs down the left of the page.
- No pricing, waitlist, testimonials, logos or numbers: there are none (`PRODUCT.md`, Evidence on Hand). Phone access is labelled as in development.
- **Docs:** a tree on the left, the page, "On this page" on the right, search, and "Edit this page". First tree: Get started (Quickstart, Build from source, Pair a browser); Using zerohead (Companies and agents, Tasks and runs, Company memory, Budgets and approvals, Connectors); Agents (Claude Code, Codex, OpenCode, Cursor, Pi, Scripts and HTTP); Reference (Settings, Command line). The pages are written from `README.md`, `AGENTS.md` and `plan/05`, and say only what is true.

### Stack, CMS and hosting

- **Nuxt 4** with **Nuxt UI** and **Nuxt Content**. Pages and docs are Markdown in `site/content/`, kept in git.
- **The CMS is Nuxt Studio** (free, MIT, self-hosted): it edits `site/content/` and commits to the repository. It needs a server route for sign-in, so it runs on a separate editing deployment; the public site is generated as static files. If Studio does not work on Cloudflare Workers (untested), the second choice is Decap CMS.
- **Hosting:** Cloudflare Workers static assets. Deploying is set up by the owner; agents never log in to Cloudflare or deploy.
- Fonts, icons and images are files on the same address, like the app.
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

1. **`design/` package.** Tokens, fonts, the check, and `web/` switched to the new tokens with no layout change, so the whole app turns dark in the new colours at once.
2. **App shell and Home.** Sidebar with the agents and the running line, the agents' state with its tint, the new Home.
3. **Tasks and one task.**
4. **Team and Memory**, drawn first and shown to the owner, then built.
5. **The other screens** (Runs, Projects, Spending, Connectors, Activity, Settings) and the phone layout, checked at 360 px.
6. **`site/`.** Home page, docs with the first pages, then a trial of Nuxt Studio on its own deployment.

A step-by-step build plan is written after the owner approves this document.

## 8. How each step is checked

- Screenshots at 1280×800 and 360 px wide in all four agents' states, compared with `plan/07-mockups/`.
- Contrast measured on every surface, in every state.
- Keyboard: every control reachable, focus visible.
- Reduced motion: nothing moves, and the state is still said in words.
- The hosted build (`pnpm --dir web build:hosted`) and `pnpm --dir connect interop` show no policy violation.

## 9. Questions for the owner

1. **Light theme.** The first build has one dark theme. Should the app also have a light one later?
2. **Failed runs.** Should a failed run count as "needs you" until the owner has opened it? It needs a small server change (a "seen" mark).
3. **Domain** for the website (already open in `plan/03`).
4. **The Claude Design canvas** made during the mockups: keep it up to date, or let `plan/07-mockups/` be the only reference?

## 10. Not verified

- The mockups are HTML drawings, not the app. The phone layout was only checked for overflow, and the animations only in still pictures.
- Nuxt Studio on Cloudflare Workers, and Nuxt with a linked CSS package, are untested.
- Team, Memory and the screens under More are not drawn.
