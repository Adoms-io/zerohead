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

// Teams (plan/22 milestone 1) against the real server: a CTO with Design and Developers under it,
// Frontend and Backend inside Developers. Two teams are made through New team, one person is moved
// on their own page, and the Team page, the sidebar, one agent and Tasks by agent are pictured in
// both themes. Every agent is made paused, so nothing runs. Screenshots go to e2e/screenshots (and
// to ZEROHEAD_E2E_SCREENSHOT_COPY_DIR when it is set).

const SIZES = [
  { name: "desktop", width: 1280, height: 800, isPhone: false },
  { name: "phone", width: 360, height: 780, isPhone: true },
] as const;
type Size = (typeof SIZES)[number];

const main = (page: Page) => page.getByRole("main");

async function shoot(page: Page, size: Size, name: string) {
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await expect(page.locator("body")).toHaveCSS("background-color", LIGHT_PAGES);
  await assertScreenLayout(page, `${size.name}-${name}-light`, size);
  await saveScreenshot(page, `teams-${name}-${size.name}-light.png`);
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await expect(page.locator("body")).toHaveCSS("background-color", DARK_PAGES);
  await assertScreenLayout(page, `${size.name}-${name}-dark`, size);
  await saveScreenshot(page, `teams-${name}-${size.name}-dark.png`);
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
}

async function newTeam(page: Page, name: string, under: string) {
  await main(page).getByRole("button", { name: "New team" }).click();
  const sheet = page.getByRole("dialog");
  await sheet.getByLabel("Name").fill(name);
  await sheet.getByLabel("Sits under").selectOption({ label: under });
  await sheet.getByRole("button", { name: "Create team" }).click();
  await expect(sheet).toBeHidden();
}

for (const size of SIZES) {
  test(`Teams: Design and Developers under a CTO, at ${size.name}`, async ({ browser }) => {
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
      server = await startZeroheadServer();
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await page.getByLabel("Company name").fill("Acme Robotics");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

      const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
      const company_id = companies[0]!.id;
      const agent = async (name: string, title: string, extra: Record<string, unknown> = {}) =>
        (
          await rpc<{ agent: { id: string } }>(page, "agents.create", {
            company_id,
            name,
            title,
            adapter: "claude_code",
            adapter_config: { command: FAKE_AGENT_BIN },
            trust: "trusted",
            paused: true,
            ...extra,
          })
        ).agent.id;
      const cora = await agent("Cora", "CTO");
      const dee = await agent("Dee", "Designer", { reports_to: cora });
      const fay = await agent("Fay", "Frontend engineer", { reports_to: cora });
      const ben = await agent("Ben", "Backend engineer", { reports_to: cora });

      // ---- Two teams through New team ----
      await openSection(page, size.isPhone, "Agents");
      await newTeam(page, "Design", "Cora");
      await newTeam(page, "Developers", "Cora");
      const { teams } = await rpc<{ teams: { id: string; name: string }[] }>(page, "teams.list", { company_id });
      const teamId = (name: string) => teams.find((t) => t.name === name)!.id;
      const developers = teamId("Developers");
      const made = async (name: string) =>
        (await rpc<{ team: { id: string } }>(page, "teams.create", { company_id, name, place: { team_id: developers } })).team.id;
      const frontend = await made("Frontend");
      const backend = await made("Backend");
      await rpc(page, "agents.update", { company_id, agent_id: fay, team_id: frontend });
      await rpc(page, "agents.update", { company_id, agent_id: ben, team_id: backend });

      for (const [title, who] of [
        ["Draw the settings screen", dee],
        ["Build the settings screen", fay],
        ["Store the settings", ben],
        ["Plan the quarter", cora],
      ] as const) {
        await rpc(page, "tasks.create", { company_id, title, assignee_agent_id: who });
      }

      // ---- Dee joins Design on its own page ----
      await main(page).getByRole("link", { name: /^Dee/ }).click();
      await expect(main(page).getByRole("heading", { level: 1, name: "Dee" })).toBeVisible();
      await main(page).getByText("Instructions and settings").click();
      await main(page).getByRole("button", { name: /^Team/ }).click();
      await main(page).getByLabel("Team").selectOption({ label: "Design" });
      await main(page).getByRole("button", { name: "Save" }).click();
      await expect(main(page).getByRole("button", { name: /^Team/ })).toContainText("Design");
      // In a team, Reports to is not a choice: it says who, and through which team.
      await expect(main(page).getByRole("button", { name: /^Reports to/ })).toHaveCount(0);
      await expect(main(page).getByText(/Reports to Cora, through Design/)).toBeVisible();
      await shoot(page, size, "agent");

      // ---- The Team page ----
      await openSection(page, size.isPhone, "Agents");
      const tree = main(page).getByRole("list", { name: "Your team" });
      await expect(tree.getByRole("button", { name: /^Team Design/ })).toContainText("under Cora");
      await expect(tree.getByRole("button", { name: /^Team Frontend/ })).toBeVisible();
      await expect(tree.getByRole("button", { name: /^Team Backend/ })).toBeVisible();
      await shoot(page, size, "team");
      if (!size.isPhone) {
        // The sidebar names each team over its people.
        await expect(page.getByRole("list", { name: /Frontend/ })).toContainText("Fay");
      }

      // ---- One team's sheet ----
      await tree.getByRole("button", { name: /^Team Developers/ }).click();
      await expect(page.getByRole("dialog")).toBeVisible();
      await shoot(page, size, "team-sheet");
      await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();

      // ---- Tasks, by agent, grouped by team ----
      await openSection(page, size.isPhone, "Tasks");
      await expect(main(page).getByRole("heading", { name: "Design" })).toBeVisible();
      await expect(main(page).getByText("Store the settings")).toBeVisible();
      await shoot(page, size, "tasks");

      // ---- Milestone 2: a team budget, on Spending's By team ----
      await openSection(page, size.isPhone, "Spending");
      const byTeam = main(page).getByRole("region", { name: "By team" });
      await expect(byTeam).toContainText("Developers");
      // A budget set elsewhere shows at once: budget.updated (API level 23), no reload.
      await rpc(page, "budgets.set", { company_id, scope: "team", team_id: developers, limit_e7: 500_000_000 });
      await expect(byTeam.getByRole("button", { name: "Change budget for Developers" })).toBeVisible();
      await byTeam.scrollIntoViewIfNeeded();
      await shoot(page, size, "spending");

      // ---- A team held by its budget: one line on Home that raises that budget ----
      const design = teamId("Design");
      const designBudget = (
        await rpc<{ budget: { id: string } }>(page, "budgets.set", {
          company_id,
          scope: "team",
          team_id: design,
          limit_e7: 0,
        })
      ).budget.id;
      await openSection(page, size.isPhone, "Home");
      const held = page.getByRole("region", { name: "What needs you" });
      await expect(held).toContainText("Design has used up its budget, and its agents are held.");
      await shoot(page, size, "home-team-budget");
      await held.getByRole("button", { name: "Raise Design’s budget" }).click();
      await expect(page.getByRole("dialog", { name: "Raise Design's budget" })).toBeVisible();
      await page.getByRole("dialog").getByRole("button", { name: "Cancel" }).click();
      await rpc(page, "budgets.delete", { company_id, budget_id: designBudget });
      // With nothing else waiting, the whole region goes.
      await expect(main(page).getByText("Design has used up its budget")).toHaveCount(0);

      // ---- Milestone 3: a task given to Design, whose agent above is paused, waits on the owner ----
      const given = (
        await rpc<{ task: { id: string } }>(page, "tasks.create", {
          company_id,
          title: "Pick a palette",
          assignee_team_id: design,
        })
      ).task.id;
      await openSection(page, size.isPhone, "Home");
      const needs = page.getByRole("region", { name: "What needs you" });
      await expect(needs).toContainText("Pick an agent in Design.");
      await shoot(page, size, "home-team-task");
      await needs.getByRole("link", { name: "Pick an agent" }).click();
      await expect(page).toHaveURL(new RegExp(`/tasks/${given}$`));
      await expect(main(page).getByText(/Given to Design/).first()).toBeVisible();
      await shoot(page, size, "team-task");

      // ---- Milestone 4: a page in Design's memory is named by its team ----
      await rpc(page, "memory.write", {
        company_id,
        path: `teams/${design}/palette.md`,
        content: "# Palette\n\nStone, water and light.\n",
        message: "Record the palette",
      });
      await openSection(page, size.isPhone, "Memory");
      await expect(main(page).getByText(/teams\/Design\/palette\.md|teams \/ Design/).first()).toBeVisible();
      await shoot(page, size, "memory");

      // ---- The owner makes a page in Design's folder from New page ----
      await main(page).getByRole("link", { name: "New page" }).click();
      await main(page).getByLabel("Folder").selectOption(`teams/${design}`);
      await main(page).getByLabel("File name").fill("type");
      await expect(main(page).getByText("Will be saved as teams/Design/type.md")).toBeVisible();
      await main(page).getByLabel("Markdown content").fill("# Type\n\nFigtree for text.\n");
      await shoot(page, size, "memory-new-team");
      await main(page).getByRole("button", { name: "Create page" }).click();
      await expect(page).toHaveURL(new RegExp(`/memory/page/teams/${design}/type\\.md$`));

      // Nothing ran: every agent is paused and teams wake nobody.
      const { runs } = await rpc<{ runs: unknown[] }>(page, "runs.list", { company_id });
      expect(runs).toHaveLength(0);
      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}
