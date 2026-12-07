import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { WEB_DIR, startZeroheadServer, type RunningServer } from "./server";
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
  test(`creates an agent through the full-screen onboarding flow and runs its introduction, at ${vp.name}`, async ({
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
      await expect(page.getByRole("main").getByRole("button", { name: "New agent" })).toBeVisible();
      await expect(page.getByRole("main").getByRole("link", { name: /Ada/ })).toBeVisible();

      // Open the full-screen step-by-step onboarding flow.
      await page.getByRole("button", { name: "New agent" }).click();
      const dialog = page.getByRole("dialog");
      await expect(dialog).toHaveAttribute("data-fullscreen", "true");
      const box = await dialog.boundingBox();
      expect(box).not.toBeNull();
      expect(Math.round(box!.width)).toBe(vp.width);
      expect(Math.round(box!.height)).toBe(vp.height);

      await expect(dialog.getByRole("heading", { name: "What should it do?" })).toBeVisible();
      await expect(dialog.getByText("1 of 3")).toBeVisible();
      await expect(dialog.getByTestId("onboard-progress")).toHaveAttribute("data-progress", "1/3");
      await dialog.getByLabel("Name").fill("Bo");
      await dialog.getByLabel("What it does").fill("Builds and tests backend services");
      await shoot(page, vp, "onboard-step-1");

      // Step 2: Which tool runs it? (5 connected tools as square icon cards).
      await dialog.getByRole("button", { name: "Next" }).click();
      await expect(dialog.getByRole("heading", { name: "Which tool runs it?" })).toBeVisible();
      await expect(dialog.getByText("2 of 3")).toBeVisible();
      await expect(dialog.getByTestId("onboard-progress")).toHaveAttribute("data-progress", "2/3");
      const toolGroup = dialog.getByRole("radiogroup", { name: "Which tool runs it?" });
      await expect(toolGroup.getByRole("radio")).toHaveCount(5);
      const claudeCard = toolGroup.getByRole("radio", { name: "Claude Code" });
      await expect(claudeCard).toHaveAttribute("aria-checked", "true");
      const cardBox = await claudeCard.boundingBox();
      expect(cardBox).not.toBeNull();
      expect(Math.round(cardBox!.width)).toBe(Math.round(cardBox!.height));
      await expect(dialog.getByTestId("onboard-tool-status")).toContainText(/Connected/);
      await shoot(page, vp, "onboard-step-2-five");

      // Step 3: Who does it report to?
      await dialog.getByRole("button", { name: "Next" }).click();
      await expect(dialog.getByRole("heading", { name: "Who does it report to?" })).toBeVisible();
      await expect(dialog.getByText("3 of 3")).toBeVisible();
      await expect(dialog.getByTestId("onboard-progress")).toHaveAttribute("data-progress", "3/3");
      await expect(dialog.getByRole("radio", { name: /Ada/ })).toBeChecked();
      await expect(
        dialog.getByText(/reading your company's memory and writing its own instructions/i),
      ).toBeVisible();
      await shoot(page, vp, "onboard-step-3");

      // Create the agent and inspect the "Meet Bo" screen.
      await dialog.getByRole("button", { name: "Create" }).click();
      await expect(dialog.getByRole("heading", { name: "Meet Bo" })).toBeVisible();
      await expect(dialog.getByTestId("onboard-progress")).toHaveAttribute("data-progress", "done");
      await expect(
        dialog.getByText("It starts by reading your company's memory and writing its own instructions."),
      ).toBeVisible();
      await expect(dialog.locator(".face[data-ring='working']")).toBeVisible();
      await expect(dialog.getByRole("button", { name: "Done" })).toBeVisible();
      await shoot(page, vp, "onboard-meet");

      // Open Bo goes directly to Bo's page.
      await dialog.getByRole("button", { name: "Open Bo" }).click();
      await expect(dialog).toBeHidden();

      // Wait for the introduction run to write Bo's instructions.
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

      // Check that the introduction task appears on Tasks.
      await openSection(page, vp.isPhone, "Tasks");
      await page.getByRole("link", { name: "All" }).click();
      await expect(
        page.getByRole("main").getByText("Get to know the company and write your instructions"),
      ).toBeVisible({ timeout: 30_000 });

      // Check reused icons on Settings -> Agent tools.
      await page.goto(`${server.baseUrl}/settings/agent-tools`);
      await expect(page.getByTestId("agent-tools")).toBeVisible();
      await expect(page.getByTestId("tool-claude_code").locator("svg")).toBeVisible();
      await shoot(page, vp, "onboard-agent-tools");

      // Disconnect OpenCode and Pi -> 3 tools connected on Step 2.
      await rpc(page, "harness.disconnect", { harness: "opencode" });
      await rpc(page, "harness.disconnect", { harness: "pi" });
      await page.goto(`${server.baseUrl}/agents`);
      await expect(page.getByRole("main").getByRole("button", { name: "New agent" })).toBeVisible();
      await page.getByRole("button", { name: "New agent" }).click();
      const threeDialog = page.getByRole("dialog");
      await threeDialog.getByLabel("Name").fill("Cy");
      await threeDialog.getByLabel("What it does").fill("Reviews pull requests");
      await threeDialog.getByRole("button", { name: "Next" }).click();
      await expect(threeDialog.getByRole("heading", { name: "Which tool runs it?" })).toBeVisible();
      await expect(
        threeDialog.getByRole("radiogroup", { name: "Which tool runs it?" }).getByRole("radio"),
      ).toHaveCount(3);
      await shoot(page, vp, "onboard-step-2-three");
      await threeDialog.getByRole("button", { name: "Cancel" }).click();
      await page
        .getByRole("dialog", { name: "Discard unsaved changes?" })
        .getByRole("button", { name: "Discard changes" })
        .click();
      await expect(threeDialog).toBeHidden();

      // Disconnect Cursor and Codex -> 1 tool connected skips Step 2 automatically.
      await rpc(page, "harness.disconnect", { harness: "cursor" });
      await rpc(page, "harness.disconnect", { harness: "codex" });
      await page.reload();
      await expect(page.getByRole("main").getByRole("button", { name: "New agent" })).toBeVisible();
      await page.getByRole("button", { name: "New agent" }).click();
      const oneDialog = page.getByRole("dialog");
      await expect(oneDialog.getByText("1 of 2")).toBeVisible();
      await oneDialog.getByLabel("Name").fill("Di");
      await oneDialog.getByLabel("What it does").fill("Keeps docs current");
      await oneDialog.getByRole("button", { name: "Next" }).click();
      await expect(oneDialog.getByRole("heading", { name: "Who does it report to?" })).toBeVisible();
      await expect(oneDialog.getByText("2 of 2")).toBeVisible();
      await shoot(page, vp, "onboard-step-2-one-skipped");
      await oneDialog.getByRole("button", { name: "Cancel" }).click();
      await page
        .getByRole("dialog", { name: "Discard unsaved changes?" })
        .getByRole("button", { name: "Discard changes" })
        .click();
      await expect(oneDialog).toBeHidden();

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

test("records a short desktop video of the full-screen New agent flow", async ({ browser }) => {
  ensureScreenshotDirs();
  const videoTmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "zerohead-onboard-video-"));
  const finalVideoPath = path.join(WEB_DIR, "e2e", "screenshots", "onboard-flow-desktop.webm");

  let server: RunningServer | null = null;
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    colorScheme: "dark",
    reducedMotion: "no-preference",
    recordVideo: { dir: videoTmpDir, size: { width: 1280, height: 800 } },
  });
  const page = await context.newPage();
  const watch = watchPage(page);
  let contextClosed = false;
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

    await openSection(page, false, "Team");
    await expect(page.getByRole("main").getByRole("button", { name: "New agent" })).toBeVisible();
    await page.waitForTimeout(350);

    await page.getByRole("button", { name: "New agent" }).click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("heading", { name: "What should it do?" })).toBeVisible();
    await page.waitForTimeout(450);

    await dialog.getByLabel("Name").fill("Bo");
    await page.waitForTimeout(250);
    await dialog.getByLabel("What it does").fill("Builds and tests backend services");
    await page.waitForTimeout(350);

    // Step 1 -> Step 2 (forward slide + progress bar growth + square icon cards).
    await dialog.getByRole("button", { name: "Next" }).click();
    await expect(dialog.getByRole("heading", { name: "Which tool runs it?" })).toBeVisible();
    await page.waitForTimeout(450);

    // Pick another card to show hover lift and settle, then go Back and Next again.
    await dialog.getByRole("radio", { name: "Cursor" }).click();
    await page.waitForTimeout(350);
    await dialog.getByRole("button", { name: "Back" }).click();
    await expect(dialog.getByRole("heading", { name: "What should it do?" })).toBeVisible();
    await page.waitForTimeout(400);
    await dialog.getByRole("button", { name: "Next" }).click();
    await expect(dialog.getByRole("heading", { name: "Which tool runs it?" })).toBeVisible();
    await page.waitForTimeout(350);
    await dialog.getByRole("radio", { name: "Claude Code" }).click();
    await page.waitForTimeout(350);

    // Step 2 -> Step 3.
    await dialog.getByRole("button", { name: "Next" }).click();
    await expect(dialog.getByRole("heading", { name: "Who does it report to?" })).toBeVisible();
    await page.waitForTimeout(450);

    // Create -> Meet Bo (let working pulse play clearly).
    await dialog.getByRole("button", { name: "Create" }).click();
    await expect(dialog.getByRole("heading", { name: "Meet Bo" })).toBeVisible();
    await page.waitForTimeout(1400);

    await dialog.getByRole("button", { name: "Open Bo" }).click();
    await expect(dialog).toBeHidden();
    await page.waitForTimeout(450);

    watch.assertClean();

    const video = page.video();
    await context.close();
    contextClosed = true;
    expect(video).not.toBeNull();
    await video!.saveAs(finalVideoPath);
    expect(fs.existsSync(finalVideoPath)).toBe(true);
    expect(fs.statSync(finalVideoPath).size).toBeGreaterThan(0);
  } finally {
    if (!contextClosed) {
      await context.close();
    }
    fs.rmSync(videoTmpDir, { recursive: true, force: true });
    if (server) {
      await server.stop();
      server.cleanup();
    }
  }
});

test("the plus beside Agents in the sidebar opens the New agent flow from any screen", async ({ browser }) => {
  ensureScreenshotDirs();
  let server: RunningServer | null = null;
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "dark" });
  const page = await context.newPage();
  const watch = watchPage(page);
  try {
    server = await startZeroheadServer({ fakeScenario: "introduce" });
    watch.setAllowedHost(new URL(server.baseUrl).host);
    await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
    await page.getByLabel("Company name").fill("Acme Robotics");
    await page.getByRole("button", { name: "Create company" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

    const plus = page.getByRole("complementary").getByRole("link", { name: "New agent" });
    await expect(plus).toBeVisible();
    await saveScreenshot(page, "sidebar-new-agent-dark.png");
    await plus.click();
    const dialog = page.getByRole("dialog");
    await expect(dialog.getByRole("heading", { name: "What should it do?" })).toBeVisible();
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await expect(dialog).toBeHidden();

    // Again while already on Team: the same press opens it.
    await expect(page).toHaveURL(/\/agents$/);
    await plus.click();
    await expect(page.getByRole("dialog").getByRole("heading", { name: "What should it do?" })).toBeVisible();

    watch.assertClean();
  } finally {
    await context.close();
    if (server) {
      await server.stop();
      server.cleanup();
    }
  }
});
