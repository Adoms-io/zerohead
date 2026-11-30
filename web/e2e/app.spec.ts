import fs from "node:fs";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import {
  FAKE_AGENT_BIN,
  WEB_DIR,
  startZeroheadServer,
  type RunningServer,
} from "./server";

const LOCAL_SCREENSHOT_DIR = path.join(WEB_DIR, "e2e", "screenshots");
// Optional second folder every screenshot is also copied to.
const SHARED_SCREENSHOT_DIR = process.env.ZEROHEAD_E2E_SCREENSHOT_COPY_DIR;

function ensureScreenshotDirs(): void {
  fs.mkdirSync(LOCAL_SCREENSHOT_DIR, { recursive: true });
  if (!SHARED_SCREENSHOT_DIR) return;
  try {
    fs.mkdirSync(SHARED_SCREENSHOT_DIR, { recursive: true });
  } catch {
    // Only copy to shared dir if accessible
  }
}

async function saveScreenshot(page: Page, filename: string): Promise<void> {
  const localPath = path.join(LOCAL_SCREENSHOT_DIR, filename);
  await page.screenshot({ path: localPath, fullPage: true, animations: "disabled" });
  try {
    if (SHARED_SCREENSHOT_DIR && fs.existsSync(SHARED_SCREENSHOT_DIR)) {
      fs.copyFileSync(localPath, path.join(SHARED_SCREENSHOT_DIR, filename));
    }
  } catch {
    // Ignore copy failures if outside worktree is read-only
  }
}

async function assertScreenLayout(
  page: Page,
  screenName: string,
  viewport: { width: number; height: number; isPhone: boolean },
): Promise<void> {
  // Check bottom nav vs desktop sidebar visibility
  const bottomNav = page.locator('nav[aria-label="Primary navigation"]');
  const desktopNav = page.locator('nav[aria-label="Main navigation"]');
  if (viewport.isPhone) {
    await expect(bottomNav, `${screenName}: bottom nav visible on phone`).toBeVisible();
    await expect(desktopNav, `${screenName}: sidebar hidden on phone`).toBeHidden();
  } else {
    await expect(desktopNav, `${screenName}: sidebar visible on desktop`).toBeVisible();
    await expect(bottomNav, `${screenName}: bottom nav hidden on desktop`).toBeHidden();
  }

  // Check horizontal overflow, element widths, and input font size >= 16px
  const audit = await page.evaluate(() => {
    const vw = window.innerWidth;
    const scrollWidth = document.documentElement.scrollWidth;
    const bodyScrollWidth = document.body.scrollWidth;

    const offenders: Array<{ tag: string; text: string; right: number; width: number }> = [];
    const smallInputs: Array<{ tag: string; id: string; fontSize: number }> = [];

    for (const el of Array.from(document.querySelectorAll("*"))) {
      const htmlEl = el as HTMLElement;
      const style = window.getComputedStyle(htmlEl);
      if (
        style.display === "none" ||
        style.visibility === "hidden" ||
        style.opacity === "0" ||
        htmlEl.classList.contains("sr-only")
      ) {
        continue;
      }

      const rect = htmlEl.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;

      if (rect.right > vw + 2 || rect.width > vw + 2) {
        // Ignore elements inside intentionally scrollable overflow-x containers
        let parent = htmlEl.parentElement;
        let insideScrollX = false;
        while (parent) {
          const ps = window.getComputedStyle(parent);
          if (ps.overflowX === "auto" || ps.overflowX === "scroll" || ps.overflowX === "hidden") {
            insideScrollX = true;
            break;
          }
          parent = parent.parentElement;
        }
        if (!insideScrollX) {
          offenders.push({
            tag: htmlEl.tagName.toLowerCase(),
            text: (htmlEl.innerText || "").slice(0, 40),
            right: Math.round(rect.right),
            width: Math.round(rect.width),
          });
        }
      }

      const tag = htmlEl.tagName.toLowerCase();
      if (tag === "input" || tag === "select" || tag === "textarea") {
        const inputEl = htmlEl as HTMLInputElement;
        if (inputEl.type === "checkbox" || inputEl.type === "radio" || inputEl.type === "hidden") {
          continue;
        }
        const fontSize = parseFloat(style.fontSize);
        if (fontSize < 16) {
          smallInputs.push({ tag, id: htmlEl.id || htmlEl.getAttribute("name") || "", fontSize });
        }
      }
    }

    return {
      vw,
      scrollWidth,
      bodyScrollWidth,
      offenders: offenders.slice(0, 5),
      smallInputs,
    };
  });

  expect(
    audit.scrollWidth,
    `${screenName}: horizontal scroll (scrollWidth=${audit.scrollWidth} > vw=${audit.vw})`,
  ).toBeLessThanOrEqual(audit.vw);
  expect(
    audit.bodyScrollWidth,
    `${screenName}: body horizontal scroll (bodyScrollWidth=${audit.bodyScrollWidth} > vw=${audit.vw})`,
  ).toBeLessThanOrEqual(audit.vw);
  expect(
    audit.offenders,
    `${screenName}: elements wider than viewport: ${JSON.stringify(audit.offenders)}`,
  ).toEqual([]);
  expect(
    audit.smallInputs,
    `${screenName}: inputs below 16px (triggers iOS zoom): ${JSON.stringify(audit.smallInputs)}`,
  ).toEqual([]);
}

const VIEWPORTS = [
  { name: "phone", width: 360, height: 740, isPhone: true },
  { name: "desktop", width: 1280, height: 800, isPhone: false },
] as const;

for (const vp of VIEWPORTS) {
  test(`full core loop and real-browser audit at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      serviceWorkers: "allow",
    });
    const page = await context.newPage();

    const consoleErrors: string[] = [];
    const failedRequests: string[] = [];
    let allowNetworkErrors = false;

    page.on("console", (msg) => {
      if (msg.type() === "error" && !allowNetworkErrors) {
        consoleErrors.push(msg.text());
      }
    });
    page.on("pageerror", (err) => {
      if (!allowNetworkErrors) {
        consoleErrors.push(`pageerror: ${err.message}`);
      }
    });
    page.on("requestfailed", (req) => {
      if (!allowNetworkErrors) {
        failedRequests.push(`${req.method()} ${req.url()} (${req.failure()?.errorText ?? "failed"})`);
      }
    });
    page.on("response", (res) => {
      if (!allowNetworkErrors && res.status() >= 400) {
        failedRequests.push(`${res.status()} ${res.url()}`);
      }
    });

    try {
      server = await startZeroheadServer();

      // 1. Open /pair#code=… and verify auto-pairing strips the code and lands on FirstCompanyPage
      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await expect(page.getByText("Create your first company")).toBeVisible();
      expect(page.url()).not.toContain(server.pairingCode);

      // Verify manifest, theme-color metas & icons load with 200
      const manifestCheck = await page.evaluate(async () => {
        const link = document.querySelector<HTMLLinkElement>('link[rel="manifest"]');
        if (!link) return { ok: false, reason: "missing manifest link" };
        const res = await fetch(link.href);
        if (!res.ok) return { ok: false, reason: `manifest status ${res.status}` };
        const json = (await res.json()) as {
          name?: string;
          display?: string;
          theme_color?: string;
          icons?: Array<{ src: string }>;
        };
        const lightThemeMeta = document
          .querySelector<HTMLMetaElement>(
            'meta[name="theme-color"][media="(prefers-color-scheme: light)"]',
          )
          ?.getAttribute("content");
        const darkThemeMeta = document
          .querySelector<HTMLMetaElement>(
            'meta[name="theme-color"][media="(prefers-color-scheme: dark)"]',
          )
          ?.getAttribute("content");
        const iconStatuses: Array<{ src: string; status: number }> = [];
        for (const icon of json.icons ?? []) {
          const iconUrl = new URL(icon.src, link.href).toString();
          const iconRes = await fetch(iconUrl);
          iconStatuses.push({ src: icon.src, status: iconRes.status });
        }
        return {
          ok: true,
          name: json.name,
          display: json.display,
          themeColor: json.theme_color,
          lightThemeMeta,
          darkThemeMeta,
          iconStatuses,
        };
      });
      expect(manifestCheck.ok).toBe(true);
      expect(manifestCheck.name).toBe("zerohead");
      expect(manifestCheck.display).toBe("standalone");
      expect(manifestCheck.themeColor).toBe("#191917");
      expect(manifestCheck.lightThemeMeta).toBe("#f3f1ec");
      expect(manifestCheck.darkThemeMeta).toBe("#191917");
      expect(manifestCheck.iconStatuses?.length).toBeGreaterThanOrEqual(3);
      for (const icon of manifestCheck.iconStatuses ?? []) {
        expect(icon.status, `manifest icon ${icon.src}`).toBe(200);
      }

      // Verify service worker registers
      const swRegistered = await page.evaluate(async () => {
        if (!("serviceWorker" in navigator)) return false;
        const reg = await navigator.serviceWorker.ready;
        return Boolean(reg.active);
      });
      expect(swRegistered).toBe(true);

      // 2. Create the first company
      await page.getByLabel("Company name").fill("Acme Robotics");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { name: "Tasks", exact: true })).toBeVisible();

      // Verify Radix DropdownMenu -> Sheet handoff in CompanySwitcher does not leave body pointer-events blocked
      const switcherScope = vp.isPhone ? page.locator("header") : page.locator("aside");
      await switcherScope.getByRole("button", { name: "Switch company" }).click();
      await page.getByRole("menuitem", { name: "Rename company" }).click();
      await expect(page.getByRole("heading", { name: "Rename company", exact: true })).toBeVisible();
      await page.getByRole("button", { name: "Cancel" }).click();
      await expect(page.getByRole("heading", { name: "Rename company", exact: true })).toBeHidden();
      const bodyPointerEvents = await page.evaluate(
        () => window.getComputedStyle(document.body).pointerEvents,
      );
      expect(bodyPointerEvents).not.toBe("none");

      // 3. Create a project
      if (vp.isPhone) {
        await page.locator('nav[aria-label="Primary navigation"]').getByRole("link", { name: "Projects" }).click();
      } else {
        await page.locator('nav[aria-label="Main navigation"]').getByRole("link", { name: "Projects" }).click();
      }
      await expect(page.getByRole("heading", { name: "Projects", exact: true })).toBeVisible();
      await page.getByRole("button", { name: "New project" }).click();
      await page.getByLabel("Name").fill("Core Platform");
      await page.getByLabel("Working folder").fill(server.projectDir);
      await page.getByRole("button", { name: "Create project" }).click();
      await expect(page.getByText("Core Platform")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-projects`, vp);
      await saveScreenshot(page, `${vp.name}-projects-light.png`);

      // 4. Create an agent using the built fake agent binary
      if (vp.isPhone) {
        await page.locator('nav[aria-label="Primary navigation"]').getByRole("link", { name: "Agents" }).click();
      } else {
        await page.locator('nav[aria-label="Main navigation"]').getByRole("link", { name: "Agents" }).click();
      }
      await expect(page.getByRole("heading", { name: "Agents", exact: true })).toBeVisible();
      await page.getByRole("button", { name: "New agent" }).click();
      await page.getByLabel("Name").fill("Ada");
      await page.getByLabel("Title").fill("Staff Engineer");
      await page.getByLabel("Adapter").selectOption("claude_code");
      await page.getByLabel("Command", { exact: true }).fill(FAKE_AGENT_BIN);
      await page.getByLabel("Instructions").fill("Ship clean, well-tested changes.");
      await page.getByRole("button", { name: "Create agent" }).click();
      await expect(page.getByRole("link", { name: /Ada/ })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agents`, vp);
      await saveScreenshot(page, `${vp.name}-agents-light.png`);

      // 5. Create a task assigned to Ada & Core Platform, and watch the run + task complete
      if (vp.isPhone) {
        await page.locator('nav[aria-label="Primary navigation"]').getByRole("link", { name: "Tasks" }).click();
      } else {
        await page.locator('nav[aria-label="Main navigation"]').getByRole("link", { name: "Tasks" }).click();
      }
      await expect(page.getByRole("heading", { name: "Tasks", exact: true })).toBeVisible();
      await page.getByRole("button", { name: "New task" }).click();
      const taskDialog = page.getByRole("dialog");
      await taskDialog.getByLabel("Title").fill("Ship the walking skeleton");
      await taskDialog.getByLabel("Description").fill("Verify the full core loop end to end.");
      await taskDialog.getByLabel("Priority").selectOption("high");
      await taskDialog.getByLabel("Assignee", { exact: true }).selectOption({ label: "Ada — Staff Engineer" });
      await taskDialog.getByLabel("Project", { exact: true }).selectOption({ label: "Core Platform" });
      await taskDialog.getByRole("button", { name: "Create task" }).click();

      // Wait for task to reach the Done group via live events
      await expect(
        page.locator('section[aria-label="Done"]').getByText("Ship the walking skeleton"),
      ).toBeVisible({ timeout: 30_000 });

      await assertScreenLayout(page, `${vp.name}-tasks-light`, vp);
      await saveScreenshot(page, `${vp.name}-tasks-light.png`);

      // Dark theme screenshot of tasks list (verify dark surfaces settled, not mid-transition)
      await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
      await expect(page.locator("#filter-status")).toHaveCSS(
        "background-color",
        "rgb(39, 38, 35)",
      );
      await assertScreenLayout(page, `${vp.name}-tasks-dark`, vp);
      await saveScreenshot(page, `${vp.name}-tasks-dark.png`);
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
      await expect(page.locator("#filter-status")).toHaveCSS(
        "background-color",
        "rgb(252, 251, 248)",
      );

      // 6. Visit Task Detail: verify fake agent comment, post a user comment, check light + dark screenshots
      await page.getByRole("link", { name: /Ship the walking skeleton/ }).click();
      await expect(page.getByLabel("Title")).toHaveValue("Ship the walking skeleton");
      await expect(page.getByText("Done by the fake agent.")).toBeVisible();

      // Post a user comment
      await page.getByLabel("Add a comment").fill("Looks great — verified in browser.");
      await page.getByRole("button", { name: "Comment" }).click();
      await expect(page.getByText("Looks great — verified in browser.")).toBeVisible();

      // On phone, verify sticky header and sticky bottom nav stay pinned during scroll
      if (vp.isPhone) {
        await page.evaluate(() => window.scrollTo(0, 400));
        const headerTop = await page
          .locator("header")
          .evaluate((el) => Math.round(el.getBoundingClientRect().top));
        expect(headerTop, "mobile sticky header stays at top on scroll").toBe(0);
        const navBottom = await page
          .locator('nav[aria-label="Primary navigation"]')
          .evaluate((el) => Math.round(el.getBoundingClientRect().bottom));
        expect(navBottom, "mobile sticky bottom nav stays pinned to viewport bottom").toBe(vp.height);
        await page.evaluate(() => window.scrollTo(0, 0));
      }

      await assertScreenLayout(page, `${vp.name}-task-detail-light`, vp);
      await saveScreenshot(page, `${vp.name}-task-detail-light.png`);

      await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
      await expect(page.locator("#task-detail-title")).toHaveCSS(
        "background-color",
        "rgb(39, 38, 35)",
      );
      await assertScreenLayout(page, `${vp.name}-task-detail-dark`, vp);
      await saveScreenshot(page, `${vp.name}-task-detail-dark.png`);
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
      await expect(page.locator("#task-detail-title")).toHaveCSS(
        "background-color",
        "rgb(252, 251, 248)",
      );

      // 7. Visit Run Detail directly from the task's Runs card and verify streamed log
      await page.locator('a[href^="/runs/"]').first().click();
      await expect(page.getByRole("heading", { name: "Live log", exact: true })).toBeVisible();
      await expect(page.getByText(/Process started/)).toBeVisible();
      await expect(page.getByText("task_comment", { exact: true })).toBeVisible();
      await expect(page.getByText("task_comment — ok")).toBeVisible();
      await expect(page.getByText(/Run finished: succeeded/)).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-run-detail`, vp);
      await saveScreenshot(page, `${vp.name}-run-detail-light.png`);

      // 8. Visit Runs list
      if (vp.isPhone) {
        await page.locator('nav[aria-label="Primary navigation"]').getByRole("link", { name: "Runs" }).click();
      } else {
        await page.locator('nav[aria-label="Main navigation"]').getByRole("link", { name: "Runs" }).click();
      }
      await expect(page.getByRole("heading", { name: "Runs", exact: true })).toBeVisible();
      await expect(page.getByText("Succeeded").first()).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-runs`, vp);
      await saveScreenshot(page, `${vp.name}-runs-light.png`);

      // 9. Visit Agent Detail
      if (vp.isPhone) {
        await page.locator('nav[aria-label="Primary navigation"]').getByRole("link", { name: "Agents" }).click();
      } else {
        await page.locator('nav[aria-label="Main navigation"]').getByRole("link", { name: "Agents" }).click();
      }
      await expect(page.getByRole("heading", { name: "Agents", exact: true })).toBeVisible();
      await page.locator('a[href^="/agents/"]').filter({ hasText: "Ada" }).first().click();
      await expect(page.getByRole("heading", { name: "Ada", exact: true })).toBeVisible();
      await expect(page.getByText("Assigned tasks (1)")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-detail`, vp);
      await saveScreenshot(page, `${vp.name}-agent-detail-light.png`);

      // 10. Visit Activity
      if (vp.isPhone) {
        await page.locator('nav[aria-label="Primary navigation"]').getByRole("link", { name: "Activity" }).click();
      } else {
        await page.locator('nav[aria-label="Main navigation"]').getByRole("link", { name: "Activity" }).click();
      }
      await expect(page.getByRole("heading", { name: "Activity", exact: true })).toBeVisible();
      await expect(page.locator("ol li").first()).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-activity`, vp);
      await saveScreenshot(page, `${vp.name}-activity-light.png`);

      // 11. Visit Settings
      if (vp.isPhone) {
        await page.getByRole("link", { name: /Open settings/i }).click();
      } else {
        await page.locator('nav[aria-label="Main navigation"]').getByRole("link", { name: "Settings" }).click();
      }
      await expect(page.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();
      await expect(page.locator("main").getByText("Connected", { exact: true })).toBeVisible();
      await expect(page.locator("main").getByText("This device").first()).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-settings`, vp);
      await saveScreenshot(page, `${vp.name}-settings-light.png`);

      // Confirm zero console errors and zero failed requests across the entire live session
      expect(consoleErrors, `console errors: ${consoleErrors.join("; ")}`).toEqual([]);
      expect(failedRequests, `failed requests: ${failedRequests.join("; ")}`).toEqual([]);

      // 11b. Exercise the live PWA update prompt in Chromium (M11):
      // Reload once so the active SW controls the page, mutate the real served sw.js
      // on disk, call registration.update(), assert the update banner appears, click
      // Reload, and verify SKIP_WAITING -> controllerchange reloads cleanly.
      await page.reload();
      await expect(
        page.getByRole("heading", { name: "Settings", exact: true }),
      ).toBeVisible({ timeout: 15_000 });
      const isControlled = await page.evaluate(
        () => Boolean(navigator.serviceWorker.controller),
      );
      expect(isControlled).toBe(true);

      const swPath = path.join(server.webDir, "sw.js");
      fs.appendFileSync(swPath, "\n// e2e-pwa-update-check\n");

      await page.evaluate(async () => {
        const reg = await navigator.serviceWorker.ready;
        await reg.update();
      });

      await expect(
        page.getByText("A new version of zerohead is ready."),
      ).toBeVisible({ timeout: 15_000 });

      const reloaded = page.waitForEvent("load", { timeout: 15_000 });
      await page.getByRole("button", { name: "Reload" }).click();
      await reloaded;

      await expect(
        page.getByRole("heading", { name: "Settings", exact: true }),
      ).toBeVisible({ timeout: 15_000 });
      await expect(
        page.getByText("A new version of zerohead is ready."),
      ).toBeHidden();

      // 12. Stop the server and verify the shell stays mounted with disconnected/reconnecting state
      allowNetworkErrors = true;
      await server.stop();

      await expect(
        page.getByRole("status").filter({ hasText: /Connection lost|Reconnecting|Disconnected/i }).first(),
      ).toBeVisible({ timeout: 15_000 });
      await expect(page.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-disconnected`, vp);
      await saveScreenshot(page, `${vp.name}-disconnected-light.png`);

      // Also verify the service worker serves the shell offline on a reload
      await page.reload();
      await expect(
        page.getByText(/Cannot reach the zerohead server|Connecting to zerohead/i).first(),
      ).toBeVisible({ timeout: 15_000 });
    } finally {
      await context.close();
      if (server) {
        await server.stop();
        server.cleanup();
      }
    }
  });

  test(`company memory flow and security audit at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      serviceWorkers: "allow",
    });
    const page = await context.newPage();
    let otherContext: Awaited<ReturnType<typeof browser.newContext>> | null = null;

    const consoleErrors: string[] = [];
    const failedRequests: string[] = [];
    const externalRequests: string[] = [];
    let allowedHost: string | null = null;

    page.on("console", (msg) => {
      if (msg.type() === "error") {
        consoleErrors.push(msg.text());
      }
    });
    page.on("pageerror", (err) => {
      consoleErrors.push(`pageerror: ${err.message}`);
    });
    page.on("request", (req) => {
      if (!allowedHost) return;
      try {
        const parsed = new URL(req.url());
        if (
          parsed.protocol === "http:" ||
          parsed.protocol === "https:" ||
          parsed.protocol === "ws:" ||
          parsed.protocol === "wss:"
        ) {
          if (parsed.host !== allowedHost) {
            externalRequests.push(`${req.method()} ${req.url()}`);
          }
        }
      } catch {
        // Ignore non-URL schemes
      }
    });
    page.on("requestfailed", (req) => {
      failedRequests.push(
        `${req.method()} ${req.url()} (${req.failure()?.errorText ?? "failed"})`,
      );
    });
    page.on("response", (res) => {
      if (res.status() >= 400) {
        failedRequests.push(`${res.status()} ${res.url()}`);
      }
    });

    const navLocator = () =>
      vp.isPhone
        ? page.locator('nav[aria-label="Primary navigation"]')
        : page.locator('nav[aria-label="Main navigation"]');

    try {
      server = await startZeroheadServer({ fakeScenario: "write_memory" });
      allowedHost = new URL(server.baseUrl).host;

      // Pair and create company + project
      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await expect(page.getByText("Create your first company")).toBeVisible();
      await page.getByLabel("Company name").fill("Memory Labs");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { name: "Tasks", exact: true })).toBeVisible();

      // Create a second company so company-switching guard can be exercised later,
      // then switch back to Memory Labs.
      const companySwitcherButton = () =>
        page.locator('button[aria-label="Switch company"]:visible').first();
      await companySwitcherButton().click();
      await page.getByRole("menuitem", { name: "New company" }).click();
      await page.getByLabel("Company name").fill("Side Venture");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(companySwitcherButton()).toContainText("Side Venture");
      await companySwitcherButton().click();
      await page.getByRole("menuitem", { name: "Memory Labs" }).click();
      await expect(companySwitcherButton()).toContainText("Memory Labs");

      await navLocator().getByRole("link", { name: "Projects" }).click();
      await expect(page.getByRole("heading", { name: "Projects", exact: true })).toBeVisible();
      await page.getByRole("button", { name: "New project" }).click();
      await page.getByLabel("Name").fill("Core Repo");
      await page.getByLabel("Working folder").fill(server.projectDir);
      await page.getByRole("button", { name: "Create project" }).click();
      await expect(page.getByText("Core Repo")).toBeVisible();

      // 1. Owner writes a page, edits it, finds it by search, and sees both changes in the feed
      await navLocator().getByRole("link", { name: /Memory/ }).click();
      await expect(page.getByText("Company memory is empty")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-memory-empty`, vp);

      await page.getByRole("button", { name: "Write the first page" }).click();
      await expect(
        page.getByRole("heading", { name: "New memory page", exact: true }),
      ).toBeVisible();
      await page.getByLabel("Folder").selectOption("decisions");
      await page.getByLabel("File name").fill("database");
      await page
        .getByLabel("Markdown content")
        .fill(
          [
            "# Database Choice",
            "",
            "We use SQLite per company for clean isolation.",
            "",
            "![Architecture diagram](https://external-tracker.invalid/pixel.png)",
            "",
            "[Unsafe action](javascript:alert(1))",
            "",
            "<script>window.__xss = 1;</script>",
          ].join("\n"),
        );
      await page.getByLabel("Change note (optional)").fill("Document SQLite decision");
      await page.getByRole("button", { name: "Create page" }).click();

      // Verify rendered page and security guarantees (zero <img>, zero <script>, safe link)
      await expect(
        page.getByRole("heading", { name: "Database Choice", exact: true }).first(),
      ).toBeVisible();
      await expect(page.getByText("decisions/database.md")).toBeVisible();
      expect(await page.locator("main img").count()).toBe(0);
      expect(await page.locator("main script").count()).toBe(0);
      const imgAsLink = page.getByRole("link", { name: "Architecture diagram" });
      await expect(imgAsLink).toHaveAttribute(
        "href",
        "https://external-tracker.invalid/pixel.png",
      );
      await expect(imgAsLink).toHaveAttribute("target", "_blank");
      await expect(imgAsLink).toHaveAttribute("rel", "noopener noreferrer");
      expect(await page.getByRole("link", { name: "Unsafe action" }).count()).toBe(0);
      await expect(page.getByText("Unsafe action")).toBeVisible();

      // Edit the page, exercise leave guard (nav, browser Back, company switch),
      // then exercise edit conflict with a second device, load new version, and save.
      await page.getByRole("button", { name: "Edit" }).click();
      const editorArea = page.getByLabel("Markdown content");
      await expect(editorArea).toBeVisible();
      const unsavedDraft = [
        "# Database Choice",
        "",
        "We use SQLite per company for clean isolation.",
        "",
        "Owner draft text that must not be lost.",
        "",
        "![Architecture diagram](https://external-tracker.invalid/pixel.png)",
      ].join("\n");
      await editorArea.fill(unsavedDraft);
      await page.getByLabel("Change note (optional)").fill("Owner draft note");
      await page.evaluate(() => window.scrollTo(0, 0));
      await assertScreenLayout(page, `${vp.name}-memory-editor`, vp);
      await saveScreenshot(page, `${vp.name}-memory-editor-light.png`);

      // Leave guard 1: tapping another section in bottom bar (phone) / sidebar (desktop) asks first
      await navLocator().getByRole("link", { name: "Tasks" }).click();
      const leaveDialog = page.getByRole("dialog");
      await expect(
        leaveDialog.getByRole("heading", { name: "Discard unsaved changes?" }),
      ).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-memory-leave-prompt`, vp);
      await saveScreenshot(page, `${vp.name}-memory-leave-prompt-light.png`);
      await leaveDialog.getByRole("button", { name: "Keep editing" }).click();
      await expect(leaveDialog).toBeHidden();
      await expect(editorArea).toHaveValue(unsavedDraft);

      // Leave guard 2: browser Back asks first and "Keep editing" keeps the text
      await page.goBack();
      const backDialog = page.getByRole("dialog");
      await expect(
        backDialog.getByRole("heading", { name: "Discard unsaved changes?" }),
      ).toBeVisible();
      await backDialog.getByRole("button", { name: "Keep editing" }).click();
      await expect(backDialog).toBeHidden();
      await expect(editorArea).toHaveValue(unsavedDraft);

      // Leave guard 3: switching company asks first and "Keep editing" keeps company + text
      await companySwitcherButton().click();
      await page.getByRole("menuitem", { name: "Side Venture" }).click();
      const switchDialog = page.getByRole("dialog");
      await expect(
        switchDialog.getByRole("heading", { name: "Discard unsaved changes?" }),
      ).toBeVisible();
      await switchDialog.getByRole("button", { name: "Keep editing" }).click();
      await expect(switchDialog).toBeHidden();
      await expect(companySwitcherButton()).toContainText("Memory Labs");
      await expect(editorArea).toHaveValue(unsavedDraft);

      // Conflict flow: a second browser context acting as another device updates this page
      const authStorage = await page.evaluate(() => ({
        token: window.localStorage.getItem("zerohead.device_token"),
        companyId: window.localStorage.getItem("zerohead.active_company_id"),
      }));
      otherContext = await browser.newContext({
        viewport: { width: 1280, height: 800 },
        colorScheme: "light",
        serviceWorkers: "block",
      });
      const otherPage = await otherContext.newPage();
      await otherPage.addInitScript((saved) => {
        if (saved.token) window.localStorage.setItem("zerohead.device_token", saved.token);
        if (saved.companyId) {
          window.localStorage.setItem("zerohead.active_company_id", saved.companyId);
        }
      }, authStorage);
      await otherPage.goto(`${server.baseUrl}/memory/page/decisions/database.md`);
      await expect(
        otherPage.getByRole("heading", { name: "Database Choice", exact: true }).first(),
      ).toBeVisible();
      await otherPage.getByRole("button", { name: "Edit" }).click();
      const remoteUpdatedContent = [
        "# Database Choice",
        "",
        "We use SQLite per company for clean isolation.",
        "",
        "Backup schedule: nightly encrypted [snapshots](https://example.com/backups).",
        "",
        "![Architecture diagram](https://external-tracker.invalid/pixel.png)",
      ].join("\n");
      await otherPage.getByLabel("Markdown content").fill(remoteUpdatedContent);
      await otherPage.getByLabel("Change note (optional)").fill("Remote backup schedule");
      await otherPage.getByRole("button", { name: "Save page" }).click();
      await expect(otherPage.getByText("Page saved.")).toBeVisible();
      await otherContext.close();
      otherContext = null;

      // Owner sees conflict notice without losing draft; dismissing with "Keep editing"
      // and pressing "Save page" hits server base_revision conflict and re-shows the notice.
      const conflictNotice = page.getByTestId("memory-edit-conflict");
      await expect(conflictNotice).toBeVisible();
      await expect(editorArea).toHaveValue(unsavedDraft);
      await page.evaluate(() => window.scrollTo(0, 0));
      await assertScreenLayout(page, `${vp.name}-memory-conflict`, vp);
      await saveScreenshot(page, `${vp.name}-memory-conflict-light.png`);

      await conflictNotice.getByRole("button", { name: "Keep editing" }).click();
      await expect(conflictNotice).toBeHidden();
      await page.getByRole("button", { name: "Save page" }).click();
      await expect(conflictNotice).toBeVisible();
      await expect(editorArea).toHaveValue(unsavedDraft);

      // Load the new version (with confirmation), then edit and save cleanly
      const loadNewBtn = conflictNotice.getByRole("button", {
        name: "Load the new version",
      });
      await expect(loadNewBtn).toBeEnabled();
      await loadNewBtn.click();
      const confirmLoadDialog = page.getByRole("dialog");
      await expect(
        confirmLoadDialog.getByRole("heading", { name: "Load the new version?" }),
      ).toBeVisible();
      await confirmLoadDialog
        .getByRole("button", { name: "Load the new version" })
        .click();
      await expect(editorArea).toHaveValue(remoteUpdatedContent);

      await editorArea.fill(`${remoteUpdatedContent}\n\nVerified on second pass.\n`);
      await page.getByLabel("Change note (optional)").fill("Add backup schedule");
      await page.getByRole("button", { name: "Save page" }).click();
      await expect(page.getByText("Page saved.")).toBeVisible();
      await expect(page.getByText("Verified on second pass.")).toBeVisible();
      await page.evaluate(() => window.scrollTo(0, 0));

      // Light + dark screenshots of an opened memory page
      await assertScreenLayout(page, `${vp.name}-memory-page-light`, vp);
      await saveScreenshot(page, `${vp.name}-memory-page-light.png`);
      await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
      await expect(page.locator("body")).toHaveCSS(
        "background-color",
        "rgb(25, 25, 23)",
      );
      await assertScreenLayout(page, `${vp.name}-memory-page-dark`, vp);
      await saveScreenshot(page, `${vp.name}-memory-page-dark.png`);
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
      await expect(page.locator("body")).toHaveCSS(
        "background-color",
        "rgb(243, 241, 236)",
      );

      // Find it by search: word appears inside a Markdown link [snapshots](https://example.com/backups)
      await page
        .locator('nav[aria-label="Memory sections"]')
        .getByRole("link", { name: "Search" })
        .click();
      await page.getByLabel("Search memory pages").fill("snapshots");
      await expect(page.getByText("Database Choice")).toBeVisible();
      await expect(page.getByText("decisions/database.md")).toBeVisible();
      await expect(page.locator("main mark", { hasText: "snapshots" })).toBeVisible();
      await expect(page.locator("main")).toContainText(
        "[snapshots](https://example.com/backups)",
      );
      await assertScreenLayout(page, `${vp.name}-memory-search`, vp);
      await saveScreenshot(page, `${vp.name}-memory-search-light.png`);

      // Verify both owner changes appear in the change feed
      await page
        .locator('nav[aria-label="Memory sections"]')
        .getByRole("link", { name: "Changes" })
        .click();
      const changesFeed = page.getByRole("list", { name: "Memory change feed" });
      await expect(changesFeed.getByText("Add backup schedule")).toBeVisible();
      await expect(changesFeed.getByText("Document SQLite decision")).toBeVisible();

      // 2. Trusted agent run with write_memory adds a page and a handoff, both appearing live
      await navLocator().getByRole("link", { name: "Agents" }).click();
      await page.getByRole("button", { name: "New agent" }).click();
      await page.getByLabel("Name").fill("Ada");
      await page.getByLabel("Title").fill("Staff Engineer");
      await page.getByLabel("Adapter").selectOption("claude_code");
      await page.getByLabel("Command", { exact: true }).fill(FAKE_AGENT_BIN);
      await page.getByLabel("Memory trust").selectOption("trusted");
      await page.getByRole("button", { name: "Create agent" }).click();
      await expect(page.getByRole("link", { name: /Ada/ })).toBeVisible();

      await navLocator().getByRole("link", { name: "Tasks" }).click();
      await page.getByRole("button", { name: "New task" }).click();
      const taskDialog1 = page.getByRole("dialog");
      await taskDialog1.getByLabel("Title").fill("Document runtime notes");
      await taskDialog1
        .getByLabel("Assignee", { exact: true })
        .selectOption({ label: "Ada — Staff Engineer" });
      await taskDialog1
        .getByLabel("Project", { exact: true })
        .selectOption({ label: "Core Repo" });
      await taskDialog1.getByRole("button", { name: "Create task" }).click();

      // Immediately open Memory Pages to verify live updates without reload
      await navLocator().getByRole("link", { name: /Memory/ }).click();
      await expect(page.getByText("Fake Agent Note")).toBeVisible({ timeout: 30_000 });
      await expect(
        page.getByText(/Handoff: Task #1 — Document runtime notes/),
      ).toBeVisible({ timeout: 30_000 });

      // Light + dark screenshots of Pages list
      await assertScreenLayout(page, `${vp.name}-memory-pages-light`, vp);
      await saveScreenshot(page, `${vp.name}-memory-pages-light.png`);
      await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
      await expect(page.locator("body")).toHaveCSS(
        "background-color",
        "rgb(25, 25, 23)",
      );
      await assertScreenLayout(page, `${vp.name}-memory-pages-dark`, vp);
      await saveScreenshot(page, `${vp.name}-memory-pages-dark.png`);
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
      await expect(page.locator("body")).toHaveCSS(
        "background-color",
        "rgb(243, 241, 236)",
      );

      // Verify Handoff link on Task #1 detail opens the handoff page
      await navLocator().getByRole("link", { name: "Tasks" }).click();
      await page.getByRole("link", { name: /Document runtime notes/ }).click();
      await expect(page.getByRole("link", { name: "Handoff" })).toBeVisible();
      await page.getByRole("link", { name: "Handoff" }).click();
      await expect(page.getByText("handoffs/task-1.md")).toBeVisible();
      await expect(
        page.getByText(/written automatically by zerohead and is replaced after each run/i),
      ).toBeVisible();

      // 3. Owner opens the agent's change, sees the diff, undoes it, and the page is gone
      await page
        .locator('nav[aria-label="Memory sections"]')
        .getByRole("link", { name: "Changes" })
        .click();
      const agentChangeItem = page
        .getByRole("list", { name: "Memory change feed" })
        .locator("> li")
        .filter({ hasText: "Record note from fake agent" })
        .first();
      await expect(agentChangeItem).toBeVisible();
      await expect(agentChangeItem.getByText("Ada", { exact: true })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-memory-changes`, vp);
      await saveScreenshot(page, `${vp.name}-memory-changes-light.png`);

      await agentChangeItem.getByRole("button", { name: "View diff" }).click();
      await expect(agentChangeItem.getByText("+# Fake Agent Note")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-memory-diff`, vp);
      await saveScreenshot(page, `${vp.name}-memory-diff-light.png`);

      await agentChangeItem.getByRole("button", { name: "Undo change" }).click();
      const undoDialog = page.getByRole("dialog");
      await expect(
        undoDialog.getByRole("heading", { name: "Undo this change?" }),
      ).toBeVisible();
      await undoDialog.getByRole("button", { name: "Undo change" }).click();
      await expect(
        page
          .getByRole("list", { name: "Memory change feed" })
          .getByText("Undo: Record note from fake agent"),
      ).toBeVisible({ timeout: 15_000 });

      await page
        .locator('nav[aria-label="Memory sections"]')
        .getByRole("link", { name: "Pages" })
        .click();
      await expect(page.getByText("Database Choice")).toBeVisible();
      await expect(page.getByText("Fake Agent Note")).toBeHidden();

      // 4. Low-trust agent run produces a proposal, badge shows it, and owner approves it
      await navLocator().getByRole("link", { name: "Agents" }).click();
      await page.getByRole("button", { name: "New agent" }).click();
      await page.getByLabel("Name").fill("Junior");
      await page.getByLabel("Title").fill("Apprentice");
      await page.getByLabel("Adapter").selectOption("claude_code");
      await page.getByLabel("Command", { exact: true }).fill(FAKE_AGENT_BIN);
      await page.getByLabel("Memory trust").selectOption("low");
      await page.getByRole("button", { name: "Create agent" }).click();
      await expect(page.getByRole("link", { name: /Junior/ })).toBeVisible();

      // Confirm agent detail screen shows trust level
      await page.getByRole("link", { name: /Junior/ }).first().click();
      await expect(page.getByText("Low trust")).toBeVisible();
      await expect(page.getByText("Low (waits for approval)")).toBeVisible();

      // Assign a task to Junior to trigger a proposal
      await navLocator().getByRole("link", { name: "Tasks" }).click();
      await page.getByRole("button", { name: "New task" }).click();
      const taskDialog2 = page.getByRole("dialog");
      await taskDialog2.getByLabel("Title").fill("Propose knowledge update");
      await taskDialog2
        .getByLabel("Assignee", { exact: true })
        .selectOption({ label: "Junior — Apprentice" });
      await taskDialog2
        .getByLabel("Project", { exact: true })
        .selectOption({ label: "Core Repo" });
      await taskDialog2.getByRole("button", { name: "Create task" }).click();

      // Badge on Memory navigation entry shows 1 pending proposal live
      const navBadge = page.getByTestId(
        vp.isPhone
          ? "memory-proposals-badge-mobile"
          : "memory-proposals-badge-desktop",
      );
      await expect(navBadge).toHaveText("1", { timeout: 30_000 });

      await navLocator().getByRole("link", { name: /Memory/ }).click();
      await page
        .locator('nav[aria-label="Memory sections"]')
        .getByRole("link", { name: /Proposals/ })
        .click();
      await expect(page.getByText("knowledge/fake-agent-note.md")).toBeVisible();
      await expect(page.getByText("Record note from fake agent")).toBeVisible();
      await expect(
        page.getByRole("heading", { name: "Fake Agent Note", exact: true }),
      ).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-memory-proposals`, vp);
      await saveScreenshot(page, `${vp.name}-memory-proposals-light.png`);

      // Approve the proposal
      await page.getByRole("button", { name: "Approve" }).click();
      await expect(page.getByText("No pending proposals")).toBeVisible();
      await expect(navBadge).toBeHidden();

      // Approved page appears in Pages and change appears in Changes
      await page
        .locator('nav[aria-label="Memory sections"]')
        .getByRole("link", { name: "Pages" })
        .click();
      await expect(page.getByText("Fake Agent Note")).toBeVisible();

      await page
        .locator('nav[aria-label="Memory sections"]')
        .getByRole("link", { name: "Changes" })
        .click();
      await expect(
        page
          .getByRole("list", { name: "Memory change feed" })
          .locator("> li")
          .first(),
      ).toContainText("Record note from fake agent");

      // 5. Zero console errors, zero failed requests, and zero requests to any external host
      expect(consoleErrors, `console errors: ${consoleErrors.join("; ")}`).toEqual([]);
      expect(failedRequests, `failed requests: ${failedRequests.join("; ")}`).toEqual([]);
      expect(
        externalRequests,
        `unexpected requests to external hosts: ${externalRequests.join("; ")}`,
      ).toEqual([]);
    } finally {
      if (otherContext) {
        await otherContext.close();
      }
      await context.close();
      if (server) {
        await server.stop();
        server.cleanup();
      }
    }
  });
}
