/**
 * The email stage of the end-to-end run: "Email me news about zerohead" (plan/18), in real
 * browsers, against the real `zerohead serve` and the service in the local Workers runtime, with
 * a stand-in for Resend on loopback.
 *
 *   pnpm --dir connect interop          (runs this after the pairing stage)
 *   pnpm --dir connect exec tsx scripts/interop-email.ts   (this stage alone)
 *
 * The owner signs up on the computer with the box ticked. One confirmation email reaches the
 * stand-in and no contact. The hosted app's Settings say the choice waits; the link from the
 * email opens a screen that confirms only when its button is pressed; then the contact is made.
 * Unticking removes it, and a signed unsubscribe from the stand-in unticks another account.
 *
 * Local only, not part of CI. Nothing is deployed, and the real Resend is never contacted: the
 * key, the webhook secret and the addresses are made up when this runs.
 */
/// <reference lib="dom" />
import { spawn, type ChildProcess } from "node:child_process";
import { createHmac, randomBytes, randomUUID } from "node:crypto";
import fs from "node:fs";
import { mkdtemp, rm } from "node:fs/promises";
import http from "node:http";
import { createRequire } from "node:module";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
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
const watched: Array<{ name: string; page: Page }> = [];
async function check(name: string, step: () => Promise<void>): Promise<void> {
  try {
    await step();
  } catch (err) {
    let seen = "";
    for (const { name: who, page } of watched) {
      const text = await page.evaluate(() => document.body.innerText.slice(0, 600)).catch(() => "");
      const buffer = await page.screenshot({}).catch(() => null);
      if (buffer) fs.writeFileSync(path.join(SCREENSHOT_DIRS[0]!, `FAILED-email-${who}.png`), buffer);
      seen += `\n  ${who} page text: ${String(text).replace(/\s+/g, " ")}`;
    }
    throw new Error(`FAILED: ${name}\n  ${err instanceof Error ? err.message : String(err)}${seen}`);
  }
  passed.push(name);
  console.log(`  ok  ${name}`);
}

/** One call the service made to the stand-in. */
interface ResendCall {
  method: string;
  path: string;
  authorization: string;
  userAgent: string;
  idempotencyKey: string;
  body: any;
}

/** Resend, as far as the service calls it: takes every call that carries the key, and keeps it. */
async function startResendStandIn(apiKey: string, cleanups: Array<() => Promise<void>>) {
  const calls: ResendCall[] = [];
  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => {
      const text = Buffer.concat(chunks).toString("utf8");
      let body: unknown = null;
      try {
        body = text ? JSON.parse(text) : null;
      } catch {
        body = text;
      }
      const authorization = String(req.headers["authorization"] ?? "");
      calls.push({
        method: req.method ?? "",
        path: req.url ?? "",
        authorization,
        userAgent: String(req.headers["user-agent"] ?? ""),
        idempotencyKey: String(req.headers["idempotency-key"] ?? ""),
        body,
      });
      const status = authorization !== `Bearer ${apiKey}` ? 401 : req.headers["user-agent"] ? 200 : 403;
      res.writeHead(status, { "content-type": "application/json" }).end(JSON.stringify({ id: randomUUID() }));
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  cleanups.push(() => new Promise<void>((resolve) => server.close(() => resolve())));
  server.unref();
  return { url: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, calls };
}

const LINK = /\/confirm-email#t=([A-Za-z0-9_-]{43})/;

async function main(): Promise<void> {
  const tmp = await mkdtemp(path.join(tmpdir(), "zerohead-connect-email-"));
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
  console.log(`\nemail stage: all ${passed.length} checks passed, everything stopped`);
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

  // Made up now, and gone with this run.
  const apiKey = ["made", "up", "key", randomUUID()].join("-");
  const webhookSecret = `whsec_${randomBytes(24).toString("base64")}`;
  const segmentId = randomUUID();
  const from = "zerohead <news@interop.test>";
  const resend = await startResendStandIn(apiKey, cleanups);

  console.log("starting the service in the local Workers runtime, with the stand-in as Resend");
  const { origin, proxy } = await startService(tmp, cleanups, [
    `RESEND_API_KEY=${apiKey}`,
    `RESEND_WEBHOOK_SECRET=${webhookSecret}`,
    `RESEND_FROM='${from}'`,
    `RESEND_SEGMENT_ID=${segmentId}`,
    `RESEND_API_URL=${resend.url}`,
  ]);

  const zhHome = path.join(tmp, "zerohead-home");
  const zhPort = await freePort();
  const zhEnv: NodeJS.ProcessEnv = { ...process.env, ZEROHEAD_COMPUTER_NAME: "Studio Mac", ZEROHEAD_CONNECT_URL: origin };
  const zhArgs = (...rest: string[]) => ["--home", zhHome, "--port", String(zhPort), ...rest];
  const zerohead = (...rest: string[]) => run(zhBin, zhArgs(...rest), { cwd: tmp, env: zhEnv });
  let serveLog = "";
  const serve: ChildProcess = spawn(zhBin, zhArgs("serve", "--web-dir", path.join(webDir, "dist"), "--tick-ms", "200"), {
    cwd: tmp,
    env: zhEnv,
    stdio: ["ignore", "pipe", "pipe"],
  });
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
  let addresses = 0;
  const speaksFor = () => ({ "cf-connecting-ip": `198.51.100.${(addresses += 1)}` });

  /** What the stand-in got about one address. */
  const emailsTo = (email: string) => resend.calls.filter((c) => c.method === "POST" && c.path === "/emails" && c.body?.to === email);
  const contactCalls = (email: string) =>
    resend.calls.filter((c) => (c.path === "/contacts" && c.body?.email === email) || c.path.startsWith(`/contacts/${email}`));

  for (const viewport of VIEWPORTS) await pass(viewport);
  await webhook();

  async function pass(viewport: (typeof VIEWPORTS)[number]) {
    console.log(`\n== ${viewport.name} ${viewport.width}x${viewport.height} ==`);
    const owner = { name: "Owner", email: `owner-${randomUUID()}@interop.test`, password: randomUUID() };
    const size = { width: viewport.width, height: viewport.height };
    /** One picture in each theme; the page is left dark. */
    const shot = async (page: Page, name: string) => {
      for (const theme of ["light", "dark"] as const) {
        await page.evaluate((t: string) => document.documentElement.setAttribute("data-theme", t), theme);
        await page.waitForTimeout(250);
        const buffer = await page.screenshot({ fullPage: false });
        for (const dir of SCREENSHOT_DIRS) fs.writeFileSync(path.join(dir, `email-${name}-${viewport.name}-${theme}.png`), buffer);
      }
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
          if (el.tagName === "INPUT" && parseFloat(getComputedStyle(el).fontSize) < 16) issues.push(`${label} text is under 16 px`);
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
    await computerPage.goto("/");
    const firstCompany = computerPage.getByLabel("Company name");
    if (await firstCompany.waitFor({ timeout: 5_000 }).then(() => true, () => false)) {
      await firstCompany.fill("Acme Robotics");
      await computerPage.getByRole("button", { name: "Create company" }).click();
    }
    await computerPage.getByRole("link", { name: /Home/ }).first().waitFor({ timeout: 30_000 });
    await computerPage.goto("/settings/devices");
    const card = computerPage.getByTestId("pair-device");
    const sentBefore = resend.calls.length;

    await check(`${viewport.name}: the computer's sign-up has the box, unticked, and a ticked sign-up links the computer`, async () => {
      await card.getByTestId("pair-account").waitFor({ timeout: 30_000 });
      const box = card.getByLabel("Email me news about zerohead");
      assert(!(await box.isChecked()), "the box starts ticked");
      await card.getByLabel("Your name").fill(owner.name);
      await card.getByLabel("Email", { exact: true }).fill(owner.email);
      await card.getByLabel("Password").fill(owner.password);
      // The box is the last thing in the form: the picture is of the form with the box in it.
      await box.scrollIntoViewIfNeeded();
      await shot(computerPage, "local-sign-up");
      await box.check();
      await shot(computerPage, "local-sign-up-ticked");
      await audit(computerPage, "the computer's sign-up");
      await card.getByRole("button", { name: /Create account and continue/ }).click();
      await card.getByRole("button", { name: "Pair a device" }).waitFor({ timeout: 30_000 });
      await card.getByText(/News by email is set in Settings at/).waitFor();
      await card.scrollIntoViewIfNeeded();
      await shot(computerPage, "local-line");
      await audit(computerPage, "the computer's linked card");
    });

    let link = "";
    await check(`${viewport.name}: one confirmation email goes out, with the key, and no contact is made yet`, async () => {
      await until("the confirmation email", 30_000, async () => emailsTo(owner.email).length > 0);
      await sleep(1_000);
      const emails = emailsTo(owner.email);
      assert(emails.length === 1, `expected one email, saw ${emails.length}`);
      const email = emails[0]!;
      assert(email.authorization === `Bearer ${apiKey}`, "the email call did not carry the key");
      assert(email.userAgent.length > 0 && email.idempotencyKey.startsWith("confirm-email/"), "the email call has no User-Agent or idempotency key");
      assert(email.body.from === from, `the email is from ${email.body.from}`);
      const found = LINK.exec(String(email.body.text));
      assert(found && String(email.body.text).includes(`${origin}/confirm-email#t=`), "the email has no link to this service");
      assert(String(email.body.html).includes(`${origin}/confirm-email#t=${found[1]}`), "the HTML part has another link");
      // Nothing a person typed is in the email.
      assert(!JSON.stringify([email.body.subject, email.body.text, email.body.html]).includes(owner.name + " "), "the email holds the typed name");
      link = `${origin}/confirm-email#t=${found[1]}`;
      const others = resend.calls.slice(sentBefore).filter((c) => c !== email);
      assert(others.length === 0, `other calls reached Resend: ${others.map((c) => `${c.method} ${c.path}`).join(", ")}`);
      // The token is nowhere in what the computer kept or logged.
      assert(!serveLog.includes(found[1]!), "the computer's log holds the link's token");
    });

    // --- The hosted app, in another browser ----------------------------------------------
    const hosted = await browser.newContext({ viewport: size, baseURL: origin, extraHTTPHeaders: speaksFor() });
    cleanups.push(() => hosted.close());
    const violations: string[] = [];
    await hosted.exposeFunction("__reportViolation", (text: string) => violations.push(text));
    await hosted.addInitScript({ content: `(() => { ${REPORT_VIOLATIONS} })();` });
    const problems: string[] = [];
    hosted.on("console", (message: any) => {
      if (message.type() === "error" || message.type() === "warning") problems.push(`console ${message.type()}: ${message.text()}`);
    });
    hosted.on("weberror", (error: any) => problems.push(`page error: ${error.error().message}`));
    const page: Page = await hosted.newPage();
    watched.push({ name: "hosted", page });
    const news = page.getByTestId("news-by-email");
    const newsBox = news.getByLabel("Email me news about zerohead");

    await check(`${viewport.name}: Create account on the service has the box, unticked`, async () => {
      await page.goto("/");
      await page.getByRole("tab", { name: "Create account" }).click();
      const box = page.getByLabel("Email me news about zerohead");
      await box.waitFor();
      assert(!(await box.isChecked()), "the box starts ticked");
      await box.scrollIntoViewIfNeeded();
      await shot(page, "hosted-create-account");
      await audit(page, "Create account");
    });

    await check(`${viewport.name}: Settings on the service say the choice waits for the email, and a second email is held off`, async () => {
      await page.getByRole("tab", { name: "Sign in" }).click();
      await page.getByLabel("Email", { exact: true }).fill(owner.email);
      await page.getByLabel("Password").fill(owner.password);
      await page.getByRole("button", { name: "Sign in" }).last().click();
      await page.getByRole("button", { name: /Register this device/ }).click({ timeout: 30_000 });
      await page.getByRole("link", { name: /Home/ }).first().waitFor({ timeout: 60_000 });
      await page.goto("/settings");
      await news.getByText("Check your email to confirm.").waitFor({ timeout: 60_000 });
      assert(await newsBox.isChecked(), "a waiting choice is not shown ticked");
      await news.scrollIntoViewIfNeeded();
      await shot(page, "hosted-settings-waiting");
      await audit(page, "Settings, waiting");
      // One email in five minutes for an account: the second is refused, in words, and not sent.
      await news.getByRole("button", { name: "Send it again" }).click();
      await news.getByText(/Too many confirmation emails/).waitFor({ timeout: 30_000 });
      assert(emailsTo(owner.email).length === 1, "a second email went out inside five minutes");
    });

    await check(`${viewport.name}: opening the link confirms nothing; pressing its button does, and then the contact is made`, async () => {
      const mark = proxy.requests.length;
      const confirm: Page = await hosted.newPage();
      watched.push({ name: "confirm", page: confirm });
      await confirm.goto(link);
      await confirm.getByRole("heading", { name: "Email me news about zerohead?" }).waitFor({ timeout: 30_000 });
      await confirm.waitForTimeout(1_000);
      assert((await confirm.evaluate(() => location.hash)) === "", "the token is still in the address");
      const asked = proxy.requests.slice(mark);
      assert(!asked.some((r) => r.path === "/v1/marketing/confirm"), "the link was confirmed by being opened");
      assert(!asked.some((r) => r.path.includes(link.split("#t=")[1]!)), "the token was sent in an address");
      assert(!asked.some((r) => r.path.startsWith("/api/auth/") || r.path.startsWith("/v1/")), "the screen asked about a session");
      assert(contactCalls(owner.email).length === 0, "a contact was made before the press");
      await shot(confirm, "confirm");
      await audit(confirm, "the confirmation screen");
      await confirm.getByRole("button", { name: "Yes, email me news" }).click();
      await confirm.getByText("Confirmed. We will email you news about zerohead.").waitFor({ timeout: 30_000 });
      await shot(confirm, "confirmed");
      await until("the contact at Resend", 30_000, async () => contactCalls(owner.email).length > 0);
      const made = contactCalls(owner.email)[0]!;
      assert(made.method === "POST" && made.path === "/contacts", `the first contact call is ${made.method} ${made.path}`);
      assert(made.body.unsubscribed === false && made.body.segments?.[0]?.id === segmentId, "the contact is not subscribed into the segment");
      assert(made.body.first_name === owner.name, "the contact has another name");
      await confirm.close();
      watched.pop();
      // The link works once: opened again, in a new tab, it changes nothing.
      const again: Page = await hosted.newPage();
      await again.goto(link);
      await again.getByRole("button", { name: "Yes, email me news" }).click();
      await again.getByText("This was already confirmed. Nothing changed.").waitFor({ timeout: 30_000 });
      await sleep(500);
      assert(contactCalls(owner.email).length === 1, "the used link reached Resend again");
      await again.close();
    });

    await check(`${viewport.name}: Settings show it on, and unticking removes the contact`, async () => {
      await page.reload();
      await newsBox.waitFor({ timeout: 60_000 });
      await until("the box to be ticked", 15_000, async () => newsBox.isChecked());
      assert((await news.getByText("Check your email to confirm.").count()) === 0, "a confirmed choice still says to check the email");
      await news.scrollIntoViewIfNeeded();
      await shot(page, "hosted-settings-on");
      // The box shows the choice the service holds, so it changes when the service has answered.
      await newsBox.click();
      await until("the box to be unticked", 30_000, async () => !(await newsBox.isChecked()));
      await until("the contact to be removed", 30_000, async () =>
        contactCalls(owner.email).some((c) => c.method === "DELETE" && c.path === `/contacts/${owner.email}`),
      );
      await shot(page, "hosted-settings-off");
      await audit(page, "Settings, off");
      // The browser notes the one refusal this pass asked for (the second email, held off).
      const unexpected = problems.filter((text) => !text.includes("status of 429"));
      assert(problems.length - unexpected.length <= 1 && unexpected.length === 0, `console problems: ${problems.join("; ")}`);
      assert(violations.length === 0, `Content-Security-Policy violations: ${violations.join("; ")}`);
    });

    // The computer unlinks, so the next pass starts as a computer that was never linked.
    await zerohead("disconnect");
    await until("the server to see the unlink", 30_000, async () =>
      (await zerohead("connect", "status")).toLowerCase().includes("not linked"),
    );
    await ownerContext.close();
    await hosted.close();
  }

  /** An unsubscribe at Resend, signed the way Svix signs, unticks the box; a wrong signature does nothing. */
  async function webhook() {
    console.log("\n== the webhook ==");
    watched.length = 0;
    const email = `reader-${randomUUID()}@interop.test`;
    // This runtime's fetch sends Fetch Metadata, as a browser does, so it gives the service's Origin.
    const harness = { "content-type": "application/json", "x-interop-harness": "1", origin };
    const signUp = await fetch(`${origin}/api/auth/sign-up/email`, {
      method: "POST",
      headers: { ...harness, ...speaksFor() },
      body: JSON.stringify({ name: "Reader", email, password: randomUUID(), marketing_opt_in: true }),
    });
    assert(signUp.status === 200, `the sign-up answered ${signUp.status}`);
    const session = { ...harness, authorization: `Bearer ${bearerFromCookie(signUp)}` };
    const choice = async () =>
      ((await (await fetch(`${origin}/v1/me/marketing`, { headers: session })).json()) as { marketing: { status: string } }).marketing.status;
    /** A webhook call as a server makes it: no Origin, no Fetch Metadata, only the signature. */
    const send = (id: string, body: string, secret: string) => {
      const timestamp = String(Math.floor(Date.now() / 1000));
      const key = Buffer.from(secret.replace(/^whsec_/, ""), "base64");
      const signature = createHmac("sha256", key).update(`${id}.${timestamp}.${body}`).digest("base64");
      return new Promise<{ status: number; body: any }>((resolve, reject) => {
        const request = http.request(
          `${origin}/webhooks/resend`,
          {
            method: "POST",
            headers: {
              "content-type": "application/json",
              "content-length": Buffer.byteLength(body),
              "x-interop-harness": "1",
              "svix-id": id,
              "svix-timestamp": timestamp,
              "svix-signature": `v1,${signature}`,
            },
          },
          (response) => {
            const chunks: Buffer[] = [];
            response.on("data", (chunk: Buffer) => chunks.push(chunk));
            response.on("end", () => {
              const text = Buffer.concat(chunks).toString("utf8");
              let parsed: unknown = null;
              try {
                parsed = JSON.parse(text);
              } catch {
                parsed = text;
              }
              resolve({ status: response.statusCode ?? 0, body: parsed });
            });
          },
        );
        request.once("error", reject);
        request.end(body);
      });
    };

    await check("the webhook: an account that confirmed is on, and has a contact", async () => {
      await until("the confirmation email", 30_000, async () => emailsTo(email).length > 0);
      const found = LINK.exec(String(emailsTo(email)[0]!.body.text));
      assert(found, "the email has no link");
      assert((await choice()) === "pending", "a ticked sign-up is not pending");
      const confirmed = await fetch(`${origin}/v1/marketing/confirm`, { method: "POST", headers: harness, body: JSON.stringify({ token: found[1] }) });
      assert(confirmed.status === 200, `confirm answered ${confirmed.status}`);
      assert((await choice()) === "on", "the confirmed choice is not on");
      await until("the contact at Resend", 30_000, async () => contactCalls(email).some((c) => c.method === "POST"));
    });

    const event = JSON.stringify({ type: "contact.updated", created_at: new Date(Date.now() + 1_000).toISOString(), data: { email, unsubscribed: true } });
    await check("the webhook: a wrongly signed unsubscribe is refused and changes nothing", async () => {
      const refused = await send(`msg_${randomUUID()}`, event, `whsec_${randomBytes(24).toString("base64")}`);
      assert(refused.status === 401, `a wrong signature answered ${refused.status}`);
      assert((await choice()) === "on", "a wrongly signed call changed the choice");
    });

    await check("the webhook: a signed unsubscribe unticks the box and removes the contact, once", async () => {
      const id = `msg_${randomUUID()}`;
      const taken = await send(id, event, webhookSecret);
      assert(taken.status === 200, `the signed call answered ${taken.status}`);
      assert((await choice()) === "off", "the unsubscribe did not turn the choice off");
      await until("the contact to be removed", 30_000, async () => contactCalls(email).some((c) => c.method === "DELETE"));
      const again = await send(id, event, webhookSecret);
      assert(again.status === 200 && again.body?.duplicate === true, "the same message was acted on twice");
    });

    await check("every call to Resend carried the key and a User-Agent", async () => {
      const bad = resend.calls.filter((c) => c.authorization !== `Bearer ${apiKey}` || !c.userAgent);
      assert(bad.length === 0, `${bad.length} calls came without them`);
    });
  }
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : err);
  process.exit(1);
});
