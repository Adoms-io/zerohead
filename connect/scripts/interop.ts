/**
 * Local end-to-end run of the Connect service, the Rust computer, and the device library.
 * Loopback only. Not part of CI. See connect/README.md.
 */
import { spawn, type ChildProcess } from "node:child_process";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { mkdir, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import http from "node:http";
import net from "node:net";
import type { Duplex } from "node:stream";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { signAccessPass } from "../src/crypto/access-pass.js";
import { base64UrlEncode, utf8Decode } from "../device/bytes.js";
import {
  DeviceChannel,
  DeviceClient,
  DeviceRequestError,
  MemoryKeyStore,
  MemoryPinStore,
  decodeJson,
  decryptWebPush,
  encodeJson,
} from "../device/index.js";
import { nodeSocketOpener } from "../device/node-socket.js";
import type { SocketHandlers } from "../device/socket.js";

const connectDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const repoRoot = path.resolve(connectDir, "..");
const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB9DC85B11";

type Capture = { where: string; bytes: Buffer };
type Hop = { method: string; path: string; body: string };
type Json = Record<string, unknown>;

const captures: Capture[] = [];
const computerHops: Hop[] = [];
let firstDeviceBinary: Buffer | null = null;
let armTamper = false;
let tamperCount = 0;

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function listen(server: http.Server): Promise<number> {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      if (!addr || typeof addr === "string") reject(new Error("listener has no port"));
      else resolve(addr.port);
    });
  });
}

async function freePort(): Promise<number> {
  const probe = net.createServer();
  const port = await new Promise<number>((resolve, reject) => {
    probe.once("error", reject);
    probe.listen(0, "127.0.0.1", () => {
      const addr = probe.address();
      if (!addr || typeof addr === "string") reject(new Error("probe has no port"));
      else resolve(addr.port);
    });
  });
  await new Promise<void>((resolve, reject) => probe.close((err) => (err ? reject(err) : resolve())));
  return port;
}

function assertClean(sentinels: string[]): void {
  for (const capture of captures) {
    const text = capture.bytes.toString("utf8");
    for (const sentinel of sentinels) {
      if (sentinel.length > 0 && text.includes(sentinel)) {
        throw new Error(`${capture.where} contained plaintext ${sentinel}`);
      }
    }
  }
}

function notePayload(where: string, bytes: Buffer): void {
  captures.push({ where, bytes: Buffer.from(bytes) });
}

function takeFrame(buf: Buffer): { opcode: number; payload: Buffer; rest: Buffer } | null {
  if (buf.length < 2) return null;
  const opcode = buf[0]! & 0x0f;
  const masked = (buf[1]! & 0x80) !== 0;
  let length = buf[1]! & 0x7f;
  let offset = 2;
  if (length === 126) {
    if (buf.length < 4) return null;
    length = buf.readUInt16BE(2);
    offset = 4;
  } else if (length === 127) {
    if (buf.length < 10) return null;
    const hi = buf.readUInt32BE(2);
    if (hi !== 0) throw new Error("websocket frame is too big");
    length = buf.readUInt32BE(6);
    offset = 10;
  }
  const maskLen = masked ? 4 : 0;
  if (buf.length < offset + maskLen + length) return null;
  const mask = masked ? buf.subarray(offset, offset + maskLen) : null;
  offset += maskLen;
  const payload = Buffer.from(buf.subarray(offset, offset + length));
  if (mask) {
    for (let i = 0; i < payload.length; i++) payload[i] = payload[i]! ^ mask[i % 4]!;
  }
  return { opcode, payload, rest: buf.subarray(offset + length) };
}

function encodeFrame(opcode: number, payload: Buffer, mask: boolean): Buffer {
  const length = payload.length;
  let header: Buffer;
  if (length < 126) header = Buffer.alloc(2);
  else if (length < 65536) {
    header = Buffer.alloc(4);
    header.writeUInt16BE(length, 2);
  } else {
    header = Buffer.alloc(10);
    header.writeUInt32BE(0, 2);
    header.writeUInt32BE(length, 6);
  }
  header[0] = 0x80 | opcode;
  header[1] = (mask ? 0x80 : 0) | (length < 126 ? length : length < 65536 ? 126 : 127);
  if (!mask) return Buffer.concat([header, payload]);
  const maskKey = randomBytes(4);
  const masked = Buffer.alloc(length);
  for (let i = 0; i < length; i++) masked[i] = payload[i]! ^ maskKey[i % 4]!;
  return Buffer.concat([header, maskKey, masked]);
}

function pump(
  socket: Duplex,
  initial: Buffer,
  onFrame: (opcode: number, payload: Buffer) => void,
): void {
  let buf = initial;
  const consume = () => {
    for (;;) {
      const parsed = takeFrame(buf);
      if (!parsed) return;
      buf = Buffer.from(parsed.rest);
      onFrame(parsed.opcode, parsed.payload);
    }
  };
  consume();
  socket.on("data", (chunk: Buffer) => {
    buf = buf.length === 0 ? chunk : Buffer.concat([buf, chunk]);
    consume();
  });
}

function readHeader(socket: Duplex): Promise<{ header: Buffer; rest: Buffer }> {
  return new Promise((resolve, reject) => {
    let buf = Buffer.alloc(0);
    const onData = (chunk: Buffer) => {
      buf = Buffer.concat([buf, chunk]);
      const split = buf.indexOf("\r\n\r\n");
      if (split < 0) return;
      socket.off("data", onData);
      resolve({ header: buf.subarray(0, split + 4), rest: Buffer.from(buf.subarray(split + 4)) });
    };
    socket.on("data", onData);
    socket.once("error", reject);
    socket.once("end", () => reject(new Error("upstream closed before the websocket handshake")));
  });
}

function startProxy(upstreamPort: number): http.Server {
  const upstreamHost = `127.0.0.1:${upstreamPort}`;
  const server = http.createServer((req, res) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => chunks.push(chunk));
    req.on("end", () => {
      const body = Buffer.concat(chunks);
      notePayload(`http ${req.method} ${req.url}`, body);
      const ua = req.headers["user-agent"];
      const uaText = Array.isArray(ua) ? ua.join(" ") : (ua ?? "");
      if (uaText.toLowerCase().includes("reqwest")) {
        computerHops.push({
          method: req.method ?? "",
          path: req.url ?? "",
          body: body.toString("utf8"),
        });
      }
      const headers = { ...req.headers, host: upstreamHost };
      delete headers["transfer-encoding"];
      headers["content-length"] = String(body.length);
      const upstream = http.request(
        {
          hostname: "127.0.0.1",
          port: upstreamPort,
          method: req.method,
          path: req.url,
          headers,
        },
        (upstreamRes) => {
          const responseChunks: Buffer[] = [];
          upstreamRes.on("data", (chunk: Buffer) => responseChunks.push(chunk));
          upstreamRes.on("end", () => {
            const responseBody = Buffer.concat(responseChunks);
            notePayload(`http ${upstreamRes.statusCode} ${req.url}`, responseBody);
            const responseHeaders = { ...upstreamRes.headers };
            delete responseHeaders["transfer-encoding"];
            responseHeaders["content-length"] = String(responseBody.length);
            res.writeHead(upstreamRes.statusCode ?? 502, responseHeaders);
            res.end(responseBody);
          });
        },
      );
      upstream.on("error", (err) => {
        res.writeHead(502, { "content-type": "text/plain" });
        res.end(String(err));
      });
      upstream.end(body);
    });
  });

  server.on("upgrade", (req, clientSocket, head) => {
    const role = (req.url ?? "").includes("/v1/relay/device/") ? "device" : "computer";
    const upstream = net.connect(upstreamPort, "127.0.0.1");
    const lines = [`Host: ${upstreamHost}`];
    for (const [key, value] of Object.entries(req.headers)) {
      if (key.toLowerCase() === "host" || value === undefined) continue;
      const items = Array.isArray(value) ? value : [value];
      for (const item of items) lines.push(`${key}: ${item}`);
    }
    const rawRequest = `GET ${req.url} HTTP/1.1\r\n${lines.join("\r\n")}\r\n\r\n`;
    upstream.write(rawRequest);
    const clientKey = req.headers["sec-websocket-key"];
    console.error(
      role,
      "upgrade key",
      clientKey,
      "request",
      rawRequest.replace(/authorization:[^\r\n]*/i, "authorization: <redacted>"),
    );
    let binaryCount = 0;
    void readHeader(upstream)
      .then(({ header, rest }) => {
        const acceptLine = header
          .toString("utf8")
          .split("\r\n")
          .find((line) => line.toLowerCase().startsWith("sec-websocket-accept:"));
        const accept = acceptLine?.slice(acceptLine.indexOf(":") + 1).trim();
        const expected =
          typeof clientKey === "string"
            ? createHash("sha1")
                .update(clientKey + "258EAFA5-E914-47DA-95CA-C5AB9DC85B11")
                .digest("base64")
            : "missing-key";
        console.error(role, "accept", accept, "expected", expected, accept === expected ? "MATCH" : "MISMATCH");
        clientSocket.write(header);
        pump(clientSocket, Buffer.from(head), (opcode, payload) => {
          let next = payload;
          if (role === "device" && opcode === 0x2) {
            if (!firstDeviceBinary) firstDeviceBinary = Buffer.from(payload);
            if (armTamper && binaryCount >= 1 && payload.length > 0) {
              next = Buffer.from(payload);
              next[next.length - 1] = next[next.length - 1]! ^ 0xff;
              armTamper = false;
              tamperCount += 1;
            }
            binaryCount += 1;
          }
          notePayload(`ws ${role} -> relay`, next);
          upstream.write(encodeFrame(opcode, next, true));
        });
        pump(upstream, rest, (opcode, payload) => {
          notePayload(`ws relay -> ${role}`, payload);
          clientSocket.write(encodeFrame(opcode, payload, false));
        });
      })
      .catch(() => {
        clientSocket.destroy();
        upstream.destroy();
      });
    clientSocket.on("error", () => upstream.destroy());
    upstream.on("error", () => clientSocket.destroy());
    clientSocket.on("end", () => upstream.end());
    upstream.on("end", () => clientSocket.end());
  });
  return server;
}

async function privateJwk(kid: string): Promise<string> {
  const pair = (await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  )) as CryptoKeyPair;
  const jwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
  return JSON.stringify({
    kty: jwk.kty,
    crv: jwk.crv,
    alg: "ES256",
    use: "sig",
    kid,
    x: jwk.x,
    y: jwk.y,
    d: jwk.d,
  });
}

async function p256PublicKey(): Promise<string> {
  const pair = (await crypto.subtle.generateKey(
    { name: "ECDH", namedCurve: "P-256" },
    true,
    ["deriveBits"],
  )) as CryptoKeyPair;
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  return base64UrlEncode(raw);
}

function spawnChecked(command: string, args: string[], cwd: string): Promise<void> {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd, stdio: ["ignore", "pipe", "pipe"] });
    let output = "";
    child.stdout?.on("data", (chunk: Buffer) => {
      output += chunk.toString();
    });
    child.stderr?.on("data", (chunk: Buffer) => {
      output += chunk.toString();
    });
    child.on("error", reject);
    child.on("exit", (code) => {
      if (code === 0) resolve();
      else reject(new Error(`${command} ${args.join(" ")} exited ${code}\n${output}`));
    });
  });
}

function track(proc: ChildProcess): {
  wait(name: string, timeoutMs: number): Promise<Json>;
  count(name: string): number;
  stderr(): string;
} {
  const pending = new Map<string, Array<(event: Json) => void>>();
  const queued: Json[] = [];
  const counts = new Map<string, number>();
  let stderr = "";
  let rest = "";
  const failWaiters = (message: string) => {
    for (const waiters of pending.values()) {
      while (waiters.length > 0) waiters.shift()?.({ event: "error", message });
    }
  };
  proc.stderr?.on("data", (chunk: Buffer) => {
    stderr += chunk.toString();
  });
  proc.stdout?.on("data", (chunk: Buffer) => {
    rest += chunk.toString();
    const lines = rest.split("\n");
    rest = lines.pop() ?? "";
    for (const line of lines) {
      if (line.trim().length === 0) continue;
      let event: Json;
      try {
        event = JSON.parse(line) as Json;
      } catch {
        failWaiters(`computer stdout was not JSON: ${line}`);
        continue;
      }
      const name = typeof event["event"] === "string" ? event["event"] : "";
      counts.set(name, (counts.get(name) ?? 0) + 1);
      const waiters = pending.get(name);
      const waiter = waiters?.shift();
      if (waiter) waiter(event);
      else queued.push(event);
      if (name === "error") failWaiters(String(event["message"] ?? "computer error"));
    }
  });
  proc.on("exit", (code) => {
    if (rest.trim().length > 0) queued.push({ event: "stdout", line: rest });
    failWaiters(`computer exited ${code} before the event\n${stderr.slice(-1500)}`);
  });
  return {
    count: (name) => counts.get(name) ?? 0,
    stderr: () => stderr,
    wait(name, timeoutMs) {
      if (name !== "error") {
        const failed = queued.find((event) => event["event"] === "error");
        if (failed) return Promise.reject(new Error(String(failed["message"] ?? "computer error")));
      }
      const index = queued.findIndex((event) => event["event"] === name);
      const found = index >= 0 ? queued.splice(index, 1)[0] : undefined;
      if (found) {
        if (found["event"] === "error" && name !== "error") {
          return Promise.reject(new Error(String(found["message"] ?? "computer error")));
        }
        return Promise.resolve(found);
      }
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          reject(new Error(`timed out waiting for ${name}\n${stderr.slice(-1500)}`));
        }, timeoutMs);
        const waiters = pending.get(name) ?? [];
        waiters.push((event) => {
          clearTimeout(timer);
          if (event["event"] === "error" && name !== "error") {
            reject(new Error(String(event["message"] ?? stderr.slice(-1500))));
            return;
          }
          resolve(event);
        });
        pending.set(name, waiters);
      });
    },
  };
}

function startComputer(args: string[]): ChildProcess {
  return spawn(
    "cargo",
    ["run", "-p", "zerohead-link", "--example", "interop_computer", "--", ...args],
    {
      cwd: repoRoot,
      env: { ...process.env, CARGO_BUILD_JOBS: "4" },
      stdio: ["pipe", "pipe", "pipe"],
    },
  );
}

async function jsonFetch(
  url: string,
  init: RequestInit,
): Promise<{ status: number; body: Json; sessionToken: string }> {
  const response = await fetch(url, init);
  const text = await response.text();
  notePayload(`fetch ${init.method ?? "GET"} ${url}`, Buffer.from(text));
  const body = text.length === 0 ? {} : (JSON.parse(text) as Json);
  const headerToken = response.headers.get("set-auth-token") ?? "";
  const bodyToken = typeof body["token"] === "string" ? body["token"] : "";
  return { status: response.status, body, sessionToken: headerToken || bodyToken };
}

function errorCode(body: Json): string {
  const error = body["error"];
  if (!error || typeof error !== "object") return "";
  const code = (error as Json)["code"];
  return typeof code === "string" ? code : "";
}

function errorResource(body: Json): string {
  const error = body["error"];
  if (!error || typeof error !== "object") return "";
  const details = (error as Json)["details"];
  if (!details || typeof details !== "object") return "";
  const resource = (details as Json)["resource"];
  return typeof resource === "string" ? resource : "";
}

async function expectClosed(channel: DeviceChannel, code: number): Promise<void> {
  const closed = await Promise.race([
    channel.closed,
    sleep(20_000).then(() => {
      throw new Error(`timed out waiting for close ${code}`);
    }),
  ]);
  if (closed.code !== code) {
    throw new Error(`expected close ${code}, got ${closed.code} ${closed.reason}`);
  }
}

async function readJson(channel: DeviceChannel): Promise<Json> {
  const bytes = await Promise.race([
    channel.receive(),
    sleep(20_000).then(() => {
      throw new Error("timed out waiting for a device message");
    }),
  ]);
  const value = decodeJson(bytes);
  if (!value || typeof value !== "object") throw new Error("device message was not JSON");
  return value as Json;
}

function hopsSince(mark: number): Hop[] {
  return computerHops.slice(mark);
}

async function main(): Promise<void> {
  const tmp = await mkdtemp(path.join(tmpdir(), "zerohead-connect-interop-"));
  const persist = path.join(tmp, "persist");
  const statePath = path.join(tmp, "computer.json");
  await mkdir(persist, { recursive: true });
  const devVarsPath = path.join(connectDir, ".dev.vars");
  const devVarsBackup = path.join(tmp, "dev-vars-backup");
  let restoreDevVars = false;
  const children: ChildProcess[] = [];
  let wrangler: ChildProcess | null = null;
  const servers: http.Server[] = [];

  const stop = async () => {
    for (const child of children) {
      if (child.exitCode === null && child.stdin && !child.stdin.destroyed) {
        child.stdin.write(`${JSON.stringify({ cmd: "shutdown" })}\n`);
      }
    }
    await sleep(300);
    for (const child of children) {
      if (child.exitCode === null) child.kill("SIGTERM");
    }
    if (wrangler?.pid) {
      try {
        process.kill(-wrangler.pid, "SIGTERM");
      } catch {
        wrangler.kill("SIGTERM");
      }
      await sleep(500);
      if (wrangler.exitCode === null) {
        try {
          process.kill(-wrangler.pid, "SIGKILL");
        } catch {
          wrangler.kill("SIGKILL");
        }
      }
    }
    await Promise.all(
      servers.map(
        (server) =>
          new Promise<void>((resolve) => {
            server.close(() => resolve());
          }),
      ),
    );
    await rm(devVarsPath, { force: true });
    if (restoreDevVars) await rename(devVarsBackup, devVarsPath).catch(() => undefined);
    await rm(tmp, { recursive: true, force: true });
  };

  try {
    const upstreamPort = await freePort();
    const liveProxy = startProxy(upstreamPort);
    servers.push(liveProxy);
    const proxyPort = await listen(liveProxy);
    const origin = `http://127.0.0.1:${proxyPort}`;

    const pushes: Buffer[] = [];
    const pushHeaders: http.IncomingHttpHeaders[] = [];
    const pushServer = http.createServer((req, res) => {
      const chunks: Buffer[] = [];
      req.on("data", (chunk: Buffer) => chunks.push(chunk));
      req.on("end", () => {
        pushes.push(Buffer.concat(chunks));
        pushHeaders.push(req.headers);
        res.writeHead(201, { "content-length": "0" });
        res.end();
      });
    });
    servers.push(pushServer);
    const pushPort = await listen(pushServer);
    const pushEndpoint = `http://127.0.0.1:${pushPort}/push/${randomUUID()}`;

    try {
      await readFile(devVarsPath);
      await rename(devVarsPath, devVarsBackup);
      restoreDevVars = true;
    } catch {
      restoreDevVars = false;
    }
    const accessPassJwk = await privateJwk(`interop-${Date.now()}`);
    const vapidJwk = await privateJwk("vapid-interop");
    const devVars = [
      "# Generated by connect/scripts/interop.ts. Do not commit.",
      `BETTER_AUTH_SECRET=${randomBytes(32).toString("hex")}`,
      `BETTER_AUTH_URL=${origin}`,
      `ACCESS_PASS_PRIVATE_KEY_JWK=${accessPassJwk}`,
      `VAPID_PRIVATE_KEY_JWK=${vapidJwk}`,
      "VAPID_SUBJECT=mailto:push@zerohead.example",
      "PUSH_ALLOW_LOOPBACK=1",
      "DEVICE_AUTH_POLL_INTERVAL=1s",
      "",
    ].join("\n");
    await writeFile(devVarsPath, devVars, { encoding: "utf8", mode: 0o600 });

    console.log("applying local migrations");
    await spawnChecked(
      "pnpm",
      [
        "exec",
        "wrangler",
        "d1",
        "migrations",
        "apply",
        "zerohead-connect",
        "--local",
        "--persist-to",
        persist,
        "--force",
      ],
      connectDir,
    );

    console.log("starting the local worker");
    let wranglerLog = "";
    wrangler = spawn(
      "pnpm",
      [
        "exec",
        "wrangler",
        "dev",
        "--ip",
        "127.0.0.1",
        "--port",
        String(upstreamPort),
        "--local",
        "--persist-to",
        persist,
        "--inspector-port",
        "0",
        "--show-interactive-dev-session",
        "false",
        "--log-level",
        "warn",
      ],
      {
        cwd: connectDir,
        detached: true,
        stdio: ["ignore", "pipe", "pipe"],
        env: { ...process.env, CI: "1", WRANGLER_SEND_METRICS: "false" },
      },
    );
    wrangler.stdout?.on("data", (chunk: Buffer) => {
      wranglerLog += chunk.toString();
    });
    wrangler.stderr?.on("data", (chunk: Buffer) => {
      wranglerLog += chunk.toString();
    });
    const healthDeadline = Date.now() + 45_000;
    let healthy = false;
    let lastHealth = "";
    while (Date.now() < healthDeadline) {
      if (wrangler.exitCode !== null) break;
      try {
        const response = await fetch(`http://127.0.0.1:${upstreamPort}/health`);
        if (response.ok) {
          healthy = true;
          break;
        }
        lastHealth = `status ${response.status}`;
      } catch (err) {
        lastHealth = err instanceof Error ? err.message : String(err);
      }
      await sleep(250);
    }
    if (!healthy) {
      throw new Error(`worker did not become healthy (${lastHealth})\n${wranglerLog.slice(-2000)}`);
    }

    const requestSentinel = `ZH-PLAINTEXT-REQUEST-${randomUUID()}`;
    const pushSentinel = `ZH-PLAINTEXT-PUSH-${randomUUID()}`;
    const answerSentinel = `answer:${requestSentinel}`;

    console.log("creating an account");
    const email = `interop-${randomUUID()}@example.com`;
    const signedUp = await jsonFetch(`${origin}/api/auth/sign-up/email`, {
      method: "POST",
      headers: { "content-type": "application/json", origin },
      body: JSON.stringify({ email, password: "Interop-password-1", name: "Interop" }),
    });
    if (signedUp.status !== 200) {
      throw new Error(`sign-up failed ${signedUp.status} ${JSON.stringify(signedUp.body)}`);
    }
    const signupUser = signedUp.body["user"];
    const userId =
      signupUser && typeof signupUser === "object" && typeof (signupUser as Json)["id"] === "string"
        ? ((signupUser as Json)["id"] as string)
        : "";
    const token = signedUp.sessionToken;
    if (!userId || !token) throw new Error("sign-up did not return a user and a session token");

    console.log("linking a computer");
    const computer = startComputer(["run", origin, statePath]);
    children.push(computer);
    const computerEvents = track(computer);
    const userCodeEvent = await computerEvents.wait("user_code", 120_000);
    const userCode = String(userCodeEvent["user_code"] ?? "");
    if (!userCode) throw new Error("computer did not print a user code");
    const approved = await jsonFetch(`${origin}/api/auth/device/approve`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: `Bearer ${token}`,
        origin,
        "sec-fetch-site": "same-origin",
      },
      body: JSON.stringify({ userCode }),
    });
    if (approved.status !== 200) {
      throw new Error(`approve failed ${approved.status} ${JSON.stringify(approved.body)}`);
    }
    const registered = await computerEvents.wait("registered", 30_000);
    const computerId = String(registered["computer_id"] ?? "");
    if (!computerId || registered["user_id"] !== userId) {
      throw new Error("computer registration did not match the signed-up account");
    }
    await computerEvents.wait("online", 30_000);

    console.log("opening a device session");
    const pins = new MemoryPinStore();
    const client = new DeviceClient({
      baseUrl: origin,
      keyStore: new MemoryKeyStore(),
      sessionToken: token,
      socketOpener: nodeSocketOpener,
      pins,
    });
    const device = await client.register("phone");
    const stored = await client.ensureKey();
    const channel = await client.openChannel({ computerId, deviceId: device.id });
    const notice = await readJson(channel);
    if (notice["kind"] !== "notice" || notice["body"] !== "ready") {
      throw new Error(`expected the computer's notice, got ${JSON.stringify(notice)}`);
    }
    await channel.send(encodeJson({ kind: "request", id: "1", body: requestSentinel }));
    const response = await readJson(channel);
    if (response["kind"] !== "response" || response["body"] !== answerSentinel) {
      throw new Error(`expected the computer's answer, got ${JSON.stringify(response)}`);
    }
    assertClean([requestSentinel, answerSentinel, pushSentinel]);

    console.log("delivering a push");
    const auth = randomBytes(16);
    await client.putPushSubscription(device.id, pushEndpoint);
    await channel.send(
      encodeJson({
        kind: "push_keys",
        endpoint: pushEndpoint,
        p256dh: stored.publicKeyB64,
        auth: base64UrlEncode(auth),
      }),
    );
    await computerEvents.wait("push_keys", 20_000);
    computer.stdin?.write(`${JSON.stringify({ cmd: "push", text: pushSentinel })}\n`);
    const pushEvent = await computerEvents.wait("push", 20_000);
    if (pushEvent["outcome"] !== "sent") throw new Error(`push was not sent: ${JSON.stringify(pushEvent)}`);
    if (pushes.length !== 1) throw new Error(`stand-in received ${pushes.length} pushes`);
    const pushHeader = pushHeaders[0];
    const authorization = String(pushHeader?.["authorization"] ?? "");
    if (!authorization.toLowerCase().startsWith("vapid ")) {
      throw new Error("stand-in did not receive a VAPID authorization header");
    }
    if (String(pushHeader?.["content-encoding"] ?? "") !== "aes128gcm") {
      throw new Error("stand-in body was not aes128gcm");
    }
    const decrypted = utf8Decode(
      await decryptWebPush(pushes[0]!, {
        privateKey: stored.pair.privateKey,
        publicKey: stored.publicKeyRaw,
        auth,
      }),
    );
    if (decrypted !== pushSentinel) throw new Error("decrypted push text did not match");
    const serviceSawPush = captures.some(
      (capture) => capture.where.includes("/v1/push/send") && capture.bytes.toString("utf8").includes(pushSentinel),
    );
    if (serviceSawPush) throw new Error("the service saw the push plaintext");
    assertClean([requestSentinel, answerSentinel, pushSentinel]);

    console.log("tampering with a ciphertext");
    armTamper = true;
    await channel.send(encodeJson({ kind: "request", id: "tamper", body: "ignored" }));
    await expectClosed(channel, 4400);
    if (tamperCount !== 1) throw new Error("the proxy did not tamper with a device frame");

    console.log("reconnecting, then replaying the handshake");
    const again = await client.openChannel({ computerId, deviceId: device.id });
    const againNotice = await readJson(again);
    if (againNotice["body"] !== "ready") throw new Error("reconnected session sent no notice");
    if (!firstDeviceBinary) throw new Error("the proxy did not record the handshake");
    const replayMark = computerHops.length;
    const replayClose = await sendRawHandshake(origin, computerId, device.id, token, firstDeviceBinary);
    if (replayClose.code !== 4401) {
      throw new Error(`replayed handshake closed ${replayClose.code} ${replayClose.reason}`);
    }
    if (hopsSince(replayMark).length !== 0) {
      throw new Error("the computer contacted the service while refusing a replayed handshake");
    }

    console.log("refusing a pass for another computer");
    const wrongAudMark = computerHops.length;
    const wrongAud = await signAccessPass({
      privateKeyJwkJson: accessPassJwk,
      issuer: origin,
      computerId: "00000000-0000-4000-8000-000000000099",
      userId,
      deviceId: device.id,
      devicePubHash: device.public_key_hash,
    });
    const wrongChannel = await client.openChannel({
      computerId,
      deviceId: device.id,
      accessPass: {
        token: wrongAud.token,
        expires_at: wrongAud.expiresAt,
        computer_id: computerId,
        computer_public_key: (await client.fetchAccessPass(device.id, computerId)).computer_public_key,
        device_id: device.id,
      },
    });
    await expectClosed(wrongChannel, 4401);
    if (hopsSince(wrongAudMark).length !== 0) {
      throw new Error("the computer contacted the service for a pass issued to another computer");
    }

    console.log("refusing an unknown signing key");
    const unknownMark = computerHops.length;
    const unknownKey = await privateJwk("unknown-kid");
    const unknown = await signAccessPass({
      privateKeyJwkJson: unknownKey,
      issuer: origin,
      computerId,
      userId,
      deviceId: device.id,
      devicePubHash: device.public_key_hash,
    });
    const realPass = await client.fetchAccessPass(device.id, computerId);
    const unknownChannel = await client.openChannel({
      computerId,
      deviceId: device.id,
      accessPass: {
        token: unknown.token,
        expires_at: unknown.expiresAt,
        computer_id: computerId,
        computer_public_key: realPass.computer_public_key,
        device_id: device.id,
      },
    });
    await expectClosed(unknownChannel, 4401);
    const unknownHops = hopsSince(unknownMark);
    const jwksHops = unknownHops.filter((hop) => hop.path.includes("/.well-known/jwks.json") && hop.method === "GET");
    const otherHops = unknownHops.filter((hop) => !hop.path.includes("/.well-known/jwks.json"));
    if (jwksHops.length > 1 || otherHops.length !== 0) {
      throw new Error(`unknown kid caused unexpected computer HTTP: ${JSON.stringify(unknownHops.map((hop) => hop.path))}`);
    }
    if (unknownHops.some((hop) => hop.path.includes(unknown.token) || hop.body.includes(unknown.token))) {
      throw new Error("the unknown-kid token was sent to the service by the computer");
    }

    console.log("refusing an expired pass");
    const expired = await client.fetchAccessPass(device.id, computerId);
    const expiredMark = computerHops.length;
    const waitMs = expired.expires_at + 1_500 - Date.now();
    if (waitMs > 0) await sleep(waitMs);
    const expiredChannel = await client.openChannel({
      computerId,
      deviceId: device.id,
      accessPass: expired,
    });
    await expectClosed(expiredChannel, 4401);
    if (hopsSince(expiredMark).length !== 0) {
      throw new Error("the computer contacted the service for an expired pass");
    }

    console.log("checking the free plan");
    const secondComputer = await jsonFetch(`${origin}/v1/computers`, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
      body: JSON.stringify({ name: "second", public_key: await p256PublicKey() }),
    });
    if (secondComputer.status !== 403 || errorCode(secondComputer.body) !== "plan_limit_exceeded" || errorResource(secondComputer.body) !== "computer") {
      throw new Error(`second computer was not refused: ${secondComputer.status} ${JSON.stringify(secondComputer.body)}`);
    }
    const secondDevice = await jsonFetch(`${origin}/v1/devices`, {
      method: "POST",
      headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
      body: JSON.stringify({ name: "other-phone", public_key: await p256PublicKey() }),
    });
    if (secondDevice.status !== 403 || errorCode(secondDevice.body) !== "plan_limit_exceeded" || errorResource(secondDevice.body) !== "device") {
      throw new Error(`second device was not refused: ${secondDevice.status} ${JSON.stringify(secondDevice.body)}`);
    }

    console.log("replacing the computer connection");
    again.close(1000, "normal_closure");
    const replacement = startComputer(["replace", statePath]);
    children.push(replacement);
    const replacementEvents = track(replacement);
    await replacementEvents.wait("online", 30_000);
    const replaced = await computerEvents.wait("replaced", 20_000);
    if (replaced["event"] !== "replaced") throw new Error("the first computer did not report replaced");
    const firstExit = await exitCode(computer, 10_000);
    if (firstExit !== 0) throw new Error(`replaced computer exited ${firstExit}`);
    if (computerEvents.count("online") !== 1 || computerEvents.count("offline") !== 0) {
      throw new Error(
        `replaced computer online=${computerEvents.count("online")} offline=${computerEvents.count("offline")} stderr=${computerEvents.stderr().slice(-500)}`,
      );
    }

    console.log("removing the device");
    const live = await client.openChannel({ computerId, deviceId: device.id });
    const liveNotice = await readJson(live);
    if (liveNotice["body"] !== "ready") throw new Error("replacement computer sent no notice");
    const removed = await jsonFetch(`${origin}/v1/devices/${encodeURIComponent(device.id)}`, {
      method: "DELETE",
      headers: { authorization: `Bearer ${token}` },
    });
    if (removed.status !== 200) throw new Error(`device delete failed ${removed.status}`);
    await expectClosed(live, 4004);
    let passError: unknown;
    try {
      await client.fetchAccessPass(device.id, computerId);
    } catch (err) {
      passError = err;
    }
    if (!(passError instanceof DeviceRequestError) || passError.status !== 404 || passError.code !== "device_not_found") {
      throw new Error(`removed device pass was not refused: ${String(passError)}`);
    }
    const upgrade = await new Promise<{ status: number; body: string }>((resolve, reject) => {
      const request = http.request(
        {
          hostname: "127.0.0.1",
          port: proxyPort,
          path: `/v1/relay/device/${encodeURIComponent(computerId)}?device_id=${encodeURIComponent(device.id)}`,
          method: "GET",
          headers: {
            Upgrade: "websocket",
            Connection: "Upgrade",
            "Sec-WebSocket-Version": "13",
            "Sec-WebSocket-Key": randomBytes(16).toString("base64"),
            Authorization: `Bearer ${token}`,
          },
        },
        (response) => {
          const chunks: Buffer[] = [];
          response.on("data", (chunk: Buffer) => chunks.push(chunk));
          response.on("end", () => {
            resolve({ status: response.statusCode ?? 0, body: Buffer.concat(chunks).toString("utf8") });
          });
        },
      );
      request.on("error", reject);
      request.end();
    });
    if (upgrade.status !== 403 || !upgrade.body.includes("device_not_registered")) {
      throw new Error(`removed device socket was not refused: ${upgrade.status} ${upgrade.body}`);
    }

    assertClean([requestSentinel, answerSentinel, pushSentinel]);
    console.log("interop ok");
  } finally {
    await stop();
  }
}

async function sendRawHandshake(
  origin: string,
  computerId: string,
  deviceId: string,
  token: string,
  handshake: Buffer,
): Promise<{ code: number; reason: string }> {
  const url = new URL(origin);
  url.protocol = "ws:";
  url.pathname = `/v1/relay/device/${encodeURIComponent(computerId)}`;
  url.search = `?device_id=${encodeURIComponent(deviceId)}`;
  return new Promise((resolve, reject) => {
    let done = false;
    const finish = (code: number, reason: string) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      resolve({ code, reason });
    };
    const timer = setTimeout(() => {
      if (!done) {
        done = true;
        reject(new Error("timed out waiting for the replayed handshake to close"));
      }
    }, 20_000);
    const handlers: SocketHandlers = {
      onOpen() {
        socket.send(handshake);
      },
      onBinary() {},
      onText() {},
      onClose(code, reason) {
        finish(code, reason);
      },
      onError() {
        finish(1006, "abnormal");
      },
    };
    const socket = nodeSocketOpener.open(url.toString(), { Authorization: `Bearer ${token}` }, handlers);
  });
}

function exitCode(proc: ChildProcess, timeoutMs: number): Promise<number | null> {
  if (proc.exitCode !== null) return Promise.resolve(proc.exitCode);
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error("timed out waiting for the computer to exit")), timeoutMs);
    proc.once("exit", (code) => {
      clearTimeout(timer);
      resolve(code);
    });
  });
}

main().catch((err: unknown) => {
  console.error(err instanceof Error ? err.stack ?? err.message : err);
  process.exitCode = 1;
});
