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
      expect(manifestCheck.themeColor).toBe("#f8fafc");
      expect(manifestCheck.lightThemeMeta).toBe("#f8fafc");
      expect(manifestCheck.darkThemeMeta).toBe("#0b0f17");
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
      await page.getByLabel("Command override").fill(FAKE_AGENT_BIN);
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
        "rgb(17, 24, 39)",
      );
      await assertScreenLayout(page, `${vp.name}-tasks-dark`, vp);
      await saveScreenshot(page, `${vp.name}-tasks-dark.png`);
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
      await expect(page.locator("#filter-status")).toHaveCSS(
        "background-color",
        "rgb(255, 255, 255)",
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
        "rgb(17, 24, 39)",
      );
      await assertScreenLayout(page, `${vp.name}-task-detail-dark`, vp);
      await saveScreenshot(page, `${vp.name}-task-detail-dark.png`);
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
      await expect(page.locator("#task-detail-title")).toHaveCSS(
        "background-color",
        "rgb(255, 255, 255)",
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
}
