import { expect, test, type Page } from "@playwright/test";
import { FAKE_AGENT_BIN, startZeroheadServer, type RunningServer } from "./server";
import {
  keepAgentSettingsOpen,
  DARK_PAGES,
  LIGHT_PAGES,
  assertScreenLayout,
  ensureScreenshotDirs,
  openSection,
  rpc,
  saveScreenshot,
  watchPage,
} from "./helpers";

// An agent that works on its own (plan/14) against the real server and the fake agent: Team's
// "On their own" group, the agent's page with its Memory section, its own memory screens, a
// proposal from it in its own memory counted on Home, and company memory left without its pages.
// Screenshots go to e2e/screenshots (and ZEROHEAD_E2E_SCREENSHOT_COPY_DIR), in both themes.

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

const main = (page: Page) => page.getByRole("main");

for (const size of SIZES) {
  test(`An agent on its own: Team, its page, its memory and Home, at ${size.name}`, async ({ browser }) => {
    test.setTimeout(300_000);
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: size.width, height: size.height },
      colorScheme: "light",
    });
    await keepAgentSettingsOpen(context);
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      server = await startZeroheadServer();
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await pairAndCreateCompany(page, server, "Acme Robotics");

      const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
      const company_id = companies[0]!.id;
      const { project } = await rpc<{ project: { id: string } }>(page, "projects.create", {
        company_id,
        name: "Errands",
        path: server.projectDir,
      });
      const agent = async (name: string, title: string, scenario: string, extra: Record<string, unknown>) =>
        (
          await rpc<{ agent: { id: string } }>(page, "agents.create", {
            company_id,
            name,
            title,
            adapter: "claude_code",
            adapter_config: { command: FAKE_AGENT_BIN, env: { ZEROHEAD_FAKE_SCENARIO: scenario } },
            ...extra,
          })
        ).agent.id;
      await agent("Ada", "Engineer", "text_only", { trust: "trusted" });
      const sol = await agent("Sol", "Assistant", "write_memory", { trust: "low", independent: true });

      // One page in company memory, one in Sol's own.
      await rpc(page, "memory.write", {
        company_id,
        path: "decisions/database.md",
        content: "# Database choice\n\nWe use SQLite.\n",
        message: "Record the database choice",
      });
      await rpc(page, "memory.write", {
        company_id,
        agent_id: sol,
        path: "knowledge/owner.md",
        content: "# About the owner\n\nLikes short answers in the morning.\n",
        message: "Note the owner",
      });

      // Sol proposes a page; being low trust, it waits in Sol's own memory.
      await rpc(page, "tasks.create", { company_id, title: "Note what you learned", project_id: project.id, assignee_agent_id: sol });
      await expect
        .poll(
          async () =>
            (await rpc<{ proposals: unknown[] }>(page, "memory.proposals", { company_id, agent_id: sol })).proposals.length,
          { timeout: 90_000 },
        )
        .toBeGreaterThan(0);
      expect((await rpc<{ proposals: unknown[] }>(page, "memory.proposals", { company_id })).proposals).toHaveLength(0);

      // ---- Home counts it, and Read it opens Sol's memory ----
      await openSection(page, size.isPhone, "Home");
      const readIt = main(page).locator(`a[href="/agents/${sol}/memory/proposals"]`);
      await expect(readIt).toBeVisible({ timeout: 30_000 });
      await shoot(page, size, "own-home");

      // ---- Team: Sol is on its own, after the tree ----
      await openSection(page, size.isPhone, "Agents");
      const tree = main(page).getByRole("list", { name: "Your team" });
      await expect(tree.getByRole("link", { name: /^Ada/ })).toBeVisible();
      await expect(tree.getByRole("link", { name: /^Sol/ })).toHaveCount(0);
      const own = main(page).getByTestId("on-their-own");
      await expect(own.getByRole("heading", { name: "On their own" })).toBeVisible();
      await expect(own.getByRole("link", { name: /^Sol/ })).toContainText("Works for you, with its own memory.");
      await shoot(page, size, "own-team");

      // ---- Sol's page: its Memory section ----
      await own.getByRole("link", { name: /^Sol/ }).click();
      await expect(main(page).getByRole("heading", { level: 1, name: "Sol" })).toBeVisible();
      const memory = main(page).getByTestId("agent-memory");
      await expect(memory).toBeVisible();
      await shoot(page, size, "own-agent");

      // ---- Its own memory: its page, not the company's, and the proposal waiting ----
      await memory.getByRole("link", { name: "Open its memory" }).click();
      const pages = main(page).getByRole("list", { name: "Memory pages", exact: true });
      await expect(pages).toContainText("About the owner");
      await expect(pages).not.toContainText("Database choice");
      await expect(main(page).getByRole("list", { name: "Memory pages waiting for your review" })).toBeVisible();
      await shoot(page, size, "own-memory");

      await pages.getByRole("link", { name: /About the owner/ }).click();
      await expect(main(page).getByRole("article")).toContainText("Likes short answers");
      await shoot(page, size, "own-memory-page");

      // ---- Company memory does not show Sol's pages ----
      await openSection(page, size.isPhone, "Memory");
      const companyPages = main(page).getByRole("list", { name: "Memory pages", exact: true });
      await expect(companyPages).toContainText("Database choice");
      await expect(companyPages).not.toContainText("About the owner");
      await expect(companyPages).not.toContainText("fake-agent-note");

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}
