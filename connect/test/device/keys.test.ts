import "fake-indexeddb/auto";
import { describe, expect, it } from "vitest";
import { base64UrlEncode, sha256Base64Url } from "../../device/bytes.js";
import {
  DeviceClient,
  IndexedDbKeyStore,
  deleteDeviceStorage,
  IndexedDbPinStore,
  MemoryKeyStore,
  MemoryPinStore,
  createDeviceKeyPair,
  type DeviceKeyPair,
  type KeyStore,
} from "../../device/index.js";
import { exportPublicKey } from "../../device/keys.js";
import { startSession } from "../../device/session.js";
import keyGen from "../../protocol/vectors/key-generation.json";
import { FakeComputer, hex, newComputerKey } from "./helpers.js";

describe("device key", () => {
  it("is a P-256 ECDH key whose private half cannot be exported", async () => {
    const pair = await createDeviceKeyPair();
    expect(pair.privateKey.extractable).toBe(false);
    expect(pair.privateKey.algorithm).toMatchObject({ name: "ECDH", namedCurve: "P-256" });
    expect(pair.privateKey.usages).toEqual(["deriveBits"]);
    await expect(crypto.subtle.exportKey("pkcs8", pair.privateKey)).rejects.toThrow();
    await expect(crypto.subtle.exportKey("jwk", pair.privateKey)).rejects.toThrow();
    const raw = await exportPublicKey(pair.publicKey);
    expect(raw.byteLength).toBe(65);
    expect(raw[0]).toBe(0x04);
  });

  it("encodes and hashes a public key as the committed vectors do", async () => {
    const raw = hex(keyGen.device_key.public_key_hex);
    expect(base64UrlEncode(raw)).toBe(keyGen.device_key.public_key_base64url);
    expect(await sha256Base64Url(raw)).toBe(keyGen.device_key.public_key_sha256_base64url);
  });

  it("is created once, saved, and reused by later clients", async () => {
    const keyStore = new MemoryKeyStore();
    expect(await keyStore.load()).toBeNull();
    const first = new DeviceClient({ baseUrl: "https://connect.example", keyStore });
    const [a, b] = await Promise.all([first.publicKey(), first.publicKey()]);
    expect(a).toEqual(b);
    expect((await keyStore.load())?.privateKey.extractable).toBe(false);
    const second = new DeviceClient({ baseUrl: "https://connect.example", keyStore });
    expect(await second.publicKey()).toEqual(a);
  });

  it("refuses a stored key whose private half is extractable", async () => {
    const extractable = (await crypto.subtle.generateKey(
      { name: "ECDH", namedCurve: "P-256" },
      true,
      ["deriveBits"],
    )) as DeviceKeyPair;
    const keyStore: KeyStore = { load: async () => extractable, save: async () => {} };
    const client = new DeviceClient({ baseUrl: "https://connect.example", keyStore });
    await expect(client.publicKey()).rejects.toThrow(/non-extractable/);
  });

  it("tries the key store again after a lookup that failed", async () => {
    const real = new MemoryKeyStore();
    let failures = 1;
    const keyStore: KeyStore = {
      load: async () => {
        if (failures-- > 0) throw new Error("the store is busy");
        return real.load();
      },
      save: (pair) => real.save(pair),
    };
    const client = new DeviceClient({ baseUrl: "https://connect.example", keyStore });
    await expect(client.publicKey()).rejects.toThrow("the store is busy");
    expect((await client.publicKey()).byteLength).toBe(65);
    expect(await real.load()).not.toBeNull();
  });

  it("survives IndexedDB without becoming extractable, and still handshakes", async () => {
    const dbName = `zerohead-test-${crypto.randomUUID()}`;
    expect(await new IndexedDbKeyStore(dbName).load()).toBeNull();
    const pair = await createDeviceKeyPair();
    await new IndexedDbKeyStore(dbName).save(pair);
    const loaded = await new IndexedDbKeyStore(dbName).load();
    expect(loaded?.privateKey.extractable).toBe(false);
    expect(await exportPublicKey(loaded!.publicKey)).toEqual(await exportPublicKey(pair.publicKey));

    const computer = await newComputerKey();
    const { handshake } = await startSession({
      deviceKey: loaded!,
      computerPublicKey: computer.raw,
      computerId: "computer-1",
      accessPass: "pass",
    });
    const accepted = await FakeComputer.accept(computer.pair.privateKey, "computer-1", handshake);
    expect(accepted.handshakePlaintext).toBe('{"access_pass":"pass"}');
  });
});

describe("forgetting the device", () => {
  it("deletes the key pair and the pins together", async () => {
    const dbName = `zerohead-test-${crypto.randomUUID()}`;
    await new IndexedDbKeyStore(dbName).save(await createDeviceKeyPair());
    await new IndexedDbPinStore(dbName).pin("computer-1", new Uint8Array([9]));
    await deleteDeviceStorage(dbName);
    expect(await new IndexedDbKeyStore(dbName).load()).toBeNull();
    expect(await new IndexedDbPinStore(dbName).get("computer-1")).toBeNull();
  });
});

describe("computer pins", () => {
  it.each([
    ["memory", () => new MemoryPinStore()],
    ["IndexedDB", () => new IndexedDbPinStore(`zerohead-test-${crypto.randomUUID()}`)],
  ])("%s store returns what was pinned, per computer", async (_name, make) => {
    const store = make();
    expect(await store.get("computer-1")).toBeNull();
    await store.pin("computer-1", new Uint8Array([1, 2, 3]));
    expect(Array.from((await store.get("computer-1"))!)).toEqual([1, 2, 3]);
    expect(await store.get("computer-2")).toBeNull();
  });
});
