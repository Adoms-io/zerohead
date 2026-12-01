import { env } from "cloudflare:workers";
import { beforeEach, describe, expect, it } from "vitest";
import { sha256Hex } from "../src/crypto/encoding.js";
import { verifyAccessPassOffline } from "../src/crypto/access-pass.js";
import type { JwksDocument } from "../src/crypto/access-pass.js";
import {
  formatPairingCode,
  generatePairingCode,
  normalizePairingCode,
  PAIRING_ALPHABET,
  PAIRING_CODE_LENGTH,
} from "../src/db/pairing.js";
import { apiFetch, BASE_URL, connectTestWebSocket, generateP256PublicKey, signUpUser } from "./helpers.js";

let addressCounter = 0;
/** Every call gets an address of its own, so no test is slowed down by another's wrong guesses. */
function freshAddress(): string {
  addressCounter += 1;
  return `203.0.113.${(addressCounter % 250) + 1}-${crypto.randomUUID()}`;
}

interface Setup {
  owner: Awaited<ReturnType<typeof signUpUser>>;
  computer: { id: string; public_key: string };
  credential: string;
}

async function linkedComputer(): Promise<Setup> {
  const owner = await signUpUser(`pair-${crypto.randomUUID()}@example.com`);
  const key = await generateP256PublicKey();
  const res = await apiFetch("/v1/computers", {
    method: "POST",
    headers: { "Content-Type": "application/json", Cookie: owner.cookie },
    body: JSON.stringify({ name: "Desk", public_key: key.base64url }),
  });
  const body = (await res.json()) as { computer: Setup["computer"]; credential: string };
  return { owner, computer: body.computer, credential: body.credential };
}

async function newCode(setup: Setup): Promise<{ id: string; code: string; expires_at: number }> {
  const res = await apiFetch("/v1/computers/me/pairing-codes", {
    method: "POST",
    headers: { Authorization: `Bearer ${setup.credential}` },
  });
  expect(res.status).toBe(201);
  return ((await res.json()) as { pairing: { id: string; code: string; expires_at: number } }).pairing;
}

async function redeem(
  code: string,
  options: { address?: string; name?: string; publicKey?: string; headers?: Record<string, string> } = {},
): Promise<Response> {
  const key = options.publicKey ?? (await generateP256PublicKey()).base64url;
  return apiFetch("/v1/pairing/redeem", {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      "CF-Connecting-IP": options.address ?? freshAddress(),
      ...options.headers,
    },
    body: JSON.stringify({ code, name: options.name ?? "Chrome on Mac", public_key: key }),
  });
}

interface Redeemed {
  device: { id: string; name: string; computer_id: string; public_key_hash: string };
  computer: { id: string; name: string };
  credential: string;
}

async function pair(setup: Setup): Promise<Redeemed> {
  const { code } = await newCode(setup);
  const res = await redeem(code);
  expect(res.status).toBe(201);
  return (await res.json()) as Redeemed;
}

function bearer(token: string, extra: Record<string, string> = {}): Record<string, string> {
  return { Authorization: `Bearer ${token}`, "Content-Type": "application/json", ...extra };
}

describe("the pairing code", () => {
  it("is ten characters from an alphabet with no look-alikes, and is read back the way it was typed", () => {
    expect(PAIRING_ALPHABET).toHaveLength(31);
    for (const confusable of "01ILO") expect(PAIRING_ALPHABET).not.toContain(confusable);
    const seen = new Set<string>();
    for (let i = 0; i < 200; i += 1) {
      const code = generatePairingCode();
      expect(code).toHaveLength(PAIRING_CODE_LENGTH);
      for (const character of code) expect(PAIRING_ALPHABET).toContain(character);
      expect(normalizePairingCode(formatPairingCode(code))).toBe(code);
      expect(normalizePairingCode(` ${formatPairingCode(code).toLowerCase()} `)).toBe(code);
      seen.add(code);
    }
    expect(seen.size).toBe(200);
    expect(normalizePairingCode("ABCDE-FGHJ")).toBeNull();
    expect(normalizePairingCode("ABCDE-FGHJ0")).toBeNull();
    expect(normalizePairingCode(12345)).toBeNull();
  });
});

describe("pairing a device by code", () => {
  it("makes a device of that computer alone, whose credential gets a pass the computer would accept", async () => {
    const setup = await linkedComputer();
    const pairing = await newCode(setup);
    expect(pairing.code).toMatch(/^[A-Z2-9]{5}-[A-Z2-9]{5}$/);
    expect(pairing.expires_at - Date.now()).toBeGreaterThan(9 * 60_000);
    expect(pairing.expires_at - Date.now()).toBeLessThanOrEqual(10 * 60_000);

    const waiting = await apiFetch(`/v1/computers/me/pairing-codes/${pairing.id}`, {
      headers: bearer(setup.credential),
    });
    expect(((await waiting.json()) as { pairing: { status: string } }).pairing.status).toBe("pending");

    const deviceKey = await generateP256PublicKey();
    const res = await redeem(pairing.code, { publicKey: deviceKey.base64url, name: "Chrome on Mac" });
    expect(res.status).toBe(201);
    const paired = (await res.json()) as Redeemed;
    expect(paired.credential).toMatch(/^zhd_[A-Za-z0-9_-]{43}$/);
    expect(paired.device).toMatchObject({
      name: "Chrome on Mac",
      computer_id: setup.computer.id,
      public_key_hash: deviceKey.hash,
    });
    expect(paired.computer.id).toBe(setup.computer.id);

    // The computer sees who paired.
    const done = await apiFetch(`/v1/computers/me/pairing-codes/${pairing.id}`, {
      headers: bearer(setup.credential),
    });
    const status = ((await done.json()) as {
      pairing: { status: string; device: { id: string; name: string } };
    }).pairing;
    expect(status.status).toBe("redeemed");
    expect(status.device).toEqual({ id: paired.device.id, name: "Chrome on Mac" });

    // The device knows who it is, with no account.
    const session = await apiFetch("/v1/pairing/session", { headers: bearer(paired.credential) });
    const me = (await session.json()) as { paired: { device: { id: string }; computer: { id: string } } };
    expect(me.paired.device.id).toBe(paired.device.id);
    expect(me.paired.computer.id).toBe(setup.computer.id);
    const nobody = await apiFetch("/v1/pairing/session");
    expect(await nobody.json()).toEqual({ paired: null });

    // Its pass is the same pass an account device gets, for the same account and computer.
    const passRes = await apiFetch(`/v1/computers/${setup.computer.id}/access-pass`, {
      method: "POST",
      headers: bearer(paired.credential),
      body: JSON.stringify({ device_id: paired.device.id }),
    });
    expect(passRes.status).toBe(200);
    const pass = (await passRes.json()) as { token: string; computer_public_key: string };
    expect(pass.computer_public_key).toBe(setup.computer.public_key);
    const jwks = (await (await apiFetch("/.well-known/jwks.json")).json()) as JwksDocument;
    const claims = await verifyAccessPassOffline(pass.token, jwks, {
      expectedIssuer: BASE_URL,
      expectedComputerId: setup.computer.id,
      expectedUserId: setup.owner.user.id,
      expectedDeviceId: paired.device.id,
      expectedDevicePubHash: deviceKey.hash,
    });
    expect(claims.device_id).toBe(paired.device.id);

    // The computer's list of names has it; it is not one of the account's own devices.
    const names = await apiFetch("/v1/computers/me/devices", { headers: bearer(setup.credential) });
    expect(((await names.json()) as { devices: Array<{ id: string }> }).devices.map((d) => d.id)).toContain(
      paired.device.id,
    );
    const own = await apiFetch("/v1/devices", { headers: { Cookie: setup.owner.cookie } });
    expect(((await own.json()) as { devices: unknown[] }).devices).toEqual([]);
    const account = await apiFetch("/v1/me", { headers: { Cookie: setup.owner.cookie } });
    expect(((await account.json()) as { usage: { devices: number } }).usage.devices).toBe(0);
  });

  it("works once: the second try with the same code, and the first code after a new one, are refused", async () => {
    const setup = await linkedComputer();
    const first = await newCode(setup);
    expect((await redeem(first.code)).status).toBe(201);
    const again = await redeem(first.code);
    expect(again.status).toBe(400);
    expect(((await again.json()) as { error: { code: string } }).error.code).toBe("invalid_pairing_code");

    const older = await newCode(setup);
    const newer = await newCode(setup);
    expect((await redeem(older.code)).status).toBe(400);
    expect((await redeem(newer.code)).status).toBe(201);
    const cancelled = await newCode(setup);
    const cancel = await apiFetch(`/v1/computers/me/pairing-codes/${cancelled.id}`, {
      method: "DELETE",
      headers: bearer(setup.credential),
    });
    expect(await cancel.json()).toEqual({ cancelled: true });
    expect((await redeem(cancelled.code)).status).toBe(400);
  });

  it("is won by one of two requests that use a code at the same time", async () => {
    const setup = await linkedComputer();
    const { code } = await newCode(setup);
    const results = await Promise.all([redeem(code), redeem(code), redeem(code)]);
    expect(results.map((r) => r.status).sort()).toEqual([201, 400, 400]);
  });

  it("answers a wrong, a used, an expired and a malformed code in the same words", async () => {
    const setup = await linkedComputer();
    const used = await newCode(setup);
    expect((await redeem(used.code)).status).toBe(201);
    const expired = await newCode(setup);
    await env.DB.prepare(`UPDATE pairing_codes SET expires_at = ? WHERE id = ?`)
      .bind(Date.now() - 1000, expired.id)
      .run();
    const bodies = await Promise.all(
      [used.code, expired.code, "ABCDE-FGHJK", "nope", "0000000000"].map(async (code) => {
        const res = await redeem(code);
        expect(res.status).toBe(400);
        return res.json();
      }),
    );
    for (const body of bodies) expect(body).toEqual(bodies[0]);
    expect((bodies[0] as { error: { code: string } }).error.code).toBe("invalid_pairing_code");
    const status = await apiFetch(`/v1/computers/me/pairing-codes/${expired.id}`, {
      headers: bearer(setup.credential),
    });
    expect(((await status.json()) as { pairing: { status: string } }).pairing.status).toBe("expired");
  });

  it("does not check the code before the device's own part, so a bad key says nothing about the code", async () => {
    const setup = await linkedComputer();
    const { code } = await newCode(setup);
    const bad = await redeem(code, { publicKey: "not-a-key" });
    expect(bad.status).toBe(400);
    expect(((await bad.json()) as { error: { code: string } }).error.code).toBe("invalid_public_key");
    // The code was not used up by that.
    expect((await redeem(code)).status).toBe(201);
  });

  it("stores only hashes: not the code and not the credential", async () => {
    const setup = await linkedComputer();
    const { code } = await newCode(setup);
    const paired = (await (await redeem(code)).json()) as Redeemed;
    const raw = normalizePairingCode(code)!;
    const rows = await env.DB.prepare(`SELECT * FROM pairing_codes`).all();
    const devices = await env.DB.prepare(`SELECT * FROM devices WHERE id = ?`).bind(paired.device.id).all();
    const dump = JSON.stringify([rows.results, devices.results]);
    expect(dump).not.toContain(raw);
    expect(dump).not.toContain(code);
    expect(dump).not.toContain(paired.credential);
    const device = devices.results[0] as { credential_hash: string };
    expect(device.credential_hash).toBe(await sha256Hex(paired.credential));
    // Not the bare hash of the code either: it is keyed.
    expect(dump).not.toContain(await sha256Hex(raw));
  });

  it("stops a guesser: wrong codes are limited per address, and a right code from that address waits too", async () => {
    const setup = await linkedComputer();
    const { code } = await newCode(setup);
    const guesser = freshAddress();
    for (let i = 0; i < 10; i += 1) {
      expect((await redeem("ABCDE-FGHJK", { address: guesser })).status).toBe(400);
    }
    const blocked = await redeem("ABCDE-FGHJK", { address: guesser });
    expect(blocked.status).toBe(429);
    expect(Number(blocked.headers.get("Retry-After"))).toBeGreaterThan(0);
    const body = (await blocked.json()) as { error: { code: string } };
    expect(body.error.code).toBe("rate_limited");
    // Even the right code is not tried from there, and is not used up by the attempt.
    expect((await redeem(code, { address: guesser })).status).toBe(429);
    expect((await redeem(code)).status).toBe(201);
  });

  it("stops many addresses together once the whole service has been guessed at too often", async () => {
    await linkedComputer();
    // The test service allows 40 wrong tries in a window across every address.
    const before = await env.DB.prepare(`SELECT count FROM pairing_attempts WHERE bucket = 'all'`).first<{
      count: number;
    }>();
    const used = before?.count ?? 0;
    let last = 400;
    for (let i = 0; i < 41 - used && last === 400; i += 1) {
      last = (await redeem("ABCDE-FGHJK")).status;
    }
    const next = await redeem("ABCDE-FGHJK");
    expect(next.status).toBe(429);
    // Clear the counter, so the tests after this one are not held up.
    await env.DB.prepare(`DELETE FROM pairing_attempts`).run();
  });

  it("limits how many devices one computer can have", async () => {
    const setup = await linkedComputer();
    for (let i = 0; i < 3; i += 1) await pair(setup);
    const fourth = await apiFetch("/v1/computers/me/pairing-codes", {
      method: "POST",
      headers: bearer(setup.credential),
    });
    expect(fourth.status).toBe(403);
    expect(((await fourth.json()) as { error: { code: string } }).error.code).toBe("too_many_paired_devices");
  });

  it("takes a code back when the computer is full, and counts no paired device against the plan", async () => {
    const setup = await linkedComputer();
    const { code } = await newCode(setup);
    // Three devices got in through other codes before this one was used.
    for (let i = 0; i < 3; i += 1) {
      await env.DB.prepare(
        `INSERT INTO devices (id, user_id, name, public_key, public_key_hash, computer_id, credential_hash, created_at, updated_at)
         VALUES (?, ?, 'x', 'k', ?, ?, ?, 1, 1)`,
      )
        .bind(crypto.randomUUID(), setup.owner.user.id, crypto.randomUUID(), setup.computer.id, crypto.randomUUID())
        .run();
    }
    const full = await redeem(code);
    expect(full.status).toBe(403);
    expect(((await full.json()) as { error: { code: string } }).error.code).toBe("too_many_paired_devices");
    await env.DB.prepare(`DELETE FROM devices WHERE computer_id = ?`).bind(setup.computer.id).run();
    expect((await redeem(code)).status).toBe(201);

    // The free plan has room for one account device, whatever is paired.
    const key = await generateP256PublicKey();
    const own = await apiFetch("/v1/devices", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: setup.owner.cookie },
      body: JSON.stringify({ name: "Phone", public_key: key.base64url }),
    });
    expect(own.status).toBe(201);
  });
});

describe("what a paired device can reach", () => {
  it("is its own computer, and never the account or another computer", async () => {
    const setup = await linkedComputer();
    const paired = await pair(setup);
    const headers = bearer(paired.credential);

    // The account: every account route turns it away.
    for (const [method, path, body] of [
      ["GET", "/v1/me"],
      ["GET", "/v1/computers"],
      ["GET", "/v1/devices"],
      ["POST", "/v1/devices", { name: "x", public_key: (await generateP256PublicKey()).base64url }],
      ["POST", "/v1/computers", { name: "x", public_key: (await generateP256PublicKey()).base64url }],
      ["GET", `/v1/computers/${setup.computer.id}/status`],
      ["PATCH", `/v1/computers/${setup.computer.id}`, { name: "x" }],
      ["DELETE", `/v1/computers/${setup.computer.id}`],
      ["DELETE", `/v1/devices/${paired.device.id}`],
      ["GET", "/api/auth/get-session"],
    ] as Array<[string, string, unknown?]>) {
      const res = await apiFetch(path, {
        method,
        headers,
        ...(body ? { body: JSON.stringify(body) } : {}),
      });
      if (path === "/api/auth/get-session") {
        expect(await res.json()).toBeNull();
      } else {
        expect(res.status, `${method} ${path}`).toBe(401);
      }
    }
    // The computer's own routes too.
    for (const [method, path] of [
      ["POST", "/v1/computers/me/pairing-codes"],
      ["GET", "/v1/computers/me"],
      ["GET", "/v1/computers/me/devices"],
      ["DELETE", "/v1/computers/me"],
      ["POST", "/v1/push/send"],
    ]) {
      const res = await apiFetch(path!, { method, headers, body: method === "POST" ? "{}" : undefined });
      expect(res.status, `${method} ${path}`).toBe(401);
    }

    // Another computer of the same account: its pass is refused.
    const second = crypto.randomUUID();
    const secondKey = await generateP256PublicKey();
    await env.DB.prepare(
      `INSERT INTO computers (id, user_id, name, public_key, credential_hash, created_at, updated_at)
       VALUES (?, ?, 'Second', ?, ?, 1, 1)`,
    )
      .bind(second, setup.owner.user.id, secondKey.base64url, crypto.randomUUID())
      .run();
    const toOther = await apiFetch(`/v1/computers/${second}/access-pass`, {
      method: "POST",
      headers,
      body: JSON.stringify({ device_id: paired.device.id }),
    });
    expect(toOther.status).toBe(404);
    const relayOther = await connectTestWebSocket(
      `/v1/relay/device/${second}?device_id=${paired.device.id}`,
      { Authorization: `Bearer ${paired.credential}` },
    );
    expect(relayOther.status).toBe(404);

    // The account owner cannot mint a pass for this device on another computer either.
    const byOwner = await apiFetch(`/v1/computers/${second}/access-pass`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: setup.owner.cookie },
      body: JSON.stringify({ device_id: paired.device.id }),
    });
    expect(byOwner.status).toBe(404);

    // Another account's computer, and another device's ID: not found, not allowed.
    const stranger = await linkedComputer();
    const toStranger = await apiFetch(`/v1/computers/${stranger.computer.id}/access-pass`, {
      method: "POST",
      headers,
      body: JSON.stringify({ device_id: paired.device.id }),
    });
    expect(toStranger.status).toBe(404);
    const otherDevice = await pair(stranger);
    const asOther = await apiFetch(`/v1/computers/${setup.computer.id}/access-pass`, {
      method: "POST",
      headers,
      body: JSON.stringify({ device_id: otherDevice.device.id }),
    });
    expect(asOther.status).toBe(404);
  });

  it("is not a computer credential, and a computer credential is not a device's", async () => {
    const setup = await linkedComputer();
    const paired = await pair(setup);
    const asDevice = await apiFetch(`/v1/computers/${setup.computer.id}/access-pass`, {
      method: "POST",
      headers: bearer(setup.credential),
      body: JSON.stringify({ device_id: paired.device.id }),
    });
    expect(asDevice.status).toBe(401);
    const forged = await apiFetch("/v1/pairing/session", { headers: bearer("zhd_" + "A".repeat(43)) });
    expect(await forged.json()).toEqual({ paired: null });
    const forgedPass = await apiFetch(`/v1/computers/${setup.computer.id}/access-pass`, {
      method: "POST",
      headers: bearer("zhd_" + "A".repeat(43)),
      body: JSON.stringify({ device_id: paired.device.id }),
    });
    expect(forgedPass.status).toBe(401);
  });

  it("reaches its computer through the relay, and is turned away once removed", async () => {
    const setup = await linkedComputer();
    const paired = await pair(setup);
    const computerSide = await connectTestWebSocket("/v1/relay/computer", {
      Authorization: `Bearer ${setup.credential}`,
    });
    expect(computerSide.status).toBe(101);
    const deviceSide = await connectTestWebSocket(
      `/v1/relay/device/${setup.computer.id}?device_id=${paired.device.id}`,
      { Authorization: `Bearer ${paired.credential}` },
    );
    expect(deviceSide.status).toBe(101);
    const open = (await computerSide.socket!.nextMessage()) as Uint8Array;
    expect(new TextDecoder().decode(open.slice(5))).toBe(paired.device.id);

    // The computer removes it: the socket closes at once and the credential is dead.
    const removed = await apiFetch(`/v1/computers/me/devices/${paired.device.id}`, {
      method: "DELETE",
      headers: bearer(setup.credential),
    });
    expect(removed.status).toBe(200);
    expect((await deviceSide.socket!.waitForClose()).code).toBe(4004);
    const after = await apiFetch(`/v1/computers/${setup.computer.id}/access-pass`, {
      method: "POST",
      headers: bearer(paired.credential),
      body: JSON.stringify({ device_id: paired.device.id }),
    });
    expect(after.status).toBe(401);
    // A computer cannot remove another computer's device, or an account device.
    const other = await linkedComputer();
    const otherPaired = await pair(other);
    const notYours = await apiFetch(`/v1/computers/me/devices/${otherPaired.device.id}`, {
      method: "DELETE",
      headers: bearer(setup.credential),
    });
    expect(notYours.status).toBe(404);
    computerSide.socket!.close();
  });

  it("can forget itself, and goes with its computer when that is unlinked", async () => {
    const setup = await linkedComputer();
    const paired = await pair(setup);
    const forget = await apiFetch("/v1/devices/me", { method: "DELETE", headers: bearer(paired.credential) });
    expect(forget.status).toBe(200);
    expect(await (await apiFetch("/v1/pairing/session", { headers: bearer(paired.credential) })).json()).toEqual({
      paired: null,
    });

    const again = await pair(setup);
    const unlink = await apiFetch("/v1/computers/me", { method: "DELETE", headers: bearer(setup.credential) });
    expect(unlink.status).toBe(200);
    expect(await (await apiFetch("/v1/pairing/session", { headers: bearer(again.credential) })).json()).toEqual({
      paired: null,
    });
    const rows = await env.DB.prepare(`SELECT COUNT(*) AS n FROM devices WHERE computer_id = ?`)
      .bind(setup.computer.id)
      .first<{ n: number }>();
    expect(rows?.n).toBe(0);
  });

  it("shows the owner's account devices to the computer, and only its own paired ones", async () => {
    const setup = await linkedComputer();
    const mine = await pair(setup);
    const key = await generateP256PublicKey();
    await env.DB.prepare(
      `INSERT INTO computers (id, user_id, name, public_key, credential_hash, created_at, updated_at)
       VALUES ('second-computer', ?, 'Second', ?, ?, 1, 1)`,
    )
      .bind(setup.owner.user.id, key.base64url, crypto.randomUUID())
      .run();
    await env.DB.prepare(
      `INSERT INTO devices (id, user_id, name, public_key, public_key_hash, computer_id, credential_hash, created_at, updated_at)
       VALUES ('theirs', ?, 'Theirs', 'k', ?, 'second-computer', ?, 1, 1)`,
    )
      .bind(setup.owner.user.id, crypto.randomUUID(), crypto.randomUUID())
      .run();
    const names = await apiFetch("/v1/computers/me/devices", { headers: bearer(setup.credential) });
    const ids = ((await names.json()) as { devices: Array<{ id: string }> }).devices.map((d) => d.id);
    expect(ids).toContain(mine.device.id);
    expect(ids).not.toContain("theirs");
  });
});

describe("a browser that pairs", () => {
  it("gets the credential in a cookie its scripts cannot read, and is held to the service's origin", async () => {
    const setup = await linkedComputer();
    const { code } = await newCode(setup);
    const key = await generateP256PublicKey();
    const res = await apiFetch("/v1/pairing/redeem", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Origin: BASE_URL,
        "Sec-Fetch-Site": "same-origin",
        "CF-Connecting-IP": freshAddress(),
      },
      body: JSON.stringify({ code, name: "Chrome on Mac", public_key: key.base64url }),
    });
    expect(res.status).toBe(201);
    const body = (await res.json()) as Record<string, unknown>;
    expect(body["credential"]).toBeUndefined();
    const cookie = res.headers.get("set-cookie") ?? "";
    expect(cookie).toMatch(/^__Host-zh_device=zhd_[A-Za-z0-9_-]{43};/);
    for (const attribute of ["Path=/", "HttpOnly", "SameSite=Strict", "Secure"]) {
      expect(cookie).toContain(attribute);
    }
    expect(cookie).not.toContain("Domain");
    const pair = cookie.split(";")[0]!;

    const session = await apiFetch("/v1/pairing/session", {
      headers: { Cookie: pair, "Sec-Fetch-Site": "same-origin" },
    });
    const me = (await session.json()) as { paired: { device: { id: string } } };
    const device = (body as { device: { id: string } }).device;
    expect(me.paired.device.id).toBe(device.id);
    const pass = await apiFetch(`/v1/computers/${setup.computer.id}/access-pass`, {
      method: "POST",
      headers: { Cookie: pair, Origin: BASE_URL, "Content-Type": "application/json" },
      body: JSON.stringify({ device_id: device.id }),
    });
    expect(pass.status).toBe(200);
    // The account routes do not take that cookie.
    const asAccount = await apiFetch("/v1/me", { headers: { Cookie: pair } });
    expect(asAccount.status).toBe(401);

    // A page on another site cannot use it, with the cookie or without.
    const crossSite = await apiFetch(`/v1/computers/${setup.computer.id}/access-pass`, {
      method: "POST",
      headers: { Cookie: pair, Origin: "https://evil.example", "Content-Type": "application/json" },
      body: JSON.stringify({ device_id: device.id }),
    });
    expect(crossSite.status).toBe(403);
    const crossRedeem = await apiFetch("/v1/pairing/redeem", {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: "https://evil.example" },
      body: JSON.stringify({ code: "ABCDE-FGHJK", name: "x", public_key: key.base64url }),
    });
    expect(crossRedeem.status).toBe(403);

    // A cookie that no longer means anything is cleared.
    await env.DB.prepare(`DELETE FROM devices WHERE id = ?`).bind(device.id).run();
    const gone = await apiFetch("/v1/pairing/session", { headers: { Cookie: pair } });
    expect(await gone.json()).toEqual({ paired: null });
    expect(gone.headers.get("set-cookie")).toContain("Max-Age=0");
  });
});

describe("the computer's server signing in for its owner", () => {
  it("can sign up, sign in and link with no Origin, as the command-line client does; a browser is held to the origin", async () => {
    const email = `server-${crypto.randomUUID()}@example.com`;
    const password = `pw-${crypto.randomUUID()}`;
    const signUp = await apiFetch("/api/auth/sign-up/email", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ email, password, name: "Owner" }),
    });
    expect(signUp.status).toBe(200);
    expect(((await signUp.json()) as { token: string }).token).toBeTruthy();
    const signIn = await apiFetch("/api/auth/sign-in/email", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ email, password }),
    });
    expect(signIn.status).toBe(200);
    const token = ((await signIn.json()) as { token: string }).token;
    const key = await generateP256PublicKey();
    const link = await apiFetch("/v1/computers", {
      method: "POST",
      headers: bearer(token),
      body: JSON.stringify({ name: "Server", public_key: key.base64url }),
    });
    expect(link.status).toBe(201);
    const out = await apiFetch("/api/auth/sign-out", { method: "POST", headers: bearer(token), body: "{}" });
    expect(out.status).toBe(200);

    // A page on another site, with or without the cookie, is refused.
    const evil = await apiFetch("/api/auth/sign-in/email", {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: "https://evil.example" },
      body: JSON.stringify({ email, password }),
    });
    expect(evil.status).toBe(403);
    // A page of the service gets its cookie and no token it could read.
    const page = await apiFetch("/api/auth/sign-in/email", {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: BASE_URL },
      body: JSON.stringify({ email, password }),
    });
    expect(page.status).toBe(200);
    expect(page.headers.get("set-auth-token")).toBeNull();
    expect(JSON.stringify(await page.json())).not.toContain('"token"');
  });
});

describe("the limits hold (fix round 1)", () => {
  // The whole-service budget is shared by every test of the file; start each from nothing.
  beforeEach(async () => {
    await env.DB.prepare(`DELETE FROM pairing_attempts`).run();
  });

  function wrong(address: string): Promise<Response> {
    return redeem("ABCDE-FGHJK", { address });
  }
  const hextets = () => crypto.randomUUID().replace(/-/g, "").slice(0, 16).match(/.{4}/g)!.join(":");

  it("counts an IPv6 client by its /64, and IPv4 inside IPv6 as the IPv4 address", async () => {
    const net = hextets();
    // Ten wrong tries from ten addresses of one /64 are ten tries of one client.
    for (let i = 0; i < 10; i += 1) {
      expect((await wrong(`${net}:${i.toString(16)}::${i + 1}`)).status).toBe(400);
    }
    expect((await wrong(`${net}:ffff:1:2:3`)).status).toBe(429);
    // Another /64 is another client, and so is the same /64's text written another way.
    expect((await wrong(`${hextets()}::1`)).status).toBe(400);
    const expanded = net.split(":").concat(["0", "0", "0", "9"]).join(":");
    expect((await wrong(expanded.toUpperCase())).status).toBe(429);

    const v4 = `198.51.${100 + (addressCounter % 100)}.${(crypto.getRandomValues(new Uint8Array(1))[0]! % 250) + 1}`;
    for (let i = 0; i < 10; i += 1) expect((await wrong(v4)).status).toBe(400);
    expect((await wrong(`::ffff:${v4}`)).status).toBe(429);
    const [a, b, c, d] = v4.split(".").map(Number) as [number, number, number, number];
    const hex = `${((a << 8) | b).toString(16)}:${((c << 8) | d).toString(16)}`;
    expect((await wrong(`::ffff:${hex}`)).status).toBe(429);
  });

  it("lets no more than the limit through a burst that starts together", async () => {
    const address = freshAddress();
    const results = await Promise.all(Array.from({ length: 40 }, () => wrong(address)));
    const tried = results.filter((r) => r.status === 400).length;
    expect(tried).toBeLessThanOrEqual(10);
    expect(results.filter((r) => r.status === 429).length).toBe(40 - tried);
    await env.DB.prepare(`DELETE FROM pairing_attempts`).run();
  });

  it("gives a right code its place back in the address's count", async () => {
    const setup = await linkedComputer();
    const { code } = await newCode(setup);
    const address = freshAddress();
    for (let i = 0; i < 9; i += 1) expect((await wrong(address)).status).toBe(400);
    expect((await redeem(code, { address })).status).toBe(201);
    // Nine wrong and one right is nine tries, so the tenth wrong one is still tried and the next is not.
    expect((await wrong(address)).status).toBe(400);
    expect((await wrong(address)).status).toBe(429);
  });

  it("does not let a blocked address use up the budget of the whole service", async () => {
    const address = freshAddress();
    const before = await env.DB.prepare(`SELECT count FROM pairing_attempts WHERE bucket = 'all'`).first<{ count: number }>();
    for (let i = 0; i < 10; i += 1) await wrong(address);
    const mid = await env.DB.prepare(`SELECT count FROM pairing_attempts WHERE bucket = 'all'`).first<{ count: number }>();
    for (let i = 0; i < 20; i += 1) expect((await wrong(address)).status).toBe(429);
    const after = await env.DB.prepare(`SELECT count FROM pairing_attempts WHERE bucket = 'all'`).first<{ count: number }>();
    expect(after?.count).toBe(mid?.count);
    expect((mid?.count ?? 0) - (before?.count ?? 0)).toBe(10);
  });

  it("limits the codes one computer may ask for in an hour, even though old codes are deleted", async () => {
    const setup = await linkedComputer();
    for (let i = 0; i < 10; i += 1) await newCode(setup);
    const eleventh = await apiFetch("/v1/computers/me/pairing-codes", {
      method: "POST",
      headers: bearer(setup.credential),
    });
    expect(eleventh.status).toBe(429);
    expect(((await eleventh.json()) as { error: { code: string } }).error.code).toBe("rate_limited");
    expect(Number(eleventh.headers.get("Retry-After"))).toBeGreaterThan(0);
  });

  it("replaces the row of a browser that pairs again with the same key, and does not fill the computer", async () => {
    const setup = await linkedComputer();
    const key = await generateP256PublicKey();
    let first: Redeemed | null = null;
    for (let i = 0; i < 5; i += 1) {
      const res = await redeem((await newCode(setup)).code, { publicKey: key.base64url });
      expect(res.status).toBe(201);
      const paired = (await res.json()) as Redeemed;
      first ??= paired;
      if (i === 0) continue;
      // The credential of the row it replaced is dead.
      const old = await apiFetch("/v1/pairing/session", { headers: bearer(first.credential) });
      expect(await old.json()).toEqual({ paired: null });
      first = paired;
    }
    const rows = await env.DB.prepare(`SELECT COUNT(*) AS n FROM devices WHERE computer_id = ?`)
      .bind(setup.computer.id)
      .first<{ n: number }>();
    expect(rows?.n).toBe(1);
    // A different browser still gets its own row.
    expect((await redeem((await newCode(setup)).code)).status).toBe(201);
  });

  it("gives the code back when something fails after it was taken", async () => {
    const setup = await linkedComputer();
    const { code } = await newCode(setup);
    await env.DB.prepare(
      `CREATE TRIGGER fail_pairing_insert BEFORE INSERT ON devices WHEN NEW.name = 'boom'
       BEGIN SELECT RAISE(ABORT, 'boom'); END`,
    ).run();
    try {
      const broken = await redeem(code, { name: "boom" });
      expect(broken.status).toBe(500);
    } finally {
      await env.DB.prepare(`DROP TRIGGER fail_pairing_insert`).run();
    }
    expect((await redeem(code)).status).toBe(201);
  });
});
