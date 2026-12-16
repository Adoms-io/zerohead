// The design package's checks, run with `node --test` (`pnpm --dir design check`). No dependencies.
//
// 1. Every colour, corner and spacing value in DESIGN.md's frontmatter equals its token in
//    tokens.css, and both copies of the light theme are the same.
// 2. Contrast (WCAG 2.2 AA), in both themes and all four agents' states. See-through colours
//    are measured composited over the surface they sit on.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const DESIGN_MD = readFileSync(here("../../DESIGN.md"), "utf8");
const TOKENS_CSS = readFileSync(here("../tokens.css"), "utf8");

// --- Where each DESIGN.md colour lives in tokens.css: [theme, token]. ---------------------------
// "dark" is the `:root` block; "light" is the `:root[data-theme="light"]` block (the media-query
// copy is checked against it below).
const COLOUR_TOKENS = {
  "pine": ["dark", "--pine"],
  "pine-text": ["dark", "--pine-text"],
  "pine-muted": ["dark", "--pine-muted"],
  "pine-current": ["dark", "--pine-current"],
  "pine-water": ["dark", "--pine-water"],
  "pine-light": ["dark", "--pine-light"],
  "sun": ["dark", "--sun"],
  "editorial": ["alpineDark", "--editorial"],
  "light-editorial": ["alpineLight", "--editorial"],
  "stone-page": ["dark", "--working-page"],
  "stone-side": ["dark", "--working-side"],
  "stone-raised": ["dark", "--working-raised"],
  "stone-hover": ["dark", "--hover"],
  "stone-current": ["dark", "--current"],
  "stone-line": ["dark", "--line"],
  "quiet-page": ["dark", "--quiet-page"],
  "quiet-side": ["dark", "--quiet-side"],
  "quiet-raised": ["dark", "--quiet-raised"],
  "needs-page": ["dark", "--needs-page"],
  "needs-side": ["dark", "--needs-side"],
  "needs-raised": ["dark", "--needs-raised"],
  "stopped-page": ["dark", "--stopped-page"],
  "stopped-side": ["dark", "--stopped-side"],
  "stopped-raised": ["dark", "--stopped-raised"],
  text: ["dark", "--text"],
  "text-secondary": ["dark", "--text-secondary"],
  "text-muted": ["dark", "--text-muted"],
  water: ["dark", "--water"],
  light: ["dark", "--light"],
  action: ["dark", "--action"],
  "action-text": ["dark", "--action-text"],
  "action-hover": ["dark", "--action-hover"],
  "field-line": ["dark", "--field-line"],
  "light-working-page": ["light", "--working-page"],
  "light-working-side": ["light", "--working-side"],
  "light-working-raised": ["light", "--working-raised"],
  "light-quiet-page": ["light", "--quiet-page"],
  "light-quiet-side": ["light", "--quiet-side"],
  "light-quiet-raised": ["light", "--quiet-raised"],
  "light-needs-page": ["light", "--needs-page"],
  "light-needs-side": ["light", "--needs-side"],
  "light-needs-raised": ["light", "--needs-raised"],
  "light-stopped-page": ["light", "--stopped-page"],
  "light-stopped-side": ["light", "--stopped-side"],
  "light-stopped-raised": ["light", "--stopped-raised"],
  "light-hover": ["light", "--hover"],
  "light-current": ["light", "--current"],
  "light-line": ["light", "--line"],
  "light-text": ["light", "--text"],
  "light-text-secondary": ["light", "--text-secondary"],
  "light-text-muted": ["light", "--text-muted"],
  "light-water": ["light", "--water"],
  "light-light": ["light", "--light"],
  "light-action": ["light", "--action"],
  "light-action-text": ["light", "--action-text"],
  "light-action-hover": ["light", "--action-hover"],
  "light-field-line": ["light", "--field-line"],
};

// Both designs expose the same surface, text and control roles.
for (const [key, [mode, token]] of Object.entries(COLOUR_TOKENS)) {
  if (key.startsWith("pine") || key === "sun" || token === "--editorial") continue;
  COLOUR_TOKENS["alpine-" + key] = [mode === "light" ? "alpineLight" : "alpineDark", token];
}

// Corners, spacing and motion: DESIGN.md section and key -> token (both themes share them).
const OTHER_TOKENS = {
  rounded: {
    control: "--rounded-control",
    card: "--rounded-card",
    input: "--rounded-input",
    "site-shot": "--rounded-site-shot",
    agent: "--rounded-agent",
  },
  spacing: {
    xs: "--space-xs",
    sm: "--space-sm",
    md: "--space-md",
    lg: "--space-lg",
    xl: "--space-xl",
    sidebar: "--sidebar-width",
    column: "--column-width",
  },
  motion: {
    fast: "--motion-fast",
    base: "--motion-base",
  },
};

const STATES = ["quiet", "working", "needs", "stopped"];

// --- Parsing -------------------------------------------------------------------------------------

/** One top-level section of the frontmatter (`colors:`, `rounded:`, ...) as key -> value. */
function frontmatterSection(markdown, section) {
  const front = markdown.split(/^---$/m)[1];
  assert.ok(front, "DESIGN.md has no frontmatter");
  const values = {};
  let inside = false;
  for (const line of front.split("\n")) {
    if (/^\S/.test(line)) inside = line.startsWith(`${section}:`);
    else if (inside) {
      const match = line.match(/^ {2}([a-z0-9-]+):\s*(?:"([^"]*)"|([^"#\s][^#]*?))\s*(?:#.*)?$/);
      if (match) values[match[1]] = match[2] ?? match[3];
    }
  }
  return values;
}

/** Declarations of tokens.css per selector (blocks with the same selector are merged). */
function cssBlocks(css) {
  const blocks = {};
  const plain = css.replace(/\/\*[\s\S]*?\*\//g, "");
  for (const [, selector, body] of plain.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    const key = selector.trim().replace(/\s+/g, " ");
    blocks[key] ??= {};
    for (const [, name, value] of body.matchAll(/(--[a-z0-9-]+)\s*:\s*([^;]+);/gi)) {
      blocks[key][name] = value.trim().replace(/\s+/g, " ");
    }
  }
  return blocks;
}

/** A colour as [r, g, b, a]: #rgb, #rrggbb, rgb(r g b / a) or rgb(r, g, b, a). */
function parseColour(value) {
  const v = value.trim().toLowerCase();
  const hex = v.match(/^#([0-9a-f]{3}|[0-9a-f]{6})$/);
  if (hex) {
    const h = hex[1].length === 3 ? [...hex[1]].map((c) => c + c).join("") : hex[1];
    return [0, 2, 4].map((i) => parseInt(h.slice(i, i + 2), 16)).concat(1);
  }
  const fn = v.match(/^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)\s*(?:[/,]\s*([\d.]+%?))?\s*\)$/);
  if (fn) {
    const alpha = fn[4] === undefined ? 1 : fn[4].endsWith("%") ? parseFloat(fn[4]) / 100 : Number(fn[4]);
    return [Number(fn[1]), Number(fn[2]), Number(fn[3]), alpha];
  }
  throw new Error(`Not a colour this check understands: ${value}`);
}

function sameColour(a, b) {
  return a.slice(0, 3).every((c, i) => c === b[i]) && Math.abs(a[3] - b[3]) < 1e-9;
}

/** A see-through colour over an opaque one. */
function over([r, g, b, a], [br, bg, bb]) {
  return [r * a + br * (1 - a), g * a + bg * (1 - a), b * a + bb * (1 - a), 1];
}

function luminance([r, g, b]) {
  const lin = (c) => {
    const s = c / 255;
    return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function contrast(a, b) {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

// --- The parsed files ----------------------------------------------------------------------------

const blocks = cssBlocks(TOKENS_CSS);
const SELECTORS = {
  dark: ":root",
  light: ':root[data-theme="light"]',
  lightSystem: ':root:not([data-theme="dark"])',
};
const theme = {
  dark: blocks[SELECTORS.dark],
  light: blocks[SELECTORS.light],
  alpineDark: blocks[':root[data-design="alpine"]'],
  alpineLight: blocks[':root[data-design="alpine"][data-theme="light"]'],
};

// --- 1. DESIGN.md and tokens.css agree -----------------------------------------------------------

test("every colour of DESIGN.md has a token, with the same value", () => {
  const colours = frontmatterSection(DESIGN_MD, "colors");
  assert.ok(Object.keys(colours).length > 40, "DESIGN.md's colours were not found");
  for (const [key, value] of Object.entries(colours)) {
    const place = COLOUR_TOKENS[key];
    assert.ok(place, `DESIGN.md colour "${key}" has no token: add it to tokens.css and COLOUR_TOKENS`);
    const [which, token] = place;
    const actual = theme[which]?.[token];
    assert.ok(actual, `${token} is missing from the ${which} theme of tokens.css (DESIGN.md "${key}")`);
    assert.ok(
      sameColour(parseColour(actual), parseColour(value)),
      `${token} (${which}) is ${actual}, but DESIGN.md "${key}" is ${value}`,
    );
  }
  for (const key of Object.keys(COLOUR_TOKENS)) {
    assert.ok(key in colours, `COLOUR_TOKENS names "${key}", which DESIGN.md no longer has`);
  }
});

test("every corner, spacing and motion value of DESIGN.md has a token, with the same value", () => {
  for (const [section, tokens] of Object.entries(OTHER_TOKENS)) {
    const values = frontmatterSection(DESIGN_MD, section);
    assert.ok(Object.keys(values).length > 0, `DESIGN.md has no ${section} section`);
    for (const [key, value] of Object.entries(values)) {
      const token = tokens[key];
      assert.ok(token, `DESIGN.md ${section}.${key} has no token in OTHER_TOKENS`);
      assert.equal(theme.dark[token], value, `${token} differs from DESIGN.md ${section}.${key}`);
    }
    for (const key of Object.keys(tokens)) {
      assert.ok(key in values, `OTHER_TOKENS names ${section}.${key}, which DESIGN.md does not have`);
    }
  }
});

test("the light theme is the same whether the system or the owner picks it", () => {
  assert.ok(blocks[SELECTORS.lightSystem], "the light block inside the media query is missing");
  assert.match(
    TOKENS_CSS,
    /@media \(prefers-color-scheme: light\) \{\s*:root:not\(\[data-theme="dark"\]\)/,
    "the system's light theme must sit inside @media (prefers-color-scheme: light)",
  );
  assert.deepEqual(blocks[SELECTORS.lightSystem], theme.light);
  assert.deepEqual(blocks[':root[data-design="alpine"]:not([data-theme="dark"])'], theme.alpineLight);
  assert.deepEqual(Object.keys(theme.alpineDark).sort(), Object.keys(theme.alpineLight).sort());
});

test("both themes set the same tokens", () => {
  const colourNames = (block) =>
    Object.keys(block).filter(
      (name) => !name.startsWith("--font") && !/^--(rounded|space|sidebar|column|motion)/.test(name),
    );
  const dark = new Set(colourNames(theme.dark));
  for (const name of colourNames(theme.light)) assert.ok(dark.has(name), `${name} is set in light only`);
  for (const name of [
    "--hover", "--current", "--line", "--text", "--text-secondary", "--text-muted", "--water",
    "--light", "--action", "--action-text", "--action-hover", "--field-line", "--overlay",
    ...STATES.flatMap((s) => [`--${s}-page`, `--${s}-side`, `--${s}-raised`]),
  ]) {
    assert.ok(theme.light[name], `${name} is missing from the light theme`);
  }
});

test("each agents' state picks its own surfaces, and every name the app uses resolves", () => {
  for (const state of STATES) {
    const block = state === "working" ? theme.dark : blocks[`:root[data-agents-state="${state}"]`];
    assert.ok(block, `no block for data-agents-state="${state}"`);
    for (const surface of ["page", "side", "raised"]) {
      assert.equal(block[`--${surface}`], `var(--${state}-${surface})`);
    }
  }
  const defined = new Set(Object.values(blocks).flatMap((b) => Object.keys(b)));
  for (const [name, value] of Object.entries(theme.dark)) {
    for (const [, ref] of value.matchAll(/var\((--[a-z0-9-]+)\)/g)) {
      assert.ok(defined.has(ref), `${name} uses ${ref}, which tokens.css does not define`);
    }
  }
});

// What each name the app used before must point at (plan/07 §4). A change such as
// `--warning: var(--water)` or `--danger: var(--light)` fails here.
const ALIASES = {
  "--bg": "var(--page)",
  "--surface": "var(--raised)",
  "--surface-sidebar": "var(--side)",
  "--surface-subtle": "var(--hover)",
  "--surface-hover": "var(--hover)",
  "--border": "var(--line)",
  "--border-strong": "var(--field-line)",
  "--accent": "var(--text)",
  "--accent-text": "var(--text)",
  "--accent-soft": "var(--current)",
  "--accent-solid": "var(--action)",
  "--accent-solid-hover": "var(--action-hover)",
  "--accent-solid-text": "var(--action-text)",
  "--accent-hover": "var(--action-hover)",
  "--warning": "var(--light)",
  "--warning-soft": "var(--current)",
  "--danger": "var(--text)",
  "--danger-soft": "var(--current)",
  "--success": "var(--text-secondary)",
  "--success-soft": "var(--current)",
};

test("the app's old names point at the right tokens, in both themes", () => {
  for (const [name, target] of Object.entries(ALIASES)) {
    assert.equal(theme.dark[name], target, `${name} must be ${target}`);
    for (const selector of [SELECTORS.light, SELECTORS.lightSystem]) {
      assert.equal(blocks[selector][name], undefined, `${name} must not be redefined in ${selector}`);
    }
  }
  for (const state of ["quiet", "needs", "stopped"]) {
    const block = blocks[`:root[data-agents-state="${state}"]`];
    for (const name of Object.keys(ALIASES)) {
      assert.equal(block[name], undefined, `${name} must not be redefined for the ${state} state`);
    }
  }
});

// --- 2. Contrast ---------------------------------------------------------------------------------

test("contrast on the persistent navigation and platform band", () => {
  const colour = (name) => parseColour(theme.dark[name]);
  for (const surface of ["--pine", "--pine-current"]) {
    for (const token of ["--pine-text", "--pine-muted", "--pine-light", "--pine-water"]) {
      const ratio = contrast(colour(token), colour(surface));
      assert.ok(ratio >= (token === "--pine-water" ? 3 : 4.5), `${token} on ${surface}: ${ratio.toFixed(2)}`);
    }
  }
});

const TEXT_TOKENS = ["--text", "--text-secondary", "--text-muted", "--light"];

/** The lowest ratio measured for each colour, per theme (reported by the last test). */
const lowest = Object.fromEntries(Object.keys(theme).map((name) => [name, {}]));

for (const which of Object.keys(theme)) {
  for (const state of STATES) {
    test(`contrast: ${which} theme, ${state}`, () => {
      const t = theme[which];
      const colour = (name) => parseColour(t[name]);
      const surfaces = {
        page: colour(`--${state}-page`),
        sidebar: colour(`--${state}-side`),
        raised: colour(`--${state}-raised`),
      };
      const failures = [];
      const need = (label, fg, bg, min, record) => {
        const ratio = contrast(fg, bg);
        if (record) lowest[which][record] = Math.min(lowest[which][record] ?? Infinity, ratio);
        if (ratio < min) failures.push(`${label}: ${ratio.toFixed(2)}:1 < ${min}:1`);
      };
      // Every surface of the state, plain and under the see-through current-item fill (the
      // current nav item, labels, the "-soft" fills of the app).
      for (const [surfaceName, surface] of Object.entries(surfaces)) {
        for (const [under, bg] of [["", surface], ["current over ", over(colour("--current"), surface)]]) {
          for (const name of TEXT_TOKENS) need(`${name} on ${under}${surfaceName}`, colour(name), bg, 4.5, name);
          if (t["--editorial"]) need(`--editorial on ${under}${surfaceName}`, colour("--editorial"), bg, 4.5, "--editorial");
          need(`--water on ${under}${surfaceName}`, colour("--water"), bg, 3, "--water");
        }
        // The edge of every field and outline button, wherever it sits.
        need(`--field-line on ${surfaceName}`, colour("--field-line"), surface, 3, "--field-line");
      }
      need("--action-text on --action", colour("--action-text"), colour("--action"), 4.5, "--action-text");
      need("--action-text on --action-hover", colour("--action-text"), colour("--action-hover"), 4.5, "--action-text");

      // Bars (budget and usage): each fill against the empty track (the hover fill on a card),
      // and the warning mark (a text-coloured core with a card-coloured edge) on every fill.
      const track = over(colour("--hover"), surfaces.raised);
      for (const fill of ["--text-muted", "--text", "--light", "--action"]) {
        need(`bar fill ${fill} on the track`, colour(fill), track, 3);
        need(`bar mark edge on ${fill}`, surfaces.raised, colour(fill), 3);
      }
      need("bar mark core on its edge", colour("--text"), surfaces.raised, 3);

      assert.deepEqual(failures, [], `${which} theme, ${state}:\n  ${failures.join("\n  ")}`);
    });
  }
}

test("the lowest contrast measured (for DESIGN.md)", (t) => {
  for (const which of Object.keys(theme)) {
    const figures = Object.entries(lowest[which]).map(([name, ratio]) => `${name} ${ratio.toFixed(2)}:1`);
    assert.ok(figures.length >= 7, "the contrast tests did not run first");
    t.diagnostic(`${which}: ${figures.join(", ")}`);
  }
});

// The functions above are tested once against known values, so a broken formula cannot pass.
test("the contrast formula gives the known values", () => {
  assert.equal(contrast([0, 0, 0, 1], [255, 255, 255, 1]).toFixed(2), "21.00");
  assert.equal(contrast([118, 118, 118, 1], [255, 255, 255, 1]).toFixed(2), "4.54");
  assert.deepEqual(over([255, 255, 255, 0.5], [0, 0, 0, 1]), [127.5, 127.5, 127.5, 1]);
  assert.deepEqual(parseColour("rgb(236 231 220 / .06)"), [236, 231, 220, 0.06]);
  assert.deepEqual(parseColour("#abc"), [170, 187, 204, 1]);
});
