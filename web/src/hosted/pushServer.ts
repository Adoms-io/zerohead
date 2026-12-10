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
    subscribe: async (subscription, options) => {
      await device.setPushSubscription(deviceId, subscription.endpoint);
      try {
        const params =
          options?.live === undefined ? { subscription } : { subscription, live: options.live };
        return await client.rpc("push.subscribe", params);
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
      // The service's removal is what stops notifications: with no endpoint there, nothing can be
      // delivered. If it failed, the owner is told and can try again. If only the computer could
      // not be reached, the subscription is as good as gone: the browser drops it and the card
      // says off, and says the computer was not told (it learns when the service has nowhere to
      // deliver to).
      if (onService.status === "rejected") throw onService.reason;
      if (onComputer.status === "rejected") return { computerTold: false };
    },
    test: async () => {
      await client.rpc("push.test");
    },
    setLive: async (live) => client.rpc("push.set_live", { live }),
  };
}
