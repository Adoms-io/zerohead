import { expect, test } from "@playwright/test";
import { assertScreenLayout, ensureScreenshotDirs, openSection, rpc, saveScreenshot, watchPage } from "./helpers";
import { FAKE_AGENT_BIN, startZeroheadServer } from "./server";

test("Alpine shows live company work on desktop and phone, then switches back to Classic", async ({ browser }) => {
  ensureScreenshotDirs();
  const server = await startZeroheadServer({
    env: { ZEROHEAD_FAKE_APPROVAL_TITLE: "Publish the release notes", ZEROHEAD_FAKE_COST_USD: "3.50" },
  });
  const desktop = { name: "desktop", width: 1440, height: 960, isPhone: false };
  const phone = { name: "phone", width: 390, height: 844, isPhone: true };
  const context = await browser.newContext({
    viewport: desktop,
    colorScheme: "light",
    reducedMotion: "reduce",
  });
  try {
    const page = await context.newPage();
    const watch = watchPage(page);
    watch.setAllowedHost(new URL(server.baseUrl).host);
    await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
    await page.getByLabel("Company name").fill("Fieldnotes");
    await page.getByRole("button", { name: "Create company" }).click();
    await expect(page.getByRole("heading", { name: "All quiet." })).toBeVisible();

    const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
    const company_id = companies[0]!.id;
    await rpc(page, "budgets.set", { company_id, scope: "company", limit_e7: 100_000_000 });
    for (const [name, title, scenario, task] of [
      ["Mira", "Researcher", "spend", "Summarize feedback from the beta"],
      ["Ada", "Editor", "ask_approval", "Prepare the December release notes"],
      ["Eli", "Engineer", "hang", "Check the new onboarding flow"],
    ]) {
      const { agent } = await rpc<{ agent: { id: string } }>(page, "agents.create", {
        company_id,
        name,
        title,
        adapter: "claude_code",
        adapter_config: { command: FAKE_AGENT_BIN, env: { ZEROHEAD_FAKE_SCENARIO: scenario } },
      });
      await rpc(page, "tasks.create", { company_id, title: task, assignee_agent_id: agent.id });
    }

    await openSection(page, false, "Settings");
    const alpine = page.getByRole("button", { name: "Switch to Alpine" });
    const classic = page.getByRole("button", { name: "Switch to Classic" });
    await page.evaluate(() => document.fonts.ready);
    const headerLayout = () => page.locator(".workspace-bar button, #appearance [role=group] button").evaluateAll(
      (elements) => elements.map((el) => {
        const { x, width } = el.getBoundingClientRect();
        return [x, width];
      }),
    );
    await expect(alpine).toBeVisible();
    const layout = await headerLayout();
    await alpine.click();
    await expect(classic).toBeVisible();
    expect(await headerLayout()).toEqual(layout);
    await expect(page.locator("html")).not.toHaveAttribute("data-appearance-reveal");
    await page.reload();
    await expect(classic).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    await page.screenshot({ path: "e2e/screenshots/alpine-settings.png" });
    await openSection(page, false, "Home");
    await expect(page.getByRole("region", { name: "What needs you" })).toContainText("Publish the release notes");
    await expect(page.getByRole("region", { name: "Running now" })).toContainText("Check the new onboarding flow");
    await expect(page.getByRole("region", { name: "Finished today" })).toContainText("Summarize feedback");
    await expect(page.getByRole("progressbar", { name: "Company budget used" })).toBeVisible();

    await expect(page.getByRole("region", { name: "Monthly spend" })).toContainText("$6.48 remaining");

    for (const viewport of [desktop, phone]) {
      await page.setViewportSize(viewport);
      await page.evaluate(() => document.fonts.ready);
      await expect(page.getByLabel("Assign task to")).toHaveCSS("font-size", viewport.isPhone ? "16px" : "13px");
      await assertScreenLayout(page, `alpine-${viewport.name}`, viewport);
      await saveScreenshot(page, `alpine-${viewport.name}.png`);
    }
    await page.setViewportSize(desktop);
    await page.emulateMedia({ colorScheme: "dark" });
    await openSection(page, false, "Tasks");
    await expect(page.getByRole("main")).toContainText("Prepare the December release notes");
    await expect(page.locator("body")).toHaveCSS("background-color", "rgb(29, 43, 37)");
    const create = page.getByRole("button", { name: "New task", exact: true });
    await expect(create.locator("svg")).toHaveCSS("stroke", await create.evaluate((el) => getComputedStyle(el).color));
    await page.screenshot({ path: "e2e/screenshots/alpine-tasks-dark.png", animations: "disabled" });

    await openSection(page, false, "Settings");
    await classic.click();
    await page.reload();
    await expect(alpine).toBeVisible();
    await expect(page.locator("html")).not.toHaveAttribute("data-design");
    await page.getByRole("button", { name: "Use light theme" }).click();
    await openSection(page, false, "Home");
    await expect(page.getByRole("region", { name: "What needs you" })).toContainText("Publish the release notes");
    const landscape = await page.locator(".overview-heading").evaluate((header) => {
      const style = getComputedStyle(header, "::after");
      return { image: style.backgroundImage, filter: style.filter };
    });
    expect(landscape.image).toContain("ridge-small");
    expect(landscape.filter).toContain("grayscale");
    await saveScreenshot(page, "classic-light.png");
    watch.assertClean();
  } finally {
    await context.close();
    await server.stop();
    server.cleanup();
  }
});
