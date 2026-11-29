import { describe, expect, it } from "vitest";

type Rgb = [number, number, number];

function parseColor(value: string, backdrop: Rgb): Rgb {
  const trimmed = value.trim();
  if (trimmed.startsWith("#")) {
    const hex = trimmed.slice(1);
    const n = parseInt(hex, 16);
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }
  const rgba = trimmed.match(
    /^rgba?\(\s*(\d+)\s*,\s*(\d+)\s*,\s*(\d+)\s*(?:,\s*([\d.]+)\s*)?\)$/,
  );
  if (rgba) {
    const r = Number(rgba[1]);
    const g = Number(rgba[2]);
    const b = Number(rgba[3]);
    const a = rgba[4] !== undefined ? Number(rgba[4]) : 1;
    return [
      r * a + backdrop[0] * (1 - a),
      g * a + backdrop[1] * (1 - a),
      b * a + backdrop[2] * (1 - a),
    ];
  }
  throw new Error(`Unsupported colour format in app.css: ${value}`);
}

function relativeLuminance([r, g, b]: Rgb): number {
  const linear = (c: number) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
}

function contrastRatio(a: Rgb, b: Rgb): number {
  const l1 = relativeLuminance(a);
  const l2 = relativeLuminance(b);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

function extractVars(block: string): Record<string, string> {
  const vars: Record<string, string> = {};
  for (const match of block.matchAll(/--([a-z0-9-]+)\s*:\s*([^;]+);/gi)) {
    vars[`--${match[1]}`] = match[2]!.trim();
  }
  return vars;
}

async function readAppCss(): Promise<string> {
  const mod = (await import(/* @vite-ignore */ `node:${"fs"}`)) as {
    readFileSync: (file: string, encoding: string) => string;
  };
  return mod.readFileSync("src/styles/app.css", "utf8");
}

describe("WCAG AA colour contrast (I8 regression)", () => {
  const WHITE: Rgb = [255, 255, 255];

  function checkTheme(name: string, vars: Record<string, string>) {
    const bg = parseColor(vars["--bg"]!, WHITE);
    const surface = parseColor(vars["--surface"]!, bg);
    const subtle = parseColor(vars["--surface-subtle"]!, bg);

    const text = parseColor(vars["--text"]!, surface);
    const secondary = parseColor(vars["--text-secondary"]!, surface);
    const muted = parseColor(vars["--text-muted"]!, surface);
    const accent = parseColor(vars["--accent"]!, surface);
    const accentSolid = parseColor(vars["--accent-solid"]!, surface);
    const accentSolidHover = parseColor(vars["--accent-solid-hover"]!, surface);
    const accentText = parseColor(vars["--accent-text"]!, surface);
    const danger = parseColor(vars["--danger"]!, surface);
    const warning = parseColor(vars["--warning"]!, surface);
    const success = parseColor(vars["--success"]!, surface);
    const borderStrong = parseColor(vars["--border-strong"]!, surface);

    const accentSoft = parseColor(vars["--accent-soft"]!, surface);
    const dangerSoft = parseColor(vars["--danger-soft"]!, surface);
    const warningSoft = parseColor(vars["--warning-soft"]!, surface);
    const successSoft = parseColor(vars["--success-soft"]!, surface);

    const textPairs: Array<[string, Rgb, Rgb, number]> = [
      ["text on bg", text, bg, 4.5],
      ["text on surface", text, surface, 4.5],
      ["text on subtle", text, subtle, 4.5],
      ["secondary on bg", secondary, bg, 4.5],
      ["secondary on surface", secondary, surface, 4.5],
      ["secondary on subtle", secondary, subtle, 4.5],
      ["muted on bg", muted, bg, 4.5],
      ["muted on surface", muted, surface, 4.5],
      ["muted on subtle", muted, subtle, 4.5],
      ["white on accent-solid", WHITE, accentSolid, 4.5],
      ["white on accent-solid-hover", WHITE, accentSolidHover, 4.5],
      ["accent-text on accent-soft", accentText, accentSoft, 4.5],
      ["accent-text on surface", accentText, surface, 4.5],
      ["danger on danger-soft", danger, dangerSoft, 4.5],
      ["danger on bg", danger, bg, 4.5],
      ["warning on warning-soft", warning, warningSoft, 4.5],
      ["secondary on warning-soft", secondary, warningSoft, 4.5],
      ["warning on bg", warning, bg, 4.5],
      ["warning on surface", warning, surface, 4.5],
      ["success on success-soft", success, successSoft, 4.5],
      ["success on bg", success, bg, 4.5],
      ["danger on surface", danger, surface, 4.5],
      ["success on surface", success, surface, 4.5],
      ["text on warning-soft", text, warningSoft, 4.5],
      ["text on danger-soft", text, dangerSoft, 4.5],
      ["secondary on danger-soft", secondary, dangerSoft, 4.5],
      ["warning on subtle", warning, subtle, 4.5],
      ["accent-solid fill on bar track (UI)", accentSolid, subtle, 3.0],
      ["warning fill on bar track (UI)", warning, subtle, 3.0],
      ["danger fill on bar track (UI)", danger, subtle, 3.0],
      ["text warning mark on bar track (UI)", text, subtle, 3.0],
      // The warning mark is a dark core with a surface-coloured edge: the edge must stand out
      // from every fill colour the bar can have, and the core from the edge.
      ["mark edge (surface) on accent fill (UI)", surface, accentSolid, 3.0],
      ["mark edge (surface) on warning fill (UI)", surface, warning, 3.0],
      ["mark edge (surface) on danger fill (UI)", surface, danger, 3.0],
      ["mark core (text) on its edge (surface) (UI)", text, surface, 3.0],
      ["accent icon/ring on surface (UI)", accent, surface, 3.0],
      ["border-strong on surface (UI)", borderStrong, surface, 3.0],
    ];

    for (const [label, fg, backdrop, min] of textPairs) {
      const ratio = contrastRatio(fg, backdrop);
      expect(
        ratio,
        `${name} theme: ${label} contrast ${ratio.toFixed(2)}:1 < ${min}:1`,
      ).toBeGreaterThanOrEqual(min);
    }
  }

  it("meets WCAG AA for all light-theme pairs", async () => {
    const css = await readAppCss();
    const darkStart = css.indexOf("@media (prefers-color-scheme: dark)");
    const lightVars = extractVars(css.slice(0, darkStart));
    checkTheme("light", lightVars);
  });

  it("meets WCAG AA for all dark-theme pairs", async () => {
    const css = await readAppCss();
    const darkStart = css.indexOf("@media (prefers-color-scheme: dark)");
    const lightVars = extractVars(css.slice(0, darkStart));
    const darkVars = { ...lightVars, ...extractVars(css.slice(darkStart)) };
    checkTheme("dark", darkVars);
  });
});
