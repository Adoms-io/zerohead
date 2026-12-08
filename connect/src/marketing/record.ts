/**
 * An account's choice about email on zerohead's news, in D1 (migration 0006, plan/18,
 * PROTOCOL.md §13). `pending` is a ticked box that the address has not confirmed; only the link
 * in a confirmation email makes it `on`. No row is `off`.
 */
import { generateRandomToken, hmacSha256Hex, sha256Hex } from "../crypto/encoding.js";
import { bump, clientOfAddress, giveBack } from "../db/pairing.js";
import type { Env } from "../env.js";

export type MarketingStatus = "off" | "pending" | "on";

export interface MarketingChoice {
  status: MarketingStatus;
  /** When the choice last changed, in milliseconds. `null` for an account that never chose. */
  changed_at: number | null;
}

export async function getChoice(db: D1Database, userId: string): Promise<MarketingChoice> {
  const row = await db
    .prepare(`SELECT status, changed_at FROM marketing_choices WHERE user_id = ?`)
    .bind(userId)
    .first<{ status: MarketingStatus; changed_at: number }>();
  return row ?? { status: "off", changed_at: null };
}

/** The choice a sign-up carried, for the account it just made: `pending` or `off`, never `on`. */
export async function writeSignUpChoice(
  db: D1Database,
  userId: string,
  ticked: boolean,
  now: number,
): Promise<void> {
  await db
    .prepare(
      `INSERT INTO marketing_choices (user_id, status, changed_at) VALUES (?, ?, ?)
       ON CONFLICT(user_id) DO NOTHING`,
    )
    .bind(userId, ticked ? "pending" : "off", now)
    .run();
}

/**
 * A ticked box: `off` becomes `pending`. A choice that is already `pending` or `on` stays as it
 * is. Says whether this call made it `pending`, which is when a confirmation email is due.
 */
export async function tick(db: D1Database, userId: string, now: number): Promise<boolean> {
  const result = await db
    .prepare(
      `INSERT INTO marketing_choices (user_id, status, changed_at) VALUES (?, 'pending', ?)
       ON CONFLICT(user_id) DO UPDATE SET status = 'pending', changed_at = excluded.changed_at
       WHERE marketing_choices.status = 'off'`,
    )
    .bind(userId, now)
    .run();
  return (result.meta.changes ?? 0) > 0;
}

/**
 * Opting out, at once and from any state: the choice is `off`, every confirmation link of the
 * account stops working, and an account that was `on` has its address queued so its contact is
 * removed. Says whether a removal was queued.
 */
export async function optOut(db: D1Database, userId: string, now: number): Promise<boolean> {
  const [queued] = await db.batch([
    db
      .prepare(
        `INSERT INTO marketing_outbox (email, next_attempt_at, created_at)
         SELECT lower(u.email), ?, ? FROM "user" u
           JOIN marketing_choices m ON m.user_id = u.id
          WHERE u.id = ? AND m.status = 'on'
         ON CONFLICT(email) DO UPDATE SET seq = seq + 1, attempts = 0,
           next_attempt_at = excluded.next_attempt_at`,
      )
      .bind(now, now, userId),
    db.prepare(`DELETE FROM marketing_confirmations WHERE user_id = ?`).bind(userId),
    db
      .prepare(
        `INSERT INTO marketing_choices (user_id, status, changed_at) VALUES (?, 'off', ?)
         ON CONFLICT(user_id) DO UPDATE SET status = 'off', changed_at = excluded.changed_at
         WHERE marketing_choices.status != 'off'`,
      )
      .bind(userId, now),
  ]);
  return (queued?.meta.changes ?? 0) > 0;
}

// ---------------------------------------------------------------------------------------------
// Confirmation links (plan/18 §4)

/** How long a confirmation link works: long enough to open the email the next evening. */
export const CONFIRM_LINK_MS = 48 * 60 * 60 * 1000;

/** A link's token is 32 random bytes in base64url: 43 characters. */
const TOKEN_SHAPE = /^[A-Za-z0-9_-]{43}$/;

export function isLinkToken(value: unknown): value is string {
  return typeof value === "string" && TOKEN_SHAPE.test(value);
}

/**
 * A new link for the account, or `null` when its choice is not `pending`: the one statement that
 * makes the link is the check, so an opt-out that came first leaves no link behind and no email
 * is sent for it. Only the hash of the token is kept. Older links stay until `endOlderLinks`.
 */
export async function createLink(
  db: D1Database,
  userId: string,
  now: number,
): Promise<{ token: string; hash: string } | null> {
  const token = generateRandomToken("", 32);
  const hash = await sha256Hex(token);
  const made = await db
    .prepare(
      `INSERT INTO marketing_confirmations (token_hash, user_id, created_at, expires_at)
       SELECT ?1, ?2, ?3, ?4
        WHERE EXISTS (SELECT 1 FROM marketing_choices WHERE user_id = ?2 AND status = 'pending')`,
    )
    .bind(hash, userId, now, now + CONFIRM_LINK_MS)
    .run();
  return (made.meta.changes ?? 0) > 0 ? { token, hash } : null;
}

/** Once a new link is on its way, the account's older ones stop working. */
export async function endOlderLinks(db: D1Database, userId: string, keepHash: string): Promise<void> {
  await db
    .prepare(`DELETE FROM marketing_confirmations WHERE user_id = ? AND token_hash != ?`)
    .bind(userId, keepHash)
    .run();
}

export async function dropLink(db: D1Database, hash: string): Promise<void> {
  await db.prepare(`DELETE FROM marketing_confirmations WHERE token_hash = ?`).bind(hash).run();
}

export type ConfirmResult = "confirmed" | "already_confirmed" | "expired" | "not_valid";

/**
 * The press on a link. One transaction: the choice of the link's account goes from `pending` to
 * `on`, the link is used up, and the address is queued for the email service. A link that was
 * used, replaced or has run out changes nothing, and neither does one of an account that is no
 * longer `pending`.
 */
export async function confirmLink(
  db: D1Database,
  token: string,
  now: number,
): Promise<{ result: ConfirmResult; email?: string }> {
  const hash = await sha256Hex(token);
  const live = `SELECT user_id FROM marketing_confirmations WHERE token_hash = ?2 AND used_at IS NULL AND expires_at > ?1`;
  const [turned] = await db.batch([
    db
      .prepare(
        `UPDATE marketing_choices SET status = 'on', changed_at = ?1
          WHERE status = 'pending' AND user_id = (${live})`,
      )
      .bind(now, hash),
    // Only the press that turned the choice on queues the address: its choice changed at `now`.
    db
      .prepare(
        `INSERT INTO marketing_outbox (email, next_attempt_at, created_at)
         SELECT lower(u.email), ?1, ?1 FROM "user" u
           JOIN marketing_choices m ON m.user_id = u.id
          WHERE m.status = 'on' AND m.changed_at = ?1 AND u.id = (${live})
         ON CONFLICT(email) DO UPDATE SET seq = seq + 1, attempts = 0,
           next_attempt_at = excluded.next_attempt_at`,
      )
      .bind(now, hash),
    db
      .prepare(
        `UPDATE marketing_confirmations SET used_at = ?1
          WHERE token_hash = ?2 AND used_at IS NULL AND expires_at > ?1`,
      )
      .bind(now, hash),
  ]);
  const row = await db
    .prepare(
      `SELECT c.used_at AS used_at, c.expires_at AS expires_at, lower(u.email) AS email,
              COALESCE(m.status, 'off') AS status
         FROM marketing_confirmations c
         JOIN "user" u ON u.id = c.user_id
         LEFT JOIN marketing_choices m ON m.user_id = c.user_id
        WHERE c.token_hash = ?`,
    )
    .bind(hash)
    .first<{ used_at: number | null; expires_at: number; email: string; status: MarketingStatus }>();
  if (!row) return { result: "not_valid" };
  if ((turned?.meta.changes ?? 0) > 0) return { result: "confirmed", email: row.email };
  if (row.used_at !== null) return { result: row.status === "on" ? "already_confirmed" : "not_valid" };
  return { result: row.expires_at <= now ? "expired" : "not_valid" };
}

// ---------------------------------------------------------------------------------------------
// How many confirmation emails may go (plan/18 §4)

const FIVE_MINUTES_MS = 5 * 60 * 1000;
const DAY_MS = 24 * 60 * 60 * 1000;
/** For one account, which has one email address: one in five minutes, three in a day. */
const PER_ACCOUNT_DAY = 3;
/** For one network address, whichever accounts it speaks for: five in a day. */
const PER_ADDRESS_DAY = 5;

export interface SendAllowance {
  allowed: boolean;
  /** When refused: how long until the limit that refused lets one through. */
  retryAfterMs: number;
  /** Gives the email back to the limits: it did not go. */
  giveBack: () => Promise<void>;
}

/**
 * Counts one confirmation email for the account and for the network address it was asked from
 * (only a keyed hash of the address is kept, as for pairing codes). The count is the check. An
 * email that is refused here counts for nothing.
 */
export async function allowSend(
  env: Env,
  userId: string,
  address: string,
  now: number,
): Promise<SendAllowance> {
  const db = env.DB;
  const from = await hmacSha256Hex(env.BETTER_AUTH_SECRET, `marketing-address:${clientOfAddress(address)}`);
  const limits: Array<[bucket: string, windowMs: number, most: number]> = [
    [`marketing:account:5m:${userId}`, FIVE_MINUTES_MS, 1],
    [`marketing:account:1d:${userId}`, DAY_MS, PER_ACCOUNT_DAY],
    [`marketing:address:1d:${from}`, DAY_MS, PER_ADDRESS_DAY],
  ];
  const buckets = limits.map(([bucket]) => bucket);
  let retryAfterMs = 0;
  for (const [bucket, windowMs, most] of limits) {
    const counted = await bump(db, bucket, now, windowMs);
    if (counted.count > most) retryAfterMs = Math.max(retryAfterMs, counted.retryAfterMs, 1000);
  }
  const giveBackAll = () => giveBack(db, buckets);
  if (retryAfterMs > 0) {
    await giveBackAll();
    return { allowed: false, retryAfterMs, giveBack: async () => undefined };
  }
  return { allowed: true, retryAfterMs: 0, giveBack: giveBackAll };
}
