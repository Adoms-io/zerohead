import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import { createApp } from "../src/app.js";
import { base64UrlEncode } from "../src/crypto/encoding.js";
import { verifyVapidAuthorizationHeader } from "../src/crypto/vapid.js";
import type { PushFetch } from "../src/push/relay.js";
import { apiFetch, BASE_URL, generateP256PublicKey, signUpUser } from "./helpers.js";

describe("Push Relay (RFC 8291 forwarding + RFC 8292 VAPID + SSRF allowlist)", () => {
  it("enforces push endpoint allowlist at registration and send time, refuses redirects, signs VAPID, and deletes 410/404 subscriptions", async () => {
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

    // Rejects arbitrary, loopback, private, non-https, non-443, credentialed, and lookalike endpoints
    const disallowedEndpoints = [
      "http://fcm.googleapis.com/fcm/send/insecure",
      "https://evil.example/v2/send/sub-1",
      "https://127.0.0.1/internal",
      // PUSH_ALLOW_LOOPBACK is not set here, so plain-http loopback stays refused.
      "http://127.0.0.1:8787/push",
      "http://localhost:9/push",
      "http://[::1]:9/push",
      "https://169.254.169.254/latest/meta-data",
      "https://evil-fcm.googleapis.com/fcm/send/sub-1",
      "https://push.apple.com/bare-suffix-not-allowed",
      "https://notify.windows.com/bare-suffix-not-allowed",
      "https://fcm.googleapis.com:8443/fcm/send/custom-port",
      "https://user:pass@fcm.googleapis.com/fcm/send/creds",
    ];
    for (const badEndpoint of disallowedEndpoints) {
      const badRes = await apiFetch(`/v1/devices/${device.id}/push-subscription`, {
        method: "PUT",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ endpoint: badEndpoint }),
      });
      expect(badRes.status).toBe(400);
      expect(((await badRes.json()) as { error: { code: string } }).error.code).toBe(
        "invalid_push_endpoint",
      );
    }

    // Accepts all recognized browser push service hosts
    const allowedEndpoints = [
      "https://updates.push.services.mozilla.com/wpush/v2/sub-moz-1",
      "https://web.push.apple.com/Q_example_token_123",
      "https://wns2-bl2p.notify.windows.com/w/?token=abc",
      "https://fcm.googleapis.com/fcm/send/sub-abc-123",
    ];
    for (const allowedEndpoint of allowedEndpoints) {
      const okRes = await apiFetch(`/v1/devices/${device.id}/push-subscription`, {
        method: "PUT",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ endpoint: allowedEndpoint }),
      });
      expect(okRes.status).toBe(200);
    }

    const pushEndpoint = allowedEndpoints[allowedEndpoints.length - 1]!;

    // Prepare injectable mock fetch
    const calls: Array<{
      url: string;
      method: string;
      redirect: RequestRedirect | undefined;
      headers: Headers;
      body: Uint8Array;
    }> = [];
    let nextResponse = () => new Response(null, { status: 201 });

    const mockPushFetch: PushFetch = async (input, init) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const bodyBytes =
        init?.body instanceof ArrayBuffer
          ? new Uint8Array(init.body)
          : init?.body instanceof Uint8Array
            ? init.body
            : new Uint8Array(0);
      calls.push({
        url,
        method: init?.method ?? "GET",
        redirect: init?.redirect,
        headers: new Headers(init?.headers),
        body: bodyBytes,
      });
      return nextResponse();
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

    // Verify outbound request headers, redirect: "manual", body, and cryptographic VAPID ES256 signature
    expect(calls).toHaveLength(1);
    const call = calls[0]!;
    expect(call.url).toBe(pushEndpoint);
    expect(call.method).toBe("POST");
    expect(call.redirect).toBe("manual");
    expect(call.headers.get("content-encoding")).toBe("aes128gcm");
    expect(call.headers.get("content-type")).toBe("application/octet-stream");
    expect(call.headers.get("ttl")).toBe("3600");
    expect(call.headers.get("urgency")).toBe("high");
    expect(Array.from(call.body)).toEqual(Array.from(fakeAes128GcmPayload));

    const authHeader = call.headers.get("authorization");
    expect(authHeader).toBeTruthy();
    const verifiedVapid = await verifyVapidAuthorizationHeader(
      authHeader!,
      "https://fcm.googleapis.com",
    );
    expect(verifiedVapid.publicKey).toBe(expectedVapidPublicKey);
    expect(verifiedVapid.sub).toBe(env.VAPID_SUBJECT);

    // Upstream returns 302 Redirect -> MUST NOT be followed and MUST count as failure (502)
    nextResponse = () =>
      new Response(null, {
        status: 302,
        headers: { Location: "https://evil.example/steal-vapid" },
      });
    const redirectRes = await appWithMockFetch.fetch(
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
    expect(redirectRes.status).toBe(502);
    const redirectBody = (await redirectRes.json()) as {
      error: { code: string; details: { upstream_status: number } };
    };
    expect(redirectBody.error.code).toBe("push_delivery_failed");
    expect(redirectBody.error.details.upstream_status).toBe(302);
    expect(calls).toHaveLength(2);
    expect(calls[1]!.redirect).toBe("manual");

    // Upstream returns 410 Gone -> service deletes subscription and returns 410
    nextResponse = () => new Response(null, { status: 410 });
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
    expect(calls).toHaveLength(3);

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
    expect(calls).toHaveLength(3);

    // Also verify 404 from upstream push service deletes the subscription
    await apiFetch(`/v1/devices/${device.id}/push-subscription`, {
      method: "PUT",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ endpoint: pushEndpoint }),
    });
    nextResponse = () => new Response(null, { status: 404 });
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
    expect(calls).toHaveLength(4);

    // Directly inserted row with a disallowed host is refused at send time without calling fetch
    const now = Date.now();
    await env.DB.prepare(
      `INSERT INTO push_subscriptions (device_id, user_id, endpoint, created_at, updated_at)
       VALUES (?, ?, ?, ?, ?)
       ON CONFLICT(device_id) DO UPDATE SET endpoint = excluded.endpoint, updated_at = excluded.updated_at`,
    )
      .bind(device.id, owner.user.id, "https://127.0.0.1/ssrf-target", now, now)
      .run();

    const badStoredRes = await appWithMockFetch.fetch(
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
    expect(badStoredRes.status).toBe(400);
    expect(((await badStoredRes.json()) as { error: { code: string } }).error.code).toBe(
      "invalid_push_endpoint",
    );
    expect(calls).toHaveLength(4); // outbound fetch was NEVER called

    // Extra hosts env var allows a configured test host for registration and sending
    const envWithExtra = { ...env, PUSH_ALLOWED_EXTRA_HOSTS: "push.test.local" };
    const extraEndpoint = "https://push.test.local/sub/123";
    const extraRegRes = await appWithMockFetch.fetch(
      new Request(`${BASE_URL}/v1/devices/${device.id}/push-subscription`, {
        method: "PUT",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ endpoint: extraEndpoint }),
      }),
      envWithExtra,
    );
    expect(extraRegRes.status).toBe(200);

    nextResponse = () => new Response(null, { status: 201 });
    const extraSendRes = await appWithMockFetch.fetch(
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
      envWithExtra,
    );
    expect(extraSendRes.status).toBe(200);
    expect(calls).toHaveLength(5);
    expect(calls[4]!.url).toBe(extraEndpoint);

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
