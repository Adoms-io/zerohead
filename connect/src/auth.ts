import { betterAuth } from "better-auth";
import { bearer, deviceAuthorization } from "better-auth/plugins";
import type { Env } from "./env.js";
import { getIssuer } from "./env.js";

export const ALLOWED_DEVICE_CLIENT_IDS = new Set([
  "zerohead-cli",
  "zerohead-server",
]);

/**
 * Creates a per-request Better Auth instance bound to Cloudflare D1.
 *
 * Security notes:
 * - Session JWT issuance paths (`/token`) are explicitly disabled and the
 *   Better Auth JWT plugin is NOT mounted, so a browser session token can
 *   never be minted as or confused with a zerohead Connect access pass.
 * - `bearer()` enables `Authorization: Bearer <session_token>` for headless
 *   clients (computers after the RFC 8628 device-code flow and native clients).
 */
type TimeString = `${number}${"s" | "m" | "h" | "d"}`;

function parseTimeString(raw: string | undefined, fallback: TimeString): TimeString {
  if (raw && /^\d+(s|m|h|d)$/.test(raw)) {
    return raw as TimeString;
  }
  return fallback;
}

/** What a request may ask of the instance it makes. */
export interface AuthHooks {
  /**
   * Called once Better Auth has made a user, inside the request that made it. A failure here is
   * logged and does not fail the sign-up: the account then has no choice stored, which is "off".
   */
  onUserCreated?: (user: { id: string; email: string; name: string }) => Promise<void>;
}

export function createAuth(env: Env, hooks: AuthHooks = {}) {
  const baseURL = getIssuer(env);
  const pollInterval = parseTimeString(env.DEVICE_AUTH_POLL_INTERVAL, "5s");

  return betterAuth({
    database: env.DB,
    secret: env.BETTER_AUTH_SECRET,
    baseURL,
    basePath: "/api/auth",
    emailAndPassword: {
      enabled: true,
    },
    disabledPaths: ["/token"],
    trustedOrigins: [baseURL],
    databaseHooks: {
      user: {
        create: {
          after: async (user) => {
            try {
              await hooks.onUserCreated?.({ id: user.id, email: user.email, name: user.name });
            } catch {
              console.error(JSON.stringify({ event: "auth.user_created_hook_failed" }));
            }
          },
        },
      },
    },
    plugins: [
      bearer(),
      deviceAuthorization({
        verificationUri: `${baseURL}/device`,
        expiresIn: "15m",
        interval: pollInterval,
        validateClient: (clientId: string) => ALLOWED_DEVICE_CLIENT_IDS.has(clientId),
      }),
    ],
  });
}

export type AuthInstance = ReturnType<typeof createAuth>;
