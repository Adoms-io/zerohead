import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import {
  FAKE_AGENT_BIN,
  REPO_ROOT,
  startZeroheadServer,
  type RunningServer,
} from "./server";
import {
  VIEWPORTS,
  assertScreenLayout,
  blockPushSubscribe,
  ensureScreenshotDirs,
  saveDarkScreenshot,
  saveScreenshot,
  watchPage,
  type Viewport,
  fillProjectFolder,
  openSection,
  openNewTaskForm,
  createAgent,
} from "./helpers";

// Connectors, against the real server, the fake agent and the connectors crate's stand-in MCP
// server (a program on loopback; nothing outside this computer is contacted). The agent is
// granted one tool, which needs approval; it asks, the owner approves in the inbox, and the
// agent's next run makes the call exactly once. No credential may appear in the page or in any
// message the app receives.

const SECRET = "tok_Zq81Vw7LmNx40Pk2";
const EXE_SUFFIX = process.platform === "win32" ? ".exe" : "";
const STANDIN_BIN = path.join(REPO_ROOT, "target", "debug", "examples", `standin${EXE_SUFFIX}`);

interface Standin {
  url: string;
  calls: string[];
  stop: () => Promise<void>;
}

async function startStandin(): Promise<Standin> {
  execFileSync("cargo", ["build", "-p", "zerohead-connectors", "--example", "standin"], {
    cwd: REPO_ROOT,
    stdio: "inherit",
    env: { ...process.env, CARGO_BUILD_JOBS: "4" },
  });
  const child: ChildProcess = spawn(STANDIN_BIN, [], { stdio: ["ignore", "pipe", "inherit"] });
  const calls: string[] = [];
  const url = await new Promise<string>((resolve, reject) => {
    let buffer = "";
    let resolved = false;
    const timer = setTimeout(() => reject(new Error("the stand-in did not start")), 20_000);
    child.stdout?.on("data", (chunk: Buffer) => {
      buffer += chunk.toString("utf8");
      let newline = buffer.indexOf("\n");
      while (newline >= 0) {
        const line = buffer.slice(0, newline);
        buffer = buffer.slice(newline + 1);
        if (line.startsWith("LISTENING ")) {
          resolved = true;
          clearTimeout(timer);
          resolve(line.slice("LISTENING ".length));
        } else if (line.startsWith("CALL ")) {
          calls.push(line.slice("CALL ".length));
        }
        newline = buffer.indexOf("\n");
      }
    });
    child.once("exit", () => {
      if (!resolved) reject(new Error("the stand-in exited early"));
    });
  });
  return {
    url,
    calls,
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
  await page.getByLabel("Name").fill("Core Platform");
  await fillProjectFolder(page, server.projectDir);
  await page.getByRole("button", { name: "Create project" }).click();
  await expect(page.getByText("Core Platform")).toBeVisible();

  await openSection(page, vp.isPhone, "Agents");
  await createAgent(page, {
    name: "Ada",
    title: "Staff Engineer",
    command: FAKE_AGENT_BIN,
    instructions: "Use the connected services carefully.",
  });
  await expect(page.getByRole("main").getByRole("link", { name: /Ada/ })).toBeVisible();
}

async function createTaskForAda(page: Page, vp: Viewport, title: string) {
  await openSection(page, vp.isPhone, "Tasks");
  await expect(page.getByLabel("New task")).toBeVisible();
  await openNewTaskForm(page);
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Title").fill(title);
  await dialog.getByLabel("Description").fill("Echo something through the connector.");
  await dialog.getByLabel("Assignee", { exact: true }).selectOption({ label: "Ada — Staff Engineer" });
  await dialog.getByText("More options").click();
  await dialog.getByLabel("Project", { exact: true }).selectOption({ label: "Core Platform" });
  await dialog.getByRole("button", { name: "Create task" }).click();
  await expect(dialog).toBeHidden();
}

async function openConnectors(page: Page, vp: Viewport) {
  await openSection(page, vp.isPhone, "Connectors");
  await expect(page.getByRole("heading", { name: "Connectors", exact: true })).toBeVisible();
}

async function noSecretInPage(page: Page) {
  await expect(page.locator("body")).not.toContainText(SECRET);
  expect(await page.content()).not.toContain(SECRET);
  // Nor in anything the browser holds for the page's origin.
  const stored = await page.evaluate(() =>
    JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage)]),
  );
  expect(stored).not.toContain(SECRET);
}

for (const vp of VIEWPORTS) {
  test(`a custom connector is added, tested and granted; a call that needs approval waits, is approved in the inbox and is made once, at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    let standin: Standin | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      serviceWorkers: "allow",
    });
    await blockPushSubscribe(context);
    const page = await context.newPage();
    const watch = watchPage(page);
    // Every message the app receives from the server.
    const received: string[] = [];
    page.on("websocket", (socket) => {
      socket.on("framereceived", (frame) => received.push(String(frame.payload)));
    });

    try {
      standin = await startStandin();
      server = await startZeroheadServer({ fakeScenario: "use_connector" });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await pairAndCreateCompany(page, server, "Connect Co");
      await createProjectAndAgent(page, vp, server);

      // 1. Nothing is connected yet, and the screen says what that means.
      await openConnectors(page, vp);
      await expect(page.getByText("No connectors yet")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-connectors-empty`, vp);
      await saveScreenshot(page, `${vp.name}-connectors-empty-light.png`);

      // 2. No MCP preset is left (GitHub, Slack and Google Workspace come through Composio).
      await page.getByRole("button", { name: "Add connector" }).first().click();
      const sheet = page.getByRole("dialog");
      await expect(sheet.getByRole("button", { name: "Add a custom server" })).toBeVisible();
      await expect(sheet.getByRole("list", { name: "Presets" })).toHaveCount(0);
      await assertScreenLayout(page, `${vp.name}-connectors-presets`, vp);
      await saveScreenshot(page, `${vp.name}-connectors-presets-light.png`);

      // 3. A custom server on the stand-in. The credential goes into a field that hides it.
      await sheet.getByRole("button", { name: "Add a custom server" }).click();
      await sheet.getByLabel("Name", { exact: true }).fill("Stand-in");
      await expect(sheet.getByLabel("Short name")).toHaveValue("standin");
      await sheet.getByLabel("Short name").fill("stand");
      await sheet.getByLabel("Address").fill(standin.url);
      await sheet.getByLabel("Credential").fill(SECRET);
      await expect(sheet.getByLabel("Credential")).toHaveAttribute("type", "password");
      await assertScreenLayout(page, `${vp.name}-connectors-add-custom`, vp);
      await saveScreenshot(page, `${vp.name}-connectors-add-custom-light.png`);
      await sheet.getByRole("button", { name: "Add connector" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "Stand-in" })).toBeVisible();
      await expect(page.getByTestId("credential-state")).toHaveText("Set");
      await noSecretInPage(page);

      // 4. Test the connection: compact multi-column tools, descriptions hidden until toggled,
      //    each with Enable and Needs approval switches.
      await page.getByRole("button", { name: "Test connection" }).click();
      const tools = page.getByTestId("connector-tools-write");
      await expect(tools).toBeVisible();
      await expect(tools.getByTestId("connector-tool").filter({ hasText: "echo" })).toHaveCount(1);
      // Toggle description on and off via per-tool info button and top Show descriptions button.
      const infoBtn = tools.getByRole("button", { name: "Description for echo" });
      await expect(infoBtn).toHaveAttribute("aria-expanded", "false");
      await infoBtn.click();
      await expect(infoBtn).toHaveAttribute("aria-expanded", "true");
      await infoBtn.click();
      await expect(infoBtn).toHaveAttribute("aria-expanded", "false");
      // Disable and re-enable echo via Enable switch.
      const enableSwitch = tools.getByRole("switch", { name: "Enable echo" });
      await expect(enableSwitch).toBeChecked();
      await enableSwitch.click();
      await expect(enableSwitch).not.toBeChecked();
      await enableSwitch.click();
      await expect(enableSwitch).toBeChecked();

      const echoSwitch = tools.getByRole("switch", { name: "Needs my approval: echo" });
      await expect(echoSwitch).toBeChecked();
      // Off, then on again: a tool's approval is the owner's switch.
      await echoSwitch.click();
      await expect(echoSwitch).not.toBeChecked();
      await expect(page.getByTestId("approval-rule")).toContainText("except: echo");
      await echoSwitch.click();
      await expect(echoSwitch).toBeChecked();
      await expect(page.getByTestId("approval-rule")).toHaveText("Every call needs your approval.");
      await assertScreenLayout(page, `${vp.name}-connector-tested`, vp);
      await saveScreenshot(page, `${vp.name}-connector-tested-light.png`);
      await saveDarkScreenshot(page, `${vp.name}-connector-tested-dark.png`);
      await noSecretInPage(page);

      // 5. Default access is all agents; enable Granular connector control in Settings, then grant Ada one tool.
      const connectorUrl = page.url();
      await expect(page.getByTestId("connector-access-default-note")).toContainText(
        "All agents can use enabled tools",
      );
      await page.getByRole("link", { name: "Enable granular control in Settings" }).click();
      const granularSwitch = page.getByRole("switch", { name: "Granular connector control" });
      await expect(granularSwitch).not.toBeChecked();
      await granularSwitch.click();
      await expect(granularSwitch).toBeChecked();
      await page.goto(connectorUrl);

      await page.getByRole("button", { name: "Customize per agent" }).click();
      await page.getByLabel("Agent", { exact: true }).selectOption({ label: "Ada" });
      await page.getByLabel("What it may use").selectOption("tools");
      await page.getByLabel("Tool names").fill("echo");
      await page.getByRole("button", { name: "Grant access" }).click();
      await expect(page.getByText("Only echo")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-connector-access`, vp);
      await saveScreenshot(page, `${vp.name}-connector-access-light.png`);

      // 6. The agent's run: it calls the tool, which waits for the owner. Nothing was called.
      await createTaskForAda(page, vp, "Echo something");
      await expect(
        page.getByTestId(vp.isPhone ? "needs-count-mobile" : "needs-count-desktop"),
      ).toHaveText("1", { timeout: 30_000 });
      expect(standin.calls).toEqual([]);

      // 7. The inbox says exactly what will run.
      await openSection(page, vp.isPhone, "Approvals");
      await expect(page.getByTestId("external-line")).toContainText("Calls echo on Stand-in");
      await assertScreenLayout(page, `${vp.name}-approvals-external`, vp);
      await saveScreenshot(page, `${vp.name}-approvals-external-light.png`);
      await page.getByRole("link", { name: "Run echo on Stand-in" }).click();
      const card = page.getByTestId("external-action");
      await expect(card).toContainText("This will call an outside tool");
      await expect(card).toContainText("Stand-in");
      await expect(card.getByTestId("external-arguments")).toContainText("hello from the fake agent");
      await expect(card).toContainText("Waiting for your decision. Nothing has been called.");
      await assertScreenLayout(page, `${vp.name}-approval-external-detail`, vp);
      await saveScreenshot(page, `${vp.name}-approval-external-detail-light.png`);
      await saveDarkScreenshot(page, `${vp.name}-approval-external-detail-dark.png`);

      // 8. Approve. The agent is woken once, repeats the call, and it is made exactly once.
      await page.getByRole("button", { name: "Approve" }).click();
      await page.getByRole("button", { name: "Confirm approval" }).click();
      await expect(page.getByText(/^Approved\. Ada will run again once/)).toBeVisible();
      await expect.poll(() => standin.calls.length, { timeout: 30_000 }).toBe(1);
      expect(standin.calls[0]).toContain("echo");
      expect(standin.calls[0]).toContain("hello from the fake agent");

      // 9. The call is in the history, on the connector and on the agent.
      await openConnectors(page, vp);
      await page.getByRole("link", { name: "Stand-in" }).click();
      const calls = page.getByRole("list", { name: "Calls to outside tools" });
      await expect(calls.getByTestId("connector-call")).toHaveCount(2, { timeout: 30_000 });
      await expect(calls).toContainText("Done");
      await expect(calls).toContainText("ran on your approval");
      await expect(calls).toContainText("Waiting for your approval");
      await expect(calls).toContainText("x_stand_echo");
      await expect(calls).toContainText("by Ada");
      await assertScreenLayout(page, `${vp.name}-connector-calls`, vp);
      await saveScreenshot(page, `${vp.name}-connector-calls-light.png`);

      await openSection(page, vp.isPhone, "Agents");
      await page.getByRole("main").getByRole("link", { name: /^Ada/ }).first().click();
      await page.getByText("Details", { exact: true }).click();
      const granted = page.getByRole("list", { name: "Granted connectors" });
      await expect(granted).toContainText("Stand-in");
      await expect(granted).toContainText("Only echo");
      await expect(page.getByRole("list", { name: "Calls to outside tools" })).toContainText("Done");
      await assertScreenLayout(page, `${vp.name}-agent-connectors`, vp);
      await saveScreenshot(page, `${vp.name}-agent-connectors-light.png`);

      // Nothing runs again by itself: still exactly one call, and no approval is waiting.
      await page.waitForTimeout(1_500);
      expect(standin.calls.length).toBe(1);
      await expect(
        page.getByTestId(vp.isPhone ? "needs-count-mobile" : "needs-count-desktop"),
      ).toHaveCount(0);

      // 10. The list, with its summary line, and the confirmation before removing.
      await openConnectors(page, vp);
      await expect(page.getByRole("main").getByRole("list").first()).toContainText("every agent may use it");
      await assertScreenLayout(page, `${vp.name}-connectors-list`, vp);
      await saveScreenshot(page, `${vp.name}-connectors-list-light.png`);
      await saveDarkScreenshot(page, `${vp.name}-connectors-list-dark.png`);
      await page.getByRole("link", { name: "Stand-in" }).click();
      await page.getByRole("button", { name: "Remove connector" }).click();
      const confirm = page.getByRole("group", { name: "Confirm removing the connector" });
      await expect(confirm).toContainText("Its credential and every grant are deleted");
      await assertScreenLayout(page, `${vp.name}-connector-remove`, vp);
      await saveScreenshot(page, `${vp.name}-connector-remove-light.png`);
      await confirm.getByRole("button", { name: "Remove it" }).click();
      await expect(page.getByText("No connectors yet")).toBeVisible();

      // No secret anywhere: not in the page, not in storage, and not in one message the server
      // sent this app.
      await noSecretInPage(page);
      expect(received.length).toBeGreaterThan(20);
      for (const frame of received) expect(frame).not.toContain(SECRET);
      watch.assertClean();
    } finally {
      await context.close();
      await standin?.stop();
      await server?.stop();
      server?.cleanup();
    }
  });
}
