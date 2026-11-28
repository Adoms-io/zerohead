-- zerohead Connect domain tables: plans, computers, devices, push subscriptions

CREATE TABLE IF NOT EXISTS "plans" (
  "id" TEXT NOT NULL PRIMARY KEY,
  "max_computers" INTEGER NOT NULL,
  "max_devices" INTEGER NOT NULL,
  "created_at" INTEGER NOT NULL
);

INSERT OR IGNORE INTO "plans" ("id", "max_computers", "max_devices", "created_at")
VALUES ('free', 1, 1, 0);

CREATE TABLE IF NOT EXISTS "account_plans" (
  "user_id" TEXT NOT NULL PRIMARY KEY REFERENCES "user" ("id") ON DELETE CASCADE,
  "plan_id" TEXT NOT NULL REFERENCES "plans" ("id"),
  "updated_at" INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS "computers" (
  "id" TEXT NOT NULL PRIMARY KEY,
  "user_id" TEXT NOT NULL REFERENCES "user" ("id") ON DELETE CASCADE,
  "name" TEXT NOT NULL,
  "public_key" TEXT NOT NULL,
  "credential_hash" TEXT NOT NULL UNIQUE,
  "created_at" INTEGER NOT NULL,
  "updated_at" INTEGER NOT NULL,
  "last_seen_at" INTEGER
);

CREATE INDEX IF NOT EXISTS "computers_user_id_idx" ON "computers" ("user_id");

CREATE TABLE IF NOT EXISTS "devices" (
  "id" TEXT NOT NULL PRIMARY KEY,
  "user_id" TEXT NOT NULL REFERENCES "user" ("id") ON DELETE CASCADE,
  "name" TEXT NOT NULL,
  "public_key" TEXT NOT NULL,
  "public_key_hash" TEXT NOT NULL,
  "created_at" INTEGER NOT NULL,
  "updated_at" INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS "devices_user_id_idx" ON "devices" ("user_id");

CREATE TABLE IF NOT EXISTS "push_subscriptions" (
  "device_id" TEXT NOT NULL PRIMARY KEY REFERENCES "devices" ("id") ON DELETE CASCADE,
  "user_id" TEXT NOT NULL REFERENCES "user" ("id") ON DELETE CASCADE,
  "endpoint" TEXT NOT NULL,
  "created_at" INTEGER NOT NULL,
  "updated_at" INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS "push_subscriptions_user_id_idx" ON "push_subscriptions" ("user_id");
