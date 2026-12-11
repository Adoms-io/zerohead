import { runInDurableObject } from "cloudflare:test";
import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import { Aes256Gcm, CipherSuite, DhkemP256HkdfSha256, HkdfSha256 } from "@hpke/core";
import keyGen from "../protocol/vectors/key-generation.json";
import hookVector from "../protocol/vectors/hook-delivery.json";
import { base64UrlEncode, hexDecode, hexEncode, utf8Encode } from "../src/crypto/encoding.js";
import { HOOK_MAX_BODY_BYTES, openHook, sealHook } from "../src/hooks/seal.js";
import type { ComputerRelay } from "../src/relay/computer-relay.js";
import {
  decodeRelayFrame,
  encodeRelayFrame,
  RELAY_CLOSE,
  RelayFrameType,
} from "../src/relay/framing.js";
import { apiFetch, BASE_URL, connectTestWebSocket, signUpUser } from "./helpers.js";

// The test bindings (vitest.config.ts) keep at most 5 deliveries and hand over 2 at a time.

async function linkedComputer() {
  const owner = await signUpUser(`hooks-${crypto.randomUUID()}@example.com`);
  const key = (await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, [
    "deriveBits",
  ])) as CryptoKeyPair;
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw", key.publicKey));
  const res = await apiFetch("/v1/computers", {
    method: "POST",
    headers: { "Content-Type": "application/json", Cookie: owner.cookie },
    body: JSON.stringify({ name: "Hook Mac", public_key: base64UrlEncode(raw) }),
  });
  const { computer, credential } = (await res.json()) as {
    computer: { id: string };
    credential: string;
  };
  return { owner, key, computer, credential };
}

async function makeHook(credential: string): Promise<string> {
  const res = await apiFetch("/v1/computers/me/hook", {
    method: "POST",
    headers: { Authorization: `Bearer ${credential}` },
  });
  expect(res.status).toBe(201);
  expect(res.headers.get("cache-control")).toBe("no-store");
  const { hook } = (await res.json()) as { hook: { url: string; created_at: number } };
  expect(hook.url.startsWith(`${BASE_URL}/hooks/`)).toBe(true);
  return hook.url.slice(BASE_URL.length);
}

function post(path: string, body: string | Uint8Array<ArrayBuffer>, headers: Record<string, string> = {}) {
  return apiFetch(path, {
    method: "POST",
    headers: {
      "webhook-id": "msg_1",
      "webhook-timestamp": "1700000000",
      "webhook-signature": "v1,c2lnbmF0dXJl",
      "content-type": "application/json",
      ...headers,
    },
    body,
  });
}

function queued(computerId: string): Promise<number> {
  return env.COMPUTER_RELAY.getByName(computerId).queuedHooks();
}

async function computerSocket(credential: string, hooks: boolean) {
  const conn = await connectTestWebSocket("/v1/relay/computer", {
    Authorization: `Bearer ${credential}`,
    ...(hooks ? { "X-Zerohead-Hooks": "1" } : {}),
  });
  expect(conn.status).toBe(101);
  return conn.socket!;
}

describe("Hook deliveries (PROTOCOL.md §12)", () => {
  it("reproduces hook-delivery.json byte for byte and opens it with the computer's key", async () => {
    const sealed = await sealHook(
      hexDecode(keyGen.computer_key.public_key_hex),
      hookVector.computer_id,
      hookVector.headers,
      utf8Encode(hookVector.body_utf8),
      hexDecode(hookVector.ephemeral_ikm_hex),
    );
    expect(hexEncode(sealed)).toBe(hookVector.sealed_hex);
    const suite = new CipherSuite({
      kem: new DhkemP256HkdfSha256(),
      kdf: new HkdfSha256(),
      aead: new Aes256Gcm(),
    });
    const computerKey = await suite.kem.deriveKeyPair(hexDecode(keyGen.computer_key.ikm_hex).buffer as ArrayBuffer);
    const opened = await openHook(computerKey, hookVector.computer_id, sealed);
    expect(opened.headers).toEqual(hookVector.headers);
    expect(new TextDecoder().decode(opened.body)).toBe(hookVector.body_utf8);
    // A delivery sealed for one computer does not open as another's.
    await expect(openHook(computerKey, crypto.randomUUID(), sealed)).rejects.toThrow();
  });

  it("seals the raw body and the signature headers to the computer and hands them over once", async () => {
    const { key, computer, credential } = await linkedComputer();
    const path = await makeHook(credential);
    const body = '{"type":"composio.trigger.message","data":{"subject":"Hi"}}';
    const before = Date.now();
    expect((await post(path, body)).status).toBe(200);
    expect(await queued(computer.id)).toBe(1);

    // Only ciphertext is kept: the body's words are nowhere in the stored row.
    await runInDurableObject(
      env.COMPUTER_RELAY.getByName(computer.id),
      (_instance: ComputerRelay, state: DurableObjectState) => {
        const row = state.storage.sql
          .exec<{ sealed: ArrayBuffer }>(`SELECT sealed FROM hook_queue`)
          .one();
        const stored = new TextDecoder("latin1").decode(new Uint8Array(row.sealed));
        expect(stored.includes("composio.trigger.message")).toBe(false);
        expect(stored.includes("msg_1")).toBe(false);
      },
    );

    const comp = await computerSocket(credential, true);
    const frame = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect(frame.type).toBe(RelayFrameType.HOOK);
    const opened = await openHook(key, computer.id, frame.payload);
    expect(new TextDecoder().decode(opened.body)).toBe(body);
    expect(opened.headers.webhook_id).toBe("msg_1");
    expect(opened.headers.webhook_timestamp).toBe("1700000000");
    expect(opened.headers.webhook_signature).toBe("v1,c2lnbmF0dXJl");
    expect(opened.headers.received_at).toBeGreaterThanOrEqual(before);

    // Another computer's key cannot open it.
    const other = await linkedComputer();
    await expect(openHook(other.key, computer.id, frame.payload)).rejects.toThrow();

    comp.ws.send(encodeRelayFrame(RelayFrameType.HOOK_ACK, frame.connId));
    for (let i = 0; i < 50 && (await queued(computer.id)) > 0; i++) {
      await new Promise((r) => setTimeout(r, 10));
    }
    expect(await queued(computer.id)).toBe(0);
    comp.close();
  });

  it("keeps deliveries while the computer is away and never sends them to a computer that did not ask", async () => {
    const { computer, credential } = await linkedComputer();
    const path = await makeHook(credential);
    for (const id of ["a", "b", "c"]) {
      expect((await post(path, `{"n":"${id}"}`, { "webhook-id": id })).status).toBe(200);
    }

    // An older computer (no X-Zerohead-Hooks) gets no HOOK frame, and nothing is lost.
    const old = await computerSocket(credential, false);
    await expect(old.nextMessage(300)).rejects.toThrow(/Timed out/);
    old.close();
    expect(await queued(computer.id)).toBe(3);

    // Two at a time; an acknowledgement lets the next one go. Unacknowledged ones come again on
    // the next connection.
    const comp = await computerSocket(credential, true);
    const first = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    const second = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    await expect(comp.nextMessage(300)).rejects.toThrow(/Timed out/);
    comp.ws.send(encodeRelayFrame(RelayFrameType.HOOK_ACK, first.connId));
    const third = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    expect([first.connId, second.connId, third.connId]).toEqual(
      [first.connId, first.connId + 1, first.connId + 2],
    );
    // An acknowledgement for a delivery it never had is ignored, and the socket stays open.
    comp.ws.send(encodeRelayFrame(RelayFrameType.HOOK_ACK, 999_999));
    comp.close();

    const again = await computerSocket(credential, true);
    const redelivered = [
      decodeRelayFrame((await again.nextMessage()) as Uint8Array).connId,
      decodeRelayFrame((await again.nextMessage()) as Uint8Array).connId,
    ];
    expect(redelivered).toEqual([second.connId, third.connId]);
    again.close();
  });

  it("refuses a body over the cap, a long header, a full queue and any wrong address", async () => {
    const { computer, credential } = await linkedComputer();
    const path = await makeHook(credential);

    const big = new Uint8Array(HOOK_MAX_BODY_BYTES + 1);
    expect((await post(path, big)).status).toBe(413);
    expect((await post(path, "{}", { "webhook-signature": "v1," + "x".repeat(1100) })).status).toBe(
      400,
    );
    expect(await queued(computer.id)).toBe(0);

    // A delivery with no signature headers is still kept: the computer decides.
    expect(
      (
        await apiFetch(path, { method: "POST", body: "{}" })
      ).status,
    ).toBe(200);
    for (let i = 0; i < 4; i++) expect((await post(path, `{"i":${i}}`)).status).toBe(200);
    const full = await post(path, "{}");
    expect(full.status).toBe(429);
    expect(full.headers.get("retry-after")).toBe("60");
    expect(((await full.json()) as { error: { code: string } }).error.code).toBe("queue_full");
    expect(await queued(computer.id)).toBe(5);

    const token = path.split("/")[3]!;
    for (const wrong of [
      `/hooks/${computer.id}/${token.slice(0, -1)}A`,
      `/hooks/${crypto.randomUUID()}/${token}`,
      `/hooks/${computer.id}`,
    ]) {
      const res = await post(wrong, "{}");
      expect(res.status).toBe(404);
      expect(((await res.json()) as { error: { code: string } }).error.code).toBe("hook_not_found");
    }
    expect((await apiFetch(path)).status).toBe(404);

    // A new address replaces the old one at once.
    const fresh = await makeHook(credential);
    expect(fresh).not.toBe(path);
    expect((await post(path, "{}")).status).toBe(404);

    // Turning the hook off removes the address and everything queued.
    const off = await apiFetch("/v1/computers/me/hook", {
      method: "DELETE",
      headers: { Authorization: `Bearer ${credential}` },
    });
    expect(await off.json()).toEqual({ removed: true });
    expect(await queued(computer.id)).toBe(0);
    expect((await post(fresh, "{}")).status).toBe(404);
    expect(
      (await apiFetch("/v1/computers/me/hook", { method: "POST" })).status,
    ).toBe(401);
  });

  it("drops deliveries older than the queue keeps them, and everything when the computer is unlinked", async () => {
    const { computer, credential } = await linkedComputer();
    const path = await makeHook(credential);
    const stub = env.COMPUTER_RELAY.getByName(computer.id);
    const old = Date.now() - 73 * 60 * 60 * 1000;
    expect(await stub.enqueueHook(new Uint8Array([1, 2, 3]), old)).toBe(true);
    expect((await post(path, "{}")).status).toBe(200);
    expect(await queued(computer.id)).toBe(1);

    expect(await stub.enqueueHook(new Uint8Array([4]), old)).toBe(true);
    await runInDurableObject(stub, async (instance: ComputerRelay) => {
      await instance.alarm();
    });
    expect(await queued(computer.id)).toBe(1);

    const res = await apiFetch("/v1/computers/me", {
      method: "DELETE",
      headers: { Authorization: `Bearer ${credential}` },
    });
    expect(res.status).toBe(200);
    expect(await queued(computer.id)).toBe(0);
    expect((await post(path, "{}")).status).toBe(404);
  });

  it("closes a computer that sends a HOOK frame itself", async () => {
    const { credential } = await linkedComputer();
    const comp = await computerSocket(credential, true);
    comp.ws.send(encodeRelayFrame(RelayFrameType.HOOK, 1, new Uint8Array([1])));
    expect(await comp.waitForClose()).toEqual(RELAY_CLOSE.PROTOCOL_ERROR);
  });

  it("keeps WhatsApp hooks separate from Composio hooks, answers GET hub.challenge, and forwards x-hub-signature-256", async () => {
    const { key, computer, credential } = await linkedComputer();

    // Create a Composio hook first.
    const composioPath = await makeHook(credential);

    // Create a WhatsApp hook with a verify_token; Composio's hook must keep working.
    const waRes = await apiFetch("/v1/computers/me/hooks/whatsapp", {
      method: "POST",
      headers: {
        Authorization: `Bearer ${credential}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({ verify_token: "my-meta-verify-secret" }),
    });
    expect(waRes.status).toBe(201);
    expect(waRes.headers.get("cache-control")).toBe("no-store");
    const { hook: waHook } = (await waRes.json()) as { hook: { url: string; created_at: number } };
    expect(waHook.url.startsWith(`${BASE_URL}/hooks/whatsapp/${computer.id}/`)).toBe(true);
    const waPath = waHook.url.slice(BASE_URL.length);

    // Composio hook is NOT clobbered.
    expect((await post(composioPath, '{"type":"composio.trigger.message"}')).status).toBe(200);

    // Meta GET verification: wrong verify_token is rejected, right verify_token echoes hub.challenge.
    const badVerify = await apiFetch(
      `${waPath}?hub.mode=subscribe&hub.verify_token=wrong&hub.challenge=123456`,
      { method: "GET" },
    );
    expect(badVerify.status).toBe(403);

    const goodVerify = await apiFetch(
      `${waPath}?hub.mode=subscribe&hub.verify_token=my-meta-verify-secret&hub.challenge=challenge_ok_99`,
      { method: "GET" },
    );
    expect(goodVerify.status).toBe(200);
    expect(await goodVerify.text()).toBe("challenge_ok_99");

    // Meta POST forwards x-hub-signature-256 into the sealed hook envelope.
    const waBody = '{"object":"whatsapp_business_account","entry":[]}';
    const waPost = await apiFetch(waPath, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-hub-signature-256": "sha256=deadbeef",
      },
      body: waBody,
    });
    expect(waPost.status).toBe(200);
    expect(await queued(computer.id)).toBe(2);

    // Relay delivers both Composio and WhatsApp sealed envelopes with their respective signatures.
    const comp = await computerSocket(credential, true);
    const frame1 = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    const frame2 = decodeRelayFrame((await comp.nextMessage()) as Uint8Array);
    const opened1 = await openHook(key, computer.id, frame1.payload);
    const opened2 = await openHook(key, computer.id, frame2.payload);
    expect(opened1.headers.webhook_signature).toBe("v1,c2lnbmF0dXJl");
    expect(new TextDecoder().decode(opened2.body)).toBe(waBody);
    expect(opened2.headers.webhook_signature).toBe("sha256=deadbeef");
    expect(opened2.headers.webhook_id).toBeNull();
    comp.close();

    // Deleting the WhatsApp hook leaves the Composio hook alive.
    const delWa = await apiFetch("/v1/computers/me/hooks/whatsapp", {
      method: "DELETE",
      headers: { Authorization: `Bearer ${credential}` },
    });
    expect(delWa.status).toBe(200);
    expect(await delWa.json()).toEqual({ removed: true });
    expect((await apiFetch(`${waPath}?hub.mode=subscribe&hub.verify_token=my-meta-verify-secret&hub.challenge=1`, { method: "GET" })).status).toBe(404);
    expect((await post(composioPath, '{"type":"still.alive"}')).status).toBe(200);
  });
});
