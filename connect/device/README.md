# `@zerohead/connect` device library

The phone's half of [PROTOCOL.md](../PROTOCOL.md). No UI and no framework. It uses WebCrypto, `fetch`, and WebSocket, so the same module runs in a browser and under Node 22+ tests. Import it from `connect/device/index.ts`. Node's WebSocket client lives in `connect/device/node-socket.ts` and is not part of that entry point, so the Workers test bundle does not pull in `node:http`.

## Key

```ts
import { DeviceClient, IndexedDbKeyStore, MemoryKeyStore } from "./index.js";

const client = new DeviceClient({
  baseUrl: "https://connect.example",
  keyStore: new IndexedDbKeyStore(), // tests: new MemoryKeyStore()
  sessionToken,
});

const key = await client.ensureKey();
// key.publicKeyB64 is the 87-character unpadded base64url SEC1 key
// key.publicKeyHash is base64url(SHA-256(raw 65-byte key))
```

`createDeviceKeyPair()` uses `crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, false, ["deriveBits"])`. The private key is non-extractable. `ensureKey` refuses a store that returns an extractable private key. `IndexedDbKeyStore` persists the `CryptoKey` pair (database `zerohead-connect`, store `device-key`). It throws if `indexedDB` is missing.

## Account calls

All of these send `Authorization: Bearer <sessionToken>`. Failures throw `DeviceRequestError` with `status` and the service `code` (`plan_limit_exceeded`, `device_not_found`, and the other `/v1/*` codes).

| Method | Route |
|---|---|
| `register(name)` | `POST /v1/devices` `{ name, public_key }` → device record |
| `listComputers()` | `GET /v1/computers` |
| `fetchAccessPass(deviceId, computerId)` | `POST /v1/computers/:computerId/access-pass` `{ device_id }` |
| `putPushSubscription(deviceId, endpoint)` | `PUT /v1/devices/:deviceId/push-subscription` `{ endpoint }` |

## Channel

```ts
const channel = await client.openChannel({ computerId, deviceId });
await channel.send(encodeJson({ kind: "request", id: "1", body: "hello" }));
const reply = decodeJson(await channel.receive());
```

`openChannel` fetches a pass when `accessPass` is omitted, checks the local pin, builds Message 0 (HPKE Auth, `@hpke/core`), and opens the relay socket. Pass `socketOpener` to replace the browser `WebSocket`. The browser opener ignores custom headers; a same-origin page authenticates with its session cookie. Node and tests pass `Authorization` through their own opener.

`ComputerPinStore` (default `MemoryPinStore`) records the computer public key from the first channel opened for that `computer_id`. A later pass whose `computer_public_key` differs throws `DeviceClosed` with code `4400` before the socket opens. That field is not inside the signed access pass, so the pin does not detect a substitution on first use.

`channel.closed` resolves with `DeviceClosed` (`code`, `reason`) when the peer closes the socket or the device refuses a frame. `send` and `receive` reject with that error afterwards. `close(code?, reason?)` closes locally. `receive` queues plaintext that arrives before a reader is waiting, so a notice and a reply can be read in order.

Refusals, after which the session keys are wiped:

| Condition | Close |
|---|---|
| Pinned computer key mismatch | `4400`, before the socket opens |
| Short, wrong-version, or malformed handshake | `4400` |
| Tampered, replayed, gapped, or reordered application frame | `4400` (sequence is checked before decrypt) |
| Frame over 1,048,576 bytes, or plaintext over 1,048,552 | `1009` |
| Text frame other than `ping` | `1003` |
| Text frame `ping` | answered with `pong`; the channel stays open |

Relay closes are surfaced as-is, including `4001` (replaced), `4002` (computer offline), `4004` (device removed), `4005` (computer reconnected), `4401` (access pass rejected by the computer), `4008`, `4009`, and `4010`. The device does not reconnect by itself. `4001` means the computer stopped.

## Push decrypt

`decryptWebPush(body, { privateKey, publicKey, auth })` opens one RFC 8291 `aes128gcm` body with WebCrypto. `publicKey` is the 65-byte uncompressed device key. `auth` is the 16-byte secret. The service never sees these. The computer encrypts; this function only decrypts.
