import { execFileSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { FAKE_AGENT_BIN, startZeroheadServer, type RunningServer } from "./server";
import {
  VIEWPORTS,
  assertScreenLayout,
  ensureScreenshotDirs,
  saveDarkScreenshot,
  saveScreenshot,
  watchPage,
  type Viewport,
  openSection,
  openNewTaskForm,
  openOtherSettings,
} from "./helpers";

// The settings of each kind of agent in a real browser, against the real server and the fake
// agent: a `process` agent with an environment value, a `cursor` agent (the Cursor adapter, which
// runs the fake agent) with an API key and an `http` agent with a header, all run to success, and afterwards no secret anywhere the browser has been: not in the page, not
// in a field, not in storage, and not in any message the server sent.

const ENV_SECRET = "e2e-env-secret-value-8842";
const HEADER_SECRET = "Bearer e2e-header-secret-7731";
const ENV_REPLACEMENT = "e2e-replaced-env-value-5519";
const CURSOR_SECRET = "e2e-cursor-api-key-3306";


/** A small agent on loopback: records what it was sent and answers like an HTTP agent. */
async function startHttpAgent() {
  const requests: Array<{ authorization: string | undefined; body: string }> = [];
  const server = http.createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => (body += chunk));
    req.on("end", () => {
      requests.push({ authorization: req.headers.authorization, body });
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ result: "Handled over HTTP." }));
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  if (!address || typeof address === "string") throw new Error("no address");
  return {
    url: `http://127.0.0.1:${address.port}/run`,
    requests,
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

function runCompanySql(homeDir: string, sql: string): void {
  const companiesDir = path.join(homeDir, "companies");
  const [companyDir] = fs.readdirSync(companiesDir);
  if (!companyDir) throw new Error("no company folder");
  execFileSync(
    process.execPath,
    [
      "--no-warnings",
      "-e",
      `const { DatabaseSync } = require("node:sqlite"); const db = new DatabaseSync(process.argv[1]); db.exec("PRAGMA busy_timeout = 10000;"); db.exec(process.argv[2]); db.close();`,
      path.join(companiesDir, companyDir, "company.sqlite"),
      sql,
    ],
    { stdio: "inherit" },
  );
}

async function openNewAgent(page: Page, vp: Viewport) {
  await openSection(page, vp.isPhone, "Agents");
  await expect(page.getByRole("main").getByRole("button", { name: "New agent" })).toBeVisible();
  await page.getByRole("button", { name: "New agent" }).click();
  await page.getByRole("button", { name: "More settings" }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
}

/** Everything in the page a person could read or a script could reach. */
async function pageText(page: Page): Promise<string> {
  return page.evaluate(() => {
    const parts: string[] = [document.documentElement.outerHTML];
    for (const el of Array.from(document.querySelectorAll("input, textarea, select"))) {
      parts.push((el as HTMLInputElement).value);
    }
    parts.push(JSON.stringify(Object.entries(localStorage)));
    parts.push(JSON.stringify(Object.entries(sessionStorage)));
    return parts.join("\n");
  });
}

/**
 * A sheet scrolls inside itself, so a normal screenshot would show only its top. Make the window
 * tall enough for the whole form first, then put it back.
 */
async function sheetShot(page: Page, vp: Viewport, filename: string, dark = false) {
  await page.setViewportSize({ width: vp.width, height: vp.isPhone ? 2400 : 2000 });
  await page.waitForTimeout(250);
  if (dark) await saveDarkScreenshot(page, filename);
  else await saveScreenshot(page, filename);
  await page.setViewportSize({ width: vp.width, height: vp.height });
  await page.waitForTimeout(150);
}

for (const vp of VIEWPORTS) {
  test(`agent settings for every kind, with secrets that stay on the server, at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const httpAgent = await startHttpAgent();
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
      serviceWorkers: "allow",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    // Every message the server sends over the socket.
    const received: string[] = [];
    page.on("websocket", (socket) => {
      socket.on("framereceived", (frame) => received.push(String(frame.payload)));
    });

    try {
      server = await startZeroheadServer();
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await expect(page.getByText("Create your first company")).toBeVisible();
      await page.getByLabel("Company name").fill("Acme");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

      await openSection(page, vp.isPhone, "Projects");
      await page.getByRole("button", { name: "New project" }).click();
      await page.getByLabel("Name").fill("Core Platform");
      await page.getByLabel("Working folder").fill(server.projectDir);
      await page.getByRole("button", { name: "Create project" }).click();
      await expect(page.getByText("Core Platform")).toBeVisible();

      // 1. The form for each kind: the choice has only kinds that have an adapter.
      await openNewAgent(page, vp);
      const dialog = page.getByRole("dialog");
      // Other settings starts closed: nothing of the tool's own settings shows until it is opened.
      await expect(dialog.getByTestId("agent-form-more")).toHaveAttribute("aria-expanded", "false");
      await expect(dialog.getByRole("group", { name: "Environment" })).toBeHidden();
      await assertScreenLayout(page, `${vp.name}-agent-form-closed`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-form-closed-light.png`);
      await openOtherSettings(dialog);
      const kinds = await dialog
        .getByLabel("Runs on", { exact: true })
        .locator("option")
        .evaluateAll((options) => options.map((o) => (o as HTMLOptionElement).value));
      expect(kinds).toEqual(["claude_code", "codex", "opencode", "cursor", "pi", "http", "process"]);
      for (const kind of kinds) {
        await dialog.getByLabel("Runs on", { exact: true }).selectOption(kind);
        await expect(dialog.getByRole("group", { name: kind === "http" ? "Headers" : "Environment" })).toBeVisible();
        if (kind === "claude_code") {
          await expect(dialog.getByLabel("Load my personal Claude Code settings")).not.toBeChecked();
        }
        if (kind === "cursor") {
          const notes = dialog.getByTestId("adapter-notes");
          await expect(notes).toContainText("adds one entry named “zerohead”");
          await expect(notes).toContainText("holds no secret");
          await expect(notes).toContainText("cursor-agent mcp enable zerohead");
          await expect(notes).toContainText("Not yet run with the real Cursor tool");
          expect(await notes.textContent()).not.toContain("`");
          await expect(dialog.getByLabel("Command", { exact: true })).toHaveAttribute("placeholder", "cursor-agent");
        }
        if (kind === "pi") {
          await expect(dialog.getByTestId("adapter-notes")).toContainText("signs in only through API keys");
        }
        await assertScreenLayout(page, `${vp.name}-agent-form-${kind}`, vp);
        await sheetShot(page, vp, `${vp.name}-agent-form-${kind.replace("_", "-")}-light.png`);
      }

      // 2. A process agent that runs the fake agent, with one environment value.
      await dialog.getByLabel("Name", { exact: true }).fill("Proc");
      await dialog.getByLabel("What it does").fill("Script runner");
      await dialog.getByLabel("Runs on", { exact: true }).selectOption("process");
      await dialog.getByLabel("Command", { exact: true }).fill(FAKE_AGENT_BIN);
      await openOtherSettings(dialog);
      await dialog.getByRole("button", { name: "Add variable" }).click();
      await dialog.getByLabel("Variable name 1", { exact: true }).fill("ZEROHEAD_FAKE_EXTRA");
      await dialog.getByLabel("Value 1", { exact: true }).fill(ENV_SECRET);
      await expect(dialog.getByLabel("Value 1", { exact: true })).toHaveAttribute("type", "password");
      await assertScreenLayout(page, `${vp.name}-agent-form-process-filled`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-form-process-filled-light.png`);
      await sheetShot(page, vp, `${vp.name}-agent-form-process-dark.png`, true);
      await dialog.getByRole("button", { name: "Create agent" }).click();
      await expect(dialog).toBeHidden();
      await expect(page.getByRole("main").getByRole("link", { name: /Proc/ })).toBeVisible();

      // 2b. A Cursor agent that runs the fake agent in Cursor's format, with an API key.
      await page.getByRole("button", { name: "New agent" }).first().click();
      await page.getByRole("button", { name: "More settings" }).click();
      await dialog.getByLabel("Name", { exact: true }).fill("Cura");
      await dialog.getByLabel("What it does").fill("Cursor engineer");
      await dialog.getByLabel("Runs on", { exact: true }).selectOption("cursor");
      await openOtherSettings(dialog);
      await dialog.getByLabel("Command", { exact: true }).fill(FAKE_AGENT_BIN);
      await dialog.getByLabel("Model", { exact: true }).fill("auto");
      await dialog.getByRole("button", { name: "Add variable" }).click();
      await dialog.getByLabel("Variable name 1", { exact: true }).fill("CURSOR_API_KEY");
      await dialog.getByLabel("Value 1", { exact: true }).fill(CURSOR_SECRET);
      await expect(dialog.getByLabel("Value 1", { exact: true })).toHaveAttribute("type", "password");
      await assertScreenLayout(page, `${vp.name}-agent-form-cursor-filled`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-form-cursor-filled-light.png`);
      await sheetShot(page, vp, `${vp.name}-agent-form-cursor-dark.png`, true);
      await dialog.getByRole("button", { name: "Create agent" }).click();
      await expect(dialog).toBeHidden();
      await expect(page.getByRole("main").getByRole("link", { name: /Cura/ })).toBeVisible();

      // 3. An http agent against the loopback server, with one header.
      await page.getByRole("button", { name: "New agent" }).first().click();
      await page.getByRole("button", { name: "More settings" }).click();
      await dialog.getByLabel("Name", { exact: true }).fill("Web");
      await dialog.getByLabel("What it does").fill("Remote agent");
      await dialog.getByLabel("Runs on", { exact: true }).selectOption("http");
      // The address is required, and it is not a place for a credential.
      await dialog.getByRole("button", { name: "Create agent" }).click();
      await expect(dialog.getByRole("alert")).toContainText("Address is required.");
      await expect(dialog.getByText(/shown on every paired device and is not a secret/)).toBeVisible();
      await dialog.getByLabel("Address").fill("http://user:pw-e2e-url-1234@127.0.0.1:1/run");
      await dialog.getByRole("button", { name: "Create agent" }).click();
      await expect(dialog.getByRole("alert")).toContainText("adapter_config.url");
      await expect(dialog.getByRole("alert")).toContainText("Authorization");
      await expect(dialog.getByRole("alert")).not.toContainText("pw-e2e-url-1234");
      await dialog.getByLabel("Address").fill(httpAgent.url);
      await openOtherSettings(dialog);
      await dialog.getByRole("button", { name: "Add header" }).click();
      await dialog.getByLabel("Header name 1", { exact: true }).fill("Authorization");
      await dialog.getByLabel("Value 1", { exact: true }).fill(HEADER_SECRET);
      await assertScreenLayout(page, `${vp.name}-agent-form-http-filled`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-form-http-filled-light.png`);
      await sheetShot(page, vp, `${vp.name}-agent-form-http-dark.png`, true);
      await dialog.getByRole("button", { name: "Create agent" }).click();
      await expect(dialog).toBeHidden();
      await expect(page.getByRole("main").getByRole("link", { name: /Web/ })).toBeVisible();

      // 4. Every agent runs its task to success.
      for (const [agent, title] of [
        ["Proc — Script runner", "Run the script"],
        ["Cura — Cursor engineer", "Run the Cursor agent"],
        ["Web — Remote agent", "Ask the web agent"],
      ] as const) {
        await openSection(page, vp.isPhone, "Tasks");
        await openNewTaskForm(page);
        const taskDialog = page.getByRole("dialog");
        await taskDialog.getByLabel("Title").fill(title);
        await taskDialog.getByLabel("Assignee", { exact: true }).selectOption({ label: agent });
        await taskDialog.getByLabel("Project", { exact: true }).selectOption({ label: "Core Platform" });
        await taskDialog.getByRole("button", { name: "Create task" }).click();
        await expect(taskDialog).toBeHidden();
      }
      await openSection(page, vp.isPhone, "Runs");
      await expect(page.getByRole("heading", { name: "Runs", exact: true })).toBeVisible();
      await expect(page.getByText("Succeeded")).toHaveCount(3, { timeout: 30_000 });
      expect(httpAgent.requests).toHaveLength(1);
      expect(httpAgent.requests[0]!.authorization).toBe(HEADER_SECRET);
      // The fake agent's task completes through zerohead's own tools; the HTTP agent only
      // answered, so its run succeeded without finishing the task.

      // The Cursor agent's run added its one entry to the settings in the (temporary) home folder
      // and left the project folder alone; the entry holds no secret.
      const cursorSettings = fs.readFileSync(path.join(server.userHomeDir, ".cursor", "mcp.json"), "utf8");
      expect(JSON.parse(cursorSettings).mcpServers.zerohead.headers.Authorization).toBe(
        "Bearer ${env:ZEROHEAD_MCP_TOKEN}",
      );
      expect(cursorSettings).not.toContain(CURSOR_SECRET);
      expect(fs.readdirSync(server.projectDir)).toEqual([]);

      // Everything the server has sent so far (the creation answers and events, the runs) holds
      // no secret. Nothing is thrown away: what arrives after the reload is added to it.
      expect(received.length).toBeGreaterThan(0);
      const beforeReload = received.join("\n");
      for (const secret of [ENV_SECRET, HEADER_SECRET, CURSOR_SECRET, "pw-e2e-url-1234"]) {
        expect(beforeReload, "secret in a message before the reload").not.toContain(secret);
      }
      expect(beforeReload).toContain("agent.created");
      expect(beforeReload).toContain("ZEROHEAD_FAKE_EXTRA");

      // 5. Reload so nothing typed is still in the page, then open each agent: its settings
      //    say "set" and no secret is anywhere.
      await page.reload();
      await openSection(page, vp.isPhone, "Agents");
      await page.getByRole("main").getByRole("link", { name: /Cura/ }).click();
      const cursorView = page.getByTestId("agent-settings");
      await expect(cursorView.getByText("CURSOR_API_KEY")).toBeVisible();
      await expect(cursorView.getByText("set", { exact: true })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-detail-cursor`, vp);
      await saveScreenshot(page, `${vp.name}-agent-detail-cursor-light.png`);
      await openSection(page, vp.isPhone, "Agents");
      await page.getByRole("main").getByRole("link", { name: /Proc/ }).click();
      const settings = page.getByTestId("agent-settings");
      await expect(settings).toBeVisible();
      await expect(settings.getByText("ZEROHEAD_FAKE_EXTRA")).toBeVisible();
      await expect(settings.getByText("set", { exact: true })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-detail-process`, vp);
      await saveScreenshot(page, `${vp.name}-agent-detail-process-light.png`);

      await page.getByRole("button", { name: "Edit", exact: true }).click();
      const editDialog = page.getByRole("dialog");
      // Closed on edit too, and its line says what it holds without a value.
      await expect(editDialog.getByTestId("agent-form-more")).toContainText("1 variable");
      await openOtherSettings(editDialog);
      await expect(editDialog.getByText("ZEROHEAD_FAKE_EXTRA")).toBeVisible();
      await expect(editDialog.getByRole("button", { name: "Replace ZEROHEAD_FAKE_EXTRA" })).toBeVisible();
      await expect(editDialog.getByRole("button", { name: "Remove ZEROHEAD_FAKE_EXTRA" })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-form-process-saved`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-form-process-saved-light.png`);
      for (const secret of [ENV_SECRET, HEADER_SECRET]) {
        expect(await pageText(page), "secret in the open form").not.toContain(secret);
      }

      // A short value is flagged, a long one is not.
      await editDialog.getByRole("button", { name: "Add variable" }).click();
      await editDialog.getByLabel("Value 2", { exact: true }).fill("short");
      await expect(editDialog.getByTestId("short-value-hint")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-form-short-value`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-form-short-value-light.png`);
      await editDialog.getByRole("button", { name: "Remove Variable name 2" }).click();
      await expect(editDialog.getByTestId("short-value-hint")).toBeHidden();

      // Changing the kind asks first; keeping the current one changes nothing.
      await editDialog.getByLabel("Runs on", { exact: true }).selectOption("codex");
      const confirm = page.getByRole("dialog", { name: "Change what Proc runs on?" });
      await expect(confirm).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-kind-change`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-kind-change-light.png`);
      await confirm.getByRole("button", { name: "Keep Process" }).click();
      await expect(editDialog.getByLabel("Runs on", { exact: true })).toHaveValue("process");

      // An unsaved change is guarded; a replacement saves and still shows only "set".
      await editDialog.getByRole("button", { name: "Replace ZEROHEAD_FAKE_EXTRA" }).click();
      await editDialog.getByLabel("New value for ZEROHEAD_FAKE_EXTRA").fill(ENV_REPLACEMENT);
      await editDialog.getByRole("button", { name: "Cancel" }).click();
      const guard = page.getByRole("dialog", { name: "Discard unsaved changes?" });
      await expect(guard).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-unsaved-guard`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-unsaved-guard-light.png`);
      await guard.getByRole("button", { name: "Keep editing" }).click();
      await expect(editDialog.getByLabel("New value for ZEROHEAD_FAKE_EXTRA")).toHaveValue(ENV_REPLACEMENT);
      await editDialog.getByRole("button", { name: "Save changes" }).click();
      await expect(editDialog).toBeHidden();
      await expect(settings.getByText("set", { exact: true })).toBeVisible();

      await page.reload();
      await openSection(page, vp.isPhone, "Agents");
      await page.getByRole("main").getByRole("link", { name: /Web/ }).click();
      const webSettings = page.getByTestId("agent-settings");
      await expect(webSettings.getByText(httpAgent.url)).toBeVisible();
      await expect(webSettings.getByText("Authorization")).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-detail-http`, vp);
      await saveScreenshot(page, `${vp.name}-agent-detail-http-light.png`);
      await page.getByRole("button", { name: "Edit", exact: true }).click();
      await openOtherSettings(page);
      await expect(page.getByRole("button", { name: "Replace Authorization" })).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-agent-form-http-saved`, vp);
      await sheetShot(page, vp, `${vp.name}-agent-form-http-saved-light.png`);
      await page.getByRole("button", { name: "Cancel" }).click();
      await expect(page.getByRole("dialog")).toBeHidden();

      // 6. No secret reached the browser at any point: not in any message the server sent
      //    (before or after the reload), and not anywhere in the page.
      const everything = received.join("\n");
      for (const secret of [ENV_SECRET, HEADER_SECRET, ENV_REPLACEMENT, CURSOR_SECRET]) {
        expect(everything, "secret in a message from the server").not.toContain(secret);
        expect(await pageText(page), "secret in the page").not.toContain(secret);
      }
      expect(everything).toContain("ZEROHEAD_FAKE_EXTRA");

      watch.assertClean();
    } finally {
      await context.close();
      await httpAgent.close();
      if (server) {
        await server.stop();
        server.cleanup();
      }
    }
  });
}
