import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { FAKE_AGENT_BIN, startZeroheadServer, type RunningServer } from "./server";
import {
  keepAgentSettingsOpen,
  DARK_PAGES,
  LIGHT_PAGES,
  VIEWPORTS,
  assertScreenLayout,
  assertToolNamesWhole,
  ensureScreenshotDirs,
  saveScreenshot,
  watchPage,
  type Viewport,
  openSection,
  openNewTaskForm,
  rpc,
} from "./helpers";

// An agent's page, changed line by line (`plan/16`), in a real browser against the real server
// and the fake agent. A program made paused, with its introduction waiting, gets its
// environment value on its page before it is resumed (the steps no longer make a program or a
// web service, so the protocol does); a `cursor` agent (the Cursor adapter, which
// runs the fake agent) gets an API key and an `http` agent a header, each on its own line. All
// run to success, and afterwards no secret is anywhere the browser has been: not in the page, not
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

/** Light, then dark, with the layout checked in each. */
async function shoot(page: Page, vp: Viewport, name: string) {
  for (const scheme of ["light", "dark"] as const) {
    await page.emulateMedia({ colorScheme: scheme, reducedMotion: "reduce" });
    await expect(page.locator("body")).toHaveCSS(
      "background-color",
      scheme === "light" ? LIGHT_PAGES : DARK_PAGES,
    );
    // On a phone every target is at least 44 px both ways, and no tool card cuts its name.
    await assertScreenLayout(page, `${vp.name}-${name}-${scheme}`, vp, { targetWidth: true });
    await assertToolNamesWhole(page, `${vp.name}-${name}-${scheme}`);
    await saveScreenshot(page, `${name}-${vp.name}-${scheme}.png`);
  }
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
}

for (const vp of VIEWPORTS) {
  test(`an agent's page is changed line by line, with secrets that stay on the server, at ${vp.name} (${vp.width}x${vp.height})`, async ({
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
    await keepAgentSettingsOpen(context);
    const page = await context.newPage();
    const watch = watchPage(page);
    // Every message the server sends over the socket.
    const received: string[] = [];
    page.on("websocket", (socket) => {
      socket.on("framereceived", (frame) => received.push(String(frame.payload)));
    });
    const main = page.getByRole("main");
    /** A line at rest: a button whose name starts with the line's name. */
    const line = (name: string) => main.getByRole("button", { name: new RegExp(`^${name}`) });
    const save = () => main.getByRole("button", { name: "Save", exact: true });
    const openAgent = async (name: string) => {
      await openSection(page, vp.isPhone, "Agents");
      await main.getByRole("link", { name: new RegExp(`^${name}`) }).click();
      await expect(main.getByRole("heading", { level: 1, name })).toBeVisible();
    };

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

      await openSection(page, vp.isPhone, "Projects");
      await page.getByRole("button", { name: "New project" }).click();
      await page.getByLabel("Name").fill("Core Platform");
      await page.getByLabel("Working folder").fill(server.projectDir);
      await page.getByRole("button", { name: "Create project" }).click();
      await expect(page.getByText("Core Platform")).toBeVisible();

      // 1. A program. The steps offer only connected tools (the owner, 2026-12-08), so it is
      //    made through the protocol, as the terminal does: paused, its introduction waiting, so
      //    its environment can be set on its page before its first run.
      await rpc(page, "agents.create", {
        company_id: companyId,
        name: "Proc",
        title: "Script runner",
        adapter: "process",
        adapter_config: { command: FAKE_AGENT_BIN },
        trust: "trusted",
        introduce: true,
        paused: true,
      });
      await openAgent("Proc");

      // Its page opens, paused, and says what Resume starts. Nothing has run.
      await expect(main.getByRole("heading", { level: 1, name: "Proc" })).toBeVisible();
      await expect(main.getByText(/Proc is paused\. Resume starts its introduction/)).toBeVisible();
      await expect(main.getByRole("button", { name: "Edit", exact: true })).toHaveCount(0);
      await expect(main.getByRole("button", { name: "Edit instructions" })).toHaveCount(0);
      await expect(main.getByText("Press a line to change it.")).toBeVisible();
      await expect(line("Runs on")).toContainText("Process");
      await expect(line("Command")).toContainText(FAKE_AGENT_BIN);
      await expect(line("Environment")).toContainText("None");
      await shoot(page, vp, "agent-page-paused");

      // Runs on offers only the kinds that have an adapter. Esc puts the line back.
      await line("Runs on").click();
      const kinds = await main
        .getByLabel("Runs on", { exact: true })
        .locator("option")
        .evaluateAll((options) => options.map((o) => (o as HTMLOptionElement).value));
      expect(kinds).toEqual(["claude_code", "codex", "opencode", "cursor", "pi", "http", "process"]);
      await page.keyboard.press("Escape");
      await expect(line("Runs on")).toBeFocused();

      // A line becomes its field in place: the name, saved with Enter.
      await line("Name").click();
      await expect(main.getByLabel("Name", { exact: true })).toBeFocused();
      await shoot(page, vp, "agent-line-edit");
      await main.getByLabel("Name", { exact: true }).fill("Proc");
      await page.keyboard.press("Enter");
      await expect(line("Name")).toBeVisible();

      // Its environment, before its first run. A value is typed into a field that hides it, and
      // a short one is flagged.
      await line("Environment").click();
      await main.getByRole("button", { name: "Add variable" }).click();
      await main.getByLabel("Variable name 1", { exact: true }).fill("ZEROHEAD_FAKE_EXTRA");
      await main.getByLabel("Value 1", { exact: true }).fill("short");
      await expect(main.getByLabel("Value 1", { exact: true })).toHaveAttribute("type", "password");
      await expect(main.getByTestId("short-value-hint")).toBeVisible();
      await main.getByLabel("Value 1", { exact: true }).fill(ENV_SECRET);
      await expect(main.getByTestId("short-value-hint")).toBeHidden();
      await shoot(page, vp, "agent-line-secrets");
      await save().click();
      await expect(line("Environment")).toContainText("ZEROHEAD_FAKE_EXTRA");
      await expect(line("Environment")).toContainText("set");

      // The instructions are a long field with its own Save and Cancel.
      await line("Instructions").click();
      await main.getByLabel("Instructions", { exact: true }).fill("Run the script.\nReport what it printed.");
      await shoot(page, vp, "agent-instructions-edit");
      await save().click();
      await expect(main.getByTestId("agent-instructions")).toContainText("Report what it printed.");

      // Still nothing has run. Resume starts its one waiting run, with the value in place.
      const none = await rpc<{ runs: unknown[] }>(page, "runs.list", { company_id: companyId });
      expect(none.runs).toHaveLength(0);
      await main.getByRole("button", { name: "Resume" }).click();
      await expect(main.getByText(/Resume starts its introduction/)).toHaveCount(0);
      await expect(
        main.getByRole("list", { name: "Recent runs" }).getByText(/Succeeded|Finished/),
      ).toHaveCount(1, { timeout: 30_000 });

      // 2. A Cursor agent that runs the fake agent in Cursor's format: its API key, on its page.
      const made = await rpc<{ agent: { id: string } }>(page, "agents.create", {
        company_id: companyId,
        name: "Cura",
        title: "Cursor engineer",
        adapter: "cursor",
        adapter_config: { command: FAKE_AGENT_BIN, model: "auto" },
        trust: "trusted",
      });
      expect(made.agent.id).toBeTruthy();
      await openAgent("Cura");
      await line("Command").click();
      await expect(main.getByLabel("Command", { exact: true })).toHaveAttribute("placeholder", "cursor-agent");
      await page.keyboard.press("Escape");
      await main.getByText("How Cursor runs").click();
      const notes = main.getByTestId("adapter-notes");
      await expect(notes).toContainText("adds one entry named “zerohead”");
      await expect(notes).toContainText("holds no secret");
      await expect(notes).toContainText("cursor-agent mcp enable zerohead");
      expect(await notes.textContent()).not.toContain("`");
      await line("Environment").click();
      await main.getByRole("button", { name: "Add variable" }).click();
      await main.getByLabel("Variable name 1", { exact: true }).fill("CURSOR_API_KEY");
      await main.getByLabel("Value 1", { exact: true }).fill(CURSOR_SECRET);
      await save().click();
      await expect(line("Environment")).toContainText("CURSOR_API_KEY");

      // 3. A web service against the loopback server. Its address is required and is not a place
      //    for a credential; its header is a secret like any other.
      await rpc(page, "agents.create", {
        company_id: companyId,
        name: "Web",
        title: "Remote agent",
        adapter: "http",
        adapter_config: { url: httpAgent.url },
        trust: "trusted",
      });
      await openAgent("Web");
      await line("Address").click();
      await expect(main.getByText(/shown on every paired device and is not a secret/)).toBeVisible();
      await main.getByLabel("Address", { exact: true }).fill("");
      await save().click();
      await expect(main.getByRole("alert")).toContainText("Address is required.");
      await main.getByLabel("Address", { exact: true }).fill("http://user:pw-e2e-url-1234@127.0.0.1:1/run");
      await save().click();
      // The computer's own refusal, in the line's words.
      await expect(main.getByRole("alert")).toContainText("Address must not contain a user name or password");
      await expect(main.getByRole("alert")).not.toContainText("adapter_config");
      await expect(main.getByRole("alert")).toContainText("Authorization");
      await expect(main.getByRole("alert")).not.toContainText("pw-e2e-url-1234");
      await main.getByRole("button", { name: "Cancel" }).click();
      await expect(line("Address")).toContainText(httpAgent.url);
      await line("Headers").click();
      await main.getByRole("button", { name: "Add header" }).click();
      await main.getByLabel("Header name 1", { exact: true }).fill("Authorization");
      await main.getByLabel("Value 1", { exact: true }).fill(HEADER_SECRET);
      await save().click();
      await expect(line("Headers")).toContainText("Authorization");

      // A setting that is on or off is a switch, off unless the owner turned it on.
      // Ada is saved with a rule and a number of turns that are on no list: each shows as itself.
      const ada = await rpc<{ agent: { id: string } }>(page, "agents.create", {
        company_id: companyId,
        name: "Ada",
        title: "Engineer",
        adapter: "claude_code",
        adapter_config: { command: FAKE_AGENT_BIN, allowed_tools: "Read Bash(git:*)", max_turns: 40 },
        trust: "trusted",
      });
      await openAgent("Ada");
      await expect(line("Load my personal Claude Code settings")).toContainText("Off");

      // The tool's settings with a known short list are menus (2026-12-08). At rest each line
      // says its saved value, or the default's name.
      const tools = "Tools allowed without asking";
      await expect(line("Model")).toContainText("Default");
      await expect(line(tools)).toContainText("Read Bash(git:*)");
      await expect(line("Maximum turns")).toContainText("40");
      await expect(line("Allowed tools")).toHaveCount(0);
      await shoot(page, vp, "pickers-closed");

      // Model: the tool's default first, its models, and Other model… last, which opens a field
      // for any id. A saved id that is on no list is in the menu as itself, chosen.
      await line("Model").click();
      const model = main.getByLabel("Model", { exact: true });
      const models = await model.locator("option").allTextContents();
      expect(models[0]).toBe("Default");
      expect(models).toContain("sonnet");
      expect(models.at(-1)).toBe("Other model…");
      await shoot(page, vp, "picker-model-field");
      await model.selectOption("opus");
      await save().click();
      await expect(line("Model")).toContainText("opus");
      await line("Model").click();
      await model.selectOption({ label: "Other model…" });
      const otherModel = main.getByLabel("Other model", { exact: true });
      await expect(otherModel).toBeFocused();
      await otherModel.fill("claude-own-model-1");
      await shoot(page, vp, "picker-model-other");
      await otherModel.press("Enter");
      await expect(line("Model")).toContainText("claude-own-model-1");
      await line("Model").click();
      await expect(model).toHaveValue("claude-own-model-1");
      await page.keyboard.press("Escape");
      await expect(line("Model")).toBeFocused();

      // Tools allowed without asking: a menu to tick names in. The saved rule is its own ticked
      // item, a tick keeps the menu open, and Add a rule… opens a field for another.
      await line(tools).click();
      const ticks = main.getByRole("button", { name: /^Tools allowed without asking: / });
      await expect(ticks).toHaveAccessibleName("Tools allowed without asking: Read, Bash(git:*)");
      await expect(main.getByText(/This does not limit which tools it has/)).toBeVisible();
      await shoot(page, vp, "picker-tools-field");
      // Measured now: while the menu is open the page behind it is hidden from a search by role.
      const ticksBox = await ticks.boundingBox();
      await ticks.click();
      const menu = page.getByRole("menu");
      await expect(menu.getByRole("menuitemcheckbox", { name: /^Read / })).toBeChecked();
      await expect(menu.getByRole("menuitemcheckbox", { name: "Bash(git:*)", exact: true })).toBeChecked();
      await expect(menu.getByRole("menuitemcheckbox", { name: /^Edit / })).not.toBeChecked();
      // The menu is at least as wide as the button it opens from, so the two line up.
      const menuBox = await menu.boundingBox();
      expect(Math.round(menuBox?.width ?? 0)).toBeGreaterThanOrEqual(Math.round(ticksBox?.width ?? Infinity));
      await shoot(page, vp, "picker-tools-open");
      // The picture scrolled the page to its top under the open menu, which holds the page
      // still. Esc closes the menu alone (the line stays open); it opens again in view.
      await page.keyboard.press("Escape");
      await expect(menu).toBeHidden();
      await expect(ticks).toBeFocused();
      await ticks.click();
      await menu.getByRole("menuitemcheckbox", { name: /^Edit / }).click();
      await expect(menu.getByRole("menuitemcheckbox", { name: /^Edit / })).toBeChecked();
      // Unticked, the saved rule stays in the menu to be ticked again.
      const savedRule = menu.getByRole("menuitemcheckbox", { name: "Bash(git:*)", exact: true });
      await savedRule.click();
      await expect(savedRule).not.toBeChecked();
      await savedRule.click();
      await expect(savedRule).toBeChecked();
      await menu.getByRole("menuitem", { name: "Add a rule…" }).click();
      await expect(menu).toBeHidden();
      const rule = main.getByLabel("Rule", { exact: true });
      await expect(rule).toBeFocused();
      // A rule whose bracket does not close is refused where it is typed, and stays to be finished.
      await rule.fill("Bash(git log");
      await main.getByRole("button", { name: "Add", exact: true }).click();
      await expect(main.getByRole("alert")).toContainText("The brackets in this do not match. Every ( needs its ).");
      await expect(ticks).toHaveAccessibleName("Tools allowed without asking: Read, Bash(git:*), Edit");
      await shoot(page, vp, "picker-tools-rule-refused");
      await rule.fill("Bash(git log *)");
      await expect(main.getByRole("alert")).toHaveCount(0);
      await shoot(page, vp, "picker-tools-rule");
      await main.getByRole("button", { name: "Add", exact: true }).click();
      await save().click();
      await expect(line(tools)).toContainText("Read Bash(git:*) Edit Bash(git log *)");

      // Maximum turns: No limit, a ladder, the saved 40 as itself, and Other… for any number.
      await line("Maximum turns").click();
      const turns = main.getByLabel("Maximum turns", { exact: true });
      await expect(turns).toHaveValue("40");
      expect(await turns.locator("option").allTextContents()).toEqual([
        "No limit",
        "5",
        "10",
        "25",
        "50",
        "100",
        "200",
        "40",
        "Other…",
      ]);
      await shoot(page, vp, "picker-turns-field");
      await turns.selectOption({ label: "Other…" });
      await main.getByLabel("Other number of turns", { exact: true }).fill("0");
      await save().click();
      await expect(main.getByRole("alert")).toContainText("Maximum turns must be a whole number above 0.");
      await main.getByLabel("Other number of turns", { exact: true }).fill("75");
      await shoot(page, vp, "picker-turns-other");
      await save().click();
      await expect(line("Maximum turns")).toContainText("75");

      // What the computer holds is what the menus said: the list with spaces, a number, and,
      // after No limit, no turns at all.
      const held = async () =>
        (
          await rpc<{ agent: { adapter_config: Record<string, unknown> } }>(page, "agents.get", {
            company_id: companyId,
            agent_id: ada.agent.id,
          })
        ).agent.adapter_config;
      expect(await held()).toEqual({
        command: FAKE_AGENT_BIN,
        model: "claude-own-model-1",
        allowed_tools: "Read Bash(git:*) Edit Bash(git log *)",
        max_turns: 75,
      });
      await line("Maximum turns").click();
      await turns.selectOption({ label: "No limit" });
      await save().click();
      await expect(line("Maximum turns")).toContainText("No limit");
      expect(await held()).not.toHaveProperty("max_turns");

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
        await taskDialog.getByText("More options").click();
        await taskDialog.getByLabel("Project", { exact: true }).selectOption({ label: "Core Platform" });
        await taskDialog.getByRole("button", { name: "Create task" }).click();
        await expect(taskDialog).toBeHidden();
      }
      await openSection(page, vp.isPhone, "Runs");
      await expect(page.getByRole("navigation", { name: "Show runs" })).toBeVisible();
      // Proc's introduction, and the three tasks.
      await expect(page.locator("main a.task-row .task-state", { hasText: /^Finished/ })).toHaveCount(4, { timeout: 30_000 });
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

      // Everything the server has sent so far (the answers to each save, the events, the runs)
      // holds no secret. Nothing is thrown away: what arrives after the reload is added to it.
      expect(received.length).toBeGreaterThan(0);
      const beforeReload = received.join("\n");
      for (const secret of [ENV_SECRET, HEADER_SECRET, CURSOR_SECRET, "pw-e2e-url-1234"]) {
        expect(beforeReload, "secret in a message before the reload").not.toContain(secret);
      }
      expect(beforeReload).toContain("agent.created");
      expect(beforeReload).toContain("ZEROHEAD_FAKE_EXTRA");

      // 5. Reload so nothing typed is still in the page, then open each agent: its lines say
      //    "set" and no secret is anywhere.
      await page.reload();
      await openAgent("Cura");
      await expect(line("Environment")).toContainText("CURSOR_API_KEY");
      await expect(line("Environment").getByText("set", { exact: true })).toBeVisible();
      await openAgent("Proc");
      const settings = page.getByTestId("agent-settings");
      await expect(settings.getByText("ZEROHEAD_FAKE_EXTRA")).toBeVisible();
      await expect(settings.getByText("set", { exact: true })).toBeVisible();
      await shoot(page, vp, "agent-page-rest");

      // The saved value is never in its field: the row offers Replace and Remove.
      await line("Environment").click();
      await expect(main.getByRole("button", { name: "Replace ZEROHEAD_FAKE_EXTRA" })).toBeVisible();
      await expect(main.getByRole("button", { name: "Remove ZEROHEAD_FAKE_EXTRA" })).toBeVisible();
      for (const secret of [ENV_SECRET, HEADER_SECRET]) {
        expect(await pageText(page), "secret in the open line").not.toContain(secret);
      }

      // An unsaved change is guarded, on the way to another screen and to another line; a
      // replacement saves and still shows only "set".
      await main.getByRole("button", { name: "Replace ZEROHEAD_FAKE_EXTRA" }).click();
      await main.getByLabel("New value for ZEROHEAD_FAKE_EXTRA").fill(ENV_REPLACEMENT);
      await openSection(page, vp.isPhone, "Tasks");
      const guard = page.getByRole("dialog", { name: "Discard unsaved changes?" });
      await expect(guard).toBeVisible();
      await shoot(page, vp, "agent-line-unsaved-guard");
      await guard.getByRole("button", { name: "Keep editing" }).click();
      await expect(main.getByLabel("New value for ZEROHEAD_FAKE_EXTRA")).toHaveValue(ENV_REPLACEMENT);
      await save().click();
      await expect(line("Environment")).toContainText("set");

      // Changing what it runs on asks first; keeping the current one changes nothing.
      await line("Runs on").click();
      await main.getByLabel("Runs on", { exact: true }).selectOption("codex");
      await save().click();
      const confirm = page.getByRole("dialog", { name: "Change what Proc runs on?" });
      await expect(confirm).toBeVisible();
      await shoot(page, vp, "agent-kind-change");
      await confirm.getByRole("button", { name: "Keep Process" }).click();
      await main.getByRole("button", { name: "Cancel" }).click();
      await expect(line("Runs on")).toContainText("Process");

      await page.reload();
      await openAgent("Web");
      const webSettings = page.getByTestId("agent-settings");
      await expect(webSettings.getByText(httpAgent.url)).toBeVisible();
      await expect(webSettings.getByText("Authorization")).toBeVisible();
      await line("Headers").click();
      await expect(main.getByRole("button", { name: "Replace Authorization" })).toBeVisible();
      await main.getByRole("button", { name: "Cancel" }).click();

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
