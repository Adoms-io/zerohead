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
  createAgent,
} from "./helpers";

// Agent tools against the real server and the stand-in program: nothing is connected after an
// update, an agent whose tool is not connected starts no run, and pressing Connect (the program
// found by its path) lets the waiting task run. No real agent tool is on the server's PATH.

const SIZES = [
  { name: "desktop", width: 1280, height: 800, isPhone: false },
  { name: "phone", width: 360, height: 780, isPhone: true },
] as const;
type Size = (typeof SIZES)[number];

/** Light, then dark, screenshots, with the layout checked in each. */
async function shoot(page: Page, size: Size, name: string) {
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await expect(page.locator("body")).toHaveCSS(
      "background-color",
      scheme === "light" ? LIGHT_PAGES : DARK_PAGES,
    );
    await assertScreenLayout(page, `${size.name}-${name}-${scheme}`, size);
    await saveScreenshot(page, `${name}-${size.name}-${scheme}.png`);
  }
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
}

for (const size of SIZES) {
  test(`an agent tool is installed and connected on purpose, at ${size.name}`, async ({ browser }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: size.width, height: size.height },
      colorScheme: "light",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      server = await startZeroheadServer({ connectHarnesses: false });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await page.getByLabel("Company name").fill("Acme Robotics");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

      // An agent whose tool is not connected.
      await openSection(page, size.isPhone, "Team");
      // The steps say so on the tool step, and still offer a program and a web service.
      await page.getByRole("button", { name: "New agent" }).click();
      const steps = page.getByRole("dialog");
      await steps.getByLabel("Name").fill("Ada");
      await steps.getByLabel("What it does").fill("Engineer");
      await steps.getByRole("button", { name: "Next" }).click();
      await expect(
        steps.getByText("No agent tool is connected yet. Connect one first so this agent can run."),
      ).toBeVisible();
      await expect(steps.getByRole("link", { name: /Agent tools/ })).toBeVisible();
      await expect(steps.getByRole("radio", { name: "A program" })).toBeVisible();
      await expect(steps.getByRole("radio", { name: "A web service" })).toBeVisible();
      await expect(steps.getByRole("button", { name: "Create" })).toBeDisabled();
      await steps.getByRole("button", { name: "Cancel" }).click();
      await page
        .getByRole("dialog", { name: "Discard unsaved changes?" })
        .getByRole("button", { name: "Discard changes" })
        .click();
      await expect(steps).toBeHidden();
      await createAgent(page, { name: "Ada", title: "Engineer", command: FAKE_AGENT_BIN });
      await page.getByRole("main").getByRole("link", { name: /^Ada/ }).click();
      await expect(page.getByRole("button", { name: "Run now" })).toBeDisabled();
      await expect(page.getByRole("main").getByTestId("tool-notice")).toContainText(
        "Connect Claude Code first.",
      );

      // Home says so, once, plainly.
      await openSection(page, size.isPhone, "Home");
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One thing needs you.");
      expect(await page.locator("html").getAttribute("data-agents-state")).toBe("needs");
      const main = page.getByRole("main");
      await expect(main.getByText("Claude Code", { exact: true })).toBeVisible();
      await expect(main.getByText(/Ada waits for it and will not start a run/)).toBeVisible();
      await shoot(page, size, "agent-tools-home-needs");

      // A task for Ada does not start a run.
      await page.getByLabel("New task").fill("Ship the thing");
      await page.getByLabel("New task").press("Enter");
      const dialog = page.getByRole("dialog", { name: "New task" });
      await dialog.getByLabel("Assignee").selectOption({ label: "Ada — Engineer" });
      await dialog.getByRole("button", { name: "Create task" }).click();
      await expect(dialog).toBeHidden();
      await page.waitForTimeout(2_500);
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One thing needs you.");
      await expect(page.getByRole("region", { name: "Running now" })).toHaveCount(0);

      // The list: one quiet row per tool. Nothing is installed (the server's PATH has no agent
      // tool), and nothing but the row shows until Details or Install is pressed.
      await main.getByRole("link", { name: "Open Agent tools" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "Agent tools" })).toBeVisible();
      for (const name of ["claude_code", "codex", "cursor", "opencode", "pi"]) {
        await expect(page.getByTestId(`tool-${name}`)).toBeVisible();
      }
      const claude = page.getByTestId("tool-claude_code");
      await expect(claude.getByTestId("tool-state")).toHaveText("Not installed");
      await expect(claude.getByLabel("Claude Code install command", { exact: true })).toBeHidden();
      await shoot(page, size, "agent-tools-list");

      // Install shows the vendor's exact command first; it is not run.
      await claude.getByRole("button", { name: "Install Claude Code" }).click();
      await expect(claude.getByLabel("Claude Code install command", { exact: true })).toContainText(
        "curl -fsSL https://claude.ai/install.sh | bash",
      );
      await expect(claude.getByText(/the vendor's own installer/)).toBeVisible();
      await expect(claude.getByRole("button", { name: "Run the installer" })).toBeVisible();
      await shoot(page, size, "agent-tools-install");
      await claude.getByRole("button", { name: "Cancel" }).click();

      // Connect the program found by its path (under Details, which the Install press opened).
      await claude.getByLabel(/Give its full path/).fill(FAKE_AGENT_BIN);
      await claude.getByRole("button", { name: "Connect", exact: true }).click();
      await expect(claude.getByTestId("tool-state")).toHaveText(
        "Connected · fake-agent 1.0.0 (stand-in) · signed in",
      );
      await expect(claude.getByText(/adds nothing to Claude Code's own settings/)).toBeVisible();
      await claude.getByText("Details", { exact: true }).click();
      await shoot(page, size, "agent-tools-connected");

      // The waiting task runs now, and finishes.
      await openSection(page, size.isPhone, "Home");
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("All quiet.", { timeout: 60_000 });
      await expect(page.getByRole("region", { name: "Finished today" })).toContainText(
        "Ada worked on Ship the thing",
      );

      // Disconnect asks first and says what stops. The program stays where it is, so the row says
      // "Installed, not connected" and Connect is offered again.
      await page.goto(`${server.baseUrl}/settings/agent-tools`);
      const again = page.getByTestId("tool-claude_code");
      await again.getByRole("button", { name: "Disconnect Claude Code" }).click();
      await expect(again.getByText(/start no new run until you connect it again/)).toBeVisible();
      await again.getByRole("button", { name: "Disconnect Claude Code" }).click();
      await expect(again.getByTestId("tool-state")).toHaveText("Installed, not connected");
      await expect(again.getByRole("button", { name: "Connect Claude Code" })).toBeVisible();
      await openSection(page, size.isPhone, "Home");
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One thing needs you.");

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
