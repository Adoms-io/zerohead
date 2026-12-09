import { expect, test, type Page } from "@playwright/test";
import { startZeroheadServer, type RunningServer } from "./server";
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

// Archiving and deleting an agent (plan/12) against the real server: archive Bo (its task is
// handed back and Cy moves up to Ada), restore it, archive it again and delete it for good. No
// agent tool is connected, so nothing runs. Screenshots go to e2e/screenshots, in both themes.

const SIZES = [
  { name: "desktop", width: 1280, height: 800, isPhone: false },
  { name: "phone", width: 360, height: 780, isPhone: true },
] as const;
type Size = (typeof SIZES)[number];

async function shoot(page: Page, size: Size, name: string) {
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await expect(page.locator("body")).toHaveCSS("background-color", LIGHT_PAGES);
  await assertScreenLayout(page, `${size.name}-${name}-light`, size);
  await saveScreenshot(page, `archive-${name}-${size.name}-light.png`);
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await expect(page.locator("body")).toHaveCSS("background-color", DARK_PAGES);
  await assertScreenLayout(page, `${size.name}-${name}-dark`, size);
  await saveScreenshot(page, `archive-${name}-${size.name}-dark.png`);
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
}

const main = (page: Page) => page.getByRole("main");

for (const size of SIZES) {
  test(`Archive, restore, archive and delete an agent, at ${size.name}`, async ({ browser }) => {
    test.setTimeout(240_000);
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
      server = await startZeroheadServer({ connectHarnesses: false });
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await page.getByLabel("Company name").fill("Acme Robotics");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

      const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
      const company_id = companies[0]!.id;
      const agent = async (name: string, reports_to?: string) =>
        (
          await rpc<{ agent: { id: string } }>(page, "agents.create", {
            company_id,
            name,
            title: "Engineer",
            adapter: "claude_code",
            ...(reports_to ? { reports_to } : {}),
          })
        ).agent.id;
      const ada = await agent("Ada");
      const bo = await agent("Bo", ada);
      await agent("Cy", bo);
      await rpc(page, "tasks.create", { company_id, title: "Write the pricing page", assignee_agent_id: bo });

      const sideAgents = page.locator(size.isPhone ? ".strip-agents" : ".side .agents");
      const openBo = async () => {
        await openSection(page, size.isPhone, "Agents");
        await main(page).getByRole("list", { name: "Your team" }).getByRole("link", { name: /^Bo/ }).click();
        await expect(main(page).getByRole("heading", { level: 1, name: "Bo" })).toBeVisible();
      };

      // ---- Archive: the question says exactly what happens; Go back changes nothing ----
      await openBo();
      await main(page).getByRole("button", { name: "Archive" }).click();
      let dialog = page.getByRole("dialog", { name: "Archive Bo?" });
      await expect(dialog).toContainText(
        "Bo stops working. Its open task becomes unassigned and Ada now manages Cy.",
      );
      await expect(dialog).toContainText("until then you can restore it.");
      await shoot(page, size, "archive-question");
      await dialog.getByRole("button", { name: "Go back" }).click();
      await expect(dialog).toBeHidden();
      await expect(main(page).getByRole("button", { name: "Run now" })).toBeVisible();

      await main(page).getByRole("button", { name: "Archive" }).click();
      dialog = page.getByRole("dialog", { name: "Archive Bo?" });
      await dialog.getByRole("button", { name: "Archive", exact: true }).click();
      await expect(dialog).toBeHidden();
      const banner = main(page).getByRole("status", { name: "Archived" });
      await expect(banner).toContainText("Deleted for good on");
      await expect(main(page).getByRole("button", { name: "Run now" })).toHaveCount(0);
      await expect(sideAgents).not.toContainText("Bo");
      await shoot(page, size, "agent-archived");

      const { tasks } = await rpc<{ tasks: { title: string; assignee_agent_id: string | null }[] }>(
        page,
        "tasks.list",
        { company_id },
      );
      expect(tasks.find((t) => t.title === "Write the pricing page")?.assignee_agent_id).toBeNull();

      // ---- Team: the archive is a collapsed row at the end ----
      await openSection(page, size.isPhone, "Agents");
      const team = main(page).getByRole("list", { name: "Your team" });
      await expect(team.getByRole("link", { name: /^Cy/ })).toContainText("Reports to Ada");
      await expect(team).not.toContainText("Bo");
      await main(page).getByText("Archived (1)").click();
      const archive = main(page).getByRole("list", { name: "Archived agents" });
      await expect(archive.getByRole("link", { name: /^Bo/ })).toContainText("Deleted for good on");
      await shoot(page, size, "team-archived");

      // ---- Restore: back, paused, waking nothing ----
      await archive.getByRole("link", { name: /^Bo/ }).click();
      await main(page).getByRole("button", { name: "Restore" }).click();
      await expect(main(page).getByRole("status", { name: "Archived" })).toHaveCount(0);
      await expect(main(page).getByRole("button", { name: "Resume" })).toBeVisible();
      await expect(sideAgents).toContainText("Bo");
      const { runs } = await rpc<{ runs: unknown[] }>(page, "runs.list", { company_id });
      expect(runs).toHaveLength(0);

      // ---- Archive again, then Delete now ----
      await main(page).getByRole("button", { name: "Archive" }).click();
      await page.getByRole("dialog", { name: "Archive Bo?" }).getByRole("button", { name: "Archive", exact: true }).click();
      await main(page).getByRole("button", { name: "Delete now" }).click();
      dialog = page.getByRole("dialog", { name: "Delete Bo for good?" });
      await expect(dialog).toContainText("Past runs and costs keep its name.");
      await shoot(page, size, "delete-question");
      await dialog.getByRole("button", { name: "Delete for good" }).click();
      await expect(page).toHaveURL(/\/agents$/);
      await expect(main(page).getByText(/^Archived \(/)).toHaveCount(0);
      await expect(main(page).getByRole("list", { name: "Your team" })).not.toContainText("Bo");
      const { agent: gone } = await rpc<{ agent: { deleted_at?: number } }>(page, "agents.get", {
        company_id,
        agent_id: bo,
      });
      expect(gone.deleted_at).toBeGreaterThan(0);

      // Past records still name it: the activity log says "Bo, deleted".
      await openSection(page, size.isPhone, "Activity");
      await expect(main(page).getByRole("link", { name: "Bo, deleted" }).first()).toBeVisible();

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}
