import { expect, test } from "@playwright/test";
import {
  VIEWPORTS,
  assertScreenLayout,
  ensureScreenshotDirs,
  openSection,
  saveDarkScreenshot,
  saveScreenshot,
  watchPage,
} from "./helpers";
import { startZeroheadServer, type RunningServer } from "./server";

// End-to-end browser verification of the computer switcher, Other computers Settings card,
// Add a computer sheet, remote guards, and RemoteProblemView against the real built web app
// served by a real `zerohead` server.

const REMOTE_ID = "rem-home-e2e";
const REMOTE_DEVICE_ID = "connect-dev-home-e2e";
const REMOTE_RECORD = {
  id: REMOTE_ID,
  name: "Home Studio",
  computer_id: "comp-id-home-e2e",
  device_id: REMOTE_DEVICE_ID,
  added_at: Date.now() - 3600_000,
  last_connected_at: Date.now() - 120_000,
};

for (const vp of VIEWPORTS) {
  test(`Settings -> Other computers and Add a computer sheet against the real server at ${vp.name} (${vp.width}x${vp.height})`, async ({
    browser,
  }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({
      viewport: { width: vp.width, height: vp.height },
      colorScheme: "light",
    });
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      server = await startZeroheadServer();
      watch.setAllowedHost(new URL(server.baseUrl).host);

      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await page.getByLabel("Company name").fill("Work Co");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

      // With 0 remembered computers, the sidebar switcher is hidden.
      await expect(page.getByRole("button", { name: "Switch computer" })).toHaveCount(0);

      await openSection(page, vp.isPhone, "Settings");
      await page.getByRole("navigation", { name: "Settings sections" }).getByRole("link", { name: /^Devices/ }).click();
      const card = page.getByTestId("other-computers");
      await expect(card).toBeVisible();
      await expect(card).toContainText("Add another zerohead computer with a pairing code");
      await assertScreenLayout(page, `${vp.name}-settings-other-computers`, vp);

      if (!vp.isPhone) {
        await card.scrollIntoViewIfNeeded();
        await saveScreenshot(page, "other-computers-empty-light.png");
        await saveDarkScreenshot(page, "other-computers-empty-dark.png");
      }

      // Open Add a computer sheet (pairing code only).
      await card.getByRole("button", { name: /Add a computer/i }).click();
      const dialog = page.getByRole("dialog", { name: "Add a computer" });
      await expect(dialog).toBeVisible();
      await expect(dialog.getByLabel("Pairing code")).toBeVisible();
      await expect(dialog.getByLabel(/Name/)).toBeVisible();
      await assertScreenLayout(page, `${vp.name}-add-computer-sheet`, vp);

      if (!vp.isPhone) {
        await saveScreenshot(page, "add-computer-sheet-light.png");
        await saveDarkScreenshot(page, "add-computer-sheet-dark.png");
      }

      await dialog.getByRole("button", { name: "Cancel" }).click();
      await expect(dialog).toBeHidden();
      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}

test("ComputerSwitcher, remote Settings guards, and RemoteProblemView in both themes", async ({
  browser,
}) => {
  ensureScreenshotDirs();
  let server: RunningServer | null = null;
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    colorScheme: "light",
  });
  const page = await context.newPage();
  const watch = watchPage(page);

  let refuseNextRemote = false;

  try {
    server = await startZeroheadServer();
    watch.setAllowedHost(new URL(server.baseUrl).host);

    // Pair and create a local company first on the real server.
    await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
    await page.getByLabel("Company name").fill("Work Co");
    await page.getByRole("button", { name: "Create company" }).click();
    await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

    // Intercept /ws on reload so the real app serves one remembered remote and a simulated remote
    // proxy channel (real server handles everything else on the local control socket).
    await page.routeWebSocket(/\/ws$/, (ws) => {
      let mode: "unknown" | "local" | "remote" = "unknown";
      let serverWs: ReturnType<typeof ws.connectToServer> | null = null;

      ws.onMessage((raw) => {
        const text = typeof raw === "string" ? raw : raw.toString("utf8");
        const frame = JSON.parse(text) as {
          id?: string;
          method?: string;
          params?: Record<string, unknown>;
        };

        if (mode === "unknown" && frame.method === "auth.login") {
          if (frame.params?.remote_id === REMOTE_ID) {
            mode = "remote";
            if (refuseNextRemote) {
              ws.close({ code: 4401, reason: "device_refused" });
              return;
            }
            ws.send(
              JSON.stringify({
                id: frame.id,
                ok: true,
                result: {
                  device: { id: "dev-local", name: "Browser", created_at: 1000, last_seen_at: 2000 },
                  server: { version: "0.1.0", api_level: 7, min_app_level: 1 },
                  remote: {
                    id: REMOTE_ID,
                    name: REMOTE_RECORD.name,
                    connect_device_id: REMOTE_DEVICE_ID,
                  },
                },
              }),
            );
            return;
          }
          mode = "local";
          serverWs = ws.connectToServer();
          serverWs.onMessage((sRaw) => {
            ws.send(sRaw);
          });
          serverWs.send(text);
          return;
        }

        if (mode === "local") {
          if (frame.method === "remotes.list") {
            ws.send(
              JSON.stringify({
                id: frame.id,
                ok: true,
                result: { remotes: [REMOTE_RECORD], local_name: "Work PC" },
              }),
            );
            return;
          }
          serverWs?.send(text);
          return;
        }

        // Simulated remote computer responses over the proxied socket.
        const reply = (result: unknown) =>
          ws.send(JSON.stringify({ id: frame.id, ok: true, result }));
        switch (frame.method) {
          case "connect.status":
            reply({
              status: { linked: true, relay: "online", devices: [] },
              server: { version: "0.1.0", api_level: 7, min_app_level: 1 },
            });
            break;
          case "devices.list":
            reply({
              devices: [
                {
                  id: "dev-remote-1",
                  name: "Work PC",
                  connect_device_id: REMOTE_DEVICE_ID,
                  created_at: 1000,
                  last_seen_at: 2000,
                },
              ],
            });
            break;
          case "companies.list":
            reply({
              companies: [{ id: "comp-home-e2e", name: "Home Co", created_at: 1, updated_at: 1 }],
            });
            break;
          case "tasks.list":
            reply({ tasks: [] });
            break;
          case "agents.list":
            reply({ agents: [] });
            break;
          case "runs.list":
            reply({ runs: [] });
            break;
          case "projects.list":
            reply({ projects: [] });
            break;
          case "memory.list":
            reply({ pages: [] });
            break;
          case "memory.proposals":
            reply({ proposals: [] });
            break;
          case "approvals.list":
            reply({ approvals: [] });
            break;
          case "budgets.list":
            reply({ budgets: [] });
            break;
          case "costs.summary":
            reply({ rows: [] });
            break;
          case "costs.by_task":
            reply({ rows: [] });
            break;
          case "usage.windows":
            reply({ windows: [] });
            break;
          case "harness.list":
            reply({ harnesses: [] });
            break;
          case "connectors.list":
            reply({ connectors: [] });
            break;
          case "connectors.presets":
            reply({ presets: [] });
            break;
          default:
            reply({});
        }
      });
    });

    await page.reload();
    const switcher = page.getByRole("button", { name: "Switch computer" });
    await expect(switcher).toBeVisible();
    await expect(switcher).toHaveText("This computer");

    // Screenshot: sidebar with ComputerSwitcher open (both themes).
    await switcher.click();
    await expect(page.getByRole("menuitem", { name: "Home Studio" })).toBeVisible();
    await saveScreenshot(page, "computer-switcher-open-light.png");
    await saveDarkScreenshot(page, "computer-switcher-open-dark.png");

    // Switch to Home Studio in the same window.
    await page.getByRole("menuitem", { name: "Home Studio" }).click();
    await expect(page.getByRole("button", { name: "Switch computer" })).toHaveText("Home Studio");
    await expect(page.getByRole("button", { name: "Switch company" })).toContainText("Home Co");

    // Open Settings on the remote: Pair a device hidden, Notifications guarded, Other computers shown.
    await openSection(page, false, "Settings");
    await page.getByRole("navigation", { name: "Settings sections" }).getByRole("link", { name: /^Notifications/ }).click();
    await expect(page.getByTestId("pair-device")).toHaveCount(0);
    await expect(page.getByTestId("notifications-state")).toHaveAttribute("data-state", "remote");
    await page.getByRole("navigation", { name: "Settings sections" }).getByRole("link", { name: /^Devices/ }).click();
    await expect(page.getByTestId("other-computers")).toBeVisible();
    await saveScreenshot(page, "remote-settings-light.png");
    await saveDarkScreenshot(page, "remote-settings-dark.png");

    // Switch back to This computer, then trigger a remote refusal problem view.
    await page.getByRole("button", { name: "Switch computer" }).click();
    await page.getByRole("menuitem", { name: "This computer" }).click();
    await expect(page.getByRole("button", { name: "Switch company" })).toContainText("Work Co");

    refuseNextRemote = true;
    await page.getByRole("button", { name: "Switch computer" }).click();
    await page.getByRole("menuitem", { name: "Home Studio" }).click();

    const problem = page.getByTestId("remote-problem");
    await expect(problem).toBeVisible();
    await expect(problem).toHaveAttribute("data-kind", "refused");
    await expect(page.getByLabel("Allow command", { exact: true })).toContainText(
      `zerohead connect allow ${REMOTE_DEVICE_ID}`,
    );
    await saveScreenshot(page, "remote-problem-light.png");
    await saveDarkScreenshot(page, "remote-problem-dark.png");

    // Switch back to This computer from the problem view.
    await page.getByRole("button", { name: /Switch back to This computer/i }).click();
    await expect(page.getByRole("button", { name: "Switch company" })).toContainText("Work Co");

    // Verify phone More menu includes the computer switcher with >= 44px targets.
    await page.setViewportSize({ width: 360, height: 740 });
    await page.getByRole("button", { name: "More", exact: true }).filter({ visible: true }).click();
    await expect(page.getByRole("menuitem", { name: "Home Studio" })).toBeVisible();
    await assertScreenLayout(page, "phone-more-with-computers", {
      width: 360,
      height: 740,
      isPhone: true,
    });
    await saveScreenshot(page, "phone-more-computers-light.png");
    await saveDarkScreenshot(page, "phone-more-computers-dark.png");

    watch.assertClean();
  } finally {
    await context.close();
    await server?.stop();
    server?.cleanup();
  }
});
