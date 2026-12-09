/**
 * The account side of zerohead Connect, called from the hosted app on the service's own address
 * (connect/PROTOCOL.md §3, §4). The account session is the service's cookie: this code never
 * sees it, and nothing here puts a session anywhere a script can read. Everything about the
 * computer itself goes through the encrypted channel instead (`relaySocket.ts`).
 */
import {
  DeviceClient,
  DeviceRequestError,
  IndexedDbKeyStore,
  IndexedDbPinStore,
  deleteDeviceStorage,
  type ComputerRecord,
  type DeviceRecord,
  type PairedSession,
} from "./device";

export type { ComputerRecord, DeviceRecord, PairedSession };
export { DeviceRequestError };

/** What the app needs to know of a computer it opens: an account lists them, a paired device has one. */
export type HostedComputer = Pick<ComputerRecord, "id" | "name">;
/** What it needs to know of this browser's device. */
export type HostedDevice = Pick<DeviceRecord, "id" | "name">;

export interface AccountInfo {
  user: { id: string; email: string; name: string };
  plan: { id: string; max_computers: number; max_devices: number };
  usage: { computers: number; devices: number };
}

/** One client for the page: it keeps the device key and the pinned computer keys in IndexedDB. */
export function createDeviceClient(baseUrl: string = window.location.origin): DeviceClient {
  return new DeviceClient({
    baseUrl,
    keyStore: new IndexedDbKeyStore(),
    pins: new IndexedDbPinStore(),
  });
}

/** Better Auth answers `{message, code}`; the `/v1` routes answer `{error: {code, message}}`. */
async function failure(response: Response): Promise<DeviceRequestError> {
  const body = (await response.json().catch(() => null)) as {
    message?: unknown;
    code?: unknown;
    error?: { code?: unknown; message?: unknown };
  } | null;
  const code = body?.error?.code ?? body?.code;
  const message = body?.error?.message ?? body?.message;
  return new DeviceRequestError(
    response.status,
    typeof code === "string" ? code : "request_failed",
    typeof message === "string" ? message : `The service answered ${response.status}.`,
  );
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const response = await fetch(path, {
    method,
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
    credentials: "same-origin",
    cache: "no-store",
  });
  if (!response.ok) throw await failure(response);
  return (await response.json().catch(() => ({}))) as T;
}

/**
 * The signed-in account, or `null` when there is no session. The session route answers `null`
 * for "nobody" with a 200, so a signed-out page does not make the browser log a failed request.
 */
export async function getAccount(): Promise<AccountInfo | null> {
  try {
    const session = await call<{ user?: unknown } | null>("GET", "/api/auth/get-session");
    if (!session?.user) return null;
    return await call<AccountInfo>("GET", "/v1/me");
  } catch (error) {
    if (error instanceof DeviceRequestError && error.status === 401) return null;
    throw error;
  }
}

export async function signIn(email: string, password: string): Promise<void> {
  await call("POST", "/api/auth/sign-in/email", { email, password });
}

/**
 * `newsByEmail` is the box "Email me news about zerohead". It is sent only when ticked, and a
 * tick only asks: the service sends a confirmation email first (PROTOCOL.md §13).
 */
export async function signUp(name: string, email: string, password: string, newsByEmail = false): Promise<void> {
  await call("POST", "/api/auth/sign-up/email", {
    name,
    email,
    password,
    ...(newsByEmail ? { marketing_opt_in: true } : {}),
  });
}

// Email about zerohead: the signed-in account's own choice (PROTOCOL.md §13).

export interface MarketingView {
  /** `pending`: the box was ticked and the address has not confirmed it yet. */
  status: "off" | "pending" | "on";
  changed_at: number | null;
  /** Whether the service can send a confirmation email at all. */
  can_send: boolean;
}

/** What became of the confirmation email a tick asks for. `null`: none was due. */
export type Confirmation = "sent" | "limited" | "unavailable" | "failed";
export type ConfirmResult = "confirmed" | "already_confirmed" | "expired" | "not_valid";

interface MarketingAnswer {
  marketing: MarketingView;
  confirmation: Confirmation | null;
}

export async function getMarketing(): Promise<MarketingView> {
  return (await call<{ marketing: MarketingView }>("GET", "/v1/me/marketing")).marketing;
}

export async function setMarketing(optIn: boolean): Promise<MarketingAnswer> {
  const answer = await call<MarketingAnswer>("PUT", "/v1/me/marketing", { opt_in: optIn });
  return { marketing: answer.marketing, confirmation: answer.confirmation ?? null };
}

export async function resendMarketingConfirmation(): Promise<MarketingAnswer> {
  const answer = await call<MarketingAnswer>("POST", "/v1/me/marketing/resend", {});
  return { marketing: answer.marketing, confirmation: answer.confirmation ?? null };
}

/** The press on a confirmation link. The token is the link's own; no session is needed. */
export async function confirmMarketing(token: string): Promise<ConfirmResult> {
  try {
    return (await call<{ result: ConfirmResult }>("POST", "/v1/marketing/confirm", { token })).result;
  } catch (error) {
    // A token of the wrong shape is a link that does not work.
    if (error instanceof DeviceRequestError && error.status === 400) return "not_valid";
    throw error;
  }
}

/** Ends the account session at the service. The device and its key stay. */
export async function signOut(): Promise<void> {
  await call("POST", "/api/auth/sign-out", {});
}

export async function listDevices(): Promise<DeviceRecord[]> {
  return (await call<{ devices: DeviceRecord[] }>("GET", "/v1/devices")).devices;
}

/** Renames one of the account's computers on the service (`PATCH /v1/computers/:id`). */
export async function renameComputer(computerId: string, name: string): Promise<ComputerRecord> {
  return (await call<{ computer: ComputerRecord }>("PATCH", `/v1/computers/${encodeURIComponent(computerId)}`, { name }))
    .computer;
}

export async function removeDevice(deviceId: string): Promise<void> {
  await call("DELETE", `/v1/devices/${encodeURIComponent(deviceId)}`);
}

export async function removePushSubscription(deviceId: string): Promise<void> {
  try {
    await call("DELETE", `/v1/devices/${encodeURIComponent(deviceId)}/push-subscription`);
  } catch (error) {
    // Nothing to remove is the same as removed.
    if (!(error instanceof DeviceRequestError && error.status === 404)) throw error;
  }
}

export async function vapidPublicKey(): Promise<string> {
  return (await call<{ vapid_public_key: string }>("GET", "/v1/push/vapid-public-key"))
    .vapid_public_key;
}

/**
 * Removes the device's key and every pinned computer key from this browser, and deletes the
 * registration at the service. The registration goes first: a failure there leaves the key, so
 * the device can still be found and removed later. A device paired with a code removes itself
 * with its own credential (`paired`), an account's device with the account's session.
 */
export async function forgetDevice(deviceId: string | null, paired = false): Promise<void> {
  if (deviceId) {
    try {
      if (paired) await call("DELETE", "/v1/devices/me");
      else await removeDevice(deviceId);
    } catch (error) {
      // Already gone at the service (or signed out): the local key is what is left to remove.
      if (!(error instanceof DeviceRequestError && (error.status === 404 || error.status === 401))) {
        throw error;
      }
    }
  }
  await deleteDeviceStorage();
}
