/**
 * An account's choice about email on zerohead's news, in D1 (migration 0006, plan/18,
 * PROTOCOL.md §13). `pending` is a ticked box that the address has not confirmed; only the link
 * in a confirmation email makes it `on`. No row is `off`.
 */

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
