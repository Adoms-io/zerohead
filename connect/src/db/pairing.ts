import {
  constantTimeEqual,
  generateRandomToken,
  hmacSha256Hex,
  sha256Hex,
  utf8Encode,
} from "../crypto/encoding.js";
import { validateP256PublicKey } from "../crypto/p256.js";
import type { Env } from "../env.js";
import { parsePositiveInt } from "../env.js";
import { ConnectError } from "../errors.js";
import type { ComputerRecord, DeviceRecord } from "./repository.js";
import { validateDisplayName } from "./repository.js";

/**
 * Pairing by code (PROTOCOL.md §10).
 *
 * A computer asks for a code and shows it. Another device sends the code with its public key and
 * gets a credential that works for that computer only. Everything secret is stored as a hash: the
 * code under a key only the service holds, the credential as a plain SHA-256 (it is 256 random
 * bits, so there is nothing to guess).
 */

/** 31 characters: the digits and capitals without 0, 1, I, L and O, which are read as each other. */
export const PAIRING_ALPHABET = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
/** 31^10 is about 8 × 10^14 (49.5 bits), against at most a few thousand tries in ten minutes. */
export const PAIRING_CODE_LENGTH = 10;
export const PAIRING_CODE_TTL_MS = 10 * 60 * 1000;
/** One computer may ask for this many codes in an hour. */
export const PAIRING_CODES_PER_HOUR = 10;
export const PAIRING_WINDOW_MS = 10 * 60 * 1000;
const DEFAULT_ATTEMPTS_PER_ADDRESS = 10;
const DEFAULT_ATTEMPTS_GLOBAL = 3000;
const DEFAULT_PAIRED_DEVICES_PER_COMPUTER = 8;
const GLOBAL_BUCKET = "all";
/** Redeemed and expired codes are kept this long, so a computer can still ask what became of one. */
const KEEP_CODES_MS = 24 * 60 * 60 * 1000;

export const DEVICE_CREDENTIAL_PREFIX = "zhd_";

export interface PairingCodeRecord {
  id: string;
  computer_id: string;
  created_at: number;
  expires_at: number;
  redeemed_at: number | null;
  device_id: string | null;
}

/** A random code. Bytes at or above 248 are skipped so every character is equally likely. */
export function generatePairingCode(): string {
  const limit = 256 - (256 % PAIRING_ALPHABET.length);
  let code = "";
  while (code.length < PAIRING_CODE_LENGTH) {
    const bytes = new Uint8Array(PAIRING_CODE_LENGTH * 2);
    crypto.getRandomValues(bytes);
    for (const byte of bytes) {
      if (byte < limit && code.length < PAIRING_CODE_LENGTH) {
        code += PAIRING_ALPHABET[byte % PAIRING_ALPHABET.length];
      }
    }
  }
  return code;
}

/** `ABCDE-FGHJK`, the way a person reads and types it. */
export function formatPairingCode(code: string): string {
  return `${code.slice(0, 5)}-${code.slice(5)}`;
}

/**
 * What a person typed, as the code: capitals only, no spaces or hyphens. `null` when it cannot
 * be a code at all (the wrong length, or a character the alphabet does not have).
 */
export function normalizePairingCode(raw: unknown): string | null {
  if (typeof raw !== "string" || raw.length > 64) return null;
  const code = raw.replace(/[\s-]/g, "").toUpperCase();
  if (code.length !== PAIRING_CODE_LENGTH) return null;
  for (const character of code) {
    if (!PAIRING_ALPHABET.includes(character)) return null;
  }
  return code;
}

function hashCode(env: Env, code: string): Promise<string> {
  return hmacSha256Hex(env.BETTER_AUTH_SECRET, `pairing-code:${code}`);
}

/**
 * The client an address stands for. IPv4-mapped IPv6 is the IPv4 address; any other IPv6 address
 * is its /64 (the first four groups of the expanded address), because one host owns a whole /64
 * and could otherwise use a new address for every try.
 */
export function clientOfAddress(raw: string): string {
  let address = raw.trim().toLowerCase().split("%")[0]!;
  if (!address.includes(":")) return address || "unknown";
  const mapped = /^(?:0{0,4}:){2,5}ffff:(\d+\.\d+\.\d+\.\d+)$/.exec(address);
  if (mapped) return mapped[1]!;
  // An embedded dotted IPv4 tail is two groups.
  const dotted = /^(.*:)(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(address);
  if (dotted) {
    const [a, b, c, d] = dotted.slice(2).map(Number) as [number, number, number, number];
    address = `${dotted[1]}${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
  }
  const halves = address.split("::");
  if (halves.length > 2) return address;
  const head = halves[0] ? halves[0].split(":") : [];
  const tail = halves.length === 2 && halves[1] ? halves[1].split(":") : [];
  const fill = halves.length === 2 ? 8 - head.length - tail.length : 0;
  const groups = [...head, ...Array(Math.max(fill, 0)).fill("0"), ...tail].map((g) => g.padStart(4, "0"));
  if (groups.length !== 8) return address;
  // ::ffff:a.b.c.d written in hex groups.
  if (groups.slice(0, 5).every((g) => g === "0000") && groups[5] === "ffff") {
    const hi = Number.parseInt(groups[6]!, 16);
    const lo = Number.parseInt(groups[7]!, 16);
    return `${hi >> 8}.${hi & 255}.${lo >> 8}.${lo & 255}`;
  }
  return `${groups.slice(0, 4).join(":")}::/64`;
}

/** The pairing code's rows hold no secret in the clear; this is the key for an address. */
function addressBucket(env: Env, address: string): Promise<string> {
  return hmacSha256Hex(env.BETTER_AUTH_SECRET, `pairing-address:${clientOfAddress(address)}`);
}

export function pairedDevicesPerComputer(env: Env): number {
  return parsePositiveInt(env.PAIRED_DEVICES_PER_COMPUTER, DEFAULT_PAIRED_DEVICES_PER_COMPUTER);
}

async function pairedDeviceCount(db: D1Database, computerId: string): Promise<number> {
  const row = await db
    .prepare(`SELECT COUNT(*) AS n FROM devices WHERE computer_id = ?`)
    .bind(computerId)
    .first<{ n: number }>();
  return row?.n ?? 0;
}

function tooManyPaired(limit: number): ConnectError {
  return new ConnectError(
    403,
    "too_many_paired_devices",
    `This computer already has ${limit} paired devices. Remove one on the computer first.`,
    { limit },
  );
}

// ---------------------------------------------------------------------------------------------
// The computer's side

/**
 * A new code for a computer. The computer's earlier unused codes stop working, so there is one
 * live code at a time.
 */
export async function createPairingCode(
  env: Env,
  computer: ComputerRecord,
): Promise<{ id: string; code: string; expires_at: number }> {
  const db = env.DB;
  const now = Date.now();
  const limit = pairedDevicesPerComputer(env);
  if ((await pairedDeviceCount(db, computer.id)) >= limit) throw tooManyPaired(limit);
  // Counted in a row of its own, because the computer's old codes are deleted below and could
  // not be counted.
  const bucket = `codes:${computer.id}`;
  const asked = await bump(db, bucket, now, 60 * 60 * 1000);
  if (asked.count > PAIRING_CODES_PER_HOUR) {
    await giveBack(db, [bucket]);
    throw new ConnectError(
      429,
      "rate_limited",
      "This computer asked for too many pairing codes. Try again in a while.",
      { retry_after_s: Math.max(1, Math.ceil(asked.retryAfterMs / 1000)) },
    );
  }

  const id = crypto.randomUUID();
  const code = generatePairingCode();
  const expiresAt = now + PAIRING_CODE_TTL_MS;
  await db.batch([
    db.prepare(`DELETE FROM pairing_codes WHERE computer_id = ? AND redeemed_at IS NULL`).bind(computer.id),
    db.prepare(`DELETE FROM pairing_codes WHERE expires_at < ?`).bind(now - KEEP_CODES_MS),
    db
      .prepare(
        `INSERT INTO pairing_codes (id, computer_id, code_hash, created_at, expires_at)
         VALUES (?, ?, ?, ?, ?)`,
      )
      .bind(id, computer.id, await hashCode(env, code), now, expiresAt),
  ]);
  console.log(JSON.stringify({ event: "pairing.created", computer_id: computer.id, pairing_id: id }));
  return { id, code, expires_at: expiresAt };
}

export interface PairingStatus {
  id: string;
  status: "pending" | "redeemed" | "expired";
  expires_at: number;
  redeemed_at: number | null;
  device: { id: string; name: string } | null;
}

/** What became of a code, for the computer that asked for it. `null` for another computer's. */
export async function getPairingStatus(
  db: D1Database,
  computerId: string,
  id: string,
): Promise<PairingStatus | null> {
  const row = await db
    .prepare(
      `SELECT c.id, c.computer_id, c.created_at, c.expires_at, c.redeemed_at, c.device_id,
              d.name AS device_name
       FROM pairing_codes c LEFT JOIN devices d ON d.id = c.device_id
       WHERE c.id = ? AND c.computer_id = ?`,
    )
    .bind(id, computerId)
    .first<PairingCodeRecord & { device_name: string | null }>();
  if (!row) return null;
  const status =
    row.redeemed_at !== null ? "redeemed" : row.expires_at <= Date.now() ? "expired" : "pending";
  return {
    id: row.id,
    status,
    expires_at: row.expires_at,
    redeemed_at: row.redeemed_at,
    device: row.device_id && row.device_name ? { id: row.device_id, name: row.device_name } : null,
  };
}

export async function cancelPairingCode(
  db: D1Database,
  computerId: string,
  id: string,
): Promise<boolean> {
  const result = await db
    .prepare(`DELETE FROM pairing_codes WHERE id = ? AND computer_id = ? AND redeemed_at IS NULL`)
    .bind(id, computerId)
    .run();
  return (result.meta.changes ?? 0) > 0;
}

/** Removes a device paired to this computer. `false` for any other device. */
export async function deletePairedDevice(
  db: D1Database,
  computerId: string,
  deviceId: string,
): Promise<boolean> {
  const result = await db
    .prepare(`DELETE FROM devices WHERE id = ? AND computer_id = ?`)
    .bind(deviceId, computerId)
    .run();
  return (result.meta.changes ?? 0) > 0;
}

// ---------------------------------------------------------------------------------------------
// The device's side

/**
 * Counts one more attempt in a bucket and says how many there are in its window now. The
 * increment is the check: one statement, so requests that start together are counted one by one
 * and no more than the limit get past.
 */
export async function bump(
  db: D1Database,
  bucket: string,
  now: number,
  windowMs: number,
): Promise<{ count: number; retryAfterMs: number }> {
  const stale = now - windowMs;
  const row = await db
    .prepare(
      `INSERT INTO pairing_attempts (bucket, window_start, count) VALUES (?, ?, 1)
       ON CONFLICT(bucket) DO UPDATE SET
         count = CASE WHEN window_start <= ? THEN 1 ELSE count + 1 END,
         window_start = CASE WHEN window_start <= ? THEN ? ELSE window_start END
       RETURNING count, window_start`,
    )
    .bind(bucket, now, stale, stale, now)
    .first<{ count: number; window_start: number }>();
  if (!row) throw new ConnectError(500, "internal_error", "Internal server error");
  return { count: row.count, retryAfterMs: Math.max(0, row.window_start + windowMs - now) };
}

/** Gives back an attempt that should not count (a right code, a try that was refused). */
export async function giveBack(db: D1Database, buckets: string[]): Promise<void> {
  await db.batch(
    buckets.map((bucket) =>
      db.prepare(`UPDATE pairing_attempts SET count = MAX(count - 1, 0) WHERE bucket = ?`).bind(bucket),
    ),
  );
}

/** The same answer for a wrong, a used and an expired code: it says nothing about which. */
function invalidCode(): ConnectError {
  return new ConnectError(
    400,
    "invalid_pairing_code",
    "That code is not valid. Check it, or ask the computer for a new one.",
  );
}

export interface RedeemInput {
  /** What the person typed. */
  code: unknown;
  name: unknown;
  publicKey: unknown;
  /** The client's address, as the platform reports it. Only a keyed hash of it is kept. */
  address: string;
}

export interface RedeemResult {
  device: DeviceRecord;
  /** The device credential, shown once. */
  credential: string;
  computer: ComputerRecord;
}

/**
 * Uses a code: the one request that does makes a device of that computer and returns its
 * credential. Whatever goes wrong for a code that is not good (wrong, used, expired, malformed)
 * looks the same, and counts against the address and against the whole service.
 */
export async function redeemPairingCode(env: Env, input: RedeemInput): Promise<RedeemResult> {
  const db = env.DB;
  // The device's own part is checked first, so nothing about the code decides which error comes.
  const name = validateDisplayName(input.name);
  if (typeof input.publicKey !== "string") {
    throw new ConnectError(400, "invalid_public_key", "public_key must be a base64url string");
  }
  const key = await validateP256PublicKey(input.publicKey);

  const now = Date.now();
  const addressKey = await addressBucket(env, input.address);
  const perAddress = parsePositiveInt(env.PAIRING_ATTEMPTS_PER_ADDRESS, DEFAULT_ATTEMPTS_PER_ADDRESS);
  const global = parsePositiveInt(env.PAIRING_ATTEMPTS_GLOBAL, DEFAULT_ATTEMPTS_GLOBAL);
  // The increment is the check (see `bump`): a try is counted before it is made.
  const mine = await bump(db, addressKey, now, PAIRING_WINDOW_MS);
  const refuse = async (when: { retryAfterMs: number }, buckets: string[]): Promise<never> => {
    await giveBack(db, buckets);
    console.log(JSON.stringify({ event: "pairing.rate_limited", address: addressKey.slice(0, 12) }));
    throw new ConnectError(429, "rate_limited", "Too many wrong codes. Wait and try again.", {
      retry_after_s: Math.max(1, Math.ceil(when.retryAfterMs / 1000)),
    });
  };
  if (mine.count > perAddress) return refuse(mine, [addressKey]);
  const everyone = await bump(db, GLOBAL_BUCKET, now, PAIRING_WINDOW_MS);
  // A refused try counts for nothing, so a blocked address cannot use up the service's budget.
  if (everyone.count > global) return refuse(everyone, [addressKey, GLOBAL_BUCKET]);

  /** A try that was not a wrong guess (the code was right) is not counted. */
  const forgive = () => giveBack(db, [addressKey, GLOBAL_BUCKET]);

  const fail = async (reason: string): Promise<never> => {
    console.log(
      JSON.stringify({ event: "pairing.failed", reason, address: addressKey.slice(0, 12) }),
    );
    throw invalidCode();
  };

  const code = normalizePairingCode(input.code);
  if (!code) return fail("malformed");
  const hash = await hashCode(env, code);
  const row = await db
    .prepare(
      `SELECT id, computer_id, code_hash, expires_at, redeemed_at FROM pairing_codes WHERE code_hash = ?`,
    )
    .bind(hash)
    .first<{
      id: string;
      computer_id: string;
      code_hash: string;
      expires_at: number;
      redeemed_at: number | null;
    }>();
  if (!row || !constantTimeEqual(utf8Encode(row.code_hash), utf8Encode(hash))) {
    return fail("unknown");
  }
  if (row.redeemed_at !== null) return fail("used");
  if (row.expires_at <= now) return fail("expired");

  // The one request that sets `redeemed_at` has the code; another one at the same time gets none.
  const claim = await db
    .prepare(
      `UPDATE pairing_codes SET redeemed_at = ? WHERE id = ? AND redeemed_at IS NULL AND expires_at > ?`,
    )
    .bind(now, row.id, now)
    .run();
  if ((claim.meta.changes ?? 0) === 0) return fail("used");

  const afterClaim = async (): Promise<RedeemResult> => {
    const computer = await db
      .prepare(
        `SELECT id, user_id, name, public_key, created_at, updated_at, last_seen_at
         FROM computers WHERE id = ?`,
      )
      .bind(row.computer_id)
      .first<ComputerRecord>();
    if (!computer) {
      // The computer was unlinked after the code was made.
      return fail("unlinked");
    }

    const limit = pairedDevicesPerComputer(env);
    const id = crypto.randomUUID();
    const credential = generateRandomToken(DEVICE_CREDENTIAL_PREFIX, 32);
    // The same browser key pairing again is the same device: its old row goes in the same batch.
    const replaced = await db
      .prepare(`SELECT id FROM devices WHERE computer_id = ? AND public_key_hash = ?`)
      .bind(computer.id, key.hash)
      .first<{ id: string }>();
    const [, inserted] = await db.batch([
      db.prepare(`DELETE FROM devices WHERE computer_id = ? AND public_key_hash = ?`).bind(computer.id, key.hash),
      db
        .prepare(
          `INSERT INTO devices
             (id, user_id, name, public_key, public_key_hash, computer_id, credential_hash, created_at, updated_at)
           SELECT ?, ?, ?, ?, ?, ?, ?, ?, ?
           WHERE (SELECT COUNT(*) FROM devices WHERE computer_id = ?) < ?`,
        )
        .bind(
          id,
          computer.user_id,
          name,
          key.normalized,
          key.hash,
          computer.id,
          await sha256Hex(credential),
          now,
          now,
          computer.id,
          limit,
        ),
    ]);
    if ((inserted!.meta.changes ?? 0) === 0) {
      // The code was right, so this is not a guess: it is given back (below) and the reason said.
      throw tooManyPaired(limit);
    }
    await db.prepare(`UPDATE pairing_codes SET device_id = ? WHERE id = ?`).bind(id, row.id).run();
    if (replaced) {
      // Whatever the old row still had open is closed.
      await env.COMPUTER_RELAY.getByName(computer.id).disconnectDevice(replaced.id).catch(() => undefined);
    }
    console.log(
      JSON.stringify({ event: "pairing.redeemed", computer_id: computer.id, pairing_id: row.id, device_id: id }),
    );
    return {
      device: {
        id,
        user_id: computer.user_id,
        name,
        public_key: key.normalized,
        public_key_hash: key.hash,
        computer_id: computer.id,
        created_at: now,
        updated_at: now,
      },
      credential,
      computer,
    };
  };

  try {
    const done = await afterClaim();
    await forgive();
    return done;
  } catch (error) {
    // Whatever went wrong after the code was taken, the code is not spent: a right code is not
    // burnt by a failure of ours or a computer that is full.
    await db
      .prepare(`UPDATE pairing_codes SET redeemed_at = NULL WHERE id = ?`)
      .bind(row.id)
      .run()
      .catch(() => undefined);
    if (error instanceof ConnectError && error.code !== "invalid_pairing_code") await forgive().catch(() => undefined);
    throw error;
  }
}

/**
 * The paired device a credential belongs to. `null` when there is none. Looked up by the hash,
 * then compared in constant time like the computer's credential.
 */
export async function authenticateDeviceCredential(
  db: D1Database,
  credential: string,
): Promise<(DeviceRecord & { computer_id: string }) | null> {
  if (!credential.startsWith(DEVICE_CREDENTIAL_PREFIX) || credential.length < 16 || credential.length > 128) {
    return null;
  }
  const hash = await sha256Hex(credential);
  const row = await db
    .prepare(
      `SELECT id, user_id, name, public_key, public_key_hash, computer_id, credential_hash, created_at, updated_at
       FROM devices WHERE credential_hash = ?`,
    )
    .bind(hash)
    .first<DeviceRecord & { credential_hash: string }>();
  if (!row || row.computer_id === null) return null;
  if (!constantTimeEqual(utf8Encode(row.credential_hash), utf8Encode(hash))) return null;
  const { credential_hash: _hash, ...device } = row;
  return device as DeviceRecord & { computer_id: string };
}

/** A computer by ID alone, for the device that belongs to it. */
export async function getComputerById(
  db: D1Database,
  computerId: string,
): Promise<ComputerRecord | null> {
  return db
    .prepare(
      `SELECT id, user_id, name, public_key, created_at, updated_at, last_seen_at
       FROM computers WHERE id = ?`,
    )
    .bind(computerId)
    .first<ComputerRecord>();
}
