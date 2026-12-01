-- Pairing by code (PROTOCOL.md §10): a computer shows a short code, another device enters it and
-- becomes a device of that computer alone, with no account session.

-- A paired device is a row of `devices` that belongs to one computer. `computer_id` is NULL for a
-- device registered from an account session. `credential_hash` is the SHA-256 of the device
-- credential (`zhd_...`), which only a paired device has. Neither column is ever sent to a client.
ALTER TABLE devices ADD COLUMN computer_id TEXT REFERENCES computers (id) ON DELETE CASCADE;
ALTER TABLE devices ADD COLUMN credential_hash TEXT;

CREATE UNIQUE INDEX IF NOT EXISTS "devices_credential_hash_idx"
  ON "devices" ("credential_hash") WHERE "credential_hash" IS NOT NULL;
-- One browser key is one device of a computer: pairing again with the same key replaces the row.
CREATE UNIQUE INDEX IF NOT EXISTS "devices_computer_key_idx"
  ON "devices" ("computer_id", "public_key_hash") WHERE "computer_id" IS NOT NULL;
CREATE INDEX IF NOT EXISTS "devices_computer_id_idx"
  ON "devices" ("computer_id") WHERE "computer_id" IS NOT NULL;

-- A pairing code. Only a keyed hash of the code is stored. A code works once: `redeemed_at` is set
-- by the one request that takes it. The row stays a while after use so the computer can learn who
-- paired, then it is deleted with the computer or by the next code the computer asks for.
CREATE TABLE IF NOT EXISTS "pairing_codes" (
  "id" TEXT NOT NULL PRIMARY KEY,
  "computer_id" TEXT NOT NULL REFERENCES "computers" ("id") ON DELETE CASCADE,
  "code_hash" TEXT NOT NULL UNIQUE,
  "created_at" INTEGER NOT NULL,
  "expires_at" INTEGER NOT NULL,
  "redeemed_at" INTEGER,
  "device_id" TEXT REFERENCES "devices" ("id") ON DELETE SET NULL
);

CREATE INDEX IF NOT EXISTS "pairing_codes_computer_id_idx" ON "pairing_codes" ("computer_id");

-- Attempts counted per window: one row per bucket (an address, the whole service, or the codes a
-- computer asked for). The increment is the check, so a burst cannot get past the limit. An
-- address is stored only as a keyed hash.
CREATE TABLE IF NOT EXISTS "pairing_attempts" (
  "bucket" TEXT NOT NULL PRIMARY KEY,
  "window_start" INTEGER NOT NULL,
  "count" INTEGER NOT NULL
);
