import { expect, test } from "@playwright/test";
import { startZeroheadServer, type RunningServer } from "./server";
import { DARK_PAGES, LIGHT_PAGES, ensureScreenshotDirs } from "./helpers";

// The page colours of @zerohead/design/tokens.css, in any of the agents' states.
const DARK_PAGE = DARK_PAGES;
const LIGHT_PAGE = LIGHT_PAGES;

let server: RunningServer;

test.beforeAll(async () => {
  server = await startZeroheadServer();
});

test.afterAll(async () => {
  await server?.stop();
  server?.cleanup();
});

for (const [stored, system, expected, barColour] of [
  ["dark", "light", DARK_PAGE, "#191917"],
  ["light", "dark", LIGHT_PAGE, "#f3f1ec"],
] as const) {
  test(`${stored} picked on a ${system} system is painted before the app's bundle runs`, async ({
    browser,
  }) => {
    const context = await browser.newContext({ colorScheme: system, serviceWorkers: "block" });
    await context.addInitScript((choice) => {
      window.localStorage.setItem("zerohead.theme", choice);
    }, stored);
    const page = await context.newPage();

    // Hold the app's bundle back until the page has been read.
    let release: () => void = () => {};
    const released = new Promise<void>((resolve) => (release = resolve));
    let bundleRequested = false;
    await page.route(/\/assets\/index-[^/]+\.js$/, async (route) => {
      bundleRequested = true;
      await released;
      await route.continue();
    });

    try {
      await page.goto(`${server.baseUrl}/pair`, { waitUntil: "commit" });
      // The stylesheet has loaded (the page has a background), and the app has not run.
      await page.waitForFunction(
        () =>
          document.body !== null &&
          getComputedStyle(document.body).backgroundColor !== "rgba(0, 0, 0, 0)",
      );
      const before = await page.evaluate(() => ({
        background: getComputedStyle(document.body).backgroundColor,
        theme: document.documentElement.getAttribute("data-theme"),
        rootChildren: document.getElementById("root")?.childElementCount ?? -1,
        bar: Array.from(document.querySelectorAll('meta[name="theme-color"]')).map((m) =>
          m.getAttribute("content"),
        ),
      }));
      expect(bundleRequested, "the bundle was requested and is held back").toBe(true);
      expect(before.rootChildren, "the app has not rendered yet").toBe(0);
      expect(before.theme).toBe(stored);
      expect(before.background).toMatch(expected);
      expect(before.bar).toEqual([barColour, barColour]);
    } finally {
      release();
      await context.close();
    }
  });
}

test("a theme picked in Settings wins over the system's, both ways", async ({ browser }) => {
  const context = await browser.newContext({ colorScheme: "dark" });
  const page = await context.newPage();
  try {
    await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
    await page.getByLabel("Company name").fill("Theme Co");
    await page.getByRole("button", { name: "Create company" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();
    await expect(page.locator("body")).toHaveCSS("background-color", DARK_PAGE);

    await page.goto(`${server.baseUrl}/settings`);
    const toggle = async (name: string) => {
      await page.getByRole("button", { name }).click();
      await page.waitForFunction(() => !document.documentElement.hasAttribute("data-appearance-reveal"));
    };
    await page.getByRole("button", { name: "Use light theme" }).click();
    // Inspect the actual mask on the new page, including the intermediate frame.
    const reveal = await page.waitForFunction(() => {
      const animation = document.getAnimations().find(({ effect }) =>
        effect instanceof KeyframeEffect && effect.pseudoElement === "::view-transition-new(root)"
        && String(effect.getKeyframes()[0]?.clipPath).startsWith("path("),
      );
      if (!animation) return null;
      animation.pause();
      animation.currentTime = 130;
      return animation;
    }, undefined, { timeout: 3000 });
    ensureScreenshotDirs();
    await page.screenshot({ path: "e2e/screenshots/theme-reveal.png" });
    await reveal.evaluate((animation) => animation.play());
    await page.waitForFunction(() => !document.documentElement.hasAttribute("data-appearance-reveal"));
    await expect(page.locator("body")).toHaveCSS("background-color", LIGHT_PAGE);
    await page.reload();
    await expect(page.locator("body")).toHaveCSS("background-color", LIGHT_PAGE);
    await expect(page.getByRole("button", { name: "Use dark theme" })).toBeVisible();

    await page.emulateMedia({ colorScheme: "light" });
    await toggle("Use dark theme");
    await expect(page.locator("body")).toHaveCSS("background-color", DARK_PAGE);
    await page.reload();
    await expect(page.locator("body")).toHaveCSS("background-color", DARK_PAGE);

    // Both preferences survive reload. Classic returns to the same mode.
    await toggle("Switch to Alpine");
    await expect(page.locator("body")).toHaveCSS("background-color", "rgb(19, 36, 34)");
    await page.reload();
    await expect(page.getByRole("button", { name: "Switch to Classic" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Use light theme" })).toBeVisible();
    await page.getByRole("checkbox", { name: "Follow system" }).click();
    await page.waitForFunction(() => !document.documentElement.hasAttribute("data-appearance-reveal"));
    await expect(page.locator("body")).toHaveCSS("background-color", "rgb(246, 248, 243)");
    await toggle("Switch to Classic");
    await expect(page.locator("body")).toHaveCSS("background-color", LIGHT_PAGE);
    await page.emulateMedia({ colorScheme: "dark" });
    await expect(page.locator("body")).toHaveCSS("background-color", DARK_PAGE);
  } finally {
    await context.close();
  }
});
