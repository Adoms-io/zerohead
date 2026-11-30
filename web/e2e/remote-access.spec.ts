import { expect, test } from "@playwright/test";
import { startZeroheadServer, type RunningServer } from "./server";
import { VIEWPORTS, assertScreenLayout, ensureScreenshotDirs, saveScreenshot, watchPage } from "./helpers";

// The Remote access screen in the app the computer serves, against the real server that was
// never linked to Connect: it says so, and shows the exact command that links it. (The hosted
// app is driven by `pnpm --dir connect interop`.)

for (const vp of VIEWPORTS) {
  test(`Remote access explains how to link this computer, at ${vp.name} (${vp.width}x${vp.height})`, async ({ browser }) => {
    ensureScreenshotDirs();
    let server: RunningServer | null = null;
    const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, colorScheme: "light" });
    const page = await context.newPage();
    const watch = watchPage(page);
    try {
      server = await startZeroheadServer();
      watch.setAllowedHost(new URL(server.baseUrl).host);
      await page.goto(`${server.baseUrl}/pair#code=${server.pairingCode}`);
      await page.getByLabel("Company name").fill("Remote Co");
      await page.getByRole("button", { name: "Create company" }).click();
      await expect(page.getByRole("heading", { level: 1, name: "All quiet." })).toBeVisible();

      await page.goto(`${server.baseUrl}/settings`);
      const card = page.getByTestId("remote-access");
      await expect(card).toBeVisible();
      await expect(card).toContainText("not linked to zerohead Connect");
      await expect(card.getByLabel("Link command", { exact: true })).toHaveText("zerohead connect --url <address>");
      await expect(card.getByRole("button", { name: /Copy: Link command/ })).toBeVisible();
      await expect(card).toContainText("Replace <address> with the address of your Connect service");
      await expect(card).not.toContainText("zerohead disconnect");
      await assertScreenLayout(page, `${vp.name}-remote-access-not-linked`, vp);
      await card.scrollIntoViewIfNeeded();
      await saveScreenshot(page, `${vp.name}-remote-access-not-linked-light.png`);
      watch.assertClean();
    } finally {
      await context.close();
      await server?.stop();
      server?.cleanup();
    }
  });
}
