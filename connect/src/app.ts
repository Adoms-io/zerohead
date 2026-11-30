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
  registerComputer,
  registerDevice,
  renameComputer,
  touchComputerLastSeen,
  upsertPushSubscription,
} from "./db/repository.js";
import type { ComputerRecord } from "./db/repository.js";
import type { Env } from "./env.js";
import { getIssuer } from "./env.js";
import { ConnectError, errorResponse } from "./errors.js";
import { serveApp } from "./hosted-app.js";
import { devicePageHeaders, renderDeviceApprovalPage } from "./pages/device.js";
import { allowPushLoopback } from "./push/endpoint.js";
import { sendPushNotification } from "./push/relay.js";
import type { PushFetch } from "./push/relay.js";

export interface AppOptions {
  pushFetch?: PushFetch;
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

export function createApp(options: AppOptions = {}) {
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
    const auth = createAuth(c.env);
    const answer = await auth.handler(c.req.raw);
    return fromBrowser(c.req.raw) ? withoutSessionToken(answer) : answer;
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
    const devices = await listDevices(c.env.DB, computer.user_id);
    return c.json({
      devices: devices.map((device) => ({ id: device.id, name: device.name })),
    });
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
    const user = await requireUserSession(c);
    const computerId = c.req.param("computerId");
    const body = await parseJsonBody(c);
    const deviceId = body["device_id"];

    if (typeof deviceId !== "string" || deviceId.trim().length === 0) {
      throw new ConnectError(400, "invalid_request", "device_id is required");
    }

    const [computer, device] = await Promise.all([
      getComputerForUser(c.env.DB, user.id, computerId),
      getDeviceForUser(c.env.DB, user.id, deviceId),
    ]);

    if (!computer) {
      throw new ConnectError(404, "computer_not_found", "Computer not found");
    }
    if (!device) {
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
    const user = await requireUserSession(c);
    const deviceId = c.req.param("deviceId");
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
    const user = await requireUserSession(c);
    const deviceId = c.req.param("deviceId");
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
    const user = await requireUserSession(c);
    const computerId = c.req.param("computerId");
    const deviceId =
      c.req.query("device_id") ?? c.req.header("x-zerohead-device-id") ?? "";

    if (!deviceId) {
      throw new ConnectError(
        400,
        "invalid_request",
        "device_id query parameter or X-Zerohead-Device-Id header is required",
      );
    }

    const [computer, device] = await Promise.all([
      getComputerForUser(c.env.DB, user.id, computerId),
      getDeviceForUser(c.env.DB, user.id, deviceId),
    ]);

    if (!computer) {
      throw new ConnectError(404, "computer_not_found", "Computer not found");
    }
    if (!device) {
      throw new ConnectError(403, "device_not_registered", "Device is not registered to this account");
    }

    const stub = c.env.COMPUTER_RELAY.getByName(computer.id);
    const headers = new Headers(c.req.raw.headers);
    headers.set("x-relay-role", "device");
    headers.set("x-relay-computer-id", computer.id);
    headers.set("x-relay-device-id", device.id);

    return stub.fetch(new Request(c.req.url, { headers }));
  });

  // --- The hosted web app ---
  // Registered last: every route above is the service's own and wins. Whatever is left is the
  // app's files, or the app's page for an address inside the app.
  app.all("*", (c) => serveApp(c.req.raw, c.env));

  return app;
}
