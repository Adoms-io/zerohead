# The device library (`connect/device/`)

The phone's half of zerohead Connect: everything [PROTOCOL.md](../PROTOCOL.md) asks of a device (§9). The hosted web app (`web/src/hosted/`) uses it to reach a computer through the relay.

It has no UI and no framework. It uses only WebCrypto, `fetch` and the standard `WebSocket`, so the same code runs in a browser and in Node 22 or newer. Its one dependency is [`@hpke/core`](https://github.com/dajiaji/hpke-js) (MIT) for HPKE.

Import from `connect/device/index.ts`.

## A whole session

```ts
import { DeviceClient, IndexedDbKeyStore, IndexedDbPinStore } from "./index.js";

const client = new DeviceClient({
  baseUrl: "https://connect.example",
  keyStore: new IndexedDbKeyStore(),
  pins: new IndexedDbPinStore(),
});

const device = await client.register("Alice's phone"); // once; keep device.id
const [computer] = await client.listComputers();

const channel = await client.connect({ computerId: computer.id, deviceId: device.id });
await channel.send(new TextEncoder().encode('{"id":"1","method":"ping"}'));
const reply = await channel.receive(); // Uint8Array

const end = await channel.closed; // { code, reason }
```

Messages are bytes. What they mean is between the application and the computer.

## `DeviceClient`

`new DeviceClient(options)`

| Option | Meaning |
|---|---|
| `baseUrl` | The Connect service. |
| `keyStore` | Where the device key pair lives: `IndexedDbKeyStore` in a browser, `MemoryKeyStore` in tests. |
| `pins` | Where each computer's public key is remembered: `IndexedDbPinStore` in a browser. Default `MemoryPinStore`, which forgets when the page closes. |
| `sessionToken` | The account session token, or a paired device's credential (`zhd_...`), sent as `Authorization: Bearer`. Leave it out in a browser that holds the session or device cookie; requests then use `credentials: "include"`. |
| `fetch` | Replaces the global `fetch`. |
| `webSocket` | `(url) => WebSocket`. Default `new WebSocket(url)`, which in a browser authenticates with the session cookie. A Node client passes one that adds the bearer header: `(url) => new WebSocket(url, { headers: { authorization: "Bearer " + token } })`. |
| `connectTimeoutMs` | How long to wait for the relay socket to open. Default 15000. |

| Method | Does |
|---|---|
| `publicKey()` | The device's 65-byte public key. The key pair is created and saved on first use. |
| `register(name)` | `POST /v1/devices`. Returns the device record; keep its `id`. |
| `pair(code, name)` | `POST /v1/pairing/redeem`: uses the pairing code a computer shows and makes this device a device of that computer, with no account. A browser is given a cookie; a client that is not a browser gets `credential` in the answer and passes it as `sessionToken` from then on. A wrong, used or expired code all reject with `DeviceRequestError` `invalid_pairing_code`; many wrong ones, `rate_limited`. |
| `pairedSession()` | `GET /v1/pairing/session`: the paired device and its computer, or `null`. Always answers 200. |
| `forgetPaired()` | `DELETE /v1/devices/me`: a paired device removes itself. |
| `listComputers()` | `GET /v1/computers` (an account session), each with `online`. A paired device has no list: its one computer is in `pairedSession()`. |
| `fetchAccessPass(computerId, deviceId)` | `POST /v1/computers/:id/access-pass`. A pass lasts 60 seconds and the computer accepts it once. |
| `setPushSubscription(deviceId, endpoint)` | `PUT /v1/devices/:id/push-subscription`. Only the endpoint URL goes to the service; send the subscription's `p256dh` and `auth` to the computer over a channel. |
| `connect({ computerId, deviceId, accessPass? })` | Opens a channel. Fetches a pass unless one is given. |

A refused account call throws `DeviceRequestError` with the HTTP `status` and the service's error `code` (`plan_limit_exceeded`, `device_not_found`, `computer_not_found`, ...).

### The device key

The key pair is P-256 ECDH, created with `extractable: false`. Nothing in the library, and no script on the page, can read the private key. `IndexedDbKeyStore` stores the `CryptoKey` objects themselves. A store that returns an extractable private key is refused.

`deleteDeviceStorage()` deletes the key pair and every pin together ("forget this device"); the next `DeviceClient` makes a new key, and the device has to be registered again.

To write your own store, implement `KeyStore` (`load`, `save`) or `ComputerPinStore` (`get`, `pin`).

### The computer's key

The service tells the device the computer's public key next to each pass, outside the signed part. The library pins that key the first time a socket to that computer opens. Later, a pass that names another key is refused before anything is sent: `connect` rejects with `DeviceClosed` code `4400`, reason `computer_key_mismatch`. The pin cannot catch a wrong key on the very first connection.

## `DeviceChannel`

| Member | Does |
|---|---|
| `send(bytes)` | Encrypts and sends one message. Messages leave in the order `send` was called. A message over `MAX_PLAINTEXT_BYTES` (1,048,552) rejects with `RangeError` and the channel stays open. |
| `receive()` | Resolves with the next decrypted message, in order. Once the channel has ended and nothing is left to read, it rejects with the `DeviceClosed`. Messages that arrived before the other side closed are still delivered first. |
| `closed` | A promise that resolves once with a `DeviceClosed` (`code`, `reason`) when the channel ends for any reason. |
| `close()` | Ends the channel with code `1000`. |

`connect` resolves when the socket is open and the handshake has been sent. **The computer does not acknowledge the handshake.** If it refuses, the channel closes with `4400` or `4401` shortly afterwards, so watch `closed`. If the socket never opens, `connect` rejects with a `DeviceClosed`: `1006` when the service refused the upgrade or the network failed (a browser gives no more detail; `fetchAccessPass` fails with the reason), or the relay's own code such as `4002` when the computer is offline.

The library does not reconnect. Every `connect` needs a new pass.

In a browser the page must be served from the Connect origin: the service refuses account calls and relay sockets whose `Origin` is any other (PROTOCOL.md §3.1).

### Close codes

`CloseCodes` and `CloseReasons` list every code of PROTOCOL.md §6.6.

Ended by the relay or the computer, reported unchanged:

| Code | Meaning |
|---|---|
| `1000` | Normal close |
| `4002` | The computer is offline, or its connection dropped |
| `4003` | The computer was unlinked from the account |
| `4004` | This device was removed from the account |
| `4005` | The computer opened a new relay connection; connect again |
| `4008` / `4009` / `4010` | Too many connections / rate limit / no free connection id |
| `4400` | The computer could not decrypt the handshake or a message |
| `4401` | The computer refused the access pass or this device. The reason says which: `device_refused` when the owner refused (or revoked) this device on the computer, so do not retry until it is allowed again; `unauthorized` for a pass, key or handshake it did not take, where a fresh pass may succeed |
| `1002` / `1003` / `1009` / `4001` | Reported if received; a correct device does not normally see them |
| `1006` | The socket dropped without a close frame. With reason `connect_timeout`: the socket did not open in time; nothing was sent and the computer's key was not remembered. With reason `send_failed`: the socket refused a write, so the channel was ended |

Ended by the library, which then discards the session keys and opens nothing more:

| What arrived | Code |
|---|---|
| A frame that is too short, has the wrong sequence number (replayed, skipped, reordered), or does not decrypt (altered, another protocol version) | `4400` |
| A frame over 1,048,576 bytes | `1009` |
| A text frame other than `ping` or `pong` | `1003` |
| A computer key that differs from the pin, or is not a P-256 point | `4400`, before any socket is opened |
| A computer frame after the one numbered `2^64 - 1`, or a `send` after the device's own frame numbered `2^53 - 1` | `4400` |

A browser cannot send close codes `1003` and `1009`, so for those two the socket is closed with `4400` and the reason `unsupported_data` or `message_too_big`. The application still gets `1003` or `1009`.

## Tests

`pnpm --dir connect test` runs the library's tests in Node (`connect/test/device/`): key handling, the committed vectors, message framing, every refusal and every close code. `protocol/vectors/device-session.json` was produced by this library and is also checked by the Rust client; regenerate it with `pnpm --dir connect run generate:device-vector`.

`pnpm --dir connect interop` runs the library against the real service and the real Rust client (see [../README.md](../README.md)).

## Not verified

Its tests run in Node, where IndexedDB is a stand-in (`fake-indexeddb`); the browser stage of `pnpm --dir connect interop` runs it in Chromium (not Safari or Firefox). The end-to-end encryption design has not had a security review (PROTOCOL.md §7).
