/**
 * The end-to-end run: the real service in the local Workers runtime, the real
 * Rust client (`crates/link`), and the device library (`connect/device`),
 * talking over loopback through a recording proxy.
 *
 *   pnpm --dir connect interop
 *
 * Local only, not part of CI. Nothing is deployed and nothing outside this
 * machine is contacted. See connect/README.md for what it proves.
 */
import { spawn, type ChildProcess } from "node:child_process";
import { createECDH, randomBytes, randomUUID } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import http from "node:http";
import { createRequire } from "node:module";
import net, { type AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import ece from "http_ece";
import { base64UrlDecode, base64UrlEncode, utf8Decode, utf8Encode } from "../device/bytes.js";
import {
  DeviceClient,
  DeviceClosed,
  DeviceRequestError,
  MAX_PLAINTEXT_BYTES,
  MemoryKeyStore,
  MemoryPinStore,
  type AccessPass,
  type DeviceChannel,
  type WebSocketLike,
} from "../device/index.js";
import { signAccessPass } from "../src/crypto/access-pass.js";
import { HARNESS_HEADER, RecordingProxy, type HttpRecord } from "./interop-proxy.js";

type Json = Record<string, unknown>;

const connectDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(connectDir, "..");
const wranglerBin = path.join(
  path.dirname(createRequire(import.meta.url).resolve("wrangler/package.json")),
  "bin",
  "wrangler.js",
);
const HARNESS = { [HARNESS_HEADER]: "1" };

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

function assert(condition: unknown, message: string): asserts condition {
  if (!condition) throw new Error(message);
}

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

function within<T>(promise: Promise<T>, ms: number, what: string): Promise<T> {
  let timer: NodeJS.Timeout;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(`timed out after ${ms} ms waiting for ${what}`)), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

async function expect(promise: Promise<unknown>, kind: new (...args: never[]) => Error, what: string) {
  const outcome = await promise.then(
    () => null,
    (err: unknown) => err,
  );
  assert(outcome instanceof kind, `${what}: expected ${kind.name}, got ${String(outcome)}`);
}

/** Set once the proxy exists: what to print when a check fails. */
let diagnostics: () => string[] = () => [];

const passed: string[] = [];
async function check(name: string, run: () => Promise<void>): Promise<void> {
  try {
    await run();
  } catch (err) {
    throw new Error(`FAILED: ${name}\n  ${err instanceof Error ? err.message : String(err)}`);
  }
  passed.push(name);
  console.log(`  ok  ${name}`);
}

async function freePort(): Promise<number> {
  const probe = net.createServer();
  await new Promise<void>((resolve) => probe.listen(0, "127.0.0.1", resolve));
  const { port } = probe.address() as AddressInfo;
  await new Promise((resolve) => probe.close(resolve));
  return port;
}

/** Runs a command to completion and returns its stdout; throws with its output on failure. */
function run(command: string, args: string[], options: { cwd: string; env?: NodeJS.ProcessEnv }) {
  return new Promise<string>((resolve, reject) => {
    const child = spawn(command, args, { ...options, stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: Buffer) => (stdout += chunk));
    child.stderr.on("data", (chunk: Buffer) => (stderr += chunk));
    child.on("error", reject);
    child.on("exit", (code) => {
      if (code === 0) resolve(stdout);
      else reject(new Error(`${command} ${args.join(" ")} exited ${code}\n${stderr || stdout}`));
    });
  });
}

function exited(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return Promise.resolve();
  return new Promise((resolve) => child.once("exit", () => resolve()));
}

async function es256PrivateJwk(kid?: string): Promise<string> {
  const pair = (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  const jwk = (await crypto.subtle.exportKey("jwk", pair.privateKey)) as JsonWebKey;
  return JSON.stringify({
    kty: "EC",
    crv: "P-256",
    ...(kid ? { alg: "ES256", use: "sig", kid } : {}),
    x: jwk.x,
    y: jwk.y,
    d: jwk.d,
  });
}

async function throwawayPublicKey(): Promise<string> {
  const pair = (await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, [
    "deriveBits",
  ])) as CryptoKeyPair;
  return base64UrlEncode(new Uint8Array((await crypto.subtle.exportKey("raw", pair.publicKey)) as ArrayBuffer));
}

/** `fetch` for the run's own requests: marked so the proxy does not count them as the computer's. */
const harnessFetch = ((input: string, init: RequestInit = {}) =>
  fetch(input, {
    ...init,
    headers: { ...(init.headers as Record<string, string>), ...HARNESS },
  })) as typeof fetch;

async function api(
  origin: string,
  method: string,
  route: string,
  options: { token?: string; body?: unknown; headers?: Record<string, string> } = {},
): Promise<{ status: number; body: Json; cookieToken: string | null }> {
  const response = await harnessFetch(`${origin}${route}`, {
    method,
    headers: {
      ...(options.token ? { authorization: `Bearer ${options.token}` } : {}),
      ...(options.body === undefined ? {} : { "content-type": "application/json" }),
      ...options.headers,
    },
    ...(options.body === undefined ? {} : { body: JSON.stringify(options.body) }),
  });
  const text = await response.text();
  let body: Json = {};
  try {
    body = text ? (JSON.parse(text) as Json) : {};
  } catch {
    body = { raw: text };
  }
  const cookie = /session_token=([^;]+)/.exec(response.headers.getSetCookie().join("|"));
  return { status: response.status, body, cookieToken: cookie ? decodeURIComponent(cookie[1]!) : null };
}

function errorOf(body: Json): { code?: string; details?: Json } {
  return (body["error"] ?? {}) as { code?: string; details?: Json };
}

/** A standard WebSocket that carries the bearer token, as a non-browser client does. */
function nodeWebSocket(token: string): (url: string) => WebSocketLike {
  const WithHeaders = WebSocket as unknown as new (url: string, init: object) => WebSocketLike;
  return (url) => new WithHeaders(url, { headers: { authorization: `Bearer ${token}`, ...HARNESS } });
}

// ---------------------------------------------------------------------------
// The computer: the Rust example, driven over stdin and stdout
// ---------------------------------------------------------------------------

class Computer {
  readonly events: Json[] = [];
  private readonly consumed = new Set<Json>();
  private readonly listeners = new Set<() => void>();
  private stderr = "";
  readonly child: ChildProcess;

  constructor(binary: string, origin: string) {
    this.child = spawn(binary, [origin], { stdio: ["pipe", "pipe", "pipe"] });
    this.child.stderr!.on("data", (chunk: Buffer) => (this.stderr += chunk));
    createInterface({ input: this.child.stdout! }).on("line", (line) => {
      this.events.push(JSON.parse(line) as Json);
      for (const listener of this.listeners) listener();
    });
    this.child.once("exit", () => {
      for (const listener of this.listeners) listener();
    });
  }

  /** The oldest not-yet-consumed event with this name (and matching `where`). */
  async next(name: string, where: (event: Json) => boolean = () => true, ms = 30_000): Promise<Json> {
    const find = (): Json | undefined => {
      for (const event of this.events) {
        if (event["event"] === "error") throw new Error(`computer failed: ${String(event["error"])}`);
        if (event["event"] === name && !this.consumed.has(event) && where(event)) {
          this.consumed.add(event);
          return event;
        }
      }
      if (this.child.exitCode !== null) {
        throw new Error(`computer exited (${this.child.exitCode}) before "${name}"\n${this.stderr}`);
      }
      return undefined;
    };
    const waiting = new Promise<Json>((resolve, reject) => {
      const poll = () => {
        try {
          const found = find();
          if (!found) return;
          this.listeners.delete(poll);
          resolve(found);
        } catch (err) {
          this.listeners.delete(poll);
          reject(err);
        }
      };
      this.listeners.add(poll);
      poll();
    });
    const recent = () => this.events.slice(-6).map((event) => JSON.stringify(event)).join("\n    ");
    return within(waiting, ms, `computer event "${name}"`).catch((err: Error) => {
      throw new Error(`${err.message}\n  last computer events:\n    ${recent()}`);
    });
  }

  count(name: string, where: (event: Json) => boolean = () => true): number {
    return this.events.filter((event) => event["event"] === name && where(event)).length;
  }

  command(command: Json): void {
    this.child.stdin!.write(`${JSON.stringify(command)}\n`);
  }

  async stop(): Promise<void> {
    if (this.child.exitCode === null && this.child.signalCode === null) {
      this.child.stdin!.end(`${JSON.stringify({ cmd: "shutdown" })}\n`);
      await Promise.race([exited(this.child), sleep(5_000)]);
      this.child.kill("SIGKILL");
    }
    await exited(this.child);
  }
}

// ---------------------------------------------------------------------------
// The run
// ---------------------------------------------------------------------------

async function main(): Promise<void> {
  const tmp = await mkdtemp(path.join(tmpdir(), "zerohead-connect-interop-"));
  const cleanups: Array<() => Promise<void>> = [() => rm(tmp, { recursive: true, force: true })];
  const cleanup = async () => {
    for (const step of cleanups.splice(0).reverse()) await step().catch(() => undefined);
  };
  for (const signal of ["SIGINT", "SIGTERM"] as const) {
    process.once(signal, () => void cleanup().finally(() => process.exit(130)));
  }

  try {
    await scenario(tmp, cleanups);
  } catch (err) {
    for (const line of diagnostics()) console.error(line);
    throw err;
  } finally {
    await cleanup();
  }
  console.log(`\ninterop: all ${passed.length} checks passed, everything stopped`);

  // The browser stage starts its own service, computer and browser, after everything above has
  // stopped (see scripts/interop-browser.ts).
  console.log("\nbrowser stage: the hosted web app in Chromium");
  await new Promise<void>((resolve, reject) => {
    const stage = spawn(process.execPath, [path.join(connectDir, "node_modules", "tsx", "dist", "cli.mjs"), path.join(connectDir, "scripts", "interop-browser.ts")], {
      cwd: connectDir,
      stdio: "inherit",
    });
    stage.once("error", reject);
    stage.once("exit", (code) => (code === 0 ? resolve() : reject(new Error(`the browser stage failed (exit ${code})`))));
  });

  // The pairing stage: Pair a device on the computer, a code, a second browser that enters it
  // with no sign-in (see scripts/interop-pairing.ts).
  console.log("\npairing stage: Pair a device by code, in two browsers");
  await new Promise<void>((resolve, reject) => {
    const stage = spawn(process.execPath, [path.join(connectDir, "node_modules", "tsx", "dist", "cli.mjs"), path.join(connectDir, "scripts", "interop-pairing.ts")], {
      cwd: connectDir,
      stdio: "inherit",
    });
    stage.once("error", reject);
    stage.once("exit", (code) => (code === 0 ? resolve() : reject(new Error(`the pairing stage failed (exit ${code})`))));
  });

  // The email stage: "Email me news about zerohead" from the sign-up to the confirmed contact,
  // with a stand-in for Resend on loopback (see scripts/interop-email.ts).
  console.log("\nemail stage: news by email, confirmed from the address");
  await new Promise<void>((resolve, reject) => {
    const stage = spawn(process.execPath, [path.join(connectDir, "node_modules", "tsx", "dist", "cli.mjs"), path.join(connectDir, "scripts", "interop-email.ts")], {
      cwd: connectDir,
      stdio: "inherit",
    });
    stage.once("error", reject);
    stage.once("exit", (code) => (code === 0 ? resolve() : reject(new Error(`the email stage failed (exit ${code})`))));
  });
}

async function scenario(tmp: string, cleanups: Array<() => Promise<void>>): Promise<void> {
  // --- Build the computer -------------------------------------------------
  console.log("building the Rust computer (crates/link example)");
  const artifacts = await run(
    "cargo",
    ["build", "-p", "zerohead-link", "--example", "interop_computer", "--message-format=json"],
    { cwd: repoRoot, env: { CARGO_BUILD_JOBS: "4", ...process.env } },
  );
  const computerBinary = artifacts
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { target?: { name?: string }; executable?: string })
    .find((message) => message.target?.name === "interop_computer" && message.executable)?.executable;
  assert(computerBinary, "cargo did not report the interop_computer executable");

  // The service serves the hosted web app (wrangler refuses to start without its folder), so it
  // is built first: `pnpm --dir web install` once, then this.
  console.log("building the hosted web app (web/), which the service serves");
  await run("pnpm", ["--dir", path.join(repoRoot, "web"), "build:hosted"], { cwd: repoRoot });

  // --- Start the service behind the recording proxy ------------------------
  const servicePort = await freePort();
  const proxy = new RecordingProxy(servicePort);
  const origin = `http://127.0.0.1:${await proxy.listen()}`;
  cleanups.push(() => proxy.close());

  const pushes: Array<{ path: string; headers: http.IncomingHttpHeaders; body: Buffer }> = [];
  const pushService = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => {
      pushes.push({ path: req.url ?? "", headers: req.headers, body: Buffer.concat(chunks) });
      res.writeHead(201).end();
    });
  });
  await new Promise<void>((resolve) => pushService.listen(0, "127.0.0.1", resolve));
  const pushOrigin = `http://127.0.0.1:${(pushService.address() as AddressInfo).port}`;
  cleanups.push(async () => {
    pushService.closeAllConnections();
    await new Promise((resolve) => pushService.close(resolve));
  });

  // Fresh keys for this run only. They live in the temporary folder, never in
  // connect/.dev.vars: with --env-file, wrangler does not read that file.
  const signingKid = `interop-${randomUUID()}`;
  const signingJwk = await es256PrivateJwk(signingKid);
  const envFile = path.join(tmp, "service.env");
  await writeFile(
    envFile,
    [
      `BETTER_AUTH_SECRET=${randomBytes(32).toString("hex")}`,
      `BETTER_AUTH_URL=${origin}`,
      `ACCESS_PASS_PRIVATE_KEY_JWK='${signingJwk}'`,
      `VAPID_PRIVATE_KEY_JWK='${await es256PrivateJwk()}'`,
      "VAPID_SUBJECT=mailto:interop@zerohead.example",
      "DEVICE_AUTH_POLL_INTERVAL=1s",
      "PUSH_ALLOW_LOOPBACK=1",
      "",
    ].join("\n"),
    { mode: 0o600 },
  );
  // Wrangler keeps its own files, and looks for a login, under these; point them
  // at the temporary folder so the run neither reads nor writes the user's.
  const wranglerEnv: NodeJS.ProcessEnv = {
    ...process.env,
    CI: "true",
    WRANGLER_SEND_METRICS: "false",
    WRANGLER_HIDE_BANNER: "true",
    WRANGLER_LOG_PATH: path.join(tmp, "wrangler-logs"),
    XDG_CONFIG_HOME: path.join(tmp, "config"),
    CLOUDFLARE_API_TOKEN: "",
    CLOUDFLARE_ACCOUNT_ID: "",
  };
  const persist = path.join(tmp, "state");

  console.log("starting the service in the local Workers runtime");
  await run(
    process.execPath,
    [wranglerBin, "d1", "migrations", "apply", "zerohead-connect", "--local", "--persist-to", persist],
    { cwd: connectDir, env: wranglerEnv },
  );
  let serviceLog = "";
  const service = spawn(
    process.execPath,
    [
      wranglerBin,
      "dev",
      "--local",
      "--ip",
      "127.0.0.1",
      "--port",
      String(servicePort),
      "--inspector-port",
      String(await freePort()),
      "--persist-to",
      persist,
      "--env-file",
      envFile,
      "--show-interactive-dev-session=false",
      "--log-level",
      "warn",
    ],
    // Its own process group, so the runtime it starts is stopped with it.
    { cwd: connectDir, env: wranglerEnv, stdio: ["ignore", "pipe", "pipe"], detached: true },
  );
  service.stdout.on("data", (chunk: Buffer) => (serviceLog += chunk));
  service.stderr.on("data", (chunk: Buffer) => (serviceLog += chunk));
  cleanups.push(async () => {
    const signal = (name: NodeJS.Signals) => {
      try {
        process.kill(-service.pid!, name);
      } catch {
        service.kill(name);
      }
    };
    signal("SIGTERM");
    await Promise.race([exited(service), sleep(5_000)]);
    signal("SIGKILL");
    await exited(service);
  });
  for (let attempt = 0; ; attempt++) {
    assert(service.exitCode === null, `the service exited early\n${serviceLog}`);
    assert(attempt < 240, `the service did not become healthy\n${serviceLog}`);
    const healthy = await fetch(`http://127.0.0.1:${servicePort}/health`).then(
      (response) => response.ok,
      () => false,
    );
    if (healthy) break;
    await sleep(250);
  }

  diagnostics = () => [
    "last requests seen by the proxy:",
    ...proxy.requests.slice(-8).map((r) => {
      const refusal = r.status >= 400 ? ` ${r.responseBody.toString().slice(0, 120)}` : "";
      return `  ${r.from}: ${r.method} ${r.path.split("?")[0]} ${r.status}${refusal}`;
    }),
    ...(proxy.errors.length ? ["requests the proxy could not forward:", ...proxy.errors.map((e) => `  ${e}`)] : []),
    "last socket closes seen by the proxy:",
    ...proxy.closes.slice(-6).map((c) => `  ${c.socket} socket closed by the ${c.by}: ${c.code} ${c.reason}`),
    ...(serviceLog.trim() ? ["service log:", serviceLog.trim().slice(-2000)] : []),
  ];
  const computerRequests = (since = 0): HttpRecord[] =>
    proxy.requests.slice(since).filter((request) => request.from === "computer");
  const signs = (route: HttpRecord) => `${route.method} ${route.path.split("?")[0]} ${route.status}`;

  // Plaintext that must never be seen by the service. Collected as the run goes.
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
    const request = proxy.requests.find(
      (entry) => entry.requestBody.includes(bytes) || entry.responseBody.includes(bytes),
    );
    return request ? `the body of ${signs(request)}` : null;
  };

  // --- Account ---------------------------------------------------------------
  let token = "";
  let userId = "";
  await check("an account is created through the real sign-up route", async () => {
    // A browser sends Fetch Metadata headers, and so does this runtime's fetch. For such a
    // request the service insists on its own Origin (PROTOCOL.md §3.1).
    const account = { email: `owner-${randomUUID()}@interop.test`, password: randomUUID(), name: "Owner" };
    const noOrigin = await api(origin, "POST", "/api/auth/sign-up/email", { body: account });
    assert(noOrigin.status === 403, `sign-up without an Origin answered ${noOrigin.status}`);
    const foreign = await api(origin, "POST", "/api/auth/sign-up/email", {
      body: account,
      headers: { origin: "https://evil.example" },
    });
    assert(foreign.status === 403, `sign-up from a foreign Origin answered ${foreign.status}`);
    const signUp = await api(origin, "POST", "/api/auth/sign-up/email", { body: account, headers: { origin } });
    assert(signUp.status === 200, `sign-up answered ${signUp.status} ${JSON.stringify(signUp.body)}`);
    // The service keeps the token out of an answer to a browser (it has an Origin): the cookie's value is the same credential.
    assert(!("token" in signUp.body), "the sign-up answer carries the session token to a browser");
    token = signUp.cookieToken ?? "";
    userId = String((signUp.body["user"] as Json | undefined)?.["id"] ?? "");
    assert(token && userId, "sign-up returned no token or user id");
    const me = await api(origin, "GET", "/v1/me", { token });
    assert(me.status === 200, `/v1/me answered ${me.status}`);
    assert(
      JSON.stringify(me.body["plan"]) === JSON.stringify({ id: "free", max_computers: 1, max_devices: 1 }),
      `unexpected plan ${JSON.stringify(me.body["plan"])}`,
    );
  });

  // --- Link the computer with the real client --------------------------------
  const computers: Computer[] = [];
  cleanups.push(async () => {
    await Promise.all(computers.map((entry) => entry.stop()));
  });
  const startComputer = (): Computer => {
    const started = new Computer(computerBinary, origin);
    computers.push(started);
    return started;
  };
  const approve = async (userCode: string) =>
    api(origin, "POST", "/api/auth/device/approve", {
      token,
      body: { userCode },
      headers: { origin, "sec-fetch-site": "same-origin" },
    });

  const computer = startComputer();
  let computerId = "";
  let computerPublicKey = "";
  await check("the Rust client links a computer through the device-code flow", async () => {
    const code = await computer.next("user_code");
    assert(code["verification_uri"] === `${origin}/device`, "unexpected verification_uri");
    const inspected = await api(origin, "POST", "/api/auth/device/verify", {
      token,
      body: { userCode: code["user_code"] },
      headers: { origin },
    });
    assert(
      inspected.status === 200 &&
        inspected.body["status"] === "pending" &&
        inspected.body["client_id"] === "zerohead-server",
      `verify answered ${inspected.status} ${JSON.stringify(inspected.body)}`,
    );
    const approved = await approve(String(code["user_code"]));
    assert(approved.status === 200, `approve answered ${approved.status} ${JSON.stringify(approved.body)}`);
    const registered = await computer.next("registered");
    assert(registered["user_id"] === userId, "the computer was linked to another account");
    computerId = String(registered["computer_id"]);
    computerPublicKey = base64UrlEncode(Buffer.from(String(registered["public_key"]), "hex"));
    await computer.next("status", (event) => event["status"] === "online");
    // The client never polls sooner than the service allows (PROTOCOL.md §3.2 step 5).
    const polls = proxy.requests.filter((r) => r.path === "/api/auth/device/token");
    assert(
      polls.every((r) => !r.responseBody.includes("slow_down")),
      "the service told the client to slow down its polling",
    );
  });

  await check("the proxy attributes the computer's own requests to the computer", async () => {
    const seen = new Set(computerRequests().map(signs));
    for (const expected of [
      "POST /api/auth/device/code 200",
      "POST /api/auth/device/token 200",
      "POST /v1/computers 201",
      "GET /v1/computers/me 200",
      "GET /.well-known/jwks.json 200",
      "GET /v1/relay/computer 101",
    ]) {
      assert(seen.has(expected), `the computer's "${expected}" was not recorded; saw ${[...seen].join(", ")}`);
    }
    // The computer is not a browser: its requests reach the service with no Origin, no Fetch
    // Metadata and no cookie, and the service's Origin check (§3.1) leaves them alone.
    const browserOnly = computerRequests().flatMap((request) =>
      request.requestHeaders.filter((name) => name === "origin" || name === "cookie" || name.startsWith("sec-fetch-")),
    );
    assert(browserOnly.length === 0, `the computer sent browser headers: ${browserOnly.join(", ")}`);
    const mine = proxy.requests.filter((request) => request.from === "harness").map(signs);
    assert(mine.includes("POST /api/auth/sign-up/email 200"), "the run's own requests were not recorded");
  });

  // --- Register the device with the device library ---------------------------
  const keyStore = new MemoryKeyStore();
  const pins = new MemoryPinStore();
  const device = new DeviceClient({
    baseUrl: origin,
    keyStore,
    pins,
    sessionToken: token,
    fetch: harnessFetch,
    webSocket: nodeWebSocket(token),
  });
  let deviceId = "";
  let devicePubHash = "";
  let passToExpire: AccessPass | undefined;
  await check("the device library registers a device and sees the linked computer online", async () => {
    const record = await device.register("interop phone");
    deviceId = record.id;
    devicePubHash = record.public_key_hash;
    assert(record.public_key === base64UrlEncode(await device.publicKey()), "registered key differs");
    const listed = await device.listComputers();
    assert(listed.length === 1, `expected one computer, got ${listed.length}`);
    assert(listed[0]!.id === computerId && listed[0]!.online === true, "the computer is not listed online");
    assert(listed[0]!.public_key === computerPublicKey, "the service lists another key for the computer");
    // A page on another origin cannot use the owner's session on these routes (§3.1).
    const elsewhere = await api(origin, "POST", "/v1/devices", {
      token,
      body: { name: "from another site", public_key: await throwawayPublicKey() },
      headers: { origin: "https://evil.example" },
    });
    assert(
      elsewhere.status === 403 && errorOf(elsewhere.body).code === "invalid_origin",
      `a request from another origin answered ${elsewhere.status} ${JSON.stringify(elsewhere.body)}`,
    );
    // Kept until the end of the run, when it has expired.
    passToExpire = await device.fetchAccessPass(computerId, deviceId);
    assert(passToExpire.expires_at - Date.now() > 55_000, "a pass should last 60 seconds");
  });

  const expectClose = async (channel: DeviceChannel, code: number, what: string): Promise<DeviceClosed> => {
    const end = await within(channel.closed, 15_000, `${what} to close`);
    assert(end.code === code, `${what}: expected close ${code}, got ${end.code} ${end.reason}`);
    return end;
  };
  let nextRequest = 0;
  const ask = async (channel: DeviceChannel, text: string): Promise<void> => {
    const id = String(++nextRequest);
    await channel.send(utf8Encode(JSON.stringify({ kind: "request", id, text })));
    const answer = JSON.parse(utf8Decode(await within(channel.receive(), 15_000, "an answer"))) as Json;
    assert(
      answer["kind"] === "answer" && answer["id"] === id && answer["text"] === `answer:${text}`,
      `unexpected answer ${JSON.stringify(answer)}`,
    );
  };
  const sessions = () => computer.count("session");
  /** Presents `pass` on a fresh handshake and expects the computer to refuse it. */
  const refused = async (pass: AccessPass, what: string, allowed: string[] = []): Promise<void> => {
    const before = { sessions: sessions(), requests: proxy.requests.length };
    const channel = await device.connect({
      computerId,
      deviceId,
      accessPass: { ...pass, computer_public_key: computerPublicKey },
    });
    await expectClose(channel, 4401, what);
    assert(sessions() === before.sessions, `${what}: the computer accepted a session`);
    const made = computerRequests(before.requests).map(signs);
    const unexpected = made.filter((request) => !allowed.includes(request));
    assert(
      unexpected.length === 0 && made.length <= allowed.length,
      `${what}: the computer contacted the service: ${made.join(", ")}`,
    );
  };

  // --- A session -------------------------------------------------------------
  const requestText = secret("REQUEST");
  secrets.push(`answer:${requestText}`);
  const noticeText = secret("NOTICE");
  const firstPass = await device.fetchAccessPass(computerId, deviceId);
  let channel = await device.connect({ computerId, deviceId, accessPass: firstPass });
  await check("a request is answered, and a message the computer sends on its own arrives", async () => {
    await ask(channel, requestText);
    const session = await computer.next("session");
    assert(session["device_id"] === deviceId, "the computer saw another device id");
    computer.command({ cmd: "say", text: noticeText });
    const notice = JSON.parse(utf8Decode(await within(channel.receive(), 15_000, "the notice"))) as Json;
    assert(notice["kind"] === "notice" && notice["text"] === noticeText, "unexpected notice");
  });

  await check("the recorder sits on the wire, and the relay only forwards ciphertext", async () => {
    const fromDevice = proxy.frames.filter((f) => f.socket === "device" && f.direction === "to-service");
    const toComputer = proxy.frames.filter((f) => f.socket === "computer" && f.direction === "from-service");
    const toDevice = proxy.frames.filter((f) => f.socket === "device" && f.direction === "from-service");
    const fromComputer = proxy.frames.filter((f) => f.socket === "computer" && f.direction === "to-service");
    assert(fromDevice.length === 2 && toDevice.length === 2, "expected a handshake, a request and two replies");
    // The device's frames reach the computer unchanged behind the 5-byte relay header,
    // and the computer's frames reach the device with the header removed.
    for (const frame of fromDevice) {
      assert(
        toComputer.some((f) => f.data[0] === 0x02 && f.data.subarray(5).equals(frame.data)),
        "a device frame was not forwarded verbatim",
      );
    }
    for (const frame of toDevice) {
      assert(
        fromComputer.some((f) => f.data[0] === 0x02 && f.data.subarray(5).equals(frame.data)),
        "a computer frame was not forwarded verbatim",
      );
    }
    // The request frame is exactly sequence number + plaintext + tag: nothing else was added.
    const requestBytes = Buffer.byteLength(JSON.stringify({ kind: "request", id: "1", text: requestText }));
    assert(fromDevice[1]!.data.length === 8 + requestBytes + 16, "unexpected request frame size");
    // The search itself works: the device id travels in the clear and is found.
    assert(appearsOnTheWire(deviceId) !== null, "the recorder cannot find a value that is sent in the clear");
    for (const value of secrets) {
      const where = appearsOnTheWire(value);
      assert(where === null, `plaintext reached the service in ${where}`);
    }
    // The pass travels only inside the encrypted handshake, after the service issued it.
    const passSeen = proxy.frames.some((f) => f.data.includes(Buffer.from(firstPass.token)));
    assert(!passSeen, "the access pass appeared in a relay frame");
  });

  await check("the largest message crosses the relay in both directions", async () => {
    const largest = new Uint8Array(MAX_PLAINTEXT_BYTES);
    for (let offset = 0; offset < largest.length; offset += 65_536) {
      crypto.getRandomValues(largest.subarray(offset, offset + 65_536));
    }
    largest[0] = 0xff; // not JSON, so the computer sends it straight back
    await channel.send(largest);
    const echoed = await within(channel.receive(), 30_000, "the largest message to come back");
    assert(Buffer.from(echoed).equals(Buffer.from(largest)), "the largest message came back changed");
    const sizes = proxy.frames.filter((f) => f.socket === "device").map((f) => f.data.length);
    assert(sizes.filter((size) => size === 1_048_576).length === 2, "expected two 1 MiB frames");
    await expect(channel.send(new Uint8Array(MAX_PLAINTEXT_BYTES + 1)), RangeError, "one byte more");
    await ask(channel, secret("AFTER-LARGEST"));
  });

  await check("the relay answers a keepalive ping and refuses any other text frame: close 1003", async () => {
    const url = `${origin.replace("http", "ws")}/v1/relay/device/${computerId}?device_id=${deviceId}`;
    const raw = nodeWebSocket(token)(url);
    const received: unknown[] = [];
    raw.addEventListener("message", (event) => received.push(event.data));
    const closed = new Promise<{ code: number; reason: string }>((resolve) =>
      raw.addEventListener("close", (event) => resolve({ code: event.code, reason: event.reason })),
    );
    await within(new Promise((resolve) => raw.addEventListener("open", resolve)), 15_000, "the socket to open");
    raw.send("ping");
    await within(
      (async () => {
        while (!received.includes("pong")) await sleep(20);
      })(),
      10_000,
      "pong",
    );
    raw.send("hello");
    const end = await within(closed, 10_000, "the relay to close the socket");
    assert(end.code === 1003 && end.reason === "unsupported_data", `closed with ${end.code} ${end.reason}`);
    // The computer is unaffected.
    await ask(channel, secret("AFTER-TEXT-FRAME"));
  });

  // --- Push ------------------------------------------------------------------
  await check("a push reaches the push service encrypted for the device's subscription", async () => {
    // What a browser's PushManager would hold: a key pair and a secret of its own.
    const subscription = createECDH("prime256v1");
    const p256dh = base64UrlEncode(subscription.generateKeys());
    const auth = randomBytes(16);
    const endpoint = `${pushOrigin}/push/${randomUUID()}`;
    await device.setPushSubscription(deviceId, endpoint);
    // The keys go to the computer through the encrypted channel only.
    await channel.send(
      utf8Encode(JSON.stringify({ kind: "push_keys", endpoint, p256dh, auth: base64UrlEncode(auth) })),
    );
    await computer.next("push_keys");
    const pushText = secret("PUSH");
    const before = proxy.requests.length;
    computer.command({ cmd: "push", text: pushText });
    const outcome = await computer.next("push");
    assert(outcome["outcome"] === "sent" && outcome["status"] === 201, `push: ${JSON.stringify(outcome)}`);

    assert(pushes.length === 1, `the push service received ${pushes.length} requests`);
    const delivered = pushes[0]!;
    assert(delivered.path === new URL(endpoint).pathname, "the push went to another endpoint");
    assert(delivered.headers["content-encoding"] === "aes128gcm", "the push is not aes128gcm");
    assert(delivered.headers["ttl"] === "60" && delivered.headers["urgency"] === "high", "TTL or urgency lost");
    const decrypted = ece.decrypt(delivered.body, {
      version: "aes128gcm",
      privateKey: subscription,
      authSecret: auth,
    });
    assert(decrypted.toString() === pushText, "the push does not decrypt to the notification");

    // The service signed the request with its published VAPID key, for this push service.
    const vapid = /^vapid t=([^,]+), k=(.+)$/.exec(String(delivered.headers["authorization"]));
    assert(vapid, "no VAPID authorization header");
    const published = await api(origin, "GET", "/v1/push/vapid-public-key");
    assert(vapid[2] === published.body["vapid_public_key"], "VAPID key differs from the published one");
    const [head, claims, signature] = vapid[1]!.split(".") as [string, string, string];
    const vapidKey = await crypto.subtle.importKey(
      "raw",
      base64UrlDecode(vapid[2]!),
      { name: "ECDSA", namedCurve: "P-256" },
      false,
      ["verify"],
    );
    assert(
      await crypto.subtle.verify(
        { name: "ECDSA", hash: "SHA-256" },
        vapidKey,
        base64UrlDecode(signature),
        utf8Encode(`${head}.${claims}`),
      ),
      "the VAPID signature does not verify",
    );
    assert(JSON.parse(utf8Decode(base64UrlDecode(claims)))["aud"] === pushOrigin, "VAPID audience is wrong");

    // The computer asked the service to deliver ciphertext, and that is all the service had.
    const sent = computerRequests(before);
    assert(sent.length === 1 && signs(sent[0]!) === "POST /v1/push/send 200", "unexpected push request");
    const body = JSON.parse(sent[0]!.requestBody.toString()) as Json;
    assert(
      Buffer.from(base64UrlDecode(String(body["ciphertext"]))).equals(delivered.body),
      "the service did not forward the computer's ciphertext unchanged",
    );
    for (const value of [pushText, p256dh, base64UrlEncode(auth)]) {
      const where = appearsOnTheWire(value);
      assert(where === null, `the service saw the push text or the subscription keys in ${where}`);
      assert(!delivered.body.includes(Buffer.from(value)), "the push body is not encrypted");
    }
  });

  // --- The pacing margin, against the real relay code --------------------------
  await check("the computer sends at its full budget, bunched by 5 seconds, and the relay keeps it connected", async () => {
    // Three windows' worth of the link's data budget (500 per 16 s), while the frames the
    // computer writes are held back by up to 5 seconds and reach the relay in bunches, as after
    // a stalled network. The relay closes a computer that sends 600 in its 10 s. With the link's
    // old 11 s window this check fails.
    const total = 1_500;
    const closesBefore = proxy.closes.length;
    const statusesBefore = computer.count("status");
    const releasedBefore = proxy.released.length;
    proxy.hold("computer", "to-service");
    computer.command({ cmd: "flood", count: total });
    let received = 0;
    const receiving = (async () => {
      while (received < total) {
        const message = JSON.parse(utf8Decode(await channel.receive())) as Json;
        if (message["kind"] === "flood") received++;
      }
    })();
    const releasing = (async () => {
      // The worst case for a 5 s spread first: the first window's frames are held for 5 s,
      // and the next window's go straight through, so both reach the relay as close together
      // as the link's window allows. Then frames are bunched every 5 s for the rest.
      await sleep(5_000);
      proxy.release("computer", "to-service", true);
      await sleep(13_000);
      proxy.hold("computer", "to-service");
      while (received < total) {
        await sleep(5_000);
        proxy.release("computer", "to-service");
      }
    })();
    await within(receiving, 120_000, "every flooded message to arrive");
    proxy.release("computer", "to-service", true);
    await releasing;
    await computer.next("flooded");
    const computerCloses = proxy.closes.slice(closesBefore).filter((c) => c.socket === "computer");
    assert(computerCloses.length === 0, `the relay closed the computer: ${JSON.stringify(computerCloses)}`);
    const offline = computer.events
      .filter((event) => event["event"] === "status")
      .slice(statusesBefore)
      .filter((event) => event["status"] !== "online");
    assert(offline.length === 0, `the computer's link went ${JSON.stringify(offline)}`);
    // What the relay got from the computer in its worst 10 seconds.
    const arrivals = proxy.released.slice(releasedBefore).map((entry) => entry.at);
    let most = 0;
    for (let end = 0, start = 0; end < arrivals.length; end++) {
      while (arrivals[end]! - arrivals[start]! >= 10_000) start++;
      most = Math.max(most, end - start + 1);
    }
    console.log(`      (the relay received at most ${most} frames from the computer in 10 s)`);
    assert(most <= 590, `the relay received ${most} frames in 10 s`);
    await ask(channel, secret("AFTER-FLOOD"));
  });

  // --- Tampering -------------------------------------------------------------
  const flipLastBit = (data: Buffer): Buffer => {
    const copy = Buffer.from(data);
    copy[copy.length - 1] = copy[copy.length - 1]! ^ 0x01;
    return copy;
  };
  const relayClose = (direction: "to-service" | "from-service", code: number): boolean =>
    proxy.frames.some(
      // A CLOSE frame may carry no code at all (§6.3), which means 1000.
      (f) =>
        f.socket === "computer" &&
        f.direction === direction &&
        f.data[0] === 0x03 &&
        (f.data.length >= 7 ? f.data.readUInt16BE(5) : 1000) === code,
    );

  await check("a device frame altered in transit is rejected by the computer: close 4400", async () => {
    proxy.tamper = (f) => (f.socket === "device" && f.direction === "to-service" && f.binary ? flipLastBit(f.data) : null);
    await channel.send(utf8Encode(JSON.stringify({ kind: "request", id: "x", text: secret("TAMPERED") })));
    const end = await expectClose(channel, 4400, "the tampered session");
    assert(end.reason === "decryption_failed", `unexpected reason ${end.reason}`);
    assert(proxy.tamper === null, "the proxy did not alter a frame");
    assert(relayClose("to-service", 4400), "the computer did not send CLOSE 4400 to the relay");
  });

  await check("a computer frame altered in transit is rejected by the device: close 4400", async () => {
    channel = await device.connect({ computerId, deviceId });
    await computer.next("session");
    proxy.tamper = (f) => (f.socket === "device" && f.direction === "from-service" && f.binary ? flipLastBit(f.data) : null);
    await channel.send(utf8Encode(JSON.stringify({ kind: "request", id: "y", text: secret("UNREAD") })));
    const end = await expectClose(channel, 4400, "the tampered session");
    assert(end.reason === "decryption_failed", `unexpected reason ${end.reason}`);
    assert(proxy.tamper === null, "the proxy did not alter a frame");
    await within(
      (async () => {
        while (!proxy.closes.some((c) => c.socket === "device" && c.by === "client" && c.code === 4400)) await sleep(20);
        while (!relayClose("from-service", 4400)) await sleep(20);
      })(),
      10_000,
      "the device's close 4400 to reach the relay and the computer",
    );
  });

  await check("a handshake altered in transit is rejected by the computer: close 4400", async () => {
    const before = sessions();
    proxy.tamper = (f) => (f.socket === "device" && f.direction === "to-service" && f.binary ? flipLastBit(f.data) : null);
    const altered = await device.connect({ computerId, deviceId });
    await expectClose(altered, 4400, "the tampered handshake");
    assert(sessions() === before, "the computer accepted a tampered handshake");
  });

  // --- Replay and access passes ------------------------------------------------
  const stillValid = (pass: AccessPass, what: string) =>
    assert(pass.expires_at - Date.now() > 5_000, `${what} would prove expiry, not this check: the pass is too old`);

  // A session opened just now, so its pass is certainly still valid when it is replayed.
  let usedPass: AccessPass | undefined;
  await check("a recorded first handshake message, replayed, is refused: close 4401", async () => {
    usedPass = await device.fetchAccessPass(computerId, deviceId);
    const mark = proxy.frames.length;
    channel = await device.connect({ computerId, deviceId, accessPass: usedPass });
    await computer.next("session");
    await ask(channel, secret("BEFORE-REPLAY"));
    const recorded = proxy.frames
      .slice(mark)
      .find((f) => f.socket === "device" && f.direction === "to-service" && f.binary);
    assert(recorded && recorded.data[0] === 0x01 && recorded.data.length >= 147, "no handshake was recorded");
    stillValid(usedPass, "the replay");
    const before = { sessions: sessions(), requests: proxy.requests.length };
    const url = `${origin.replace("http", "ws")}/v1/relay/device/${computerId}?device_id=${deviceId}`;
    const replay = nodeWebSocket(token)(url);
    const closed = new Promise<number>((resolve) => replay.addEventListener("close", (event) => resolve(event.code)));
    replay.addEventListener("open", () => replay.send(new Uint8Array(recorded.data)));
    const code = await within(closed, 15_000, "the replayed handshake to close");
    assert(code === 4401, `the replayed handshake closed with ${code}`);
    assert(sessions() === before.sessions, "the computer accepted a replayed handshake");
    assert(computerRequests(before.requests).length === 0, "the computer contacted the service");
    // The session the handshake really belongs to is untouched.
    await ask(channel, secret("AFTER-REPLAY"));
  });

  await check("a pass that was already used once is refused on a fresh handshake", async () => {
    assert(usedPass, "no pass has been used");
    stillValid(usedPass, "the reuse");
    await refused(usedPass, "the reused pass");
  });

  // A second account, with a computer that is registered but never connects.
  let otherDevice: DeviceClient | undefined;
  let otherComputerId = "";
  let otherDeviceId = "";
  await check("a device is told when its computer is offline: close 4002", async () => {
    const other = await api(origin, "POST", "/api/auth/sign-up/email", {
      body: { email: `other-${randomUUID()}@interop.test`, password: randomUUID(), name: "Other" },
      headers: { origin },
    });
    assert(other.status === 200, `the second sign-up answered ${other.status}`);
    const otherToken = other.cookieToken ?? "";
    const otherComputer = await api(origin, "POST", "/v1/computers", {
      token: otherToken,
      body: { name: "another computer", public_key: await throwawayPublicKey() },
    });
    assert(otherComputer.status === 201, `could not register another computer: ${otherComputer.status}`);
    otherComputerId = String((otherComputer.body["computer"] as Json)["id"]);
    // The same phone, signed in to the other account.
    otherDevice = new DeviceClient({
      baseUrl: origin,
      keyStore,
      sessionToken: otherToken,
      fetch: harnessFetch,
      webSocket: nodeWebSocket(otherToken),
    });
    otherDeviceId = (await otherDevice.register("same phone, other account")).id;
    const listed = await otherDevice.listComputers();
    assert(listed.length === 1 && listed[0]!.online === false, "the idle computer is not listed offline");
    // The relay completes the upgrade and then closes, so the code reaches the device.
    const end = await otherDevice.connect({ computerId: otherComputerId, deviceId: otherDeviceId }).then(
      (opened) => within(opened.closed, 15_000, "the offline close"),
      (err: unknown) => err,
    );
    assert(end instanceof DeviceClosed && end.code === 4002, `expected close 4002, got ${String(end)}`);
    assert(end.reason === "computer_offline", `unexpected reason ${end.reason}`);
  });

  await check("a pass issued for another computer is refused", async () => {
    // Issued by the real service to the second account, for that account's computer.
    assert(otherDevice, "the second account was not set up");
    const otherPass = await otherDevice.fetchAccessPass(otherComputerId, otherDeviceId);
    await refused(otherPass, "the other account's pass");

    // Signed by the service's own key and identical in every claim except the computer.
    const wrongAudience = await signAccessPass({
      privateKeyJwkJson: signingJwk,
      issuer: origin,
      computerId: randomUUID(),
      userId,
      deviceId,
      devicePubHash,
    });
    await refused({ ...firstPass, token: wrongAudience.token }, "the pass for another computer id");
  });

  await check("a pass signed by an unknown key is refused", async () => {
    const claims = { issuer: origin, computerId, userId, deviceId, devicePubHash };
    // Control: the same claims under the service's key are accepted, so only the key differs below.
    const genuine = await signAccessPass({ ...claims, privateKeyJwkJson: signingJwk });
    const control = await device.connect({ computerId, deviceId, accessPass: { ...firstPass, token: genuine.token } });
    await computer.next("session");
    await ask(control, secret("CONTROL"));
    control.close();

    // A forged signature under the service's key id: no lookup is needed, so no request at all.
    const forged = await signAccessPass({ ...claims, privateKeyJwkJson: await es256PrivateJwk(signingKid) });
    await refused({ ...firstPass, token: forged.token }, "the forged pass");
    // An unknown key id: §5.2 rule 5 lets the computer re-read the public key list once.
    const unknown = await signAccessPass({ ...claims, privateKeyJwkJson: await es256PrivateJwk("unknown-key") });
    await refused({ ...firstPass, token: unknown.token }, "the pass with an unknown key id", [
      "GET /.well-known/jwks.json 200",
    ]);
    // ...and only once: a second unknown key id does not cause another request.
    const again = await signAccessPass({ ...claims, privateKeyJwkJson: await es256PrivateJwk("unknown-key-2") });
    await refused({ ...firstPass, token: again.token }, "the second pass with an unknown key id");
    const tokens = [forged.token, unknown.token, again.token];
    assert(
      !proxy.requests.some((r) => r.from === "computer" && tokens.some((t) => r.requestBody.includes(t) || r.path.includes(t))),
      "the computer sent a pass to the service",
    );
  });

  // --- The free plan -----------------------------------------------------------
  await check("the free plan refuses a second computer and a second device", async () => {
    const direct = await api(origin, "POST", "/v1/computers", {
      token,
      body: { name: "second", public_key: await throwawayPublicKey() },
    });
    assert(
      direct.status === 403 &&
        errorOf(direct.body).code === "plan_limit_exceeded" &&
        JSON.stringify(errorOf(direct.body).details) ===
          JSON.stringify({ resource: "computer", plan: "free", limit: 1, current: 1 }),
      `a second computer was not refused as documented: ${direct.status} ${JSON.stringify(direct.body)}`,
    );
    // The same refusal as the Rust client reports it.
    const second = startComputer();
    const code = await second.next("user_code");
    assert((await approve(String(code["user_code"]))).status === 200, "could not approve the second computer");
    const failed = await second.next("link_failed");
    assert(failed["error"] === "computer limit reached", `the client reported: ${String(failed["error"])}`);

    const secondDevice = new DeviceClient({
      baseUrl: origin,
      keyStore: new MemoryKeyStore(),
      sessionToken: token,
      fetch: harnessFetch,
    });
    const error = await secondDevice.register("second phone").catch((err: unknown) => err);
    assert(
      error instanceof DeviceRequestError && error.status === 403 && error.code === "plan_limit_exceeded",
      `a second device was not refused as documented: ${String(error)}`,
    );
    const usage = (await api(origin, "GET", "/v1/me", { token })).body["usage"];
    assert(JSON.stringify(usage) === JSON.stringify({ computers: 1, devices: 1 }), "usage changed");
  });

  // --- Expiry -------------------------------------------------------------------
  await check("an expired pass is refused", async () => {
    assert(passToExpire, "no pass was set aside");
    const wait = passToExpire.expires_at + 1_500 - Date.now();
    if (wait > 0) {
      console.log(`      (waiting ${Math.ceil(wait / 1000)} s for a 60-second pass to expire)`);
      await sleep(wait);
    }
    await refused(passToExpire, "the expired pass");
    // A fresh pass still works, so the refusal was about the age of the pass.
    channel = await device.connect({ computerId, deviceId });
    await computer.next("session");
    await ask(channel, secret("AFTER-EXPIRY"));
  });

  // --- A second connection for the same computer ----------------------------------
  await check("a second connection replaces the first, and the replaced client stops", async () => {
    const relayConnects = () => computerRequests().filter((r) => r.path === "/v1/relay/computer").length;
    assert(relayConnects() === 1, "the computer reconnected before the replacement");
    computer.command({ cmd: "second_link" });
    await computer.next("status", (event) => event["link"] === 2 && event["status"] === "online");
    await computer.next("status", (event) => event["link"] === 1 && event["status"] === "replaced");
    await expectClose(channel, 4005, "the session on the replaced connection");
    assert(
      proxy.closes.some((c) => c.socket === "computer" && c.by === "service" && c.code === 4001),
      "the relay did not close the first connection with 4001",
    );
    // Longer than the client's first reconnect delay (at most 1 second).
    await sleep(4_000);
    assert(relayConnects() === 2, `expected 2 relay connections in total, saw ${relayConnects()}`);
    const first = computer.events.filter((event) => event["event"] === "status" && event["link"] === 1);
    assert(first.at(-1)?.["status"] === "replaced", "the replaced client changed state again");
    const second = computer.events.filter((event) => event["event"] === "status" && event["link"] === 2);
    assert(second.at(-1)?.["status"] === "online", "the replacement did not stay online");
    // The replacement serves devices.
    channel = await device.connect({ computerId, deviceId });
    const session = await computer.next("session");
    assert(session["link"] === 2, "the session did not arrive on the replacement");
    await ask(channel, secret("AFTER-REPLACEMENT"));
  });

  // --- Removing the device ----------------------------------------------------------
  await check("a removed device can no longer get a pass or open a session", async () => {
    const heldPass = await device.fetchAccessPass(computerId, deviceId);
    const before = sessions();
    const removed = await api(origin, "DELETE", `/v1/devices/${deviceId}`, { token });
    assert(removed.status === 200 && removed.body["removed"] === true, `delete answered ${removed.status}`);
    await expectClose(channel, 4004, "the removed device's session");

    const noPass = await device.fetchAccessPass(computerId, deviceId).catch((err: unknown) => err);
    assert(
      noPass instanceof DeviceRequestError && noPass.status === 404 && noPass.code === "device_not_found",
      `a removed device still got a pass: ${String(noPass)}`,
    );
    // Even with a pass obtained before the removal, the relay does not let it in.
    stillValid(heldPass, "the refusal");
    const noSession = await device
      .connect({ computerId, deviceId, accessPass: heldPass })
      .catch((err: unknown) => err);
    assert(noSession instanceof DeviceClosed, `a removed device opened a session: ${String(noSession)}`);
    const attempt = proxy.requests.at(-1)!;
    assert(
      attempt.path.startsWith("/v1/relay/device/") &&
        attempt.status === 403 &&
        errorOf(JSON.parse(attempt.responseBody.toString()) as Json).code === "device_not_registered",
      `the relay answered ${signs(attempt)} ${attempt.responseBody.toString()}`,
    );
    assert(sessions() === before, "the computer accepted a session from a removed device");
    // Its push subscription went with it.
    computer.command({ cmd: "push", text: secret("PUSH-AFTER-REMOVAL") });
    const outcome = await computer.next("push");
    assert(outcome["outcome"] === "rejected", `push after removal: ${JSON.stringify(outcome)}`);
    assert(pushes.length === 1, "a push was delivered for a removed device");
  });

  // --- Unlinking the computer --------------------------------------------------------
  await check("unlinking the computer closes both ends with 4003 and the client stops for good", async () => {
    // Removing the device freed its place in the plan.
    const phone = new DeviceClient({
      baseUrl: origin,
      keyStore: new MemoryKeyStore(),
      sessionToken: token,
      fetch: harnessFetch,
      webSocket: nodeWebSocket(token),
    });
    const record = await phone.register("replacement phone");
    const live = await phone.connect({ computerId, deviceId: record.id });
    await computer.next("session");
    await ask(live, secret("BEFORE-UNLINK"));
    const relayConnects = () => computerRequests().filter((r) => r.path === "/v1/relay/computer").length;
    const connectsBefore = relayConnects();

    const unlinked = await api(origin, "DELETE", `/v1/computers/${computerId}`, { token });
    assert(unlinked.status === 200 && unlinked.body["unlinked"] === true, `unlink answered ${unlinked.status}`);
    await expectClose(live, 4003, "the session of an unlinked computer");
    await computer.next("status", (event) => event["link"] === 2 && event["status"] === "unlinked");
    await sleep(3_000);
    assert(relayConnects() === connectsBefore, "the unlinked client tried to reconnect");
    assert((await phone.listComputers()).length === 0, "the unlinked computer is still listed");
    const pass = await phone.fetchAccessPass(computerId, record.id).catch((err: unknown) => err);
    assert(
      pass instanceof DeviceRequestError && pass.status === 404 && pass.code === "computer_not_found",
      `a pass was issued for an unlinked computer: ${String(pass)}`,
    );
    const usage = (await api(origin, "GET", "/v1/me", { token })).body["usage"];
    assert(JSON.stringify(usage) === JSON.stringify({ computers: 0, devices: 1 }), "the plan slot was not freed");
  });

  // --- The real zerohead server, linked to this service --------------------------------
  // `zerohead serve` with a fresh data directory, linked with `zerohead connect`, reached by the
  // device library through the relay, refused locally, and unlinked with `zerohead disconnect`.
  console.log("building zerohead (crates/cli)");
  const zhArtifacts = await run("cargo", ["build", "-p", "zerohead", "--message-format=json"], {
    cwd: repoRoot,
    env: { CARGO_BUILD_JOBS: "4", ...process.env },
  });
  const zhBinary = zhArtifacts
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as { target?: { name?: string; kind?: string[] }; executable?: string })
    .find((message) => message.target?.name === "zerohead" && message.target.kind?.includes("bin") && message.executable)
    ?.executable;
  assert(zhBinary, "cargo did not report the zerohead executable");
  const zhHome = path.join(tmp, "zerohead-home");
  const zhPort = await freePort();
  const zhEnv: NodeJS.ProcessEnv = { ...process.env, ZEROHEAD_COMPUTER_NAME: "interop zerohead" };
  const zhArgs = (...rest: string[]) => ["--home", zhHome, "--port", String(zhPort), ...rest];
  const zerohead = (...rest: string[]) => run(zhBinary, zhArgs(...rest), { cwd: tmp, env: zhEnv });

  let serveLog = "";
  const serve = spawn(zhBinary, zhArgs("serve", "--web-dir", path.join(tmp, "no-web-app"), "--tick-ms", "200"), {
    cwd: tmp,
    env: zhEnv,
    stdio: ["ignore", "pipe", "pipe"],
  });
  serve.stdout.on("data", (chunk: Buffer) => (serveLog += chunk));
  serve.stderr.on("data", (chunk: Buffer) => (serveLog += chunk));
  const stopServe = async () => {
    if (serve.exitCode === null && serve.signalCode === null) {
      serve.kill("SIGINT");
      await Promise.race([exited(serve), sleep(15_000)]);
      serve.kill("SIGKILL");
    }
    await exited(serve);
  };
  cleanups.push(stopServe);
  for (let attempt = 0; ; attempt++) {
    assert(serve.exitCode === null, `zerohead serve exited early\n${serveLog}`);
    assert(attempt < 240, `zerohead serve did not start\n${serveLog}`);
    const up = await fetch(`http://127.0.0.1:${zhPort}/api/health`).then(
      (response) => response.ok,
      () => false,
    );
    if (up) break;
    await sleep(250);
  }
  const relayConnections = () => computerRequests().filter((r) => r.path === "/v1/relay/computer").length;

  // A server that was never linked does not know this service's address, so counting its
  // requests here would prove nothing; that it contacts no service holds by construction (the
  // server starts a link only from its link file). This checks that it starts unlinked.
  await check("zerohead serve starts unlinked", async () => {
    const status = await zerohead("connect", "status");
    assert(status.includes("Connect: not linked"), `status said: ${status}`);
    assert(status.includes("Server: running"), `status said: ${status}`);
  });

  await check("zerohead connect refuses an address that is not https", async () => {
    const refusal = await zerohead("connect", "--url", "http://connect.example").then(
      () => null,
      (err: Error) => err.message,
    );
    assert(refusal && refusal.includes("https"), `a plain http address was accepted: ${refusal}`);
  });

  await check("zerohead connect links the running server through the device-code flow", async () => {
    const linking = spawn(zhBinary, zhArgs("connect", "--url", origin), {
      cwd: tmp,
      env: zhEnv,
      stdio: ["ignore", "pipe", "pipe"],
    });
    cleanups.push(async () => {
      linking.kill("SIGKILL");
      await exited(linking);
    });
    let output = "";
    let errors = "";
    linking.stderr.on("data", (chunk: Buffer) => (errors += chunk));
    const userCode = await within(
      new Promise<string>((resolve) => {
        linking.stdout.on("data", (chunk: Buffer) => {
          output += chunk;
          const found = /enter the code (\S+)/.exec(output);
          if (found) resolve(found[1]!);
        });
      }),
      30_000,
      "zerohead connect to print a code",
    );
    assert(output.includes(`${origin}/device`), `zerohead connect printed ${output}`);
    const approved = await approve(userCode);
    assert(approved.status === 200, `approve answered ${approved.status}`);
    await within(exited(linking), 30_000, "zerohead connect to finish");
    assert(linking.exitCode === 0, `zerohead connect failed: ${output}${errors}`);
    assert(/Linked to owner-/.test(output), `zerohead connect said: ${output}`);
    for (let attempt = 0; ; attempt++) {
      const status = await zerohead("connect", "status");
      if (status.includes("Relay: online")) break;
      assert(attempt < 100, `the server did not come online:\n${status}\n${serveLog.slice(-1500)}`);
      await sleep(200);
    }
    const again = await zerohead("connect", "--url", origin);
    assert(again.includes("Already linked"), `a second link said: ${again}`);
  });

  // The account's one device slot: free it, then register this stage's phone.
  const leftovers = (await api(origin, "GET", "/v1/devices", { token })).body["devices"] as Json[];
  for (const leftover of leftovers) {
    await api(origin, "DELETE", `/v1/devices/${String(leftover["id"])}`, { token });
  }
  const zhPhone = new DeviceClient({
    baseUrl: origin,
    keyStore: new MemoryKeyStore(),
    pins: new MemoryPinStore(),
    sessionToken: token,
    fetch: harnessFetch,
    webSocket: nodeWebSocket(token),
  });
  const zhDevice = await zhPhone.register("zerohead phone");
  const [zhComputer] = await zhPhone.listComputers();
  assert(zhComputer && zhComputer.online, "the linked zerohead is not listed online");

  /**
   * zerohead's client protocol inside a channel: JSON, in pieces flagged 0x01 (more) and 0x00
   * (last). A joined message is one envelope or a batch (an array of envelopes, in order).
   */
  class ZeroheadApi {
    private nextId = 0;
    private readonly events: Json[] = [];
    private readonly batched: Json[] = [];
    batches = 0;
    constructor(readonly channel: DeviceChannel) {}

    async sendText(text: string): Promise<void> {
      const bytes = utf8Encode(text);
      const size = MAX_PLAINTEXT_BYTES - 1;
      for (let offset = 0; offset === 0 || offset < bytes.length; offset += size) {
        const piece = bytes.subarray(offset, offset + size);
        const message = new Uint8Array(piece.length + 1);
        message[0] = offset + size >= bytes.length ? 0x00 : 0x01;
        message.set(piece, 1);
        await this.channel.send(message);
      }
    }

    async frame(): Promise<Json> {
      const waiting = this.batched.shift();
      if (waiting) return waiting;
      const pieces: Uint8Array[] = [];
      for (;;) {
        const message = await within(this.channel.receive(), 15_000, "a message from zerohead");
        pieces.push(message.subarray(1));
        if (message[0] === 0x00) break;
        assert(message[0] === 0x01, `unknown piece flag ${message[0]}`);
      }
      const message = JSON.parse(utf8Decode(Buffer.concat(pieces))) as Json | Json[];
      if (!Array.isArray(message)) return message;
      assert(message.length > 0, "an empty batch");
      this.batches++;
      this.batched.push(...message.slice(1));
      return message[0]!;
    }

    async call(method: string, params: Json = {}): Promise<Json> {
      const id = String(++this.nextId);
      await this.sendText(JSON.stringify({ id, method, params }));
      for (;;) {
        const frame = await this.frame();
        if ("event" in frame) {
          this.events.push(frame);
          continue;
        }
        assert(frame["id"] === id, `answer for ${String(frame["id"])}, expected ${id}`);
        assert(frame["ok"] === true, `${method} failed: ${JSON.stringify(frame["error"])}`);
        return frame["result"] as Json;
      }
    }

    async event(name: string): Promise<Json> {
      for (;;) {
        const frame = this.events.shift() ?? (await this.frame());
        if (frame["event"] === name) return frame;
      }
    }
  }

  const openZerohead = async () =>
    new ZeroheadApi(await zhPhone.connect({ computerId: zhComputer.id, deviceId: zhDevice.id }));
  let zh = await openZerohead();

  await check("the device library calls zerohead's API through the relay and receives its events", async () => {
    const listed = await zh.call("companies.list");
    assert(Array.isArray(listed["companies"]) && listed["companies"].length === 0, "unexpected companies");
    const companyName = secret("COMPANY");
    const created = (await zh.call("companies.create", { name: companyName }))["company"] as Json;
    assert(created["name"] === companyName, "the company has another name");
    const createdEvent = await zh.event("company.created");
    assert(((createdEvent["data"] as Json)["company"] as Json)["id"] === created["id"], "no company.created event");
    await zh.call("events.subscribe", { company_id: created["id"] });
    const projectName = secret("PROJECT");
    await zh.call("projects.create", { company_id: created["id"], name: projectName, path: tmp });
    const projectEvent = await zh.event("project.created");
    assert(projectEvent["company_id"] === created["id"], "the project event is for another company");
    const statusAnswer = await zh.call("connect.status");
    const server = statusAnswer["server"] as Json;
    // The level the server says is the one this checkout's `crates/core` sets, whatever it is now.
    const coreConnect = await readFile(path.join(repoRoot, "crates", "core", "src", "connect.rs"), "utf8");
    const apiLevel = Number(/pub const API_LEVEL: u32 = (\d+);/.exec(coreConnect)?.[1]);
    assert(
      Number.isInteger(apiLevel) && server["api_level"] === apiLevel && server["min_app_level"] === 1,
      `server: ${JSON.stringify(server)} (crates/core says ${apiLevel})`,
    );
    const status = (statusAnswer["status"] as Json)["devices"] as Json[];
    const me = status.find((entry) => entry["connect_device_id"] === zhDevice.id);
    assert(me && me["sessions"] === 1, `zerohead does not list this session: ${JSON.stringify(status)}`);
    const devices = (await zh.call("devices.list"))["devices"] as Json[];
    assert(
      devices.some((entry) => entry["connect_device_id"] === zhDevice.id),
      "the device is not in zerohead's device list",
    );
    for (const value of [companyName, projectName]) {
      const where = appearsOnTheWire(value);
      assert(where === null, `plaintext of a request, answer or event reached the service in ${where}`);
    }
  });

  await check("zerohead's notification reaches the push service through Connect, encrypted", async () => {
    const subscription = createECDH("prime256v1");
    const p256dh = base64UrlEncode(subscription.generateKeys());
    const auth = randomBytes(16);
    const endpoint = `${pushOrigin}/push/${randomUUID()}`;
    await zhPhone.setPushSubscription(zhDevice.id, endpoint);
    await zh.call("push.subscribe", { subscription: { endpoint, keys: { p256dh, auth: base64UrlEncode(auth) } } });
    const before = pushes.length;
    await zh.call("push.test");
    await within(
      (async () => {
        while (pushes.length === before) await sleep(50);
      })(),
      15_000,
      "the push to arrive",
    );
    const delivered = pushes[pushes.length - 1]!;
    assert(delivered.path === new URL(endpoint).pathname, "the push went to another endpoint");
    const notice = JSON.parse(
      ece.decrypt(delivered.body, { version: "aes128gcm", privateKey: subscription, authSecret: auth }).toString(),
    ) as Json;
    assert((notice["notification"] as Json)["body"] === "Push is working.", `push decrypted to ${JSON.stringify(notice)}`);
    for (const value of ["Push is working.", p256dh, base64UrlEncode(auth)]) {
      const where = appearsOnTheWire(value);
      assert(where === null, `the service saw the notification or the subscription keys in ${where}`);
    }
  });

  await check("a device refused on the computer is turned away, until it is allowed again", async () => {
    await zerohead("connect", "refuse", zhDevice.id);
    const ended = await expectClose(zh.channel, 4401, "the refused device's session");
    assert(ended.reason === "device_refused", `the refused session closed with ${ended.reason}`);
    const turnedAway = await zhPhone.connect({ computerId: zhComputer.id, deviceId: zhDevice.id });
    const away = await expectClose(turnedAway, 4401, "a new session of the refused device");
    assert(away.reason === "device_refused", `a refused device was turned away with ${away.reason}`);
    await zerohead("connect", "allow", zhDevice.id);
    // The CLI writes only the data directory; the running server reads it every half second.
    await sleep(1_500);
    zh = await openZerohead();
    await zh.call("companies.list");
  });

  await check("after zerohead disconnect the device can no longer reach the computer", async () => {
    const said = await zerohead("disconnect");
    assert(said.includes("removed this computer"), `disconnect said: ${said}`);
    await expectClose(zh.channel, 4003, "the session of a disconnected computer");
    const connectsAfter = relayConnections();
    await sleep(3_000);
    assert(relayConnections() === connectsAfter, "the disconnected server connected to the relay again");
    assert((await zhPhone.listComputers()).length === 0, "the disconnected computer is still listed");
    const pass = await zhPhone.fetchAccessPass(zhComputer.id, zhDevice.id).catch((err: unknown) => err);
    assert(
      pass instanceof DeviceRequestError && pass.status === 404,
      `a pass was issued for a disconnected computer: ${String(pass)}`,
    );
    const status = await zerohead("connect", "status");
    assert(status.includes("Connect: not linked"), `status said: ${status}`);
  });

  await check("zerohead serve stops cleanly", async () => {
    await stopServe();
    assert(serve.exitCode === 0, `zerohead serve exited with ${serve.exitCode} ${serve.signalCode}\n${serveLog.slice(-1500)}`);
  });

  // --- Everything the service handled ---------------------------------------------
  await check("no plaintext of any request, answer, notice or push ever reached the service", async () => {
    assert(proxy.frames.length > 20 && secrets.length > 5, "too little was recorded to conclude anything");
    for (const value of secrets) {
      const where = appearsOnTheWire(value);
      assert(where === null, `plaintext reached the service in ${where}`);
    }
    // Every binary frame on a device socket is either a handshake or sequence-numbered ciphertext.
    for (const frame of proxy.frames.filter((f) => f.socket === "device" && f.binary)) {
      assert(frame.data[0] === 0x01 || frame.data.readUInt32BE(0) === 0, "an unexpected frame crossed a device socket");
    }
  });

  await check("everything stops, and the service is no longer listening", async () => {
    for (const step of cleanups.splice(1).reverse()) await step();
    for (const entry of computers) assert(entry.child.exitCode !== null || entry.child.signalCode !== null, "a computer is still running");
    assert(service.exitCode !== null || service.signalCode !== null, "the service is still running");
    const listening = await fetch(`http://127.0.0.1:${servicePort}/health`).then(
      () => true,
      () => false,
    );
    assert(!listening, "something still answers on the service port");
  });
}

main().catch((err: unknown) => {
  console.error(`\n${err instanceof Error ? err.message : String(err)}`);
  process.exitCode = 1;
});
