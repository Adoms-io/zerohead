import { expect, test, type Page } from "@playwright/test";
import { FAKE_AGENT_BIN, startZeroheadServer, type RunningServer } from "./server";
import {
  DARK_PAGES,
  LIGHT_PAGES,
  VIEWPORTS,
  assertScreenLayout,
  createAgent,
  ensureScreenshotDirs,
  keepAgentSettingsOpen,
  openSection,
  rpc,
  saveScreenshot,
  watchPage,
  type Viewport,
} from "./helpers";

/**
 * Hiring and own instructions (`plan/21`): a fake agent asks to hire Bo, the owner approves on
 * Home, Bo is in Team, paused, with its introduction waiting; the Settings switch and Bo's line.
 */

async function shoot(page: Page, vp: Viewport, name: string) {
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await expect(page.locator("body")).toHaveCSS(
      "background-color",
      scheme === "light" ? LIGHT_PAGES : DARK_PAGES,
    );
    await assertScreenLayout(page, `${vp.name}-${name}-${scheme}`, vp);
    await saveScreenshot(page, `${name}-${vp.name}-${scheme}.png`);
  }
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
}

for (const vp of VIEWPORTS) {
  test(`an agent asks to hire, the owner approves on Home, and the hire waits paused, at ${vp.name}`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
    });
    await keepAgentSettingsOpen(context);
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      server = await startZeroheadServer({ fakeScenario: "hire" });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await page.getByLabel("Company name").fill("Acme Robotics");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();
      const company_id = await page.evaluate(() =>
        window.localStorage.getItem("zerohead.active_company_id"),
      );
      const ada = await createAgent(page, { name: "Ada", title: "Engineer", command: FAKE_AGENT_BIN });
      await rpc(page, "tasks.create", {
        company_id,
        title: "Grow the team",
        assignee_agent_id: ada,
      });

      // Home: the hire waits for the owner, in plain words.
      await openSection(page, vp.isPhone, "Home");
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One thing needs you.", {
        timeout: 30_000,
      });
      const needs = page.getByRole("region", { name: "What needs you" });
      await expect(needs).toContainText("Wants to hire Bo, Tester, on Claude Code.");
      await shoot(page, vp, "hire-home");

      await needs.getByRole("button", { name: "Approve" }).click();
      const dialog = page.getByRole("dialog", { name: "Approve this request?" });
      const card = dialog.getByTestId("hire-request");
      await expect(card).toContainText("Tester");
      await expect(card).toContainText("Claude Code");
      await shoot(page, vp, "hire-approve");
      await dialog.getByRole("button", { name: "Confirm approval" }).click();
      await expect(dialog).toBeHidden();
      await expect(page.getByRole("heading", { level: 1 })).not.toHaveText("One thing needs you.");

      // Team: Bo reports to Ada and is paused; its page says the introduction waits.
      await openSection(page, vp.isPhone, "Team");
      const bo = page.getByRole("main").getByRole("link", { name: /^Bo/ });
      await expect(bo).toBeVisible();
      await expect(bo).toContainText(/paused/i);
      await shoot(page, vp, "hire-team");
      await bo.click();
      await expect(page.getByText("Bo is paused. Resume starts its introduction")).toBeVisible();

      // Bo's line follows the company setting, which is off.
      const main = page.getByRole("main");
      const line = main.getByRole("button", { name: /^Can change its own instructions/ });
      await expect(line).toContainText("Company setting (Off)");

      // Settings: turn it on for every agent.
      await openSection(page, vp.isPhone, "Settings");
      await page.getByRole("navigation", { name: "Settings sections" }).getByRole("link", { name: /^Company/ }).click();
      const toggle = page.getByRole("switch", { name: "Agents can change their own instructions" });
      await expect(toggle).toBeEnabled();
      await expect(toggle).not.toBeChecked();
      await toggle.click();
      await expect(toggle).toBeChecked();
      await page.getByTestId("own-instructions-card").scrollIntoViewIfNeeded();
      await shoot(page, vp, "hire-settings");

      // Back on Bo's page the line says so, and Bo alone can be set Off.
      await openSection(page, vp.isPhone, "Team");
      await page.getByRole("main").getByRole("link", { name: /^Bo/ }).click();
      const again = main.getByRole("button", { name: /^Can change its own instructions/ });
      await expect(again).toContainText("Company setting (On)");
      await again.click();
      await main.getByLabel("Can change its own instructions").selectOption("off");
      await main.getByRole("button", { name: "Save" }).click();
      await expect(main.getByRole("button", { name: /^Can change its own instructions/ })).toContainText(/Off$/);
      await shoot(page, vp, "hire-agent-line");

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}
