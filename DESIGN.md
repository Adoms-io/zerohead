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

There is one theme, dark. The approved pictures are in `plan/07-mockups/` (`app.html` and `site.html` are clickable).

## Colors

### Primary

- **Light** (`#e9a43e`): only for what needs the owner. Words such as "Waiting on you" and "Held", the count on Home, the dot and ring of an agent that waits, the running line when something needs the owner, the underline in the Home sentence. Failed runs need a decision, so they use it too.

### Secondary

- **Water** (`#9fcdc4`): only for what is running. The segment that travels down the running line, the ring around a working agent's face, the dot in the mark, the dot before "Running". Never text on its own.

### Neutral

- **Stone** surfaces: page `#191917`, sidebar `#141412` (one step darker), raised `#272623` for cards and the write box. Each agents' state has its own set (see the frontmatter), only a few shades from working.
- **Text**: `#ece7dc` for what matters, `#c2bcaf` for supporting text, `#a8a295` for the quietest text. All three pass 4.5:1 on every surface, including the raised surface of every state.
- **The main button** is the text colour filled (`#ece7dc` with dark text). It is not a colour.

### Named Rules

**The one-colour rule.** Amber means "this needs you" and nothing else. If something is not waiting on the owner, it is not amber.

**Water moves, stone never does.** Only things tied to a running agent move. Every animation stops under reduced motion, and the state is still said in words.

**No red and no green.** A failure needs the owner, so it is amber with the word "Failed". Finished things are plain text. A destructive action is an outline button with a confirmation, not a red one.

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
- **Sidebar, top to bottom:** the mark and name, the company switcher, Home, Tasks, Team and Memory with icons and counts, the agents (a face and what each is doing now), then the month's spend, setup steps left and More at the bottom. More holds Runs, Projects, Spending, Connectors, Activity and Settings.
- **Below 900 px** the sidebar narrows to 206 px. **Below 600 px** (phone) it becomes a strip of agent faces at the top, and a bottom bar holds Home, Tasks, Team, Memory and More.
- **Rows over cards.** Lists are rows divided by hairlines. Cards are only for things that need the owner.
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

The write box: raised surface, hairline border, 10 px corners, docked at the bottom. Its border lightens on focus. Placeholder text in the quietest text colour.

### Navigation

Sidebar items: icon, word, count on the right. The current item gets the `stone-current` fill and bold text. The count on Home is amber when something waits on the owner.

### The running line (signature)

The sidebar's right edge is a 1 px line. It is still when the company is quiet. While any agent runs, a short 2 px segment of water travels down it every 6.5 seconds. It turns amber when something needs the owner (and the segment keeps travelling if an agent is still running). On a phone it is the line under the agent strip, without the segment. The website draws the same line down the left of the page.

### Agent faces (signature)

A 26 px circle with the agent's initial. Working: a water ring that slowly pulses outward. Waiting on the owner or held: an amber ring. Idle: no ring. Next to the face, in the sidebar, one line says what the agent is doing ("Fixing the login redirect", "Waiting on you", "Designer, idle").

### What happened (signature)

A task's history is a list of plain sentences with times: what the owner asked, what the agent read, found, changed and ran, and the live step last with a water dot. "Show the raw log" is one link away.

## Do's and Don'ts

### Do:

- **Do** say every state in words as well as colour.
- **Do** keep one main button per screen.
- **Do** measure contrast against the surface text actually sits on, in every agents' state.
- **Do** ship fonts, icons and images as files from the same address (the hosted app's policy forbids anything else).
- **Do** use Lucide icons at 17 px with a 1.75 stroke.

### Don't:

- **Don't** use amber for anything that does not need the owner.
- **Don't** add gradients, textures, glass, glow, or shadows.
- **Don't** build dashboards of many panels, or tables of raw data on a main screen.
- **Don't** put an eyebrow label above a title, or a coloured stripe on the side of a card.
- **Don't** make the state tints or the motion stronger.
