import { expect, test, type Page } from "@playwright/test";
import { FAKE_AGENT_BIN, startZeroheadServer, type RunningServer } from "./server";
import {
  DARK_PAGES,
  LIGHT_PAGES,
  assertScreenLayout,
  ensureScreenshotDirs,
  openSection,
  rpc,
  saveScreenshot,
  watchPage,
} from "./helpers";

// Team, one agent, Memory and one memory page (plan/07 step 4) against the real server and the
// fake agent: an org of three, one agent running, one held by its budget, a change from a
// low-trust agent waiting for review, and a page with a history. Screenshots go to
// e2e/screenshots (and to ZEROHEAD_E2E_SCREENSHOT_COPY_DIR when it is set), in both themes.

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

const main = (page: Page) => page.getByRole("main");

for (const size of SIZES) {
  test(`Team, one agent, Memory and one page, at ${size.name}`, async ({ browser }) => {
    test.setTimeout(300_000);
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
        env: { ZEROHEAD_FAKE_LINES: "100", ZEROHEAD_FAKE_LINES_PER_SECOND: "2" },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await pairAndCreateCompany(page, server, "Acme Robotics");

      const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
      const company_id = companies[0]!.id;
      const { project } = await rpc<{ project: { id: string } }>(page, "projects.create", {
        company_id,
        name: "Website",
        path: server.projectDir,
      });
      const agent = async (name: string, title: string, scenario: string, extra: Record<string, unknown> = {}) =>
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
      const ada = await agent("Ada", "Engineer", "busy_log", { trust: "trusted" });
      const bo = await agent("Bo", "Designer", "complete_task", { reports_to: ada, trust: "trusted" });
      const cy = await agent("Cy", "Researcher", "write_memory", { reports_to: ada, trust: "low" });
      const task = (title: string, assignee: string) =>
        rpc(page, "tasks.create", { company_id, title, project_id: project.id, assignee_agent_id: assignee });

      // A page with a history, and one more.
      const write = (path: string, content: string, message: string) =>
        rpc(page, "memory.write", { company_id, path, content, message });
      await write("decisions/database.md", "# Database choice\n\nWe use SQLite.\n", "Record the database choice");
      await write(
        "decisions/database.md",
        "# Database choice\n\nWe use SQLite, one file per company.\n\n- Backups: copy the file.\n",
        "Say how it is stored",
      );
      await write("knowledge/refund-policy.md", "# Refund policy\n\nRefunds within 30 days.\n", "Add the refund policy");

      await task("Fix the login redirect", ada);
      await task("Tidy the invoice email", bo);
      await task("Propose a note about customers", cy);

      // ---- Team ----
      await openSection(page, size.isPhone, "Agents");
      const tree = main(page).getByRole("list", { name: "Your team" });
      await expect(tree).toBeVisible();
      await expect(tree.getByRole("link", { name: /^Ada/ })).toContainText("Leads Bo and Cy");
      await expect(tree.getByRole("link", { name: /^Bo/ })).toContainText("Reports to Ada");
      await expect(tree.getByRole("link", { name: /^Ada/ }).locator(".face[data-ring='working']")).toBeVisible({ timeout: 60_000 });
      await shoot(page, size, "team");

      // ---- One agent, running ----
      await tree.getByRole("link", { name: /^Ada/ }).click();
      await expect(main(page).getByRole("heading", { level: 1, name: "Ada" })).toBeVisible();
      await expect(main(page).getByRole("list", { name: "Recent runs" })).toContainText("Running", { timeout: 60_000 });
      await expect(main(page).getByRole("button", { name: "Run now" })).toBeVisible();
      await expect(main(page).getByRole("button", { name: /^Instructions/ })).toBeHidden();
      await expect(page.locator("#agent-new-task")).toBeVisible();
      await expect(page.getByRole("button", { name: "Add details" })).toBeVisible();
      await shoot(page, size, "agent-running");
      await main(page).getByText("Instructions and settings").click();
      await expect(main(page).getByRole("button", { name: /^Instructions/ })).toBeVisible();
      await shoot(page, size, "agent-settings-open");

      // ---- One agent, held by its budget (a limit at or below what it has spent) ----
      await expect
        .poll(async () => {
          const { runs } = await rpc<{ runs: { agent_id: string; status: string }[] }>(page, "runs.list", { company_id });
          return runs.some((r) => r.agent_id === bo && r.status === "succeeded");
        }, { timeout: 90_000 })
        .toBe(true);
      await rpc(page, "budgets.set", { company_id, scope: "agent", agent_id: bo, limit_e7: 100_000 });
      await openSection(page, size.isPhone, "Agents");
      await main(page).getByRole("link", { name: /^Bo/ }).click();
      await expect(main(page).getByRole("heading", { level: 1, name: "Bo" })).toBeVisible();
      await expect(main(page).getByRole("list", { name: "Why this agent is not running" })).toBeVisible();
      await shoot(page, size, "agent-held");
      await page.locator("#agent-new-task").fill("Check invoice layout");
      await page.locator("#agent-new-task").press("Enter");
      await expect(page.locator(".home-dock").getByRole("status")).toContainText("given to Bo.");

      // ---- Memory, with a change from a low-trust agent waiting ----
      await expect
        .poll(async () => (await rpc<{ proposals: unknown[] }>(page, "memory.proposals", { company_id })).proposals.length, {
          timeout: 90_000,
        })
        .toBeGreaterThan(0);
      await openSection(page, size.isPhone, "Memory");
      await expect(main(page).getByRole("list", { name: "Memory pages waiting for your review" })).toBeVisible();
      await expect(main(page).getByRole("list", { name: "Memory pages", exact: true })).toContainText("Database choice");
      await shoot(page, size, "memory");

      // Search finds a page by its words.
      await main(page).getByLabel("Search memory").fill("refunds");
      await expect(main(page).getByRole("list", { name: /Pages matching/ })).toContainText("Refund policy");
      await main(page).getByLabel("Search memory").fill("");

      // ---- One page with its history ----
      await main(page).getByRole("link", { name: /Database choice/ }).first().click();
      await expect(main(page).getByRole("heading", { level: 1, name: "Database choice" })).toBeVisible();
      await expect(main(page).getByRole("article")).toContainText("one file per company");
      const history = main(page).getByRole("list", { name: "History of this page" });
      await expect(history.getByRole("listitem")).toHaveCount(2);
      await shoot(page, size, "memory-page");

      // Undo asks first; cancelling changes nothing.
      await history.getByRole("button", { name: "Undo" }).first().click();
      const dialog = page.getByRole("dialog", { name: "Undo this change?" });
      await expect(dialog.getByRole("button", { name: "Undo change" })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(dialog).toBeHidden();
      await expect(history.getByRole("listitem")).toHaveCount(2);
      await expect(main(page).getByRole("article")).toContainText("one file per company");

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}
