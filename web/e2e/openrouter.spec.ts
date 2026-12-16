import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { REPO_ROOT, ZEROHEAD_BIN, startZeroheadServer, type RunningServer } from "./server";
import {
  keepAgentSettingsOpen,
  VIEWPORTS,
  assertScreenLayout,
  blockPushSubscribe,
  ensureScreenshotDirs,
  openSection,
  rpc,
  saveScreenshot,
  watchPage,
} from "./helpers";

// OpenRouter (`plan/15` milestone 4) end to end against a real `zerohead serve` built with
// `--features test-openrouter`, the loopback stand-in (`openrouter_standin`) and the fake agent
// as Pi. Nothing contacts the real OpenRouter. Each key is made up when the test runs.

const GOOD_KEY = ["made", "up", "openrouter", "e2e", "key"].join("-");
const WRONG_KEY = ["made", "up", "wrong", "key"].join("-");
const EXE = process.platform === "win32" ? ".exe" : "";
const STANDIN_BIN = path.join(REPO_ROOT, "target", "debug", "examples", `openrouter_standin${EXE}`);
const BUILD_ENV = { ...process.env, CARGO_BUILD_JOBS: "4", TMPDIR: "/tmp" };

async function startStandin(): Promise<{ url: string; stop: () => Promise<void> }> {
  execFileSync(
    "cargo",
    ["build", "-p", "zerohead-connectors", "--features", "test-support", "--example", "openrouter_standin"],
    { cwd: REPO_ROOT, stdio: "inherit", env: BUILD_ENV },
  );
  execFileSync(
    "cargo",
    ["build", "-p", "zerohead", "--features", "test-openrouter", "-p", "zerohead-fake-agent"],
    { cwd: REPO_ROOT, stdio: "inherit", env: BUILD_ENV },
  );
  const child: ChildProcess = spawn(STANDIN_BIN, [GOOD_KEY], { stdio: ["ignore", "pipe", "inherit"] });
  const url = await new Promise<string>((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("openrouter_standin did not start")), 20_000);
    let buffer = "";
    child.stdout?.on("data", (chunk: Buffer) => {
      buffer += chunk.toString("utf8");
      const line = buffer.split("\n").find((l) => l.startsWith("LISTENING "));
      if (line) {
        clearTimeout(timer);
        resolve(line.slice("LISTENING ".length).trim());
      }
    });
    child.once("exit", () => reject(new Error("openrouter_standin exited early")));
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

async function noKeyInPage(page: Page) {
  for (const key of [GOOD_KEY, WRONG_KEY]) {
    expect(await page.content()).not.toContain(key);
  }
  const stored = await page.evaluate(() =>
    JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage)]),
  );
  expect(stored).not.toContain(GOOD_KEY);
}

const CASES = [
  { vp: VIEWPORTS[1], scheme: "light" as const },
  { vp: VIEWPORTS[0], scheme: "dark" as const },
];

for (const { vp, scheme } of CASES) {
  test(`OpenRouter at ${vp.name} width, ${scheme}: a new agent waits for the key, Home says so, the key is saved once and removed after the question`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    let standin: Awaited<ReturnType<typeof startStandin>> | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: scheme,
      serviceWorkers: "allow",
    });
    await blockPushSubscribe(context);
    await keepAgentSettingsOpen(context);
    const page = await context.newPage();
    const watch = watchPage(page);
    const received: string[] = [];
    page.on("websocket", (socket) => {
      socket.on("framereceived", (frame) => received.push(String(frame.payload)));
    });

    try {
      standin = await startStandin();
      server = await startZeroheadServer({
        program: ZEROHEAD_BIN,
        fakeScenario: "openrouter_key",
        env: { ZEROHEAD_TEST_OPENROUTER_URL: standin.url },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await page.getByLabel("Company name").fill("Router Co");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

      // New agent: the OpenRouter card on the tool step, a model, Through Pi, and the way to the key.
      await openSection(page, vp.isPhone, "Agents");
      await page.getByRole("button", { name: "New agent" }).click();
      const flow = page.getByRole("dialog");
      await flow.getByLabel("Name").fill("Ada");
      await flow.getByLabel("What it does").fill("Writes the docs");
      await flow.getByRole("button", { name: "Next" }).click();
      await flow.getByRole("radio", { name: "OpenRouter" }).click();
      await flow.getByLabel("Model").selectOption("anthropic/claude-sonnet-4-5");
      await expect(flow.getByTestId("limit-note")).toContainText("stays unpriced (never $0)");
      await expect(flow.getByRole("link", { name: "Add your OpenRouter key in Settings" })).toBeVisible();
      // Only what is true: its first run waits for the key.
      await expect(flow.getByText(/It waits for your OpenRouter key\./)).toBeVisible();
      await assertScreenLayout(page, `openrouter-new-agent-${scheme}`, vp);
      await saveScreenshot(page, `openrouter-new-agent-${vp.name}-${scheme}.png`);
      await flow.getByRole("button", { name: "Create" }).click();
      await expect(flow.getByRole("heading", { name: "Meet Ada" })).toBeVisible();
      await flow.getByRole("button", { name: "Open Ada" }).click();
      await expect(flow).toBeHidden();

      // The agent's page names the model and says it waits.
      await expect(page.getByText("Waiting for an OpenRouter key.")).toBeVisible();
      await expect(page.getByText("Pi · OpenRouter · anthropic/claude-sonnet-4-5").first()).toBeVisible();

      // Home: the one amber thing, with its waiting run, and Add key.
      await openSection(page, vp.isPhone, "Home");
      await expect(page.getByText("OpenRouter key is not set")).toBeVisible();
      await expect(page.getByText(/Ada has 1 run waiting for OpenRouter/)).toBeVisible({ timeout: 30_000 });
      await assertScreenLayout(page, `openrouter-home-${scheme}`, vp);
      await saveScreenshot(page, `openrouter-home-${vp.name}-${scheme}.png`);
      // Nothing ran while it waited.
      const before = await rpc<{ runs: unknown[] }>(page, "runs.list", {
        company_id: await page.evaluate(() => localStorage.getItem("zerohead.active_company_id")),
      });
      expect(before.runs).toHaveLength(0);
      await page.getByRole("link", { name: "Add key" }).click();

      // Settings → OpenRouter: a wrong key is refused, the right one saved once and never shown.
      const card = page.getByTestId("openrouter-card");
      await expect(card).toBeInViewport();
      await expect(card.getByTestId("openrouter-key-state")).toHaveText("Not set");
      await card.getByLabel("OpenRouter key").fill(WRONG_KEY);
      await card.getByRole("button", { name: "Save and test key" }).click();
      await expect(card.getByText("OpenRouter refused that key. Check the key and try again.")).toBeVisible();
      await card.getByLabel("OpenRouter key").fill(GOOD_KEY);
      await card.getByRole("button", { name: "Save and test key" }).click();
      await expect(card.getByTestId("openrouter-key-state")).toHaveText("Set");
      await expect(card.getByText(/Last verified/)).toBeVisible();
      await assertScreenLayout(page, `openrouter-settings-${scheme}`, vp);
      await saveScreenshot(page, `openrouter-settings-${vp.name}-${scheme}.png`);
      await noKeyInPage(page);

      // With the key the waiting run starts, and the key reached it only in its environment.
      await openSection(page, vp.isPhone, "Home");
      await expect(page.getByText("OpenRouter key is not set")).toBeHidden();
      const companyId = await page.evaluate(() => localStorage.getItem("zerohead.active_company_id"));
      await expect
        .poll(async () => {
          const { runs } = await rpc<{ runs: Array<{ status: string }> }>(page, "runs.list", {
            company_id: companyId,
          });
          return runs.map((r) => r.status).join(",");
        }, { timeout: 30_000 })
        .toMatch(/succeeded|finished/);

      // Remove: only after the question, and the agent waits again.
      await openSection(page, vp.isPhone, "Settings");
      await page.getByRole("navigation", { name: "Settings sections" }).getByRole("link", { name: /^Tools/ }).click();
      await card.getByRole("button", { name: "Remove key" }).click();
      const question = page.getByRole("dialog", { name: "Remove the OpenRouter key?" });
      await expect(question).toContainText("Agents using OpenRouter will wait until you add a key again.");
      await question.getByRole("button", { name: "Remove key" }).click();
      await expect(card.getByTestId("openrouter-key-state")).toHaveText("Not set");

      await noKeyInPage(page);
      for (const key of [GOOD_KEY, WRONG_KEY]) expect(received.join("\n")).not.toContain(key);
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
}
