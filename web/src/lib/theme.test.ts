import { afterEach, describe, expect, it, vi } from "vitest";
import { ALPINE_PAGE, applyTheme, DESIGN_KEY, setDesign, setTheme, storedTheme, THEME_KEY, THEME_PAGE } from "./theme";

const root = document.documentElement;

afterEach(() => {
  window.localStorage.clear();
  root.removeAttribute("data-theme");
  root.removeAttribute("data-design");
  document.head.querySelectorAll('meta[name="theme-color"]').forEach((meta) => meta.remove());
  vi.restoreAllMocks();
});

async function readText(filePath: string): Promise<string> {
  const fs = (await import(/* @vite-ignore */ `node:${"fs"}`)) as {
    readFileSync: (file: string, encoding: string) => string;
  };
  return fs.readFileSync(filePath, "utf8");
}

/** The two theme-color metas of index.html. */
function addThemeColorMetas(): [HTMLMetaElement, HTMLMetaElement] {
  const make = (scheme: string, content: string) => {
    const meta = document.createElement("meta");
    meta.name = "theme-color";
    meta.media = `(prefers-color-scheme: ${scheme})`;
    meta.content = content;
    document.head.append(meta);
    return meta;
  };
  return [make("light", THEME_PAGE.light), make("dark", THEME_PAGE.dark)];
}

/** Runs public/theme-boot.js as the browser would, before the app. */
async function runBootScript(): Promise<void> {
  const source = await readText("public/theme-boot.js");
  new Function(source)();
}

describe("theme", () => {
  it("follows the system when nothing, or something unknown, is stored", () => {
    expect(storedTheme()).toBe("system");
    window.localStorage.setItem(THEME_KEY, "blue");
    expect(storedTheme()).toBe("system");
  });

  it("keeps Dark and Light in this browser and sets data-theme on <html>", () => {
    setTheme("light");
    expect(window.localStorage.getItem(THEME_KEY)).toBe("light");
    expect(root.getAttribute("data-theme")).toBe("light");
    expect(storedTheme()).toBe("light");

    setTheme("dark");
    expect(root.getAttribute("data-theme")).toBe("dark");
    expect(storedTheme()).toBe("dark");
  });

  it("System removes the stored choice and the attribute", () => {
    setTheme("dark");
    setTheme("system");
    expect(window.localStorage.getItem(THEME_KEY)).toBeNull();
    expect(root.hasAttribute("data-theme")).toBe(false);
  });

  it("applies the stored choice as soon as the module is loaded", async () => {
    window.localStorage.setItem(THEME_KEY, "light");
    vi.resetModules();
    await import("./theme");
    expect(root.getAttribute("data-theme")).toBe("light");
  });

  it("still applies a choice when storage cannot be used", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    setTheme("dark");
    expect(root.getAttribute("data-theme")).toBe("dark");
    applyTheme("system");
    expect(root.hasAttribute("data-theme")).toBe(false);
  });

  it("sets the browser's bar to the page colour of the theme in force", () => {
    const [lightMeta, darkMeta] = addThemeColorMetas();
    setTheme("dark");
    expect([lightMeta.content, darkMeta.content]).toEqual([THEME_PAGE.dark, THEME_PAGE.dark]);
    setTheme("light");
    expect([lightMeta.content, darkMeta.content]).toEqual([THEME_PAGE.light, THEME_PAGE.light]);
    setTheme("system");
    expect([lightMeta.content, darkMeta.content]).toEqual([THEME_PAGE.light, THEME_PAGE.dark]);
  });
});

describe("theme-boot.js (before the first paint)", () => {
  it("uses the same key and page colours as the theme module and the design tokens", async () => {
    const boot = await readText("public/theme-boot.js");
    const tokens = await readText("../design/tokens.css");
    expect(boot).toContain(`var KEY = "${THEME_KEY}";`);
    expect(boot).toContain(`var PAGE = { dark: "${THEME_PAGE.dark}", light: "${THEME_PAGE.light}" };`);
    const lightStart = tokens.indexOf("@media (prefers-color-scheme: light)");
    expect(tokens.slice(0, lightStart)).toContain(`--working-page: ${THEME_PAGE.dark};`);
    expect(tokens.slice(lightStart)).toContain(`--working-page: ${THEME_PAGE.light};`);
  });

  it("paints Alpine in system mode and updates the browser colour when switching back", async () => {
    const [light, dark] = addThemeColorMetas();
    localStorage.setItem(DESIGN_KEY, "alpine");
    await runBootScript();
    expect(root.dataset.design).toBe("alpine");
    expect([light.content, dark.content]).toEqual([ALPINE_PAGE.light, ALPINE_PAGE.dark]);
    setTheme("dark");
    expect([light.content, dark.content]).toEqual([ALPINE_PAGE.dark, ALPINE_PAGE.dark]);
    setDesign("classic");
    expect([light.content, dark.content]).toEqual([THEME_PAGE.dark, THEME_PAGE.dark]);
  });

  it("is a plain script in <head>, before the stylesheet and the app", async () => {
    const html = await readText("index.html");
    const tag = '<script src="/theme-boot.js"></script>';
    expect(html).toContain(tag);
    expect(html.indexOf(tag)).toBeLessThan(html.indexOf("</head>"));
    expect(html.indexOf(tag)).toBeLessThan(html.indexOf('<script type="module"'));
    expect(html.indexOf(tag)).toBeGreaterThan(html.lastIndexOf('name="theme-color"'));
  });

  it("applies the stored choice and the bar colour", async () => {
    const [lightMeta, darkMeta] = addThemeColorMetas();
    window.localStorage.setItem(THEME_KEY, "dark");
    await runBootScript();
    expect(root.getAttribute("data-theme")).toBe("dark");
    expect([lightMeta.content, darkMeta.content]).toEqual([THEME_PAGE.dark, THEME_PAGE.dark]);
  });

  it("leaves the system's theme when nothing valid is stored or storage fails", async () => {
    window.localStorage.setItem(THEME_KEY, "blue");
    await runBootScript();
    expect(root.hasAttribute("data-theme")).toBe(false);

    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    await runBootScript();
    expect(root.hasAttribute("data-theme")).toBe(false);
  });
});
