/**
 * Web Push for this device. Everything that touches the browser goes through {@link PushBrowser},
 * so tests stand in for it and nothing here ever has to reach a real push service.
 */

export interface PushSubscriptionLike {
  endpoint: string;
  toJSON(): { endpoint?: string; keys?: { p256dh?: string; auth?: string } };
  unsubscribe(): Promise<boolean>;
}

export interface PushRegistrationLike {
  pushManager: {
    getSubscription(): Promise<PushSubscriptionLike | null>;
    subscribe(options: {
      userVisibleOnly: boolean;
      applicationServerKey: Uint8Array;
    }): Promise<PushSubscriptionLike>;
  };
}

export interface PushBrowser {
  /** True on https pages and on the computer's own localhost. */
  secure: boolean;
  /** Service workers, the Push API and notifications all exist. */
  supported: boolean;
  permission(): NotificationPermission;
  requestPermission(): Promise<NotificationPermission>;
  registration(): Promise<PushRegistrationLike>;
}

/** The server calls this module needs. */
export interface PushServer {
  publicKey(): Promise<string>;
  subscribe(
    subscription: {
      endpoint: string;
      keys: { p256dh: string; auth: string };
    },
    options?: { live?: boolean },
  ): Promise<{ live?: boolean } | void>;
  /** This device's live notification. Absent on a computer that does not have it. */
  setLive?(live: boolean): Promise<{ live: boolean }>;
  /** `computerTold: false` when the subscription is gone at the service but the computer could not be told. */
  unsubscribe(endpoint?: string): Promise<void | { computerTold: boolean }>;
  test(): Promise<void>;
}

export type PushState =
  | { kind: "checking" }
  | { kind: "insecure" }
  | { kind: "unsupported" }
  | { kind: "blocked" }
  | { kind: "off" }
  | { kind: "on" };

const REGISTRATION_WAIT_MS = 10_000;

export function browserPushEnv(): PushBrowser {
  const w = typeof window === "undefined" ? undefined : window;
  const supported = Boolean(
    w &&
      typeof navigator !== "undefined" &&
      "serviceWorker" in navigator &&
      "PushManager" in w &&
      "Notification" in w,
  );
  return {
    secure: Boolean(w?.isSecureContext),
    supported,
    permission: () => (supported ? Notification.permission : "denied"),
    requestPermission: () => Notification.requestPermission(),
    registration: async () => {
      // `ready` never settles when no service worker is registered (a dev server), so wait a while.
      const ready = navigator.serviceWorker.ready;
      const timeout = new Promise<never>((_, reject) => {
        setTimeout(
          () => reject(new Error("The app's service worker is not running here.")),
          REGISTRATION_WAIT_MS,
        );
      });
      return (await Promise.race([ready, timeout])) as unknown as PushRegistrationLike;
    },
  };
}

export async function readPushState(browser: PushBrowser): Promise<PushState> {
  if (!browser.secure) return { kind: "insecure" };
  if (!browser.supported) return { kind: "unsupported" };
  const permission = browser.permission();
  if (permission === "denied") return { kind: "blocked" };
  if (permission !== "granted") return { kind: "off" };
  try {
    const registration = await browser.registration();
    const subscription = await registration.pushManager.getSubscription();
    return subscription ? { kind: "on" } : { kind: "off" };
  } catch {
    return { kind: "off" };
  }
}

/** base64url (no padding) to bytes, as `applicationServerKey` wants. */
export function base64UrlToBytes(value: string): Uint8Array {
  const base64 = value.replace(/-/g, "+").replace(/_/g, "/");
  const padded = base64 + "=".repeat((4 - (base64.length % 4)) % 4);
  const raw = atob(padded);
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i += 1) bytes[i] = raw.charCodeAt(i);
  return bytes;
}

function toServerSubscription(subscription: PushSubscriptionLike) {
  const json = subscription.toJSON();
  const endpoint = json.endpoint ?? subscription.endpoint;
  const p256dh = json.keys?.p256dh;
  const auth = json.keys?.auth;
  if (!endpoint || !p256dh || !auth) {
    throw new Error("The browser gave back an incomplete push subscription.");
  }
  return { endpoint, keys: { p256dh, auth } };
}

export type EnableResult =
  | { kind: "on"; live?: boolean }
  | { kind: "blocked" }
  | { kind: "dismissed" };

/**
 * A phone shows the live notification; a desktop does not, because the tab already shows the
 * state. The owner can change it afterwards.
 */
export function prefersLiveStatus(): boolean {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") return false;
  return (
    window.matchMedia("(pointer: coarse)").matches &&
    window.matchMedia("(max-width: 820px)").matches
  );
}

/** Asks permission, subscribes with the server's public key, and registers the result. */
export async function enablePush(
  browser: PushBrowser,
  server: PushServer,
  options?: { live?: boolean },
): Promise<EnableResult> {
  const permission = await browser.requestPermission();
  if (permission === "denied") return { kind: "blocked" };
  if (permission !== "granted") return { kind: "dismissed" };

  const publicKey = await server.publicKey();
  const registration = await browser.registration();
  const subscription = await registration.pushManager.subscribe({
    userVisibleOnly: true,
    applicationServerKey: base64UrlToBytes(publicKey),
  });
  try {
    const registered = options
      ? await server.subscribe(toServerSubscription(subscription), options)
      : await server.subscribe(toServerSubscription(subscription));
    return {
      kind: "on",
      ...(registered && typeof registered.live === "boolean" ? { live: registered.live } : {}),
    };
  } catch (error) {
    // Do not leave a browser subscription the server does not know about.
    await subscription.unsubscribe().catch(() => false);
    throw error;
  }
}

/** Drops this device's subscription on the server first, then in the browser. */
export async function disablePush(
  browser: PushBrowser,
  server: PushServer,
): Promise<{ computerTold: boolean }> {
  const registration = await browser.registration();
  const subscription = await registration.pushManager.getSubscription();
  const result = await server.unsubscribe(subscription?.endpoint);
  if (subscription) await subscription.unsubscribe();
  return { computerTold: !result || result.computerTold };
}

/**
 * After the owner re-pairs, the server has forgotten this browser's subscription while the
 * browser still has it. Registering it again is harmless (same endpoint replaces itself).
 */
export async function reregisterPush(
  browser: PushBrowser,
  server: PushServer,
): Promise<{ live?: boolean } | void> {
  const registration = await browser.registration();
  const subscription = await registration.pushManager.getSubscription();
  if (!subscription) return;
  // Omit `live`, so registering again does not change the owner's choice.
  return server.subscribe(toServerSubscription(subscription));
}
