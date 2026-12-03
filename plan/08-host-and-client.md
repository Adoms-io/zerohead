# 08 — Host and Client (One Computer Reaching Another)

A zerohead install can already act as a **host** through zerohead Connect (`connect-link.json`, `crates/link`, `crates/server/src/connect/`). This document specifies how the same install also acts as a **client** to other zerohead computers — including under different Connect accounts (e.g. a work computer and a home computer) — so the owner switches between this computer and remembered ones in the same window without signing out, and a future terminal UI switches the same way.

Every choice below is grounded in `AGENTS.md`, `PRODUCT.md`, `DESIGN.md`, `plan/05-technical-design.md` §3 & §9, and `connect/PROTOCOL.md` (v1, rev 2).

---

## 1. Who plays the device?

**Decision: The local zerohead server plays the Connect device role (in Rust, via `crates/link`) and proxies the remote computer's client protocol over `/ws` to local clients.** The local web app never speaks to Connect directly.

### Why the local app cannot play the device

1. **Connect's Origin enforcement (`connect/PROTOCOL.md` §3.1; `connect/src/app.ts` `/v1/*` middleware & `/api/auth/*`):** Every `/v1/*` route and WebSocket upgrade (`/v1/relay/device/:computerId`) rejects any request with an `Origin` other than `<CONNECT_URL>` or `Sec-Fetch-Site` other than `same-origin`/`none` with `403 invalid_origin`. Sign-in (`POST /api/auth/sign-in/email`) likewise rejects cross-origin browser requests (`403 INVALID_ORIGIN`). A browser loaded from `http://localhost:4747` always sends `Origin: http://localhost:4747` and `Sec-Fetch-Site: cross-site`.
2. **Content-Security-Policy:**
   - The local app (`web/index.html`) sets `connect-src 'self' ws: wss:`, forbidding cross-origin `fetch` to Connect. Widening it to arbitrary Connect origins would weaken local CSP.
   - The hosted app (`connect/src/hosted-app.ts`, `plan/05` §9) sets `connect-src 'self' <ws(s) of BETTER_AUTH_URL>` with no third-party origins and no inline script/style. Keeping the device client in Rust means `web/dist` continues to contain zero HPKE or Connect device code (`plan/05` §9, "One app, chosen at build time"), and the hosted app's CSP is untouched.
3. **"Secrets stay on the server" (`AGENTS.md`, `plan/05` §5 & §9):** No Connect session token, no pairing device credential (`zhd_...`), and no P-256 ECDH private key (`skS`) ever reaches a browser. The browser keeps only its existing local pairing token for `localhost:<port>`.
4. **Shared list for web and future TUI:** Keeping the list and Connect device logic in the server lets the web app and a later terminal client share one set of remembered computers and one protocol.

### Where secrets live and at what permissions

All remembered remote computers — both metadata and secrets — live in one dedicated file apart from `instance.sqlite`:

```text
<data dir>/connect-remotes.json
```

This follows the exact pattern of `connect-link.json` (`crates/server/src/connect/stored.rs`, `PROTOCOL.md` §7.1) and `connector.key` (`crates/connectors/src/vault.rs`):

- **Per-remote contents in `connect-remotes.json`:** local `id` (`RemoteId`, UUIDv7), display `name`, `service_url` (validated origin), `computer_id`, pinned `computer_public_key` (65-byte P-256 point), `device_id`, per-remote P-256 ECDH key pair (`skS`, `pkS`), `auth` (`PairingCode { credential }` or `Account { user_id, email, session_token }`), `added_at`, and `last_connected_at`.
- **Unix permissions:** created atomically via `connect-remotes.json.tmp` with `create_new(true)` and mode **`0o600`**, `sync_all()`, then `rename`. On load, if an existing file has permissions wider than `0o600`, tighten to `0o600` and log a warning (matching `connector.key`, `plan/05` §2).
- **Windows permissions:** no custom ACL; relies on `%LOCALAPPDATA%\zerohead` profile folder permissions, reusing the outside-profile and roaming-profile warning from `connect-link.json` (`plan/05` §9).
- **Memory & logs:** secret structs implement `Zeroize` on `Drop` and redact secrets in `fmt::Debug` (matching `ComputerKeys`, `ComputerLink`, and `AccountSession` in `crates/link/src/lib.rs`).
- **Browser exposure:** **none.** Clients receive only the projected `RemoteComputer` struct (`id`, `name`, `service_url`, `computer_id`, `device_id`, `auth_kind`, `account_email`, `added_at`, `last_connected_at`). Passwords and pairing codes sent to add a remote are stripped from raw JSON before typed deserialization (like `take_password` in `crates/server/src/connect/pairing.rs`), held in `Zeroizing<String>` for one call, and never stored, logged, or echoed.

---

## 2. Credentials for each way in

Neither way in requires a new route or breaking change in `connect/`. Both already work for non-browser clients in the deployed protocol (`connect/PROTOCOL.md` v1, rev 2).

### 2.1 Pairing code (recommended default)

**No change to `connect/` is required.**

- `AGENTS.md` states that Connect never returns a device credential (`zhd_...`) in a body to a **browser** — it sets an `HttpOnly` cookie instead.
- `connect/src/app.ts` (`POST /v1/pairing/redeem`) and `connect/PROTOCOL.md` §10.2 **already** implement the non-browser rule:
  - `fromBrowser(request)` (`connect/src/app.ts`) checks whether the request carries `Origin`, `Sec-Fetch-Site`, or a `session_token` cookie.
  - Because the local Rust server (`reqwest::Client`, `crates/link/src/http.rs`) sends none of those headers, `POST /v1/pairing/redeem` returns `201` (`Cache-Control: no-store`) with `{ device, computer, credential: "zhd_<...>" }` in the JSON body (already exercised in `connect/test/pairing.test.ts`).
- On every subsequent connection, the local server sends `Authorization: Bearer <zhd_...>` (accepted by `readDeviceCredential` / `requireDeviceActor` in `connect/src/app.ts`, `PROTOCOL.md` §2 & §10.3) to:
  1. `POST /v1/computers/:computerId/access-pass` with `{"device_id": "<device_id>"}` (§4.5) → fresh 60-second ES256 pass;
  2. `GET /v1/relay/device/:computerId?device_id=<device_id>` (§6.2, WebSocket upgrade, no `Origin`);
  3. `DELETE /v1/devices/me` (§10.2) when the owner removes the remembered computer.
- **Why pairing code is the default:** the `zhd_...` credential does not expire (§10.3), carries no account session or password, is scoped to one device of one computer, and does not consume an account's `max_devices` plan slot (§3 below).
- **Optional hardening in `connect/` (non-blocking):** `fromBrowser()` in `connect/src/app.ts` checks `origin`, `sec-fetch-site`, and `*session_token` cookies, whereas `PROTOCOL.md` §3.1 rule 1 and §10.2 also mention `Referer`, `Sec-Fetch-Mode`, `Sec-Fetch-Dest`, and any cookie (including `zh_device` / `__Host-zh_device`). Modern browsers always send `Origin` on `POST`, so no browser leaks `zhd_...`, but tightening `fromBrowser()` to check those extra headers/cookies brings the implementation into exact alignment with §10.2.

### 2.2 Signed-in account

**No change to `connect/` is required.**

1. **Sign-in:** The local server calls `POST /api/auth/sign-in/email` with `{"email", "password"}` and no browser headers (`crates/link/src/http.rs` `sign_in_with_password`). Because `fromBrowser()` is false, `connect/src/app.ts` (`/api/auth/*`) does not strip `token`, returning the opaque Better Auth session bearer token (`PROTOCOL.md` §3.1). *(RFC 8628 device-code login, §3.2, also works unchanged if a future CLI/TUI wants browser-based login without typing a password.)*
2. **Discovery & registration (§4.2–§4.4):** Sending `Authorization: Bearer <session_token>` (no `Origin`), the local server calls `GET /v1/me`, `GET /v1/computers`, generates a P-256 ECDH key pair (`skS`, `pkS`), and calls `POST /v1/devices` with `{"name", "public_key"}` → returns `device.id`.
   - If the local server already has a registered account device for the exact same `(service_url, user_id)` (a multi-computer paid account), it reuses that `(device_id, skS, pkS)` so multiple computers on one account share one `max_devices` slot. Different accounts (e.g. work vs. personal) always get distinct key pairs and registrations so the relay cannot correlate them via `pkS` (§7.3).
3. **Access passes & relay (§4.5, §6.2):** Unlike `POST /v1/computers`, `POST /v1/devices` issues no device credential (`connect/src/app.ts`). Both `POST /v1/computers/:computerId/access-pass` and `GET /v1/relay/device/:computerId?device_id=<id>` require `Authorization: Bearer <session_token>`. Therefore, for `account` remotes, the local server persists `<session_token>` in `connect-remotes.json` (`0o600`) and fetches a fresh 60-second access pass before every relay connection (`PROTOCOL.md` §9.1 rule 4).
4. **Session expiry (unknown to verify by test):** `connect/src/auth.ts` mounts Better Auth with `bearer()` using default session timings (`expiresIn` = 7 days, `updateAge` = 1 day, matching `expires_in: 604800` in `PROTOCOL.md` §3.2). **Unknown:** whether Better Auth 1.7's `auth.api.getSession` with `bearer()` refreshes `session.expiresAt` on rolling activity or expires at a fixed 7 days. **How a test finds out:** a Vitest test in `connect/test/` signs in without browser headers, rewinds `session.updatedAt` in D1 by 25 hours, calls `GET /v1/me` with `Authorization: Bearer <token>`, and checks whether `session.expiresAt` advances. Either way, after inactivity past expiry, Connect answers `401 unauthenticated` → `SyntheticClose.signedOut` (`4900`), and `remotes.reauth` refreshes `session_token` in place without losing `device_id`, `skS`, or the pinned `computer_public_key`.

---

## 3. Limits

Checked against `connect/migrations/0002_connect_core.sql`, `0003_pairing.sql`, `connect/src/db/repository.ts`, `connect/src/db/pairing.ts`, `connect/src/relay/computer-relay.ts`, `crates/link/src/relay.rs`, and `PROTOCOL.md` §4.2, §6.5, §10.1–§10.4.

### 3.1 Plan limits (`max_computers`, `max_devices`)

- Free plan: **`max_computers = 1`, `max_devices = 1`** per `user_id` (`0002_connect_core.sql`).
- Computers and devices are counted **separately per account** (`repository.ts` `getAccountUsage`):
  - Linking Work PC as a host on Work account uses Work account's `computers = 1` and **0** `device` slots anywhere.
  - Linking Home PC as a host on Personal account uses Personal account's `computers = 1` and **0** `device` slots anywhere.
- **Cross-account via pairing code:** Code-paired devices have `computer_id IS NOT NULL` and are excluded from `max_devices` (`WHERE user_id = ? AND computer_id IS NULL`, `repository.ts`). Instead, each computer allows **`PAIRED_DEVICES_PER_COMPUTER = 8`** (`pairing.ts`). Work PC can pair to Home PC, Home PC can pair to Work PC, and the owner can still pair phones/tablets on both — **all on the free plan with zero plan-limit conflict.**
- **Cross-account via account sign-in:** Work PC registering on Personal account uses Personal account's `max_devices = 1` slot (allowed on free plan if no other account-registered browser/phone uses that slot). If a phone is already registered as an account device on Personal account, `POST /v1/devices` fails with `403 plan_limit_exceeded` (`details.resource == "device"`).
- **What happens at the limit:**
  - `403 plan_limit_exceeded`: `remotes.add_by_account` signs out its temporary session, stores nothing, and returns `conflict` telling the owner to remove an unused device from that account or pair with a code instead.
  - `403 too_many_paired_devices`: `remotes.add_by_code` stores nothing and returns `conflict` ("That computer already has 8 paired devices. Remove one on that computer first."). Connect does not burn the pairing code (`pairing.ts` `redeemPairingCode`).
  - `429 rate_limited` (10 codes/hour/computer, 10 wrong tries/10 min/IP-or-/64, 3000/10 min global): returned as `conflict` ("Too many tries. Wait a minute and try again.").

### 3.2 Relay limits (`PROTOCOL.md` §6.5; `computer-relay.ts`)

Each `computer_id` runs its own `ComputerRelay` Durable Object, so being a host on Computer A's DO and a device on Computer B's DO share no sockets and no rate-limit buckets.

| Limit | Value | How this design stays inside it | At the limit |
|---|---|---|---|
| Concurrent device sockets per target computer | `16` (`RELAY_MAX_DEVICES_PER_COMPUTER`; also `MAX_CONCURRENT_CONNECTIONS` in `crates/link/src/relay.rs`) | Local server opens a relay socket **only while a local client has an active `/ws` session bound to that remote** — never idle background connections to unviewed remotes | Relay closes with `4008 too_many_connections` → `ProblemKind: "limit"` (`15s`–`120s` backoff) |
| Device → relay message rate | `120` msgs / `10s` (`RELAY_DEVICE_RATE_LIMIT_MAX`) | Rust device client paces outbound frames to **at most 59 frames / 10 s** (Message 0 included, matching `FramePacer` in `web/src/hosted/relaySocket.ts`), and local `ZeroheadClient` caps in-flight requests at **16 channel messages** (matching `DEFAULT_MAX_IN_FLIGHT` in `web/src/api/ws.ts`, well under the remote computer's 32-message queue cap) | Relay closes with `4009 rate_limited` → `ProblemKind: "limit"` |
| Computer → relay message rate | `600` msgs / `10s` | Already paced by remote `crates/link` (`500` data + `90` close / `16s`) and 50 ms batching (`crates/server/src/connect/remote.rs`) | Remote closes with `4009`, devices receive `4002 computer_offline` |
| Max E2EE payload / zerohead message | `1,048,576` B frame (`1,048,551` B piece payload), `2 MiB` request, `64 MiB` response | Same piece splitting/joining as `crates/server/src/connect/remote.rs` and `web/src/hosted/framing.ts` | Closes with `1009 message_too_big` → `ProblemKind: "protocol"` |
| `conn_id` exhaustion | `1..0xffffffff` | Same as any device | Relay closes with `4010 conn_id_exhausted` → `ProblemKind: "limit"` |

**Unknown to verify later:** Device-side 59-frame/10 s pacing against the deployed Cloudflare Workers edge under simultaneous multi-tab proxying has not been measured live (`plan/05` §9 notes the same for computer-side pacing). A local `pnpm --dir connect interop` stage with synthetic transit bunching proves the margin against real workerd before any live test.

---

## 4. The proxy

### 4.1 Session binding: one `/ws` connection per computer

**Decision: Bind a `/ws` connection to one computer via an optional `remote_id` field on `auth.login`.**

- Existing `/ws` route stays unchanged (no new HTTP path, so `web/vite.config.ts` proxy and PWA `navigateFallbackDenylist` `/^\/ws$/` keep working, and `plan/05` §3's single-`/ws` contract holds).
- **Local control connection:** `auth.login { token }` (no `remote_id`) works identically to today — bound to the local server, handles `remotes.*`, and receives `remotes.changed` and local `connect.changed`.
- **Remote-bound connection:** `auth.login { token, remote_id }` authenticates the local `DeviceId`, verifies `!session.remote`, looks up `remote_id` in `connect-remotes.json`, opens an E2EE Connect channel to that remote computer, replies once with `AuthLoginResult { device, server, remote: Some(RemoteBinding { id, name, connect_device_id }) }`, and switches that `/ws` connection permanently into **proxy mode** for its lifetime.
- Why bound sessions instead of switching mid-connection:
  - A remote's lifecycle (offline, refused, unlinked, lagged, version mismatch) maps 1:1 to closing that one `/ws` socket with the exact close code, while the local control `/ws` stays alive so the owner can switch back or manage remotes.
  - Multiple browser tabs (or a browser and a future TUI) can view different computers simultaneously without a shared server-side "current computer" flag.
  - Event `seq` numbers, `events.subscribe` sets, and `ZeroheadClient` reconnect/backoff state never mix between computers.

### 4.2 How messages are carried

1. **Handshake & session verification:**
   - Local server validates `token` first. Invalid/revoked local token returns RPC error `unauthenticated` (so the app never confuses a revoked *local* device with a remote refusal).
   - Unknown `remote_id` returns RPC error `not_found`.
   - Local server dials the remote: fetches a fresh 60-second access pass, checks `computer_public_key` byte-for-byte against the stored pin (`PROTOCOL.md` §9.2; mismatch closes `/ws` with `4400 computer_key_mismatch`), opens `wss://<service>/v1/relay/device/:computerId?device_id=<id>` with `Authorization: Bearer <cred>`, and sends HPKE Message 0 (§7.3).
   - Because the remote sends no handshake acknowledgement (§9.3), once Message 0 is sent the local server sends the `auth.login` OK response and enters proxy mode. The client immediately runs `verifySession` (`connect.status` + `devices.list`, identical to `web/src/api/ws.ts` hosted mode) over the proxied socket to learn the **remote** computer's `ServerInfo` (`version`, `api_level`, `min_app_level`) and `Device` entry, and check `versionProblem(remoteServer)`.
2. **Client → Remote:** Each UTF-8 text frame on `/ws` (max `2 MiB`) is inspected for its top-level JSON `method` and `id` only:
   - If `method` is on the non-proxied blocklist (§4.4), the local server answers locally with a JSON-RPC error and forwards nothing.
   - Otherwise, the raw UTF-8 JSON bytes are split into channel pieces (`0x01` MORE / `0x00` LAST, max `1,048,551` B, matching `crates/server/src/connect/remote.rs`), paced at ≤59 frames/10 s, encrypted with HPKE `sender_ctx.seal` (§7.4), and sent over the relay socket.
3. **Remote → Client:** Incoming binary relay frames are verified for strict monotonic `seq`, decrypted with exported `c2d_key`/`c2d_base_nonce` (§7.5), and reassembled from channel pieces up to `64 MiB`.
   - **Batch unpacking:** The remote computer may send a JSON array batch (`[env1, env2, ...]`, `crates/server/src/connect/remote.rs`). The local proxy unpacks any array batch and sends **each envelope as its own `/ws` text frame in order**. This preserves `/ws`'s "one envelope per message" invariant (`plan/05` §3 & §9) so a future TUI never needs batch-parsing code, while `ZeroheadClient` handles single envelopes natively.
4. **Teardown:** Closing the local `/ws` closes the relay channel with `1000`. Revoking the local `DeviceId` (`state.revoked`), removing `remote_id` (`remotes.remove`), or server shutdown closes the proxied `/ws` and relay channel immediately.

### 4.3 Close codes and what the local app sees

The local server maps every pre-socket failure and every relay/remote close to the exact codes already handled by `classifyClose(code, reason)` in `web/src/api/problems.ts`:

| Condition on Connect or remote computer | Close frame local server sends on proxied `/ws` | `Problem.kind` in `web/src/api/problems.ts` | Client retry |
|---|---|---|---|
| Account `session_token` expired / `401` before socket opens | `4900` `unauthenticated` (`SyntheticClose.signedOut`) | `signed_out` (offers in-place Re-sign in) | `never` |
| `4004` or `404 device_not_found` / `403 device_not_registered` | `4004` / `4901` (`SyntheticClose.deviceNotFound`) | `device_removed` | `never` |
| `4003` or `404 computer_not_found` | `4003` / `4902` (`SyntheticClose.computerNotFound`) | `computer_unlinked` | `never` |
| `4401` `device_refused` (or remote RPC `unauthenticated` mid-session) | `4401` `device_refused` | `refused` (shows `zerohead connect allow <device_id>`) | `never` |
| `4401` `unauthorized` (or any other `4401` reason) | `4401` `unauthorized` | `pass_rejected` (2 fast retries → `pass_not_accepted`) | `never` after 3rd |
| Pinned `computer_public_key` mismatch / invalid key | `4400` `computer_key_mismatch` / `invalid_computer_key` | `key_changed` | `never` |
| Remote computer offline or dropped | `4002` `computer_offline` | `computer_offline` | `slow` (`5s`–`60s`) |
| Remote computer reconnected / replaced | `4001` / `4005` `computer_reconnected` | `computer_replaced` | `slow` |
| Relay or remote limits hit | `4008` / `4009` / `4010` | `limit` | `limit` (`15s`–`120s`) |
| Remote event queue lagged | `1000` `events_lagged` | `lagged` | `normal` |
| Remote server stopping / internal error | `1000` `server_stopping` or `1011` | `restarting` | `slow` |
| E2EE decrypt / seq / framing error | `4400` `decryption_failed` / `1002` / `1003` / `1009` | `protocol` | `normal` |
| Network error reaching Connect or dropped relay socket (`1006`) | `4903` `network` (`SyntheticClose.network`, since RFC 6455 forbids sending `1006` on the wire) | `network` | `normal` |
| Connect `5xx` before socket opens | `4904` `service_error` (`SyntheticClose.serviceError`) | `service_error` | `slow` |

When the **local** server itself drops, the local control `/ws` drops too; the app distinguishes "Cannot reach this computer's zerohead server" from a remote problem. On any remote problem screen, a **"Switch back to This computer"** button is always available.

### 4.4 Methods that must never be proxied

| Method / Route | Enforced where | Error returned | Reason |
|---|---|---|---|
| `auth.login` (after binding) | Local proxy | `invalid` ("already logged in") | Matches `ws.rs` and `Session::signed_in`; prevents re-binding mid-connection |
| `connect.account`, `connect.pair_start` | Local proxy **and** remote computer (`pairing.rs`) | `conflict` ("Do this on the computer itself.") | Defense in depth for `PROTOCOL.md` §10.5: a remote session must never mint access or transmit an account password through a proxy |
| `remotes.*` (`list`, `add_by_code`, `add_by_account`, `reauth`, `rename`, `remove`) | Local proxy **and** `ws.rs` (`session.remote == true`) | `conflict` ("Manage remembered computers on the computer itself.") | Manages the local server's `connect-remotes.json`; blocks remote-through-remote chaining and lateral movement |
| `push.public_key`, `push.subscribe`, `push.unsubscribe`, `push.test` | Local proxy | `conflict` ("Notifications for a remote computer are not supported through a local proxy.") | A local browser's push subscription uses the local server's origin and VAPID key, not Connect's VAPID key (`PROTOCOL.md` §8); forwarding it would send unusable keys to the remote |
| HTTP `/api/health`, `/api/pair`, `/mcp` | Never proxied (local Axum router only) | n/a | `/api/pair` pairs local clients; `/mcp` serves local agent runs; `/api/health` is local liveness |

Every other method (`companies.*`, `projects.*`, `agents.*`, `tasks.*`, `runs.*`, `activity.list`, `memory.*`, `costs.*`, `budgets.*`, `usage.*`, `approvals.*`, `connectors.*`, `harness.*`, `events.*`, `devices.list`, `devices.revoke`, `connect.status`, `connect.refuse`, `connect.allow`, `connect.pair_cancel`, `connect.remove_device`) is proxied, matching what the hosted app can already do (`plan/05` §9).

---

## 5. Separation

### Server isolation (`crates/server`)

- **No local storage or engine handle in the proxy:** `connect::proxy` takes only the local WebSocket transport, the outbound `zerohead_link::device::DeviceChannel`, a revocation receiver (`state.revoked`), and a cancellation token. It has **no reference** to `Engine`, `Store` (company DBs), `MemoryRepo`, `ConnectorRuntime`, or `PushTransport`.
- **Zero local persistence of remote data:** Remote responses and events pass straight through memory to the requesting `/ws` socket. Nothing is written to `instance.sqlite`, any `companies/<id>/company.sqlite`, `runs/*.ndjson`, or `memory/`.
- **Spending safety (`AGENTS.md`, `plan/05` §7):**
  - Nothing arriving from a remote computer can publish to `state.engine`, create a local `Wakeup`, modify local `budgets` / `costs` / `usage_windows`, raise a local `spend_fault`, or trigger a local Web Push (`crates/server/src/push.rs` listens only to `state.engine.subscribe()`).
  - Nothing local (scheduler ticks, local approvals, local failures, local pushes) ever sends a request to a remote computer. Only explicit owner actions on a remote-bound `/ws` reach the remote.
- **Host/client independence:** `connect-link.json` (this computer as host) and `connect-remotes.json` (remembered remote computers) share zero keys, zero credentials, and zero sockets. `zerohead disconnect` does not touch `connect-remotes.json`; `remotes.remove` does not touch `connect-link.json`.

### Web app isolation (`web/src/`)

- **Dedicated client + full cache clear on switch:** Switching computers disconnects the previous remote-bound `ZeroheadClient` (closing its proxied `/ws` and Connect relay socket cleanly), runs `queryClient.clear()` (matching `HostedApp.tsx`), mounts the new computer's `ApiProvider` under a React `key` equal to the active computer (`"local"` or `remote_id`), and navigates detail routes (`/tasks/:id`, `/agents/:id`, `/runs/:id`, `/memory/page/*`, `/approvals/:id`, `/connectors/:id`) back to `/`.
- **Per-computer active company preference:** `localStorage` stores `zerohead.active_computer` (`"local"` or `<remote_id>`, an ID only) and namespaces `active_company_id` per computer (`zerohead.active_company_id` for local, `zerohead.active_company_id.<remote_id>` for each remote, removed on `remotes.remove`), so a work `company_id` is never sent to a home server.
- **UI guards when viewing a remote:** `PairDeviceCard` is hidden (matching `hosted` mode in `SettingsPage.tsx`); `NotificationsCard` shows a plain note that notifications for a remote computer are managed directly on that computer or in the hosted app (calling no `push.*` RPC); `data-agents-state` on `<html>` resets until the newly selected computer answers.

---

## 6. Protocol for clients

### 6.1 Methods, types, and events (`crates/core`)

All `remotes.*` methods run only on a **local, unbound** `/ws` connection (`!session.remote`). Every new mutating method is registered in `MUTATING_METHODS` and read method in `READING_METHODS` (`web/src/api/methodKinds.ts`).

| Method | Kind | Params | Result | Notes |
|---|---|---|---|---|
| `remotes.list` | reading | `{}` | `{ remotes: RemoteComputer[], local_name: String, default_service_url: String }` | `local_name` from `ZEROHEAD_COMPUTER_NAME` / `COMPUTERNAME` / `HOSTNAME` / `"This computer"` |
| `remotes.add_by_code` | mutating | `{ code: String, name?: String, service_url?: String }` | `{ remote: RemoteComputer }` | `code` stripped from raw JSON before typed parse (`Zeroizing`); generates fresh `skS`/`pkS`; redeems via `POST /v1/pairing/redeem`; pins `computer.public_key`; saves `0o600` |
| `remotes.add_by_account` | mutating | `{ email?: String, password?: String, name?: String, service_url?: String, computer_id?: String, pending_id?: String }` | `{ remote?: RemoteComputer, computers: RemoteAccountComputer[], pending_id?: String }` | `password` stripped & zeroized; signs in via `POST /api/auth/sign-in/email`. If 1 computer (or `computer_id` given): registers device (`POST /v1/devices`, reusing existing device for same `(service_url, user_id)` if present), pins key, saves, returns `remote: Some(...)`. If >1 computers and no `computer_id`: holds session in memory for 5 min bound to calling `DeviceId`, returns `computers` + `pending_id` for step 2 without re-asking password |
| `remotes.reauth` | mutating | `{ remote_id: RemoteId, password: String }` | `{ remote: RemoteComputer }` | For an `account` remote whose session expired (`4900 signed_out`): signs in to stored `(service_url, email)`, checks `user_id` matches, replaces `session_token` in place (keeps `device_id`, `skS`, and pin) |
| `remotes.rename` | mutating | `{ remote_id: RemoteId, name: String }` | `{ remote: RemoteComputer }` | Updates local display name (1–100 chars, trimmed); offline-safe |
| `remotes.remove` | mutating | `{ remote_id: RemoteId }` | `{}` | Closes active proxied `/ws` sessions for `remote_id`; best-effort `DELETE /v1/devices/me` (pairing code) or `DELETE /v1/devices/:id` + `POST /api/auth/sign-out` (account, if unshared); always deletes from `connect-remotes.json` |
| `auth.login` (extended) | reading | `{ token: String, remote_id?: RemoteId }` | `{ device: Device, server?: ServerInfo, remote?: RemoteBinding }` | Existing local login when `remote_id` is omitted; binds session to remote proxy when set |

**New types (`crates/core/src/connect.rs`, `ids.rs`, `rpc.rs`):**
- `RemoteId(String)` (UUIDv7)
- `RemoteAuthKind`: `pairing_code` | `account`
- `RemoteComputer { id, name, service_url, computer_id, device_id, auth_kind, account_email?, added_at, last_connected_at? }`
- `RemoteAccountComputer { computer_id, name, online, last_seen_at? }`
- `RemoteBinding { id: RemoteId, name: String, connect_device_id: String }`
- `InstallEvent::RemotesChanged { remotes: Vec<RemoteComputer> }` (`"remotes.changed"`), sent to local unbound `/ws` connections only.

### 6.2 `API_LEVEL` 7 and older computers

- Bump `API_LEVEL` in `crates/core/src/connect.rs` from `6` to **`7`** (`MIN_APP_LEVEL` stays `1`).
- Add `REMOTES_API_LEVEL = 7` and `hasRemotes(server)` in `web/src/api/serverInfo.ts`.
- **Older local server (`api_level < 7`):** The app hides the computer switcher and Settings → Other computers, never calls `remotes.*`, and never sends `remote_id` on `auth.login`.
- **Older remote computer (`api_level` 1–6):** Works with **zero changes** on the remote computer. The remote sees a standard Connect device; once proxied, `ZeroheadClient` reads the remote's own `ServerInfo` from `connect.status` and applies existing feature gates (`SEEN_MARK_API_LEVEL` = 2 through `ONBOARD_API_LEVEL` = 6) cleanly.

### 6.3 The app's computer switcher (`DESIGN.md`)

- **Invisible until used:** When `remotes` is empty (or `hosted` mode, or local `api_level < 7`), the sidebar is completely unchanged. The owner adds their first other computer in **Settings → Other computers**.
- **Where it sits:** When ≥1 remote is remembered, a single quiet row sits in the sidebar right under the `zerohead` brand row and above `CompanySwitcher` (`web/src/components/AppShell.tsx`):
  - Flat `32px` control (`7px` corners, `var(--text-secondary)` on `transparent`, `var(--hover)` on hover, `13px` Figtree), Lucide `Monitor` icon (`15px`, `var(--text-muted)`), active computer name (`"This computer"` or the remote's display name), and `ChevronsUpDown`.
  - **Quiet, never coloured:** No green/red status dots, no amber accent, no shadows, no gradients (`DESIGN.md`, "The one-colour rule", "No red and no green", "Elevation & Depth").
- **Menu:** Radix `DropdownMenu` (flat stone, `1px solid var(--line)`): `This computer`, each remembered remote (name + muted subtitle `"Paired"` or `account_email`, checkmark on current), hairline divider, `Add a computer…` (sheet with two tabs: **Enter a code** [default] and **Sign in to account** [only when `window.isSecureContext`]), and `Manage computers` (links to Settings → Other computers).
- **Phone (`< 600px`):** Keeps the top agent strip untouched; the computer switcher sits inside the **More** menu (touch targets ≥ 44 px, `PRODUCT.md`).

### 6.4 How a future terminal client (TUI) uses the same methods

1. Connects to `ws://127.0.0.1:<port>/ws` using a local paired token (`zerohead pair`) as its **control socket** (`auth.login { token }`) to call `remotes.list`, `remotes.add_by_code`, `remotes.add_by_account`, `remotes.reauth`, `remotes.rename`, `remotes.remove`, and subscribe to `remotes.changed`.
2. To switch to remote `<id>`, opens a second `/ws` socket to the local server and sends `auth.login { token, remote_id: "<id>" }`, then runs the exact same RPCs (`connect.status`, `companies.list`, `events.subscribe`, …).
3. The TUI needs **no HPKE, no Connect HTTP client, no Connect credentials, and no batch unpacking** (the proxy unpacks batches to one JSON envelope per `/ws` frame). If the remote drops, the TUI reads the exact close code (`4002`, `4401`, `4900`, …) while its control socket stays up.

---

## 7. Threat model

Additions to `connect/PROTOCOL.md` §7.7 ("Threat Model: What This Design Does and Does Not Protect Against") and §10.5:

### 7.1 What this design changes vs. a browser device

- **Extractable `skS` alongside the credential on disk:** A browser keeps `skS` as a non-extractable WebCrypto key in IndexedDB (`PROTOCOL.md` §7.1, §10.5), separate from cookies. Here, `skS` and the credential (`zhd_...` or `session_token`) live together in `<data dir>/connect-remotes.json` (`0o600`). **Any process running as the same OS user — including an unsandboxed local AI agent with shell access** (`claude_code` default `bypassPermissions`, `cursor --force`, `process`, etc.; cf. `plan/05` §4 note on `vapid_private_b64`) **can read `connect-remotes.json`.**
- **Account session token at rest (account sign-in only):** Unlike a host (`connect-link.json`, which discards its account session after linking, §3.2 step 6), an `account`-authenticated remote keeps its Better Auth `session_token` in `connect-remotes.json` so it can mint 60-second access passes. **Pairing by code avoids this entirely**, holding only a single-computer `zhd_...`.
- **E2EE terminates at the local server:** Encryption runs **local zerohead server ↔ remote zerohead server** (still opaque to the Connect relay and network). The last hop (`local server ↔ local browser/TUI`) is loopback `/ws`, protected by OS loopback isolation and `Host`/`Origin` middleware (`crates/server/src/lib.rs`). Any locally paired device can reach all remembered remotes.
- **No direct relay-to-relay chaining, but indirect OS-user pivot still exists:** An inbound Connect session (`session.remote == true`) is blocked from calling `remotes.*` and `auth.login { remote_id }`. However, because any paired device on Computer A can already create a `process` agent that runs commands as Computer A's OS user (`plan/05` §5, "Harnesses"), full compromise of Computer A's control plane lets an attacker read Computer A's `connect-remotes.json` on disk.

### 7.2 Blast radius: Work ↔ Home

| What was stolen on Work | What the attacker gets on Home |
|---|---|
| Only `zhd_...` (without `skS`) | Can call Connect HTTP endpoints for that device (`access-pass`, `pairing/session`, `DELETE /v1/devices/me`), **cannot** open an E2EE session to Home (HPKE `mode_auth` requires `skS`, §7.7) |
| `connect-remotes.json` for a **code-paired** Home (`zhd_...` + `skS`) | **Full owner-level control-plane access to Home** (read Home companies/memory/tasks, approve approvals, start runs, create a `process` agent as Home's OS user), except `connect.account`, `connect.pair_start`, and `remotes.*` over the relay. **No** access to Home's Personal Connect account; **cannot** decrypt past recorded relay sessions (fresh ephemeral `skE` per session, §7.7) |
| `connect-remotes.json` for an **account-signed-in** Home (`session_token` + `skS`) | Everything above **plus** full control of the Personal Connect account while the session is valid (list/rename/unlink computers, delete devices, register a new attacker device with a fresh key pair) |
| Only Work's `connect-link.json` (`skR`, `zhc_...`) | **Nothing** on Home (host keys and client keys are separate) |

The reverse (compromise on Home → impact on Work) is **symmetric** if Home remembers Work. Adding both directions creates a bidirectional trust edge between the two OS user accounts.

### 7.3 Revocation from either side

- **From the target computer (e.g., Home revoking a lost/compromised Work computer):**
  1. Settings → Remote access → **Refuse** (`connect.refuse`) or **Remove** (`connect.remove_device`), or CLI `zerohead connect refuse <work_device_id>`. Home immediately drops Work's live relay sessions with `4401 device_refused` and rejects all future `OPEN` frames locally before Message 0 (`crates/server/src/connect/mod.rs`), even if Connect is unreachable.
  2. For a **code-paired** remote, **Remove** also calls `DELETE /v1/computers/me/devices/:id`, deleting the device and `zhd_...` credential at Connect (`4004 device_removed`).
  3. For an **account-signed-in** remote, refusing on Home stops Work's `device_id`, and the owner must also delete Work's device from the account (`DELETE /v1/devices/:id` in the hosted app) and invalidate the stolen `session_token` so it cannot register a new device. *(Gap noted in §8 / "For the owner": `connect/` has no UI for "sign out all sessions" or password change yet; whether Better Auth's built-in revocation route works as-is should be verified by a test in `connect/test/`.)*
  4. Full cut-off: `zerohead disconnect` on Home (`DELETE /v1/computers/me`) unlinks Home (`4003 computer_unlinked`) and cascades deletion of all code-paired devices (`0003_pairing.sql`).
- **From the client computer (e.g., Work removing Home):**
  - Settings → Other computers → **Remove** (`remotes.remove`): immediately closes active proxied `/ws` sessions, best-effort calls `DELETE /v1/devices/me` (code) or `DELETE /v1/devices/:id` + `POST /api/auth/sign-out` (account, if unshared), and deletes the entry (including `skS` and credential) from `connect-remotes.json`.
- **From a third device (e.g., phone via hosted app):**
  - Account device: `DELETE /v1/devices/:id` closes live sockets with `4004`.
  - Code-paired device: open the target computer in the hosted app → Settings → Remote access → **Refuse** or **Remove** (`connect.refuse` / `connect.remove_device` are permitted over the relay, `crates/server/src/connect/pairing.rs`).

---

## 8. Build plan

Each milestone is one commit with its own tests, keeping `crates/server/tests/e2e.rs` green. Every test uses the loopback `FakeService` from `zerohead_link::testing` and real local `zerohead-server` instances on temporary `--home` directories and free ports — nothing contacts a real Connect service or starts a real agent CLI.

| Milestone | Scope | Crates & files | Proving tests |
|---|---|---|---|
| **M1 (this commit)** | Written design | `plan/08-host-and-client.md` | Design review |
| **M2: Rust device client & `FakeService` relay** | Production `DeviceKeys`, `DeviceChannel` (`SetupAuthS`, Message 0, D→C/C→D AEAD, strict `seq`, pin check, 59-frame/10 s pacer) in `crates/link`; device HTTP helpers (`redeem_pairing_code`, `list_computers`, `register_device`, `delete_device`, `delete_paired_device_self`, `fetch_access_pass`); extend `FakeService` with multi-account/multi-computer support, device HTTP routes, and real `/v1/relay/device/{id}` WS bridge | `crates/link/src/{device.rs, http.rs, lib.rs, testing.rs}`, `crates/link/tests/device.rs` | Byte-for-byte interop against `connect/protocol/vectors/{session-roundtrip,device-session}.json`; pin mismatch (`4400 computer_key_mismatch`); seq replay/reorder wipe; `FakeService` end-to-end round-trip for both pairing-code and account auth; `plan_limit_exceeded` & `too_many_paired_devices`; close codes `4002`/`4003`/`4004`/`4401` |
| **M3: Protocol types (`API_LEVEL = 7`) & `0o600` store** | Bump `API_LEVEL` to `7`; add `RemoteId`, `RemoteAuthKind`, `RemoteComputer`, `RemoteAccountComputer`, `RemoteBinding`, `InstallEvent::RemotesChanged`, `AuthLoginParams.remote_id`, `AuthLoginResult.remote`, `remotes.*` RPC structs; regenerate `web/src/api/generated/`; add `connect-remotes.json` store (`0o600`, atomic write, permission tightening, redacted `Debug`, `Zeroize`) | `crates/core/src/{ids.rs, connect.rs, rpc.rs, lib.rs}`, `crates/server/src/connect/{remotes_store.rs, mod.rs}`, `web/src/api/generated/*`, `web/src/api/{methodKinds.ts, serverInfo.ts}` | `cargo test -p zerohead-core` (ts-rs & JSON round-trips); `remotes_store` `0o600` creation, permission-tightening, secret redaction; `pnpm --dir web test` (`methodKinds.test.ts`) |
| **M4: Local server `remotes.*` handlers** | Implement `remotes.list`, `add_by_code`, `add_by_account` (1-computer direct + 5-min in-memory `pending_id` for multi-computer), `reauth`, `rename`, `remove`, and `remotes.changed` broadcast; refuse all `remotes.*` when `session.remote == true` | `crates/server/src/connect/{remotes.rs, mod.rs}`, `crates/server/src/{ws.rs, lib.rs}`, `crates/server/tests/remotes.rs` | Two local servers + `FakeService`: add by code, add by account (1 & 2 computers), reauth, rename, remove (verifying Connect delete & slot freed); `session.remote == true` refused; password/code absent from responses, events, and errors; `plan_limit_exceeded` & `too_many_paired_devices` |
| **M5: Local server `/ws` proxy** | Extend `auth.login` with `remote_id`; implement `connect::proxy` (piece framing, batch unpacking to one envelope per `/ws` frame, non-proxied blocklist, close-code mapping incl. `1006` → `4903`, local-revocation & remote-removal teardown) | `crates/server/src/connect/{proxy.rs, mod.rs}`, `crates/server/src/ws.rs`, `crates/server/tests/remotes_proxy.rs` | Two local servers (Work on Account 1, Home on Account 2) both linked to `FakeService` and paired to each other: full task + `zerohead-fake-agent` run on Home driven via Work's `/ws` with streamed `run.event` unpacked from batches; **separation test** asserting Work's DB/wakeups/costs/pushes stay empty; **blocklist test** (`auth.login`, `connect.account`, `connect.pair_start`, `remotes.*`, `push.*` blocked locally); every close code (`4002`, `4003`, `4004`, `4005`, `4400`, `4401`, `4900`) and local device revocation |
| **M6: Web app switcher, settings & remote-proxy client** | Extend `ZeroheadClient` (`remoteId`, `verifySession`, `maxInFlight: 16`, `classifyClose`); local control client + active computer switching (`queryClient.clear()`, per-computer `active_company_id`, detail-route reset); quiet `ComputerSwitcher` (hidden at 0 remotes or `api_level < 7`), `AddComputerSheet`, `OtherComputersCard`, `RemoteProblemView` with "Switch back to This computer"; hide `PairDeviceCard` and disable `NotificationsCard` on remote; update `AGENTS.md`, `plan/05`, `plan/06`, `connect/PROTOCOL.md` §7.7 | `web/src/api/{ws.ts, provider.tsx, storage.ts, hooks.ts}`, `web/src/components/{ComputerSwitcher.tsx, AddComputerSheet.tsx, OtherComputersCard.tsx, AppShell.tsx, MoreMenu.tsx, NotificationsCard.tsx}`, `web/src/pages/SettingsPage.tsx`, `web/src/App.tsx`, `web/src/styles/shell.css`, docs | `pnpm --dir web typecheck && pnpm --dir web test` (0-remote hidden, `API_LEVEL < 7` gated, cache cleared & company isolated on switch, every close code, password cleared, `PairDeviceCard`/`NotificationsCard` guarded); `pnpm --dir web build && pnpm --dir web build:hosted` (no HPKE in `web/dist`, CSP clean) |
| **M7 (optional): `connect/` hardening & session tests** | Tighten `fromBrowser()` in `connect/src/app.ts` to match `PROTOCOL.md` §10.2 (`Referer`, `Sec-Fetch-Mode/Dest`, `zh_device` cookie); add tests for Better Auth `bearer()` session expiry/refresh and session revocation | `connect/src/app.ts`, `connect/test/pairing.test.ts` | `pnpm --dir connect typecheck && pnpm --dir connect test` |

---

## For the owner

1. **Custom `service_url` when adding a remote:** This design lets `remotes.add_by_code` and `remotes.add_by_account` take an optional `https://` `service_url` (defaulting to `ZEROHEAD_CONNECT_URL`), so a work environment with its own Connect service can be added alongside `connect.zerohead.app`. If you want the stricter `connect.account` rule (never let a request choose where a password is sent), we can lock both to `ZEROHEAD_CONNECT_URL` only.
2. **Account sign-in vs. pairing code only in v1:** Both work without changing `connect/`, and pairing code is the default (non-expiring, zero `max_devices` usage, smallest blast radius if an unsandboxed agent reads `connect-remotes.json`). If you want to ship pairing-code-only first and defer `remotes.add_by_account` / `remotes.reauth`, M2–M6 get even smaller.
3. **OS keychain vs. `0o600` file for `connect-remotes.json`:** Matching `connect-link.json` (`0o600` file on Unix, profile ACL on Windows) avoids native keychain dependencies, with the caveat in §7.1 that unsandboxed same-user agent processes can read it. Decide whether to accept that (matching `connect-link.json` and `vapid_private_b64`) or add OS keychain storage later.
4. **Revoking a stolen account `session_token`:** If you use account sign-in (not just pairing codes), we should verify Better Auth's session-revocation / password-change routes and expose "Sign out all devices" in the hosted app so a lost laptop's stored `session_token` can be killed from another device.
5. **Remote notifications in the local app:** This design blocks `push.*` over the local proxy (use the hosted app for remote push). Say if you later want notifications from remembered computers inside the local app itself, which would need a separate design.
