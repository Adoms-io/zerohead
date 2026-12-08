import { createHmac, randomBytes } from "node:crypto";
import { createExecutionContext, waitOnExecutionContext } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { beforeEach, describe, expect, it } from "vitest";
import { createApp } from "../src/app.js";
import { sha256Hex } from "../src/crypto/encoding.js";
import type { Env } from "../src/env.js";
import { runMarketingCron, sendConfirmation, syncOutbox, type ResendFetch } from "../src/marketing/resend.js";
import { BASE_URL, extractSessionCookie } from "./helpers.js";

// Email about zerohead with the email service set up (plan/18 §4, §5). Nothing here leaves the
// test: Resend is a stand-in behind an injected `fetch`, and every secret is made up as it runs.

const signingKey = randomBytes(24);
const live = {
  ...env,
  RESEND_API_KEY: ["made", "up", randomBytes(9).toString("hex")].join("-"),
  RESEND_WEBHOOK_SECRET: ["whsec", signingKey.toString("base64")].join("_"),
  RESEND_FROM: "zerohead <news@zerohead.example>",
  RESEND_SEGMENT_ID: crypto.randomUUID(),
} as Env;

interface Contact {
  first_name?: string;
  unsubscribed: boolean;
  segments: Set<string>;
}

interface SentEmail {
  to: string;
  from: string;
  subject: string;
  text: string;
  html: string;
  idempotencyKey: string | null;
}

interface StandIn {
  calls: string[];
  contacts: Map<string, Contact>;
  emails: SentEmail[];
  failing: number;
  fetch: ResendFetch;
}

/** Resend, as far as Connect uses it. `failing` makes every call answer that status. */
function resendStandIn(options: { existing?: "conflict" | "upsert" } = {}): StandIn {
  const state: StandIn = {
    calls: [],
    contacts: new Map<string, Contact>(),
    emails: [],
    failing: 0,
    fetch: async (url, init) => {
      const { pathname, origin } = new URL(url);
      const method = init.method ?? "GET";
      const headers = new Headers(init.headers);
      state.calls.push(`${method} ${pathname}`);
      if (origin !== "https://api.resend.com") return Response.json({ name: "not_found" }, { status: 404 });
      if (!headers.get("user-agent")) return Response.json({ name: "forbidden" }, { status: 403 });
      if (headers.get("authorization") !== `Bearer ${live.RESEND_API_KEY}`) {
        return Response.json({ name: "validation_error" }, { status: 400 });
      }
      if (state.failing) return Response.json({ name: "internal_server_error" }, { status: state.failing });
      const body = (typeof init.body === "string" ? JSON.parse(init.body) : {}) as Record<string, unknown>;
      if (method === "POST" && pathname === "/emails") {
        state.emails.push({
          to: String(body["to"]),
          from: String(body["from"]),
          subject: String(body["subject"]),
          text: String(body["text"]),
          html: String(body["html"]),
          idempotencyKey: headers.get("idempotency-key"),
        });
        return Response.json({ id: crypto.randomUUID() });
      }
      if (method === "POST" && pathname === "/contacts") {
        const email = String(body["email"]);
        if (state.contacts.has(email) && options.existing !== "upsert") {
          return Response.json({ name: "validation_error", message: "Contact already exists" }, { status: 409 });
        }
        state.contacts.set(email, {
          first_name: body["first_name"] as string | undefined,
          unsubscribed: body["unsubscribed"] === true,
          segments: new Set(((body["segments"] ?? []) as { id: string }[]).map((s) => s.id)),
        });
        return Response.json({ object: "contact", id: crypto.randomUUID() }, { status: 201 });
      }
      const one = /^\/contacts\/([^/]+)(?:\/segments\/([^/]+))?$/.exec(pathname);
      const contact = one ? state.contacts.get(decodeURIComponent(one[1]!)) : undefined;
      if (!one || !contact) return Response.json({ name: "not_found" }, { status: 404 });
      if (method === "PATCH" && !one[2]) {
        if (typeof body["unsubscribed"] === "boolean") contact.unsubscribed = body["unsubscribed"];
        if (typeof body["first_name"] === "string") contact.first_name = body["first_name"];
        return Response.json({ object: "contact" });
      }
      if (method === "POST" && one[2]) {
        contact.segments.add(decodeURIComponent(one[2]));
        return Response.json({ id: one[2] });
      }
      if (method === "DELETE" && !one[2]) {
        state.contacts.delete(decodeURIComponent(one[1]!));
        return Response.json({ object: "contact", deleted: true });
      }
      return Response.json({ name: "method_not_allowed" }, { status: 405 });
    },
  };
  return state;
}

function service(resend: StandIn, bindings: Env = live) {
  const app = createApp({ resendFetch: resend.fetch });
  return async (path: string, init: RequestInit = {}): Promise<Response> => {
    const ctx = createExecutionContext();
    const res = await app.fetch(new Request(`${BASE_URL}${path}`, init), bindings, ctx);
    await waitOnExecutionContext(ctx);
    return res;
  };
}

type Call = ReturnType<typeof service>;

let lastIp = 0;
/** A network address of its own for each caller, so one test's emails do not count for another. */
function ip(): string {
  lastIp += 1;
  return `10.77.${Math.floor(lastIp / 250)}.${(lastIp % 250) + 1}`;
}

async function signUp(call: Call, options: { ticked?: boolean; from?: string; name?: string } = {}) {
  const email = `news-${crypto.randomUUID()}@example.com`;
  const res = await call("/api/auth/sign-up/email", {
    method: "POST",
    headers: { "Content-Type": "application/json", "CF-Connecting-IP": options.from ?? ip() },
    body: JSON.stringify({
      email,
      password: "Password1234!",
      name: options.name ?? "Test User",
      ...(options.ticked ? { marketing_opt_in: true } : {}),
    }),
  });
  expect(res.status).toBe(200);
  const body = (await res.json()) as { user: { id: string } };
  return { id: body.user.id, email, cookie: extractSessionCookie(res.headers) };
}

type Account = Awaited<ReturnType<typeof signUp>>;

interface Answer {
  marketing: { status: string; changed_at: number | null; can_send: boolean };
  confirmation?: string | null;
}

async function choose(call: Call, who: Account, optIn: boolean, from = ip()): Promise<Answer> {
  const res = await call("/v1/me/marketing", {
    method: "PUT",
    headers: { "Content-Type": "application/json", Cookie: who.cookie, "CF-Connecting-IP": from },
    body: JSON.stringify({ opt_in: optIn }),
  });
  expect(res.status).toBe(200);
  return (await res.json()) as Answer;
}

function sendAgain(call: Call, who: Account, from = ip()): Promise<Response> {
  return call("/v1/me/marketing/resend", { method: "POST", headers: { Cookie: who.cookie, "CF-Connecting-IP": from } });
}

async function press(call: Call, token: string): Promise<string> {
  const res = await call("/v1/marketing/confirm", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ token }),
  });
  expect(res.status).toBe(200);
  return ((await res.json()) as { result: string }).result;
}

/** The token of the link in the newest email to `email`. */
function linkToken(resend: StandIn, email: string): string {
  const sent = resend.emails.filter((e) => e.to === email).at(-1);
  expect(sent, `an email to ${email}`).toBeTruthy();
  const found = /\/confirm-email#t=([A-Za-z0-9_-]+)/.exec(sent!.text);
  expect(found).toBeTruthy();
  return found![1]!;
}

async function status(userId: string): Promise<string | undefined> {
  const row = await env.DB.prepare(`SELECT status FROM marketing_choices WHERE user_id = ?`).bind(userId).first<{ status: string }>();
  return row?.status;
}

function outbox(email: string) {
  return env.DB.prepare(`SELECT seq, attempts, next_attempt_at, last_error FROM marketing_outbox WHERE email = ?`)
    .bind(email)
    .first<{ seq: number; attempts: number; next_attempt_at: number; last_error: string | null }>();
}

/** An account that ticked the box and pressed its link. */
async function optedIn(call: Call, resend: StandIn): Promise<Account> {
  const who = await signUp(call, { ticked: true });
  expect(await press(call, linkToken(resend, who.email))).toBe("confirmed");
  return who;
}

/** Lets the account's "one email in five minutes" window pass. */
async function fiveMinutesLater(userId: string): Promise<void> {
  await env.DB.prepare(`UPDATE pairing_attempts SET window_start = window_start - 301000 WHERE bucket = ?`)
    .bind(`marketing:account:5m:${userId}`)
    .run();
}

describe("Email about zerohead: double opt-in", () => {
  it("a tick at sign-up is pending, sends one email with a link, and adds no contact", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true, name: "Visit https://evil.example now" });

    expect(await status(who.id)).toBe("pending");
    expect(resend.emails).toHaveLength(1);
    const sent = resend.emails[0]!;
    expect(sent.to).toBe(who.email);
    expect(sent.from).toBe(live.RESEND_FROM);
    expect(sent.idempotencyKey).toBeTruthy();
    expect(sent.text).toContain(`${BASE_URL}/confirm-email#t=`);
    expect(sent.html).toContain(`${BASE_URL}/confirm-email#t=`);
    // Nothing the person typed is in the email: a stranger's address must not get someone's words.
    expect(sent.text + sent.html + sent.subject).not.toContain("evil.example");
    expect(resend.calls).toEqual(["POST /emails"]);
    expect(resend.contacts.size).toBe(0);
  });

  it("keeps only the hash of a link's token", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    const token = linkToken(resend, who.email);
    const rows = await env.DB.prepare(`SELECT * FROM marketing_confirmations WHERE user_id = ?`).bind(who.id).all();
    expect(rows.results).toHaveLength(1);
    expect(rows.results[0]!["token_hash"]).toBe(await sha256Hex(token));
    expect(JSON.stringify(rows.results)).not.toContain(token);
    for (const table of ["marketing_choices", "marketing_outbox", "pairing_attempts"]) {
      const all = await env.DB.prepare(`SELECT * FROM ${table}`).all();
      expect(JSON.stringify(all.results)).not.toContain(token);
    }
  });

  it("the link confirms once: the choice is on, the contact is added, and a second press changes nothing", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true, name: "Ada" });
    const token = linkToken(resend, who.email);
    const before = Date.now();

    expect(await press(call, token)).toBe("confirmed");
    const row = await env.DB.prepare(`SELECT status, changed_at FROM marketing_choices WHERE user_id = ?`).bind(who.id).first<{ status: string; changed_at: number }>();
    expect(row?.status).toBe("on");
    expect(row?.changed_at).toBeGreaterThanOrEqual(before);
    const contact = resend.contacts.get(who.email);
    expect(contact).toEqual({ first_name: "Ada", unsubscribed: false, segments: new Set([live.RESEND_SEGMENT_ID]) });
    expect(await outbox(who.email)).toBeNull();

    const calls = resend.calls.length;
    expect(await press(call, token)).toBe("already_confirmed");
    expect(await status(who.id)).toBe("on");
    expect(resend.calls).toHaveLength(calls);
  });

  it("refuses an expired link in words and changes nothing", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    await env.DB.prepare(`UPDATE marketing_confirmations SET expires_at = ? WHERE user_id = ?`).bind(Date.now() - 1, who.id).run();
    expect(await press(call, linkToken(resend, who.email))).toBe("expired");
    expect(await status(who.id)).toBe("pending");
    expect(resend.contacts.size).toBe(0);
  });

  it("refuses a link that was never sent, and a token of the wrong shape", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    expect(await press(call, randomBytes(32).toString("base64url"))).toBe("not_valid");
    for (const body of [{}, { token: 7 }, { token: "" }, { token: "x".repeat(400) }]) {
      const res = await call("/v1/marketing/confirm", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body) });
      expect(res.status).toBe(400);
    }
  });

  it("an opt-out cancels a pending confirmation: the link stops working and nobody is added", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    const token = linkToken(resend, who.email);
    expect((await choose(call, who, false)).marketing.status).toBe("off");
    expect(await press(call, token)).toBe("not_valid");
    expect(await status(who.id)).toBe("off");
    expect(resend.contacts.size).toBe(0);
    expect(resend.calls).toEqual(["POST /emails"]);
  });

  it("makes no link and sends no email once the choice is no longer pending, and counts nothing", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    expect((await choose(call, who, false)).marketing.status).toBe("off");
    const counted = async () =>
      (
        await env.DB.prepare(`SELECT count FROM pairing_attempts WHERE bucket = ?`)
          .bind(`marketing:account:1d:${who.id}`)
          .first<{ count: number }>()
      )?.count;
    expect(await counted()).toBe(1);
    // A sign-up's email goes after the answer. Here it is due after the opt-out, past the
    // five minutes between two emails, so nothing but the choice can hold it back.
    const sent = await sendConfirmation(live, resend.fetch, who, ip(), Date.now() + 6 * 60 * 1000);
    expect(sent.confirmation).toBe("not_pending");
    expect(resend.calls).toEqual(["POST /emails"]);
    const links = await env.DB.prepare(`SELECT COUNT(*) AS n FROM marketing_confirmations WHERE user_id = ?`).bind(who.id).first<{ n: number }>();
    expect(links?.n).toBe(0);
    expect(await counted()).toBe(1);
  });

  it("makes no link and sends no email for an account that never ticked the box", async () => {
    const resend = resendStandIn();
    const who = await signUp(service(resend));
    expect((await sendConfirmation(live, resend.fetch, who, ip())).confirmation).toBe("not_pending");
    expect(resend.calls).toEqual([]);
    const links = await env.DB.prepare(`SELECT COUNT(*) AS n FROM marketing_confirmations WHERE user_id = ?`).bind(who.id).first<{ n: number }>();
    expect(links?.n).toBe(0);
  });

  it("a used link is harmless after an opt-out: it does not opt the person in again", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    const token = linkToken(resend, who.email);
    expect(await press(call, token)).toBe("confirmed");
    await choose(call, who, false);
    expect(resend.contacts.has(who.email)).toBe(false);
    expect(await press(call, token)).toBe("not_valid");
    expect(await status(who.id)).toBe("off");
    expect(resend.contacts.has(who.email)).toBe(false);
  });

  it("a tick in Settings is pending and says the email was sent; ticking again sends nothing more", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call);
    expect(resend.emails).toHaveLength(0);
    const answer = await choose(call, who, true);
    expect(answer.marketing).toMatchObject({ status: "pending", can_send: true });
    expect(answer.confirmation).toBe("sent");
    expect(resend.emails).toHaveLength(1);
    expect((await choose(call, who, true)).confirmation).toBeNull();
    expect(resend.emails).toHaveLength(1);
    expect(resend.contacts.size).toBe(0);
  });

  it("Send it again makes a new link and ends the old one", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    const first = linkToken(resend, who.email);
    await fiveMinutesLater(who.id);
    const again = await sendAgain(call, who);
    expect(again.status).toBe(200);
    expect(((await again.json()) as Answer).confirmation).toBe("sent");
    const second = linkToken(resend, who.email);
    expect(second).not.toBe(first);
    expect(await press(call, first)).toBe("not_valid");
    expect(await status(who.id)).toBe("pending");
    expect(await press(call, second)).toBe("confirmed");
  });

  it("Send it again is only for a pending choice", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const off = await signUp(call);
    expect((await sendAgain(call, off)).status).toBe(409);
    const on = await optedIn(call, resend);
    const emails = resend.emails.length;
    expect((await sendAgain(call, on)).status).toBe(409);
    expect(resend.emails).toHaveLength(emails);
    expect((await call("/v1/me/marketing/resend", { method: "POST" })).status).toBe(401);
  });

  it("limits the emails for one account: one in five minutes, three a day", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    const count = () => resend.emails.filter((e) => e.to === who.email).length;
    expect(count()).toBe(1);

    const soon = await sendAgain(call, who);
    expect(soon.status).toBe(429);
    expect(Number(soon.headers.get("retry-after"))).toBeGreaterThan(0);
    expect(count()).toBe(1);
    // Unticking and ticking again is the same account, under the same limit.
    await choose(call, who, false);
    expect((await choose(call, who, true)).confirmation).toBe("limited");
    expect(count()).toBe(1);
    expect(await status(who.id)).toBe("pending");

    await fiveMinutesLater(who.id);
    expect((await sendAgain(call, who)).status).toBe(200);
    await fiveMinutesLater(who.id);
    expect((await sendAgain(call, who)).status).toBe(200);
    expect(count()).toBe(3);
    await fiveMinutesLater(who.id);
    expect((await sendAgain(call, who)).status).toBe(429);
    expect(count()).toBe(3);
  });

  it("limits the emails from one network address: five a day, across accounts", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const from = ip();
    for (let i = 0; i < 5; i += 1) await signUp(call, { ticked: true, from });
    expect(resend.emails).toHaveLength(5);
    const sixth = await signUp(call, { ticked: true, from });
    expect(resend.emails).toHaveLength(5);
    // The choice is kept; only the email did not go.
    expect(await status(sixth.id)).toBe("pending");
    const seventh = await signUp(call, { from });
    expect((await choose(call, seventh, true, from)).confirmation).toBe("limited");
    expect(resend.emails).toHaveLength(5);
    // Another address is not held up.
    await signUp(call, { ticked: true });
    expect(resend.emails).toHaveLength(6);
  });

  it("sends nothing without the settings, or with only some of them, and says so", async () => {
    const { RESEND_SEGMENT_ID: _segment, ...some } = live;
    for (const bindings of [env as Env, some as Env]) {
      const resend = resendStandIn();
      const call = service(resend, bindings);
      const atSignUp = await signUp(call, { ticked: true });
      expect(await status(atSignUp.id)).toBe("pending");
      const inSettings = await signUp(call);
      const answer = await choose(call, inSettings, true);
      expect(answer.marketing).toMatchObject({ status: "pending", can_send: false });
      expect(answer.confirmation).toBe("unavailable");
      const again = await sendAgain(call, inSettings);
      expect(again.status).toBe(200);
      expect(((await again.json()) as Answer).confirmation).toBe("unavailable");
      await syncOutbox(bindings, resend.fetch);
      await runMarketingCron(bindings, resend.fetch);
      expect(resend.calls).toEqual([]);
      const links = await env.DB.prepare(`SELECT COUNT(*) AS n FROM marketing_confirmations WHERE user_id IN (?, ?)`).bind(atSignUp.id, inSettings.id).first<{ n: number }>();
      expect(links?.n).toBe(0);
    }
  });

  it("an email the service did not take leaves the choice pending, no link, and does not count", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call);
    resend.failing = 500;
    expect((await choose(call, who, true)).confirmation).toBe("failed");
    expect(await status(who.id)).toBe("pending");
    const links = await env.DB.prepare(`SELECT COUNT(*) AS n FROM marketing_confirmations WHERE user_id = ?`).bind(who.id).first<{ n: number }>();
    expect(links?.n).toBe(0);
    resend.failing = 0;
    const again = await sendAgain(call, who);
    expect(again.status).toBe(200);
    expect(((await again.json()) as Answer).confirmation).toBe("sent");
    expect(resend.emails).toHaveLength(1);
  });
});

describe("Email about zerohead: what is kept", () => {
  it("the counts of confirmation emails go after their day, and nothing else of the limits is touched", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    const counts = async () =>
      (
        await env.DB.prepare(`SELECT bucket FROM pairing_attempts WHERE bucket IN (?, ?, ?)`)
          .bind(`marketing:account:5m:${who.id}`, `marketing:account:1d:${who.id}`, "pairing:kept")
          .all<{ bucket: string }>()
      ).results.map((row) => row.bucket);
    const now = Date.now();
    await env.DB.prepare(`INSERT INTO pairing_attempts (bucket, window_start, count) VALUES ('pairing:kept', 0, 1)`).run();
    expect((await counts()).length).toBe(3);
    // Within the day they stay: they are what holds the limit.
    await runMarketingCron(live, resend.fetch, now + 60 * 60 * 1000);
    expect((await counts()).length).toBe(3);
    await runMarketingCron(live, resend.fetch, now + 25 * 60 * 60 * 1000);
    expect(await counts()).toEqual(["pairing:kept"]);
    await env.DB.prepare(`DELETE FROM pairing_attempts WHERE bucket = 'pairing:kept'`).run();
  });
});

describe("Email about zerohead: the outbox", () => {
  // The tests of one file share a database, and a test may leave a row that is still waiting.
  beforeEach(async () => {
    await env.DB.prepare(`DELETE FROM marketing_outbox`).run();
  });

  it("a call the service did not take stays in the outbox and is tried again until it is taken", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    resend.failing = 503;
    const t0 = Date.now();
    expect(await press(call, linkToken(resend, who.email))).toBe("confirmed");
    // The choice is the person's, whatever the email service does.
    expect(await status(who.id)).toBe("on");
    let row = await outbox(who.email);
    expect(row?.attempts).toBe(1);
    expect(row?.last_error).toContain("503");
    expect(row!.next_attempt_at).toBeGreaterThanOrEqual(t0 + 60_000);
    expect(resend.contacts.size).toBe(0);

    // Not due yet: nothing is tried.
    const calls = resend.calls.length;
    await syncOutbox(live, resend.fetch);
    expect(resend.calls).toHaveLength(calls);

    // Due, and still failing: the wait doubles.
    const second = row!.next_attempt_at + 1;
    await syncOutbox(live, resend.fetch, { now: second });
    row = await outbox(who.email);
    expect(row?.attempts).toBe(2);
    expect(row!.next_attempt_at).toBe(second + 120_000);

    resend.failing = 0;
    await runMarketingCron(live, resend.fetch, row!.next_attempt_at + 1);
    expect(await outbox(who.email)).toBeNull();
    expect(resend.contacts.get(who.email)?.unsubscribed).toBe(false);
  });

  it("never waits longer than six hours between tries, and never gives up", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await optedIn(call, resend);
    resend.failing = 500;
    await choose(call, who, false);
    await env.DB.prepare(`UPDATE marketing_outbox SET attempts = 40, next_attempt_at = 0 WHERE email = ?`).bind(who.email).run();
    const now = Date.now();
    await syncOutbox(live, resend.fetch, { now });
    const row = await outbox(who.email);
    expect(row?.attempts).toBe(41);
    expect(row?.next_attempt_at).toBe(now + 6 * 60 * 60 * 1000);
  });

  it("an opt-out always reaches the email service, also when its first call fails", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await optedIn(call, resend);
    expect(resend.contacts.has(who.email)).toBe(true);

    resend.failing = 500;
    expect((await choose(call, who, false)).marketing.status).toBe("off");
    expect(await status(who.id)).toBe("off");
    expect(resend.contacts.has(who.email)).toBe(true);
    const row = await outbox(who.email);
    expect(row?.attempts).toBe(1);

    resend.failing = 0;
    await runMarketingCron(live, resend.fetch, row!.next_attempt_at + 1);
    expect(resend.contacts.has(who.email)).toBe(false);
    expect(await outbox(who.email)).toBeNull();
  });

  it("a try that was waiting for an opt-in removes the contact when the person has opted out since", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    resend.failing = 500;
    await press(call, linkToken(resend, who.email));
    await choose(call, who, false);
    resend.failing = 0;
    const before = resend.calls.length;
    await syncOutbox(live, resend.fetch, { now: Date.now() + 24 * 60 * 60 * 1000 });
    expect(resend.calls.slice(before)).toEqual([`DELETE /contacts/${who.email}`]);
    expect(resend.contacts.has(who.email)).toBe(false);
    expect(await outbox(who.email)).toBeNull();
  });

  it("takes a contact that is already there: it is subscribed again and put in the segment", async () => {
    for (const existing of ["conflict", "upsert"] as const) {
      const resend = resendStandIn({ existing });
      const call = service(resend);
      const who = await signUp(call, { ticked: true, name: "Ada" });
      resend.contacts.set(who.email, { unsubscribed: true, segments: new Set() });
      await press(call, linkToken(resend, who.email));
      expect(resend.contacts.get(who.email)).toEqual({
        first_name: "Ada",
        unsubscribed: false,
        segments: new Set([live.RESEND_SEGMENT_ID]),
      });
      expect(await outbox(who.email)).toBeNull();
    }
  });

  it("a refused key is not taken for a contact that is there: the row waits", async () => {
    const resend = resendStandIn();
    const call = service(resend, { ...live, RESEND_API_KEY: ["another", "made", "up", "key"].join("-") });
    // The email cannot go with a refused key either, so the choice is made on by hand.
    const who = await signUp(call);
    await env.DB.batch([
      env.DB.prepare(`UPDATE marketing_choices SET status = 'on' WHERE user_id = ?`).bind(who.id),
      env.DB.prepare(`INSERT INTO marketing_outbox (email, next_attempt_at, created_at) VALUES (?, 0, 0)`).bind(who.email),
    ]);
    await syncOutbox({ ...live, RESEND_API_KEY: ["another", "made", "up", "key"].join("-") }, resend.fetch);
    expect((await outbox(who.email))?.attempts).toBe(1);
    await syncOutbox(live, resend.fetch, { now: Date.now() + 24 * 60 * 60 * 1000 });
    expect(resend.contacts.has(who.email)).toBe(true);
    expect(await outbox(who.email)).toBeNull();
  });

  it("a create that is refused for the rate, the key or a redirect is not followed by an update: one call, and the row waits", async () => {
    for (const refused of [429, 401, 403, 302]) {
      const resend = resendStandIn();
      const who = await optedIn(service(resend), resend);
      await env.DB.prepare(`INSERT INTO marketing_outbox (email, next_attempt_at, created_at) VALUES (?, 0, 0)`).bind(who.email).run();
      resend.calls.length = 0;
      resend.failing = refused;
      await syncOutbox(live, resend.fetch, { email: who.email });
      expect(resend.calls, `after a ${refused}`).toEqual(["POST /contacts"]);
      expect(await outbox(who.email)).toMatchObject({ attempts: 1, last_error: `create ${refused}` });
    }
  });

  it("waits while the settings are missing, and is sent once they are there", async () => {
    const resend = resendStandIn();
    const who = await optedIn(service(resend), resend);
    const dormant = service(resend, env as Env);
    const before = resend.calls.length;
    expect((await choose(dormant, who, false)).marketing.status).toBe("off");
    await runMarketingCron(env as Env, resend.fetch, Date.now() + 24 * 60 * 60 * 1000);
    expect(resend.calls).toHaveLength(before);
    expect(await outbox(who.email)).toBeTruthy();
    expect(resend.contacts.has(who.email)).toBe(true);

    await runMarketingCron(live, resend.fetch);
    expect(resend.contacts.has(who.email)).toBe(false);
    expect(await outbox(who.email)).toBeNull();
  });

  it("removes the contact of a deleted account", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await optedIn(call, resend);
    const never = await signUp(call);
    await env.DB.prepare(`DELETE FROM "user" WHERE id IN (?, ?)`).bind(who.id, never.id).run();
    expect(await outbox(who.email)).toBeTruthy();
    // An account that was never opted in has no contact to remove.
    expect(await outbox(never.email)).toBeNull();
    await runMarketingCron(live, resend.fetch);
    expect(resend.contacts.has(who.email)).toBe(false);
    expect(await outbox(who.email)).toBeNull();
  });

  it("the cron run deletes links long past their time", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await signUp(call, { ticked: true });
    const now = Date.now();
    await runMarketingCron(live, resend.fetch, now + 3 * 24 * 60 * 60 * 1000);
    expect((await env.DB.prepare(`SELECT COUNT(*) AS n FROM marketing_confirmations WHERE user_id = ?`).bind(who.id).first<{ n: number }>())?.n).toBe(1);
    await runMarketingCron(live, resend.fetch, now + 10 * 24 * 60 * 60 * 1000);
    expect((await env.DB.prepare(`SELECT COUNT(*) AS n FROM marketing_confirmations WHERE user_id = ?`).bind(who.id).first<{ n: number }>())?.n).toBe(0);
  });
});

describe("Email about zerohead: the unsubscribe webhook", () => {
  /** A webhook call signed the way Svix signs one, with `node:crypto` (the service uses WebCrypto). */
  function signed(
    payload: unknown,
    options: { id?: string; at?: number; key?: Buffer; body?: string } = {},
  ): { id: string; init: RequestInit } {
    const id = options.id ?? `msg_${crypto.randomUUID()}`;
    const at = String(options.at ?? Math.floor(Date.now() / 1000));
    const raw = JSON.stringify(payload);
    const mac = createHmac("sha256", options.key ?? signingKey).update(`${id}.${at}.${raw}`).digest("base64");
    return {
      id,
      init: {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "svix-id": id,
          "svix-timestamp": at,
          // Svix may send several signatures; the right one is among them.
          "svix-signature": `v1,${randomBytes(32).toString("base64")} v1,${mac}`,
        },
        body: options.body ?? raw,
      },
    };
  }

  function unsubscribed(email: string, at = new Date()) {
    return {
      type: "contact.updated",
      created_at: at.toISOString(),
      data: { id: crypto.randomUUID(), email, unsubscribed: true },
    };
  }

  it("answers 404 while the settings are missing", async () => {
    const resend = resendStandIn();
    const who = await optedIn(service(resend), resend);
    const dormant = service(resend, env as Env);
    const res = await dormant("/webhooks/resend", signed(unsubscribed(who.email)).init);
    expect(res.status).toBe(404);
    expect(await status(who.id)).toBe("on");
  });

  it("a good unsubscribe unticks the box, ends the links and removes the contact", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await optedIn(call, resend);
    const before = Date.now();
    const res = await call("/webhooks/resend", signed(unsubscribed(who.email.toUpperCase())).init);
    expect(res.status).toBe(200);
    const row = await env.DB.prepare(`SELECT status, changed_at FROM marketing_choices WHERE user_id = ?`).bind(who.id).first<{ status: string; changed_at: number }>();
    expect(row?.status).toBe("off");
    expect(row?.changed_at).toBeGreaterThanOrEqual(before);
    expect(resend.contacts.has(who.email)).toBe(false);
    expect(await outbox(who.email)).toBeNull();
    const view = await call("/v1/me/marketing", { headers: { Cookie: who.cookie } });
    expect(((await view.json()) as Answer).marketing.status).toBe("off");
  });

  it("refuses a bad signature, a changed body and missing headers before reading anything", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await optedIn(call, resend);
    const event = unsubscribed(who.email);
    const wrongKey = signed(event, { key: randomBytes(24) }).init;
    const changed = signed({ type: "contact.created" }, { body: JSON.stringify(event) }).init;
    const good = signed(event).init;
    const bare = { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(event) };
    const noSignature = { ...good, headers: { ...(good.headers as Record<string, string>), "svix-signature": "" } };
    const notV1 = {
      ...good,
      headers: { ...(good.headers as Record<string, string>), "svix-signature": (good.headers as Record<string, string>)["svix-signature"]!.replaceAll("v1,", "v2,") },
    };
    for (const init of [wrongKey, changed, bare, noSignature, notV1]) {
      const res = await call("/webhooks/resend", init);
      expect(res.status).toBe(401);
    }
    expect(await status(who.id)).toBe("on");
    expect(resend.contacts.has(who.email)).toBe(true);
  });

  it("refuses an old timestamp, and one from the future", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await optedIn(call, resend);
    const now = Math.floor(Date.now() / 1000);
    for (const at of [now - 301, now + 301, now - 86_400]) {
      const res = await call("/webhooks/resend", signed(unsubscribed(who.email), { at }).init);
      expect(res.status).toBe(401);
    }
    expect(await status(who.id)).toBe("on");
  });

  it("a replay does nothing: the same message acts once", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await optedIn(call, resend);
    const event = unsubscribed(who.email, new Date(Date.now() + 60_000));
    const first = signed(event);
    expect((await call("/webhooks/resend", first.init)).status).toBe(200);
    expect(await status(who.id)).toBe("off");

    // The person opts in again, and the same message comes once more (sent again, or replayed).
    await fiveMinutesLater(who.id);
    await choose(call, who, true);
    expect(await press(call, linkToken(resend, who.email))).toBe("confirmed");
    await env.DB.prepare(`UPDATE marketing_choices SET changed_at = 0 WHERE user_id = ?`).bind(who.id).run();
    for (const again of [first.init, signed(event, { id: first.id }).init]) {
      const res = await call("/webhooks/resend", again);
      expect(res.status).toBe(200);
      expect(((await res.json()) as { duplicate?: boolean }).duplicate).toBe(true);
    }
    expect(await status(who.id)).toBe("on");
    expect(resend.contacts.has(who.email)).toBe(true);
  });

  it("never opts anyone in", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const off = await signUp(call);
    const pending = await signUp(call, { ticked: true });
    for (const who of [off, pending]) {
      for (const payload of [
        { type: "contact.updated", created_at: new Date().toISOString(), data: { email: who.email, unsubscribed: false } },
        { type: "contact.created", created_at: new Date().toISOString(), data: { email: who.email, unsubscribed: false } },
        { type: "contact.topics.updated", created_at: new Date().toISOString(), data: { email: who.email, topics: [{ id: "t", subscription: "opt_in" }] } },
        { type: "email.delivered", created_at: new Date().toISOString(), data: { to: [who.email] } },
        { status: "on", opt_in: true, email: who.email },
      ]) {
        expect((await call("/webhooks/resend", signed(payload).init)).status).toBe(200);
      }
    }
    expect(await status(off.id)).toBe("off");
    expect(await status(pending.id)).toBe("pending");
    expect(resend.contacts.size).toBe(0);
    // A pending choice is not in the email service; an unsubscribe for it changes nothing either.
    expect((await call("/webhooks/resend", signed(unsubscribed(pending.email)).init)).status).toBe(200);
    expect(await status(pending.id)).toBe("pending");
  });

  it("a deleted contact and a topic the person left untick the box too", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const gone = await optedIn(call, resend);
    const left = await optedIn(call, resend);
    const soon = new Date(Date.now() + 60_000).toISOString();
    await call("/webhooks/resend", signed({ type: "contact.deleted", created_at: soon, data: { email: gone.email } }).init);
    await call(
      "/webhooks/resend",
      signed({ type: "contact.topics.updated", created_at: soon, data: { email: left.email, topics: [{ id: "a", subscription: "opt_in" }, { id: "b", subscription: "opt_out" }] } }).init,
    );
    expect(await status(gone.id)).toBe("off");
    expect(await status(left.id)).toBe("off");
    expect(resend.contacts.has(left.email)).toBe(false);
  });

  it("ignores an event that was made before the person's last choice", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const who = await optedIn(call, resend);
    const old = unsubscribed(who.email, new Date(Date.now() - 60 * 60 * 1000));
    expect((await call("/webhooks/resend", signed(old).init)).status).toBe(200);
    expect(await status(who.id)).toBe("on");
  });

  it("refuses a body that is too large, and takes one that is not JSON for nothing", async () => {
    const resend = resendStandIn();
    const call = service(resend);
    const big = signed({ type: "contact.updated", pad: "x".repeat(300 * 1024) }).init;
    expect((await call("/webhooks/resend", big)).status).toBe(413);
    const text = "not json";
    const id = `msg_${crypto.randomUUID()}`;
    const at = String(Math.floor(Date.now() / 1000));
    const mac = createHmac("sha256", signingKey).update(`${id}.${at}.${text}`).digest("base64");
    const res = await call("/webhooks/resend", {
      method: "POST",
      headers: { "svix-id": id, "svix-timestamp": at, "svix-signature": `v1,${mac}` },
      body: text,
    });
    expect(res.status).toBe(200);
  });
});
