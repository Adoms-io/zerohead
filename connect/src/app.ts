import { Hono } from "hono";
import type { Context } from "hono";
import { createAuth } from "./auth.js";
import { buildJwks, signAccessPass } from "./crypto/access-pass.js";
import { getVapidPublicKeyBase64Url } from "./crypto/vapid.js";
import {
  authenticateComputer,
  deleteComputer,
  deleteDevice,
  deletePushSubscription,
  findDeviceCodeByUserCodeReadOnly,
  getAccountPlan,
  getAccountUsage,
  getComputerForUser,
  getDeviceForUser,
  listComputers,
  listDevices,
  listDevicesVisibleToComputer,
  registerComputer,
  registerDevice,
  renameComputer,
  touchComputerLastSeen,
  upsertPushSubscription,
} from "./db/repository.js";
import {
  authenticateDeviceCredential,
  cancelPairingCode,
  createPairingCode,
  DEVICE_CREDENTIAL_PREFIX,
  deletePairedDevice,
  formatPairingCode,
  getComputerById,
  getPairingStatus,
  redeemPairingCode,
} from "./db/pairing.js";
import type { ComputerRecord, DeviceRecord } from "./db/repository.js";
import type { Env } from "./env.js";
import { getIssuer } from "./env.js";
import { ConnectError, errorResponse } from "./errors.js";
import { serveApp } from "./hosted-app.js";
import { base64UrlDecode, constantTimeEqual, sha256Hex, utf8Encode } from "./crypto/encoding.js";
import {
  createHook,
  createWhatsappHook,
  deleteHook,
  deleteWhatsappHook,
  hookTarget,
  whatsappHookTarget,
} from "./hooks/db.js";
import {
  HOOK_MAX_BODY_BYTES,
  HOOK_MAX_HEADER_BYTES,
  sealHook,
  type HookHeaders,
} from "./hooks/seal.js";
import { confirmLink, getChoice, isLinkToken, optOut, tick, writeSignUpChoice } from "./marketing/record.js";
import {
  applyWebhook,
  resendSettings,
  sendConfirmation,
  syncOutbox,
  verifyWebhook,
  WEBHOOK_MAX_BODY_BYTES,
  type Confirmation,
  type ResendFetch,
} from "./marketing/resend.js";
import { devicePageHeaders, renderDeviceApprovalPage } from "./pages/device.js";
import { allowPushLoopback } from "./push/endpoint.js";
import { sendPushNotification } from "./push/relay.js";
import type { PushFetch } from "./push/relay.js";

export interface AppOptions {
  pushFetch?: PushFetch;
  /** Calls to Resend (plan/18). Tests give a stand-in; the service uses `fetch`. */
  resendFetch?: ResendFetch;
}

interface AuthenticatedUser {
  id: string;
  email: string;
  name: string;
}

function extractBearerToken(request: Request): string | null {
  const header = request.headers.get("authorization");
  if (!header) return null;
  if (header.slice(0, 7).toLowerCase() !== "bearer ") return null;
  const token = header.slice(7).trim();
  return token.length > 0 ? token : null;
}

async function requireUserSession(
  c: Context<{ Bindings: Env }>,
): Promise<AuthenticatedUser> {
  const auth = createAuth(c.env);
  const session = await auth.api.getSession({
    headers: c.req.raw.headers,
  });
  if (!session?.user) {
    throw new ConnectError(401, "unauthenticated", "Valid account session required");
  }
  return {
    id: session.user.id,
    email: session.user.email,
    name: session.user.name,
  };
}

async function requireComputerAuth(
  c: Context<{ Bindings: Env }>,
): Promise<ComputerRecord> {
  const token = extractBearerToken(c.req.raw);
  if (!token) {
    throw new ConnectError(401, "unauthenticated", "Computer bearer credential required");
  }
  const computer = await authenticateComputer(c.env.DB, token);
  if (!computer) {
    throw new ConnectError(401, "unauthenticated", "Invalid computer credential");
  }
  return computer;
}

async function parseJsonBody(c: Context): Promise<Record<string, unknown>> {
  let body: unknown;
  try {
    body = await c.req.json();
  } catch {
    throw new ConnectError(400, "invalid_json", "Request body must be valid JSON");
  }
  if (!body || typeof body !== "object" || Array.isArray(body)) {
    throw new ConnectError(400, "invalid_json", "Request body must be a JSON object");
  }
  return body as Record<string, unknown>;
}

function requireSameOrigin(c: Context<{ Bindings: Env }>): string {
  const expectedOrigin = new URL(getIssuer(c.env)).origin;
  const origin = c.req.header("origin");
  if (!origin || origin !== expectedOrigin) {
    throw new ConnectError(
      403,
      "invalid_origin",
      "Request Origin must match the Connect service origin",
    );
  }
  const secFetchSite = c.req.header("sec-fetch-site");
  if (secFetchSite && secFetchSite !== "same-origin") {
    throw new ConnectError(
      403,
      "invalid_origin",
      "Cross-site requests are not allowed for device authorization",
    );
  }
  return expectedOrigin;
}

/**
 * A request that may come from a page: it says where it comes from (a browser does; the computer
 * and scripts say nothing), or it carries the session cookie, which only a browser keeps. The
 * cookie alone counts, so a browser without Fetch Metadata, which sends neither header on a
 * same-origin `GET`, does not get the token either.
 */
function fromBrowser(request: Request): boolean {
  if (request.headers.has("origin") || request.headers.has("sec-fetch-site")) return true;
  const cookie = request.headers.get("cookie") ?? "";
  return cookie.split(";").some((part) => part.split("=")[0]!.trim().endsWith("session_token"));
}

/** The session token as a field of a JSON answer, at any depth. */
function dropTokens(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(dropTokens);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(([key]) => key !== "token")
        .map(([key, entry]) => [key, dropTokens(entry)]),
    );
  }
  return value;
}

/**
 * The session token is a bearer credential that works from anywhere, so a page's script must
 * not be able to read it: with it, `HttpOnly` on the cookie would protect nothing. For a request
 * that may come from a page (see `fromBrowser`), the token is taken out of the answers that carry it (sign-up,
 * sign-in, the session lookup) and the header that carries it is dropped. The page needs only the
 * cookie, which the browser sends by itself. The command-line sign-in gets its token from the
 * device-code route and says nothing of a browser, so it is not affected.
 */
async function withoutSessionToken(answer: Response): Promise<Response> {
  const headers = new Headers(answer.headers);
  headers.delete("set-auth-token");
  const exposed = headers.get("access-control-expose-headers");
  if (exposed) {
    headers.set(
      "access-control-expose-headers",
      exposed.split(",").map((name) => name.trim()).filter((name) => name.toLowerCase() !== "set-auth-token").join(", "),
    );
  }
  if (!(headers.get("content-type") ?? "").includes("application/json")) {
    return new Response(answer.body, { status: answer.status, statusText: answer.statusText, headers });
  }
  const text = await answer.text();
  let body = text;
  try {
    body = JSON.stringify(dropTokens(JSON.parse(text)));
  } catch {
    // Not JSON after all: passed on as it is.
  }
  headers.delete("content-length");
  return new Response(body, { status: answer.status, statusText: answer.statusText, headers });
}

function forwardSessionHeaders(req: Request): Headers {
  const headers = new Headers();
  const cookie = req.headers.get("cookie");
  if (cookie) headers.set("cookie", cookie);
  const authorization = req.headers.get("authorization");
  if (authorization) headers.set("authorization", authorization);
  return headers;
}


// --- Paired devices (PROTOCOL.md §10) ---

type PairedDevice = DeviceRecord & { computer_id: string };

/** The cookie that carries a paired browser's device credential. `__Host-` needs https. */
function deviceCookieName(env: Env): string {
  return getIssuer(env).startsWith("https:") ? "__Host-zh_device" : "zh_device";
}

function deviceCookie(env: Env, value: string, maxAgeSeconds: number): string {
  const secure = getIssuer(env).startsWith("https:") ? "; Secure" : "";
  return `${deviceCookieName(env)}=${value}; Path=/; HttpOnly; SameSite=Strict; Max-Age=${maxAgeSeconds}${secure}`;
}

/** A device credential in `Authorization: Bearer` (a script) or in the device cookie (a browser). */
function readDeviceCredential(c: Context<{ Bindings: Env }>): string | null {
  const bearer = extractBearerToken(c.req.raw);
  if (bearer?.startsWith(DEVICE_CREDENTIAL_PREFIX)) return bearer;
  const name = deviceCookieName(c.env);
  for (const part of (c.req.header("cookie") ?? "").split(";")) {
    const [key, ...value] = part.trim().split("=");
    if (key === name && value.length > 0) return value.join("=");
  }
  return null;
}

async function pairedDeviceOf(c: Context<{ Bindings: Env }>): Promise<PairedDevice | null> {
  const credential = readDeviceCredential(c);
  return credential ? authenticateDeviceCredential(c.env.DB, credential) : null;
}

async function requirePairedDevice(c: Context<{ Bindings: Env }>): Promise<PairedDevice> {
  const device = await pairedDeviceOf(c);
  if (!device) {
    throw new ConnectError(401, "unauthenticated", "Valid device credential required");
  }
  return device;
}

/**
 * Who is asking for something of `deviceId`: the paired device itself, with its credential, or
 * else an account session. `scopedTo` is the one computer a paired device is limited to; an
 * account session has none. A credential that is for another device is not an account.
 */
async function requireDeviceActor(
  c: Context<{ Bindings: Env }>,
  deviceId: string,
): Promise<{ userId: string; scopedTo: string | null }> {
  const paired = await pairedDeviceOf(c);
  if (paired && paired.id === deviceId) {
    return { userId: paired.user_id, scopedTo: paired.computer_id };
  }
  if (paired && extractBearerToken(c.req.raw)?.startsWith(DEVICE_CREDENTIAL_PREFIX)) {
    throw new ConnectError(404, "device_not_found", "Device not found");
  }
  const user = await requireUserSession(c);
  return { userId: user.id, scopedTo: null };
}

/** What a paired device sees of its computer. */
async function publicComputer(c: Context<{ Bindings: Env }>, computer: ComputerRecord) {
  const online = await c.env.COMPUTER_RELAY.getByName(computer.id).isComputerOnline();
  return {
    id: computer.id,
    name: computer.name,
    public_key: computer.public_key,
    last_seen_at: computer.last_seen_at,
    online,
  };
}

/** A device without the fields that are the service's own. */
function publicDevice(device: DeviceRecord) {
  return {
    id: device.id,
    name: device.name,
    public_key: device.public_key,
    public_key_hash: device.public_key_hash,
    computer_id: device.computer_id,
    created_at: device.created_at,
    updated_at: device.updated_at,
  };
}

function parseStoredTimestampMs(raw: string | number): number {
  if (typeof raw === "number") return raw;
  if (/^\d+$/.test(raw)) return Number(raw);
  return Date.parse(raw);
}

async function handleDeviceDecision(
  c: Context<{ Bindings: Env }>,
  action: "approve" | "deny",
): Promise<Response> {
  const expectedOrigin = requireSameOrigin(c);
  await requireUserSession(c);
  const body = await parseJsonBody(c);
  const userCode = body["userCode"];
  if (typeof userCode !== "string" || userCode.trim().length === 0) {
    throw new ConnectError(400, "invalid_request", "userCode is required");
  }
  const trimmedCode = userCode.trim();

  const auth = createAuth(c.env);
  const issuer = getIssuer(c.env);

  // Claim the pending device code only inside this CSRF-protected, authenticated POST handler.
  const claimRes = await auth.handler(
    new Request(
      `${issuer}/api/auth/device?user_code=${encodeURIComponent(trimmedCode)}`,
      {
        method: "GET",
        headers: forwardSessionHeaders(c.req.raw),
      },
    ),
  );
  if (!claimRes.ok) {
    return claimRes;
  }

  const actionHeaders = forwardSessionHeaders(c.req.raw);
  actionHeaders.set("content-type", "application/json");
  actionHeaders.set("origin", expectedOrigin);

  return auth.handler(
    new Request(`${issuer}/api/auth/device/${action}`, {
      method: "POST",
      headers: actionHeaders,
      body: JSON.stringify({ userCode: trimmedCode }),
    }),
  );
}

/** The whole body when it is at most `max` bytes, `null` when it is larger. */
async function readCappedBody(request: Request, max: number): Promise<Uint8Array | null> {
  const declared = Number(request.headers.get("content-length") ?? "0");
  if (Number.isFinite(declared) && declared > max) return null;
  if (!request.body) return new Uint8Array(0);
  const reader = request.body.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    total += value.byteLength;
    if (total > max) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const chunk of chunks) {
    out.set(chunk, at);
    at += chunk.byteLength;
  }
  return out;
}

/**
 * A sign-up may carry `marketing_opt_in` (PROTOCOL.md §13). The field is the service's own: it is
 * taken out here, so Better Auth never reads it, and only `true` is a ticked box. The request is
 * handed on with the rest of its body as it was.
 */
async function takeMarketingChoice(request: Request): Promise<{ request: Request; ticked: boolean }> {
  const text = await request.text();
  let body = text;
  let ticked = false;
  try {
    const parsed: unknown = JSON.parse(text);
    if (parsed && typeof parsed === "object" && !Array.isArray(parsed) && "marketing_opt_in" in parsed) {
      const { marketing_opt_in: choice, ...rest } = parsed as Record<string, unknown>;
      ticked = choice === true;
      body = JSON.stringify(rest);
    }
  } catch {
    // Not JSON: Better Auth says so.
  }
  const headers = new Headers(request.headers);
  headers.delete("content-length");
  return { request: new Request(request.url, { method: request.method, headers, body }), ticked };
}

/** What an account sees of its choice. `can_send` is false while the email service is not set up. */
async function marketingView(env: Env, userId: string) {
  return { ...(await getChoice(env.DB, userId)), can_send: resendSettings(env) !== null };
}

/** Work that goes on after the answer: the request does not wait for the email service. */
function later(c: Context<{ Bindings: Env }>, work: Promise<unknown>): void {
  const quiet = work.catch(() => console.error(JSON.stringify({ event: "marketing.later_failed" })));
  try {
    c.executionCtx.waitUntil(quiet);
  } catch {
    // No execution context (a test calling the app directly): the work runs on by itself.
  }
}

/** The network address a request came from, as the platform reports it. */
function clientAddress(c: Context<{ Bindings: Env }>): string {
  return c.req.header("cf-connecting-ip") ?? "unknown";
}

export function createApp(options: AppOptions = {}) {
  const resendFetch: ResendFetch = options.resendFetch ?? ((url, init) => fetch(url, init));
  // Not strict about a trailing slash: `/device/` and `/health/` are the service's routes too, and
  // must never fall through to the app's page.
  const app = new Hono<{ Bindings: Env }>({ strict: false });

  app.onError((err, _c) => {
    if (err instanceof ConnectError) {
      return errorResponse(err);
    }
    return errorResponse(new ConnectError(500, "internal_error", "Internal server error"));
  });

  // --- Where a /v1 request comes from ---
  // A browser says which origin a request comes from; a page on any other
  // origin must not be able to act with the owner's session cookie. The check
  // is made here, on the server, and does not rely on cookie attributes. A
  // client that is not a browser (the computer) sends neither header.
  app.use("/v1/*", async (c, next) => {
    const origin = c.req.header("origin");
    const site = c.req.header("sec-fetch-site");
    if (
      (origin !== undefined && origin !== new URL(getIssuer(c.env)).origin) ||
      (site !== undefined && site !== "same-origin" && site !== "none")
    ) {
      throw new ConnectError(
        403,
        "invalid_origin",
        "Request Origin must match the Connect service origin",
      );
    }
    await next();
  });

  // --- Health & discovery ---

  app.get("/health", (c) => {
    return c.json({ ok: true, service: "zerohead-connect" });
  });

  app.get("/.well-known/jwks.json", (c) => {
    const jwks = buildJwks(
      c.env.ACCESS_PASS_PRIVATE_KEY_JWK,
      c.env.ACCESS_PASS_EXTRA_PUBLIC_JWKS,
    );
    return c.json(jwks, 200, {
      "Cache-Control": "public, max-age=300",
    });
  });

  app.get("/v1/push/vapid-public-key", (c) => {
    const publicKey = getVapidPublicKeyBase64Url(c.env.VAPID_PRIVATE_KEY_JWK);
    return c.json({ vapid_public_key: publicKey }, 200, {
      "Cache-Control": "public, max-age=300",
    });
  });

  // --- Minimal browser approval page for RFC 8628 device-code flow ---

  app.get("/device", async (c) => {
    const userCode = c.req.query("user_code") ?? "";
    return c.html(
      renderDeviceApprovalPage(userCode),
      200,
      await devicePageHeaders(new URL(getIssuer(c.env)).origin),
    );
  });

  // --- Device-code CSRF protection & read-only/POST handlers ---
  // Block Better Auth's GET /api/auth/device route which claims a pending code
  // on GET (without CSRF origin protection). Claiming happens exclusively inside
  // the same-origin, session-checked POST /approve and /deny handlers below.

  const rejectDirectDeviceEndpoint = () =>
    errorResponse(
      new ConnectError(
        405,
        "method_not_allowed",
        "Direct access to /api/auth/device is disabled; use same-origin POST /api/auth/device/verify, /approve, or /deny",
      ),
    );

  app.all("/api/auth/device", rejectDirectDeviceEndpoint);
  app.all("/api/auth/device/", rejectDirectDeviceEndpoint);

  app.post("/api/auth/device/verify", async (c) => {
    requireSameOrigin(c);
    const user = await requireUserSession(c);
    const body = await parseJsonBody(c);
    const userCode = body["userCode"];
    if (typeof userCode !== "string" || userCode.trim().length === 0) {
      throw new ConnectError(400, "invalid_request", "userCode is required");
    }

    const row = await findDeviceCodeByUserCodeReadOnly(c.env.DB, userCode.trim());
    if (!row) {
      return c.json(
        { error: "invalid_request", error_description: "Invalid user code" },
        400,
        { "Cache-Control": "no-store" },
      );
    }
    if (parseStoredTimestampMs(row.expiresAt) < Date.now()) {
      return c.json(
        { error: "expired_token", error_description: "Device code has expired" },
        400,
        { "Cache-Control": "no-store" },
      );
    }
    if (row.userId !== null && row.userId !== user.id) {
      return c.json(
        {
          error: "access_denied",
          error_description: "You are not authorized to inspect this device code",
        },
        403,
        { "Cache-Control": "no-store" },
      );
    }

    return c.json(
      {
        user_code: row.userCode,
        status: row.status,
        client_id: row.clientId,
        scope: row.scope,
      },
      200,
      { "Cache-Control": "no-store" },
    );
  });

  app.post("/api/auth/device/approve", (c) => handleDeviceDecision(c, "approve"));
  app.post("/api/auth/device/deny", (c) => handleDeviceDecision(c, "deny"));

  // --- Better Auth routes ---

  app.all("/api/auth/*", async (c) => {
    const normalizedPath = new URL(c.req.url).pathname.replace(/\/+$/, "");
    if (normalizedPath === "/api/auth/device") {
      return rejectDirectDeviceEndpoint();
    }
    // A sign-up writes the new account's choice about email in the same request (plan/18 §3).
    const signUp = c.req.method === "POST" && normalizedPath === "/api/auth/sign-up/email";
    const taken = signUp ? await takeMarketingChoice(c.req.raw) : { request: c.req.raw, ticked: false };
    let created: { id: string; email: string } | null = null;
    const auth = createAuth(
      c.env,
      signUp
        ? {
            onUserCreated: async (user) => {
              await writeSignUpChoice(c.env.DB, user.id, taken.ticked, Date.now());
              created = user;
            },
          }
        : {},
    );
    const answer = await auth.handler(taken.request);
    // A ticked box is pending until the address confirms it: one email, sent after the answer.
    const pending = created as { id: string; email: string } | null;
    if (taken.ticked && pending && answer.ok) {
      later(c, sendConfirmation(c.env, resendFetch, pending, clientAddress(c)));
    }
    return fromBrowser(c.req.raw) ? withoutSessionToken(answer) : answer;
  });

  // --- Email about zerohead: the account's own choice (PROTOCOL.md §13) ---

  app.get("/v1/me/marketing", async (c) => {
    const user = await requireUserSession(c);
    return c.json({ marketing: await marketingView(c.env, user.id) }, 200, { "Cache-Control": "no-store" });
  });

  app.put("/v1/me/marketing", async (c) => {
    const user = await requireUserSession(c);
    const body = await parseJsonBody(c);
    const optIn = body["opt_in"];
    if (typeof optIn !== "boolean") {
      throw new ConnectError(400, "invalid_request", "opt_in must be true or false");
    }
    const now = Date.now();
    let confirmation: Confirmation | null = null;
    if (optIn) {
      // A tick is only ever pending: the address confirms it from an email (plan/18 §4).
      if (await tick(c.env.DB, user.id, now)) {
        const sent = (await sendConfirmation(c.env, resendFetch, user, clientAddress(c), now)).confirmation;
        // Opted out again before the email was made: none was due, and the answer shows the choice.
        confirmation = sent === "not_pending" ? null : sent;
      }
    } else if (await optOut(c.env.DB, user.id, now)) {
      // Opting out is done; telling the email service is tried now and again until it takes it.
      later(c, syncOutbox(c.env, resendFetch, { email: user.email.toLowerCase(), now }));
    }
    return c.json({ marketing: await marketingView(c.env, user.id), confirmation }, 200, {
      "Cache-Control": "no-store",
    });
  });

  // "Send it again": a new link for a choice that is still pending, under the same limits.
  app.post("/v1/me/marketing/resend", async (c) => {
    const user = await requireUserSession(c);
    if ((await getChoice(c.env.DB, user.id)).status !== "pending") {
      throw new ConnectError(409, "not_pending", "There is nothing to confirm");
    }
    const sent = await sendConfirmation(c.env, resendFetch, user, clientAddress(c));
    if (sent.confirmation === "not_pending") {
      throw new ConnectError(409, "not_pending", "There is nothing to confirm");
    }
    if (sent.confirmation === "limited") {
      throw new ConnectError(429, "rate_limited", "Too many confirmation emails. Try again later.", {
        retry_after_s: Math.ceil((sent.retryAfterMs ?? 0) / 1000),
      });
    }
    return c.json(
      { marketing: await marketingView(c.env, user.id), confirmation: sent.confirmation },
      200,
      { "Cache-Control": "no-store" },
    );
  });

  // The press on a confirmation link. The token is the link's own; no session is needed. Always
  // 200 with the outcome in words, so the page that asks logs no failed request.
  app.post("/v1/marketing/confirm", async (c) => {
    const token = (await parseJsonBody(c))["token"];
    if (!isLinkToken(token)) {
      throw new ConnectError(400, "invalid_request", "token is required");
    }
    const now = Date.now();
    const pressed = await confirmLink(c.env.DB, token, now);
    if (pressed.result === "confirmed" && pressed.email) {
      later(c, syncOutbox(c.env, resendFetch, { email: pressed.email, now }));
    }
    return c.json({ result: pressed.result }, 200, { "Cache-Control": "no-store" });
  });

  // Resend's webhook (PROTOCOL.md §13.4). Public and signed: nothing is read before the
  // signature holds, and it can only turn a choice off.
  app.post("/webhooks/resend", async (c) => {
    const settings = resendSettings(c.env);
    if (!settings) throw new ConnectError(404, "not_found", "Not found");
    const body = await readCappedBody(c.req.raw, WEBHOOK_MAX_BODY_BYTES);
    if (!body) throw new ConnectError(413, "payload_too_large", "The body is larger than the limit");
    const now = Date.now();
    const message = await verifyWebhook(settings.webhookSecret, c.req.raw.headers, body, now);
    if (!message) throw new ConnectError(401, "invalid_signature", "The signature or its time is not valid");
    const applied = await applyWebhook(c.env.DB, message.id, body, now);
    if (applied.email) later(c, syncOutbox(c.env, resendFetch, { email: applied.email, now }));
    return c.json({ received: true, ...(applied.duplicate ? { duplicate: true } : {}) });
  });
  app.all("/webhooks/*", () => {
    throw new ConnectError(404, "not_found", "Not found");
  });

  // --- Account & plan info ---

  app.get("/v1/me", async (c) => {
    const user = await requireUserSession(c);
    const [plan, usage] = await Promise.all([
      getAccountPlan(c.env.DB, user.id),
      getAccountUsage(c.env.DB, user.id),
    ]);
    return c.json({ user, plan, usage });
  });

  // --- Computers (linking, listing, renaming, unlinking) ---

  app.post("/v1/computers", async (c) => {
    const user = await requireUserSession(c);
    const body = await parseJsonBody(c);
    const { computer, credential } = await registerComputer(c.env.DB, {
      userId: user.id,
      name: body["name"],
      publicKey: body["public_key"],
    });
    return c.json({ computer, credential }, 201);
  });

  app.get("/v1/computers", async (c) => {
    const user = await requireUserSession(c);
    const computers = await listComputers(c.env.DB, user.id);
    const enriched = await Promise.all(
      computers.map(async (comp) => {
        const stub = c.env.COMPUTER_RELAY.getByName(comp.id);
        const online = await stub.isComputerOnline();
        return { ...comp, online };
      }),
    );
    return c.json({ computers: enriched });
  });

  app.get("/v1/computers/me", async (c) => {
    const computer = await requireComputerAuth(c);
    return c.json({ computer });
  });

  // The computer unlinks itself with its own credential, so its owner can cut it off from the
  // computer alone, without an account session (PROTOCOL.md §4.3). Registered before
  // `/v1/computers/:computerId`, which takes only an account session.
  app.delete("/v1/computers/me", async (c) => {
    const computer = await requireComputerAuth(c);
    await deleteComputer(c.env.DB, computer.user_id, computer.id);
    await c.env.COMPUTER_RELAY.getByName(computer.id).unlink();
    return c.json({ unlinked: true, computer_id: computer.id });
  });

  // The names the account's devices were registered under, so the computer can show them.
  app.get("/v1/computers/me/devices", async (c) => {
    const computer = await requireComputerAuth(c);
    const devices = await listDevicesVisibleToComputer(c.env.DB, computer.user_id, computer.id);
    return c.json({
      devices: devices.map((device) => ({ id: device.id, name: device.name })),
    });
  });

  // --- Pairing by code: the computer's side (PROTOCOL.md §10) ---

  app.post("/v1/computers/me/pairing-codes", async (c) => {
    const computer = await requireComputerAuth(c);
    const created = await createPairingCode(c.env, computer);
    return c.json(
      {
        pairing: {
          id: created.id,
          code: formatPairingCode(created.code),
          expires_at: created.expires_at,
        },
      },
      201,
      { "Cache-Control": "no-store" },
    );
  });

  app.get("/v1/computers/me/pairing-codes/:pairingId", async (c) => {
    const computer = await requireComputerAuth(c);
    const status = await getPairingStatus(c.env.DB, computer.id, c.req.param("pairingId"));
    if (!status) throw new ConnectError(404, "pairing_not_found", "Pairing code not found");
    return c.json({ pairing: status }, 200, { "Cache-Control": "no-store" });
  });

  app.delete("/v1/computers/me/pairing-codes/:pairingId", async (c) => {
    const computer = await requireComputerAuth(c);
    const cancelled = await cancelPairingCode(c.env.DB, computer.id, c.req.param("pairingId"));
    return c.json({ cancelled });
  });

  // Removes a device paired to this computer, so its credential stops working at once.
  app.delete("/v1/computers/me/devices/:deviceId", async (c) => {
    const computer = await requireComputerAuth(c);
    const deviceId = c.req.param("deviceId");
    if (!(await deletePairedDevice(c.env.DB, computer.id, deviceId))) {
      throw new ConnectError(404, "device_not_found", "Device not found");
    }
    await c.env.COMPUTER_RELAY.getByName(computer.id).disconnectDevice(deviceId);
    return c.json({ removed: true, device_id: deviceId });
  });

  // --- Hook address for Composio triggers: the computer's side (PROTOCOL.md §12.1) ---

  app.post("/v1/computers/me/hook", async (c) => {
    const computer = await requireComputerAuth(c);
    const { token, created_at } = await createHook(c.env.DB, computer.id);
    return c.json(
      { hook: { url: `${getIssuer(c.env)}/hooks/${computer.id}/${token}`, created_at } },
      201,
      { "Cache-Control": "no-store" },
    );
  });

  app.delete("/v1/computers/me/hook", async (c) => {
    const computer = await requireComputerAuth(c);
    const removed = await deleteHook(c.env.DB, computer.id);
    await c.env.COMPUTER_RELAY.getByName(computer.id).clearHooks();
    return c.json({ removed });
  });

  // --- Separate hook address for WhatsApp Cloud API webhooks (PROTOCOL.md §12.6) ---

  app.post("/v1/computers/me/hooks/whatsapp", async (c) => {
    const computer = await requireComputerAuth(c);
    const body = await parseJsonBody(c);
    const verifyToken = body["verify_token"];
    if (
      typeof verifyToken !== "string" ||
      verifyToken.trim().length === 0 ||
      utf8Encode(verifyToken).byteLength > HOOK_MAX_HEADER_BYTES
    ) {
      throw new ConnectError(400, "invalid_request", "verify_token is required");
    }
    const { token, created_at } = await createWhatsappHook(
      c.env.DB,
      computer.id,
      verifyToken.trim(),
    );
    return c.json(
      { hook: { url: `${getIssuer(c.env)}/hooks/whatsapp/${computer.id}/${token}`, created_at } },
      201,
      { "Cache-Control": "no-store" },
    );
  });

  app.delete("/v1/computers/me/hooks/whatsapp", async (c) => {
    const computer = await requireComputerAuth(c);
    const removed = await deleteWhatsappHook(c.env.DB, computer.id);
    return c.json({ removed });
  });

  // --- Pairing by code: the device's side ---

  app.post("/v1/pairing/redeem", async (c) => {
    const body = await parseJsonBody(c);
    const redeemed = await redeemPairingCode(c.env, {
      code: body["code"],
      name: body["name"],
      publicKey: body["public_key"],
      address: c.req.header("cf-connecting-ip") ?? "unknown",
    });
    const payload = {
      device: publicDevice(redeemed.device),
      computer: await publicComputer(c, redeemed.computer),
    };
    c.header("Cache-Control", "no-store");
    // A browser keeps the credential in a cookie its scripts cannot read, and is not given it.
    // A script (not a page) is given it to keep.
    if (fromBrowser(c.req.raw)) {
      c.header("Set-Cookie", deviceCookie(c.env, redeemed.credential, 365 * 24 * 60 * 60));
      return c.json(payload, 201);
    }
    return c.json({ ...payload, credential: redeemed.credential }, 201);
  });

  // Who this browser is, if it was paired: always 200, so a page that is not paired makes no
  // failed request.
  app.get("/v1/pairing/session", async (c) => {
    c.header("Cache-Control", "no-store");
    const device = await pairedDeviceOf(c);
    const computer = device ? await getComputerById(c.env.DB, device.computer_id) : null;
    if (!device || !computer) {
      if (readDeviceCredential(c) && !extractBearerToken(c.req.raw)) {
        c.header("Set-Cookie", deviceCookie(c.env, "", 0));
      }
      return c.json({ paired: null });
    }
    return c.json({
      paired: { device: publicDevice(device), computer: await publicComputer(c, computer) },
    });
  });

  // A paired device removes itself. Registered before `/v1/devices/:deviceId`.
  app.delete("/v1/devices/me", async (c) => {
    const device = await requirePairedDevice(c);
    await deleteDevice(c.env.DB, device.user_id, device.id);
    await c.env.COMPUTER_RELAY.getByName(device.computer_id).disconnectDevice(device.id);
    c.header("Set-Cookie", deviceCookie(c.env, "", 0));
    return c.json({ removed: true, device_id: device.id });
  });

  app.get("/v1/computers/:computerId/status", async (c) => {
    const user = await requireUserSession(c);
    const computerId = c.req.param("computerId");
    const computer = await getComputerForUser(c.env.DB, user.id, computerId);
    if (!computer) {
      throw new ConnectError(404, "computer_not_found", "Computer not found");
    }
    const stub = c.env.COMPUTER_RELAY.getByName(computer.id);
    const status = await stub.getStatus();
    return c.json({
      computer_id: computer.id,
      online: status.online,
      device_connections: status.device_connections,
    });
  });

  app.patch("/v1/computers/:computerId", async (c) => {
    const user = await requireUserSession(c);
    const computerId = c.req.param("computerId");
    const body = await parseJsonBody(c);
    const computer = await renameComputer(c.env.DB, user.id, computerId, body["name"]);
    return c.json({ computer });
  });

  app.delete("/v1/computers/:computerId", async (c) => {
    const user = await requireUserSession(c);
    const computerId = c.req.param("computerId");
    const deleted = await deleteComputer(c.env.DB, user.id, computerId);
    if (!deleted) {
      throw new ConnectError(404, "computer_not_found", "Computer not found");
    }
    const stub = c.env.COMPUTER_RELAY.getByName(computerId);
    await stub.unlink();
    return c.json({ unlinked: true, computer_id: computerId });
  });

  // --- Access passes ---

  app.post("/v1/computers/:computerId/access-pass", async (c) => {
    const computerId = c.req.param("computerId");
    const body = await parseJsonBody(c);
    const deviceId = body["device_id"];

    if (typeof deviceId !== "string" || deviceId.trim().length === 0) {
      throw new ConnectError(400, "invalid_request", "device_id is required");
    }
    const actor = await requireDeviceActor(c, deviceId);
    const user = { id: actor.userId };

    const [computer, device] = await Promise.all([
      getComputerForUser(c.env.DB, user.id, computerId),
      getDeviceForUser(c.env.DB, user.id, deviceId),
    ]);

    if (!computer || (actor.scopedTo !== null && actor.scopedTo !== computer.id)) {
      throw new ConnectError(404, "computer_not_found", "Computer not found");
    }
    // A device paired to one computer has no pass for another.
    if (!device || (device.computer_id !== null && device.computer_id !== computer.id)) {
      throw new ConnectError(404, "device_not_found", "Device not found");
    }

    const signed = await signAccessPass({
      privateKeyJwkJson: c.env.ACCESS_PASS_PRIVATE_KEY_JWK,
      issuer: getIssuer(c.env),
      computerId: computer.id,
      userId: user.id,
      deviceId: device.id,
      devicePubHash: device.public_key_hash,
    });

    return c.json(
      {
        token: signed.token,
        expires_at: signed.expiresAt,
        computer_id: computer.id,
        computer_public_key: computer.public_key,
        device_id: device.id,
      },
      200,
      { "Cache-Control": "no-store" },
    );
  });

  // --- Devices ---

  app.post("/v1/devices", async (c) => {
    const user = await requireUserSession(c);
    const body = await parseJsonBody(c);
    const device = await registerDevice(c.env.DB, {
      userId: user.id,
      name: body["name"],
      publicKey: body["public_key"],
    });
    return c.json({ device }, 201);
  });

  app.get("/v1/devices", async (c) => {
    const user = await requireUserSession(c);
    const devices = await listDevices(c.env.DB, user.id);
    return c.json({ devices });
  });

  app.delete("/v1/devices/:deviceId", async (c) => {
    const user = await requireUserSession(c);
    const deviceId = c.req.param("deviceId");
    const deleted = await deleteDevice(c.env.DB, user.id, deviceId);
    if (!deleted) {
      throw new ConnectError(404, "device_not_found", "Device not found");
    }

    // Disconnect any live relay sockets belonging to the removed device.
    const computers = await listComputers(c.env.DB, user.id);
    await Promise.all(
      computers.map((comp) =>
        c.env.COMPUTER_RELAY.getByName(comp.id).disconnectDevice(deviceId),
      ),
    );

    return c.json({ removed: true, device_id: deviceId });
  });

  // --- Push subscriptions & relay ---

  app.put("/v1/devices/:deviceId/push-subscription", async (c) => {
    const deviceId = c.req.param("deviceId");
    const user = { id: (await requireDeviceActor(c, deviceId)).userId };
    const body = await parseJsonBody(c);
    const subscription = await upsertPushSubscription(c.env.DB, {
      userId: user.id,
      deviceId,
      endpoint: body["endpoint"],
      extraAllowedHosts: c.env.PUSH_ALLOWED_EXTRA_HOSTS,
      allowLoopback: allowPushLoopback(c.env.PUSH_ALLOW_LOOPBACK),
    });
    return c.json({
      device_id: subscription.device_id,
      endpoint: subscription.endpoint,
      updated_at: subscription.updated_at,
    });
  });

  app.delete("/v1/devices/:deviceId/push-subscription", async (c) => {
    const deviceId = c.req.param("deviceId");
    const user = { id: (await requireDeviceActor(c, deviceId)).userId };
    const deleted = await deletePushSubscription(c.env.DB, user.id, deviceId);
    if (!deleted) {
      throw new ConnectError(
        404,
        "push_subscription_not_found",
        "Push subscription not found",
      );
    }
    return c.json({ removed: true, device_id: deviceId });
  });

  app.post("/v1/push/send", async (c) => {
    const computer = await requireComputerAuth(c);
    const body = await parseJsonBody(c);
    const result = await sendPushNotification({
      env: c.env,
      userId: computer.user_id,
      computerId: computer.id,
      deviceId: body["device_id"],
      ciphertext: body["ciphertext"],
      ttl: body["ttl"],
      urgency: body["urgency"],
      pushFetch: options.pushFetch,
    });
    return c.json(result);
  });

  // --- WebSocket Relay ---

  app.get("/v1/relay/computer", async (c) => {
    if (c.req.header("upgrade")?.toLowerCase() !== "websocket") {
      throw new ConnectError(426, "upgrade_required", "WebSocket upgrade required");
    }
    const computer = await requireComputerAuth(c);
    await touchComputerLastSeen(c.env.DB, computer.id);

    const stub = c.env.COMPUTER_RELAY.getByName(computer.id);
    const headers = new Headers(c.req.raw.headers);
    headers.set("x-relay-role", "computer");
    headers.set("x-relay-computer-id", computer.id);
    headers.delete("x-relay-device-id");

    return stub.fetch(new Request(c.req.url, { headers }));
  });

  app.get("/v1/relay/device/:computerId", async (c) => {
    if (c.req.header("upgrade")?.toLowerCase() !== "websocket") {
      throw new ConnectError(426, "upgrade_required", "WebSocket upgrade required");
    }
    const computerId = c.req.param("computerId");
    const deviceId =
      c.req.query("device_id") ?? c.req.header("x-zerohead-device-id") ?? "";

    if (!deviceId) {
      // The caller is named first, so the missing ID is not told to a stranger.
      await requireDeviceActor(c, "");
      throw new ConnectError(
        400,
        "invalid_request",
        "device_id query parameter or X-Zerohead-Device-Id header is required",
      );
    }
    const actor = await requireDeviceActor(c, deviceId);
    const user = { id: actor.userId };

    const [computer, device] = await Promise.all([
      getComputerForUser(c.env.DB, user.id, computerId),
      getDeviceForUser(c.env.DB, user.id, deviceId),
    ]);

    if (!computer || (actor.scopedTo !== null && actor.scopedTo !== computer.id)) {
      throw new ConnectError(404, "computer_not_found", "Computer not found");
    }
    if (!device || (device.computer_id !== null && device.computer_id !== computer.id)) {
      throw new ConnectError(403, "device_not_registered", "Device is not registered to this account");
    }

    const stub = c.env.COMPUTER_RELAY.getByName(computer.id);
    const headers = new Headers(c.req.raw.headers);
    headers.set("x-relay-role", "device");
    headers.set("x-relay-computer-id", computer.id);
    headers.set("x-relay-device-id", device.id);

    return stub.fetch(new Request(c.req.url, { headers }));
  });

  // --- Hook deliveries (PROTOCOL.md §12.2 & §12.6) ---
  // Public: whoever holds the address may post. The body is never parsed: it is sealed to the
  // computer at once with the signature headers and the arrival time, and only the ciphertext
  // is kept until the computer takes it.
  app.get("/hooks/whatsapp/:computerId/:token", async (c) => {
    const notFound = new ConnectError(404, "hook_not_found", "No hook at this address");
    const computerId = c.req.param("computerId");
    const target = await whatsappHookTarget(c.env.DB, computerId, c.req.param("token"));
    if (!target) throw notFound;

    const mode = c.req.query("hub.mode");
    const verifyToken = c.req.query("hub.verify_token");
    const challenge = c.req.query("hub.challenge");
    if (
      mode !== "subscribe" ||
      typeof verifyToken !== "string" ||
      typeof challenge !== "string" ||
      challenge.length === 0 ||
      utf8Encode(challenge).byteLength > HOOK_MAX_HEADER_BYTES
    ) {
      throw new ConnectError(403, "invalid_verify_token", "Invalid webhook verification request");
    }
    const hash = await sha256Hex(verifyToken);
    if (!constantTimeEqual(utf8Encode(target.verify_token_hash), utf8Encode(hash))) {
      throw new ConnectError(403, "invalid_verify_token", "Invalid webhook verify token");
    }
    return c.text(challenge, 200);
  });

  app.post("/hooks/whatsapp/:computerId/:token", async (c) => {
    const notFound = new ConnectError(404, "hook_not_found", "No hook at this address");
    const computerId = c.req.param("computerId");
    const target = await whatsappHookTarget(c.env.DB, computerId, c.req.param("token"));
    if (!target) throw notFound;

    const sig = c.req.header("x-hub-signature-256") ?? null;
    if (sig !== null && utf8Encode(sig).byteLength > HOOK_MAX_HEADER_BYTES) {
      throw new ConnectError(400, "invalid_request", "A webhook header is too long");
    }
    const headers: HookHeaders = {
      received_at: Date.now(),
      webhook_id: null,
      webhook_timestamp: null,
      webhook_signature: sig,
    };
    const body = await readCappedBody(c.req.raw, HOOK_MAX_BODY_BYTES);
    if (!body) {
      throw new ConnectError(413, "payload_too_large", "The body is larger than the limit");
    }
    const sealed = await sealHook(base64UrlDecode(target.public_key), computerId, headers, body);
    const queued = await c.env.COMPUTER_RELAY.getByName(computerId).enqueueHook(
      sealed,
      headers.received_at,
    );
    if (!queued) {
      throw new ConnectError(429, "queue_full", "Too many deliveries are waiting for this computer", {
        retry_after_s: 60,
      });
    }
    return c.json({ received: true });
  });

  app.post("/hooks/:computerId/:token", async (c) => {
    const notFound = new ConnectError(404, "hook_not_found", "No hook at this address");
    const computerId = c.req.param("computerId");
    const target = await hookTarget(c.env.DB, computerId, c.req.param("token"));
    if (!target) throw notFound;

    const headers: HookHeaders = {
      received_at: Date.now(),
      webhook_id: c.req.header("webhook-id") ?? null,
      webhook_timestamp: c.req.header("webhook-timestamp") ?? null,
      webhook_signature: c.req.header("webhook-signature") ?? null,
    };
    for (const value of [headers.webhook_id, headers.webhook_timestamp, headers.webhook_signature]) {
      if (value !== null && utf8Encode(value).byteLength > HOOK_MAX_HEADER_BYTES) {
        throw new ConnectError(400, "invalid_request", "A webhook header is too long");
      }
    }
    const body = await readCappedBody(c.req.raw, HOOK_MAX_BODY_BYTES);
    if (!body) {
      throw new ConnectError(413, "payload_too_large", "The body is larger than the limit");
    }
    const sealed = await sealHook(base64UrlDecode(target.public_key), computerId, headers, body);
    const queued = await c.env.COMPUTER_RELAY.getByName(computerId).enqueueHook(
      sealed,
      headers.received_at,
    );
    if (!queued) {
      throw new ConnectError(429, "queue_full", "Too many deliveries are waiting for this computer", {
        retry_after_s: 60,
      });
    }
    return c.json({ received: true });
  });
  app.all("/hooks/*", () => {
    throw new ConnectError(404, "hook_not_found", "No hook at this address");
  });

  // --- The hosted web app ---
  // Registered last: every route above is the service's own and wins. Whatever is left is the
  // app's files, or the app's page for an address inside the app.
  app.all("*", (c) => serveApp(c.req.raw, c.env));

  return app;
}
