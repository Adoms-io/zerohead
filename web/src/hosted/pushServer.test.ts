import { describe, expect, it, vi } from "vitest";
import { ZeroheadClient } from "../api/ws";
import { hostedPushServer } from "./pushServer";
import type { DeviceClient } from "./device";

const calls = vi.hoisted(() => ({ removed: [] as string[], failRemove: false }));
vi.mock("./service", () => ({
  vapidPublicKey: async () => "service-key",
  removePushSubscription: async (id: string) => {
    calls.removed.push(id);
    if (calls.failRemove) throw new Error("service down");
  },
}));

function setup(rpc: (method: string, params?: unknown) => Promise<unknown>) {
  const client = { rpc } as unknown as ZeroheadClient;
  const registered: Array<[string, string]> = [];
  const device = {
    setPushSubscription: async (id: string, endpoint: string) => {
      registered.push([id, endpoint]);
    },
  } as unknown as DeviceClient;
  calls.removed.length = 0;
  calls.failRemove = false;
  return { server: hostedPushServer(client, device, "dev-1"), registered };
}

const SUBSCRIPTION = { endpoint: "https://push.example/abc", keys: { p256dh: "P", auth: "A" } };

describe("Web Push in hosted mode", () => {
  it("subscribes with the service's key", async () => {
    const { server } = setup(async () => ({}));
    expect(await server.publicKey()).toBe("service-key");
  });

  it("sends only the endpoint to the service, and the keys to the computer through the channel", async () => {
    const rpc = vi.fn(async () => ({}));
    const { server, registered } = setup(rpc);
    await server.subscribe(SUBSCRIPTION);
    expect(registered).toEqual([["dev-1", "https://push.example/abc"]]);
    expect(rpc).toHaveBeenCalledWith("push.subscribe", { subscription: SUBSCRIPTION });
  });

  it("takes the endpoint back from the service when the computer cannot take the keys", async () => {
    const { server } = setup(async () => {
      throw new Error("computer offline");
    });
    await expect(server.subscribe(SUBSCRIPTION)).rejects.toThrow("computer offline");
    expect(calls.removed).toEqual(["dev-1"]);
  });

  it("turning off removes both, and says if either could not be removed", async () => {
    const rpc = vi.fn(async () => ({}));
    const { server } = setup(rpc);
    await server.unsubscribe("https://push.example/abc");
    expect(rpc).toHaveBeenCalledWith("push.unsubscribe", { endpoint: "https://push.example/abc" });
    expect(calls.removed).toEqual(["dev-1"]);

    calls.failRemove = true;
    await expect(server.unsubscribe()).rejects.toThrow("service down");
    expect(rpc).toHaveBeenLastCalledWith("push.unsubscribe", {});

    calls.failRemove = false;
    const { server: offline } = setup(async () => {
      throw new Error("computer offline");
    });
    // The computer cannot be reached but the service's removal worked: nothing can be delivered any
    // more, so this is a success that says the computer was not told.
    await expect(offline.unsubscribe("x")).resolves.toEqual({ computerTold: false });
    expect(calls.removed).toEqual(["dev-1"]);

    // Both failing is an error: the service may still deliver.
    calls.failRemove = true;
    const { server: neither } = setup(async () => {
      throw new Error("computer offline");
    });
    calls.failRemove = true;
    await expect(neither.unsubscribe("x")).rejects.toThrow("service down");
  });

  it("sends the test through the channel", async () => {
    const rpc = vi.fn(async () => ({}));
    await setup(rpc).server.test();
    expect(rpc).toHaveBeenCalledWith("push.test");
  });
});
