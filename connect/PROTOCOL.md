# zerohead Connect Protocol Specification (v1)

This document specifies the complete wire protocol for **zerohead Connect**: the hosted account service, WebSocket relay, offline-verifiable access passes, end-to-end encryption (E2EE), and Web Push relay.

It is the single contract for:
- the hosted Connect service (`connect/`, TypeScript on Cloudflare Workers),
- the computer client (`crates/link`, Rust), and
- the phone/browser client (`web/`, TypeScript PWA).

---

## 1. Conventions

- **Base URL:** `<CONNECT_URL>` (e.g., `https://connect.zerohead.example`, or `http://127.0.0.1:8787` locally). No trailing slash when used as JWT `iss`.
- **JSON field names:** `snake_case` on all `/v1/*` routes and JWT custom claims. (Better Auth `/api/auth/*` routes follow Better Auth's conventions as noted in §2–§3.)
- **Timestamps:**
  - `/v1/*` JSON fields ending in `_at`: Unix milliseconds (`integer`, UTC).
  - JWT `iat` / `exp` claims: Unix seconds (`integer`, UTC), per RFC 7519.
- **Binary encoding in JSON:** URL-safe Base64 without padding (`base64url`, RFC 4648 §5: alphabet `A-Z a-z 0-9 - _`, no `=`).
- **P-256 public keys:** Raw uncompressed SEC1 format: **65 bytes**, `0x04 || X (32-byte big-endian) || Y (32-byte big-endian)`, encoded as an 87-character unpadded `base64url` string in JSON.
- **Public key hash (`device_pub_hash`):** `base64url_nopad(SHA-256(raw_65_byte_p256_public_key))` (always 43 characters).
- **IDs:** Lowercase hyphenated UUID strings.
- **Error envelope on `/v1/*` routes:**
  ```json
  {
    "error": {
      "code": "string_error_code",
      "message": "Human-readable description",
      "details": {}
    }
  }
  ```
  `details` is omitted when not applicable. Common error codes: `unauthenticated` (401), `invalid_json` (400), `invalid_request` (400), `invalid_public_key` (400), `plan_limit_exceeded` (403), `device_not_registered` (403), `computer_not_found` (404), `device_not_found` (404), `push_subscription_not_found` (404), `push_subscription_gone` (410), `upgrade_required` (426), `push_delivery_failed` (502), `internal_error` (500).

---

## 2. Authentication Methods

| Auth Type | How it is sent | Who uses it |
|---|---|---|
| **Account Session** | Better Auth session cookie (`Cookie`) **or** `Authorization: Bearer <session_token>` | Browser/phone PWA; computer during initial linking right after device-code flow |
| **Computer Credential** | `Authorization: Bearer <credential>` (prefix `zhc_`, returned once by `POST /v1/computers`) | Computer for relay socket, `GET /v1/computers/me`, and `POST /v1/push/send` |
| **Public (none)** | No credentials required | `GET /health`, `GET /.well-known/jwks.json`, `GET /v1/push/vapid-public-key`, `GET /device`, sign-up/sign-in/device-code initiation |

**Important:** Better Auth's session-JWT endpoint (`/api/auth/token`) is disabled and Better Auth's JWT plugin is not mounted. Account session tokens are opaque Better Auth tokens and can never be verified as access passes.

---

## 3. Accounts and Device-Code Flow

Better Auth is mounted at `/api/auth/*`.

### 3.1 Email/Password Sign-Up and Sign-In

| Method | Path | Auth | Request JSON | Response |
|---|---|---|---|---|
| `POST` | `/api/auth/sign-up/email` | Public | `{"email","password","name"}` | `200` `{token, user}` + `Set-Cookie` + `set-auth-token` header |
| `POST` | `/api/auth/sign-in/email` | Public | `{"email","password"}` | `200` `{token, user}` + `Set-Cookie` + `set-auth-token` header |
| `GET` | `/api/auth/get-session` | Session | — | `200` `{session, user}` or `null` |
| `POST` | `/api/auth/sign-out` | Session | `{}` | `200` `{success: true}` |

Non-browser clients may store the opaque `token` from the JSON response (or `set-auth-token` header) and send `Authorization: Bearer <token>` on subsequent requests.

### 3.2 Device-Code Flow for Computers (RFC 8628)

Allowed `client_id` values: `"zerohead-cli"`, `"zerohead-server"`.

1. **Computer requests a device code:**
   - `POST /api/auth/device/code` (Public, `application/json` or `application/x-www-form-urlencoded`)
   - Request:
     ```json
     { "client_id": "zerohead-server", "scope": "computer:link" }
     ```
   - Response `200` (`Cache-Control: no-store`):
     ```json
     {
       "device_code": "<40-char opaque secret>",
       "user_code": "ABCD1234",
       "verification_uri": "<CONNECT_URL>/device",
       "verification_uri_complete": "<CONNECT_URL>/device?user_code=ABCD1234",
       "expires_in": 900,
       "interval": 5
     }
     ```
   - The computer displays `verification_uri` (or `verification_uri_complete`) and `user_code` to the owner.

2. **Owner opens the approval page in a browser:**
   - `GET /device?user_code=ABCD1234` serves the minimal HTML approval UI.
   - If the owner is not signed in, the page signs them in via `POST /api/auth/sign-in/email`.

3. **Browser verifies and claims the code (required before approval):**
   - `GET /api/auth/device?user_code=ABCD1234` (Account Session)
   - While authenticated, Better Auth binds the pending `deviceCode` row to the caller's user account (`userId`) and returns:
     ```json
     {
       "user_code": "ABCD1234",
       "status": "pending",
       "client_id": "zerohead-server",
       "scope": "computer:link"
     }
     ```
   - Errors (`400`): `invalid_request`, `expired_token`.

4. **Owner approves or denies:**
   - Approve: `POST /api/auth/device/approve` (Account Session; cookie-authenticated requests must include same-origin `Origin: <CONNECT_URL>`, which browsers send automatically)
     - Request: `{"userCode": "ABCD1234"}` *(note camelCase `userCode` per Better Auth)*
     - Response `200`: `{"success": true}`
   - Deny: `POST /api/auth/device/deny` (Account Session; same `Origin` rule for cookie auth)
     - Request: `{"userCode": "ABCD1234"}`
     - Response `200`: `{"success": true}`
   - Errors: `401 unauthorized`, `403 access_denied` (another user claimed the code), `400 invalid_request` / `expired_token`.

5. **Computer polls for the token:**
   - `POST /api/auth/device/token` (Public), waiting at least `interval` seconds between attempts.
   - Request:
     ```json
     {
       "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
       "device_code": "<device_code>",
       "client_id": "zerohead-server"
     }
     ```
   - While pending (`400`): `{"error": "authorization_pending", "error_description": "..."}`.
   - If polled too fast (`400`): `{"error": "slow_down", "error_description": "..."}`.
   - If denied (`400`): `{"error": "access_denied", ...}`.
   - If expired (`400`): `{"error": "expired_token", ...}`.
   - On approval (`200`, `Cache-Control: no-store`, one-time consumption):
     ```json
     {
       "access_token": "<Better Auth session token>",
       "token_type": "Bearer",
       "expires_in": 604800,
       "scope": "computer:link"
     }
     ```

6. **Computer links itself:**
   - Using `Authorization: Bearer <access_token>`, the computer calls `POST /v1/computers` (§4.2) to register its long-lived P-256 public key and obtain its `computer_id` and long-lived `credential` (`zhc_...`).
   - After storing `(computer_id, credential)` locally, the computer should discard `<access_token>` (and optionally call `POST /api/auth/sign-out` with it).

---

## 4. HTTP API Routes (`/v1/*` and Discovery)

### 4.1 Discovery & Health

#### `GET /health`
- **Auth:** Public
- **Response `200`:** `{"ok": true, "service": "zerohead-connect"}`

#### `GET /.well-known/jwks.json`
- **Auth:** Public (`Cache-Control: public, max-age=300`)
- **Response `200`:**
  ```json
  {
    "keys": [
      {
        "kty": "EC",
        "crv": "P-256",
        "alg": "ES256",
        "use": "sig",
        "kid": "key-2026-11",
        "x": "<base64url 32 bytes>",
        "y": "<base64url 32 bytes>"
      }
    ]
  }
  ```

#### `GET /v1/push/vapid-public-key`
- **Auth:** Public (`Cache-Control: public, max-age=300`)
- **Response `200`:**
  ```json
  { "vapid_public_key": "<base64url 65-byte uncompressed P-256 public key>" }
  ```

### 4.2 Account & Plan

#### `GET /v1/me`
- **Auth:** Account Session
- **Response `200`:**
  ```json
  {
    "user": { "id": "...", "email": "alice@example.com", "name": "Alice" },
    "plan": { "id": "free", "max_computers": 1, "max_devices": 1 },
    "usage": { "computers": 1, "devices": 1 }
  }
  ```

**Plan limit error (`403`):** Exceeding `max_computers` on `POST /v1/computers` or `max_devices` on `POST /v1/devices` returns:
```json
{
  "error": {
    "code": "plan_limit_exceeded",
    "message": "Your free plan allows at most 1 computer(s)",
    "details": {
      "resource": "computer",
      "plan": "free",
      "limit": 1,
      "current": 1
    }
  }
}
```
(`details.resource` is `"computer"` or `"device"`.)

### 4.3 Computers

#### `POST /v1/computers`
- **Auth:** Account Session
- **Request:**
  ```json
  {
    "name": "MacBook Pro",
    "public_key": "<base64url 65-byte uncompressed P-256 HPKE public key>"
  }
  ```
- **Validation:** `name` trimmed 1–100 chars; `public_key` must decode to a valid 65-byte uncompressed point on NIST P-256.
- **Response `201`:**
  ```json
  {
    "computer": {
      "id": "uuid",
      "user_id": "user-id",
      "name": "MacBook Pro",
      "public_key": "<normalized base64url>",
      "created_at": 1764350000000,
      "updated_at": 1764350000000,
      "last_seen_at": null
    },
    "credential": "zhc_<43-char random base64url>"
  }
  ```
  `credential` is returned **once** and stored only as a SHA-256 hash on the server.
- **Errors:** `400 invalid_json` / `invalid_request` / `invalid_public_key`, `401 unauthenticated`, `403 plan_limit_exceeded`.

#### `GET /v1/computers`
- **Auth:** Account Session
- **Response `200`:**
  ```json
  {
    "computers": [
      {
        "id": "uuid",
        "user_id": "user-id",
        "name": "MacBook Pro",
        "public_key": "<base64url>",
        "created_at": 1764350000000,
        "updated_at": 1764350000000,
        "last_seen_at": 1764350100000,
        "online": true
      }
    ]
  }
  ```

#### `GET /v1/computers/me`
- **Auth:** Computer Credential
- **Response `200`:** `{"computer": { ... }}` (without `online`).

#### `GET /v1/computers/:computerId/status`
- **Auth:** Account Session (must own `computerId`)
- **Response `200`:**
  ```json
  { "computer_id": "uuid", "online": true, "device_connections": 1 }
  ```
- **Errors:** `401 unauthenticated`, `404 computer_not_found`.

#### `PATCH /v1/computers/:computerId`
- **Auth:** Account Session (must own `computerId`)
- **Request:** `{"name": "Workstation"}`
- **Response `200`:** `{"computer": { ... }}`
- **Errors:** `400 invalid_request`, `401 unauthenticated`, `404 computer_not_found`.

#### `DELETE /v1/computers/:computerId`
- **Auth:** Account Session (must own `computerId`)
- **Behavior:** Deletes the computer from D1 (invalidating its credential and freeing its plan slot) and immediately invokes the computer's Durable Object to close the computer socket and all connected device sockets with close code `4003` (`computer_unlinked`).
- **Response `200`:** `{"unlinked": true, "computer_id": "uuid"}`
- **Errors:** `401 unauthenticated`, `404 computer_not_found`.

### 4.4 Devices

#### `POST /v1/devices`
- **Auth:** Account Session
- **Request:**
  ```json
  {
    "name": "Alice's iPhone",
    "public_key": "<base64url 65-byte uncompressed P-256 public key>"
  }
  ```
- **Response `201`:**
  ```json
  {
    "device": {
      "id": "uuid",
      "user_id": "user-id",
      "name": "Alice's iPhone",
      "public_key": "<normalized base64url>",
      "public_key_hash": "<43-char base64url SHA-256>",
      "created_at": 1764350000000,
      "updated_at": 1764350000000
    }
  }
  ```
- **Errors:** `400 invalid_request` / `invalid_public_key`, `401 unauthenticated`, `403 plan_limit_exceeded`.

#### `GET /v1/devices`
- **Auth:** Account Session
- **Response `200`:** `{"devices": [ ... ]}`

#### `DELETE /v1/devices/:deviceId`
- **Auth:** Account Session (must own `deviceId`)
- **Behavior:** Deletes the device and its push subscription from D1, and immediately notifies all of the account's computer Durable Objects to close any active sockets for `deviceId` with close code `4004` (`device_removed`).
- **Response `200`:** `{"removed": true, "device_id": "uuid"}`
- **Errors:** `401 unauthenticated`, `404 device_not_found`.

### 4.5 Access Passes

#### `POST /v1/computers/:computerId/access-pass`
- **Auth:** Account Session (must own both `computerId` and `device_id`)
- **Request:** `{"device_id": "uuid"}`
- **Response `200`** (`Cache-Control: no-store`):
  ```json
  {
    "token": "<compact ES256 JWS>",
    "expires_at": 1764350060000,
    "computer_id": "uuid",
    "computer_public_key": "<base64url 65-byte P-256 key>",
    "device_id": "uuid"
  }
  ```
- **Errors:** `400 invalid_request`, `401 unauthenticated`, `404 computer_not_found`, `404 device_not_found`.

---

## 5. Access Pass Format & Offline Verification

The computer verifies access passes **offline** using cached keys from `GET /.well-known/jwks.json`. The Connect service never sees the local session the computer subsequently issues to the phone.

### 5.1 Token Structure (JWS Compact Serialization, RFC 7515)

- **Protected Header:**
  ```json
  {
    "alg": "ES256",
    "typ": "zerohead-access-pass+jwt",
    "kid": "<key id present in /.well-known/jwks.json>"
  }
  ```
- **Payload Claims:**
  ```json
  {
    "iss": "<CONNECT_URL>",
    "aud": "<computer_id>",
    "sub": "<account user_id>",
    "device_id": "<device_id>",
    "device_pub_hash": "<base64url_nopad(SHA-256(device_raw_65_byte_pubkey))>",
    "scope": "computer:connect",
    "jti": "<unique UUID>",
    "iat": 1764350000,
    "exp": 1764350060
  }
  ```
- **Signature:** ES256 (ECDSA P-256 with SHA-256), raw 64-byte IEEE P1363 `(r || s)` encoded as `base64url`.
- **Lifetime:** 60 seconds (`exp - iat == 60`).

### 5.2 Mandatory Computer Verification Rules

The computer **MUST** check every condition below before accepting an access pass:

1. **Compact 3-part JWS:** Reject any non-3-segment token (immediately rejects opaque Better Auth session tokens).
2. **Protected header:**
   - `alg` MUST be `"ES256"`. Reject `"none"` or any other algorithm.
   - `typ` MUST be `"zerohead-access-pass+jwt"`. Reject `"JWT"`, missing `typ`, or any session JWT.
   - `kid` MUST be a non-empty string.
3. **Key lookup & signature:**
   - Look up a JWK in the cached JWKS matching `kid`, `kty == "EC"`, `crv == "P-256"`, `use == "sig"` (if present), `alg == "ES256"` (if present).
   - If `kid` is unknown, refresh `/.well-known/jwks.json` at most once (rate-limited) before rejecting.
   - Verify the 64-byte ES256 signature over `ASCII(header_b64 + "." + payload_b64)`.
4. **Claims validation:**
   - `iss` MUST exactly equal the configured `<CONNECT_URL>` (no trailing slash).
   - `aud` MUST be a string (not an array) and MUST exactly equal this computer's own `computer_id`.
   - `sub` MUST be a non-empty string and MUST equal the account `user_id` this computer is linked to.
   - `device_id` MUST exactly equal the `device_id` delivered by the relay in the `OPEN` frame for this `conn_id`.
   - `device_pub_hash` MUST exactly equal `base64url_nopad(SHA-256(raw_65_byte_device_public_key))` where `device_public_key` came from the decrypted E2EE handshake message 0 (§7.3).
   - `scope` MUST equal `"computer:connect"`.
   - `jti` MUST be a non-empty string. Computers SHOULD track seen `jti` values until `exp` to reject replays within the 60-second window.
   - `iat` and `exp` MUST be finite integers with `exp > iat` and `exp - iat <= 300`.
   - `now < exp + clock_skew` and `iat <= now + clock_skew` (recommended `clock_skew`: at most 30 seconds).

---

## 6. WebSocket Relay

One Cloudflare Durable Object (`ComputerRelay`) is instantiated per `computer_id` using the WebSocket Hibernation API. The relay never inspects E2EE payloads.

### 6.1 Computer Connection

- **URL:** `GET /v1/relay/computer` (WebSocket upgrade, `wss://...`)
- **Auth:** `Authorization: Bearer <computer_credential>`
- **Multiplicity:** Exactly one active computer connection per `computer_id`.
  - If a second computer WebSocket connects for the same `computer_id`, the relay closes the previous computer socket with `4001` (`replaced_by_new_connection`) and closes any device sockets tied to the old session with `4005` (`computer_reconnected`).
- **Errors before upgrade:** `401 unauthenticated`, `426 upgrade_required`.

### 6.2 Device Connection

- **URL:** `GET /v1/relay/device/:computerId?device_id=<device_id>` (WebSocket upgrade, `wss://...`)
  - Non-browser clients may alternatively pass `X-Zerohead-Device-Id: <device_id>`.
- **Auth:** Account Session (`Cookie` or `Authorization: Bearer <session_token>`).
- **Authorization checks:** The Worker verifies that both `:computerId` and `device_id` exist and belong to the authenticated account.
- **Errors before upgrade:** `400 invalid_request`, `401 unauthenticated`, `403 device_not_registered`, `404 computer_not_found`, `426 upgrade_required`.
- **Presence on connect:**
  - If the computer is **offline**, the relay completes the upgrade and immediately closes the device socket with close code **`4002`** (`computer_offline`). (Completing the upgrade ensures browser `WebSocket` clients receive the exact code and reason in `onclose`.)
  - If the computer is **online** and under the device connection cap, the relay assigns a monotonically increasing non-zero `u32` `conn_id` (persisted in DO SQLite across hibernation), sends an `OPEN` frame to the computer containing `UTF8(device_id)`, and begins piping binary messages.

### 6.3 Binary Framing

#### Device ↔ Relay WebSocket
- Every binary WebSocket message carries a raw, opaque E2EE payload (`0` to `1,048,576` bytes). There is **no** relay header on the device socket.

#### Computer ↔ Relay WebSocket
Every binary WebSocket message uses a **5-byte big-endian header**:

```text
 0                   1                   2                   3                   4
+-------------------+-------------------+-------------------+-------------------+-------------------+
|   type (u8)       |                     conn_id (u32, big-endian)                                 |
+-------------------+-------------------+-------------------+-------------------+-------------------+
|                                  payload (0 .. 1,048,576 bytes)                                   |
+---------------------------------------------------------------------------------------------------+
```

| `type` | Name | Direction | `payload` |
|---|---|---|---|
| `0x01` | `OPEN` | Relay → Computer | UTF-8 bytes of `device_id` (e.g. 36-byte UUID). Sent once when a device socket opens. Computer MUST NOT send `OPEN`. |
| `0x02` | `DATA` | Bidirectional | Opaque binary E2EE frame forwarded verbatim to/from device socket `conn_id`. |
| `0x03` | `CLOSE` | Bidirectional | Optional: `[code: u16 big-endian][reason: UTF-8, max 123 bytes]`. Empty payload means code `1000`, empty reason. Relay → Computer notifies device closure (sent at most once per `conn_id`, and not echoed when the computer itself sent `CLOSE`); Computer → Relay instructs relay to close device socket `conn_id`. |

`conn_id` is always `>= 1` (`0` is invalid and triggers `1002 protocol_error`).

### 6.4 Keepalive Pings (Hibernation-Safe)

- The Durable Object configures `setWebSocketAutoResponse("ping", "pong")`.
- Either side may send the UTF-8 **text** frame `"ping"` and will receive the UTF-8 text frame `"pong"` from Cloudflare's edge **without waking a hibernated Durable Object**.
- Standard RFC 6455 control Ping/Pong frames are also answered by the edge without waking the DO.
- Any text frame other than `"ping"` is rejected and closes the socket with `1003` (`unsupported_data`).

### 6.5 Limits

| Limit | Default | Enforcement |
|---|---|---|
| Max E2EE payload per message | `1,048,576` bytes (1 MiB) | Device frame > 1 MiB or computer frame > `1,048,581` bytes closes the offending socket with `1009` (`message_too_big`). |
| Max concurrent device sockets per computer | `16` (`RELAY_MAX_DEVICES_PER_COMPUTER`) | Excess device connections close immediately with `4008` (`too_many_connections`). |
| Device message rate limit | `120` msgs / `10s` (`RELAY_DEVICE_RATE_LIMIT_*`) | Closes device socket with `4009` (`rate_limited`) and sends `CLOSE` to computer. |
| Computer message rate limit | `600` msgs / `10s` (`RELAY_COMPUTER_RATE_LIMIT_*`) | Closes computer socket with `4009` (`rate_limited`) and closes devices with `4002`. |

### 6.6 Close Codes

| Code | Reason | Meaning |
|---|---|---|
| `1000` | `normal_closure` | Clean shutdown |
| `1002` | `protocol_error` | Malformed binary relay frame or invalid frame direction |
| `1003` | `unsupported_data` | Unexpected text frame (anything other than `"ping"`) |
| `1009` | `message_too_big` | Payload exceeded 1 MiB limit |
| `4001` | `replaced_by_new_connection` | Sent to old computer socket when a new computer socket connects |
| `4002` | `computer_offline` | Sent to device when computer is offline or disconnects |
| `4003` | `computer_unlinked` | Sent to computer and all devices when computer is unlinked via `DELETE /v1/computers/:id` |
| `4004` | `device_removed` | Sent to device (and `CLOSE` to computer) when device is removed via `DELETE /v1/devices/:id` |
| `4005` | `computer_reconnected` | Sent to devices tied to a replaced computer session; devices should reconnect and establish a fresh E2EE session |
| `4008` | `too_many_connections` | Concurrent device socket cap reached for this computer |
| `4009` | `rate_limited` | WebSocket message rate limit exceeded |
| `4400` | `decryption_failed` | E2EE decryption or sequence-number verification failed |
| `4401` | `unauthorized` | Computer rejected the access pass or device identity |

---

## 7. End-to-End Encryption (HPKE, RFC 9180)

> **Security Review Notice:** **This end-to-end encryption design has not been security reviewed.** Do not treat it as audited cryptography until an independent cryptographic review is completed.

The Connect relay never implements, holds keys for, or inspects this layer. Encryption and decryption occur exclusively in the device (`web/`) and the computer (`crates/link`).

### 7.1 Cipher Suite & Mode

RFC 9180 HPKE **Base Mode** (`mode_base = 0x00`):

| Component | Algorithm | RFC 9180 ID | Key / Output Sizes |
|---|---|---|---|
| KEM | `DHKEM(P-256, HKDF-SHA256)` | `0x0010` | `Nsecret = 32`, `Nenc = 65`, `Npk = 65`, `Nsk = 32` |
| KDF | `HKDF-SHA256` | `0x0001` | `Nh = 32` |
| AEAD | `AES-256-GCM` | `0x0002` | `Nk = 32`, `Nn = 12`, `Nt = 16` |

- Protocol version byte: `0x01`.
- Long-lived computer key pair: generated on the computer (P-256). Its 65-byte uncompressed public key `pkR` is registered with Connect (`POST /v1/computers`) and pinned by the device on first link.
- HPKE `info` parameter:
  ```text
  info = UTF8("zerohead-connect-e2ee-v1:" || computer_id)
  ```
  Example for `computer_id = "01950000-0000-7000-8000-000000000001"`:
  `"zerohead-connect-e2ee-v1:01950000-0000-7000-8000-000000000001"` (61 bytes).

### 7.2 Session Setup & Response Key Export

1. The device fetches an access pass (`POST /v1/computers/:computerId/access-pass`), opens a relay WebSocket (`GET /v1/relay/device/:computerId?device_id=...`), and calls RFC 9180:
   ```text
   (enc, sender_ctx) = SetupBaseS(pkR = computer_public_key, info)
   ```
   `enc` is the 65-byte uncompressed ephemeral P-256 public key.
2. When the computer receives handshake message 0 (§7.3), it extracts `enc` and calls:
   ```text
   recipient_ctx = SetupBaseR(enc, skR = computer_private_key, info)
   ```
3. **Computer → Device response channel (Oblivious HTTP exporter pattern):** Both sides export a dedicated AES-256-GCM key and 12-byte base nonce directly from the HPKE context using RFC 9180 `Context.Export(exporter_context, L)`:

| Exported Value | `exporter_context` (ASCII/UTF-8) | Length `L` (bytes) |
|---|---|---|
| `c2d_key` | `"zerohead-connect-e2ee-v1-c2d-key"` | `32` |
| `c2d_base_nonce` | `"zerohead-connect-e2ee-v1-c2d-nonce"` | `12` |

### 7.3 Message 0: Handshake (Device → Computer, HPKE `seq = 0`)

The very first binary message sent by the device on a new relay connection MUST be the handshake frame:

```text
+---------------+---------------------------+-------------------------------------------+
| version (1 B) |      enc (65 bytes)       |    ciphertext_0 (len(pt_0) + 16 bytes)    |
|     0x01      |  uncompressed P-256 pub   |      sender_ctx.Seal(aad_0, pt_0)         |
+---------------+---------------------------+-------------------------------------------+
```

- **Minimum valid length:** `1 + 65 + 16 = 82` bytes.
- **Maximum plaintext length:** `1,048,576 - 82 = 1,048,494` bytes.
- **AAD (`aad_0`):** `0x01 || enc` (66 bytes).
- **Plaintext (`pt_0`):** UTF-8 JSON object:
  ```json
  {
    "access_pass": "<ES256 access pass JWT>",
    "device_public_key": "<base64url 65-byte uncompressed P-256 device public key>"
  }
  ```
- Sealing `pt_0` uses HPKE context sequence number `0` and advances the HPKE context to `seq = 1`.
- On receipt, the computer:
  1. Checks `len >= 82` and `frame[0] == 0x01`.
  2. Runs `SetupBaseR(frame[1..66], skR, info)` and `recipient_ctx.Open(aad_0 = frame[0..66], frame[66..])`.
  3. Parses `pt_0` and verifies `access_pass` offline against Connect's JWKS (§5.2), including verifying `device_id` matches the relay `OPEN` frame and `device_pub_hash` matches `base64url_nopad(SHA-256(decode(device_public_key)))`.
  4. On decryption failure: sends relay `CLOSE` (`4400`, `"decryption_failed"`). On auth failure: sends relay `CLOSE` (`4401`, `"unauthorized"`).
  5. On success: exports `(c2d_key, c2d_base_nonce)` and marks the E2EE channel ready for application messages (the client JSON protocol in `plan/05` §3).

### 7.4 Subsequent Messages: Device → Computer (`seq = 1, 2, 3, ...`)

```text
+-----------------------------+---------------------------------------------+
|   seq (u64, 8 B big-endian) |      ciphertext (len(pt) + 16 bytes)        |
|        1, 2, 3, ...         |         sender_ctx.Seal(aad, pt)            |
+-----------------------------+---------------------------------------------+
```

- **AAD:** `[0x01, 0x00] || uint64_be(seq)` (10 bytes; `0x00` = Device → Computer direction).
- **Encryption:** `sender_ctx.Seal(aad, pt)` using the HPKE base-mode sender context (whose internal sequence number matches `seq`).
- **Maximum plaintext length:** `1,048,576 - 8 - 16 = 1,048,552` bytes.

### 7.5 Messages: Computer → Device (`seq = 0, 1, 2, ...`)

```text
+-----------------------------+---------------------------------------------+
|   seq (u64, 8 B big-endian) |      ciphertext (len(pt) + 16 bytes)        |
|        0, 1, 2, ...         |   AES-256-GCM-Seal(c2d_key, nonce, aad, pt) |
+-----------------------------+---------------------------------------------+
```

- **Nonce computation (12 bytes):**
  ```text
  seq_12 = 0x00 0x00 0x00 0x00 || uint64_be(seq)
  nonce  = c2d_base_nonce XOR seq_12
  ```
- **AAD:** `[0x01, 0x01] || uint64_be(seq)` (10 bytes; `0x01` = Computer → Device direction).
- **Encryption:** Standard AES-256-GCM with 128-bit authentication tag appended to the ciphertext (`ciphertext || tag`).
- **Maximum plaintext length:** `1,048,576 - 8 - 16 = 1,048,552` bytes.

### 7.6 Sequence-Number Rules & Failure Handling

- **Strict monotonicity:** Each direction maintains an independent `u64` counter (`expected_seq`: starts at `1` after message 0 for D→C; starts at `0` for C→D). Because the underlying transport is an ordered reliable WebSocket stream, every arriving message MUST have `msg.seq == expected_seq`. Gaps, duplicates, or out-of-order sequence numbers MUST be rejected before decryption.
- **No wraparound:** Senders MUST NOT wrap `seq` past `2^64 - 1` (and SHOULD reconnect to rekey well before that, e.g., after `2^32` messages).
- **Decryption or sequence failure (fail closed):**
  - Immediately abort the session and discard/zeroize the HPKE context, `c2d_key`, and `c2d_base_nonce`.
  - Never advance `expected_seq` or attempt to decrypt further frames on that connection.
  - Close the connection with code `4400` (`decryption_failed`) — computer sends relay `CLOSE(conn_id, 4400, "decryption_failed")`; device closes its WebSocket with `4400`.
  - Recovery requires opening a brand-new relay WebSocket and performing a fresh `SetupBaseS` handshake.

### 7.7 Threat Model: What This Design Does and Does Not Protect Against

**Protected:**
- **Confidentiality & integrity against the relay and network observers:** Once the computer's public key is pinned, neither the Connect relay nor passive/active network attackers can read or modify application messages.
- **Direction & replay protection:** Separate keys and direction bytes in AAD prevent cross-direction reflection; strictly monotonic `seq` bound in AAD prevents replay, drop, or reorder within a connection.
- **Audience & device binding:** Access passes are bound to `computer_id`, `device_id`, and `device_pub_hash`, and `info` binds `computer_id`, preventing cross-computer confusion.

**NOT protected (known limitations):**
- **No forward secrecy if the computer's long-lived private key leaks:** In HPKE base mode against a static recipient key, an adversary who records relay ciphertext and later compromises the computer's long-lived P-256 private key `skR` can recompute `SetupBaseR` and decrypt past sessions.
- **Trust in the Connect service for first-use key distribution and hosted PWA code:** The phone learns `computer_public_key` from the Connect API on first link (pinning detects later substitution, not initial MITM), and the hosted PWA JavaScript is served by zerohead.
- **Metadata & traffic analysis:** The relay observes `computer_id`, `device_id`, connection timestamps, message counts, and ciphertext lengths.
- **Endpoint compromise:** Compromise of either the computer or the phone exposes plaintext and credentials.
- **Not independently audited:** As stated above, this protocol has not undergone a formal security review.

### 7.8 Interoperability Test Vectors

Committed test vectors generated with `@hpke/core` live in:
- `connect/protocol/vectors/key-generation.json` — deterministic RFC 9180 `DeriveKeyPair` outputs, raw/base64url public keys, and `device_pub_hash`.
- `connect/protocol/vectors/session-roundtrip.json` — complete session setup, `enc`, exported `c2d_key` & `c2d_base_nonce`, handshake message 0, two Device → Computer messages (`seq = 1, 2`), and two Computer → Device messages (`seq = 0, 1`).

Both `crates/link` (Rust) and `web/` (TypeScript) MUST verify against these exact vectors in CI.

---

## 8. Web Push Relay

The Connect service forwards end-to-end encrypted Web Push notifications (RFC 8291 `aes128gcm`) using RFC 8292 VAPID authentication. Connect holds **only** the device's push endpoint URL—never the browser's `p256dh` or `auth` secrets (which the phone sends directly to the computer over the E2EE channel).

### 8.1 Subscription Registration (Device → Connect)

1. Device fetches Connect's VAPID public key via `GET /v1/push/vapid-public-key` and passes it as `applicationServerKey` to `PushManager.subscribe({ userVisibleOnly: true, applicationServerKey })`.
2. Device registers only the resulting `subscription.endpoint` URL with Connect:
   - **`PUT /v1/devices/:deviceId/push-subscription`** (Account Session)
   - Request: `{"endpoint": "https://push.vendor.example/sub/..."}` (must be `https://`, max 2048 chars).
   - Response `200`: `{"device_id": "uuid", "endpoint": "https://...", "updated_at": 1764350000000}`.
   - Errors: `400 invalid_request`, `401 unauthenticated`, `404 device_not_found`.
3. Device may remove its subscription via **`DELETE /v1/devices/:deviceId/push-subscription`** (Account Session) -> `200 {"removed": true, "device_id": "uuid"}`.
4. Device sends its `(endpoint, p256dh, auth)` keys to the computer over the E2EE WebSocket channel so the computer can encrypt RFC 8291 payloads itself.

### 8.2 Sending a Push Notification (Computer → Connect → Push Service)

- **`POST /v1/push/send`**
- **Auth:** Computer Credential (`Authorization: Bearer <credential>`)
- **Request:**
  ```json
  {
    "device_id": "uuid",
    "ciphertext": "<base64url RFC 8291 aes128gcm ciphertext, 1..4096 bytes decoded>",
    "ttl": 86400,
    "urgency": "high"
  }
  ```
  - `ttl`: integer seconds `0..2419200` (defaults to `86400` if omitted).
  - `urgency`: `"very-low" | "low" | "normal" | "high"` (defaults to `"normal"` if omitted).
- **Server action:**
  1. Verifies `device_id` has a push subscription belonging to the computer's account (`user_id`).
  2. Signs an RFC 8292 VAPID JWT (`alg: "ES256"`, `typ: "JWT"`, `aud: origin(endpoint)`, `exp: now + 43200`, `sub: VAPID_SUBJECT`) using Connect's VAPID P-256 private key.
  3. Sends `POST <endpoint>` with:
     - `Authorization: vapid t=<jwt>, k=<base64url 65-byte uncompressed VAPID public key>`
     - `Content-Encoding: aes128gcm`
     - `Content-Type: application/octet-stream`
     - `TTL: <ttl>`
     - `Urgency: <urgency>`
     - Body: raw decoded `ciphertext` bytes.
- **Responses:**
  - Upstream `2xx`: `200 {"delivered": true, "status": 201}`
  - Upstream `404` or `410`: Connect **deletes** the stored subscription row from D1 and returns `410 {"error": {"code": "push_subscription_gone", "message": "...", "details": {"upstream_status": 410}}}`.
  - Missing subscription: `404 push_subscription_not_found`.
  - Other upstream failures: `502 push_delivery_failed` with `details.upstream_status`.
