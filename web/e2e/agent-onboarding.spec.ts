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
  assertToolNamesWhole,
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
    // On a phone every target is at least 44 px both ways, and no tool card cuts its name.
    await assertScreenLayout(page, `${vp.name}-${name}-${scheme}`, vp, { targetWidth: true });
    await assertToolNamesWhole(page, `${vp.name}-${name}-${scheme}`);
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

      // Seed one root agent so creating the next agent walks all three steps (including Reports
      // to), one archived agent and one on its own: only the first takes reports.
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
      const old = (await rpc(page, "agents.create", {
        company_id: companyId,
        name: "Old",
        title: "Retired helper",
        adapter: "claude_code",
      })) as { agent: { id: string } };
      await rpc(page, "agents.archive", { company_id: companyId, agent_id: old.agent.id });
      await rpc(page, "agents.create", {
        company_id: companyId,
        name: "Solo",
        title: "Keeps the owner's notes",
        adapter: "claude_code",
        independent: true,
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

      // Step 2: Which tool runs it? The five connected tools as square icon cards, OpenRouter
      // (Pi and OpenCode are connected, `plan/15`), then A program and A web service
      // (`plan/16`), with the chosen tool's limit.
      await dialog.getByRole("button", { name: "Next" }).click();
      await expect(dialog.getByRole("heading", { name: "Which tool runs it?" })).toBeVisible();
      await expect(dialog.getByText("2 of 3")).toBeVisible();
      await expect(dialog.getByTestId("onboard-progress")).toHaveAttribute("data-progress", "2/3");
      const toolGroup = dialog.getByRole("radiogroup", { name: "Which tool runs it?" });
      await expect(toolGroup.getByRole("radio")).toHaveCount(8);
      await expect(toolGroup.getByRole("radio", { name: "OpenRouter" })).toBeVisible();
      const claudeCard = toolGroup.getByRole("radio", { name: "Claude Code" });
      await expect(claudeCard).toHaveAttribute("aria-checked", "true");
      const cardBox = await claudeCard.boundingBox();
      expect(cardBox).not.toBeNull();
      expect(Math.round(cardBox!.width)).toBe(Math.round(cardBox!.height));
      await expect(dialog.getByTestId("onboard-tool-status")).toContainText(/Connected/);
      await expect(dialog.getByTestId("limit-note")).toContainText("five-hour and seven-day");
      await shoot(page, vp, "onboard-step-2-five");

      // A program asks for its one line, the command, and says it is not sandboxed; a web
      // service asks for its address. Neither has a limit line.
      await toolGroup.getByRole("radio", { name: "A program" }).click();
      await expect(dialog.getByLabel("Command")).toBeVisible();
      await expect(dialog.getByText(/it is not sandboxed/)).toBeVisible();
      await expect(dialog.getByTestId("limit-note")).toHaveCount(0);
      await expect(dialog.getByRole("button", { name: "Next" })).toBeDisabled();
      await dialog.getByLabel("Command").fill("./agents/reviewer.sh");
      await expect(dialog.getByRole("button", { name: "Next" })).toBeEnabled();
      await shoot(page, vp, "onboard-step-2-program");
      await toolGroup.getByRole("radio", { name: "A web service" }).click();
      await expect(dialog.getByLabel("Address")).toBeVisible();
      await expect(dialog.getByText(/is not a secret/)).toBeVisible();
      await dialog.getByLabel("Address").fill("https://agents.example.com/run");
      await shoot(page, vp, "onboard-step-2-web-service");
      await claudeCard.click();

      // Step 3: Who does it report to?
      await dialog.getByRole("button", { name: "Next" }).click();
      await expect(dialog.getByRole("heading", { name: "Who does it report to?" })).toBeVisible();
      await expect(dialog.getByText("3 of 3")).toBeVisible();
      await expect(dialog.getByTestId("onboard-progress")).toHaveAttribute("data-progress", "3/3");
      await expect(dialog.getByRole("radio", { name: /Ada/ })).toBeChecked();
      // The team, then You; never the archived agent or the one on its own.
      await expect(dialog.locator(".onboard-choice-name")).toHaveText(["Ada", "You"]);
      await expect(dialog.getByRole("switch", { name: /Works on its own/ })).toHaveCount(0);
      // The last step has the switch that makes the agent paused; it is off.
      const wait = dialog.getByRole("switch", { name: "Wait before its first run" });
      await expect(wait).toHaveAttribute("aria-checked", "false");
      await expect(
        dialog.getByText("It is made paused. Its introduction starts when you resume it."),
      ).toBeVisible();
      await expect(
        dialog.getByText(/reading your company's memory and writing its own instructions/i),
      ).toBeVisible();
      await shoot(page, vp, "onboard-step-3");

      // Works on its own, only under You.
      await dialog.getByRole("radio", { name: /^You/ }).check({ force: true });
      const toggle = dialog.getByRole("switch", { name: /Works on its own/ });
      await toggle.click();
      await expect(toggle).toHaveAttribute("aria-checked", "true");
      await expect(dialog.getByText(/reading its own memory and writing its own instructions/)).toBeVisible();
      await shoot(page, vp, "onboard-step-3-on-its-own");
      await dialog.getByRole("radio", { name: /Ada/ }).check({ force: true });
      await expect(dialog.getByRole("switch", { name: /Works on its own/ })).toHaveCount(0);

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

      // The owner changing the instructions, in place, removes the "Written by" line.
      await instructionsSection.getByRole("button", { name: /^Instructions/ }).click();
      await instructionsSection.getByLabel("Instructions").fill("Owner updated instructions.");
      await instructionsSection.getByRole("button", { name: "Save" }).click();
      await expect(instructionsSection.getByRole("button", { name: "Save" })).toHaveCount(0);
      await expect(instructionsSection).toContainText("Owner updated instructions.");
      await expect(instructionsSection).not.toContainText(/Written by Bo on /);

      // An agent on its own gets its introduction too, about the owner.
      await openSection(page, vp.isPhone, "Team");
      await page.getByRole("main").getByRole("button", { name: "New agent" }).click();
      const own = page.getByRole("dialog");
      await own.getByLabel("Name").fill("Cy");
      await own.getByLabel("What it does").fill("Keeps my week in order");
      await own.getByRole("button", { name: "Next" }).click();
      await own.getByRole("button", { name: "Next" }).click();
      await own.getByRole("radio", { name: /^You/ }).check({ force: true });
      await own.getByRole("switch", { name: /Works on its own/ }).click();
      await own.getByRole("button", { name: "Create" }).click();
      await expect(own.getByRole("heading", { name: "Meet Cy" })).toBeVisible();
      await expect(
        own.getByText("It starts by reading its own memory and writing its own instructions."),
      ).toBeVisible();
      await own.getByRole("button", { name: "Open Cy" }).click();
      await expect(own).toBeHidden();
      await expect(page.getByTestId("agent-instructions")).toContainText(/Written by Cy on /, {
        timeout: 30_000,
      });
      const tasks = (await rpc(page, "tasks.list", { company_id: companyId })) as {
        tasks: { title: string }[];
      };
      expect(tasks.tasks.map((t) => t.title)).toContain(
        "Get to know the owner and write your instructions",
      );

      // Wait before its first run (`plan/16`): the agent is made paused, its page opens and
      // says what Resume starts, and nothing runs until then.
      await openSection(page, vp.isPhone, "Team");
      await page.getByRole("main").getByRole("button", { name: "New agent" }).click();
      const waits = page.getByRole("dialog");
      await waits.getByLabel("Name").fill("Fi");
      await waits.getByLabel("What it does").fill("Checks the numbers");
      await waits.getByRole("button", { name: "Next" }).click();
      await waits.getByRole("button", { name: "Next" }).click();
      await waits.getByRole("switch", { name: "Wait before its first run" }).click();
      await expect(waits.getByRole("switch", { name: "Wait before its first run" })).toHaveAttribute(
        "aria-checked",
        "true",
      );
      await expect(waits.getByText(/It starts by reading/)).toHaveCount(0);
      await shoot(page, vp, "onboard-step-3-wait");
      await waits.getByRole("button", { name: "Create" }).click();
      await expect(waits).toBeHidden();
      const fiMain = page.getByRole("main");
      await expect(fiMain.getByRole("heading", { level: 1, name: "Fi" })).toBeVisible();
      await expect(
        fiMain.getByText(
          "Fi is paused. Resume starts its introduction: it reads company memory and writes its instructions.",
        ),
      ).toBeVisible();
      await expect(fiMain.getByText(/is reading company memory/)).toHaveCount(0);
      await page.waitForTimeout(2_500);
      await expect(fiMain.getByText("Fi has not run yet.")).toBeVisible();
      await page.evaluate(() => window.scrollTo(0, 0));
      await shoot(page, vp, "onboard-paused-page");
      await fiMain.getByRole("button", { name: "Resume" }).click();
      await expect(page.getByTestId("agent-instructions")).toContainText(/Written by Fi on /, {
        timeout: 30_000,
      });
      await expect(fiMain.getByText(/Resume starts its introduction/)).toHaveCount(0);
      await expect(fiMain.getByRole("list", { name: "Recent runs" }).getByRole("listitem")).toHaveCount(1);

      // Check that the introduction task appears on Tasks.
      await openSection(page, vp.isPhone, "Tasks");
      await page.getByRole("link", { name: "All" }).click();
      await expect(
        // Bo's and Fi's: the same title.
        page.getByRole("main").getByText("Get to know the company and write your instructions").first(),
      ).toBeVisible({ timeout: 30_000 });

      // Check reused icons on Settings -> Agent tools.
      await page.goto(`${server.baseUrl}/settings/agent-tools`);
      await expect(page.getByTestId("agent-tools")).toBeVisible();
      await expect(page.getByTestId("tool-claude_code").locator("svg")).toBeVisible();
      await shoot(page, vp, "onboard-agent-tools");

      // Disconnect OpenCode and Pi -> 3 tools connected on Step 2 (and the two that are always
      // there), and no OpenRouter card.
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
      ).toHaveCount(5);
      await shoot(page, vp, "onboard-step-2-three");
      await threeDialog.getByRole("button", { name: "Cancel" }).click();
      await page
        .getByRole("dialog", { name: "Discard unsaved changes?" })
        .getByRole("button", { name: "Discard changes" })
        .click();
      await expect(threeDialog).toBeHidden();

      // Disconnect Cursor and Codex -> 1 tool connected: the tool step is still there, with
      // that tool chosen.
      await rpc(page, "harness.disconnect", { harness: "cursor" });
      await rpc(page, "harness.disconnect", { harness: "codex" });
      await page.reload();
      await expect(page.getByRole("main").getByRole("button", { name: "New agent" })).toBeVisible();
      await page.getByRole("button", { name: "New agent" }).click();
      const oneDialog = page.getByRole("dialog");
      await expect(oneDialog.getByText("1 of 3")).toBeVisible();
      await oneDialog.getByLabel("Name").fill("Di");
      await oneDialog.getByLabel("What it does").fill("Keeps docs current");
      await oneDialog.getByRole("button", { name: "Next" }).click();
      await expect(oneDialog.getByRole("radio", { name: "Claude Code" })).toHaveAttribute(
        "aria-checked",
        "true",
      );
      await expect(oneDialog.getByTestId("limit-note")).toContainText("five-hour and seven-day");
      await shoot(page, vp, "onboard-step-2-one");
      await oneDialog.getByRole("button", { name: "Next" }).click();
      await expect(oneDialog.getByRole("heading", { name: "Who does it report to?" })).toBeVisible();
      await expect(oneDialog.getByText("3 of 3")).toBeVisible();
      await oneDialog.getByRole("button", { name: "Cancel" }).click();
      await page
        .getByRole("dialog", { name: "Discard unsaved changes?" })
        .getByRole("button", { name: "Discard changes" })
        .click();
      await expect(oneDialog).toBeHidden();

      // No tool connected: the tool step says so, and waits for one, or for a program or a web
      // service, which need none.
      await rpc(page, "harness.disconnect", { harness: "claude_code" });
      await page.reload();
      await page.getByRole("main").getByRole("button", { name: "New agent" }).click();
      const noneDialog = page.getByRole("dialog");
      await noneDialog.getByLabel("Name").fill("Ed");
      await noneDialog.getByLabel("What it does").fill("Answers support mail");
      await noneDialog.getByRole("button", { name: "Next" }).click();
      await expect(noneDialog.getByText(/No agent tool is connected yet/)).toBeVisible();
      await expect(noneDialog.getByRole("link", { name: "Open Agent tools" })).toBeVisible();
      await expect(noneDialog.getByRole("button", { name: "Next" })).toBeDisabled();
      await shoot(page, vp, "onboard-none");
      // The keyboard reaches the cards although none is chosen: Tab from the link above them.
      const program = noneDialog.getByRole("radio", { name: "A program" });
      await noneDialog.getByRole("link", { name: "Open Agent tools" }).focus();
      await page.keyboard.press("Tab");
      await expect(program).toBeFocused();
      await page.keyboard.press("Space");
      await expect(program).toBeChecked();
      await page.keyboard.press("ArrowRight");
      await expect(noneDialog.getByRole("radio", { name: "A web service" })).toBeChecked();
      await expect(noneDialog.getByLabel("Address")).toBeVisible();
      await page.keyboard.press("ArrowLeft");
      await expect(program).toBeChecked();
      await noneDialog.getByLabel("Command").fill("./agents/reviewer.sh");
      await expect(noneDialog.getByRole("button", { name: "Next" })).toBeEnabled();
      await noneDialog.getByRole("button", { name: "Cancel" }).click();
      await page
        .getByRole("dialog", { name: "Discard unsaved changes?" })
        .getByRole("button", { name: "Discard changes" })
        .click();
      await expect(noneDialog).toBeHidden();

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
