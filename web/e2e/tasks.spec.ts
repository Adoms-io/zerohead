import { expect, test, type Locator, type Page } from "@playwright/test";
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

// The Tasks list and one task's page against the real server and the fake agent: a list with a
// task that runs, one that waits on an approval, one that finished and one that failed, and
// the page of each saying what happened in sentences. Screenshots go to e2e/screenshots (and to
// ZEROHEAD_E2E_SCREENSHOT_COPY_DIR when it is set), in both themes.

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

/**
 * Presses Tab `count` times from the focused element and says what got the focus each time, in
 * order, with whether a focus ring could be seen (the element's own outline, or its wrapper's,
 * as the box at the bottom draws it).
 */
async function tabThrough(page: Page, count: number, until?: string) {
  const seen: { name: string; ring: boolean }[] = [];
  for (let i = 0; i < count; i += 1) {
    await page.keyboard.press("Tab");
    seen.push(
      await page.evaluate(() => {
        const el = document.activeElement as HTMLElement | null;
        if (!el) return { name: "nothing", ring: false };
        const shown = (node: Element | null) => {
          if (!node) return false;
          const s = getComputedStyle(node);
          return s.outlineStyle !== "none" && parseFloat(s.outlineWidth) > 0;
        };
        const label =
          el.getAttribute("aria-label") ||
          ((el as HTMLInputElement | HTMLTextAreaElement).placeholder ?? "") ||
          el.innerText ||
          el.tagName;
        return { name: label.replace(/\s+/g, " ").trim(), ring: shown(el) || shown(el.closest(".write")) };
      }),
    );
    if (seen.at(-1)?.name === until) break;
  }
  return seen;
}
/** A row's second line shows all of its words: none is cut off at the side or below. */
async function expectWhole(line: Locator) {
  await expect(line).toBeVisible();
  const cut = await line.evaluate(
    (el) => el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1,
  );
  expect(cut, `"${await line.innerText()}" is cut off`).toBe(false);
}
/** The map of rounds: the right rail from 1100 px, the History row below it (plan/24). */
const rail = (page: Page): Locator =>
  page.getByRole("complementary", { name: "What happened", includeHidden: true });
const rounds = (page: Page): Locator => rail(page).locator("button.round");
/** The shown round's fold: what its runs did and said. */
const fold = (page: Page): Locator => main(page).locator("details.round-fold");
const answer = (page: Page): Locator => page.getByRole("region", { name: "Answer" });
/** On a phone the map is behind the History row: open it, so the picture shows it. */
async function openHistory(page: Page, size: Size) {
  if (!size.isPhone) return;
  const row = main(page).getByRole("button", { name: /^History · / });
  if ((await row.getAttribute("aria-expanded")) !== "true") await row.click();
  await expect(rail(page)).toBeVisible();
}
const row = (page: Page, title: string): Locator =>
  main(page).getByRole("link", { name: new RegExp(title) });

/** Opens a task from the list: All shows it whether it is open or finished. */
async function openTask(page: Page, size: Size, title: string) {
  await openSection(page, size.isPhone, "Tasks");
  await main(page).getByRole("link", { name: "All", exact: true }).click();
  await row(page, title).click();
  await expect(page.getByRole("heading", { level: 1, name: title })).toBeVisible();
}

for (const size of SIZES) {
  test(`Tasks and one task say what is going on in words, at ${size.name}`, async ({ browser }) => {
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
        env: {
          ZEROHEAD_FAKE_LINES: "150",
          ZEROHEAD_FAKE_LINES_PER_SECOND: "2",
          ZEROHEAD_FAKE_APPROVAL_TITLE: "Run the database migration",
          ZEROHEAD_FAKE_APPROVAL_DETAILS:
            "It adds an expiry time to sessions, which is what stops the loop. It changes the production database, so it needs your approval.\n\n```\nsqlx migrate run --source migrations/ --database-url $PRODUCTION_DB\n```",
        },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await pairAndCreateCompany(page, server, "Acme Robotics");

      // Four agents, each run by the fake agent in a different way, and their tasks.
      const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
      const company_id = companies[0]!.id;
      const { project } = await rpc<{ project: { id: string } }>(page, "projects.create", {
        company_id,
        name: "Website",
        path: server.projectDir,
      });
      const agent = async (name: string, title: string, scenario: string) =>
        (
          await rpc<{ agent: { id: string } }>(page, "agents.create", {
            company_id,
            name,
            title,
            adapter: "claude_code",
            adapter_config: { command: FAKE_AGENT_BIN, env: { ZEROHEAD_FAKE_SCENARIO: scenario } },
          })
        ).agent.id;
      const ada = await agent("Ada", "Engineer", "busy_log");
      const bo = await agent("Bo", "Designer", "ask_approval");
      const cy = await agent("Cy", "Researcher", "complete_task");
      const dee = await agent("Dee", "Support", "fail");
      const task = (title: string, extra: Record<string, unknown> = {}) =>
        rpc(page, "tasks.create", { company_id, title, project_id: project.id, ...extra });

      await task("Tidy the invoice email", { assignee_agent_id: cy });
      await task("Answer the refund question from Marta", { assignee_agent_id: dee });
      await task("Migrate the database", { assignee_agent_id: bo, priority: "high" });
      await task("Write the December changelog", { project_id: undefined });
      await task("Fix the login redirect", {
        assignee_agent_id: ada,
        description: "The login redirect loops when the session cookie has expired. Fix it and add a test.",
      });

      // ---- The list ----
      await openSection(page, size.isPhone, "Tasks");
      const title = page.getByRole("heading", { level: 1 });
      await expect(row(page, "Migrate the database")).toContainText("Waiting on you", { timeout: 60_000 });
      await expect(row(page, "Answer the refund question from Marta")).toContainText("Failed", { timeout: 60_000 });
      await expect(row(page, "Fix the login redirect")).toContainText("Running", { timeout: 60_000 });
      // What matters now is the row's second line: the question that waits, the live step of the
      // run that is going. The other rows say who has the task.
      await expect(row(page, "Migrate the database")).toContainText("Bo asks: Run the database migration.");
      // On a phone the question wraps: it is not cut short with an ellipsis.
      await expectWhole(row(page, "Migrate the database").locator(".task-sub"));
      await expect(row(page, "Fix the login redirect")).toContainText(/busy line \d+/, { timeout: 15_000 });
      await expect(row(page, "Answer the refund question from Marta")).toContainText("Dee, in Website.");
      // The finished one is not "open": it is on the Finished filter, below.
      await expect(main(page).getByRole("link", { name: /Tidy the invoice email/ })).toHaveCount(0);
      await expect(row(page, "Write the December changelog")).toContainText("Needs an agent");
      // The title says the state of the list, in words; two things wait on the owner.
      await expect(title).toHaveText("Two tasks wait on you.");
      await expect(main(page)).toContainText("Four open, one running");
      // No usage reported: no cost, and never $0.
      await expect(row(page, "Write the December changelog")).not.toContainText("$");
      await expect(main(page).getByRole("link", { name: /^Open/ })).toBeVisible();
      await shoot(page, size, "tasks-by-agent");

      // Sections: what waits on you across agents, then each agent's, then nobody's.
      await expect(main(page).getByRole("heading", { level: 2 })).toHaveText(["Waiting on you", /Ada$/, "Unassigned"]);
      await expect(main(page).getByRole("heading", { level: 2, name: "Ada" }).getByRole("link")).toHaveAttribute(
        "href",
        `/agents/${ada}`,
      );
      // Under its agent's heading a row does not name the agent again.
      await expect(row(page, "Write the December changelog")).not.toContainText("Nobody yet");

      // Keyboard: the filters, view, grouping, More filters, then each section's rows, an agent before its
      // rows, in order, each with a focus ring.
      await main(page).getByRole("link", { name: /^Open/ }).focus();
      const walk = await tabThrough(page, 13);
      expect(walk.map((o) => o.name.replace(/\s*\d+$/, ""))).toEqual([
        "Waiting on you",
        "Finished",
        "All",
        "List",
        "Board",
        "By agent",
        "All together",
        "More filters",
        expect.stringContaining("Migrate the database"),
        expect.stringContaining("Answer the refund question"),
        // The face's letter comes first in the text; the link's name is the agent's.
        expect.stringMatching(/Ada$/),
        expect.stringContaining("Fix the login redirect"),
        expect.stringContaining("Write the December changelog"),
      ]);
      expect(walk.filter((o) => !o.ring)).toEqual([]);

      // All together: one list with no sections, what waits still first, each row naming its
      // agent. The choice is kept on this device, through a reload.
      const grouping = main(page).getByRole("group", { name: "Show the list" });
      await expect(grouping.getByRole("button", { name: "By agent" })).toHaveAttribute("aria-pressed", "true");
      await grouping.getByRole("button", { name: "All together" }).click();
      await expect(main(page).getByRole("heading", { level: 2 })).toHaveCount(0);
      await expect(main(page).locator("a.task-row").first()).toContainText("Migrate the database");
      await expect(row(page, "Write the December changelog")).toContainText("Nobody yet");
      await expect(row(page, "Fix the login redirect")).toContainText(/Ada|busy line/);
      await shoot(page, size, "tasks-all-together");
      await page.reload();
      await expect(grouping.getByRole("button", { name: "All together" })).toHaveAttribute("aria-pressed", "true");
      await grouping.getByRole("button", { name: "By agent" }).click();
      await expect(main(page).getByRole("heading", { level: 2 })).toHaveCount(3);

      // The filter lives in the address: reload and Back keep it.
      await main(page).getByRole("link", { name: /^Waiting on you/ }).click();
      await expect(page).toHaveURL(/show=waiting/);
      await expect(main(page).locator(".task-row")).toHaveCount(2);
      await shoot(page, size, "tasks-waiting");
      await page.reload();
      await expect(main(page).locator(".task-row")).toHaveCount(2);
      await main(page).getByRole("link", { name: "Finished" }).click();
      await expect(page).toHaveURL(/show=finished/);
      await expect(main(page).locator(".task-row")).toHaveCount(1);
      // A task's cost is the priced spend of its runs: the fake agent's price.
      await expect(row(page, "Tidy the invoice email")).toContainText("Finished");
      await expect(row(page, "Tidy the invoice email")).toContainText("$0.02");
      await shoot(page, size, "tasks-finished");
      await main(page).getByRole("link", { name: "All", exact: true }).click();
      await expect(main(page).locator(".task-row")).toHaveCount(5);
      await shoot(page, size, "tasks-all");
      await page.goBack();
      await expect(page).toHaveURL(/show=finished/);
      await main(page).getByRole("link", { name: /^Open/ }).click();

      // ---- One task: running ----
      await row(page, "Fix the login redirect").click();
      await expect(page.getByRole("heading", { level: 1, name: "Fix the login redirect" })).toBeVisible();
      // The state line says who is working; the map has the one round, running.
      await expect(main(page).locator(".state-line")).toContainText("Ada is working");
      await expect(rounds(page)).toHaveCount(1);
      await expect(rounds(page).first()).toContainText("You: The login redirect loops");
      await expect(rounds(page).first()).toContainText("Ada · working");
      if (!size.isPhone) await expect(rail(page)).toBeVisible();
      else await expect(rail(page)).toBeHidden();
      // The fold tells what the run did and said so far.
      await fold(page).locator("summary").click();
      await expect(fold(page)).toContainText("Ada started working.");
      await expect(fold(page).getByText(/busy line \d+/).first()).toBeVisible({ timeout: 30_000 });
      // The lead, under the state line, says what it is doing now, with the water dot; the fold does not.
      const now = page.getByRole("region", { name: "Now" });
      await expect(now).toContainText("Working.");
      await expect(now.locator('.dot[data-tone="alive"]')).toBeVisible();
      await expect(fold(page)).not.toContainText("Working.");
      // Stop asks first, and the question starts on Go back: Enter sends nothing.
      await main(page).getByRole("button", { name: "Stop" }).click();
      const stop = page.getByRole("dialog", { name: "Stop Ada's run?" });
      await expect(stop).toContainText("It ends now. What it changed so far stays.");
      await expect(stop.getByRole("button", { name: "Go back" })).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(stop).toBeHidden();
      await expect(now.locator('.dot[data-tone="alive"]')).toBeVisible();
      // No raw event names, JSON or process lines in the sentences.
      await expect(fold(page)).not.toContainText(/\bpid\b|\busage\b|stderr|"type"|Session [0-9a-f-]{8}/i);
      await openHistory(page, size);
      await shoot(page, size, "task-running");

      // The raw log is one click away.
      await page.getByRole("link", { name: "Show the raw log" }).click();
      await expect(page).toHaveURL(/\/runs\/[^?]+\?view=raw/);
      await expect(page.getByRole("log", { name: "Raw log" })).toBeVisible();
      await expect(page.getByRole("navigation", { name: "Show the run" }).getByRole("link", { name: "Raw log" })).toHaveAttribute(
        "aria-current",
        "true",
      );

      // ---- One run: the raw log, then the same run in words ----
      const rawLog = page.getByRole("log", { name: "Raw log" });
      await expect(rawLog.locator('.ev[data-kind="says"]').first()).toContainText(/busy line \d+/);
      // The process and the session are not lines of the log.
      await expect(rawLog).not.toContainText(/\bpid\b|Session /);
      await expect(main(page).locator("details.tech > summary")).toHaveText("Technical details");
      // While the run goes, the page follows the newest line.
      await expect(rawLog.locator(".ev").last()).toBeInViewport();
      await shoot(page, size, "run-raw-running");
      await page.getByRole("navigation", { name: "Show the run" }).getByRole("link", { name: "In words" }).click();
      await expect(page).toHaveURL(/\/runs\/[^?]+$/);
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("Ada on Fix the login redirect");
      await expect(page.getByRole("region", { name: "Now" }).locator('.dot[data-tone="alive"]')).toBeVisible();
      await expect(page.getByRole("region", { name: "What happened" })).toContainText("Ada started working.");
      await expect(page.getByRole("log")).toHaveCount(0);
      // Stop asks first, and the question starts on Go back: Enter sends nothing.
      await main(page).getByRole("button", { name: "Stop" }).click();
      const stopRun = page.getByRole("dialog", { name: "Stop Ada's run?" });
      await expect(stopRun.getByRole("button", { name: "Go back" })).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(stopRun).toBeHidden();
      await expect(main(page).getByRole("button", { name: "Stop" })).toBeVisible();
      await shoot(page, size, "run-running");

      // The run says where it lives: Tasks, its task, then when; the task link goes back to it.
      const crumb = main(page).locator(".crumb");
      await expect(crumb).toHaveText(/^Tasks \/ \d+ \/ \d+ \w+, \d\d:\d\d$/);
      await expect(crumb.getByRole("link", { name: "Tasks", exact: true })).toHaveAttribute("href", "/tasks");
      await expect(crumb.getByRole("link").nth(1)).toHaveAttribute("href", /^\/tasks\/[^/]+$/);

      // ---- One agent: its tasks above its runs ----
      await main(page).locator(".meta-row").getByRole("link", { name: "Ada" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "Ada" })).toBeVisible();
      const itsTasks = main(page).getByRole("list", { name: "Its tasks" });
      await expect(itsTasks.getByRole("link", { name: /Fix the login redirect/ })).toContainText("Running");
      await expect(itsTasks).not.toContainText("Ada.");
      const recentRuns = main(page).getByRole("list", { name: "Recent runs" });
      await expect(recentRuns).toBeVisible();
      expect(
        await itsTasks.evaluate(
          (list, runs) => Boolean(list.compareDocumentPosition(runs!) & Node.DOCUMENT_POSITION_FOLLOWING),
          await recentRuns.elementHandle(),
        ),
      ).toBe(true);
      await shoot(page, size, "agent-its-tasks");

      // Runs has a direct sidebar link and a workspace search entry.
      await page.getByRole("button", { name: "More", exact: true }).filter({ visible: true }).click();
      await expect(page.getByRole("menuitem", { name: "Projects", exact: true })).toBeVisible();
      await expect(page.getByRole("menuitem", { name: "Runs", exact: true })).toHaveCount(0);
      await page.keyboard.press("Escape");

      // ---- Runs: still there by its address; every row a link that says its run ----
      await page.goto(`${server.baseUrl}/runs`);
      await expect(page.getByRole("navigation", { name: "Show runs" })).toBeVisible();
      const going = main(page).locator("a.task-row", { hasText: "Ada on Fix the login redirect" });
      await expect(going.locator(".task-state")).toContainText(/^Running, /);
      await expect(going.locator(".task-sub")).toContainText(/busy line \d+/);
      await expect(
        main(page).locator("a.task-row", { hasText: "Bo on Migrate the database" }).locator(".task-sub"),
      ).toContainText("Asked you to approve: Run the database migration.");
      await expectWhole(main(page).locator("a.task-row", { hasText: "Bo on Migrate the database" }).locator(".task-sub"));
      await expect(
        main(page).locator("a.task-row", { hasText: "Cy on Tidy the invoice email" }).locator(".task-state"),
      ).toContainText(/^Finished, /);
      // No button on a row: the row is the link.
      await expect(main(page).locator(".task-list").getByRole("button")).toHaveCount(0);
      await shoot(page, size, "runs");
      await main(page).getByRole("navigation", { name: "Show runs" }).getByRole("link", { name: /^Failed/ }).click();
      await expect(page).toHaveURL(/show=failed/);
      await expect(main(page).locator("a.task-row")).toHaveCount(1);
      await expect(main(page).locator("a.task-row .task-state")).toContainText(/^Failed, /);

      // ---- Waiting on an approval ----
      await openTask(page, size, "Migrate the database");
      const card = page.getByRole("region", { name: "What Bo needs from you" });
      await expect(card).toContainText("Bo asks: Run the database migration.");
      await expect(card).toContainText("It adds an expiry time to sessions, which is what stops the loop.");
      await expect(card.locator("pre")).toContainText("sqlx migrate run --source migrations/");
      await expect(main(page).locator(".state-line")).toContainText("Waiting on you");
      // The reply box is in the card, and there is no other.
      await expect(card.getByLabel("Reply to Bo")).toBeVisible();
      await expect(page.getByLabel("Write to Bo about this task")).toHaveCount(0);
      await expect(rounds(page).first().locator('.dot[data-tone="you"]')).toHaveCount(1);
      // The request is the last line of the fold, and no "Finished" follows it.
      await expect(fold(page).locator(":scope > ol.story > li").last()).toContainText("Waiting for you.");
      await expect(fold(page)).not.toContainText("Finished after");
      await expect(page.getByRole("region", { name: "Now" })).toHaveCount(0);
      await openHistory(page, size);
      await shoot(page, size, "task-needs");

      // Keyboard: from the crumb, Tab reaches the map, the card's buttons and its reply box, then
      // the fold, the raw log and Details, in that order, each with a focus ring.
      await main(page).getByRole("link", { name: "Tasks", exact: true }).focus();
      const tabbed = await tabThrough(page, 24, "Details");
      // Every element the keyboard reaches shows its focus ring.
      expect(tabbed.filter((o) => !o.ring).map((o) => o.name)).toEqual([]);
      const order = tabbed.map((o) => o.name);
      const at = (name: string) => order.findIndex((n) => n === name || n.startsWith(name));
      expect(order, order.join(" | ")).toEqual(
        expect.arrayContaining(["Approve", "Look first", "Reply to Bo", "Send to Bo", "Show the raw log", "Details"]),
      );
      expect(at("Approve")).toBeLessThan(at("Look first"));
      expect(at("Look first")).toBeLessThan(at("Reply to Bo"));
      expect(at("Send to Bo")).toBeLessThan(at("Show the raw log"));
      expect(at("Show the raw log")).toBeLessThan(at("Details"));
      // Approve opens the confirmation; nothing is decided by the card.
      await card.getByRole("button", { name: "Approve" }).click();
      const dialog = page.getByRole("dialog", { name: "Approve this request?" });
      await expect(dialog.getByRole("button", { name: "Confirm approval" })).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(dialog).toBeHidden();
      await expect(card).toBeVisible();
      await expect(card.getByRole("link", { name: "Look first" })).toHaveAttribute("href", /\/approvals\//);

      // ---- Finished ----
      await openTask(page, size, "Tidy the invoice email");
      await expect(fold(page).locator(":scope > ol.story > li").last()).toContainText(/Finished after \d+ (s|min)\. Cost \$0\.02\./);
      // The task is done: the state line says so, with what it cost and without "so far".
      await expect(main(page).locator(".state-line")).toContainText("Done");
      await expect(main(page).locator(".state-line")).not.toContainText("so far");
      await expect(main(page).locator('.state-line .dot[data-tone="done"]')).toBeVisible();
      // The agent's answer is in the middle, and nothing is amber.
      await expect(answer(page)).toContainText("Done by the fake agent.");
      await expect(page.getByRole("region", { name: /needs from you$/ })).toHaveCount(0);
      await expect(fold(page)).toContainText("Set the task to done.");
      await openHistory(page, size);
      await shoot(page, size, "task-finished");

      // ---- Failed ----
      await openTask(page, size, "Answer the refund question from Marta");
      await expect(fold(page)).toContainText(/Failed after \d+ (s|min)\./);
      // The lead says why and what to do next; a failure the owner has opened is plain text.
      const failedLead = page.getByRole("region", { name: "Now" });
      await expect(failedLead).toContainText(/The run failed after \d+ (s|min)\./);
      await expect(failedLead).toContainText("It will not be retried automatically. Write to Dee below to have it try again.");
      await expect(main(page).getByRole("button", { name: "Stop" })).toHaveCount(0);
      await shoot(page, size, "task-failed");

      // ---- Writing to the agent, from the box at the bottom ----
      await page.getByLabel("Write to Dee about this task").fill("Please try once more.");
      await page.getByRole("button", { name: "Send to Dee" }).click();
      await expect(rounds(page).last()).toContainText("You: Please try once more.");
      // Pressing the older round shows it in the middle, with the way back; the address keeps it.
      await openHistory(page, size);
      await expect(rounds(page)).toHaveCount(2);
      await rounds(page).first().click();
      await expect(main(page).getByText("Round 1 of 2")).toBeVisible();
      await expect(page).toHaveURL(/\?round=1$/);
      await expect(rounds(page).first()).toHaveAttribute("aria-current", "true");
      await expect(answer(page)).toContainText("You asked at");
      await shoot(page, size, "task-older-round");
      await main(page).getByRole("link", { name: "Back to the newest" }).click();
      await expect(main(page).getByText("Round 1 of 2")).toHaveCount(0);
      await expect(page).not.toHaveURL(/round=/);

      // ---- The running task ends: its page says how, in a sentence ----
      await openTask(page, size, "Fix the login redirect");
      await expect(fold(page)).toContainText(/Finished after \d+ (s|min)\./, { timeout: 150_000 });
      await expect(main(page).locator('.dot[data-tone="alive"]')).toHaveCount(0);
      await expect(main(page).getByRole("button", { name: "Stop" })).toHaveCount(0);

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}

// The box that writes stays at the bottom of the working area, as on Home, and the screens start
// where Home does.
test("Tasks and one task dock their box at the bottom and start where Home does", async ({ browser }) => {
  test.setTimeout(120_000);
  let server: RunningServer | null = null;
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 }, colorScheme: "light" });
  const page = await context.newPage();
  const watch = watchPage(page);
  try {
    server = await startZeroheadServer();
    watch.setAllowedHost(new URL(server.baseUrl).host);
    await pairAndCreateCompany(page, server, "Acme Robotics");
    const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
    const company_id = companies[0]!.id;
    const { task } = await rpc<{ task: { id: string } }>(page, "tasks.create", { company_id, title: "Short task" });
    const { task: long } = await rpc<{ task: { id: string } }>(page, "tasks.create", { company_id, title: "Long task" });

    const top = async (selector: string) =>
      page.locator(selector).first().evaluate((el) => Math.round(el.getBoundingClientRect().top));
    const dockedAtTheBottom = async (label: string) => {
      const box = await page.locator("main .write").first().evaluate((el) => {
        const r = el.getBoundingClientRect();
        return { top: r.top, bottom: r.bottom, vh: window.innerHeight };
      });
      expect(box.bottom, `${label}: the box is docked`).toBeGreaterThan(box.vh - 40);
      expect(box.bottom, `${label}: the box is in view`).toBeLessThanOrEqual(box.vh);
    };

    await openSection(page, false, "Home");
    await expect(page).toHaveURL(/\/$/);
    await expect(main(page).getByRole("heading", { level: 1 })).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    const homeTop = await top("main .col > header");
    await dockedAtTheBottom("Home");

    await openSection(page, false, "Tasks");
    await expect(page).toHaveURL(/\/tasks$/);
    await expect(main(page).locator("#tasks-new-task")).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    await expect.poll(() => top("main .col > header")).toBe(homeTop);
    await dockedAtTheBottom("Tasks");

    await page.goto(`${server.baseUrl}/tasks/${task.id}`);
    await expect(main(page).getByRole("heading", { level: 1, name: "Short task" })).toBeVisible();
    await expect.poll(() => top("main .task-head")).toBe(homeTop);
    await dockedAtTheBottom("one task");

    // A long history scrolls under the box, which stays in view without scrolling.
    for (let i = 0; i < 60; i += 1) {
      await rpc(page, "tasks.comment", { company_id, task_id: long.id, body: `Comment number ${i}` });
    }
    await page.goto(`${server.baseUrl}/tasks/${long.id}`);
    await expect(answer(page)).toContainText("Comment number 59");
    expect(await page.evaluate(() => document.documentElement.scrollHeight)).toBeGreaterThan(900);
    expect(await page.evaluate(() => window.scrollY)).toBe(0);
    await dockedAtTheBottom("a long task");

    // A phone: the box sits above the bottom bar.
    await page.setViewportSize({ width: 360, height: 780 });
    await page.goto(`${server.baseUrl}/tasks/${task.id}`);
    await expect(main(page).getByRole("heading", { level: 1, name: "Short task" })).toBeVisible();
    const phone = await page.evaluate(() => {
      const box = document.querySelector("main .write")!.getBoundingClientRect();
      const bar = document.querySelector('nav[aria-label="Primary navigation"]')!.getBoundingClientRect();
      return { boxBottom: box.bottom, barTop: bar.top };
    });
    expect(phone.boxBottom).toBeLessThanOrEqual(phone.barTop);
    expect(phone.barTop - phone.boxBottom).toBeLessThan(40);
    watch.assertClean();
  } finally {
    await context.close();
    await server?.stop();
    server?.cleanup();
  }
});

test("Tasks board moves cards by drag and keyboard and scrolls within the page", async ({ page }) => {
  test.setTimeout(120_000);
  const watch = watchPage(page);
  const server = await startZeroheadServer();
  try {
    ensureScreenshotDirs();
    watch.setAllowedHost(new URL(server.baseUrl).host);
    await pairAndCreateCompany(page, server, "Acme Robotics");
    const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
    const company_id = companies[0]!.id;
    const { task } = await rpc<{ task: { id: string } }>(page, "tasks.create", {
      company_id, title: "Publish the guide", priority: "high",
    });
    await rpc(page, "tasks.create", {
      company_id, title: "Check the links", parent_task_id: task.id, status: "backlog",
    });
    await openSection(page, false, "Tasks");
    await main(page).getByRole("button", { name: "Board", exact: true }).click();
    await expect(page).toHaveURL(/view=board/);
    const board = main(page).getByRole("region", { name: "Task board" });
    const parent = board.getByRole("link", { name: /Publish the guide/ });
    const move = board.getByRole("button", { name: "Move Publish the guide" });
    await parent.dragTo(board.getByRole("region", { name: "In progress 0" }));
    await expect(board.getByRole("region", { name: "In progress 1" })).toContainText("Publish the guide");

    for (const design of ["classic", "alpine"]) {
      await page.evaluate((value) => localStorage.setItem("zerohead.design", value), design);
      for (const size of SIZES) {
        await page.setViewportSize({ width: size.width, height: size.height });
        await page.reload();
        await expect(parent).toBeVisible();
        for (const colorScheme of ["light", "dark"] as const) {
          await page.emulateMedia({ colorScheme, reducedMotion: "reduce" });
          const name = `tasks-board-${design}-${size.name}-${colorScheme}`;
          await assertScreenLayout(page, name, size);
          await saveScreenshot(page, `${name}.png`);
        }
      }
    }
    await move.focus();
    await page.keyboard.press("Enter");
    await page.keyboard.press("d");
    await expect(page.getByRole("menuitem", { name: "Done" })).toBeFocused();
    await page.keyboard.press("Enter");
    const dialog = page.getByRole("dialog", { name: "Mark as done?" });
    await dialog.getByRole("button", { name: "Cancel" }).click();
    await expect(move).toBeFocused();
    await move.click();
    await page.getByRole("menuitem", { name: "Done" }).click();
    await dialog.getByRole("button", { name: "Complete this task and open subtasks" }).click();
    await expect(board.getByRole("link")).toHaveCount(0);
    await expect(board).toBeFocused();
    await main(page).getByRole("link", { name: "Finished" }).click();
    await expect(board.getByRole("region", { name: "Done 2" }).getByRole("link")).toHaveCount(2);
    watch.assertClean();
  } finally {
    await server.stop();
    server.cleanup();
  }
});
