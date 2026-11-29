# zerohead Connect (`connect/`)

The hosted **zerohead Connect** service: accounts (Better Auth on Cloudflare D1), offline-verifiable ES256 access passes (JWKS), an end-to-end encrypted WebSocket relay (Cloudflare Durable Objects with WebSocket hibernation), and an RFC 8291/8292 Web Push relay.

See [PROTOCOL.md](./PROTOCOL.md) for the full wire specification (HTTP routes, RFC 8628 device-code flow, WebSocket binary framing, access-pass verification, HPKE E2EE, and Web Push).

---

## Requirements

- Node.js 22+ (tested on Node 24)
- `pnpm` 10+

---

## Local Development

1. **Install dependencies:**
   ```bash
   cd connect
   pnpm install
   ```

2. **Generate local secrets (`.dev.vars`, git-ignored):**
   ```bash
   pnpm run generate:dev-vars
   ```
   Or copy `.dev.vars.example` to `.dev.vars` and fill in your own local values. Never commit `.dev.vars`.

3. **Apply D1 migrations locally:**
   ```bash
   pnpm run db:migrate:local
   ```

4. **Start the local Worker + D1 + Durable Objects server:**
   ```bash
   pnpm run dev
   ```
   The service listens on `http://127.0.0.1:8787`. Visit `/health`, `/.well-known/jwks.json`, `/v1/push/vapid-public-key`, or `/device`.

---

## Running Tests and Checks

All tests run locally inside the Cloudflare Workers runtime (`workerd` via `@cloudflare/vitest-plugin`). Nothing leaves the machine; ephemeral keys are generated at test startup and push delivery uses an injectable `fetch`.

```bash
cd connect
pnpm run typecheck
pnpm test
```

### Regenerating HPKE Test Vectors

Committed vectors live in `protocol/vectors/`:
- `protocol/vectors/key-generation.json`
- `protocol/vectors/session-roundtrip.json`

To regenerate them (not normally needed unless changing the E2EE spec):
```bash
pnpm run generate:vectors
```

---

## End-to-end interop

```bash
pnpm --dir connect interop
```

Local only. Not part of CI. The command starts the real Worker on a loopback port with a fresh local database, creates an account through the real sign-up path, links a computer with the real `zerohead-link` client, and opens a session with `connect/device`. It checks that the relay only carries ciphertext, a tampered frame closes `4400`, a replayed handshake and a bad access pass close `4401` without the computer asking the service (an unknown signing key may refresh `/.well-known/jwks.json` once), a removed device is refused, the free plan rejects a second computer and a second device with `plan_limit_exceeded`, a second connection for the same computer replaces the first and that client stops, and a push reaches a local stand-in encrypted so the service never sees the text.

This proves those checks on this machine. It does not prove a deployment. There is no Cloudflare account, no real email, and no real push service. `PUSH_ALLOW_LOOPBACK=1` is set only inside this run so the stand-in can use `http://127.0.0.1` with an explicit port.

## Deploying to Cloudflare (Owner Steps)

Do not run these steps during automated/local test runs. When ready to deploy to production:

1. **Authenticate Wrangler:**
   ```bash
   pnpm exec wrangler login
   ```

2. **Create the production D1 database:**
   ```bash
   pnpm exec wrangler d1 create zerohead-connect
   ```
   Copy the returned `database_id` into `connect/wrangler.jsonc` under `d1_databases[0].database_id`.

3. **Apply D1 migrations remotely:**
   ```bash
   pnpm exec wrangler d1 migrations apply zerohead-connect --remote
   ```

4. **Pick your domain and configure `BETTER_AUTH_URL` and `VAPID_SUBJECT`:**
   - Update `vars.BETTER_AUTH_URL` in `wrangler.jsonc` to your production HTTPS origin (e.g., `https://connect.<your-domain>`), with no trailing slash.
   - Update `vars.VAPID_SUBJECT` to your contact URI (e.g., `mailto:ops@<your-domain>`).
   - Add a `routes` entry (custom domain) in `wrangler.jsonc` or bind the custom domain in the Cloudflare dashboard.

5. **Generate and upload production secrets:**
   Generate strong production values locally (e.g. using `pnpm run generate:dev-vars` into a temporary file, or `openssl` / WebCrypto) and upload each secret via Wrangler (never commit them):
   ```bash
   pnpm exec wrangler secret put BETTER_AUTH_SECRET
   pnpm exec wrangler secret put ACCESS_PASS_PRIVATE_KEY_JWK
   pnpm exec wrangler secret put VAPID_PRIVATE_KEY_JWK
   ```
   - To rotate the access-pass signing key without invalidating existing passes, set `ACCESS_PASS_EXTRA_PUBLIC_JWKS` to a JSON array containing the previous public JWK(s) before rotating `ACCESS_PASS_PRIVATE_KEY_JWK`.

6. **Deploy the Worker:**
   ```bash
   pnpm exec wrangler deploy
   ```

7. **Verify post-deploy:**
   - `GET https://connect.<your-domain>/health` -> `{"ok":true,"service":"zerohead-connect"}`
   - `GET https://connect.<your-domain>/.well-known/jwks.json` -> verify public key only (no `"d"` field)
   - `GET https://connect.<your-domain>/v1/push/vapid-public-key` -> verify 87-char base64url VAPID public key
