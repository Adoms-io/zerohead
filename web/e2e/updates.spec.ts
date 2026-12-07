import { execFileSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { FAKE_AGENT_BIN, ZEROHEAD_BIN, startZeroheadServer, type RunningServer } from "./server";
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

// Updating, in the app, against a real `zerohead serve` built with `--features updater,test-update`
// (`crates/cli/src/test_update.rs`: a program that says the version, the download address and the
// public key of a trailer on its own file, which this test appends to a copy). Nothing here
// reaches zerohead.app or the bucket: the "site" is a server on loopback with a key made when the
// test runs. The server is told it is the service's main process by a fake unit that does nothing
// (`ZEROHEAD_TEST_UPDATE_FAKE_UNIT=1`, same feature), so no service manager is ever asked, and the
// helper never runs: the test stops the server after "Restarting", before any swap.

const SIZES = [
  { name: "desktop", width: 1280, height: 800, isPhone: false },
  { name: "phone", width: 360, height: 780, isPhone: true },
] as const;
type Size = (typeof SIZES)[number];

const OLD = "0.9.0";
const NEW = "0.9.1";

/** A program that says `version`, trusts `keyHex` and downloads from `url`: the build and a trailer. */
function programWithTrailer(out: string, version: string, url: string, keyHex: string) {
  fs.copyFileSync(ZEROHEAD_BIN, out);
  fs.chmodSync(out, 0o755);
  fs.appendFileSync(out, `\nzerohead-test-update\nversion=${version}\nurl=${url}\nkey=${keyHex}\n`);
}

interface Site {
  url: string;
  keyHex: string;
  close: () => Promise<void>;
}

/** The bucket's layout for one release, signed with a key made now, served on loopback. */
async function startSite(root: string): Promise<Site> {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const raw = publicKey.export({ type: "spki", format: "der" }).subarray(-32);
  const keyHex = raw.toString("hex");
  const server = http.createServer((req, res) => {
    const file = path.join(root, "served", decodeURIComponent((req.url ?? "/").split("?")[0]!));
    if (!file.startsWith(path.join(root, "served")) || !fs.existsSync(file) || fs.statSync(file).isDirectory()) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200).end(fs.readFileSync(file));
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as { port: number };
  const url = `http://127.0.0.1:${port}`;

  const name = `zerohead-${NEW}-linux-x86_64`;
  const stage = path.join(root, "stage", name);
  fs.mkdirSync(stage, { recursive: true });
  programWithTrailer(path.join(stage, "zerohead"), NEW, url, keyHex);
  const dir = path.join(root, "served", "releases", NEW);
  fs.mkdirSync(dir, { recursive: true });
  const archive = path.join(dir, `${name}.tar.gz`);
  execFileSync("tar", ["-C", path.join(root, "stage"), "-czf", archive, name]);
  const sha = crypto.createHash("sha256").update(fs.readFileSync(archive)).digest("hex");
  fs.writeFileSync(path.join(dir, `${name}.tar.gz.sha256`), `${sha}  ${name}.tar.gz\n`);
  fs.mkdirSync(path.join(root, "served", "latest"), { recursive: true });
  fs.writeFileSync(
    path.join(root, "served", "latest", "linux-x86_64"),
    `version=${NEW}\nfile=${name}.tar.gz\nsha256=${sha}\n`,
  );
  // The statement of plan/05 §2: what is signed is everything up to the end of the sha256= line.
  const statement =
    `zerohead release\nkey=${crypto.createHash("sha256").update(raw).digest("hex").slice(0, 16)}\n` +
    `platform=linux-x86_64\nversion=${NEW}\nfile=${name}.tar.gz\nsha256=${sha}\n`;
  const signature = crypto.sign(null, Buffer.from(statement), privateKey).toString("base64");
  fs.writeFileSync(path.join(dir, `${name}.tar.gz.signed`), `${statement}signature=${signature}\n`);
  return {
    url,
    keyHex,
    close: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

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

async function openUpdates(page: Page, size: Size) {
  await openSection(page, size.isPhone, "Settings");
  await expect(page.getByTestId("updates-card")).toBeVisible();
}

let root: string;
let site: Site;

test.beforeAll(async () => {
  expect(fs.existsSync(FAKE_AGENT_BIN)).toBe(true);
  root = fs.mkdtempSync(path.join(os.tmpdir(), "zerohead-updates-e2e-"));
  site = await startSite(root);
});

test.afterAll(async () => {
  await site?.close();
  if (root) fs.rmSync(root, { recursive: true, force: true });
});

for (const size of SIZES) {
  test(`Settings → Updates and the notice walk from available to waiting to restarting, at ${size.name}`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: size.width, height: size.height },
      colorScheme: "light",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      const folder = path.join(root, `program-${size.name}`);
      fs.mkdirSync(folder, { recursive: true });
      const program = path.join(folder, "zerohead");
      programWithTrailer(program, OLD, site.url, site.keyHex);
      server = await startZeroheadServer({
        program,
        fakeScenario: "hang",
        env: { ZEROHEAD_TEST_UPDATE_FAKE_UNIT: "1" },
      });
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await pairAndCreateCompany(page, server, "Acme Robotics");

      // Settings → Updates: nothing has looked yet. An unset mode is automatic, which says no notice.
      await openUpdates(page, size);
      const card = page.getByTestId("updates-card");
      await expect(card).toContainText(`zerohead ${OLD}. Not checked yet.`);
      await expect(page.getByTestId("update-notice")).toHaveCount(0);
      await expect(card.getByRole("radio", { name: /Automatic/ })).toBeChecked();
      await expect(card.getByRole("button", { name: "Update now" })).toHaveCount(0);
      await shoot(page, size, "updates-unchecked");

      // Notify mode, then Check now: the version is available, and the calm line shows on top.
      await card.getByRole("radio", { name: /Notify/ }).click();
      await expect(card.getByRole("radio", { name: /Notify/ })).toBeChecked();
      await card.getByRole("button", { name: "Check now" }).click();
      await expect(card.getByTestId("updates-line")).toHaveText(`${NEW} is available.`);
      await expect(card.getByRole("button", { name: "Update now" })).toBeVisible();
      const notice = page.getByTestId("update-notice");
      await expect(notice).toHaveText(new RegExp(`zerohead ${NEW} is available\\.`));
      await expect(notice.getByRole("button", { name: "Update", exact: true })).toBeVisible();
      await shoot(page, size, "updates-available");

      // Dismissed for that version: gone, and still gone after a reload.
      await notice.getByRole("button", { name: `Dismiss update notice for ${NEW}` }).click();
      await expect(notice).toHaveCount(0);
      await page.reload();
      await expect(page.getByTestId("updates-card")).toContainText(`${NEW} is available.`);
      await expect(page.getByTestId("update-notice")).toHaveCount(0);

      // An agent whose run never ends, so the update has something to wait for.
      const { companies } = await rpc<{ companies: { id: string }[] }>(page, "companies.list");
      const company_id = companies[0]!.id;
      const { agent } = await rpc<{ agent: { id: string } }>(page, "agents.create", {
        company_id,
        name: "Ada",
        title: "Engineer",
        adapter: "claude_code",
        adapter_config: { command: FAKE_AGENT_BIN, env: { ZEROHEAD_FAKE_SCENARIO: "hang" } },
      });
      await rpc(page, "tasks.create", { company_id, title: "Never ends", assignee_agent_id: agent.id });
      await openSection(page, size.isPhone, "Home");
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One agent is at work.", {
        timeout: 30_000,
      });

      // Update now: once. The line says it waits for the run, and Home says it holds new runs.
      await openUpdates(page, size);
      await page.getByTestId("updates-card").getByRole("button", { name: "Update now" }).click();
      await expect(page.getByTestId("updates-line")).toHaveText(
        `Updating to ${NEW}: waiting for 1 run to end.`,
        { timeout: 30_000 },
      );
      await expect(page.getByTestId("updates-card").getByRole("button", { name: "Update now" })).toHaveCount(0);
      await expect(page.getByTestId("updates-card").getByRole("button", { name: "Check now" })).toBeDisabled();
      await shoot(page, size, "updates-waiting");

      await openSection(page, size.isPhone, "Home");
      const hold = page.getByTestId("home-update-hold");
      await expect(hold).toHaveText("Holding new runs to update zerohead. 1 run is still going.");
      // The agents' state is unchanged: the agent is at work, and nothing needs the owner.
      await expect(page.getByRole("heading", { level: 1 })).toHaveText("One agent is at work.");
      expect(await page.locator("html").getAttribute("data-agents-state")).toBe("working");
      await shoot(page, size, "home-holding");

      // The run ends (the owner's own cancel, as the app's button would): the hold has nothing
      // to wait for, the helper is started (a fake one: nothing runs) and the line follows.
      const { runs } = await rpc<{ runs: { id: string; status: string }[] }>(page, "runs.list", { company_id });
      const running = runs.find((r) => r.status === "running");
      expect(running, "the hang run is going").toBeTruthy();
      await rpc(page, "runs.cancel", { company_id, run_id: running!.id });
      // New runs are still held until the program is replaced, so Home says so in its own words.
      await expect(hold).toHaveText("Holding new runs while zerohead restarts to update.", {
        timeout: 30_000,
      });
      await shoot(page, size, "home-restarting");
      await openUpdates(page, size);
      await expect(page.getByTestId("updates-line")).toHaveText(
        `Restarting to finish the update to ${NEW}.`,
        { timeout: 30_000 },
      );
      await shoot(page, size, "updates-restarting");
      // Nothing is swapped: the program in the folder is still the old one.
      expect(fs.readFileSync(program).includes(`version=${OLD}`)).toBe(true);

      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}

test("a computer older than level 8 shows nothing about updates", async ({ browser }) => {
  // This server is level 8, so the app is told the computer is older by answering its first
  // call (`auth.login`) with a lower level: the page is the real app, the answer is rewritten.
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const page = await context.newPage();
  let server: RunningServer | null = null;
  try {
    server = await startZeroheadServer();
    await page.routeWebSocket(/\/ws$/, (ws) => {
      const upstream = ws.connectToServer();
      upstream.onMessage((message) => {
        const text = typeof message === "string" ? message : message.toString();
        ws.send(text.replace(/"api_level":\s*\d+/, '"api_level":7'));
      });
    });
    await pairAndCreateCompany(page, server, "Acme Robotics");
    await openSection(page, false, "Settings");
    await expect(page.getByRole("heading", { name: "Settings" })).toBeVisible();
    await expect(page.getByTestId("updates-card")).toHaveCount(0);
    await expect(page.getByTestId("update-notice")).toHaveCount(0);
  } finally {
    await context.close();
    await server?.stop();
    server?.cleanup();
  }
});
