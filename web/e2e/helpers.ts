import fs from "node:fs";
import path from "node:path";
import { expect, type Locator, type Page } from "@playwright/test";
import { WEB_DIR } from "./server";

export const VIEWPORTS = [
  { name: "phone", width: 360, height: 740, isPhone: true },
  { name: "desktop", width: 1280, height: 800, isPhone: false },
] as const;
export type Viewport = (typeof VIEWPORTS)[number];

const LOCAL_SCREENSHOT_DIR = path.join(WEB_DIR, "e2e", "screenshots");
// Optional second folder every screenshot is also copied to.
const SHARED_SCREENSHOT_DIR = process.env.ZEROHEAD_E2E_SCREENSHOT_COPY_DIR;

export function ensureScreenshotDirs(): void {
  fs.mkdirSync(LOCAL_SCREENSHOT_DIR, { recursive: true });
  if (!SHARED_SCREENSHOT_DIR) return;
  try {
    fs.mkdirSync(SHARED_SCREENSHOT_DIR, { recursive: true });
  } catch {
    // Only copy to the shared dir if it is reachable
  }
}

export async function saveScreenshot(page: Page, filename: string): Promise<void> {
  const localPath = path.join(LOCAL_SCREENSHOT_DIR, filename);
  // Grow the window to the whole page first, so the sticky header and bottom bar sit at the
  // top and bottom of the picture instead of floating over the middle of it.
  const original = page.viewportSize();
  await page.evaluate(() => {
    window.scrollTo(0, 0);
    // An open sheet scrolls inside itself; show it from its top.
    for (const el of Array.from(document.querySelectorAll('[role="dialog"] *'))) {
      if ((el as HTMLElement).scrollTop > 0) (el as HTMLElement).scrollTop = 0;
    }
  });
  if (original) {
    const height = await page.evaluate(() => document.documentElement.scrollHeight);
    await page.setViewportSize({ width: original.width, height: Math.max(original.height, Math.min(height, 6000)) });
    await page.waitForTimeout(150);
  }
  await page.screenshot({ path: localPath, fullPage: true, animations: "disabled" });
  if (original) await page.setViewportSize(original);
  try {
    if (SHARED_SCREENSHOT_DIR && fs.existsSync(SHARED_SCREENSHOT_DIR)) {
      fs.copyFileSync(localPath, path.join(SHARED_SCREENSHOT_DIR, filename));
    }
  } catch {
    // Ignore copy failures
  }
}

/**
 * The page and raised colours of each theme (@zerohead/design/tokens.css). The agents' state
 * picks one of four sets a few shades apart (quiet, working, needs, stopped), so a theme check
 * accepts any of them.
 */
export const DARK_PAGES = /^rgb\((22, 23, 26|25, 25, 23|27, 26, 23|17, 18, 20)\)$/;
export const LIGHT_PAGES = /^rgb\((241, 242, 243|243, 241, 236|244, 241, 234|236, 238, 239)\)$/;
export const DARK_RAISED = /^rgb\((36, 37, 41|39, 38, 35|41, 39, 35|31, 32, 35)\)$/;
export const LIGHT_RAISED = /^rgb\((251, 251, 252|252, 251, 248|253, 251, 247|247, 248, 249)\)$/;

/** Takes a dark-theme screenshot and puts the page back to the light theme. */
export async function saveDarkScreenshot(page: Page, filename: string): Promise<void> {
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await expect(page.locator("body")).toHaveCSS("background-color", DARK_PAGES);
  await saveScreenshot(page, filename);
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
  await expect(page.locator("body")).toHaveCSS("background-color", LIGHT_PAGES);
}

/** Sections with a direct sidebar link. */
const MAIN_SECTIONS = ["Home", "Tasks", "Team", "Memory", "Projects", "Spending", "Runs"];

/**
 * Makes an agent through the protocol, for a test that needs one that runs a command of its own
 * (the fake agent) from its first run. The New agent steps do not ask for a command: they make
 * the agent, and its page sets the rest (`plan/16`). Returns the agent's id.
 */
export async function createAgent(
  page: Page,
  agent: {
    name: string;
    title: string;
    command: string;
    instructions?: string;
    trust?: "trusted" | "low";
  },
): Promise<string> {
  const active = await page.evaluate(() => window.localStorage.getItem("zerohead.active_company_id"));
  const company_id =
    active ?? (await rpc<{ companies: { id: string }[] }>(page, "companies.list")).companies[0]!.id;
  const made = await rpc<{ agent: { id: string } }>(page, "agents.create", {
    company_id,
    name: agent.name,
    title: agent.title,
    adapter: "claude_code",
    adapter_config: { command: agent.command },
    trust: agent.trust ?? "trusted",
    ...(agent.instructions ? { instructions: agent.instructions } : {}),
  });
  return made.agent.id;
}

/** The fixture is a plain directory. Wait for the blur inspection before submitting
 * so the worktree default isn't sent before the server reports that Git is absent. */
export async function fillProjectFolder(page: Page, path: string): Promise<void> {
  const folder = page.getByLabel("Working folder");
  await folder.fill(path);
  await folder.blur();
  await expect(page.getByLabel("Workspace mode")).toHaveValue("in_place");
}

/** Use the visible navigation, including the compact phone layout. */
export async function openSection(page: Page, isPhone: boolean, name: string): Promise<void> {
  const label = name === "Agents" ? "Team" : name;
  if (isPhone && label === "Runs") {
    await page.getByRole("button", { name: "Search workspace" }).click();
    await page.getByRole("dialog").getByRole("link", { name: "Runs", exact: true }).click();
    return;
  }
  if (isPhone ? ["Home", "Tasks"].includes(label) : MAIN_SECTIONS.includes(label)) {
    const nav = page.locator(`nav[aria-label="${isPhone ? "Primary navigation" : "Main navigation"}"]`);
    await nav.getByRole("link", { name: new RegExp(`^${label}`) }).click();
    return;
  }
  await page.getByRole("button", { name: "More", exact: true }).filter({ visible: true }).click();
  await page.getByRole("menuitem", { name: label, exact: true }).click();
}

/**
 * Collects what must stay empty over a whole session: console errors, failed requests, and any
 * request to a host other than the zerohead server (which also catches a push service).
 */
export function watchPage(page: Page) {
  const consoleErrors: string[] = [];
  const failedRequests: string[] = [];
  const externalRequests: string[] = [];
  const state = { allowedHost: null as string | null, paused: false };

  page.on("console", (msg) => {
    if (msg.type() === "error" && !state.paused) consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => {
    if (!state.paused) consoleErrors.push(`pageerror: ${err.message}`);
  });
  page.on("request", (req) => {
    if (!state.allowedHost) return;
    try {
      const parsed = new URL(req.url());
      if (["http:", "https:", "ws:", "wss:"].includes(parsed.protocol)) {
        if (parsed.host !== state.allowedHost) {
          externalRequests.push(`${req.method()} ${req.url()}`);
        }
      }
    } catch {
      // not a URL scheme we care about
    }
  });
  page.on("requestfailed", (req) => {
    if (!state.paused) {
      failedRequests.push(`${req.method()} ${req.url()} (${req.failure()?.errorText ?? "failed"})`);
    }
  });
  page.on("response", (res) => {
    if (!state.paused && res.status() >= 400) failedRequests.push(`${res.status()} ${res.url()}`);
  });

  return {
    setAllowedHost(host: string) {
      state.allowedHost = host;
    },
    assertClean() {
      expect(consoleErrors, `console errors: ${consoleErrors.join("; ")}`).toEqual([]);
      expect(failedRequests, `failed requests: ${failedRequests.join("; ")}`).toEqual([]);
      expect(
        externalRequests,
        `requests to another host: ${externalRequests.join("; ")}`,
      ).toEqual([]);
    },
  };
}

/**
 * No horizontal scrolling, nothing wider than the screen, inputs at 16px (no iOS zoom), and on a
 * phone every button, field and navigation link is at least 44px tall.
 */
export async function assertScreenLayout(
  page: Page,
  screenName: string,
  viewport: { width: number; height: number; isPhone: boolean },
  // Also measure each target's width on a phone. Only the specs that ask: the screens not yet
  // redrawn are measured by their height alone.
  { targetWidth = false }: { targetWidth?: boolean } = {},
): Promise<void> {
  const bottomNav = page.locator('nav[aria-label="Primary navigation"]');
  const desktopNav = page.locator('nav[aria-label="Main navigation"]');
  if (viewport.isPhone) {
    await expect(bottomNav, `${screenName}: bottom nav visible on phone`).toBeVisible();
    await expect(desktopNav, `${screenName}: sidebar hidden on phone`).toBeHidden();
  } else {
    await expect(desktopNav, `${screenName}: sidebar visible on desktop`).toBeVisible();
    await expect(bottomNav, `${screenName}: bottom nav hidden on desktop`).toBeHidden();
  }

  const audit = await page.evaluate(({ isPhone, targetWidth }) => {
    const vw = window.innerWidth;
    const offenders: Array<{ tag: string; text: string; right: number; width: number }> = [];
    const smallInputs: Array<{ tag: string; id: string; fontSize: number }> = [];
    const smallTargets: Array<{ tag: string; text: string; height: number; width: number }> = [];

    for (const el of Array.from(document.querySelectorAll("*"))) {
      const htmlEl = el as HTMLElement;
      const style = window.getComputedStyle(htmlEl);
      if (
        style.display === "none" ||
        style.visibility === "hidden" ||
        style.opacity === "0" ||
        htmlEl.classList.contains("sr-only")
      ) {
        continue;
      }
      const rect = htmlEl.getBoundingClientRect();
      if (rect.width === 0 || rect.height === 0) continue;

      if (rect.right > vw + 2 || rect.width > vw + 2) {
        let parent = htmlEl.parentElement;
        let insideScrollX = false;
        while (parent) {
          const ps = window.getComputedStyle(parent);
          if (ps.overflowX === "auto" || ps.overflowX === "scroll" || ps.overflowX === "hidden") {
            insideScrollX = true;
            break;
          }
          parent = parent.parentElement;
        }
        if (!insideScrollX) {
          offenders.push({
            tag: htmlEl.tagName.toLowerCase(),
            text: (htmlEl.innerText || "").slice(0, 40),
            right: Math.round(rect.right),
            width: Math.round(rect.width),
          });
        }
      }

      const tag = htmlEl.tagName.toLowerCase();
      const inputType = (htmlEl as HTMLInputElement).type;
      if (tag === "input" || tag === "select" || tag === "textarea") {
        if (inputType !== "checkbox" && inputType !== "radio" && inputType !== "hidden") {
          const fontSize = parseFloat(style.fontSize);
          // Only a phone zooms in on a small field (a desktop field may be 13.5 px, as drawn).
          if (isPhone && fontSize < 16) {
            smallInputs.push({ tag, id: htmlEl.id || htmlEl.getAttribute("name") || "", fontSize });
          }
        }
      }

      if (isPhone) {
        const isTarget =
          tag === "button" ||
          tag === "select" ||
          tag === "textarea" ||
          (tag === "input" && inputType !== "hidden" && inputType !== "checkbox") ||
          (tag === "a" && htmlEl.closest("nav") !== null) ||
          htmlEl.getAttribute("role") === "menuitem";
        // A checkbox is its label's tap target, which is checked as a label below.
        const isCheckboxLabel = tag === "label" && htmlEl.querySelector('input[type="checkbox"]');
        if (
          (isTarget || isCheckboxLabel) &&
          (rect.height < 43.5 || (targetWidth && rect.width < 43.5))
        ) {
          smallTargets.push({
            tag,
            text: (htmlEl.innerText || htmlEl.getAttribute("aria-label") || "").slice(0, 40),
            height: Math.round(rect.height),
            width: Math.round(rect.width),
          });
        }
      }
    }

    return {
      vw,
      scrollWidth: document.documentElement.scrollWidth,
      bodyScrollWidth: document.body.scrollWidth,
      offenders: offenders.slice(0, 5),
      smallInputs,
      smallTargets: smallTargets.slice(0, 8),
    };
  }, { isPhone: viewport.isPhone, targetWidth });

  expect(
    audit.scrollWidth,
    `${screenName}: horizontal scroll (scrollWidth=${audit.scrollWidth} > vw=${audit.vw})`,
  ).toBeLessThanOrEqual(audit.vw);
  expect(
    audit.bodyScrollWidth,
    `${screenName}: body horizontal scroll (${audit.bodyScrollWidth} > vw=${audit.vw})`,
  ).toBeLessThanOrEqual(audit.vw);
  expect(
    audit.offenders,
    `${screenName}: elements wider than viewport: ${JSON.stringify(audit.offenders)}`,
  ).toEqual([]);
  expect(
    audit.smallInputs,
    `${screenName}: inputs below 16px on a phone (triggers iOS zoom): ${JSON.stringify(audit.smallInputs)}`,
  ).toEqual([]);
  expect(
    audit.smallTargets,
    `${screenName}: tap targets under 44px: ${JSON.stringify(audit.smallTargets)}`,
  ).toEqual([]);
}

/** No tool card of the New agent steps cuts its name short or lets it out of the card. */
export async function assertToolNamesWhole(page: Page, screenName: string): Promise<void> {
  const cut = await page.locator(".onboard-tool-card").evaluateAll((cards) =>
    cards.flatMap((card) => {
      const name = card.querySelector<HTMLElement>(".onboard-tool-name");
      if (!name) return [];
      const whole =
        name.scrollWidth <= name.clientWidth &&
        name.scrollHeight <= name.clientHeight &&
        card.scrollWidth <= card.clientWidth &&
        card.scrollHeight <= card.clientHeight;
      return whole ? [] : [name.textContent ?? ""];
    }),
  );
  expect(cut, `${screenName}: tool cards whose name is cut short`).toEqual([]);
}

/**
 * Replaces the browser's real push subscription with one that only counts calls and refuses,
 * so no test can reach a push service. Must be added before any page loads. A request listener
 * cannot see push-service traffic (it is made by the browser itself), so this is the check.
 */
export async function blockPushSubscribe(context: import("@playwright/test").BrowserContext) {
  await context.addInitScript(() => {
    const w = window as unknown as { __pushSubscribeCalls: number; __pushStubbed: boolean };
    w.__pushSubscribeCalls = 0;
    w.__pushStubbed = false;
    if (typeof PushManager !== "undefined") {
      PushManager.prototype.subscribe = function () {
        w.__pushSubscribeCalls += 1;
        return Promise.reject(new DOMException("Push is blocked in tests", "NotAllowedError"));
      };
      w.__pushStubbed = true;
    }
  });
}

export async function pushSubscribeCalls(page: Page): Promise<{ stubbed: boolean; calls: number }> {
  return page.evaluate(() => {
    const w = window as unknown as { __pushSubscribeCalls: number; __pushStubbed: boolean };
    return { stubbed: w.__pushStubbed, calls: w.__pushSubscribeCalls };
  });
}

/**
 * Calls one method of the server's protocol from inside the page, with the device token the page
 * is paired with, to set a test up (companies, agents and tasks that the screens would take many
 * clicks to make). It opens a socket of its own and closes it again.
 */
export async function rpc<T = Record<string, unknown>>(
  page: Page,
  method: string,
  params: Record<string, unknown> = {},
): Promise<T> {
  return page.evaluate(
    async ({ method: name, params: args }) => {
      const token = window.localStorage.getItem("zerohead.device_token");
      const socket = new WebSocket(
        `${window.location.protocol === "https:" ? "wss" : "ws"}://${window.location.host}/ws`,
      );
      await new Promise<void>((resolve, reject) => {
        socket.onopen = () => resolve();
        socket.onerror = () => reject(new Error("the socket did not open"));
      });
      const call = (id: string, callMethod: string, callParams: unknown) =>
        new Promise<unknown>((resolve, reject) => {
          const onMessage = (event: MessageEvent) => {
            const frame = JSON.parse(String(event.data)) as {
              id?: string;
              ok?: boolean;
              result?: unknown;
              error?: { code: string; message: string };
            };
            if (frame.id !== id) return;
            socket.removeEventListener("message", onMessage);
            if (frame.ok) resolve(frame.result);
            else reject(new Error(`${callMethod}: ${frame.error?.code} ${frame.error?.message}`));
          };
          socket.addEventListener("message", onMessage);
          socket.send(JSON.stringify({ id, method: callMethod, params: callParams }));
        });
      try {
        await call("login", "auth.login", { token });
        return await call("call", name, args);
      } finally {
        socket.close();
      }
    },
    { method, params },
  ) as Promise<T>;
}

/**
 * Opens the new-task form on the Tasks screen via "Add details" (a title typed in the dock
 * is carried into the form; empty, the form opens empty).
 */
export async function openNewTaskForm(page: Page, title = ""): Promise<void> {
  const box = page.getByLabel("New task");
  await box.fill(title);
  await page.getByRole("button", { name: "Add details" }).click();
  await expect(page.getByRole("dialog", { name: "New task" })).toBeVisible();
}

/**
 * Opens an agent's "Instructions and settings" fold on every page of this context, for specs
 * that work on the lines inside it. `team.spec.ts` opens it by hand.
 */
export async function keepAgentSettingsOpen(context: import("@playwright/test").BrowserContext) {
  await context.addInitScript(() => {
    try {
      window.localStorage.setItem("zerohead.agent_settings_open", "1");
    } catch {
      /* no storage: the fold stays closed */
    }
  });
}
