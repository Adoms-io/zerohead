/**
 * The browser stage of the end-to-end run: Chromium drives the hosted web app, served by the
 * local service, against the real `zerohead serve` linked to it, at a phone and a desktop size.
 *
 *   pnpm --dir connect interop        (runs this after the other stages)
 *   pnpm --dir connect tsx scripts/interop-browser.ts   (this stage alone)
 *
 * Local only, not part of CI. Nothing is deployed and nothing outside this machine is contacted:
 * the service, the computer, the push service and the browser are all on loopback.
 */
/// <reference lib="dom" />
import { spawn, type ChildProcess } from "node:child_process";
import { createECDH, randomBytes, randomUUID } from "node:crypto";
import fs from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import http from "node:http";
import { createRequire } from "node:module";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import ece from "http_ece";
import { WebSocket } from "ws";
import { base64UrlEncode } from "../device/bytes.js";
import {
  assert,
  bearerFromCookie,
  connectDir,
  exited,
  freePort,
  repoRoot,
  run,
  sleep,
  startService,
  until,
  webDir,
  within,
} from "./interop-support.js";

// Playwright comes from the web app's own dependencies: this folder does not have its own copy,
// so its types are not here either. The browser is driven through an untyped handle.
/* eslint-disable @typescript-eslint/no-explicit-any */
type Page = any;
type BrowserContext = any;
const { chromium } = createRequire(path.join(webDir, "package.json"))("@playwright/test") as {
  chromium: { launch(options: object): Promise<any> };
};

type Json = Record<string, unknown>;

const VIEWPORTS = [
  { name: "phone", width: 360, height: 740 },
  { name: "desktop", width: 1280, height: 800 },
] as const;

const SCREENSHOT_DIRS = [
  path.join(connectDir, "interop-screenshots"),
  ...(process.env["ZEROHEAD_E2E_SCREENSHOT_COPY_DIR"] ? [process.env["ZEROHEAD_E2E_SCREENSHOT_COPY_DIR"]] : []),
];

/**
 * Page script: everything a page reports about its own Content-Security-Policy goes to the test
 * process (the function `__reportViolation`, exposed on the context), so a page load cannot lose it.
 */
const REPORT_VIOLATIONS = `
  document.addEventListener("securitypolicyviolation", (event) => {
    window.__reportViolation(location.pathname + ": " + event.violatedDirective + " blocked " + (event.blockedURI || "inline") + " (" + event.sourceFile + ":" + event.lineNumber + ")");
  });
`;

const passed: string[] = [];
/** The page to photograph when a check fails: what the browser showed is the best clue. */
let currentPage: { screenshot(options: object): Promise<Buffer>; evaluate<T>(fn: () => T): Promise<T> } | null = null;
async function check(name: string, step: () => Promise<void>): Promise<void> {
  try {
    await step();
  } catch (err) {
    const body = await currentPage?.evaluate(() => document.body.innerText.slice(0, 600)).catch(() => "");
    if (currentPage) {
      const buffer = await currentPage.screenshot({}).catch(() => null);
      if (buffer) for (const dir of SCREENSHOT_DIRS) fs.writeFileSync(path.join(dir, "FAILED.png"), buffer);
    }
    const text = body ? `page text: ${body.replace(/\s+/g, " ")}\n  ` : "";
    throw new Error(`FAILED: ${name}\n  ${err instanceof Error ? err.message : String(err)}\n  ${text}`);
  }
  passed.push(name);
  console.log(`  ok  ${name}`);
}

async function main(): Promise<void> {
  const tmp = await mkdtemp(path.join(tmpdir(), "zerohead-connect-browser-"));
  const cleanups: Array<() => Promise<void>> = [() => rm(tmp, { recursive: true, force: true })];
  const cleanup = async () => {
    for (const step of cleanups.splice(0).reverse()) await step().catch(() => undefined);
  };
  for (const signal of ["SIGINT", "SIGTERM"] as const) {
    process.once(signal, () => void cleanup().finally(() => process.exit(130)));
  }
  for (const dir of SCREENSHOT_DIRS) fs.mkdirSync(dir, { recursive: true });
  try {
    await scenario(tmp, cleanups);
  } finally {
    await cleanup();
  }
  console.log(`\nbrowser stage: all ${passed.length} checks passed, everything stopped`);
}

async function scenario(tmp: string, cleanups: Array<() => Promise<void>>): Promise<void> {
  console.log("building zerohead (crates/cli) and the hosted app (web/)");
  const artifacts = await run("cargo", ["build", "-p", "zerohead", "-p", "zerohead-fake-agent", "--message-format=json"], {
    cwd: repoRoot,
    env: { CARGO_BUILD_JOBS: "4", ...process.env },
  });
  const zhBinary = artifacts
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { target?: { name?: string; kind?: string[] }; executable?: string })
    .find((m) => m.target?.name === "zerohead" && m.target.kind?.includes("bin") && m.executable)?.executable;
  assert(zhBinary, "cargo did not report the zerohead executable");
  const zhBin: string = zhBinary;
  // The fake agent (the test double of an agent CLI, never a real one) the busy-run check uses.
  const fakeAgent = artifacts
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { target?: { name?: string; kind?: string[] }; executable?: string })
    .find((m) => m.target?.name === "zerohead-fake-agent" && m.executable)?.executable;
  assert(fakeAgent, "cargo did not report the zerohead-fake-agent executable");
  await run("pnpm", ["--dir", webDir, "build:hosted"], { cwd: repoRoot });

  // --- The service, the push service, the computer ---------------------------------------
  console.log("starting the service in the local Workers runtime");
  const { origin, proxy, servicePort, log } = await startService(tmp, cleanups);

  const pushes: Array<{ path: string; body: Buffer }> = [];
  const pushService = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => {
      pushes.push({ path: req.url ?? "", body: Buffer.concat(chunks) });
      res.writeHead(201).end();
    });
  });
  await new Promise<void>((resolve) => pushService.listen(0, "127.0.0.1", resolve));
  const pushOrigin = `http://127.0.0.1:${(pushService.address() as AddressInfo).port}`;
  cleanups.push(async () => {
    pushService.closeAllConnections();
    await new Promise((resolve) => pushService.close(resolve));
  });

  const zhHome = path.join(tmp, "zerohead-home");
  const zhPort = await freePort();
  // Every run in this stage is the fake agent printing a long log (the busy-run check starts the
  // only one): a steady stream of 100 lines a second for 13 seconds, a rate the link could send
  // one by one, so only the computer's 50 ms gathering keeps it within the budget.
  const BUSY_LINES = 1_300;
  const BUSY_RATE = 100;
  // A home folder of its own: connecting Cursor writes its settings file there, never to the
  // owner's real one.
  const userHome = path.join(tmp, "user-home");
  fs.mkdirSync(userHome, { recursive: true });
  const zhEnv: NodeJS.ProcessEnv = {
    ...process.env,
    HOME: userHome,
    USERPROFILE: userHome,
    ZEROHEAD_COMPUTER_NAME: "Studio Mac",
    ZEROHEAD_FAKE_SCENARIO: "busy_log",
    ZEROHEAD_FAKE_LINES: String(BUSY_LINES),
    ZEROHEAD_FAKE_LINES_PER_SECOND: String(BUSY_RATE),
  };
  const zhArgs = (...rest: string[]) => ["--home", zhHome, "--port", String(zhPort), ...rest];
  const zerohead = (...rest: string[]) => run(zhBin, zhArgs(...rest), { cwd: tmp, env: zhEnv });
  let serve: ChildProcess | null = null;
  let serveLog = "";
  const startServe = async () => {
    const child: ChildProcess = spawn(zhBin, zhArgs("serve", "--web-dir", path.join(tmp, "no-web-app"), "--tick-ms", "200"), {
      cwd: tmp,
      env: zhEnv,
      stdio: ["ignore", "pipe", "pipe"],
    });
    child.stdout!.on("data", (chunk: Buffer) => (serveLog += chunk));
    child.stderr!.on("data", (chunk: Buffer) => (serveLog += chunk));
    serve = child;
    await until("zerohead serve to start", 60_000, async () => {
      assert(child.exitCode === null, `zerohead serve exited early\n${serveLog}`);
      return fetch(`http://127.0.0.1:${zhPort}/api/health`).then((r) => r.ok, () => false);
    });
  };
  const stopServe = async () => {
    const child = serve;
    if (!child) return;
    if (child.exitCode === null && child.signalCode === null) {
      child.kill("SIGINT");
      await Promise.race([exited(child), sleep(15_000)]);
      child.kill("SIGKILL");
    }
    await exited(child);
  };
  cleanups.push(stopServe);
  // An agent runs only when its tool is connected: connect the five to the fake agent, as the
  // owner's Connect button would (`zerohead harness connect`).
  for (const name of ["claude_code", "codex", "cursor", "opencode", "pi"]) {
    await zerohead("harness", "connect", name, "--path", fakeAgent);
  }
  await startServe();

  // --- Plaintext that must never reach the service -----------------------------------------
  const secrets: string[] = [];
  const secret = (label: string): string => {
    const value = `ZH-${label}-${randomUUID()}`;
    secrets.push(value);
    return value;
  };
  const appearsOnTheWire = (needle: string): string | null => {
    const bytes = Buffer.from(needle);
    const frame = proxy.frames.find((entry) => entry.data.includes(bytes));
    if (frame) return `a ${frame.socket} socket frame (${frame.direction})`;
    const request = proxy.requests.find((e) => e.requestBody.includes(bytes) || e.responseBody.includes(bytes));
    return request ? `the body of ${request.method} ${request.path.split("?")[0]}` : null;
  };
  const relayConnections = () => proxy.requests.filter((r) => r.path.startsWith("/v1/relay/device/")).length;

  // --- The browser --------------------------------------------------------------------------
  // The new headless mode (full Chromium): the old headless shell reports every notification permission as denied.
  const browser = await chromium.launch({ headless: true, channel: "chromium" });
  cleanups.push(() => browser.close());

  /** A client on `/ws`, as another app on the computer: it causes events the browser must see. */
  async function localClient() {
    const code = /Pairing code:\s*([A-Z0-9-]+)/.exec(await zerohead("pair"))?.[1];
    assert(code, "zerohead pair printed no code");
    const paired = (await (
      await fetch(`http://127.0.0.1:${zhPort}/api/pair`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ code, device_name: "interop /ws client" }),
      })
    ).json()) as { token: string };
    const socket = new WebSocket(`ws://127.0.0.1:${zhPort}/ws`);
    await new Promise<void>((resolve, reject) => {
      socket.once("open", () => resolve());
      socket.once("error", reject);
    });
    let counter = 0;
    const waiting = new Map<string, (frame: Json) => void>();
    const events: Json[] = [];
    socket.on("message", (raw) => {
      const frame = JSON.parse(String(raw)) as Json;
      if ("event" in frame) events.push(frame);
      const done = waiting.get(String(frame["id"]));
      if (done) done(frame);
    });
    const call = (method: string, params: Json = {}) =>
      within(
        new Promise<Json>((resolve) => {
          const id = String(++counter);
          waiting.set(id, resolve);
          socket.send(JSON.stringify({ id, method, params }));
        }),
        15_000,
        `${method} on /ws`,
      ).then((frame) => {
        assert(frame["ok"] === true, `${method} failed: ${JSON.stringify(frame["error"])}`);
        return frame["result"] as Json;
      });
    await call("auth.login", { token: paired.token });
    return { call, events, close: () => socket.close() };
  }

  for (const viewport of process.env["ZEROHEAD_INTEROP_PASS"]
    ? VIEWPORTS.filter((v) => v.name === process.env["ZEROHEAD_INTEROP_PASS"])
    : VIEWPORTS) {
    await pass(viewport);
  }

  async function pass(viewport: (typeof VIEWPORTS)[number]) {
    console.log(`\n== ${viewport.name} ${viewport.width}x${viewport.height} ==`);
    const tag = (name: string) => `${viewport.name}-${name}`;
    const account = { name: "Owner", email: `owner-${randomUUID()}@interop.test`, password: randomUUID() };

    // What the push service's subscription looks like. Headless Chromium cannot subscribe (that
    // needs Google's push service, which is off this machine), so the page gets a PushManager
    // that hands out this subscription: its endpoint is the stand-in on loopback, and the keys
    // are ones this script holds, so it can decrypt what the service delivers.
    const subscription = createECDH("prime256v1");
    const subscriptionKeys = {
      endpoint: `${pushOrigin}/push/${randomUUID()}`,
      p256dh: base64UrlEncode(subscription.generateKeys()),
      auth: randomBytes(16),
    };

    const context: BrowserContext = await browser.newContext({
      viewport: { width: viewport.width, height: viewport.height },
      baseURL: origin,
    });
    cleanups.push(() => context.close());
    // Granted for this origin only, as an owner's tap on "Allow" would: the prompt itself is not
    // testable in a headless browser, and the app asks for it only from a tap (unit-tested).
    await context.grantPermissions(["notifications"], { origin });
    const violationLog: string[] = [];
    await context.exposeFunction("__reportViolation", (text: string) => {
      violationLog.push(text);
    });
    // A string, not a function: this runs under a loader that adds helper calls to functions,
    // which do not exist in the page.
    await context.addInitScript({
      content: `
        (() => {
          const endpoint = ${JSON.stringify(subscriptionKeys.endpoint)};
          const keys = { p256dh: ${JSON.stringify(subscriptionKeys.p256dh)}, auth: ${JSON.stringify(base64UrlEncode(subscriptionKeys.auth))} };
          // A page's script cannot read what the browser keeps secret; this test double replaces only
          // what talks to Google's push service, which is off this machine. It is never part of the app.
          // The browser keeps a subscription across page loads, and so does this: until it is dropped.
          const make = () => ({
            endpoint,
            expirationTime: null,
            toJSON: () => ({ endpoint, expirationTime: null, keys }),
            unsubscribe: async () => { sessionStorage.removeItem("fake-push"); return true; },
          });
          PushManager.prototype.subscribe = async () => { sessionStorage.setItem("fake-push", "1"); return make(); };
          PushManager.prototype.getSubscription = async () => (sessionStorage.getItem("fake-push") ? make() : null);
          ${REPORT_VIOLATIONS}
        })();
      `,
    });

    const page = await context.newPage();
    currentPage = page;
    const problems: string[] = [];
    const foreignRequests: string[] = [];
    const appResponses: Array<{ url: string; csp: string | null; nosniff: string | null; referrer: string | null; cache: string | null; frame: string | null }> = [];
    // Every page of the context, and the service worker: a violation in either is a failure.
    context.on("console", (message: any) => {
      if (message.type() === "error" || message.type() === "warning") problems.push(`console ${message.type()}: ${message.text()}`);
    });
    context.on("weberror", (error: any) => problems.push(`page error: ${error.error().message}`));
    const watchWorker = (worker: any) =>
      worker.on("console", (message: any) => {
        if (message.type() === "error" || message.type() === "warning") problems.push(`service worker ${message.type()}: ${message.text()}`);
      });
    context.on("serviceworker", watchWorker);
    for (const worker of context.serviceWorkers()) watchWorker(worker);
    context.on("request", (request: any) => {
      const url = request.url();
      if (/^(about|data|blob):/.test(url)) return;
      if (!url.startsWith(origin) && !url.startsWith(origin.replace("http", "ws"))) foreignRequests.push(url);
    });
    context.on("response", (response: any) => {
      if (response.url().startsWith(origin) && response.request().resourceType() !== "websocket") {
        const headers = response.headers();
        const pathname = new URL(response.url()).pathname;
        if (!/^\/(v1|api|health|device|\.well-known)/.test(pathname)) {
          appResponses.push({
            url: response.url(),
            csp: headers["content-security-policy"] ?? null,
            nosniff: headers["x-content-type-options"] ?? null,
            referrer: headers["referrer-policy"] ?? null,
            cache: headers["cache-control"] ?? null,
            frame: headers["x-frame-options"] ?? null,
          });
        }
      }
    });

    /**
     * The layout of a screen only the hosted app has: nothing wider than the screen, fields at
     * 16 px (no zoom on a phone), and, on a phone, every button, tab and field at least 44 px tall.
     */
    async function audit(name: string, target: Page = page) {
      const found = await target.evaluate((isPhone: boolean) => {
        const issues: string[] = [];
        if (document.documentElement.scrollWidth > window.innerWidth) issues.push("the page scrolls sideways");
        for (const found of Array.from(document.querySelectorAll("button, input, select, [role=tab]")) as HTMLElement[]) {
          // A checkbox is pressed through its label, which is the target that is measured.
          const isBox = found.tagName === "INPUT" && (found as HTMLInputElement).type === "checkbox";
          const el = isBox ? ((found.closest("label") as HTMLElement | null) ?? found) : found;
          const box = el.getBoundingClientRect();
          if (box.width === 0 || box.height === 0) continue;
          const label = (el.getAttribute("aria-label") ?? el.textContent ?? el.getAttribute("name") ?? "").trim().slice(0, 30);
          if (box.right > window.innerWidth + 1) issues.push(`${label} runs off the screen`);
          if (isPhone && box.height < 43.5) issues.push(`${label} is ${Math.round(box.height)} px tall`);
          if (el.tagName === "INPUT" && !isBox && parseFloat(getComputedStyle(el).fontSize) < 16) issues.push(`${label} text is under 16 px`);
        }
        return issues;
      }, viewport.name === "phone");
      assert(found.length === 0, `${name} (${viewport.name}): ${found.join("; ")}`);
    }

    async function shot(name: string, target: Page = page, checkLayout = false) {
      if (checkLayout) await audit(name, target);
      const file = `${tag(name)}.png`;
      await target.waitForTimeout(250);
      const buffer = await target.screenshot({ fullPage: false });
      for (const dir of SCREENSHOT_DIRS) fs.writeFileSync(path.join(dir, file), buffer);
    }
    const violations = async () => [...violationLog];
    // Both a sidebar and a phone header list the companies; only one is on screen.
    const visible = (text: string | RegExp, target: Page = page) => target.getByText(text).filter({ visible: true }).first();
    const deviceCode = async () => {
      const linking: ChildProcess = spawn(zhBin, zhArgs("connect", "--url", origin), { cwd: tmp, env: zhEnv, stdio: ["ignore", "pipe", "pipe"] });
      cleanups.push(async () => {
        linking.kill("SIGKILL");
        await exited(linking);
      });
      let output = "";
      linking.stdout!.on("data", (chunk: Buffer) => (output += chunk));
      let errors = "";
      linking.stderr!.on("data", (chunk: Buffer) => (errors += chunk));
      await until("zerohead connect to print a code", 30_000, () => /enter the code (\S+)/.test(output));
      return { code: /enter the code (\S+)/.exec(output)![1]!, done: async () => {
        await within(exited(linking), 30_000, "zerohead connect to finish");
        assert(linking.exitCode === 0, `zerohead connect failed: ${output}${errors}`);
      } };
    };
    const accountToken = async () => {
      const response = await fetch(`${origin}/api/auth/sign-in/email`, {
        method: "POST",
        headers: { "content-type": "application/json", origin, "x-interop-harness": "1" },
        body: JSON.stringify({ email: account.email, password: account.password }),
      });
      assert(response.ok, `sign-in answered ${response.status}`);
      return bearerFromCookie(response);
    };
    const accountApi = async (method: string, route: string, body?: unknown): Promise<Json> => {
      const response = await fetch(`${origin}${route}`, {
        method,
        headers: { authorization: `Bearer ${await accountToken()}`, "content-type": "application/json", "x-interop-harness": "1" },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      return (await response.json()) as Json;
    };

    // ---- Sign in screen, create an account --------------------------------------------
    await check(`${viewport.name}: the service serves the app, with its policy, and the app starts at sign in`, async () => {
      const response = await page.goto("/");
      assert(response?.status() === 200, `the app's page answered ${response?.status()}`);
      const headers = response.headers();
      assert(headers["content-security-policy"]?.includes("default-src 'none'"), "the page has no policy");
      assert(headers["x-frame-options"] === "DENY" && headers["x-content-type-options"] === "nosniff", "headers missing");
      assert(headers["cache-control"] === "no-store", `the page is cached: ${headers["cache-control"]}`);
      await visible(/Reach your computer from anywhere/).waitFor();
      await page.getByRole("button", { name: "Sign in" }).waitFor();
      await shot("01-sign-in", page, true);
      // A deep link of the app is the app's page too, and never one of the service's own routes.
      const deep = await page.request.get("/approvals/abc", { headers: { "sec-fetch-mode": "navigate", accept: "text/html" } });
      assert(deep.status() === 200 && (await deep.text()).includes('<div id="root">'), "a deep link is not the app");
      const device = await page.request.get("/device?user_code=ABCD1234");
      assert((await device.text()).includes("Approve Computer"), "the service's own approval page is shadowed");
      assert((await (await page.request.get("/health")).json() as Json)["service"] === "zerohead-connect", "/health is shadowed");
      assert((await (await page.request.get("/health/")).json() as Json)["service"] === "zerohead-connect", "/health/ is shadowed");
      assert((await (await page.request.get("/device/")).text()).includes("Approve Computer"), "/device/ is shadowed");
      // The installed app: a manifest with icons, and a service worker that never touches the service's own addresses.
      const manifest = (await (await page.request.get("/manifest.webmanifest")).json()) as { icons: Array<{ src: string }>; display: string };
      assert(manifest.display === "standalone" && manifest.icons.length >= 2, "the manifest is incomplete");
      for (const icon of manifest.icons) assert((await page.request.get(`/${icon.src}`)).status() === 200, `icon ${icon.src} is missing`);
      const worker = await (await page.request.get("/sw.js")).text();
      assert(!/\/v1|\/api\/|relay|navigateFallback|registerRoute\(.*(?:v1|api)/.test(worker), "the service worker names a route of the service");
      assert(!worker.includes("NavigationRoute"), "the service worker takes over page loads");
    });

    await check(`${viewport.name}: an account is created in the app`, async () => {
      await page.getByRole("tab", { name: "Create account" }).click();
      await shot("02-create-account", page, true);
      await page.getByLabel("Your name").fill(account.name);
      await page.getByLabel("Email", { exact: true }).fill(account.email);
      await page.getByLabel("Password").fill(account.password);
      await page.getByRole("button", { name: "Create account" }).last().click();
      await page.getByRole("heading", { name: "This device" }).waitFor();
      await shot("03-this-device", page, true);
      assert((await page.getByLabel("Device name").inputValue()).length > 3, "no default device name");
    });

    await check(`${viewport.name}: this browser is registered once, and the key is not readable by script`, async () => {
      await page.getByLabel("Device name").fill(`Interop ${viewport.name}`);
      await page.getByRole("button", { name: /Register this device/ }).click();
      await page.getByRole("heading", { name: "Your computers" }).waitFor();
      await visible(/No computer is linked/).waitFor();
      await shot("04-no-computer", page, true);
      const command = await page.getByLabel("Link command", { exact: true }).textContent();
      assert(command === `zerohead connect --url ${origin}`, `the link command is ${command}`);
      const keyState = await page.evaluate(async () => {
        const db = await new Promise<IDBDatabase>((resolve, reject) => {
          const open = indexedDB.open("zerohead-connect");
          open.onsuccess = () => resolve(open.result);
          open.onerror = () => reject(open.error);
        });
        const pair = await new Promise<{ privateKey: CryptoKey; publicKey: CryptoKey }>((resolve, reject) => {
          const get = db.transaction("device-key").objectStore("device-key").get("device");
          get.onsuccess = () => resolve(get.result);
          get.onerror = () => reject(get.error);
        });
        db.close();
        const exported = await crypto.subtle.exportKey("jwk", pair.privateKey).then(() => "exported", () => "refused");
        return { extractable: pair.privateKey.extractable, exported };
      });
      assert(!keyState.extractable && keyState.exported === "refused", `the device key is readable: ${JSON.stringify(keyState)}`);
      // The service keeps the session token away from a page's script: the session lookup the page
      // can make does not carry it.
      const lookup = await page.evaluate(async () => (await fetch("/api/auth/get-session", { credentials: "same-origin" })).json());
      assert(lookup?.user && lookup?.session && !("token" in lookup.session), `a script can read the session token: ${JSON.stringify(lookup?.session ?? null)}`);
      const stores = await page.evaluate(() => JSON.stringify({ ...localStorage }) + JSON.stringify({ ...sessionStorage }) + document.cookie);
      assert(!/session|token|zerohead\.device_token|better-auth/i.test(stores), `the session is somewhere a script can read: ${stores}`);
    });

    // ---- Link the real zerohead server ------------------------------------------------------
    /**
     * Approves a computer's code through the service's own page, `/device`, in the browser. In the
     * phone pass the browser already has the account's session; in the desktop pass a browser with
     * none signs in through the page's own form first.
     */
    const approveThroughPage = async (code: string, signInInThePage: boolean) => {
      let ctx = context;
      if (signInInThePage) {
        ctx = await browser.newContext({ viewport: { width: viewport.width, height: viewport.height }, baseURL: origin });
        cleanups.push(() => ctx.close());
        await ctx.exposeFunction("__reportViolation", (text: string) => {
          violationLog.push(text);
        });
        await ctx.addInitScript({ content: REPORT_VIOLATIONS });
        ctx.on("console", (message: any) => {
          if (message.type() === "error" || message.type() === "warning") problems.push(`console ${message.type()}: ${message.text()}`);
        });
      }
      const devicePage = await ctx.newPage();
      const response = await devicePage.goto(`/device?user_code=${encodeURIComponent(code)}`);
      const headers = response!.headers();
      assert(/script-src 'sha256-[A-Za-z0-9+/=]+'/.test(headers["content-security-policy"] ?? ""), "the page for approving a code has no policy with a hash");
      assert(headers["x-frame-options"] === "DENY" && headers["x-content-type-options"] === "nosniff", "the page for approving a code has no framing protection");
      if (signInInThePage) {
        await devicePage.getByLabel("Email", { exact: true }).fill(account.email);
        await devicePage.getByLabel("Password").fill(account.password);
        await shot("04b-device-page-signed-out", devicePage);
        await devicePage.getByRole("button", { name: "Sign in" }).click();
      }
      await devicePage.locator("#approve-btn").waitFor({ state: "visible", timeout: 30_000 });
      await shot("04c-device-page", devicePage);
      await devicePage.locator("#approve-btn").click();
      await devicePage.getByText("Approved. You can return to your computer now.").waitFor({ timeout: 30_000 });
      await shot("04d-device-page-approved", devicePage);
      await devicePage.close();
    };

    await check(`${viewport.name}: the computer is linked from the command line, approved on the service's own page, and the app opens it`, async () => {
      const linking = await deviceCode();
      await approveThroughPage(linking.code, viewport.name === "desktop");
      await linking.done();
      await until("the server to come online", 30_000, async () => (await zerohead("connect", "status")).includes("Relay: online"));
      await page.getByRole("button", { name: /Check again/ }).click();
      // The only computer, and it is online: opened without a tap.
      await page
        .locator('h1:has-text("Create your first company"), h2:has-text("Create your first company"), button[aria-label="Switch company"]')
        .first()
        .waitFor({ state: "attached", timeout: 30_000 });
      await shot("05-opened");
    });

    /** Creates a company through the app's own "New company" menu and dialog. */
    const createThroughDialog = async (name: string) => {
      await page.getByLabel("Switch company").filter({ visible: true }).first().click();
      await page.getByRole("menuitem", { name: "New company" }).click();
      await page.getByLabel("Company name").fill(name);
      await page.getByRole("button", { name: "Create company" }).click();
      await visible(name).waitFor({ timeout: 15_000 });
    };
    // The name the company switcher shows: the active company.
    let company = secret("COMPANY");
    await check(`${viewport.name}: a company is created through the channel and shown`, async () => {
      const first = await page.getByRole("heading", { name: "Create your first company" }).isVisible();
      if (first) {
        await shot("05-first-company");
        await page.getByLabel("Company name").fill(company);
        await page.getByRole("button", { name: "Create company" }).click();
        await visible(company).waitFor({ timeout: 15_000 });
      } else {
        // This computer already has a company from the other pass.
        await createThroughDialog(company);
      }
      await shot("06-tasks");
      assert(appearsOnTheWire(company) === null, `the company name reached the service in ${appearsOnTheWire(company)}`);
    });

    let liveTitle = "";
    await check(`${viewport.name}: an event another client caused on /ws arrives live`, async () => {
      const local = await localClient();
      try {
        const companies = (await local.call("companies.list"))["companies"] as Json[];
        const id = String(companies.find((c) => c["name"] === company)?.["id"]);
        const title = secret("TASK");
        liveTitle = title;
        // The app opens on Home; the task shows up on Tasks.
        await page.getByRole("link", { name: /^Tasks/ }).filter({ visible: true }).first().click();
        await page.getByLabel("New task").waitFor({ timeout: 15_000 });
        await local.call("tasks.create", { company_id: id, title });
        await visible(title).waitFor({ timeout: 15_000 });
        await shot("07-live-task");
        assert(appearsOnTheWire(title) === null, `a task title reached the service in ${appearsOnTheWire(title)}`);
      } finally {
        local.close();
      }
    });

    await check(`${viewport.name}: a request and an answer larger than one frame cross the relay`, async () => {
      // 1.3 MB in one comment: more than a channel message holds, so the request leaves the app in
      // two, the answer and the event come back in two each, and the page shows all of it.
      await visible(liveTitle).click();
      const marker = secret("BIG");
      const body = `${marker} ${"y".repeat(1_300_000)} END-${marker}`;
      await page.getByLabel("Write a comment on this task").fill(body);
      await page.getByRole("button", { name: "Send the comment" }).click();
      // The task has no run, so the comment joins what the owner asked, shown whole in the middle.
      await until("the large comment to be shown", 60_000, () =>
        page.evaluate((end: string) => document.body.innerText.includes(end), `END-${marker}`),
      );
      assert(appearsOnTheWire(marker) === null, `a large comment reached the service in ${appearsOnTheWire(marker)}`);
      await shot("07a-large-comment");
      await page.goBack();
      await visible(liveTitle).waitFor();
    });

    await check(`${viewport.name}: the app's menus and dialogs work under the policy`, async () => {
      const second = secret("COMPANY2");
      await createThroughDialog(second);
      await shot("07b-new-company-dialog-done");
      company = second;
    });

    await check(`${viewport.name}: every other screen of the app runs under the policy`, async () => {
      // Memory with a rendered Markdown page, the sheets of Agents and Projects, and the rest.
      await page.goto("/memory/new");
      await page.getByLabel("File name").fill("hosted-notes.md");
      await page.getByLabel("Markdown content").fill("# Hosted heading\n\nA **bold** line, a list:\n\n- one\n- two\n\n[a link](https://example.com)");
      await page.getByRole("button", { name: "Create page" }).click();
      await page.getByRole("heading", { name: "Hosted heading" }).first().waitFor({ timeout: 30_000 });
      await shot("07c-memory-page");
      for (const route of ["/memory", "/memory/search", "/memory/changes", "/memory/proposals", "/agents", "/runs", "/projects", "/activity", "/approvals", "/budgets", "/budgets/costs", "/usage"]) {
        await page.goto(route);
        await page.locator("h1").first().waitFor({ timeout: 30_000 });
      }
      await page.goto("/agents");
      await page.getByRole("button", { name: "New agent" }).first().click();
      await page.getByRole("dialog").waitFor();
      await shot("07d-new-agent-sheet");
      await page.keyboard.press("Escape");
      await page.getByRole("dialog").waitFor({ state: "hidden" });
      await page.goto("/projects");
      await page.getByRole("button", { name: "New project" }).first().click();
      await page.getByRole("dialog").waitFor();
      await page.keyboard.press("Escape");
      await page.getByRole("dialog").waitFor({ state: "hidden" });
      // The connectors screens, with their sheet for adding one (the presets come through the channel).
      await page.goto("/connectors");
      await page.locator("h1", { hasText: "Connectors" }).waitFor({ timeout: 30_000 });
      await shot("07e-connectors");
      await page.getByRole("button", { name: "Add connector" }).first().click();
      await page.getByRole("dialog").waitFor();
      await page.getByRole("dialog").getByText(/GitHub|Slack|Google/).first().waitFor({ timeout: 30_000 });
      await shot("07f-add-connector-sheet");
      await page.keyboard.press("Escape");
      await page.getByRole("dialog").waitFor({ state: "hidden" });
      const reported = await violations();
      assert(reported.length === 0, `the policy blocked: ${reported.join("; ")}`);
    });

    // ---- Remote access -----------------------------------------------------------------
    await check(`${viewport.name}: a phone watching a busy run: the session stays open, and the whole log arrives`, async () => {
      // The fake agent prints BUSY_LINES lines at BUSY_RATE a second. The run is opened in the
      // app while it prints; the page must show its end soon after the computer's own client saw
      // it, and the frames must stay well below the budget.
      const local = await localClient();
      try {
        const companies = (await local.call("companies.list"))["companies"] as Json[];
        const companyId = String(companies.find((c) => c["name"] === company)?.["id"]);
        assert(companyId !== "undefined", "the active company was not found");
        await local.call("events.subscribe", { company_id: companyId });
        const project = (await local.call("projects.create", { company_id: companyId, name: "Busy", path: tmp }))["project"] as Json;
        const agent = (await local.call("agents.create", {
          company_id: companyId,
          name: `Ada ${viewport.name}`,
          title: "Chatty",
          adapter: "claude_code",
          adapter_config: { command: fakeAgent },
        }))["agent"] as Json;
        await page.goto("/runs");
        await page.locator("h1", { hasText: "Runs" }).waitFor({ timeout: 30_000 });
        const framesBefore = proxy.frames.length;
        const connectsBefore = relayConnections();
        const closesBefore = proxy.closes.length;
        const title = secret("BUSY");
        await local.call("tasks.create", { company_id: companyId, title, project_id: project["id"], assignee_agent_id: agent["id"] });
        const link = page.locator('main a[href^="/runs/"]').first();
        await link.waitFor({ timeout: 60_000 });
        await link.click();
        await page.waitForURL(/\/runs\/[^/]+$/);
        const runId = new URL(page.url()).pathname.split("/").pop()!;
        // Stop is on the page only while the run is going. The raw log is opened by its link in
        // the page, so nothing is loaded again and the session is the same one.
        const openedWhileRunning = await page
          .getByRole("button", { name: "Stop", exact: true })
          .waitFor({ timeout: 5_000 })
          .then(() => true, () => false);
        assert(openedWhileRunning, "the run had already finished when the page was opened: it did not watch it print");
        await page.getByRole("link", { name: "Raw log" }).click();
        await page.getByRole("log").waitFor({ timeout: 30_000 });
        await shot("07g-busy-run-while-printing");
        // When the computer's own /ws client saw the run end, and when the page through the
        // relay showed it: the difference is how late the last line reached the phone.
        let ended = 0;
        const watchEnd = (async () => {
          while (!local.events.some((e) => e["event"] === "run.finished" && ((e["data"] as Json)["run"] as Json)["id"] === runId)) {
            await sleep(20);
          }
          ended = Date.now();
        })();
        await page.locator("main").getByText(/Finished \d\d:\d\d, after/).first().waitFor({ timeout: 120_000 });
        const finished = Date.now();
        await within(watchEnd, 30_000, "the /ws client to see the run end");
        const lateBy = finished - ended;
        // Every event of the run, as the computer's own /ws client saw them.
        await until("the /ws client to have seen the whole log", 30_000, () =>
          local.events.some((e) => e["event"] === "run.finished") || local.events.filter((e) => e["event"] === "run.event").length > BUSY_LINES,
        );
        const runEvents = local.events.filter((e) => e["event"] === "run.event" && (e["data"] as Json)["run_id"] === runId);
        const total = runEvents.length;
        assert(total >= BUSY_LINES, `only ${total} log events were produced`);
        // The page keeps the newest 2,000 events of a log by design (`MAX_RETAINED_RUN_LOG_ENTRIES`)
        // and draws the newest 300 lines of the raw log until it is asked for earlier ones. It must
        // hold every line the agent printed, with nothing missing inside them, ending at the last.
        const summary = page.getByText(/of \d+ lines/);
        await summary.first().waitFor({ timeout: 30_000 });
        const held = Number(/of (\d+) lines/.exec((await summary.first().textContent()) ?? "")?.[1]);
        assert(held >= Math.min(BUSY_LINES, 1_900), `the page holds ${held} lines, the computer sent ${total} events`);
        const seqs = runEvents.map((e) => Number(((e["data"] as Json)["entry"] as Json)["seq"]));
        assert(seqs.every((seq, i) => i === 0 || seq === seqs[i - 1]! + 1), "the events were not in order");
        for (let more = page.getByRole("button", { name: /earlier/ }); (await more.count()) > 0; ) await more.first().click();
        const lines = [...((await page.getByRole("log").innerText()).matchAll(/busy line (\d+)/g))].map((m) => Number(m[1]));
        assert(lines.length >= Math.min(BUSY_LINES, 1_900), `only ${lines.length} log lines are on the page`);
        assert(lines.every((n, i) => i === 0 || n === lines[i - 1]! + 1), "a line is missing inside what the page holds");
        assert(lines.at(-1) === BUSY_LINES - 1, `the last line on the page is ${lines.at(-1)}, not ${BUSY_LINES - 1}`);
        // The session was neither closed nor made again.
        assert(relayConnections() === connectsBefore, `the app connected again ${relayConnections() - connectsBefore} time(s) during the run`);
        const closed = proxy.closes.slice(closesBefore).filter((c) => c.socket === "device");
        assert(closed.length === 0, `a device socket was closed: ${JSON.stringify(closed)}`);
        assert((await page.getByTestId("connection-problem").count()) === 0, "the connection problem screen was shown");
        const frames = proxy.frames.slice(framesBefore).filter((f) => f.socket === "device" && f.direction === "from-service");
        const bytes = frames.reduce((sum, f) => sum + f.data.length, 0);
        console.log(`      busy run (${viewport.name}): ${total} events at ${BUSY_RATE} a second, ${frames.length} relay frames from the computer to this device (${Math.round(bytes / 1024)} KiB); the page showed the end ${lateBy} ms after the computer's own client saw it`);
        // The page shows the end within 2 s of the computer's own client (each event at most
        // about 50 ms late, plus the page's own rendering), and the stream took at most about
        // 20 frames a second: far below the 500 a 16-second window allows.
        assert(lateBy < 2_000, `the page showed the end of the run ${lateBy} ms late`);
        const seconds = BUSY_LINES / BUSY_RATE;
        assert(frames.length < seconds * 25 + 60, `${frames.length} frames for ${total} events in ${seconds} s: not gathered`);
        assert(frames.length < 400, `${frames.length} frames: too close to the budget of 500`);
        const reported = await violations();
        assert(reported.length === 0, `the policy blocked: ${reported.join("; ")}`);
        await shot("07h-busy-run-done");
      } finally {
        local.close();
      }
    });

    await check(`${viewport.name}: Remote access shows the link, the relay and this device`, async () => {
      await page.goto("/settings/devices");
      await page.getByTestId("remote-access").waitFor({ timeout: 30_000 });
      await page.getByTestId("relay-state").waitFor();
      assert((await page.getByTestId("relay-state").textContent()) === "Online", "the relay is not shown online");
      await visible(new RegExp(`Interop ${viewport.name}`)).waitFor();
      assert(await page.getByTestId("remote-access").getByText("This device").isVisible(), "this device is not marked");
      await page.getByTestId("remote-access").scrollIntoViewIfNeeded();
      await shot("08-remote-access");
    });

    await check(`${viewport.name}: a pass the computer will not take (one already used) is tried again with a fresh one, and the app gets in`, async () => {
      // The access-pass answer of the connection that is open now is played back for the next attempt.
      // The computer has used that pass (PROTOCOL.md §5.2 rule 14), so it closes the socket with
      // `4401 unauthorized`; the app must ask for a fresh pass and get in. No check is weakened.
      let lastPass: string | null = null;
      context.on("response", async (response: any) => {
        if (/\/access-pass$/.test(response.url()) && response.status() === 200) lastPass = await response.text().catch(() => null);
      });
      await page.goto("/settings/devices");
      await page.getByTestId("relay-state").waitFor({ timeout: 30_000 });
      await until("a pass to have been seen", 10_000, () => lastPass !== null);
      let armed = true;
      let handed = 0;
      await page.route("**/access-pass", async (route: any) => {
        if (armed) {
          armed = false;
          handed += 1;
          await route.fulfill({ status: 200, contentType: "application/json", headers: { "cache-control": "no-store" }, body: lastPass! });
        } else await route.continue();
      });
      const connectsBefore = relayConnections();
      const closesBefore = proxy.closes.length;
      await page.getByRole("button", { name: "Reconnect" }).first().click();
      await until("two attempts at the relay (the played-back pass, then a fresh one)", 30_000, () => relayConnections() >= connectsBefore + 2);
      await page.getByTestId("relay-state").waitFor();
      await page.getByText("Connected", { exact: true }).filter({ visible: true }).first().waitFor({ timeout: 30_000 });
      await sleep(1_500);
      assert(handed === 1, `the played-back pass was handed out ${handed} times`);
      assert(relayConnections() === connectsBefore + 2, `${relayConnections() - connectsBefore} attempts for one rejected pass`);
      const refused = proxy.closes.slice(closesBefore).filter((c) => c.socket === "device" && c.by === "service");
      assert(
        refused.some((c) => c.code === 4401 && c.reason === "unauthorized"),
        `the computer did not close the used pass with 4401 unauthorized: ${JSON.stringify(refused)}`,
      );
      assert(!refused.some((c) => c.reason === "device_refused"), "a used pass was reported as a refusal of the device");
      assert((await page.getByTestId("connection-problem").count()) === 0, "a connection problem screen was shown");
      await page.unroute("**/access-pass");
      await visible(company).waitFor({ timeout: 30_000 });
    });

    // ---- Notifications -----------------------------------------------------------------
    await check(`${viewport.name}: notifications are turned on, one arrives through the service, and a tap opens the right screen`, async () => {
      await page.goto("/settings/notifications");
      await page.getByTestId("notifications-state").waitFor();
      await until("the notifications card to settle", 20_000, async () => (await page.getByTestId("notifications-state").getAttribute("data-state")) !== "checking");
      const initial = await page.getByTestId("notifications-state").textContent();
      assert((await page.getByTestId("notifications-state").getAttribute("data-state")) === "off", `notifications state: ${initial}`);
      await page.getByRole("button", { name: "Turn on notifications" }).click();
      await page.getByTestId("notifications-state").and(page.locator('[data-state="on"]')).waitFor({ timeout: 20_000 });
      const registered = (await accountApi("GET", "/v1/devices"))["devices"] as Json[];
      assert(registered.length === 1, "the device is not registered");
      const before = pushes.length;
      await page.getByRole("button", { name: "Send a test" }).click();
      await until("the push to reach the stand-in push service", 20_000, () => pushes.length > before);
      const delivered = pushes.at(-1)!;
      assert(delivered.path === new URL(subscriptionKeys.endpoint).pathname, "the push went to another endpoint");
      const notice = ece
        .decrypt(delivered.body, { version: "aes128gcm", privateKey: subscription, authSecret: subscriptionKeys.auth })
        .toString();
      assert(JSON.parse(notice).notification.body === "Push is working.", `the push decrypted to ${notice}`);
      assert(appearsOnTheWire("Push is working.") === null && appearsOnTheWire(subscriptionKeys.p256dh) === null, "the service saw a notice or the keys");

      // The browser shows it: handed to the app's service worker as the push service would.
      const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
      const cdp = await context.newCDPSession(page);
      const registration = new Promise<string>((resolve) => {
        cdp.on("ServiceWorker.workerRegistrationUpdated", (event: { registrations: Array<{ registrationId: string; scopeURL: string }> }) => {
          const found = event.registrations.find((r) => r.scopeURL.startsWith(origin));
          if (found) resolve(found.registrationId);
        });
      });
      await cdp.send("ServiceWorker.enable");
      await cdp.send("ServiceWorker.deliverPushMessage", { origin, registrationId: await within(registration, 15_000, "the worker registration"), data: notice });
      void worker;
      await until("the notification to be shown", 15_000, async () =>
        page.evaluate(async () => (await (await navigator.serviceWorker.ready).getNotifications()).length > 0),
      );
      const shown = await page.evaluate(async () => (await (await navigator.serviceWorker.ready).getNotifications()).map((n: Notification) => `${n.title}|${n.body}`));
      assert(shown.some((entry: string) => entry.includes("Push is working.")), `shown: ${shown.join(", ")}`);

      // A tap focuses the app and sends it to the screen the notification names.
      await context.serviceWorkers()[0]!.evaluate(async () => {
        const windows = await (self as unknown as { clients: { matchAll(o: object): Promise<Array<{ postMessage(m: object): void }>> } }).clients.matchAll({ type: "window" });
        for (const client of windows) client.postMessage({ type: "zerohead:navigate", url: "/approvals" });
      });
      await page.waitForURL(/\/approvals$/);
      await page.getByRole("heading", { name: "Approvals" }).first().waitFor();
      await shot("09-approvals-after-tap");
      // A cold start from a tap: the new window opens the path directly.
      await page.goto("/approvals");
      await page.getByRole("heading", { name: "Approvals" }).first().waitFor({ timeout: 30_000 });
      await page.goto("/settings/notifications");
      await page.getByRole("button", { name: "Turn off" }).click();
      await page.getByTestId("notifications-state").and(page.locator('[data-state="off"]')).waitFor();
      const left = (await accountApi("GET", "/v1/devices"))["devices"] as Json[];
      assert(left.length === 1, "the device was lost");
      const cleared = await fetch(`${origin}/v1/push/vapid-public-key`);
      assert(cleared.ok, "the service is not answering");
      // Only the endpoint was ever at the service, and now nothing is.
      assert(
        !JSON.stringify(await accountApi("GET", "/v1/devices")).includes(subscriptionKeys.endpoint),
        "the device list shows an endpoint",
      );
    });

    // ---- The computer goes away and comes back ---------------------------------------------------
    await check(`${viewport.name}: when the computer goes offline the app says so, retries slowly, and comes back by itself`, async () => {
      await page.goto("/tasks");
      await visible(company).waitFor({ timeout: 30_000 });
      const before = relayConnections();
      await stopServe();
      // What was loaded stays on screen, under a banner that says why and offers a retry.
      await visible(/Your computer is offline/).waitFor({ timeout: 30_000 });
      await visible(/zerohead is not connected to Connect on that computer/).waitFor();
      await visible(company).waitFor();
      await shot("10-offline");
      await sleep(12_000);
      const during = relayConnections() - before;
      assert(during <= 4, `${during} connection attempts in 12 seconds while the computer is offline: a storm`);
      await startServe();
      await until("the link to come back", 30_000, async () => (await zerohead("connect", "status")).includes("Relay: online"));
      await visible(company).waitFor({ timeout: 90_000 });
    });

    await check(`${viewport.name}: revoking this device from its own Settings ends the session with the refused screen`, async () => {
      await page.goto("/settings/devices");
      const row = page.locator("li").filter({ hasText: `Interop ${viewport.name}` }).filter({ hasText: "This device" }).filter({ hasText: "Paired" });
      await row.getByRole("button", { name: /Revoke/ }).click();
      await row.getByText(/ends your own session/).waitFor();
      await row.getByRole("button", { name: /Confirm revoke/ }).click();
      await page.getByTestId("connection-problem").waitFor({ timeout: 30_000 });
      assert((await page.getByTestId("connection-problem").getAttribute("data-kind")) === "refused", "not shown as refused");
      // Never the pairing page of the app the computer serves.
      assert(!(await page.getByText(/Pair this device to connect/).isVisible()), "the pairing page was shown");
      assert((await page.getByLabel("Pairing code").count()) === 0, "a pairing form was shown");
      await shot("10b-revoked-itself");
      const deviceId = String((((await accountApi("GET", "/v1/devices"))["devices"] as Json[])[0] as Json)["id"]);
      await zerohead("connect", "allow", deviceId);
      await sleep(1_500);
      await page.getByRole("button", { name: /Try again/ }).click();
      await visible(company).waitFor({ timeout: 30_000 });
    });

    // ---- Refuse, and allow --------------------------------------------------------------------
    await check(`${viewport.name}: a device refused on the computer sees why, does not reconnect, and returns once allowed`, async () => {
      await page.goto("/tasks");
      await visible(company).waitFor({ timeout: 30_000 });
      const deviceId = String((((await accountApi("GET", "/v1/devices"))["devices"] as Json[])[0] as Json)["id"]);
      const before = relayConnections();
      await zerohead("connect", "refuse", deviceId);
      await page.getByTestId("connection-problem").waitFor({ timeout: 30_000 });
      assert((await page.getByTestId("connection-problem").getAttribute("data-kind")) === "refused", "not shown as refused");
      await visible(/refused by the computer/).waitFor();
      assert((await page.getByLabel("Allow command", { exact: true }).textContent()) === `zerohead connect allow ${deviceId}`, "wrong allow command");
      await shot("11-refused", page, true);
      await sleep(10_000);
      const during = relayConnections() - before;
      assert(during <= 1, `${during} connection attempts after a refusal`);
      await zerohead("connect", "allow", deviceId);
      await sleep(1_500);
      await page.getByRole("button", { name: /Try again/ }).click();
      await visible(company).waitFor({ timeout: 30_000 });
    });

    // ---- The plan: a second device does not fit ---------------------------------------------------
    await check(`${viewport.name}: the free plan's device limit is explained, and removing the other device frees it`, async () => {
      const second = await browser.newContext({ viewport: { width: viewport.width, height: viewport.height }, baseURL: origin });
      cleanups.push(() => second.close());
      const other = await second.newPage();
      await other.goto("/");
      await other.getByLabel("Email", { exact: true }).fill(account.email);
      await other.getByLabel("Password").fill(account.password);
      await other.getByRole("button", { name: "Sign in" }).last().click();
      await other.getByRole("heading", { name: "This device" }).waitFor();
      await other.getByLabel("Device name").fill("A second browser");
      await other.getByRole("button", { name: /Register this device/ }).click();
      await other.getByTestId("device-limit").waitFor();
      await shot("12-device-limit", other, true);
      await other.getByRole("button", { name: /Remove/ }).first().click();
      await other.getByRole("button", { name: "Remove it" }).click();
      // The device the first browser uses was removed: it says so, and does not try again.
      await page.getByTestId("connection-problem").waitFor({ timeout: 30_000 });
      assert((await page.getByTestId("connection-problem").getAttribute("data-kind")) === "device_removed", "not shown as removed");
      await shot("13-device-removed", page, true);
      await other.getByRole("button", { name: /Register this device again/ }).click();
      await other.getByRole("heading", { name: "Your computers" }).waitFor();
      await second.close();
      // Free the slot again, then register the first browser again.
      for (const device of (await accountApi("GET", "/v1/devices"))["devices"] as Json[]) {
        await accountApi("DELETE", `/v1/devices/${String(device["id"])}`);
      }
      await page.getByRole("button", { name: /Register this device again/ }).click();
      await page.getByRole("heading", { name: "This device" }).waitFor();
      await page.getByRole("button", { name: /Register this device/ }).click();
      await visible(company).waitFor({ timeout: 30_000 });
    });

    // ---- Sign out ------------------------------------------------------------------------------
    await check(`${viewport.name}: signing out ends the session; the device and its key stay`, async () => {
      await page.goto("/settings/devices");
      await page.getByRole("button", { name: "Sign out" }).first().waitFor({ timeout: 30_000 });
      await shot("14-settings-hosted");
      await page.getByRole("button", { name: "Sign out" }).first().click();
      await page.getByRole("button", { name: "Sign in" }).first().waitFor();
      assert((await page.request.get("/v1/me")).status() === 401, "the account session is still valid");
      const kept = await page.evaluate(() => JSON.stringify({ ...localStorage }));
      assert(!/zerohead\./.test(kept), `signing out left something in localStorage: ${kept}`);
      const devices = (await accountApi("GET", "/v1/devices"))["devices"] as Json[];
      assert(devices.length === 1, "the device was not kept");
      const keys = await page.evaluate(async () => {
        const open = indexedDB.open("zerohead-connect");
        const db = await new Promise<IDBDatabase>((resolve) => (open.onsuccess = () => resolve(open.result)));
        const count = await new Promise<number>((resolve) => {
          const request = db.transaction("device-key").objectStore("device-key").count();
          request.onsuccess = () => resolve(request.result);
        });
        db.close();
        return count;
      });
      assert(keys === 1, "the key was removed on sign out");
    });

    await check(`${viewport.name}: signing in again reuses the device; forgetting it removes the key, and registering again survives a reload`, async () => {
      /** The public half of the key this browser holds now, as the service writes it. */
      const storedPublicKey = () =>
        page.evaluate(async () => {
          const open = indexedDB.open("zerohead-connect");
          const db = await new Promise<IDBDatabase>((resolve) => (open.onsuccess = () => resolve(open.result)));
          const pair = await new Promise<{ publicKey: CryptoKey } | undefined>((resolve) => {
            const request = db.transaction("device-key").objectStore("device-key").get("device");
            request.onsuccess = () => resolve(request.result);
          });
          db.close();
          if (!pair) return null;
          const raw = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
          return btoa(String.fromCharCode(...raw)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
        });
      await page.getByLabel("Email", { exact: true }).fill(account.email);
      await page.getByLabel("Password").fill(account.password);
      await page.getByRole("button", { name: "Sign in" }).last().click();
      // The same device: no registration screen, and the only computer opens. Signing out forgot which
      // company was shown, so the first one is.
      const switcher = page.locator('button[aria-label="Switch company"]').filter({ visible: true }).first();
      await switcher.waitFor({ timeout: 30_000 });
      company = ((await switcher.textContent()) ?? "").trim();
      assert(company.length > 0, "no company is shown after signing in again");
      assert((await page.evaluate(() => localStorage.getItem("zerohead.active_company_id"))) !== null, "the active company is not remembered again");
      const before = ((await accountApi("GET", "/v1/devices"))["devices"] as Json[]) ?? [];
      assert(before.length === 1, "signing in registered another device");
      assert(before[0]!["public_key"] === (await storedPublicKey()), "the registered device is not this browser's key");

      await page.goto("/settings/devices");
      await page.getByRole("button", { name: /Forget this device…/ }).click();
      await page.getByRole("button", { name: "Forget this device", exact: true }).click();
      await page.locator("h1", { hasText: "This device" }).waitFor({ timeout: 30_000 });
      assert((((await accountApi("GET", "/v1/devices"))["devices"] as Json[]) ?? []).length === 0, "the registration was not removed");
      // The old key is gone; what is stored now is a new one, made for the next registration.
      const fresh = await storedPublicKey();
      assert(fresh !== null && fresh !== before[0]!["public_key"], "the old key was not removed");

      // The new key is what gets registered, and the browser still knows it after a reload (no plan limit against its own orphan).
      await page.getByLabel("Device name").fill(`Interop ${viewport.name} again`);
      await page.getByRole("button", { name: /Register this device/ }).click();
      await switcher.waitFor({ timeout: 30_000 });
      assert((await storedPublicKey()) === fresh, "registering changed the key");
      await page.reload();
      await switcher.waitFor({ timeout: 30_000 });
      assert(!(await page.getByTestId("device-limit").isVisible().catch(() => false)), "the plan's limit was hit by this browser's own registration");
      const registered = ((await accountApi("GET", "/v1/devices"))["devices"] as Json[]) ?? [];
      assert(registered.length === 1 && registered[0]!["name"] === `Interop ${viewport.name} again`, "the registration is not this browser's");
      assert(registered[0]!["public_key"] === fresh, "the registration is for a key this browser does not hold");
    });

    await check(`${viewport.name}: throughout, no console error, no policy violation, nothing from another address`, async () => {
      assert(problems.length === 0, `the browser reported:\n    ${problems.join("\n    ")}`);
      const reported = await violations();
      assert(reported.length === 0, `the policy blocked: ${reported.join("; ")}`);
      assert(foreignRequests.length === 0, `requests to other addresses: ${foreignRequests.join(", ")}`);
      assert(appResponses.length > 10, "too few responses were seen to conclude anything");
      for (const response of appResponses) {
        const hashed = new URL(response.url).pathname.startsWith("/assets/");
        assert(
          response.cache === (hashed ? "public, max-age=31536000, immutable" : "no-store"),
          `${response.url} is cached as ${response.cache}`,
        );
        assert(response.csp?.includes("default-src 'none'") && response.csp.includes("frame-ancestors 'none'"), `no policy on ${response.url}`);
        assert(response.nosniff === "nosniff" && response.referrer === "no-referrer" && response.frame === "DENY", `headers missing on ${response.url}`);
      }
    });

    await context.close();
    // The next pass links this computer to another account.
    await zerohead("disconnect");
    await sleep(1_500);
  }

  await check("nothing readable of the app's traffic reached the service", async () => {
    assert(proxy.frames.length > 40 && secrets.length > 5, "too little was recorded to conclude anything");
    for (const value of secrets) assert(appearsOnTheWire(value) === null, `${value} reached the service in ${appearsOnTheWire(value)}`);
    // The first frame on a device socket is the handshake, then only sequence-numbered ciphertext.
    for (const frame of proxy.frames.filter((f) => f.socket === "device" && f.binary)) {
      assert(frame.data[0] === 0x01 || frame.data.readUInt32BE(0) === 0, "an unexpected frame crossed a device socket");
    }
    assert(proxy.frames.every((f) => f.socket !== "device" || f.binary || ["ping", "pong"].includes(f.data.toString())), "a text frame crossed a device socket");
    assert(proxy.errors.length === 0, `the proxy could not forward: ${proxy.errors.join("; ")}`);
  });

  await check("everything stops, and the service is no longer listening", async () => {
    for (const step of cleanups.splice(1).reverse()) await step();
    const listening = await fetch(`http://127.0.0.1:${servicePort}/health`).then(() => true, () => false);
    assert(!listening, "something still answers on the service port");
    const zerohead = await fetch(`http://127.0.0.1:${zhPort}/api/health`).then(() => true, () => false);
    assert(!zerohead, "zerohead serve still answers");
    void log;
  });
}

main().catch((err: unknown) => {
  console.error(`\n${err instanceof Error ? err.message : String(err)}`);
  process.exitCode = 1;
});
