import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import { createApp } from "../src/app.js";
import { base64UrlEncode } from "../src/crypto/encoding.js";
import { verifyVapidAuthorizationHeader } from "../src/crypto/vapid.js";
import type { PushFetch } from "../src/push/relay.js";
import { apiFetch, BASE_URL, generateP256PublicKey, signUpUser } from "./helpers.js";

describe("Push Relay (RFC 8291 forwarding + RFC 8292 VAPID)", () => {
  it("forwards aes128gcm ciphertext with a valid VAPID ES256 signature and deletes gone (410/404) subscriptions", async () => {
    const owner = await signUpUser(`push-${crypto.randomUUID()}@example.com`);
    const compKey = await generateP256PublicKey();
    const devKey = await generateP256PublicKey();

    // Register computer & device
    const compRes = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Push Mac", public_key: compKey.base64url }),
    });
    const { credential } = (await compRes.json()) as {
      computer: { id: string };
      credential: string;
    };

    const devRes = await apiFetch("/v1/devices", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Push Phone", public_key: devKey.base64url }),
    });
    const { device } = (await devRes.json()) as { device: { id: string } };

    // Discover Connect's VAPID public key
    const vapidKeyRes = await apiFetch("/v1/push/vapid-public-key");
    expect(vapidKeyRes.status).toBe(200);
    const { vapid_public_key: expectedVapidPublicKey } = (await vapidKeyRes.json()) as {
      vapid_public_key: string;
    };
    expect(expectedVapidPublicKey.length).toBe(87); // base64url(65 bytes)

    // Store push subscription endpoint for device (never holds p256dh/auth)
    const pushEndpoint = "https://push.vendor.example/v2/send/sub-abc-123";
    const subRes = await apiFetch(`/v1/devices/${device.id}/push-subscription`, {
      method: "PUT",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ endpoint: pushEndpoint }),
    });
    expect(subRes.status).toBe(200);

    // Rejects non-https push endpoint
    const badSubRes = await apiFetch(`/v1/devices/${device.id}/push-subscription`, {
      method: "PUT",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ endpoint: "http://insecure.example/push" }),
    });
    expect(badSubRes.status).toBe(400);

    // Prepare injectable mock fetch
    const calls: Array<{
      url: string;
      method: string;
      headers: Headers;
      body: Uint8Array;
    }> = [];
    let nextStatus = 201;

    const mockPushFetch: PushFetch = async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const bodyBytes =
        init?.body instanceof ArrayBuffer
          ? new Uint8Array(init.body)
          : init?.body instanceof Uint8Array
            ? init.body
            : new Uint8Array(0);
      calls.push({
        url,
        method: init?.method ?? "GET",
        headers: new Headers(init?.headers),
        body: bodyBytes,
      });
      return new Response(null, { status: nextStatus });
    };

    const appWithMockFetch = createApp({ pushFetch: mockPushFetch });

    // Send encrypted aes128gcm payload from computer
    const fakeAes128GcmPayload = new Uint8Array([
      0x01, 0x02, 0x03, 0x04, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
    ]);
    const sendRes = await appWithMockFetch.fetch(
      new Request(`${BASE_URL}/v1/push/send`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${credential}`,
        },
        body: JSON.stringify({
          device_id: device.id,
          ciphertext: base64UrlEncode(fakeAes128GcmPayload),
          ttl: 3600,
          urgency: "high",
        }),
      }),
      env,
    );
    expect(sendRes.status).toBe(200);
    expect(await sendRes.json()).toEqual({ delivered: true, status: 201 });

    // Verify outbound request headers, body, and cryptographic VAPID ES256 signature
    expect(calls).toHaveLength(1);
    const call = calls[0]!;
    expect(call.url).toBe(pushEndpoint);
    expect(call.method).toBe("POST");
    expect(call.headers.get("content-encoding")).toBe("aes128gcm");
    expect(call.headers.get("content-type")).toBe("application/octet-stream");
    expect(call.headers.get("ttl")).toBe("3600");
    expect(call.headers.get("urgency")).toBe("high");
    expect(Array.from(call.body)).toEqual(Array.from(fakeAes128GcmPayload));

    const authHeader = call.headers.get("authorization");
    expect(authHeader).toBeTruthy();
    const verifiedVapid = await verifyVapidAuthorizationHeader(
      authHeader!,
      "https://push.vendor.example",
    );
    expect(verifiedVapid.publicKey).toBe(expectedVapidPublicKey);
    expect(verifiedVapid.sub).toBe(env.VAPID_SUBJECT);

    // Upstream returns 410 Gone -> service deletes subscription and returns 410
    nextStatus = 410;
    const goneRes = await appWithMockFetch.fetch(
      new Request(`${BASE_URL}/v1/push/send`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${credential}`,
        },
        body: JSON.stringify({
          device_id: device.id,
          ciphertext: base64UrlEncode(fakeAes128GcmPayload),
          ttl: 60,
          urgency: "normal",
        }),
      }),
      env,
    );
    expect(goneRes.status).toBe(410);
    const goneBody = (await goneRes.json()) as {
      error: { code: string; details: { upstream_status: number } };
    };
    expect(goneBody.error.code).toBe("push_subscription_gone");
    expect(goneBody.error.details.upstream_status).toBe(410);
    expect(calls).toHaveLength(2);

    // Subsequent push attempt returns 404 push_subscription_not_found without calling fetch
    const afterGoneRes = await appWithMockFetch.fetch(
      new Request(`${BASE_URL}/v1/push/send`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${credential}`,
        },
        body: JSON.stringify({
          device_id: device.id,
          ciphertext: base64UrlEncode(fakeAes128GcmPayload),
          ttl: 60,
          urgency: "normal",
        }),
      }),
      env,
    );
    expect(afterGoneRes.status).toBe(404);
    expect(((await afterGoneRes.json()) as { error: { code: string } }).error.code).toBe(
      "push_subscription_not_found",
    );
    expect(calls).toHaveLength(2);

    // Also verify 404 from upstream push service deletes the subscription
    await apiFetch(`/v1/devices/${device.id}/push-subscription`, {
      method: "PUT",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ endpoint: pushEndpoint }),
    });
    nextStatus = 404;
    const notFoundUpstream = await appWithMockFetch.fetch(
      new Request(`${BASE_URL}/v1/push/send`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${credential}`,
        },
        body: JSON.stringify({
          device_id: device.id,
          ciphertext: base64UrlEncode(fakeAes128GcmPayload),
          ttl: 60,
          urgency: "low",
        }),
      }),
      env,
    );
    expect(notFoundUpstream.status).toBe(410);
    expect(
      ((await notFoundUpstream.json()) as { error: { code: string } }).error.code,
    ).toBe("push_subscription_gone");

    // Cross-account protection: another user's computer cannot push to owner's device
    const otherUser = await signUpUser(`push-other-${crypto.randomUUID()}@example.com`);
    const otherCompKey = await generateP256PublicKey();
    const otherCompRes = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: otherUser.cookie },
      body: JSON.stringify({ name: "Other Mac", public_key: otherCompKey.base64url }),
    });
    const { credential: otherCred } = (await otherCompRes.json()) as { credential: string };

    await apiFetch(`/v1/devices/${device.id}/push-subscription`, {
      method: "PUT",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ endpoint: pushEndpoint }),
    });

    const crossPush = await appWithMockFetch.fetch(
      new Request(`${BASE_URL}/v1/push/send`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${otherCred}`,
        },
        body: JSON.stringify({
          device_id: device.id,
          ciphertext: base64UrlEncode(fakeAes128GcmPayload),
          ttl: 60,
          urgency: "normal",
        }),
      }),
      env,
    );
    expect(crossPush.status).toBe(404);
  });
});
