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

async function startWithCompany(page: Page, watch: ReturnType<typeof watchPage>) {
  const server = await startZeroheadServer({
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
  return { server, companyId: companyId! };
}

async function openNewAgent(page: Page) {
  await page.getByRole("main").getByRole("button", { name: "New agent" }).click();
  const sheet = page.getByRole("dialog", { name: "New agent" });
  await expect(sheet).toBeVisible();
  return sheet;
}

/** Closes the sheet with its close mark, discarding what was typed. */
async function discard(page: Page, name: string) {
  const sheet = page.getByRole("dialog", { name: "New agent" });
  await sheet.getByRole("button", { name: "Close" }).click();
  await page
    .getByRole("dialog", { name: `Discard ${name}?` })
    .getByRole("button", { name: "Discard" })
    .click();
  await expect(sheet).toBeHidden();
}

for (const vp of VIEWPORTS) {
  test(`creates agents through the New agent sheet and runs their introductions, at ${vp.name}`, async ({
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
      const started = await startWithCompany(page, watch);
      server = started.server;
      // One agent on the team, one archived and one on its own: only the first takes reports.
      await rpc(page, "agents.create", {
        company_id: started.companyId,
        name: "Ada",
        title: "Principal Engineer",
        adapter: "claude_code",
      });
      const old = (await rpc(page, "agents.create", {
        company_id: started.companyId,
        name: "Old",
        title: "Retired helper",
        adapter: "claude_code",
      })) as { agent: { id: string } };
      await rpc(page, "agents.archive", { company_id: started.companyId, agent_id: old.agent.id });
      await rpc(page, "agents.create", {
        company_id: started.companyId,
        name: "Solo",
        title: "Keeps the owner's notes",
        adapter: "claude_code",
        independent: true,
      });

      await openSection(page, vp.isPhone, "Team");
      await expect(page.getByRole("main").getByRole("link", { name: /Ada/ })).toBeVisible();

      // The sheet: small and centred on a desktop, from the bottom on a phone.
      const sheet = await openNewAgent(page);
      // Measured once the opening motion (4 px) has settled.
      await expect
        .poll(async () => {
          const box = (await sheet.boundingBox())!;
          return vp.isPhone
            ? Math.round(box.width) === vp.width && Math.round(box.y + box.height) === vp.height
            : box.width <= 441 && Math.abs(box.x + box.width / 2 - vp.width / 2) < 2;
        })
        .toBe(true);
      await expect(sheet.getByLabel("Name")).toBeFocused();
      for (const gone of ["Cancel", "Back", "Next"]) {
        await expect(sheet.getByRole("button", { name: gone })).toHaveCount(0);
      }
      await expect(sheet.getByRole("button", { name: "Create" })).toBeDisabled();

      await sheet.getByLabel("Name").fill("Bo");
      await sheet.getByLabel("What it does").fill("Builds and tests backend services");
      await expect(sheet.locator(".face")).toHaveText("B");
      const chips = sheet.getByRole("radiogroup", { name: "Runs on" });
      // The five connected tools, and OpenRouter (Pi and OpenCode are connected, `plan/15`).
      await expect(chips.getByRole("radio")).toHaveCount(6);
      await expect(chips.getByRole("radio", { name: "OpenRouter" })).toBeVisible();
      await expect(chips.getByRole("radio", { name: "Claude Code" })).toHaveAttribute(
        "aria-checked",
        "true",
      );
      await expect(sheet.getByTestId("limit-note")).toContainText("five-hour and seven-day");
      await shoot(page, vp, "new-agent-five");

      // Reports to: You, then the team; never the archived agent or the one on its own.
      await sheet.getByRole("button", { name: /Reports to You/ }).click();
      const menu = page.getByRole("menu");
      await expect(menu.getByRole("menuitemradio")).toHaveText(["You", "Ada"]);
      await shoot(page, vp, "new-agent-reports-open");
      await page.keyboard.press("Escape");
      await expect(menu).toBeHidden();
      await expect(sheet).toBeVisible();

      // Works on its own, under You.
      const toggle = sheet.getByRole("switch", { name: /Works on its own/ });
      await toggle.click();
      await expect(toggle).toHaveAttribute("aria-checked", "true");
      await shoot(page, vp, "new-agent-on-its-own");
      await toggle.click();
      await expect(toggle).toHaveAttribute("aria-checked", "false");

      // Create: the sheet closes and Bo's page opens; the introduction writes its instructions.
      await sheet.getByRole("button", { name: "Create" }).click();
      await expect(sheet).toBeHidden();
      await expect(page).toHaveURL(/\/agents\/[^/]+$/);
      await expect(page.getByRole("dialog")).toHaveCount(0);
      const instructions = page.getByTestId("agent-instructions");
      await expect(instructions).toContainText(
        /Bo is reading company memory and writing its instructions\.|Written by Bo on /,
      );
      await expect(instructions).toContainText(/Written by Bo on /, { timeout: 30_000 });
      await expect(instructions).toContainText("Keep pull requests small and tested.");
      await shoot(page, vp, "new-agent-page");

      // An agent on its own gets its introduction too.
      await openSection(page, vp.isPhone, "Team");
      const own = await openNewAgent(page);
      await own.getByLabel("Name").fill("Cy");
      await own.getByLabel("What it does").fill("Keeps my week in order");
      await own.getByRole("switch", { name: /Works on its own/ }).click();
      await own.getByLabel("What it does").press("Enter");
      await expect(own).toBeHidden();
      await expect(page.getByTestId("agent-instructions")).toContainText(/Written by Cy on /, {
        timeout: 30_000,
      });
      const tasks = (await rpc(page, "tasks.list", { company_id: started.companyId })) as {
        tasks: { title: string }[];
      };
      expect(tasks.tasks.map((t) => t.title)).toContain(
        "Get to know the owner and write your instructions",
      );

      // One tool connected: the words, not a chip.
      for (const harness of ["codex", "cursor", "opencode", "pi"]) {
        await rpc(page, "harness.disconnect", { harness });
      }
      await page.goto(`${server.baseUrl}/agents`);
      const one = await openNewAgent(page);
      await expect(one.getByText("Runs on Claude Code")).toBeVisible();
      await expect(one.getByRole("radiogroup")).toHaveCount(0);
      await one.getByLabel("Name").fill("Di");
      await one.getByLabel("What it does").fill("Keeps docs current");
      await shoot(page, vp, "new-agent-one");
      await discard(page, "Di");

      // No tool connected: a link to Agent tools, and Create still works.
      await rpc(page, "harness.disconnect", { harness: "claude_code" });
      await page.reload();
      const none = await openNewAgent(page);
      await expect(none.getByRole("link", { name: "Connect a tool first" })).toBeVisible();
      await none.getByLabel("Name").fill("Ed");
      await none.getByLabel("What it does").fill("Answers support mail");
      await expect(none.getByRole("button", { name: "Create" })).toBeEnabled();
      await shoot(page, vp, "new-agent-none");
      await discard(page, "Ed");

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

test("the plus beside Agents in the sidebar opens the New agent sheet from any screen", async ({ browser }) => {
  ensureScreenshotDirs();
  let server: RunningServer | null = null;
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "dark" });
  const page = await context.newPage();
  const watch = watchPage(page);
  try {
    server = (await startWithCompany(page, watch)).server;
    const plus = page.getByRole("complementary").getByRole("link", { name: "New agent" });
    await expect(plus).toBeVisible();
    await saveScreenshot(page, "sidebar-new-agent-dark.png");
    await plus.click();
    const sheet = page.getByRole("dialog", { name: "New agent" });
    await expect(sheet).toBeVisible();
    // Nothing typed: Esc closes it without asking.
    await page.keyboard.press("Escape");
    await expect(sheet).toBeHidden();

    // Again while already on Team: the same press opens it.
    await expect(page).toHaveURL(/\/agents$/);
    await plus.click();
    await expect(page.getByRole("dialog", { name: "New agent" })).toBeVisible();

    watch.assertClean();
  } finally {
    await context.close();
    if (server) {
      await server.stop();
      server.cleanup();
    }
  }
});
