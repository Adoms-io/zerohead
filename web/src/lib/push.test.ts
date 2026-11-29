import { describe, expect, it, vi } from "vitest";
import {
  base64UrlToBytes,
  disablePush,
  enablePush,
  readPushState,
  reregisterPush,
  type PushBrowser,
  type PushServer,
  type PushSubscriptionLike,
} from "./push";

function subscription(endpoint = "https://push.example.invalid/abc"): PushSubscriptionLike & {
  unsubscribe: ReturnType<typeof vi.fn>;
} {
  return {
    endpoint,
    toJSON: () => ({ endpoint, keys: { p256dh: "p256dh-key", auth: "auth-key" } }),
    unsubscribe: vi.fn(async () => true),
  };
}

interface Rig {
  browser: PushBrowser;
  server: PushServer & {
    publicKey: ReturnType<typeof vi.fn>;
    subscribe: ReturnType<typeof vi.fn>;
    unsubscribe: ReturnType<typeof vi.fn>;
    test: ReturnType<typeof vi.fn>;
  };
  current: { value: PushSubscriptionLike | null };
  subscribeCalls: Array<{ userVisibleOnly: boolean; applicationServerKey: Uint8Array }>;
  requestPermission: ReturnType<typeof vi.fn>;
}

function rig(
  options: {
    secure?: boolean;
    supported?: boolean;
    permission?: NotificationPermission;
    asked?: NotificationPermission;
    existing?: PushSubscriptionLike | null;
    subscribeResult?: PushSubscriptionLike;
    serverSubscribeFails?: boolean;
  } = {},
): Rig {
  let permission = options.permission ?? "default";
  const current = { value: options.existing ?? null };
  const subscribeCalls: Rig["subscribeCalls"] = [];
  const requestPermission = vi.fn(async () => {
    permission = options.asked ?? "granted";
    return permission;
  });
  const browser: PushBrowser = {
    secure: options.secure ?? true,
    supported: options.supported ?? true,
    permission: () => permission,
    requestPermission,
    registration: async () => ({
      pushManager: {
        getSubscription: async () => current.value,
        subscribe: async (opts) => {
          subscribeCalls.push(opts);
          current.value = options.subscribeResult ?? subscription();
          return current.value;
        },
      },
    }),
  };
  const server = {
    publicKey: vi.fn(async () => "BAEC_w"), // bytes 04 01 02 ff
    subscribe: vi.fn(async () => {
      if (options.serverSubscribeFails) throw new Error("server said no");
    }),
    unsubscribe: vi.fn(async () => undefined),
    test: vi.fn(async () => undefined),
  };
  return { browser, server, current, subscribeCalls, requestPermission };
}

describe("push state", () => {
  it("plain http on a network address is 'insecure', and no push API is touched", async () => {
    const r = rig({ secure: false, supported: false });
    expect(await readPushState(r.browser)).toEqual({ kind: "insecure" });
  });

  it("a secure page in a browser without the push APIs is 'unsupported'", async () => {
    expect(await readPushState(rig({ supported: false }).browser)).toEqual({ kind: "unsupported" });
  });

  it("a denied permission is 'blocked'", async () => {
    expect(await readPushState(rig({ permission: "denied" }).browser)).toEqual({ kind: "blocked" });
  });

  it("an undecided permission is 'off'", async () => {
    expect(await readPushState(rig({ permission: "default" }).browser)).toEqual({ kind: "off" });
  });

  it("granted with a subscription is 'on'; granted without one is 'off'", async () => {
    expect(
      await readPushState(rig({ permission: "granted", existing: subscription() }).browser),
    ).toEqual({ kind: "on" });
    expect(await readPushState(rig({ permission: "granted" }).browser)).toEqual({ kind: "off" });
  });
});

describe("base64UrlToBytes", () => {
  it("decodes the url-safe alphabet without padding", () => {
    expect(Array.from(base64UrlToBytes("BAEC_w"))).toEqual([4, 1, 2, 255]);
    expect(Array.from(base64UrlToBytes("-_8"))).toEqual([251, 255]);
  });
});

describe("enablePush", () => {
  it("asks permission, subscribes with the server's key, then registers the subscription", async () => {
    const r = rig();
    const result = await enablePush(r.browser, r.server);
    expect(result).toEqual({ kind: "on" });
    expect(r.requestPermission).toHaveBeenCalledOnce();
    expect(r.server.publicKey).toHaveBeenCalledOnce();
    expect(r.subscribeCalls).toHaveLength(1);
    expect(r.subscribeCalls[0]!.userVisibleOnly).toBe(true);
    expect(Array.from(r.subscribeCalls[0]!.applicationServerKey)).toEqual([4, 1, 2, 255]);
    expect(r.server.subscribe).toHaveBeenCalledWith({
      endpoint: "https://push.example.invalid/abc",
      keys: { p256dh: "p256dh-key", auth: "auth-key" },
    });
  });

  it("a denied prompt subscribes to nothing and contacts the server for nothing", async () => {
    const r = rig({ asked: "denied" });
    expect(await enablePush(r.browser, r.server)).toEqual({ kind: "blocked" });
    expect(r.subscribeCalls).toHaveLength(0);
    expect(r.server.publicKey).not.toHaveBeenCalled();
    expect(r.server.subscribe).not.toHaveBeenCalled();
  });

  it("a dismissed prompt stays off", async () => {
    const r = rig({ asked: "default" });
    expect(await enablePush(r.browser, r.server)).toEqual({ kind: "dismissed" });
    expect(r.subscribeCalls).toHaveLength(0);
  });

  it("when the server refuses the subscription, the browser one is dropped again", async () => {
    const made = subscription();
    const r = rig({ subscribeResult: made, serverSubscribeFails: true });
    await expect(enablePush(r.browser, r.server)).rejects.toThrow("server said no");
    expect(made.unsubscribe).toHaveBeenCalledOnce();
  });

  it("refuses an incomplete subscription from the browser", async () => {
    const incomplete: PushSubscriptionLike = {
      endpoint: "https://push.example.invalid/x",
      toJSON: () => ({ endpoint: "https://push.example.invalid/x", keys: { p256dh: "k" } }),
      unsubscribe: vi.fn(async () => true),
    };
    const r = rig({ subscribeResult: incomplete });
    await expect(enablePush(r.browser, r.server)).rejects.toThrow(/incomplete/i);
    expect(r.server.subscribe).not.toHaveBeenCalled();
  });
});

describe("disablePush and test", () => {
  it("tells the server first, then drops the browser subscription", async () => {
    const existing = subscription();
    const r = rig({ permission: "granted", existing });
    const order: string[] = [];
    r.server.unsubscribe.mockImplementation(async () => {
      order.push("server");
    });
    existing.unsubscribe.mockImplementation(async () => {
      order.push("browser");
      return true;
    });
    await disablePush(r.browser, r.server);
    expect(order).toEqual(["server", "browser"]);
    expect(r.server.unsubscribe).toHaveBeenCalledWith("https://push.example.invalid/abc");
  });

  it("keeps the browser subscription when the server call fails, so it can be retried", async () => {
    const existing = subscription();
    const r = rig({ permission: "granted", existing });
    r.server.unsubscribe.mockRejectedValue(new Error("offline"));
    await expect(disablePush(r.browser, r.server)).rejects.toThrow("offline");
    expect(existing.unsubscribe).not.toHaveBeenCalled();
  });
});

describe("reregisterPush", () => {
  it("registers an existing browser subscription again, and does nothing without one", async () => {
    const withSub = rig({ permission: "granted", existing: subscription() });
    await reregisterPush(withSub.browser, withSub.server);
    expect(withSub.server.subscribe).toHaveBeenCalledOnce();

    const without = rig({ permission: "granted" });
    await reregisterPush(without.browser, without.server);
    expect(without.server.subscribe).not.toHaveBeenCalled();
  });
});
