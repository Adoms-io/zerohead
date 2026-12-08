/**
 * Resend, the service that sends zerohead's email (plan/18 §5, PROTOCOL.md §13). Its API as read
 * on 2026-12-08 is in plan/18 §2.
 */
import { toArrayBuffer, utf8Encode } from "../crypto/encoding.js";
import type { Env } from "../env.js";
import { getIssuer } from "../env.js";
import { allowSend, createLink, dropLink, endOlderLinks } from "./record.js";

export interface ResendSettings {
  apiKey: string;
  webhookSecret: string;
  from: string;
  segmentId: string;
  /** `https://api.resend.com`, or a loopback stand-in for a local run. */
  baseUrl: string;
}

const RESEND_API = "https://api.resend.com";
const LOOPBACK = /^http:\/\/(127\.0\.0\.1|localhost|\[::1\]):\d{1,5}$/;

/** The four settings, or `null`: with any of them missing, nothing is sent and nothing is taken. */
export function resendSettings(env: Env): ResendSettings | null {
  const apiKey = env.RESEND_API_KEY?.trim();
  const webhookSecret = env.RESEND_WEBHOOK_SECRET?.trim();
  const from = env.RESEND_FROM?.trim();
  const segmentId = env.RESEND_SEGMENT_ID?.trim();
  if (!apiKey || !webhookSecret || !from || !segmentId) return null;
  const local = env.RESEND_API_URL?.trim().replace(/\/+$/, "");
  return { apiKey, webhookSecret, from, segmentId, baseUrl: local && LOOPBACK.test(local) ? local : RESEND_API };
}

/** `fetch`, as far as Resend is called with it. Tests give a stand-in. */
export type ResendFetch = (url: string, init: RequestInit) => Promise<Response>;

const CALL_TIMEOUT_MS = 10_000;

/** One call. Resend refuses a request with no `User-Agent`. A call that does not get through is a 599. */
async function call(
  settings: ResendSettings,
  fetcher: ResendFetch,
  method: string,
  path: string,
  body?: unknown,
  headers: Record<string, string> = {},
): Promise<number> {
  try {
    const response = await fetcher(`${settings.baseUrl}${path}`, {
      method,
      headers: {
        Authorization: `Bearer ${settings.apiKey}`,
        "User-Agent": "zerohead-connect/1",
        ...(body === undefined ? {} : { "Content-Type": "application/json" }),
        ...headers,
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      // Never followed: a redirect answer is a failed call (the status is not 2xx).
      redirect: "manual",
      signal: AbortSignal.timeout(CALL_TIMEOUT_MS),
    });
    await response.body?.cancel();
    return response.status;
  } catch {
    return 599;
  }
}

const ok = (status: number) => status >= 200 && status < 300;

/** An address as a path segment, the way Resend's docs write it (`/contacts/a@b.co`). */
function contactPath(email: string): string {
  return `/contacts/${encodeURIComponent(email).replaceAll("%40", "@")}`;
}

// ---------------------------------------------------------------------------------------------
// The confirmation email (plan/18 §4)

export type Confirmation = "sent" | "limited" | "unavailable" | "failed";

/**
 * Sends the confirmation email for a `pending` choice: a new link, one email, and then the
 * account's older links stop working. Nothing a person typed goes into the email, so a stranger
 * whose address was entered never receives someone else's words. It is tried once; when it does
 * not go, the link is dropped again and the limits do not count it.
 *
 * `not_pending`: the choice was no longer `pending` when the link was to be made (an opt-out came
 * first, as it can after a sign-up, whose email goes after the answer). No link, no email, and
 * the limits do not count it. An opt-out that comes while the email is on its way deletes the
 * link, so that email's link does nothing.
 */
export async function sendConfirmation(
  env: Env,
  fetcher: ResendFetch,
  user: { id: string; email: string },
  address: string,
  now = Date.now(),
): Promise<{ confirmation: Confirmation | "not_pending"; retryAfterMs?: number }> {
  const settings = resendSettings(env);
  if (!settings) return { confirmation: "unavailable" };
  const allowance = await allowSend(env, user.id, address, now);
  if (!allowance.allowed) return { confirmation: "limited", retryAfterMs: allowance.retryAfterMs };
  const link = await createLink(env.DB, user.id, now);
  if (!link) {
    await allowance.giveBack();
    return { confirmation: "not_pending" };
  }
  const url = `${getIssuer(env)}/confirm-email#t=${link.token}`;
  const status = await call(
    settings,
    fetcher,
    "POST",
    "/emails",
    {
      from: settings.from,
      to: user.email,
      subject: "Confirm: email me news about zerohead",
      text: [
        "Someone asked for news about zerohead to be sent to this address.",
        "",
        "If that was you, open this link and confirm:",
        url,
        "",
        "The link works once, for 48 hours. If it was not you, do nothing: we will not email you.",
        "",
        "zerohead",
      ].join("\n"),
      html: [
        "<p>Someone asked for news about zerohead to be sent to this address.</p>",
        `<p>If that was you, <a href="${url}">open this link and confirm</a>.</p>`,
        "<p>The link works once, for 48 hours. If it was not you, do nothing: we will not email you.</p>",
        "<p>zerohead</p>",
      ].join("\n"),
    },
    // The same link is never sent twice, whatever is tried again underneath.
    { "Idempotency-Key": `confirm-email/${link.hash.slice(0, 40)}` },
  );
  if (!ok(status)) {
    await dropLink(env.DB, link.hash);
    await allowance.giveBack();
    console.log(JSON.stringify({ event: "marketing.confirmation_failed", status }));
    return { confirmation: "failed" };
  }
  await endOlderLinks(env.DB, user.id, link.hash);
  return { confirmation: "sent" };
}

// ---------------------------------------------------------------------------------------------
// The outbox: making the contact at Resend match the choice (plan/18 §5)

const LEASE_MS = 60_000;
const FIRST_WAIT_MS = 60_000;
const LONGEST_WAIT_MS = 6 * 60 * 60 * 1000;

/** The contact of someone who is opted in: created, or, when it is already there, subscribed again. */
async function subscribe(
  settings: ResendSettings,
  fetcher: ResendFetch,
  email: string,
  name: string,
): Promise<string | null> {
  const created = await call(settings, fetcher, "POST", "/contacts", {
    email,
    first_name: name,
    unsubscribed: false,
    segments: [{ id: settings.segmentId }],
  });
  if (ok(created)) return null;
  // What Resend answers for an address that is already a contact is not in its docs, so a refusal
  // is taken for that and the update decides. Not these, which are never about the contact and
  // would only cost a second call against the rate: a redirect, a refused key (401, 403), the
  // rate itself (429), and a failure of the service or the call (500 and up).
  if (created < 400 || created === 401 || created === 403 || created === 429 || created >= 500) {
    return `create ${created}`;
  }
  const updated = await call(settings, fetcher, "PATCH", contactPath(email), {
    first_name: name,
    unsubscribed: false,
  });
  if (!ok(updated)) return `create ${created}, update ${updated}`;
  const added = await call(
    settings,
    fetcher,
    "POST",
    `${contactPath(email)}/segments/${encodeURIComponent(settings.segmentId)}`,
  );
  return ok(added) || added === 409 ? null : `segment ${added}`;
}

/** The contact of someone who is not opted in: gone. One that is not there is gone already. */
async function remove(settings: ResendSettings, fetcher: ResendFetch, email: string): Promise<string | null> {
  const status = await call(settings, fetcher, "DELETE", contactPath(email));
  return ok(status) || status === 404 ? null : `delete ${status}`;
}

/** Tries one address. `false` when another try has it, or there is nothing to do. */
async function syncOne(
  env: Env,
  settings: ResendSettings,
  fetcher: ResendFetch,
  email: string,
  now: number,
): Promise<void> {
  const db = env.DB;
  // Two tries of one address never run together: the later choice would race the earlier call.
  const row = await db
    .prepare(
      `UPDATE marketing_outbox SET locked_until = ?, attempts = attempts + 1
        WHERE email = ? AND locked_until <= ? AND next_attempt_at <= ?
        RETURNING seq, attempts`,
    )
    .bind(now + LEASE_MS, email, now, now)
    .first<{ seq: number; attempts: number }>();
  if (!row) return;
  // The row says only "sync this address". What to do is the choice as it is now.
  const wanted = await db
    .prepare(
      `SELECT u.name AS name FROM "user" u JOIN marketing_choices m ON m.user_id = u.id
        WHERE lower(u.email) = ? AND m.status = 'on'`,
    )
    .bind(email)
    .first<{ name: string }>();
  const failure = wanted
    ? await subscribe(settings, fetcher, email, wanted.name)
    : await remove(settings, fetcher, email);
  if (failure) {
    const wait = Math.min(FIRST_WAIT_MS * 2 ** Math.min(row.attempts - 1, 20), LONGEST_WAIT_MS);
    await db
      .prepare(`UPDATE marketing_outbox SET locked_until = 0, next_attempt_at = ?, last_error = ? WHERE email = ?`)
      .bind(now + wait, failure, email)
      .run();
    console.log(JSON.stringify({ event: "marketing.sync_failed", attempts: row.attempts, failure }));
    return;
  }
  const [done] = await db.batch([
    // Only the try that saw the latest change may say the address is in step.
    db.prepare(`DELETE FROM marketing_outbox WHERE email = ? AND seq = ?`).bind(email, row.seq),
    db.prepare(`UPDATE marketing_outbox SET locked_until = 0, next_attempt_at = ? WHERE email = ?`).bind(now, email),
  ]);
  // The choice changed while the call was on its way: once more, with the choice as it is now.
  if ((done?.meta.changes ?? 0) === 0) await syncOne(env, settings, fetcher, email, now);
}

/**
 * Tries the addresses that are due (or the one named). Without the settings it does nothing and
 * the rows wait. A row leaves the outbox only when Resend took the call.
 */
export async function syncOutbox(
  env: Env,
  fetcher: ResendFetch,
  options: { email?: string; now?: number; limit?: number } = {},
): Promise<void> {
  const settings = resendSettings(env);
  if (!settings) return;
  const now = options.now ?? Date.now();
  const due = options.email
    ? [options.email]
    : (
        await env.DB.prepare(
          `SELECT email FROM marketing_outbox WHERE next_attempt_at <= ? AND locked_until <= ?
            ORDER BY next_attempt_at LIMIT ?`,
        )
          .bind(now, now, options.limit ?? 25)
          .all<{ email: string }>()
      ).results.map((row) => row.email);
  for (const email of due) await syncOne(env, settings, fetcher, email, now);
}

const WEEK_MS = 7 * 24 * 60 * 60 * 1000;
const TWO_DAYS_MS = 2 * 24 * 60 * 60 * 1000;

/** The Cron Trigger's run: the outbox, then what is too old to matter. */
export async function runMarketingCron(env: Env, fetcher: ResendFetch, now = Date.now()): Promise<void> {
  await syncOutbox(env, fetcher, { now });
  await env.DB.batch([
    env.DB.prepare(`DELETE FROM marketing_confirmations WHERE expires_at < ?`).bind(now - WEEK_MS),
    // Resend tries a message again for about 28 hours; an id older than that never comes back.
    env.DB.prepare(`DELETE FROM marketing_webhook_ids WHERE seen_at < ?`).bind(now - TWO_DAYS_MS),
    // The counts of confirmation emails are kept for their day and no longer (the longest window).
    env.DB.prepare(`DELETE FROM pairing_attempts WHERE bucket LIKE 'marketing:%' AND window_start < ?`).bind(
      now - TWO_DAYS_MS / 2,
    ),
  ]);
}

// ---------------------------------------------------------------------------------------------
// The webhook: an unsubscribe at Resend unticks the box (plan/18 §5)

export const WEBHOOK_MAX_BODY_BYTES = 256 * 1024;
const WEBHOOK_TOLERANCE_S = 5 * 60;

/**
 * Checks a call the way Svix signs it: HMAC-SHA256 of `<id>.<timestamp>.<raw body>` under the
 * base64 part of the `whsec_` secret, given as one of the `v1,<base64>` entries of the signature
 * header. The time must be within five minutes of now.
 */
export async function verifyWebhook(
  secret: string,
  headers: Headers,
  body: Uint8Array,
  nowMs: number,
): Promise<{ id: string } | null> {
  const id = headers.get("svix-id") ?? "";
  const timestamp = headers.get("svix-timestamp") ?? "";
  const signatures = headers.get("svix-signature") ?? "";
  if (!id || id.length > 256 || !/^\d{1,12}$/.test(timestamp) || !signatures || signatures.length > 2048) {
    return null;
  }
  if (Math.abs(nowMs / 1000 - Number(timestamp)) > WEBHOOK_TOLERANCE_S) return null;
  let key: CryptoKey;
  try {
    key = await crypto.subtle.importKey(
      "raw",
      toArrayBuffer(base64Decode(secret.replace(/^whsec_/, ""))),
      { name: "HMAC", hash: "SHA-256" },
      false,
      ["verify"],
    );
  } catch {
    return null;
  }
  const prefix = utf8Encode(`${id}.${timestamp}.`);
  const signedContent = new Uint8Array(prefix.byteLength + body.byteLength);
  signedContent.set(prefix);
  signedContent.set(body, prefix.byteLength);
  for (const entry of signatures.split(" ")) {
    const [version, signature] = entry.split(",");
    if (version !== "v1" || !signature) continue;
    let mac: Uint8Array;
    try {
      mac = base64Decode(signature);
    } catch {
      continue;
    }
    // `verify` compares in constant time.
    if (await crypto.subtle.verify("HMAC", key, toArrayBuffer(mac), toArrayBuffer(signedContent))) return { id };
  }
  return null;
}

function base64Decode(value: string): Uint8Array {
  const text = atob(value);
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i += 1) bytes[i] = text.charCodeAt(i);
  return bytes;
}

/** The address an event says has left: unsubscribed from everything, deleted, or out of a topic. */
function leftAddress(event: unknown): { email: string; at: number } | null {
  if (!event || typeof event !== "object") return null;
  const { type, created_at: createdAt, data } = event as Record<string, unknown>;
  if (!data || typeof data !== "object") return null;
  const { email, unsubscribed, topics } = data as Record<string, unknown>;
  if (typeof email !== "string" || !email) return null;
  const left =
    (type === "contact.updated" && unsubscribed === true) ||
    type === "contact.deleted" ||
    (type === "contact.topics.updated" &&
      Array.isArray(topics) &&
      topics.some((topic) => (topic as { subscription?: unknown } | null)?.subscription === "opt_out"));
  if (!left) return null;
  const at = typeof createdAt === "string" ? Date.parse(createdAt) : Number.NaN;
  // An event with no readable time is taken as new: it can only turn the choice off.
  return { email: email.trim().toLowerCase(), at: Number.isFinite(at) ? at : Number.MAX_SAFE_INTEGER };
}

/**
 * Acts on a verified webhook message, once. It can only turn a choice off: an account that is
 * `on`, whose choice did not change after the event was made. Then its address is queued, so the
 * contact is removed. Everything else, the echoes of Connect's own calls included, does nothing.
 */
export async function applyWebhook(
  db: D1Database,
  messageId: string,
  body: Uint8Array,
  now: number,
): Promise<{ duplicate: boolean; email?: string }> {
  const seen = await db.prepare(`SELECT 1 FROM marketing_webhook_ids WHERE id = ?`).bind(messageId).first();
  if (seen) return { duplicate: true };
  let event: unknown = null;
  try {
    event = JSON.parse(new TextDecoder().decode(body));
  } catch {
    // Not JSON: nothing to act on.
  }
  const left = leftAddress(event);
  // The id is recorded with the change, so a message that failed half way is taken again in full.
  const record = db.prepare(`INSERT OR IGNORE INTO marketing_webhook_ids (id, seen_at) VALUES (?, ?)`).bind(messageId, now);
  if (!left) {
    await record.run();
    return { duplicate: false };
  }
  const account = `SELECT m.user_id FROM marketing_choices m JOIN "user" u ON u.id = m.user_id
                    WHERE lower(u.email) = ?1 AND m.status = 'on' AND m.changed_at <= ?2`;
  const [queued] = await db.batch([
    db
      .prepare(
        `INSERT INTO marketing_outbox (email, next_attempt_at, created_at)
         SELECT ?1, ?3, ?3 WHERE EXISTS (${account})
         ON CONFLICT(email) DO UPDATE SET seq = seq + 1, attempts = 0,
           next_attempt_at = excluded.next_attempt_at`,
      )
      .bind(left.email, left.at, now),
    db.prepare(`DELETE FROM marketing_confirmations WHERE user_id IN (${account})`).bind(left.email, left.at),
    db
      .prepare(`UPDATE marketing_choices SET status = 'off', changed_at = ?3 WHERE user_id IN (${account})`)
      .bind(left.email, left.at, now),
    record,
  ]);
  return (queued?.meta.changes ?? 0) > 0 ? { duplicate: false, email: left.email } : { duplicate: false };
}
