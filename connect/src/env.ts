import type { ComputerRelay } from "./relay/computer-relay.js";

export interface Env {
  DB: D1Database;
  COMPUTER_RELAY: DurableObjectNamespace<ComputerRelay>;
  /** The hosted web app (`web/dist-hosted`), served by `hosted-app.ts`. */
  ASSETS: Fetcher;

  BETTER_AUTH_SECRET: string;
  BETTER_AUTH_URL: string;

  ACCESS_PASS_PRIVATE_KEY_JWK: string;
  ACCESS_PASS_EXTRA_PUBLIC_JWKS?: string;

  VAPID_PRIVATE_KEY_JWK: string;
  VAPID_SUBJECT: string;

  /** Optional override for RFC 8628 polling interval (e.g. "5s" in production). */
  DEVICE_AUTH_POLL_INTERVAL?: string;

  /**
   * Optional comma-separated list of extra allowed push service hostnames
   * (exact host or `.suffix`) for local/automated testing only.
   */
  PUSH_ALLOWED_EXTRA_HOSTS?: string;

  /**
   * Local interop only. "1" or "true" lets the push path accept
   * http://127.0.0.1, http://localhost, and http://[::1] with an explicit port.
   * Leave unset in production.
   */
  PUSH_ALLOW_LOOPBACK?: string;

  /** Relay operational limits (stringified integers from Wrangler vars). */
  RELAY_MAX_DEVICES_PER_COMPUTER?: string;
  RELAY_DEVICE_RATE_LIMIT_MAX?: string;
  RELAY_DEVICE_RATE_LIMIT_WINDOW_MS?: string;
  RELAY_COMPUTER_RATE_LIMIT_MAX?: string;
  RELAY_COMPUTER_RATE_LIMIT_WINDOW_MS?: string;
  /**
   * Pairing by code (PROTOCOL.md §10). Failed attempts to use a code that one address may make
   * in ten minutes, and that all addresses together may make. Both have defaults; a test lowers
   * them.
   */
  PAIRING_ATTEMPTS_PER_ADDRESS?: string;
  PAIRING_ATTEMPTS_GLOBAL?: string;
  /** Most paired devices one computer may have. Default 8. */
  PAIRED_DEVICES_PER_COMPUTER?: string;

  /** Hook queue (PROTOCOL.md §12): most deliveries kept per computer (default 1000), how long
   * one is kept (default 72 hours) and how many are handed over before an acknowledgement
   * (default 16). Tests lower them. */
  HOOK_QUEUE_MAX?: string;
  HOOK_QUEUE_TTL_MS?: string;
  HOOK_IN_FLIGHT?: string;

  /**
   * Email about zerohead (plan/18, PROTOCOL.md §13), through Resend. All four are needed; with
   * any of them missing the feature is dormant: choices are stored, nothing is sent, the outbox
   * waits and the webhook route answers 404. The key and the webhook's signing secret are
   * secrets (`wrangler secret put`). `RESEND_FROM` is the sender, on a domain verified in
   * Resend. `RESEND_SEGMENT_ID` is the segment the broadcasts are sent to.
   */
  RESEND_API_KEY?: string;
  RESEND_WEBHOOK_SECRET?: string;
  RESEND_FROM?: string;
  RESEND_SEGMENT_ID?: string;
  /**
   * Local runs only: a loopback `http` address that stands in for `https://api.resend.com`.
   * Any other value is ignored. Leave unset in production.
   */
  RESEND_API_URL?: string;

  /** Optional upper bound on relay conn_id allocation (default 0xffffffff; for testing exhaustion). */
  RELAY_MAX_CONN_ID?: string;
}

export function getIssuer(env: Env): string {
  return env.BETTER_AUTH_URL.replace(/\/+$/g, "");
}

export function parsePositiveInt(raw: string | undefined, fallback: number): number {
  if (!raw) return fallback;
  const parsed = Number.parseInt(raw, 10);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : fallback;
}
