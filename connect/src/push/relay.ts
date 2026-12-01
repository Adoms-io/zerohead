import { base64UrlDecode, toArrayBuffer } from "../crypto/encoding.js";
import { signVapidAuthorizationHeader } from "../crypto/vapid.js";
import {
  deletePushSubscription,
  getPushSubscriptionForUserDevice,
} from "../db/repository.js";
import type { Env } from "../env.js";
import { ConnectError } from "../errors.js";
import { allowPushLoopback, validatePushEndpoint } from "./endpoint.js";

export type PushFetch = (
  input: string | URL | Request,
  init?: RequestInit,
) => Promise<Response>;

export const PUSH_MAX_CIPHERTEXT_BYTES = 4096;
export const PUSH_MAX_TTL_SECONDS = 2_419_200; // 28 days

export const VALID_PUSH_URGENCIES = new Set([
  "very-low",
  "low",
  "normal",
  "high",
] as const);

export type PushUrgency = "very-low" | "low" | "normal" | "high";

export interface SendPushInput {
  env: Env;
  userId: string;
  /** The computer that sends. */
  computerId?: string;
  deviceId: unknown;
  ciphertext: unknown;
  ttl: unknown;
  urgency: unknown;
  pushFetch?: PushFetch;
}

export async function sendPushNotification(
  input: SendPushInput,
): Promise<{ delivered: true; status: number }> {
  if (typeof input.deviceId !== "string" || input.deviceId.trim().length === 0) {
    throw new ConnectError(400, "invalid_request", "device_id is required");
  }
  if (typeof input.ciphertext !== "string" || input.ciphertext.length === 0) {
    throw new ConnectError(
      400,
      "invalid_request",
      "ciphertext must be a non-empty base64url-encoded aes128gcm payload",
    );
  }

  let rawCiphertext: Uint8Array;
  try {
    rawCiphertext = base64UrlDecode(input.ciphertext);
  } catch {
    throw new ConnectError(
      400,
      "invalid_request",
      "ciphertext must be valid base64url",
    );
  }
  if (rawCiphertext.byteLength === 0 || rawCiphertext.byteLength > PUSH_MAX_CIPHERTEXT_BYTES) {
    throw new ConnectError(
      400,
      "invalid_request",
      `ciphertext decoded length must be between 1 and ${PUSH_MAX_CIPHERTEXT_BYTES} bytes`,
    );
  }

  const ttl = input.ttl === undefined ? 86_400 : input.ttl;
  if (
    typeof ttl !== "number" ||
    !Number.isInteger(ttl) ||
    ttl < 0 ||
    ttl > PUSH_MAX_TTL_SECONDS
  ) {
    throw new ConnectError(
      400,
      "invalid_request",
      `ttl must be an integer between 0 and ${PUSH_MAX_TTL_SECONDS}`,
    );
  }

  const urgency = input.urgency === undefined ? "normal" : input.urgency;
  if (
    typeof urgency !== "string" ||
    !VALID_PUSH_URGENCIES.has(urgency as PushUrgency)
  ) {
    throw new ConnectError(
      400,
      "invalid_request",
      "urgency must be one of: very-low, low, normal, high",
    );
  }

  const sub = await getPushSubscriptionForUserDevice(
    input.env.DB,
    input.userId,
    input.deviceId,
    input.computerId,
  );
  if (!sub) {
    throw new ConnectError(
      404,
      "push_subscription_not_found",
      "No push subscription registered for this device",
    );
  }

  // Re-validate the stored endpoint at send time to prevent SSRF via
  // tampered or legacy database rows.
  const validatedEndpoint = validatePushEndpoint(
    sub.endpoint,
    input.env.PUSH_ALLOWED_EXTRA_HOSTS,
    allowPushLoopback(input.env.PUSH_ALLOW_LOOPBACK),
  );

  const { authorization } = await signVapidAuthorizationHeader({
    vapidPrivateKeyJwkJson: input.env.VAPID_PRIVATE_KEY_JWK,
    subject: input.env.VAPID_SUBJECT,
    endpoint: validatedEndpoint,
  });

  const outboundFetch: PushFetch = input.pushFetch ?? ((req, init) => fetch(req, init));
  const upstream = await outboundFetch(validatedEndpoint, {
    method: "POST",
    redirect: "manual",
    headers: {
      Authorization: authorization,
      "Content-Encoding": "aes128gcm",
      "Content-Type": "application/octet-stream",
      TTL: String(ttl),
      Urgency: urgency,
    },
    body: toArrayBuffer(rawCiphertext),
  });

  if (
    upstream.type === "opaqueredirect" ||
    (upstream.status >= 300 && upstream.status < 400)
  ) {
    throw new ConnectError(
      502,
      "push_delivery_failed",
      `Push service returned redirect status ${upstream.status}; redirects are not followed`,
      { upstream_status: upstream.status },
    );
  }

  if (upstream.status === 404 || upstream.status === 410) {
    await deletePushSubscription(input.env.DB, input.userId, input.deviceId);
    throw new ConnectError(
      410,
      "push_subscription_gone",
      "Push subscription is no longer valid and has been deleted",
      { upstream_status: upstream.status },
    );
  }

  if (!upstream.ok) {
    throw new ConnectError(
      502,
      "push_delivery_failed",
      `Push service returned status ${upstream.status}`,
      { upstream_status: upstream.status },
    );
  }

  return { delivered: true, status: upstream.status };
}
