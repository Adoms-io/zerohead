import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import worker from "../src/index.js";
import { apiFetch, extractSessionCookie, generateP256PublicKey, signUpUser } from "./helpers.js";

// Email about zerohead (plan/18, PROTOCOL.md §13). The test bindings have no Resend settings, so
// everything here runs dormant: choices are stored and nothing is sent.

interface View {
  marketing: { status: "off" | "pending" | "on"; changed_at: number | null; can_send: boolean };
  confirmation?: "sent" | "limited" | "unavailable" | "failed" | null;
}

function address(): string {
  return `news-${crypto.randomUUID()}@example.com`;
}

async function signUpWith(extra: Record<string, unknown>, email = address()) {
  const res = await apiFetch("/api/auth/sign-up/email", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ email, password: "Password1234!", name: "Test User", ...extra }),
  });
  expect(res.status).toBe(200);
  const body = (await res.json()) as { user: { id: string; email: string } };
  return { user: body.user, cookie: extractSessionCookie(res.headers) };
}

async function view(cookie: string): Promise<View["marketing"]> {
  const res = await apiFetch("/v1/me/marketing", { headers: { Cookie: cookie } });
  expect(res.status).toBe(200);
  return ((await res.json()) as View).marketing;
}

function put(cookie: string, body: unknown): Promise<Response> {
  return apiFetch("/v1/me/marketing", {
    method: "PUT",
    headers: { "Content-Type": "application/json", Cookie: cookie },
    body: JSON.stringify(body),
  });
}

async function stored(userId: string) {
  return env.DB.prepare(`SELECT status, changed_at FROM marketing_choices WHERE user_id = ?`)
    .bind(userId)
    .first<{ status: string; changed_at: number }>();
}

describe("Email about zerohead: the choice", () => {
  it("stores a ticked box at sign-up as pending, with its date, and never as on", async () => {
    const before = Date.now();
    const { user, cookie } = await signUpWith({ marketing_opt_in: true });
    const row = await stored(user.id);
    expect(row?.status).toBe("pending");
    expect(row?.changed_at).toBeGreaterThanOrEqual(before);
    expect(await view(cookie)).toEqual({ status: "pending", changed_at: row!.changed_at, can_send: false });
  });

  it("stores not opted in when the field is missing, false, or not a boolean", async () => {
    for (const extra of [{}, { marketing_opt_in: false }, { marketing_opt_in: "yes" }, { marketing_opt_in: 1 }]) {
      const { user, cookie } = await signUpWith(extra);
      expect((await stored(user.id))?.status).toBe("off");
      expect((await view(cookie)).status).toBe("off");
    }
  });

  it("writes the choice only for the account the sign-up made", async () => {
    const other = await signUpWith({});
    const mine = await signUpWith({ marketing_opt_in: true, id: other.user.id, user_id: other.user.id, userId: other.user.id });
    expect(mine.user.id).not.toBe(other.user.id);
    expect((await stored(other.user.id))?.status).toBe("off");
    expect((await stored(mine.user.id))?.status).toBe("pending");
  });

  it("takes an account made before this as not opted in", async () => {
    const { user, cookie } = await signUpWith({ marketing_opt_in: true });
    await env.DB.prepare(`DELETE FROM marketing_choices WHERE user_id = ?`).bind(user.id).run();
    expect(await view(cookie)).toEqual({ status: "off", changed_at: null, can_send: false });
  });

  it("lets the session's own account tick and untick; a tick is pending, and dormant says so", async () => {
    const { user, cookie } = await signUpWith({});
    const ticked = await put(cookie, { opt_in: true });
    expect(ticked.status).toBe(200);
    const answer = (await ticked.json()) as View;
    expect(answer.marketing.status).toBe("pending");
    expect(answer.marketing.can_send).toBe(false);
    expect(answer.confirmation).toBe("unavailable");
    expect((await stored(user.id))?.status).toBe("pending");

    const unticked = await put(cookie, { opt_in: false });
    expect(unticked.status).toBe(200);
    expect(((await unticked.json()) as View).marketing.status).toBe("off");
    expect((await stored(user.id))?.status).toBe("off");
  });

  it("refuses a choice that is not a boolean", async () => {
    const { cookie } = await signUpWith({});
    for (const body of [{}, { opt_in: "true" }, { opt_in: 1 }, { status: "on" }]) {
      const res = await put(cookie, body);
      expect(res.status).toBe(400);
    }
    expect((await view(cookie)).status).toBe("off");
  });

  it("answers only an account session: nobody, and a paired device's credential, get 401", async () => {
    expect((await apiFetch("/v1/me/marketing")).status).toBe(401);
    expect((await apiFetch("/v1/me/marketing", { method: "PUT", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ opt_in: true }) })).status).toBe(401);

    // A device paired with a code: its credential is for one device of one computer.
    const owner = await signUpUser(address());
    const computerKey = await generateP256PublicKey();
    const linked = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Mac", public_key: computerKey.base64url }),
    });
    const { credential } = (await linked.json()) as { credential: string };
    const made = await apiFetch("/v1/computers/me/pairing-codes", { method: "POST", headers: { Authorization: `Bearer ${credential}` } });
    const { pairing } = (await made.json()) as { pairing: { code: string } };
    const deviceKey = await generateP256PublicKey();
    const redeemed = await apiFetch("/v1/pairing/redeem", {
      method: "POST",
      headers: { "Content-Type": "application/json", "CF-Connecting-IP": "203.0.113.77" },
      body: JSON.stringify({ code: pairing.code, name: "Phone", public_key: deviceKey.base64url }),
    });
    expect(redeemed.status).toBe(201);
    const device = (await redeemed.json()) as { credential: string };
    const asDevice = { Authorization: `Bearer ${device.credential}` };
    expect((await apiFetch("/v1/me/marketing", { headers: asDevice })).status).toBe(401);
    expect((await apiFetch("/v1/me/marketing", { method: "PUT", headers: { ...asDevice, "Content-Type": "application/json" }, body: JSON.stringify({ opt_in: true }) })).status).toBe(401);
    expect((await stored(owner.user.id))?.status).toBe("off");
  });
});

describe("Email about zerohead: the Cron Trigger", () => {
  it("runs the outbox's cleanup from the Worker's scheduled entry, and sends nothing while dormant", async () => {
    const old = Date.now() - 3 * 24 * 60 * 60 * 1000;
    const id = `msg_${crypto.randomUUID()}`;
    await env.DB.prepare(`INSERT INTO marketing_webhook_ids (id, seen_at) VALUES (?, ?)`).bind(id, old).run();
    const waiting = `waiting-${crypto.randomUUID()}@example.com`;
    await env.DB.prepare(`INSERT INTO marketing_outbox (email, next_attempt_at, created_at) VALUES (?, 0, ?)`)
      .bind(waiting, old)
      .run();

    const work: Promise<unknown>[] = [];
    const ctx = { waitUntil: (p: Promise<unknown>) => void work.push(p), passThroughOnException: () => undefined };
    worker.scheduled({} as ScheduledController, env as never, ctx as unknown as ExecutionContext);
    expect(work).toHaveLength(1);
    await Promise.all(work);

    expect(await env.DB.prepare(`SELECT 1 FROM marketing_webhook_ids WHERE id = ?`).bind(id).first()).toBeNull();
    // With no Resend settings the row is not tried and not dropped: it waits.
    const row = await env.DB.prepare(`SELECT attempts FROM marketing_outbox WHERE email = ?`).bind(waiting).first<{ attempts: number }>();
    expect(row?.attempts).toBe(0);
    await env.DB.prepare(`DELETE FROM marketing_outbox WHERE email = ?`).bind(waiting).run();
  });
});
