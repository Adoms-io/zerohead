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
  openNewTaskForm,
  fillProjectFolder,
  openSection,
  watchPage,
  type Viewport,
  createAgent,
} from "./helpers";

// Composio milestones 1–4 end-to-end against a real `zerohead serve` built with
// `--features test-composio`, the loopback stand-in (`composio_standin`), and `zerohead-fake-agent`.
// Nothing contacts real Composio or any external host.

const COMPOSIO_KEY = ["made", "up", "composio", "e2e", "key"].join("-");
const EXE_SUFFIX = process.platform === "win32" ? ".exe" : "";
const COMPOSIO_STANDIN_BIN = path.join(
  REPO_ROOT,
  "target",
  "debug",
  "examples",
  `composio_standin${EXE_SUFFIX}`,
);

interface ComposioStandin {
  url: string;
  stop: () => Promise<void>;
}

async function startComposioStandin(): Promise<ComposioStandin> {
  execFileSync(
    "cargo",
    ["build", "-p", "zerohead-connectors", "--features", "test-support", "--example", "composio_standin"],
    {
      cwd: REPO_ROOT,
      stdio: "inherit",
      env: { ...process.env, CARGO_BUILD_JOBS: "4", TMPDIR: "/tmp" },
    },
  );
  execFileSync(
    "cargo",
    ["build", "-p", "zerohead", "--features", "test-composio", "-p", "zerohead-fake-agent"],
    {
      cwd: REPO_ROOT,
      stdio: "inherit",
      env: { ...process.env, CARGO_BUILD_JOBS: "4", TMPDIR: "/tmp" },
    },
  );
  const child: ChildProcess = spawn(COMPOSIO_STANDIN_BIN, [COMPOSIO_KEY], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  const url = await new Promise<string>((resolve, reject) => {
    let buffer = "";
    let resolved = false;
    const timer = setTimeout(() => reject(new Error("composio_standin did not start")), 20_000);
    child.stdout?.on("data", (chunk: Buffer) => {
      buffer += chunk.toString("utf8");
      let nl = buffer.indexOf("\n");
      while (nl >= 0) {
        const line = buffer.slice(0, nl);
        buffer = buffer.slice(nl + 1);
        if (line.startsWith("LISTENING ")) {
          resolved = true;
          clearTimeout(timer);
          resolve(line.slice("LISTENING ".length));
        }
        nl = buffer.indexOf("\n");
      }
    });
    child.once("exit", () => {
      if (!resolved) reject(new Error("composio_standin exited early"));
    });
  });
  return {
    url,
    stop: async () => {
      if (child.exitCode !== null) return;
      await new Promise<void>((resolve) => {
        child.once("exit", () => resolve());
        child.kill("SIGTERM");
        setTimeout(() => {
          child.kill("SIGKILL");
          resolve();
        }, 3_000);
      });
    },
  };
}

async function pairAndCreateCompany(page: Page, server: RunningServer, name: string) {
  await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
  await expect(page.getByText("Create your first company")).toBeVisible();
  await page.getByLabel("Company name").fill(name);
  await page.getByRole("button", { name: "Create company" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();
}

async function createProjectAndAgent(page: Page, vp: Viewport, server: RunningServer) {
  await openSection(page, vp.isPhone, "Projects");
  await page.getByRole("button", { name: "New project" }).click();
  await page.getByLabel("Name").fill("Ops");
  await fillProjectFolder(page, server.projectDir);
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByText("Ops")).toBeVisible();

  await openSection(page, vp.isPhone, "Agents");
  await createAgent(page, {
    name: "Ada",
    title: "Ops Lead",
    command: FAKE_AGENT_BIN,
    instructions: "Use Gmail tools carefully.",
  });
  await expect(page.getByRole("main").getByRole("link", { name: /Ada/ })).toBeVisible();
}

async function createTaskForAda(page: Page, vp: Viewport, title: string) {
  await openSection(page, vp.isPhone, "Tasks");
  await openNewTaskForm(page);
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Title").fill(title);
  await dialog.getByLabel("Description").fill("Use Gmail through Composio.");
  await dialog.getByLabel("Assignee", { exact: true }).selectOption({ label: "Ada — Ops Lead" });
  await dialog.getByText("More options").click();
  await dialog.getByLabel("Project", { exact: true }).selectOption({ label: "Ops" });
  await dialog.getByRole("button", { name: "Create task" }).click();
  await expect(dialog).toBeHidden();
}

async function noSecretInPage(page: Page) {
  await expect(page.locator("body")).not.toContainText(COMPOSIO_KEY);
  expect(await page.content()).not.toContain(COMPOSIO_KEY);
  const stored = await page.evaluate(() =>
    JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage)]),
  );
  expect(stored).not.toContain(COMPOSIO_KEY);
}

test("Composio key, Connect Link, tool picker, approval-gated execution, version update, expiry on Home, and disconnect", async ({
  browser,
}) => {
  ensureScreenshotDirs();
  const vp = VIEWPORTS[0]!; // Desktop 1280x800
  let server: RunningServer | null = null;
  let standin: ComposioStandin | null = null;
  const context = await browser.newContext({
    viewport: { width: vp.width, height: vp.height },
    colorScheme: "light",
    serviceWorkers: "allow",
  });
  await blockPushSubscribe(context);
  const page = await context.newPage();
  const watch = watchPage(page);
  const received: string[] = [];
  page.on("websocket", (socket) => {
    socket.on("framereceived", (frame) => received.push(String(frame.payload)));
  });

  try {
    standin = await startComposioStandin();
    server = await startZeroheadServer({
      program: ZEROHEAD_BIN,
      fakeScenario: "use_connector",
      env: {
        ZEROHEAD_TEST_COMPOSIO_URL: standin.url,
        ZEROHEAD_FAKE_CONNECTOR_TOOL: "x_gmail_GMAIL_SEND_EMAIL",
        ZEROHEAD_FAKE_CONNECTOR_ARGS: JSON.stringify({ to: "alice@example.com", body: "Hello" }),
      },
    });
    watch.setAllowedHost(new URL(server.baseUrl).host);

    await pairAndCreateCompany(page, server, "Composio Co");
    await createProjectAndAgent(page, vp, server);

    // 1. Settings → Composio: save key once, never shown again.
    await openSection(page, vp.isPhone, "Settings");
    await page.getByRole("navigation", { name: "Settings sections" }).getByRole("link", { name: /^Tools/ }).click();
    const card = page.getByTestId("composio-card");
    await expect(card).toBeVisible();
    await expect(card.getByTestId("composio-key-state")).toHaveText("Not set");
    await card.getByRole("button", { name: "Use a project key instead" }).click();
    await card.getByLabel("Composio API key").fill(COMPOSIO_KEY);
    await card.getByRole("button", { name: "Save and test key" }).click();
    await expect(card.getByTestId("composio-key-state")).toHaveText("Set");
    await noSecretInPage(page);
    await assertScreenLayout(page, "composio-settings", vp);

    // 2. Connectors → Add connector → Connect Gmail via Connect Link.
    await openSection(page, vp.isPhone, "Connectors");
    await page.getByRole("button", { name: "Add connector" }).first().click();
    const sheet = page.getByRole("dialog");
    const [popup] = await Promise.all([
      context.waitForEvent("page"),
      sheet.getByRole("button", { name: "Connect Gmail" }).click(),
    ]);
    // Complete Connect Link sign-in in the new tab (stand-in marks connected account ACTIVE).
    await popup.waitForLoadState();
    await popup.close();

    // Back in zerohead: Gmail detail page moves to Connected via background poll.
    await expect(page.getByRole("heading", { level: 1, name: "Gmail" })).toBeVisible();
    await expect(page.getByTestId("composio-account-status")).toHaveText("Connected", {
      timeout: 15_000,
    });
    await assertScreenLayout(page, "composio-detail-connected", vp);

    // 3. Tools are grouped into Read tools and Write tools, with per-tool enable/disable.
    const readSection = page.getByTestId("connector-tools-read");
    const writeSection = page.getByTestId("connector-tools-write");
    await expect(readSection).toContainText("GMAIL_FETCH_EMAILS");
    await expect(writeSection).toContainText("GMAIL_SEND_EMAIL");

    // Toggle GMAIL_SEND_EMAIL off and back on.
    const sendEnable = writeSection.getByRole("switch", { name: "Enable GMAIL_SEND_EMAIL" });
    await expect(sendEnable).toBeChecked();
    await sendEnable.click();
    await expect(sendEnable).not.toBeChecked();
    await sendEnable.click();
    await expect(sendEnable).toBeChecked();

    // Enable granular control in Settings so Who may use it is available, then grant GMAIL_SEND_EMAIL.
    const gmailUrl = page.url();
    await expect(page.getByTestId("connector-access-default-note")).toContainText(
      "All agents can use enabled tools",
    );
    await page.getByRole("link", { name: "Enable granular control in Settings" }).click();
    const granularSwitch = page.getByRole("switch", { name: "Granular connector control" });
    await expect(granularSwitch).not.toBeChecked();
    await granularSwitch.click();
    await expect(granularSwitch).toBeChecked();
    await page.goto(gmailUrl);

    await page.getByRole("button", { name: "Customize per agent" }).click();
    await page.getByLabel("Agent", { exact: true }).selectOption({ label: "Ada" });
    const picker = page.getByTestId("grant-tool-picker");
    await expect(picker).toBeVisible();
    await picker.getByLabel(/GMAIL_SEND_EMAIL/).check();
    await page.getByRole("button", { name: "Grant access" }).click();
    await expect(page.getByText("Only GMAIL_SEND_EMAIL")).toBeVisible();

    // 4. Ada runs, requests approval for GMAIL_SEND_EMAIL, owner approves, Ada executes once.
    await createTaskForAda(page, vp, "Send intro email");
    await expect(page.getByTestId("needs-count-desktop")).toHaveText("1", { timeout: 30_000 });

    await openSection(page, vp.isPhone, "Approvals");
    await page.getByRole("link", { name: /Run GMAIL_SEND_EMAIL on Gmail/ }).click();
    await page.getByRole("button", { name: "Approve" }).click();
    await page.getByRole("button", { name: "Confirm approval" }).click();
    await expect(page.getByText("Approved. Ada will run again once.")).toBeVisible({
      timeout: 30_000,
    });

    // Wait for Ada's second run to execute the approved call and increment monthly calls to 1.
    await openSection(page, vp.isPhone, "Connectors");
    await expect(page.getByTestId("composio-monthly-calls")).toHaveText(
      "1 Composio call this month",
      { timeout: 30_000 },
    );

    // 5. Bump version on stand-in -> Update to 20260201_00 on Gmail page.
    const bumpRes = await fetch(`${standin.url}/_test/bump_version/gmail/20260201_00`, {
      method: "POST",
    });
    expect(bumpRes.ok).toBe(true);

    await page.getByRole("link", { name: "Gmail" }).click();
    await page.getByRole("button", { name: "Refresh tools" }).click();
    await page.getByRole("button", { name: "Update to 20260201_00" }).click();
    await expect(page.getByTestId("pinned-version")).toHaveText("20260201_00");

    // 6. Expire connected account on stand-in -> agent call detects expiry -> Home shows Reconnect.
    const execsRes = await fetch(`${standin.url}/_test/executions`);
    const execsJson = (await execsRes.json()) as {
      executions: Array<{ connected_account_id: string }>;
    };
    const accountId = execsJson.executions[0]!.connected_account_id;
    const expireRes = await fetch(`${standin.url}/_test/expire/${encodeURIComponent(accountId)}`, {
      method: "POST",
    });
    expect(expireRes.ok).toBe(true);

    // Turn off approval on GMAIL_SEND_EMAIL so the next run calls directly and hits expiry.
    const sendSwitch = page.getByRole("switch", { name: "Needs my approval: GMAIL_SEND_EMAIL" });
    await sendSwitch.click();
    await expect(sendSwitch).not.toBeChecked();

    await createTaskForAda(page, vp, "Try sending after expiry");
    await openSection(page, vp.isPhone, "Home");
    await expect(page.getByText(/Gmail\s+needs you to sign in again\./)).toBeVisible({
      timeout: 30_000,
    });
    await assertScreenLayout(page, "composio-home-expired", vp);

    // 7. Click Reconnect from Home -> go to Gmail page -> Disconnect.
    await page.getByRole("link", { name: "Reconnect" }).click();
    await expect(page.getByTestId("composio-account-status")).toHaveText("Sign-in expired");
    await page.getByRole("button", { name: "Disconnect" }).click();
    await page.getByRole("button", { name: "Confirm disconnect" }).click();
    await expect(page.getByTestId("composio-account-status")).toHaveText("Disconnected");

    // 8. Import from Composio picks up project accounts directly, and Outside tools switch toggles.
    const addAcctRes = await fetch(`${standin.url}/_test/add_account`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        id: "ca_e2e_proj",
        user_id: "proj-owner",
        toolkit_slug: "slack",
        status: "ACTIVE",
        label: "team@example.com",
      }),
    });
    expect(addAcctRes.ok).toBe(true);
    await openSection(page, vp.isPhone, "Connectors");
    await page.getByRole("button", { name: "Import from Composio" }).click();
    await expect(page.getByText(/Imported 1: Slack\./)).toBeVisible({ timeout: 15_000 });
    await page.getByRole("link", { name: "Slack" }).click();
    await expect(page.getByText("From your Composio project")).toBeVisible();

    await openSection(page, vp.isPhone, "Settings");
    await page.getByRole("navigation", { name: "Settings sections" }).getByRole("link", { name: /^Company/ }).click();
    const outsideSwitch = page.getByRole("switch", { name: "Ask me before outside tool calls" });
    await expect(outsideSwitch).toBeChecked();
    await outsideSwitch.click();
    await expect(outsideSwitch).not.toBeChecked();

    // Key never appeared in any websocket frame or page.
    await noSecretInPage(page);
    expect(received.join("\n")).not.toContain(COMPOSIO_KEY);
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
