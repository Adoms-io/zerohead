import type { PushServer } from "../lib/push";
import type { ZeroheadClient } from "../api/ws";
import type { DeviceClient } from "./device";
import { removePushSubscription, vapidPublicKey } from "./service";

/**
 * Web Push in hosted mode (plan/05 §9). The browser subscribes with the service's key. Only the
 * endpoint goes to the service, which delivers; the subscription's keys go to the computer over
 * the encrypted channel, which encrypts each notification for them. The service never has the
 * keys, and so never the text.
 */
export function hostedPushServer(
  client: ZeroheadClient,
  device: DeviceClient,
  deviceId: string,
): PushServer {
  return {
    publicKey: vapidPublicKey,
    subscribe: async (subscription) => {
      await device.setPushSubscription(deviceId, subscription.endpoint);
      try {
        await client.rpc("push.subscribe", { subscription });
      } catch (error) {
        // The computer cannot encrypt for it, so the service should not hold an endpoint either.
        await removePushSubscription(deviceId).catch(() => undefined);
        throw error;
      }
    },
    unsubscribe: async (endpoint) => {
      const [onComputer, onService] = await Promise.allSettled([
        client.rpc("push.unsubscribe", endpoint ? { endpoint } : {}),
        removePushSubscription(deviceId),
      ]);
      // Both are tried; either failing is reported so the owner can try again.
      if (onComputer.status === "rejected") throw onComputer.reason;
      if (onService.status === "rejected") throw onService.reason;
    },
    test: async () => {
      await client.rpc("push.test");
    },
  };
}
