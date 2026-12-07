-- Hook addresses for Composio triggers (plan/11 §6, PROTOCOL.md §12). A computer has at most one:
-- `https://<service>/hooks/<computer id>/<token>`. Only the SHA-256 of the token is kept; the
-- address is shown to the computer once, when it asks for it. A new address replaces the old one.
CREATE TABLE IF NOT EXISTS "hooks" (
  "computer_id" TEXT NOT NULL PRIMARY KEY REFERENCES "computers" ("id") ON DELETE CASCADE,
  "token_hash" TEXT NOT NULL,
  "created_at" INTEGER NOT NULL
);
