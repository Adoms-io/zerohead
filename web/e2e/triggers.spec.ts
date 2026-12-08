import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import {
  FAKE_AGENT_BIN,
  REPO_ROOT,
  ZEROHEAD_BIN,
  startZeroheadServer,
  type RunningServer,
} from "./server";
import {
  VIEWPORTS,
  assertScreenLayout,
  blockPushSubscribe,
  ensureScreenshotDirs,
  openSection,
  watchPage,
  openOtherSettings,
} from "./helpers";

// Composio triggers (`plan/11` milestones 5–6) end to end: a real `zerohead serve` built with
// `--features test-composio`, `ZEROHEAD_TEST_COMPOSIO_HOOKS=1` (the server takes signed events
// itself, standing in for zerohead Connect), the loopback `composio_standin` (which signs and
// sends them) and `zerohead-fake-agent`. Nothing contacts Composio or any outside host.

const COMPOSIO_KEY = ["made", "up", "composio", "trigger", "key"].join("-");
const EXE_SUFFIX = process.platform === "win32" ? ".exe" : "";
const COMPOSIO_STANDIN_BIN = path.join(
  REPO_ROOT,
  "target",
  "debug",
  "examples",
  `composio_standin${EXE_SUFFIX}`,
);

async function startStandin(): Promise<{ url: string; stop: () => Promise<void> }> {
  const env = { ...process.env, CARGO_BUILD_JOBS: "4", TMPDIR: "/tmp" };
  execFileSync(
    "cargo",
    ["build", "-p", "zerohead-connectors", "--features", "test-support", "--example", "composio_standin"],
    { cwd: REPO_ROOT, stdio: "inherit", env },
  );
  execFileSync(
    "cargo",
    ["build", "-p", "zerohead", "--features", "test-composio", "-p", "zerohead-fake-agent"],
    { cwd: REPO_ROOT, stdio: "inherit", env },
  );
  const child: ChildProcess = spawn(COMPOSIO_STANDIN_BIN, [COMPOSIO_KEY], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  const url = await new Promise<string>((resolve, reject) => {
    let buffer = "";
    const timer = setTimeout(() => reject(new Error("composio_standin did not start")), 20_000);
    child.stdout?.on("data", (chunk: Buffer) => {
      buffer += chunk.toString("utf8");
      const line = buffer.split("\n").find((l) => l.startsWith("LISTENING "));
      if (line) {
        clearTimeout(timer);
        resolve(line.slice("LISTENING ".length));
      }
    });
    child.once("exit", () => reject(new Error("composio_standin exited early")));
  });
  return {
    url,
    stop: async () => {
      if (child.exitCode !== null) return;
      await new Promise<void>((resolve) => {
        child.once("exit", () => resolve());
        child.kill("SIGTERM");
        setTimeout(resolve, 3_000);
      });
    },
  };
}

async function deliver(standinUrl: string, webhookId: string, data: Record<string, unknown>) {
  const res = await fetch(`${standinUrl}/_test/deliver`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ slug: "GMAIL_NEW_GMAIL_MESSAGE", webhook_id: webhookId, data }),
  });
  expect(res.ok).toBe(true);
  expect(((await res.json()) as { status: number }).status).toBe(200);
}

async function setUp(page: Page, server: RunningServer, isPhone: boolean) {
  await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
  await page.getByLabel("Company name").fill("Trigger Co");
  await page.getByRole("button", { name: "Create company" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

  await openSection(page, isPhone, "Projects");
  await page.getByRole("button", { name: "New project" }).click();
  await page.getByLabel("Name").fill("Inbox");
  await page.getByLabel("Working folder").fill(server.projectDir);
  await page.getByRole("button", { name: "Create project" }).click();

  await openSection(page, isPhone, "Agents");
  await page.getByRole("button", { name: "New agent" }).click();
  await page.getByRole("button", { name: "More settings" }).click();
  await page.getByLabel("Name").fill("Ada");
  await page.getByLabel("What it does").fill("Inbox Lead");
  await page.getByLabel("Runs on").selectOption("claude_code");
  await openOtherSettings(page);
  await page.getByLabel("Command", { exact: true }).fill(FAKE_AGENT_BIN);
  await page.getByRole("button", { name: "Create agent" }).click();
  await expect(page.getByRole("main").getByRole("link", { name: /Ada/ })).toBeVisible();
}

test("Composio triggers: turn on, add, events become one task, the cap holds, Home says so, release", async ({
  browser,
}) => {
  ensureScreenshotDirs();
  const vp = VIEWPORTS[0]!;
  let server: RunningServer | null = null;
  let standin: Awaited<ReturnType<typeof startStandin>> | null = null;
  const context = await browser.newContext({
    viewport: { width: vp.width, height: vp.height },
    colorScheme: "dark",
    serviceWorkers: "allow",
  });
  await blockPushSubscribe(context);
  const page = await context.newPage();
  const watch = watchPage(page);

  try {
    standin = await startStandin();
    server = await startZeroheadServer({
      program: ZEROHEAD_BIN,
      fakeScenario: "complete_task",
      env: { ZEROHEAD_TEST_COMPOSIO_URL: standin.url, ZEROHEAD_TEST_COMPOSIO_HOOKS: "1" },
    });
    watch.setAllowedHost(new URL(server.baseUrl).host);
    await setUp(page, server, vp.isPhone);

    // Settings → Composio: the key, then triggers on (once).
    await openSection(page, vp.isPhone, "Settings");
    const card = page.getByTestId("composio-card");
    await card.getByLabel("Composio API key").fill(COMPOSIO_KEY);
    await card.getByRole("button", { name: "Save and test key" }).click();
    await expect(card.getByTestId("composio-key-state")).toHaveText("Set");
    await card.getByRole("button", { name: "Turn on triggers" }).click();
    await expect(card.getByTestId("composio-triggers")).toContainText("Triggers are on.");

    // Connect Gmail.
    await openSection(page, vp.isPhone, "Connectors");
    await page.getByRole("button", { name: "Add connector" }).first().click();
    const [popup] = await Promise.all([
      context.waitForEvent("page"),
      page.getByRole("dialog").getByRole("button", { name: "Connect Gmail" }).click(),
    ]);
    await popup.waitForLoadState();
    await popup.close();
    await expect(page.getByTestId("composio-account-status")).toHaveText("Connected", {
      timeout: 15_000,
    });

    // Add a trigger that creates a task for Ada, at most one a day, waiting for the owner.
    const triggers = page.getByTestId("triggers-card");
    await triggers.getByRole("button", { name: "Add trigger" }).click();
    await triggers.getByLabel("Trigger", { exact: true }).selectOption({ label: "New Gmail message" });
    await expect(triggers.getByLabel("Label", { exact: true })).toHaveValue("INBOX");
    await triggers.getByLabel("When an event comes", { exact: true }).selectOption("create_task");
    await triggers.getByLabel("Agent", { exact: true }).selectOption({ label: "Ada" });
    await triggers.getByLabel("Task title (optional)", { exact: true }).fill("New email from {from}: {subject}");
    await triggers.getByLabel("Tasks a day, at most", { exact: true }).fill("1");
    await triggers.getByRole("button", { name: "Add trigger" }).click();
    const row = triggers.getByTestId("trigger-row");
    await expect(row).toContainText("Creates a task for Ada · 0 of 1 task today");
    await assertScreenLayout(page, "triggers-added", vp);

    // The first event creates a task; the same event again is dropped.
    await deliver(standin.url, "msg_one", { from: "grace@example.com", subject: "Hello" });
    await deliver(standin.url, "msg_one", { from: "grace@example.com", subject: "Hello" });
    await expect(row).toContainText("1 of 1 task today", { timeout: 15_000 });
    await row.getByRole("button", { name: "Events" }).click();
    await expect(row.getByTestId("trigger-event")).toHaveCount(1);
    await expect(row.getByTestId("trigger-outcome")).toHaveText(/Created task #1/);

    // Ada finishes it (the fake agent completes its task); the next event is over the cap.
    await openSection(page, vp.isPhone, "Tasks");
    await page.getByRole("main").getByRole("link", { name: "Finished" }).click();
    await expect(
      page.getByRole("main").getByRole("link", { name: /New email from grace@example.com: Hello/ }),
    ).toBeVisible({ timeout: 30_000 });
    await deliver(standin.url, "msg_two", { from: "alan@example.com", subject: "Again" });

    // Home says the trigger is held, and offers its page.
    await openSection(page, vp.isPhone, "Home");
    await expect(
      page.getByText("Gmail: new Gmail message reached its limit of 1 task today"),
    ).toBeVisible({ timeout: 15_000 });
    await assertScreenLayout(page, "triggers-home-held", vp);
    await page.getByRole("link", { name: "Look" }).click();

    // The trigger's page: the hold, the event held by its cap, then release once.
    await expect(row.getByTestId("trigger-hold")).toContainText(
      "Reached its limit of 1 task today. It records events and creates no task until you let it.",
    );
    await row.getByRole("button", { name: "Events" }).click();
    await expect(row.getByTestId("trigger-outcome").first()).toHaveText("Held by its cap");
    await row.getByRole("button", { name: "Show the event" }).first().click();
    await expect(row.getByText(/alan@example.com/).first()).toBeVisible();
    await assertScreenLayout(page, "triggers-events", vp);
    await row.getByRole("button", { name: "Let it create tasks again" }).click();
    await expect(row.getByTestId("trigger-hold")).toHaveCount(0);

    // Released: the next event creates a task again.
    await deliver(standin.url, "msg_three", { from: "ada@example.com", subject: "Third" });
    await expect(row.getByTestId("trigger-outcome").first()).toHaveText(/Created task #2/, {
      timeout: 15_000,
    });

    // Pause, then remove after confirming.
    await row.getByRole("button", { name: "Pause" }).click();
    await expect(row).toContainText("Paused");
    await row.getByRole("button", { name: "Remove" }).click();
    await row.getByRole("button", { name: "Remove it" }).click();
    await expect(triggers.getByTestId("trigger-row")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(COMPOSIO_KEY);
    watch.assertClean();
  } finally {
    await context.close();
    if (server) {
      await server.stop();
      server.cleanup();
    }
    if (standin) await standin.stop();
  }
});
