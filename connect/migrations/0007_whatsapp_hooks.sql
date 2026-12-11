-- Separate hook addresses for WhatsApp Cloud API webhooks (plan/35, PROTOCOL.md §12.6).
-- Kept separate from `hooks` (Composio triggers) so enabling WhatsApp never overwrites a
-- computer's Composio hook URL. Only SHA-256 hashes of the URL token and Meta verify token
-- are stored.
CREATE TABLE IF NOT EXISTS "whatsapp_hooks" (
  "computer_id" TEXT NOT NULL PRIMARY KEY REFERENCES "computers" ("id") ON DELETE CASCADE,
  "token_hash" TEXT NOT NULL,
  "verify_token_hash" TEXT NOT NULL,
  "created_at" INTEGER NOT NULL
);
