import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { chromium, expect, test, type Browser, type Page } from "@playwright/test";
import {
  FAKE_AGENT_BIN,
  startZeroheadServer,
  type RunningServer,
} from "./server";
import {
  VIEWPORTS,
  assertScreenLayout,
  blockPushSubscribe,
  ensureScreenshotDirs,
  pushSubscribeCalls,
  saveDarkScreenshot,
  saveScreenshot,
  watchPage,
  type Viewport,
} from "./helpers";

// Screens added with budgets, approvals, usage windows and notifications, against the real
// server and the fake agent. Every test also checks, for every screen it visits: no horizontal
// scroll, no tap target under 44px on a phone, no console error, no failed request, and no
// request to any host but the server's (which is how "never contacts a push service" is shown).

function navFor(page: Page, vp: Viewport) {
  return vp.isPhone
    ? page.locator('nav[aria-label="Primary navigation"]')
    : page.locator('nav[aria-label="Main navigation"]');
}

/** Approvals and Spending are in the header on a phone and in the sidebar on a desktop. */
function chromeLinks(page: Page, vp: Viewport) {
  return vp.isPhone ? page.locator("header") : page.locator('nav[aria-label="Main navigation"]');
}

async function openApprovals(page: Page, vp: Viewport) {
  await chromeLinks(page, vp).getByRole("link", { name: /^Approvals/ }).click();
  await expect(page.getByRole("heading", { name: "Approvals", exact: true })).toBeVisible();
}

async function openSpending(page: Page, vp: Viewport) {
  await chromeLinks(page, vp).getByRole("link", { name: "Spending", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Spending", exact: true })).toBeVisible();
}

async function pairAndCreateCompany(page: Page, server: RunningServer, name: string) {
  await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
  await expect(page.getByText("Create your first company")).toBeVisible();
  await page.getByLabel("Company name").fill(name);
  await page.getByRole("button", { name: "Create company" }).click();
  await expect(page.getByRole("heading", { name: "Tasks", exact: true })).toBeVisible();
}

async function createProjectAndAgent(page: Page, vp: Viewport, server: RunningServer) {
  await navFor(page, vp).getByRole("link", { name: "Projects" }).click();
  await page.getByRole("button", { name: "New project" }).click();
  await page.getByLabel("Name").fill("Core Platform");
  await page.getByLabel("Working folder").fill(server.projectDir);
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByText("Core Platform")).toBeVisible();

  await navFor(page, vp).getByRole("link", { name: "Agents" }).click();
  await page.getByRole("button", { name: "New agent" }).click();
  await page.getByLabel("Name").fill("Ada");
  await page.getByLabel("Title").fill("Staff Engineer");
  await page.getByLabel("Adapter").selectOption("claude_code");
  await page.getByLabel("Command", { exact: true }).fill(FAKE_AGENT_BIN);
  await page.getByLabel("Instructions").fill("Ship clean, well-tested changes.");
  await page.getByRole("button", { name: "Create agent" }).click();
  await expect(page.getByRole("link", { name: /Ada/ })).toBeVisible();
}

async function createTaskForAda(page: Page, vp: Viewport, title: string) {
  await navFor(page, vp).getByRole("link", { name: "Tasks" }).click();
  await expect(page.getByRole("heading", { name: "Tasks", exact: true })).toBeVisible();
  await page.getByRole("button", { name: "New task" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Title").fill(title);
  await dialog.getByLabel("Description").fill("Governance end-to-end check.");
  await dialog.getByLabel("Assignee", { exact: true }).selectOption({ label: "Ada — Staff Engineer" });
  await dialog.getByLabel("Project", { exact: true }).selectOption({ label: "Core Platform" });
  await dialog.getByRole("button", { name: "Create task" }).click();
  await expect(dialog).toBeHidden();
}

async function setCompanyBudgetLimit(page: Page, dollars: string) {
  await page.getByRole("button", { name: "Change budget" }).first().click();
  const sheet = page.getByRole("dialog");
  await sheet.getByLabel("Monthly limit (dollars)").fill(dollars);
  await sheet.getByRole("button", { name: "Save budget" }).click();
  await expect(sheet).toBeHidden();
}

function runCompanySql(homeDir: string, sql: string): void {
  const companiesDir = path.join(homeDir, "companies");
  const companyDirs = fs.readdirSync(companiesDir);
  if (companyDirs.length !== 1 || !companyDirs[0]) {
    throw new Error(`Expected exactly 1 company dir under ${companiesDir}, got ${companyDirs.length}`);
  }
  const dbPath = path.join(companiesDir, companyDirs[0], "company.sqlite");
  execFileSync(
    process.execPath,
    [
      "--no-warnings",
      "-e",
      `const { DatabaseSync } = require("node:sqlite"); const db = new DatabaseSync(process.argv[1]); db.exec("PRAGMA busy_timeout = 10000;"); db.exec(process.argv[2]); db.close();`,
      dbPath,
      sql,
    ],
    { stdio: "inherit" },
  );
}

async function runCount(page: Page, vp: Viewport): Promise<number> {
  await navFor(page, vp).getByRole("link", { name: "Runs" }).click();
  await expect(page.getByRole("heading", { name: "Runs", exact: true })).toBeVisible();
  // Let the list settle before counting.
  await page.waitForTimeout(400);
  return page.locator('main a[href^="/runs/"]').count();
}

for (const vp of VIEWPORTS) {
  test(`a priced run shows on the run, the period's costs and the budget bar; a small budget holds the next run and raising it releases it, at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      serviceWorkers: "allow",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    const todayUtc = new Date().toISOString().slice(0, 10);

    try {
      server = await startZeroheadServer({
        fakeScenario: "spend",
        env: { ZEROHEAD_FAKE_COST_USD: "0.30" },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await pairAndCreateCompany(page, server, "Spend Co");
      await createProjectAndAgent(page, vp, server);

      // 1. A run with a priced usage shows its cost on the run.
      await createTaskForAda(page, vp, "First spending task");
      await navFor(page, vp).getByRole("link", { name: "Runs" }).click();
      await expect(page.getByText("Succeeded").first()).toBeVisible({ timeout: 30_000 });
      await page.locator('main a[href^="/runs/"]').first().click();
      await expect(page.getByRole("heading", { name: "Live log", exact: true })).toBeVisible();
      const costItem = page.locator("dl div").filter({ hasText: /^Cost/ });
      await expect(costItem).toContainText("$0.30");
      await expect(page.locator("dl div").filter({ hasText: /^Tokens/ })).toContainText("10 in / 5 out");
      await assertScreenLayout(page, `${vp.name}-run-cost`, vp);
      await saveScreenshot(page, `${vp.name}-run-cost-light.png`);

      // 2. The month's spending: priced spend, no budget yet, a way to set one.
      await openSpending(page, vp);
      await expect(page.getByTestId("company-spent")).toContainText("$0.30");
      await expect(page.getByText("No company budget")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-spending-empty`, vp);

      // 3. Set a small budget: $0.60 (spend so far plus the $0.50 held back would pass it).
      await page.getByRole("button", { name: "Set a budget" }).first().click();
      const dialog = page.getByRole("dialog");
      await expect(dialog.getByLabel("Monthly limit (dollars)")).toBeVisible();
      // Bad input is refused with a reason, and nothing is sent.
      await dialog.getByLabel("Monthly limit (dollars)").fill("$0.60");
      await dialog.getByRole("button", { name: "Set budget" }).click();
      await expect(dialog.getByText(/Leave out \$, commas and spaces/)).toBeVisible();
      await dialog.getByLabel("Monthly limit (dollars)").fill("0.60");
      await assertScreenLayout(page, `${vp.name}-budget-form`, vp);
      await saveScreenshot(page, `${vp.name}-budget-form-light.png`);
      await dialog.getByRole("button", { name: "Set budget" }).click();
      await expect(dialog).toBeHidden();

      // The bar: priced spend of the budget, the warning point marked, state in words.
      const bar = page.getByRole("progressbar", { name: /Company budget: \$0\.30 of \$0\.60/ });
      await expect(bar).toBeVisible();
      await expect(bar).toHaveAttribute("aria-valuenow", "50");
      await expect(bar.getByTestId("budget-warn-mark")).toBeVisible();
      await expect(page.getByText("Within budget · 50%")).toBeVisible();
      // Fine on the bar, yet the agent is held: what is left is less than the amount held back.
      await expect(page.getByTestId("budget-blocks-runs")).toContainText(
        "$0.30 is left, which is less than the $0.50 held back per run, so no new run starts.",
      );
      await assertScreenLayout(page, `${vp.name}-spending`, vp);
      await saveScreenshot(page, `${vp.name}-spending-light.png`);
      await saveDarkScreenshot(page, `${vp.name}-spending-dark.png`);

      // 4. Costs for the period, by agent and by day (UTC), priced and unpriced apart.
      await page.getByRole("navigation", { name: "Spending sections" }).getByRole("link", { name: "Costs" }).click();
      await expect(page.getByRole("heading", { name: "Costs", exact: true })).toBeVisible();
      await expect(page.getByTestId("costs-total")).toContainText("$0.30");
      const byAgent = page.getByRole("table", { name: "By agent" });
      await expect(byAgent.getByRole("row", { name: /Ada/ })).toContainText("$0.30");
      await expect(page.getByRole("table", { name: "By day (UTC)" })).toContainText(todayUtc);
      await expect(page.getByText("Days and months are UTC.")).toBeVisible();
      await page.getByRole("button", { name: "Last 7 days" }).click();
      await expect(page.getByTestId("costs-total")).toContainText("$0.30");
      await page.getByRole("button", { name: "Last month" }).click();
      await expect(page.getByText("No usage in this period")).toBeVisible();
      await page.getByRole("button", { name: "This month" }).click();
      await expect(page.getByTestId("costs-total")).toContainText("$0.30");
      await assertScreenLayout(page, `${vp.name}-costs`, vp);
      await saveScreenshot(page, `${vp.name}-costs-light.png`);
      await page.getByRole("button", { name: "Last 7 days" }).click();
      await expect(page.getByTestId("costs-total")).toContainText("$0.30");
      await saveScreenshot(page, `${vp.name}-costs-last-7-days-light.png`);

      // 5. The next task is held by the budget: no new run, and the agent says why.
      await createTaskForAda(page, vp, "Second spending task");
      await navFor(page, vp).getByRole("link", { name: "Agents" }).click();
      const heldList = page.getByRole("list", { name: "Why this agent is not running" });
      await expect(heldList).toBeVisible({ timeout: 20_000 });
      await expect(heldList).toContainText("Held by the company monthly budget");
      await expect(heldList).toContainText(/ends when the month rolls over \(\d{4}-\d\d-01 00:00 UTC\) or when you raise or remove the company monthly budget/);
      await assertScreenLayout(page, `${vp.name}-agent-held`, vp);
      await saveScreenshot(page, `${vp.name}-agent-held-light.png`);

      // "Run now" is refused with the same reason and what ends it.
      await page.getByRole("button", { name: "Run Ada now" }).click();
      await expect(page.getByRole("alert")).toContainText(/raise or remove the budget/);

      // Its own page says it too.
      await page.getByRole("link", { name: /Ada/ }).first().click();
      await expect(page.getByRole("heading", { name: "Ada", exact: true })).toBeVisible();
      await expect(page.getByRole("list", { name: "Why this agent is not running" })).toContainText("Held by the company monthly budget");
      await assertScreenLayout(page, `${vp.name}-agent-detail-held`, vp);
      await saveScreenshot(page, `${vp.name}-agent-detail-held-light.png`);

      // The block is an incident on the spending screen (from budgets.incidents), with amounts,
      // and no second run exists.
      await openSpending(page, vp);
      const incidents = page.getByRole("region", { name: "Budget incidents" });
      await expect(incidents).toContainText("Run blocked by the budget", { timeout: 15_000 });
      await expect(incidents).toContainText("Company budget");
      await expect(incidents).toContainText("$0.30 of $0.60 limit ($0.50 held back per run)");
      expect(await runCount(page, vp)).toBe(1);

      // 6. A tighter budget: the warning point, then the limit itself, said in words.
      // Lowering to $0.30 with hard stop on records and announces the stop incident immediately.
      await openSpending(page, vp);
      await setCompanyBudgetLimit(page, "0.35");
      await expect(page.getByText("Warning point reached · 85%")).toBeVisible();
      await expect(page.getByRole("progressbar", { name: /Company budget/ }).getByTestId("budget-warn-mark")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-spending-warning`, vp);
      await saveScreenshot(page, `${vp.name}-spending-warning-light.png`);
      await setCompanyBudgetLimit(page, "0.30");
      await expect(page.getByText("Over the limit · 100%")).toBeVisible();
      await expect(incidents).toContainText("Limit reached: runs stopped", { timeout: 15_000 });
      await expect(incidents).toContainText("$0.30 of $0.30 limit");
      await assertScreenLayout(page, `${vp.name}-spending-over`, vp);
      await saveScreenshot(page, `${vp.name}-spending-over-light.png`);
      await saveDarkScreenshot(page, `${vp.name}-spending-over-dark.png`);

      // 7. Raise the budget: the agent is released and the held task runs.
      await page.getByRole("button", { name: "Change budget" }).first().click();
      const edit = page.getByRole("dialog");
      await expect(edit.getByLabel("Monthly limit (dollars)")).toHaveValue("0.3");
      await edit.getByLabel("Monthly limit (dollars)").fill("5");
      await edit.getByRole("button", { name: "Save budget" }).click();
      await expect(edit).toBeHidden();
      await expect(page.getByRole("progressbar", { name: /Company budget: .* of \$5\.00/ })).toBeVisible();

      await navFor(page, vp).getByRole("link", { name: "Runs" }).click();
      await expect(page.locator('main a[href^="/runs/"]')).toHaveCount(2, { timeout: 30_000 });
      await navFor(page, vp).getByRole("link", { name: "Agents" }).click();
      await expect(page.getByRole("heading", { name: "Agents", exact: true })).toBeVisible();
      await expect(page.getByRole("list", { name: "Why this agent is not running" })).toBeHidden();
      await openSpending(page, vp);
      await expect(page.getByTestId("company-spent")).toContainText("$0.60", { timeout: 20_000 });

      watch.assertClean();
    } finally {
      await context.close();
      if (server) {
        await server.stop();
        server.cleanup();
      }
    }
  });

  test(`an approval appears live with a badge, is approved with a reason, wakes the agent once, and leaves a decision page in company memory, at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      serviceWorkers: "allow",
    });
    const page = await context.newPage();
    const watch = watchPage(page);

    try {
      server = await startZeroheadServer({
        fakeScenario: "ask_approval",
        env: { ZEROHEAD_FAKE_APPROVAL_TITLE: "Approve the database migration" },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await pairAndCreateCompany(page, server, "Approval Co");
      await createProjectAndAgent(page, vp, server);

      // No badge while nothing waits.
      await navFor(page, vp).getByRole("link", { name: "Tasks" }).click();
      await expect(page.getByTestId(vp.isPhone ? "approvals-badge-mobile" : "approvals-badge-desktop")).toHaveCount(0);

      await createTaskForAda(page, vp, "Migrate the database");

      // The approval appears live, with the badge, while the owner is on another screen.
      const badge = page.getByTestId(vp.isPhone ? "approvals-badge-mobile" : "approvals-badge-desktop");
      await expect(badge).toHaveText("1", { timeout: 30_000 });

      await openApprovals(page, vp);
      const waiting = page.getByRole("region", { name: /Waiting for you/ });
      await expect(waiting.getByRole("link", { name: "Approve the database migration" })).toBeVisible();
      await expect(waiting).toContainText("Ada");
      await expect(waiting).toContainText("plan");
      await expect(waiting.getByRole("link", { name: /Migrate the database/ })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-approvals`, vp);
      await saveScreenshot(page, `${vp.name}-approvals-light.png`);
      await saveDarkScreenshot(page, `${vp.name}-approvals-dark.png`);

      // Open it: details through the safe renderer, a reason, then a confirmation.
      await waiting.getByRole("link", { name: "Approve the database migration" }).click();
      await expect(page.getByRole("heading", { name: "Approve the database migration", level: 1 })).toBeVisible();
      await expect(page.getByText(/The fake agent is asking the owner to approve task/)).toBeVisible();
      const reason = page.getByLabel("Reason (optional)");
      await reason.fill("Backups verified; go ahead.");

      // The reason is unsaved text: leaving asks first, and keeping it keeps it.
      await navFor(page, vp).getByRole("link", { name: "Tasks" }).click();
      const guard = page.getByRole("dialog");
      await expect(guard.getByRole("heading", { name: "Discard unsaved changes?" })).toBeVisible();
      await guard.getByRole("button", { name: "Keep editing" }).click();
      await expect(guard).toBeHidden();
      await expect(reason).toHaveValue("Backups verified; go ahead.");

      await assertScreenLayout(page, `${vp.name}-approval-open`, vp);
      await saveScreenshot(page, `${vp.name}-approval-open-light.png`);
      await page.getByRole("button", { name: "Approve", exact: true }).click();
      await expect(page.getByRole("group", { name: "Confirm your decision" })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-approval-confirm`, vp);
      await saveScreenshot(page, `${vp.name}-approval-confirm-light.png`);
      await page.getByRole("button", { name: "Confirm approval" }).click();
      await expect(page.getByText(/Approved\. Ada will run again once, and is shown your reason\./)).toBeVisible();
      await expect(page.getByText("The decision", { exact: true })).toBeVisible();
      await expect(page.getByText("Backups verified; go ahead.")).toBeVisible();
      await expect(page.getByRole("link", { name: "Decision page in company memory" })).toBeVisible({ timeout: 15_000 });
      await assertScreenLayout(page, `${vp.name}-approval-decided`, vp);
      await saveScreenshot(page, `${vp.name}-approval-decided-light.png`);

      // The agent is woken and runs exactly once more (that run asks again, which wakes nobody).
      await expect.poll(() => runCount(page, vp), { timeout: 30_000, intervals: [1500] }).toBe(2);
      await page.waitForTimeout(3_000);
      expect(await runCount(page, vp)).toBe(2);

      // The decision list: what was decided, by whom, the reason, and the memory page.
      await openApprovals(page, vp);
      const decided = page.getByRole("region", { name: "Decided" });
      await expect(decided).toContainText("Approved");
      await expect(decided).toContainText("by You");
      await expect(decided).toContainText("Reason: Backups verified; go ahead.");
      // The second run asked again, so one new approval is waiting.
      await expect(waiting.getByRole("link", { name: "Approve the database migration" })).toBeVisible({ timeout: 15_000 });
      await expect(page.getByTestId("approvals-waiting-count")).toHaveText("1");
      await assertScreenLayout(page, `${vp.name}-approvals-decided`, vp);
      await saveScreenshot(page, `${vp.name}-approvals-decided-light.png`);

      // The decision page is in company memory.
      await decided.getByRole("link", { name: "Decision page in company memory" }).click();
      await expect(page.getByText(/decisions\/approval-/)).toBeVisible();
      await expect(page.getByText("Backups verified; go ahead.").first()).toBeVisible();
      await expect(page.locator("main")).toContainText("Approve the database migration");
      await assertScreenLayout(page, `${vp.name}-decision-memory-page`, vp);

      watch.assertClean();
    } finally {
      await context.close();
      if (server) {
        await server.stop();
        server.cleanup();
      }
    }
  });

  test(`subscription usage and the notifications setting, with no request to any push service, at ${vp.name} (${vp.width}x${vp.height})`, async () => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    // The default headless shell never grants notification permission. The full browser in
    // headless mode does, which lets this test reach the real "off" and "turn on" states.
    const browser: Browser = await chromium.launch({ channel: "chromium" });
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      serviceWorkers: "allow",
    });
    await blockPushSubscribe(context);
    const page = await context.newPage();
    const watch = watchPage(page);
    let exhaust = false;

    try {
      // `text_only` makes the fake Claude Code agent report its five-hour and seven-day windows.
      server = await startZeroheadServer({ fakeScenario: "text_only" });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      // For the "window is full" look, which the fake agent cannot produce, the answer to
      // `usage.windows` is rewritten on its way to the page. Everything else is the real server.
      await page.routeWebSocket(/\/ws$/, (ws) => {
        const upstream = ws.connectToServer();
        const usageRequestIds = new Set<string>();
        ws.onMessage((message) => {
          try {
            const parsed = JSON.parse(String(message)) as { id?: string; method?: string };
            if (parsed.method === "usage.windows" && parsed.id) usageRequestIds.add(parsed.id);
          } catch {
            // not JSON
          }
          upstream.send(message);
        });
        upstream.onMessage((message) => {
          if (exhaust) {
            try {
              const parsed = JSON.parse(String(message)) as {
                id?: string;
                result?: { windows?: Array<Record<string, unknown>> };
              };
              if (parsed.id && usageRequestIds.has(parsed.id) && parsed.result?.windows) {
                const resets = Date.now() + 2 * 3_600_000 + 17 * 60_000;
                parsed.result.windows = parsed.result.windows.map((w, i) =>
                  i === 0 ? { ...w, used_pct: 100, resets_at: resets, observed_at: Date.now() - 90_000 } : w,
                );
                ws.send(JSON.stringify(parsed));
                return;
              }
            } catch {
              // not JSON
            }
          }
          ws.send(message);
        });
      });

      await pairAndCreateCompany(page, server, "Usage Co");
      await createProjectAndAgent(page, vp, server);
      await createTaskForAda(page, vp, "Report usage");
      await navFor(page, vp).getByRole("link", { name: "Runs" }).click();
      await expect(page.getByText("Succeeded").first()).toBeVisible({ timeout: 30_000 });

      // Subscription usage: how full each window is, when it resets, when it was observed.
      await openSpending(page, vp);
      await page.getByRole("navigation", { name: "Spending sections" }).getByRole("link", { name: "Usage" }).click();
      await expect(page.getByRole("heading", { name: "Subscription usage", exact: true })).toBeVisible();
      const claude = page.getByRole("region", { name: "Claude Code" });
      await expect(claude).toBeVisible({ timeout: 15_000 });
      await expect(claude).toContainText("Five-hour window");
      await expect(claude).toContainText("50% used");
      await expect(claude).toContainText("25% used");
      await expect(claude).toContainText(/(Resets|Reset time was) .*UTC\)/);
      await expect(claude).toContainText(/last observed/);
      await expect(claude).toContainText("running normally");
      await assertScreenLayout(page, `${vp.name}-usage`, vp);
      await saveScreenshot(page, `${vp.name}-usage-light.png`);

      // A full window: agents of that type are held until the reset time, and "Clear this limit"
      // is available behind a confirmation for when the reported reset time was wrong.
      exhaust = true;
      await page.reload();
      const full = page.getByRole("region", { name: "Claude Code" });
      await expect(full).toContainText("100% used", { timeout: 15_000 });
      await expect(full).toContainText(/Agents of this type are held until it resets at/);
      await expect(full).toContainText("held");
      await expect(full.getByRole("button", { name: "Clear this limit" })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-usage-exhausted`, vp);
      await saveScreenshot(page, `${vp.name}-usage-exhausted-light.png`);
      await full.getByRole("button", { name: "Clear this limit" }).click();
      await expect(full.getByRole("button", { name: "Confirm clear" })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-usage-clear-confirm`, vp);
      await full.getByRole("button", { name: "Cancel" }).click();
      exhaust = false;

      // Notifications on this device: a plain state, and no push service is ever contacted.
      await chromeLinks(page, vp).getByRole("link", { name: vp.isPhone ? /Open settings/i : "Settings" }).click();
      await expect(page.getByRole("heading", { name: "Settings", exact: true })).toBeVisible();
      const state = page.getByTestId("notifications-state");
      await expect(state).toBeVisible();
      await expect(state).not.toHaveAttribute("data-state", "checking", { timeout: 15_000 });
      // 127.0.0.1 is a secure context, so it is never the "plain http" state here, and a browser
      // that has not been asked yet is simply "off" with a button.
      await expect(state).toHaveAttribute("data-state", "off");
      await expect(state).toContainText("Off on this device.");
      await expect(page.getByRole("button", { name: "Turn on notifications" })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-settings-notifications`, vp);
      await saveScreenshot(page, `${vp.name}-settings-notifications-light.png`);
      // Looking at the setting never subscribes anywhere.
      const looked = await pushSubscribeCalls(page);
      expect(looked.stubbed).toBe(true);
      expect(looked.calls).toBe(0);

      // Even with permission granted and "Turn on" pressed, the only subscribe is the refusing
      // stand-in installed above, so no push service is contacted and the app says it failed.
      await context.grantPermissions(["notifications"], { origin: new URL(server.baseUrl).origin });
      await page.reload();
      const stateAfter = page.getByTestId("notifications-state");
      await expect(stateAfter).toHaveAttribute("data-state", "off", { timeout: 15_000 });
      await page.getByRole("button", { name: "Turn on notifications" }).click();
      await expect(page.getByRole("alert")).toContainText(/Could not turn notifications on|Push is blocked in tests/);
      await expect(stateAfter).toHaveAttribute("data-state", "off");
      const pressed = await pushSubscribeCalls(page);
      expect(pressed.calls).toBe(1);
      await assertScreenLayout(page, `${vp.name}-settings-notifications-failed`, vp);

      watch.assertClean();
    } finally {
      await context.close();
      await browser.close();
      if (server) {
        await server.stop();
        server.cleanup();
      }
    }
  });

  test(`a run without reported usage shows an estimate on the run and against the budget, and a spend-recording fault stops runs until acknowledged, at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      serviceWorkers: "allow",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    const todayUtc = new Date().toISOString().slice(0, 10);

    try {
      // `no_turn` exits cleanly without reporting usage, so the server charges the reservation
      // as an estimate (`costs.estimate = 1`, `runs.estimated_cost_e7 = 5_000_000`).
      server = await startZeroheadServer({ fakeScenario: "no_turn" });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await pairAndCreateCompany(page, server, "Estimate Co");
      await createProjectAndAgent(page, vp, server);

      // Set a $2.00 company budget (with the default $0.50 held back per run).
      await openSpending(page, vp);
      await page.getByRole("button", { name: "Set a budget" }).first().click();
      const dialog = page.getByRole("dialog");
      await dialog.getByLabel("Monthly limit (dollars)").fill("2");
      await dialog.getByRole("button", { name: "Set budget" }).click();
      await expect(dialog).toBeHidden();

      // 1. Run without reported usage: estimate shows on the run detail page.
      await createTaskForAda(page, vp, "Unreported usage task");
      await navFor(page, vp).getByRole("link", { name: "Runs" }).click();
      await expect(page.getByText("Succeeded").first()).toBeVisible({ timeout: 30_000 });
      await page.locator('main a[href^="/runs/"]').first().click();
      await expect(page.getByRole("heading", { name: "Live log", exact: true })).toBeVisible();
      const costItem = page.locator("dl div").filter({ hasText: /^Cost/ });
      await expect(costItem).toContainText("$0.50 (estimate)");
      await expect(costItem).toContainText("Run ended without reporting usage.");
      await assertScreenLayout(page, `${vp.name}-run-estimate`, vp);
      await saveScreenshot(page, `${vp.name}-run-estimate-light.png`);

      // 2. Spending screen: estimate shown separately from priced spend, explained, and counted
      // against the budget bar ($0.50 of $2.00 = 25%).
      await openSpending(page, vp);
      await expect(page.getByTestId("estimates-notice")).toContainText(
        /runs that ended without reporting usage/i,
      );
      await expect(page.getByTestId("company-spent")).toContainText("$0.00");
      await expect(page.getByTestId("company-estimated")).toContainText("+ $0.50 estimated");
      const bar = page.getByRole("progressbar", { name: /Company budget: \$0\.50 of \$2\.00/ });
      await expect(bar).toBeVisible();
      await expect(bar).toHaveAttribute("aria-valuenow", "25");
      await assertScreenLayout(page, `${vp.name}-spending-estimate`, vp);
      await saveScreenshot(page, `${vp.name}-spending-estimate-light.png`);
      await saveDarkScreenshot(page, `${vp.name}-spending-estimate-dark.png`);

      // 3. Costs screen: estimated spend appears in its own total and column.
      await page.getByRole("navigation", { name: "Spending sections" }).getByRole("link", { name: "Costs" }).click();
      await expect(page.getByRole("heading", { name: "Costs", exact: true })).toBeVisible();
      await expect(page.getByTestId("costs-estimated-total")).toContainText("$0.50");
      await expect(page.getByRole("table", { name: "By agent" }).getByRole("row", { name: /Ada/ })).toContainText("$0.50");
      await expect(page.getByRole("table", { name: "By day (UTC)" })).toContainText(todayUtc);
      await assertScreenLayout(page, `${vp.name}-costs-estimate`, vp);
      await saveScreenshot(page, `${vp.name}-costs-estimate-light.png`);

      // 4. Spend-recording fault: block writes to `costs` so the next run raises a real fault.
      runCompanySql(
        server.homeDir,
        `CREATE TRIGGER e2e_block_costs BEFORE INSERT ON costs BEGIN SELECT RAISE(ABORT, 'disk full'); END;`,
      );
      await createTaskForAda(page, vp, "Faulting spend task");
      await openSpending(page, vp);
      const faultBanner = page.getByTestId("spend-fault-banner");
      await expect(faultBanner).toBeVisible({ timeout: 30_000 });
      await expect(faultBanner).toContainText("Spend could not be recorded");
      await expect(faultBanner).toContainText("Missing spend is not reconstructed.");
      await expect(faultBanner.getByRole("link", { name: "Open run" })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-spending-fault`, vp);
      await saveScreenshot(page, `${vp.name}-spending-fault-light.png`);
      await saveDarkScreenshot(page, `${vp.name}-spending-fault-dark.png`);

      // Held agent names the spend-recording fault (never mislabelled as a monthly budget),
      // and "Run now" refuses with the fault reason.
      await navFor(page, vp).getByRole("link", { name: "Agents" }).click();
      const heldList = page.getByRole("list", { name: "Why this agent is not running" });
      await expect(heldList).toBeVisible({ timeout: 15_000 });
      await expect(heldList).toContainText("Held: spend could not be recorded for this company.");
      await expect(heldList).not.toContainText("monthly budget");
      await page.getByRole("button", { name: "Run Ada now" }).click();
      await expect(page.getByRole("alert")).toContainText(/Spend could not be recorded/i);
      await assertScreenLayout(page, `${vp.name}-agent-fault`, vp);
      await saveScreenshot(page, `${vp.name}-agent-fault-light.png`);

      // 5. Acknowledge behind confirmation: drop the trigger, acknowledge, and the fault clears.
      runCompanySql(server.homeDir, `DROP TRIGGER e2e_block_costs;`);
      await openSpending(page, vp);
      await expect(faultBanner).toBeVisible();
      await faultBanner.getByRole("button", { name: "Acknowledge" }).click();
      await expect(faultBanner.getByRole("button", { name: "Confirm acknowledge" })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-spending-fault-confirm`, vp);
      await faultBanner.getByRole("button", { name: "Confirm acknowledge" }).click();
      await expect(faultBanner).toBeHidden({ timeout: 15_000 });

      await navFor(page, vp).getByRole("link", { name: "Agents" }).click();
      await expect(page.getByRole("heading", { name: "Agents", exact: true })).toBeVisible();
      await expect(page.getByRole("list", { name: "Why this agent is not running" })).toBeHidden({
        timeout: 15_000,
      });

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
