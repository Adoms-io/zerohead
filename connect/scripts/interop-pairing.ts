/**
 * The pairing stage of the end-to-end run: Pair a device, in a real browser, against the real
 * `zerohead serve` and the service in the local Workers runtime.
 *
 *   pnpm --dir connect interop          (runs this after the browser stage)
 *   pnpm --dir connect exec tsx scripts/interop-pairing.ts   (this stage alone)
 *
 * One browser is the owner's, on the computer: it opens Settings → Pair a device, signs up there
 * and reads a code. A second browser, with nothing of the owner's, opens the service, types the
 * code with no sign-in, and reaches the computer. The computer's screen then says who paired.
 * Then the device is refused, allowed and removed from the computer, and wrong codes are limited.
 *
 * Local only, not part of CI. Nothing is deployed and nothing outside this machine is contacted.
 */
/// <reference lib="dom" />
import { spawn, type ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import path from "node:path";
import {
  assert,
  connectDir,
  exited,
  freePort,
  repoRoot,
  run,
  sleep,
  startService,
  until,
  webDir,
} from "./interop-support.js";

/* eslint-disable @typescript-eslint/no-explicit-any */
type Page = any;
const { chromium } = createRequire(path.join(webDir, "package.json"))("@playwright/test") as {
  chromium: { launch(options: object): Promise<any> };
};

const VIEWPORTS = [
  { name: "phone", width: 360, height: 740 },
  { name: "desktop", width: 1280, height: 800 },
] as const;

const SCREENSHOT_DIRS = [
  path.join(connectDir, "interop-screenshots"),
  ...(process.env["ZEROHEAD_E2E_SCREENSHOT_COPY_DIR"] ? [process.env["ZEROHEAD_E2E_SCREENSHOT_COPY_DIR"]] : []),
];

const REPORT_VIOLATIONS = `
  document.addEventListener("securitypolicyviolation", (event) => {
    window.__reportViolation(location.pathname + ": " + event.violatedDirective + " blocked " + (event.blockedURI || "inline"));
  });
`;

const passed: string[] = [];
/** The pages to photograph and read when a check fails: what the browsers showed is the best clue. */
const watched: Array<{ name: string; page: Page }> = [];
async function check(name: string, step: () => Promise<void>): Promise<void> {
  try {
    await step();
  } catch (err) {
    let seen = "";
    for (const { name: who, page } of watched) {
      const text = await page
        .evaluate(() => (document.querySelector("[data-testid=pair-device]") as HTMLElement | null)?.innerText ?? document.body.innerText.slice(0, 500))
        .catch(() => "");
      const buffer = await page.screenshot({}).catch(() => null);
      if (buffer) for (const dir of SCREENSHOT_DIRS) fs.writeFileSync(path.join(dir, `FAILED-pair-${who}.png`), buffer);
      seen += `\n  ${who} page text: ${String(text).replace(/\s+/g, " ")}`;
    }
    throw new Error(`FAILED: ${name}\n  ${err instanceof Error ? err.message : String(err)}${seen}`);
  }
  passed.push(name);
  console.log(`  ok  ${name}`);
}

async function main(): Promise<void> {
  const tmp = await mkdtemp(path.join(tmpdir(), "zerohead-connect-pairing-"));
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
  console.log(`\npairing stage: all ${passed.length} checks passed, everything stopped`);
}

async function scenario(tmp: string, cleanups: Array<() => Promise<void>>): Promise<void> {
  console.log("building zerohead (crates/cli) and the apps (web/)");
  const artifacts = await run("cargo", ["build", "-p", "zerohead", "--message-format=json"], {
    cwd: repoRoot,
    env: { CARGO_BUILD_JOBS: "4", ...process.env },
  });
  const zhBin = artifacts
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { target?: { name?: string; kind?: string[] }; executable?: string })
    .find((m) => m.target?.name === "zerohead" && m.target.kind?.includes("bin") && m.executable)?.executable;
  assert(zhBin, "cargo did not report the zerohead executable");
  await run("pnpm", ["--dir", webDir, "build"], { cwd: repoRoot });
  await run("pnpm", ["--dir", webDir, "build:hosted"], { cwd: repoRoot });

  console.log("starting the service in the local Workers runtime");
  const { origin, proxy } = await startService(tmp, cleanups);

  // The computer: its own folder and port, never the owner's. It is offered the local service as
  // the Connect service to sign in to, and starts unlinked.
  const zhHome = path.join(tmp, "zerohead-home");
  const zhPort = await freePort();
  const zhEnv: NodeJS.ProcessEnv = {
    ...process.env,
    ZEROHEAD_COMPUTER_NAME: "Studio Mac",
    ZEROHEAD_CONNECT_URL: origin,
  };
  const zhArgs = (...rest: string[]) => ["--home", zhHome, "--port", String(zhPort), ...rest];
  const zerohead = (...rest: string[]) => run(zhBin, zhArgs(...rest), { cwd: tmp, env: zhEnv });
  let serveLog = "";
  const serve: ChildProcess = spawn(
    zhBin,
    zhArgs("serve", "--web-dir", path.join(webDir, "dist"), "--tick-ms", "200"),
    { cwd: tmp, env: zhEnv, stdio: ["ignore", "pipe", "pipe"] },
  );
  serve.stdout!.on("data", (chunk: Buffer) => (serveLog += chunk));
  serve.stderr!.on("data", (chunk: Buffer) => (serveLog += chunk));
  cleanups.push(async () => {
    if (serve.exitCode === null && serve.signalCode === null) {
      serve.kill("SIGINT");
      await Promise.race([exited(serve), sleep(15_000)]);
      serve.kill("SIGKILL");
    }
    await exited(serve);
  });
  await until("zerohead serve to start", 60_000, async () => {
    assert(serve.exitCode === null, `zerohead serve exited early\n${serveLog}`);
    return fetch(`http://127.0.0.1:${zhPort}/api/health`).then((r) => r.ok, () => false);
  });
  const local = `http://127.0.0.1:${zhPort}`;

  // The owner's own browser on the computer is a paired device of the local app.
  const pairCode = /Pairing code:\s*([A-Z0-9-]+)/.exec(await zerohead("pair"))?.[1];
  assert(pairCode, "zerohead pair printed no code");
  const { token } = (await (
    await fetch(`${local}/api/pair`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ code: pairCode, device_name: "owner's browser" }),
    })
  ).json()) as { token: string };

  const browser = await chromium.launch({ headless: true, channel: "chromium" });
  cleanups.push(() => browser.close());

  // The service limits wrong codes per address, and a browser here is always 127.0.0.1. Each
  // browser says which address it speaks for the way the platform's edge does (`CF-Connecting-IP`),
  // so what one browser guesses does not hold up another.
  let addresses = 0;
  const speaksFor = () => ({ "cf-connecting-ip": `198.51.100.${(addresses += 1)}` });

  for (const viewport of VIEWPORTS) {
    await pass(viewport);
  }

  async function pass(viewport: (typeof VIEWPORTS)[number]) {
    console.log(`\n== ${viewport.name} ${viewport.width}x${viewport.height} ==`);
    const owner = { name: "Owner", email: `owner-${randomUUID()}@interop.test`, password: randomUUID() };
    const size = { width: viewport.width, height: viewport.height };
    const shot = async (page: Page, name: string) => {
      await page.waitForTimeout(250);
      const buffer = await page.screenshot({ fullPage: false });
      for (const dir of SCREENSHOT_DIRS) fs.writeFileSync(path.join(dir, `pair-code-${viewport.name}-${name}.png`), buffer);
    };
    /** Nothing sideways, fields at 16 px, and on a phone every control at least 44 px tall. */
    const audit = async (page: Page, name: string) => {
      const found = await page.evaluate((isPhone: boolean) => {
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
    };

    // --- The owner's browser, on the computer --------------------------------------------
    const ownerContext = await browser.newContext({ viewport: size, baseURL: local });
    cleanups.push(() => ownerContext.close());
    await ownerContext.addInitScript({
      content: `window.localStorage.setItem("zerohead.device_token", ${JSON.stringify(token)});`,
    });
    const computerPage: Page = await ownerContext.newPage();
    watched.length = 0;
    watched.push({ name: "computer", page: computerPage });
    // A new install asks for a first company before anything else.
    await computerPage.goto("/");
    const firstCompany = computerPage.getByLabel("Company name");
    if (await firstCompany.waitFor({ timeout: 5_000 }).then(() => true, () => false)) {
      await firstCompany.fill("Acme Robotics");
      await computerPage.getByRole("button", { name: "Create company" }).click();
    }
    await computerPage.getByRole("link", { name: /Home/ }).first().waitFor({ timeout: 30_000 });
    await computerPage.goto("/settings/devices");
    const card = computerPage.getByTestId("pair-device");

    let code = "";
    await check(`${viewport.name}: Pair a device on the computer asks to sign up first, then shows a code`, async () => {
      await card.getByTestId("pair-account").waitFor({ timeout: 30_000 });
      await shot(computerPage, "computer-sign-up");
      await audit(computerPage, "the computer's sign-up");
      await card.getByLabel("Your name").fill(owner.name);
      await card.getByLabel("Email", { exact: true }).fill(owner.email);
      await card.getByLabel("Password").fill(owner.password);
      await card.getByRole("button", { name: /Create account and continue/ }).click();
      await card.getByRole("button", { name: "Pair a device" }).waitFor({ timeout: 30_000 });
      // The password is not on the page any more, nor in what the browser keeps.
      assert(!(await computerPage.evaluate(() => document.body.innerText)).includes(owner.password), "the password is still on the page");
      assert(
        !(await computerPage.evaluate(() => JSON.stringify([Object.entries(localStorage), Object.entries(sessionStorage)]))).includes(owner.password),
        "the password was stored by the page",
      );
      await card.getByRole("button", { name: "Pair a device" }).click();
      const shown = card.getByTestId("pair-code-value");
      await shown.waitFor({ timeout: 30_000 });
      code = (await shown.innerText()).trim();
      assert(/^[A-Z2-9]{5}-[A-Z2-9]{5}$/.test(code), `the code looks wrong: ${code}`);
      await shot(computerPage, "computer-code");
      await audit(computerPage, "the computer's code");
    });

    await check(`${viewport.name}: the password reached the service once, from the server, and the link file does not hold it`, async () => {
      const signUps = proxy.requests.filter((r) => r.path === "/api/auth/sign-up/email" && r.requestBody.includes(Buffer.from(owner.password)));
      assert(signUps.length === 1, `expected one sign-up with the password, saw ${signUps.length}`);
      assert(signUps[0]!.status === 200, `the sign-up answered ${signUps[0]!.status}`);
      assert(!signUps[0]!.requestHeaders.includes("origin"), "the server's sign-up carried an Origin header");
      const linkFile = fs.readFileSync(path.join(zhHome, "connect-link.json"), "utf8");
      assert(!linkFile.includes(owner.password), "the link file holds the password");
      assert(!serveLog.includes(owner.password), "the server's log holds the password");
      assert(!(await zerohead("connect", "status")).includes(owner.password), "connect status shows the password");
    });

    // --- The other device: nothing of the owner's ----------------------------------------
    const deviceContext = await browser.newContext({ viewport: size, baseURL: origin, extraHTTPHeaders: speaksFor() });
    cleanups.push(() => deviceContext.close());
    const violations: string[] = [];
    await deviceContext.exposeFunction("__reportViolation", (text: string) => violations.push(text));
    await deviceContext.addInitScript({ content: `(() => { ${REPORT_VIOLATIONS} })();` });
    const problems: string[] = [];
    deviceContext.on("console", (message: any) => {
      if (message.type() === "error" || message.type() === "warning") problems.push(`console ${message.type()}: ${message.text()}`);
    });
    deviceContext.on("weberror", (error: any) => problems.push(`page error: ${error.error().message}`));
    const devicePage: Page = await deviceContext.newPage();
    watched.push({ name: "device", page: devicePage });
    const mark = proxy.requests.length;

    await check(`${viewport.name}: the service asks for a pairing code first, with sign-in below it`, async () => {
      await devicePage.goto("/");
      await devicePage.getByRole("heading", { name: "Enter your pairing code" }).waitFor({ timeout: 30_000 });
      assert((await devicePage.getByRole("button", { name: "Sign in" }).count()) > 0, "no sign-in below the code");
      await shot(devicePage, "device-enter-code");
      await audit(devicePage, "the code entry");
    });

    await check(`${viewport.name}: entering the code, with no sign-in, opens the computer`, async () => {
      // Typed the way a person would: lower case, no hyphen.
      await devicePage.getByLabel("Pairing code").fill(code.replace("-", "").toLowerCase());
      await devicePage.getByLabel("Name of this device").fill("Chrome on Mac");
      await devicePage.getByRole("button", { name: "Pair this device" }).click();
      // The computer's own app, through the encrypted relay: its shell, with the Settings link.
      await devicePage.getByRole("link", { name: /Home/ }).first().waitFor({ timeout: 60_000 });
      await shot(devicePage, "device-opened");
      await audit(devicePage, "the opened computer");
      const mine = proxy.requests.slice(mark).filter((r) => r.path.startsWith("/api/auth/") && r.path !== "/api/auth/get-session");
      assert(mine.length === 0, `the device used the account routes: ${mine.map((r) => r.path).join(", ")}`);
      const redeems = proxy.requests.slice(mark).filter((r) => r.path === "/v1/pairing/redeem");
      assert(redeems.length === 1 && redeems[0]!.status === 201, "the device did not redeem the code once");
      assert(!redeems[0]!.responseBody.toString().includes("zhd_"), "the browser was handed its credential in the body");
      const cookies = await deviceContext.cookies();
      const credentialCookie = cookies.find((c: any) => c.name === "zh_device" || c.name === "__Host-zh_device");
      assert(credentialCookie?.httpOnly === true && credentialCookie.sameSite === "Strict", "the device cookie is not HttpOnly and SameSite=Strict");
      assert(
        !(await devicePage.evaluate(() => JSON.stringify([document.cookie, Object.entries(localStorage), Object.entries(sessionStorage)]))).includes("zhd_"),
        "the credential is readable by the page",
      );
    });

    await check(`${viewport.name}: the computer says who paired and that it connected, and lists it in Remote access`, async () => {
      const done = card.getByTestId("pair-done");
      await done.waitFor({ timeout: 30_000 });
      await until("the computer to show the device connected", 30_000, async () =>
        ((await done.innerText()) ?? "").includes("connected now"),
      );
      const text = await done.innerText();
      assert(text.includes("Paired: Chrome on Mac"), `the computer says: ${text}`);
      assert(!(await computerPage.evaluate(() => document.body.innerText)).includes(code), "the code is still on the computer's screen");
      await shot(computerPage, "computer-paired");
      await audit(computerPage, "the computer's paired screen");
      await computerPage.getByTestId("remote-access").getByText("Chrome on Mac").waitFor();
    });

    await check(`${viewport.name}: the device comes back later with no code, and its Settings say it is paired`, async () => {
      await devicePage.reload();
      await devicePage.getByRole("link", { name: /Home/ }).first().waitFor({ timeout: 60_000 });
      await devicePage.goto("/settings/devices");
      await devicePage.getByText(/Paired with a code/).first().waitFor({ timeout: 30_000 });
      await devicePage.getByRole("button", { name: /Forget this device/ }).waitFor();
      await shot(devicePage, "device-settings");
      assert(
        !(await devicePage.getByText("Choose another computer").count()) && !(await devicePage.getByText("Sign out", { exact: true }).count()),
        "a paired device is offered account actions",
      );
      assert(problems.length === 0, `console problems: ${problems.join("; ")}`);
      assert(violations.length === 0, `Content-Security-Policy violations: ${violations.join("; ")}`);
    });

    await check(`${viewport.name}: a code works once, and a new one needs the computer`, async () => {
      const again = await fetch(`${origin}/v1/pairing/redeem`, {
        method: "POST",
        headers: { "content-type": "application/json", "x-interop-harness": "1", "cf-connecting-ip": "198.51.100.7" },
        body: JSON.stringify({ code, name: "second", public_key: "A".repeat(87) }),
      });
      assert(again.status === 400 || again.status === 429, `the used code answered ${again.status}`);
    });

    await check(`${viewport.name}: a refused device stays out, and comes back when allowed`, async () => {
      const row = computerPage.getByTestId("remote-access").locator("li", { hasText: "Chrome on Mac" });
      await row.getByRole("button", { name: "Refuse" }).click();
      await devicePage.getByText(/refused by the computer/).first().waitFor({ timeout: 30_000 });
      await devicePage.reload();
      await devicePage.getByText(/refused by the computer/).first().waitFor({ timeout: 30_000 });
      await shot(devicePage, "device-refused");
      await row.getByRole("button", { name: "Allow" }).click();
      await devicePage.reload();
      await devicePage.getByRole("link", { name: /Home/ }).first().waitFor({ timeout: 60_000 });
    });

    await check(`${viewport.name}: removing the device on the computer ends it, and it has to pair again`, async () => {
      const row = computerPage.getByTestId("remote-access").locator("li", { hasText: "Chrome on Mac" });
      await row.getByRole("button", { name: /^Remove$/ }).click();
      await row.getByRole("button", { name: "Remove for good" }).click();
      await computerPage.getByTestId("remote-access").getByText("Chrome on Mac").waitFor({ state: "detached", timeout: 30_000 });
      await devicePage.reload();
      await devicePage.getByRole("heading", { name: "Enter your pairing code" }).waitFor({ timeout: 60_000 });
    });

    await check(`${viewport.name}: wrong codes are told in words, and too many are held off`, async () => {
      const guesser = await browser.newContext({ viewport: size, baseURL: origin, extraHTTPHeaders: speaksFor() });
      cleanups.push(() => guesser.close());
      const page: Page = await guesser.newPage();
      await page.goto("/");
      await page.getByLabel("Pairing code").fill("ABCDE-FGHJK");
      await page.getByRole("button", { name: "Pair this device" }).click();
      await page.getByText(/not right, or it ran out/).waitFor({ timeout: 30_000 });
      await shot(page, "device-wrong-code");
      // Ten wrong ones from one address and the next is held off, a right code included.
      for (let i = 0; i < 12; i++) {
        await page.getByRole("button", { name: "Pair this device" }).click();
        if ((await page.getByText(/Too many wrong codes/).count()) > 0) break;
        await page.waitForTimeout(150);
      }
      await page.getByText(/Too many wrong codes/).waitFor({ timeout: 30_000 });
      await guesser.close();
    });

    // The computer unlinks, so the next pass starts as a computer that was never linked.
    await zerohead("disconnect");
    await until("the server to see the unlink", 30_000, async () =>
      (await zerohead("connect", "status")).toLowerCase().includes("not linked"),
    );
    await ownerContext.close();
    await deviceContext.close();
  }
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : err);
  process.exit(1);
});
