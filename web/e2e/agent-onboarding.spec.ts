import { expect, test, type Page } from "@playwright/test";
import { startZeroheadServer, type RunningServer } from "./server";
import {
  DARK_PAGES,
  LIGHT_PAGES,
  VIEWPORTS,
  assertScreenLayout,
  ensureScreenshotDirs,
  openSection,
  rpc,
  saveScreenshot,
  watchPage,
  type Viewport,
} from "./helpers";

const WRITTEN_INSTRUCTIONS =
  "Read company memory before starting work.\nKeep pull requests small and tested.";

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
  test(`creates an agent through the step-by-step dialog and runs its introduction, at ${vp.name}`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      server = await startZeroheadServer({
        fakeScenario: "introduce",
        env: { ZEROHEAD_FAKE_INSTRUCTIONS: WRITTEN_INSTRUCTIONS },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await page.getByLabel("Company name").fill("Acme Robotics");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

      // Seed one root agent so creating the next agent walks all three steps (including Reports to).
      const companyId = await page.evaluate(() =>
        window.localStorage.getItem("zerohead.active_company_id"),
      );
      expect(companyId).toBeTruthy();
      await rpc(page, "agents.create", {
        company_id: companyId,
        name: "Ada",
        title: "Principal Engineer",
        adapter: "claude_code",
      });

      await openSection(page, vp.isPhone, "Team");
      await expect(page.getByRole("heading", { name: "Team", exact: true })).toBeVisible();
      await expect(page.getByRole("main").getByRole("link", { name: /Ada/ })).toBeVisible();

      // Open the centred step-by-step dialog.
      await page.getByRole("button", { name: "New agent" }).click();
      const dialog = page.getByRole("dialog");
      await expect(dialog.getByRole("heading", { name: "What should it do?" })).toBeVisible();
      await expect(dialog.getByText("1 of 3")).toBeVisible();
      await dialog.getByLabel("Name").fill("Bo");
      await dialog.getByLabel("What it does").fill("Builds and tests backend services");
      await shoot(page, vp, "onboard-step-1");

      // Step 2: Which tool runs it?
      await dialog.getByRole("button", { name: "Next" }).click();
      await expect(dialog.getByRole("heading", { name: "Which tool runs it?" })).toBeVisible();
      await expect(dialog.getByText("2 of 3")).toBeVisible();
      await expect(dialog.getByRole("radio", { name: /Claude Code/ })).toBeChecked();
      await shoot(page, vp, "onboard-step-2");

      // Step 3: Who does it report to?
      await dialog.getByRole("button", { name: "Next" }).click();
      await expect(dialog.getByRole("heading", { name: "Who does it report to?" })).toBeVisible();
      await expect(dialog.getByText("3 of 3")).toBeVisible();
      await expect(dialog.getByRole("radio", { name: /Ada/ })).toBeChecked();
      await expect(
        dialog.getByText(/reading your company's memory and writing its own instructions/i),
      ).toBeVisible();
      await shoot(page, vp, "onboard-step-3");

      // Create the agent.
      await dialog.getByRole("button", { name: "Create" }).click();
      await expect(dialog).toBeHidden();
      await expect(page.getByRole("main").getByRole("link", { name: /Bo/ })).toBeVisible();

      // Check that the introduction task appears on Tasks.
      await openSection(page, vp.isPhone, "Tasks");
      await page.getByRole("link", { name: "All" }).click();
      await expect(
        page.getByRole("main").getByText("Get to know the company and write your instructions"),
      ).toBeVisible({ timeout: 30_000 });

      // Wait for the introduction run to write Bo's instructions, then check Bo's page.
      await openSection(page, vp.isPhone, "Team");
      await page.getByRole("main").getByRole("link", { name: /Bo/ }).first().click();

      const instructionsSection = page.getByTestId("agent-instructions");
      await expect(instructionsSection).toBeVisible({ timeout: 30_000 });
      await expect(instructionsSection).toContainText("Read company memory before starting work.");
      await expect(instructionsSection).toContainText("Keep pull requests small and tested.");
      await expect(instructionsSection).toContainText(/Written by Bo on /);
      await shoot(page, vp, "onboard-agent-detail");

      // Editing instructions via Edit removes the "Written by" line.
      await instructionsSection.getByRole("button", { name: "Edit" }).click();
      const editDialog = page.getByRole("dialog");
      await editDialog.getByLabel("Instructions").fill("Owner updated instructions.");
      await editDialog.getByRole("button", { name: "Save changes" }).click();
      await expect(editDialog).toBeHidden();
      await expect(instructionsSection).toContainText("Owner updated instructions.");
      await expect(instructionsSection).not.toContainText(/Written by Bo on /);

      watch.assertClean();
    } finally {
      await context.close();
      if (server) {
        await server.stop();
        server.cleanup();
      }
    }
  });
}
