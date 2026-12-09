import { expect, test, type Page } from "@playwright/test";
import { FAKE_AGENT_BIN, startZeroheadServer, type RunningServer } from "./server";
import {
  DARK_PAGES,
  LIGHT_PAGES,
  VIEWPORTS,
  assertScreenLayout,
  createAgent,
  ensureScreenshotDirs,
  openSection,
  rpc,
  saveScreenshot,
  watchPage,
  type Viewport,
} from "./helpers";

// Routines (`plan/20`) in a real browser against the real server and the fake agent: More →
// Routines, New routine in the browser's own zone, its page changed line by line, an unknown zone
// refused in words, Run now asked first and made once (a second press is refused by the rules),
// Pause and Resume, the agent's page, and Delete, which keeps the task it made.

const ZONE = "Asia/Kuala_Lumpur";

/** Light, then dark, with the layout checked in each. */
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
  test(`routines are made, changed, run once, paused and deleted at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      timezoneId: ZONE,
      serviceWorkers: "allow",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    const main = page.getByRole("main");
    const line = (name: string) => main.getByRole("button", { name: new RegExp(`^${name}`) });
    const save = () => main.getByRole("button", { name: "Save", exact: true });

    try {
      server = await startZeroheadServer();
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await expect(page.getByText("Create your first company")).toBeVisible();
      await page.getByLabel("Company name").fill("Acme");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();
      const companyId = await page.evaluate(() =>
        window.localStorage.getItem("zerohead.active_company_id"),
      );
      await createAgent(page, { name: "Ada", title: "Inbox keeper", command: FAKE_AGENT_BIN });
      await page.reload();

      // More → Routines, empty.
      await openSection(page, vp.isPhone, "Routines");
      await expect(main.getByRole("heading", { level: 1, name: "No routines yet." })).toBeVisible();
      await shoot(page, vp, "routines-empty");

      // New routine: the browser's zone to start with, Ada chosen, every weekday at 09:00.
      await main.getByRole("button", { name: "New routine" }).click();
      const sheet = page.getByRole("dialog", { name: "New routine" });
      await sheet.getByLabel("Title").fill("Morning check");
      await sheet.getByLabel("What to do").fill("Read new support email and list what needs me.");
      await expect(sheet.getByLabel("Time zone")).toHaveValue(ZONE);
      await expect(sheet.getByLabel("How often")).toHaveValue("weekdays");
      await expect(sheet.getByLabel("Mon")).toBeChecked();
      await expect(sheet.getByLabel("Sat")).not.toBeChecked();
      await shoot(page, vp, "routine-new");
      await sheet.getByRole("button", { name: "Create" }).click();

      // Its page: the schedule in words, nothing made yet.
      await expect(main.getByRole("heading", { level: 1, name: "Morning check" })).toBeVisible();
      await expect(line("When")).toContainText("Every weekday at 09:00");
      await expect(main.getByText("None yet.")).toBeVisible();
      await expect(main.getByText("Press a line to change it.")).toBeVisible();
      await shoot(page, vp, "routine-page");

      // A line changed in place: the title, saved with Save.
      await line("Title").click();
      await main.getByLabel("Title", { exact: true }).fill("Morning inbox check");
      await save().click();
      await expect(main.getByRole("heading", { level: 1, name: "Morning inbox check" })).toBeVisible();

      // When: every 4 hours.
      await line("When").click();
      await main.getByLabel("How often").selectOption("every_hours");
      await main.getByLabel("Hours").fill("4");
      await shoot(page, vp, "routine-line-when");
      await save().click();
      await expect(line("When")).toContainText("Every 4 hours");

      // An unknown zone is refused in plain words and nothing changes.
      await line("Time zone").click();
      await main.getByLabel("Time zone", { exact: true }).fill("Mars/Olympus");
      await save().click();
      await expect(main.getByText(/does not know the time zone "Mars\/Olympus"/)).toBeVisible();
      await main.getByRole("button", { name: "Cancel" }).click();
      await expect(line("Time zone")).toContainText(ZONE);

      // Run now is asked first, then makes one task for Ada.
      await main.getByRole("button", { name: "Run now" }).click();
      const ask = page.getByRole("dialog", { name: "Give Ada this task now?" });
      await expect(ask).toBeVisible();
      await shoot(page, vp, "routine-run-now");
      await ask.getByRole("button", { name: "Make the task" }).click();
      await expect(main.getByText(/Made task \d+ for Ada\./)).toBeVisible();
      const made = main.getByRole("list", { name: "Tasks it made" }).getByRole("listitem");
      await expect(made).toHaveCount(1);
      await expect(made.first()).toContainText("Morning inbox check —");

      // A second press is refused by the same rules (open, or within the hour) and makes nothing.
      await main.getByRole("button", { name: "Run now" }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Make the task" }).click();
      await expect(page.getByRole("dialog").getByText(/still open|less than an hour/)).toBeVisible();
      await shoot(page, vp, "routine-run-refused");
      await page.getByRole("dialog").getByRole("button", { name: "Go back" }).click();
      await expect(made).toHaveCount(1);

      // Pause, then Resume.
      await main.getByRole("button", { name: "Pause", exact: true }).click();
      await expect(main.getByRole("button", { name: "Resume", exact: true })).toBeVisible();
      await expect(main.getByText("paused", { exact: true })).toBeVisible();
      await main.getByRole("button", { name: "Resume", exact: true }).click();
      await expect(main.getByRole("button", { name: "Pause", exact: true })).toBeVisible();

      // The list says it in words, in the routine's zone.
      await openSection(page, vp.isPhone, "Routines");
      const row = main.getByRole("link", { name: /Morning inbox check/ });
      await expect(row).toContainText(`Every 4 hours (${ZONE}) · Ada · next`);
      await shoot(page, vp, "routines-list");

      // Ada's page lists it.
      await openSection(page, vp.isPhone, "Agents");
      await main.getByRole("link", { name: /^Ada/ }).click();
      const section = main.getByTestId("agent-routines");
      await expect(section.getByRole("link", { name: /Morning inbox check/ })).toBeVisible();
      await section.scrollIntoViewIfNeeded();
      await shoot(page, vp, "agent-routines");

      // Delete is asked first; the task it made stays.
      await section.getByRole("link", { name: /Morning inbox check/ }).click();
      await main.getByRole("button", { name: "Delete", exact: true }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Delete", exact: true }).click();
      await expect(main.getByRole("heading", { level: 1, name: "No routines yet." })).toBeVisible();
      const left = await rpc<{ tasks: { title: string }[] }>(page, "tasks.list", { company_id: companyId });
      expect(left.tasks.filter((t) => t.title.startsWith("Morning inbox check —"))).toHaveLength(1);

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
