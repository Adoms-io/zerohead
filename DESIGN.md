---
name: zerohead
description: A control plane for a company of AI agents. Stone, water and light.
colors:
  stone-page: "#191917"
  stone-side: "#141412"
  stone-raised: "#272623"
  stone-hover: "rgb(236 231 220 / .06)"
  stone-current: "rgb(236 231 220 / .09)"
  stone-line: "rgb(236 231 220 / .12)"
  quiet-page: "#16171a"
  quiet-side: "#111215"
  quiet-raised: "#242529"
  needs-page: "#1b1a17"
  needs-side: "#151412"
  needs-raised: "#292723"
  stopped-page: "#111214"
  stopped-side: "#0c0d0f"
  stopped-raised: "#1f2023"
  text: "#ece7dc"
  text-secondary: "#c2bcaf"
  text-muted: "#a8a295"
  water: "#9fcdc4"
  light: "#e9a43e"
  action: "#ece7dc"
  action-text: "#191917"
  action-hover: "#fbf7ee"
  field-line: "#7a756c"
  # Light theme: the same roles, the same names with a light- prefix.
  light-working-page: "#f3f1ec"
  light-working-side: "#e9e6df"
  light-working-raised: "#fcfbf8"
  light-quiet-page: "#f1f2f3"
  light-quiet-side: "#e7e8ea"
  light-quiet-raised: "#fbfbfc"
  light-needs-page: "#f4f1ea"
  light-needs-side: "#eae6dd"
  light-needs-raised: "#fdfbf7"
  light-stopped-page: "#eceeef"
  light-stopped-side: "#e2e4e6"
  light-stopped-raised: "#f7f8f9"
  light-hover: "rgb(29 28 25 / .05)"
  light-current: "rgb(29 28 25 / .08)"
  light-line: "rgb(29 28 25 / .12)"
  light-text: "#1d1c19"
  light-text-secondary: "#4a463f"
  light-text-muted: "#5f5a50"
  light-water: "#3c7f74"
  light-light: "#824d06"
  light-action: "#1d1c19"
  light-action-text: "#f3f1ec"
  light-action-hover: "#33312c"
  light-field-line: "#7f7a70"
typography:
  title:
    fontFamily: "Newsreader, Georgia, serif"
    fontSize: "30px"
    fontWeight: 400
    lineHeight: 1.12
    letterSpacing: "-0.015em"
  site-display:
    fontFamily: "Newsreader, Georgia, serif"
    fontSize: "clamp(40px, 6vw, 66px)"
    fontWeight: 400
    lineHeight: 1.04
    letterSpacing: "-0.022em"
  body:
    fontFamily: "Figtree, system-ui, sans-serif"
    fontSize: "14.5px"
    fontWeight: 400
    lineHeight: 1.5
  body-strong:
    fontFamily: "Figtree, system-ui, sans-serif"
    fontSize: "14.5px"
    fontWeight: 650
    lineHeight: 1.4
  small:
    fontFamily: "Figtree, system-ui, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.4
  code:
    fontFamily: "IBM Plex Mono, ui-monospace, monospace"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: 1.5
rounded:
  control: "7px"
  card: "8px"
  input: "10px"
  site-shot: "10px"
  agent: "50%"
spacing:
  xs: "4px"
  sm: "8px"
  md: "16px"
  lg: "24px"
  xl: "44px"
  sidebar: "232px"
  column: "760px"
motion:
  fast: "150ms cubic-bezier(0.16, 1, 0.3, 1)"
  base: "220ms cubic-bezier(0.16, 1, 0.3, 1)"
components:
  button-main:
    backgroundColor: "{colors.action}"
    textColor: "{colors.action-text}"
    rounded: "{rounded.control}"
    height: "34px"
    padding: "0 14px"
  button-main-hover:
    backgroundColor: "{colors.action-hover}"
  button-outline:
    textColor: "{colors.text}"
    rounded: "{rounded.control}"
    height: "34px"
    padding: "0 14px"
  button-plain:
    textColor: "{colors.text-secondary}"
    rounded: "{rounded.control}"
    height: "34px"
    padding: "0 9px"
  card:
    backgroundColor: "{colors.stone-raised}"
    rounded: "{rounded.card}"
    padding: "13px 14px 13px 16px"
  write-box:
    backgroundColor: "{colors.stone-raised}"
    textColor: "{colors.text}"
    rounded: "{rounded.input}"
    height: "48px"
  nav-item:
    textColor: "{colors.text-secondary}"
    rounded: "{rounded.control}"
    height: "34px"
  nav-item-current:
    backgroundColor: "{colors.stone-current}"
    textColor: "{colors.text}"
  agent-face:
    backgroundColor: "{colors.stone-raised}"
    textColor: "{colors.text-secondary}"
    rounded: "{rounded.agent}"
    size: "26px"
---

# Design System: zerohead

## Overview

**Stone, water and light.** The owner asked for something mountainous and rugged that can still hold life and be its cradle. Rugged means the app is bulletproof. Cradling life means the agents inside it do real, useful work. So the frame is **stone**: dark, still, hard corners, thin lines. What runs is **water**: a pale blue-green that moves only while an agent works. What needs the owner is **light**: amber, and nothing else is amber.

It is an app, not a website: a sidebar with the sections and the agents, and a working area. Screens hold few things. The owner should see in one glance whether anything needs them, and the eye should go nowhere else.

The whole page follows the agents. One state wins, in this order: **stopped**, **needs you**, **working**, **quiet**. The state sets the page tint (a few shades apart, never more), the sentence that titles Home, and the sidebar's running line.

There are two themes. **Dark** is the default and the one the pictures show; **light** keeps the same roles in light stone (warm off-white, a darker sidebar, near-white cards, near-black text, a darker water and amber so they stay readable). Settings offers System, Dark and Light. The approved pictures are in `plan/07-mockups/` (`app.html` and `site.html` are clickable).

## Colors

### Primary

- **Light** (`#e9a43e`): only for what needs the owner. Words such as "Waiting on you" and "Held", the count on Home, the dot and ring of an agent that waits, the running line when something needs the owner, the underline in the Home sentence. Nothing else uses it: not failures, not warnings, not decoration.

### Secondary

- **Water** (`#9fcdc4`): only for what is running. The segment that travels down the running line, the ring around a working agent's face, the dot in the mark, the dot before "Running". Never text: the word "Running" is in the supporting text colour, beside a water dot.

### Neutral

- **Stone** surfaces: page `#191917`, sidebar `#141412` (one step darker), raised `#272623` for cards and the write box. These three are the working state; quiet, needs you and stopped have their own sets (see the frontmatter), only a few shades away. Hover, current and line are see-through and the same in every state.
- **Text**: `#ece7dc` for what matters, `#c2bcaf` for supporting text, `#a8a295` for the quietest text.
- **Measured contrast**, the lowest across every surface of every state, plain and under the current-item fill. Dark: text 9.4:1, supporting 6.2:1, quietest 4.6:1, amber 5.5:1, water 6.7:1. Light: text 11.5:1, supporting 6.3:1, quietest 4.6:1, amber 4.7:1. Water in the light theme is 3.2:1 and is never text. The main button's label is at least 14:1, and 11.5:1 on its hover in the light theme. The field line is at least 3:1 against every surface in both themes.
- **The main button** is the text colour filled (`#ece7dc` with dark text). It is not a colour.

### Named Rules

**The one-colour rule.** Amber means "this needs you" and nothing else. If something is not waiting on the owner, it is not amber.

**Water moves, stone never does.** Only things tied to a running agent move. Narrow exception: the New agent flow may use short transitions (`--motion-fast`, `--motion-base`) that only follow the owner's own action. Every animation stops under reduced motion, and the state is still said in words.

**No red and no green.** A failed run the owner has not opened yet needs them, so it says "Failed" in amber; once opened (the run, or its task) it says "Failed" in plain text with an alert icon (`plan/07` §2). Finished things are plain text. A destructive action is an outline button with a confirmation, not a red one.

**Both themes, one meaning.** Every rule here holds in light too: the light theme has its own values (the `light-` tokens) and each must pass the same contrast checks.

**Tints stay subtle.** The page tints of the four states sit within a few shades of each other. The owner asked twice for less: never raise them.

## Typography

**Title:** Newsreader, a serif, for the one sentence that titles a screen ("Three things need you.", "Fix the login redirect") and for the website's headlines.
**Body:** Figtree for everything else: labels, rows, buttons, numbers (tabular figures).
**Code:** IBM Plex Mono for commands, file names and logs, never as decoration.

All three are SIL Open Font License fonts, self-hosted as `woff2` files.

### Hierarchy

- **Title** (Newsreader 400, 30 px, 1.12): one per screen. The website uses up to 66 px.
- **Row title** (Figtree 650, 14.5–15 px): the first line of a card or row.
- **Body** (Figtree 400, 14.5 px, 1.5).
- **Small** (Figtree 400, 13 px): meta lines, times, costs, section labels such as "Running now".
- **Code** (Plex Mono 13 px).

### Named Rules

**One sentence per screen.** The title says the state in plain words. No eyebrow labels above it.

## Layout

- **App:** a sidebar of 232 px on the left; the working area holds a column of at most 760 px, centred, with 44 px side padding. The box to write a task or a message is docked at the bottom of the working area.
- **Sidebar, top to bottom:** the mark and name, the company switcher, Home, Tasks, Team and Memory with icons and counts, the agents (a face and what each is doing now), then the month's spend, setup steps left and More at the bottom. More holds Runs, Projects, Spending, Connectors, Activity, Approvals and Settings (decided approvals stay reachable there; pending ones are on Home).
- **Below 900 px** the sidebar narrows to 206 px. **Below 600 px** (phone) it becomes a strip of agent faces at the top, and a bottom bar holds Home, Tasks, Team, Memory and More.
- **Rows over cards.** Lists are rows divided by hairlines. Cards are only for things that need the owner. A row of work (a task, a run) is a link to it and carries no button of its own.
- **Website:** a 1120 px column, top bar, then sections as two-column rows (a short title, then the text). The docs use a tree on the left, the page in a 68-character measure, and "On this page" on the right.

## Elevation & Depth

Flat. No shadows. Depth is one step of surface colour: the sidebar is darker than the page, cards are lighter.

### Named Rules

**No gradients, no texture, no glass, no glow.** The owner tried a paper texture and rejected it.

## Shapes

- Controls (buttons, nav items, filters): 7 px corners.
- Cards: 8 px. The write box: 10 px.
- **Agents are the only round things**: their faces are circles. Status dots are small circles too.
- The mark is two peaks holding a dot.

## Components

### Buttons

- **Main:** filled with the text colour, dark label. **At most one per screen**, on the action the owner most likely wants (Approve, Raise budget).
- **Outline:** a hairline border and text-coloured label, for other actions.
- **Plain:** no border, supporting colour, for "Look first" and similar.
- Height 34 px on a computer and 44 px on a phone.

### Cards / Containers

A card is a thing that needs the owner: a sentence with the agent's name in bold, one meta line, and actions on the right. Raised surface, 8 px corners, no border, no shadow. Home shows at most three, then "Show all N".

### Inputs / Fields

The write box: raised surface, a `field-line` border (at least 3:1 against the page), 10 px corners, docked at the bottom. On focus it gets a 2 px ring in the text colour. Placeholder text in the quietest text colour.

### Navigation

Sidebar items: icon, word, count on the right. The current item gets the `stone-current` fill and bold text. The count on Home is amber when something waits on the owner.

### The running line (signature)

The sidebar's right edge is a 1 px line. It is still when the company is quiet. While any agent runs, a short 2 px segment of water travels down it every 6.5 seconds. It turns amber when something needs the owner (and the segment keeps travelling if an agent is still running). On a phone it is the 1 px line under the agent strip, in the state's colour (the plain line colour, or amber when something needs the owner or the company is stopped), and nothing moves along it: there is no water segment on a phone. A working agent's face still pulses in the strip. The website draws the same line down the left of the page.

### Agent faces (signature)

A 26 px circle with the agent's initial. Working: a water ring that slowly pulses outward. Waiting on the owner, or held by a budget: an amber ring. Paused (a full usage window, or waiting for room in the budget) and idle: no ring. Next to the face, in the sidebar, one line says what the agent is doing (the wording is listed in `plan/07` §3). It is cut to one line with an ellipsis; the full line is on the agent's page.

### What happened (signature)

A task's history is told in passages with times: what was said (by the owner, by an agent), and under each thing an agent said, what it did until it spoke again, folded into one line ("Read 3 files and searched the code.") that opens in place. A step that failed is never folded: it is its own line with the warning icon. The one thing that matters now is not in the list: it is the lead, directly under the title and the line of facts. The lead is the live step with a water dot while a run goes, the request when one waits (amber), the agent's answer when it finished, and why with what to do next when it failed. One run's page tells the same passages for that run alone. "Show the raw log" is one link away: what the agent said and each call, one line each, a call and its result on the same line. The process, the session and the usage lines are not lines of the log; they are under Technical details and in the line of facts.

## Do's and Don'ts

### Do:

- **Do** say every state in words as well as colour.
- **Do** keep one main button per screen.
- **Do** measure contrast against the surface text actually sits on, in every agents' state.
- **Do** ship fonts, icons and images as files from the same address (the hosted app's policy forbids anything else).
- **Do** use Lucide icons at 17 px with a 1.75 stroke, installed with the code (never fetched from an icon service).

### Don't:

- **Don't** use amber for anything that does not need the owner.
- **Don't** add gradients, textures, glass, glow, or shadows.
- **Don't** build dashboards of many panels, or tables of raw data on a main screen.
- **Don't** put an eyebrow label above a title, or a coloured stripe on the side of a card.
- **Don't** make the state tints or the motion stronger.
