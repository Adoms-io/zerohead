/** Hook addresses in D1 (migration 0005, PROTOCOL.md §12.1). Only a hash of the token is kept. */
import { constantTimeEqual, generateRandomToken, sha256Hex, utf8Encode } from "../crypto/encoding.js";

/** Makes a new token for the computer, replacing its old one, and answers it once. */
export async function createHook(db: D1Database, computerId: string): Promise<{ token: string; created_at: number }> {
  const token = generateRandomToken("", 32);
  const createdAt = Date.now();
  await db
    .prepare(
      `INSERT INTO hooks (computer_id, token_hash, created_at) VALUES (?, ?, ?)
       ON CONFLICT(computer_id) DO UPDATE SET token_hash = excluded.token_hash,
         created_at = excluded.created_at`,
    )
    .bind(computerId, await sha256Hex(token), createdAt)
    .run();
  return { token, created_at: createdAt };
}

export async function deleteHook(db: D1Database, computerId: string): Promise<boolean> {
  const res = await db.prepare(`DELETE FROM hooks WHERE computer_id = ?`).bind(computerId).run();
  return (res.meta.changes ?? 0) > 0;
}

/** The computer's public key when `token` is its live hook token; `null` for anything else. */
export async function hookTarget(
  db: D1Database,
  computerId: string,
  token: string,
): Promise<{ public_key: string } | null> {
  if (token.length < 16 || token.length > 128) return null;
  const row = await db
    .prepare(
      `SELECT h.token_hash AS token_hash, c.public_key AS public_key
       FROM hooks h JOIN computers c ON c.id = h.computer_id
       WHERE h.computer_id = ?`,
    )
    .bind(computerId)
    .first<{ token_hash: string; public_key: string }>();
  const hash = await sha256Hex(token);
  if (!row || !constantTimeEqual(utf8Encode(row.token_hash), utf8Encode(hash))) return null;
  return { public_key: row.public_key };
}

/** Makes a separate WhatsApp hook token for the computer without disturbing Composio's hook. */
export async function createWhatsappHook(
  db: D1Database,
  computerId: string,
  verifyToken: string,
): Promise<{ token: string; created_at: number }> {
  const token = generateRandomToken("", 32);
  const createdAt = Date.now();
  await db
    .prepare(
      `INSERT INTO whatsapp_hooks (computer_id, token_hash, verify_token_hash, created_at)
       VALUES (?, ?, ?, ?)
       ON CONFLICT(computer_id) DO UPDATE SET token_hash = excluded.token_hash,
         verify_token_hash = excluded.verify_token_hash,
         created_at = excluded.created_at`,
    )
    .bind(computerId, await sha256Hex(token), await sha256Hex(verifyToken), createdAt)
    .run();
  return { token, created_at: createdAt };
}

export async function deleteWhatsappHook(db: D1Database, computerId: string): Promise<boolean> {
  const res = await db
    .prepare(`DELETE FROM whatsapp_hooks WHERE computer_id = ?`)
    .bind(computerId)
    .run();
  return (res.meta.changes ?? 0) > 0;
}

/** The computer's public key and verify-token hash when `token` is its live WhatsApp hook token. */
export async function whatsappHookTarget(
  db: D1Database,
  computerId: string,
  token: string,
): Promise<{ public_key: string; verify_token_hash: string } | null> {
  if (token.length < 16 || token.length > 128) return null;
  const row = await db
    .prepare(
      `SELECT h.token_hash AS token_hash, h.verify_token_hash AS verify_token_hash,
              c.public_key AS public_key
       FROM whatsapp_hooks h JOIN computers c ON c.id = h.computer_id
       WHERE h.computer_id = ?`,
    )
    .bind(computerId)
    .first<{ token_hash: string; verify_token_hash: string; public_key: string }>();
  const hash = await sha256Hex(token);
  if (!row || !constantTimeEqual(utf8Encode(row.token_hash), utf8Encode(hash))) return null;
  return { public_key: row.public_key, verify_token_hash: row.verify_token_hash };
}
