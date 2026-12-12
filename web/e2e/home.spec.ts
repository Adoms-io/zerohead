import { expect, test, type Page } from "@playwright/test";
import { FAKE_AGENT_BIN, startZeroheadServer, type RunningServer } from "./server";
import {
  DARK_PAGES,
  LIGHT_PAGES,
  assertScreenLayout,
  ensureScreenshotDirs,
  openSection,
  saveScreenshot,
  watchPage,
  createAgent as makeAgent,
} from "./helpers";

// Home and the shell against the real server and the fake agent, in each agents' state, at a
// computer's and a phone's size, in both themes. Screenshots go to e2e/screenshots (and to
// ZEROHEAD_E2E_SCREENSHOT_COPY_DIR when it is set).

const SIZES = [
  { name: "desktop", width: 1280, height: 800, isPhone: false },
  { name: "phone", width: 360, height: 780, isPhone: true },
] as const;
type Size = (typeof SIZES)[number];

async function pairAndCreateCompany(page: Page, server: RunningServer, name: string) {
  await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
  await expect(page.getByText("Create your first company")).toBeVisible();
  await page.getByLabel("Company name").fill(name);
  await page.getByRole("button", { name: "Create company" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();
}

async function createAgent(page: Page, size: Size, name = "Ada") {
  await openSection(page, size.isPhone, "Team");
  await expect(page.getByRole("main").getByRole("button", { name: "New agent" })).toBeVisible();
  await makeAgent(page, { name, title: "Engineer", command: FAKE_AGENT_BIN });
  await expect(page.getByRole("main").getByRole("link", { name: new RegExp(`^${name}`) })).toBeVisible();
}

/** Gives a task to Ada from Home's write box: Enter dispatches directly to the sole active agent. */
async function giveTaskFromHome(page: Page, size: Size, title: string) {
  await openSection(page, size.isPhone, "Home");
  const box = page.getByLabel("New task");
  await box.fill(title);
  await box.press("Enter");
  await expect(page.getByRole("dialog", { name: "New task" })).toBeHidden();
  await expect(page.locator(".home-dock").getByRole("status")).toContainText("given to Ada.");
}

/** Light, then dark, screenshots of what is on screen, with the layout checked in each. */
async function shoot(page: Page, size: Size, name: string) {
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await expect(page.locator("body")).toHaveCSS("background-color", LIGHT_PAGES);
  await assertScreenLayout(page, `${size.name}-${name}-light`, size);
  await saveScreenshot(page, `${name}-${size.name}-light.png`);
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await expect(page.locator("body")).toHaveCSS("background-color", DARK_PAGES);
  await assertScreenLayout(page, `${size.name}-${name}-dark`, size);
  await saveScreenshot(page, `${name}-${size.name}-dark.png`);
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
}

const state = (page: Page) => page.locator("html").getAttribute("data-agents-state");

for (const size of SIZES) {
  test(`Home walks from quiet to at work to finished, with the sidebar showing it, at ${size.name}`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: size.width, height: size.height },
      colorScheme: "light",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      // A run that takes about 20 seconds and writes a line of text every half second.
      server = await startZeroheadServer({
        fakeScenario: "busy_log",
        env: { ZEROHEAD_FAKE_LINES: "40", ZEROHEAD_FAKE_LINES_PER_SECOND: "2" },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await pairAndCreateCompany(page, server, "Acme Robotics");
      await createAgent(page, size);

      await openSection(page, size.isPhone, "Home");
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("All quiet.");
      expect(await state(page)).toBe("quiet");
      await expect(page.getByText("Nothing has finished today.")).toBeVisible();

      // Add details opens the full New task dialog with the draft pre-filled.
      const draftBox = page.getByLabel("New task");
      await draftBox.fill("Draft for details");
      await page.getByRole("button", { name: "Add details" }).click();
      const detailsDialog = page.getByRole("dialog", { name: "New task" });
      await expect(detailsDialog).toBeVisible();
      await expect(detailsDialog.getByLabel("Title")).toHaveValue("Draft for details");
      await page.keyboard.press("Escape");
      await expect(detailsDialog).toBeHidden();
      await draftBox.fill("");

      const title = "Fix the login redirect";
      await giveTaskFromHome(page, size, title);

      // At work: the sentence, the running row with the latest line, and the sidebar.
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One agent is at work.", {
        timeout: 30_000,
      });
      expect(await state(page)).toBe("working");
      const running = page.getByRole("region", { name: "Running now" });
      await expect(running).toContainText(`Ada is working on ${title}`);
      await expect(running.getByText(/busy line \d+/)).toBeVisible({ timeout: 15_000 });
      // The whole row is a link to the task: no button on it.
      await expect(running.getByRole("link")).toHaveAttribute("href", /\/tasks\//);
      await expect(running.getByText("Watch")).toHaveCount(0);
      if (size.isPhone) {
        await expect(page.getByRole("link", { name: `Ada: ${title}` })).toBeVisible();
      } else {
        const agents = page.getByRole("list", { name: "Agents" }).first();
        await expect(agents.getByRole("link", { name: new RegExp(`Ada.*${title}`) })).toBeVisible();
        await expect(page.locator(".runline")).toHaveAttribute("data-running", "true");
      }
      await shoot(page, size, "home-working");

      // The run ends: Finished today lists it, and Home is quiet again.
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("All quiet.", { timeout: 60_000 });
      const finished = page.getByRole("region", { name: "Finished today" });
      await expect(finished).toContainText(`Ada finished ${title}`);
      await expect(finished.getByRole("link")).toHaveAttribute("href", /\/tasks\//);
      await expect(finished.locator(".run-time")).toHaveText(/\d\d:\d\d$/);
      await shoot(page, size, "home-quiet");

      // The other screens keep their content inside the new shell.
      await openSection(page, size.isPhone, "Tasks");
      // The run finished with nothing pending, so zerohead marked the task done (`plan/05` §7):
      // nothing is open, and the task is under Finished.
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("Nothing is open.");
      await page.getByRole("main").getByRole("link", { name: "Finished", exact: true }).click();
      await expect(page.getByRole("main").getByRole("link", { name: new RegExp(title) })).toBeVisible();
      await shoot(page, size, "tasks");
      await page.getByRole("main").getByRole("link", { name: new RegExp(title) }).click();
      await expect(page.getByRole("heading", { level: 1, name: title })).toBeVisible();
      await expect(page.locator("main details.round-fold")).toContainText("Ada started working.");
      await expect(page.getByRole("region", { name: "Answer" })).toContainText(
        "Marked done: the run finished and nothing was left to do.",
      );
      await shoot(page, size, "task");

      await page.getByRole("button", { name: "More", exact: true }).filter({ visible: true }).click();
      await expect(page.getByRole("menuitem", { name: "Approvals" })).toBeVisible();
      // With the menu open: nothing overflows, and on a phone every item is a 44 px target.
      await assertScreenLayout(page, `${size.name}-more-menu`, size);
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
      await saveScreenshot(page, `more-menu-${size.name}-light.png`);
      await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
      await saveScreenshot(page, `more-menu-${size.name}-dark.png`);
      await page.keyboard.press("Escape");

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });

  test(`Home says what needs you, and Approve asks for a confirmation, at ${size.name}`, async ({ browser }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: size.width, height: size.height },
      colorScheme: "light",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      server = await startZeroheadServer({
        fakeScenario: "ask_approval",
        env: { ZEROHEAD_FAKE_APPROVAL_TITLE: "Run the database migration" },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await pairAndCreateCompany(page, server, "Acme Robotics");
      await createAgent(page, size);
      await giveTaskFromHome(page, size, "Migrate the database");

      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One thing needs you.", {
        timeout: 30_000,
      });
      expect(await state(page)).toBe("needs");
      const needs = page.getByRole("region", { name: "What needs you" });
      await expect(needs).toContainText("Ada asks: Run the database migration.");
      await expect(needs).toContainText("Task 1, Migrate the database.");
      await expect(page.getByTestId(size.isPhone ? "needs-count-mobile" : "needs-count-desktop")).toHaveText("1");
      await shoot(page, size, "home-needs");

      await needs.getByRole("button", { name: "Approve" }).click();
      const dialog = page.getByRole("dialog", { name: "Approve this request?" });
      await expect(dialog.getByRole("button", { name: "Confirm approval" })).toBeVisible();
      await dialog.getByRole("button", { name: "Back" }).click();
      await expect(dialog.getByRole("button", { name: "Reject" })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(dialog).toBeHidden();
      // Nothing was decided: it still waits.
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One thing needs you.");

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });

  test(`a company budget at the month's spend stops everything, with Raise budget as the way out, at ${size.name}`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: size.width, height: size.height },
      colorScheme: "light",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      server = await startZeroheadServer();
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await pairAndCreateCompany(page, server, "Acme Robotics");
      await createAgent(page, size);
      await createAgent(page, size, "Bo");

      // A company budget of $0.00 with hard stop: at the month's spend, so it holds every agent.
      await openSection(page, size.isPhone, "Spending");
      await page.getByRole("button", { name: "Set a budget" }).first().click();
      const form = page.getByRole("dialog");
      await form.getByLabel("Monthly limit (dollars)").fill("0");
      await form.getByRole("button", { name: "Set budget" }).click();
      await expect(form).toBeHidden();

      await openSection(page, size.isPhone, "Home");
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("Everything is stopped.", {
        timeout: 30_000,
      });
      expect(await state(page)).toBe("stopped");
      const needs = page.getByRole("region", { name: "What needs you" });
      await expect(needs).toContainText("Raise the monthly budget to start again.");
      if (!size.isPhone) {
        const agents = page.getByRole("list", { name: "Agents" }).first();
        await expect(agents).toContainText("Held, company budget used up");
      }
      await shoot(page, size, "home-stopped");

      await needs.getByRole("button", { name: "Raise budget" }).click();
      await expect(page.getByRole("dialog", { name: "Raise the company budget" })).toBeVisible();
      await page.keyboard.press("Escape");

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}
