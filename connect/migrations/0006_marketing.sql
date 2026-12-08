-- Email about zerohead, only for accounts that asked for it (plan/18, PROTOCOL.md §13).

-- An account's choice and when it last changed. `pending` is a ticked box that the address has
-- not confirmed yet; only `on` is ever given to the email service. No row means `off`.
CREATE TABLE IF NOT EXISTS "marketing_choices" (
  "user_id" TEXT NOT NULL PRIMARY KEY REFERENCES "user" ("id") ON DELETE CASCADE,
  "status" TEXT NOT NULL CHECK ("status" IN ('off', 'pending', 'on')),
  "changed_at" INTEGER NOT NULL
);

-- The confirmation links that were sent. Only the SHA-256 of a link's token is kept. A link works
-- once (`used_at`) and until `expires_at`.
CREATE TABLE IF NOT EXISTS "marketing_confirmations" (
  "token_hash" TEXT NOT NULL PRIMARY KEY,
  "user_id" TEXT NOT NULL REFERENCES "user" ("id") ON DELETE CASCADE,
  "created_at" INTEGER NOT NULL,
  "expires_at" INTEGER NOT NULL,
  "used_at" INTEGER
);

CREATE INDEX IF NOT EXISTS "marketing_confirmations_user_id_idx" ON "marketing_confirmations" ("user_id");

-- Addresses whose contact at the email service is not yet known to match the choice. A row says
-- only "sync this address": what to do is read from the choice when the row is tried, so an old
-- try can never undo a newer choice. `seq` grows with each change, and a row is deleted only by
-- the try that saw its latest `seq`. It has no reference to "user": a deleted account's row must
-- stay until its contact is removed.
CREATE TABLE IF NOT EXISTS "marketing_outbox" (
  "email" TEXT NOT NULL PRIMARY KEY,
  "seq" INTEGER NOT NULL DEFAULT 1,
  "attempts" INTEGER NOT NULL DEFAULT 0,
  "next_attempt_at" INTEGER NOT NULL,
  "locked_until" INTEGER NOT NULL DEFAULT 0,
  "last_error" TEXT,
  "created_at" INTEGER NOT NULL
);

-- Webhook messages already acted on, by the sender's message id.
CREATE TABLE IF NOT EXISTS "marketing_webhook_ids" (
  "id" TEXT NOT NULL PRIMARY KEY,
  "seen_at" INTEGER NOT NULL
);

-- Deleting an account that was opted in queues the removal of its contact.
CREATE TRIGGER IF NOT EXISTS "marketing_user_deleted" BEFORE DELETE ON "user"
WHEN EXISTS (SELECT 1 FROM "marketing_choices" WHERE "user_id" = OLD."id" AND "status" = 'on')
BEGIN
  UPDATE "marketing_outbox" SET "seq" = "seq" + 1, "attempts" = 0, "next_attempt_at" = 0 WHERE "email" = lower(OLD."email");
  INSERT INTO "marketing_outbox" ("email", "next_attempt_at", "created_at") SELECT lower(OLD."email"), 0, unixepoch() * 1000 WHERE NOT EXISTS (SELECT 1 FROM "marketing_outbox" WHERE "email" = lower(OLD."email"));
END;
