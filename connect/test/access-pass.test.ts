import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import {
  ACCESS_PASS_SCOPE,
  ACCESS_PASS_TTL_SECONDS,
  ACCESS_PASS_TYP,
  AccessPassVerificationError,
  parseAccessPassPrivateJwk,
  verifyAccessPassOffline,
} from "../src/crypto/access-pass.js";
import type { JwksDocument } from "../src/crypto/access-pass.js";
import { base64UrlEncode, toArrayBuffer, utf8Encode } from "../src/crypto/encoding.js";
import { apiFetch, BASE_URL, generateP256PublicKey, signUpUser } from "./helpers.js";

async function mintCustomJwtWithSameKey(
  header: Record<string, unknown>,
  payload: Record<string, unknown>,
): Promise<string> {
  const priv = parseAccessPassPrivateJwk(env.ACCESS_PASS_PRIVATE_KEY_JWK);
  const key = await crypto.subtle.importKey(
    "jwk",
    priv,
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["sign"],
  );
  const signingInput = `${base64UrlEncode(utf8Encode(JSON.stringify(header)))}.${base64UrlEncode(
    utf8Encode(JSON.stringify(payload)),
  )}`;
  const sig = new Uint8Array(
    await crypto.subtle.sign(
      { name: "ECDSA", hash: "SHA-256" },
      key,
      toArrayBuffer(utf8Encode(signingInput)),
    ),
  );
  return `${signingInput}.${base64UrlEncode(sig)}`;
}

describe("Access Passes & Offline JWKS Verification", () => {
  it("publishes public-only JWKS, issues 60s access passes, and verifies offline", async () => {
    const owner = await signUpUser(`pass-${crypto.randomUUID()}@example.com`);
    const compKey = await generateP256PublicKey();
    const devKey = await generateP256PublicKey();

    const compRes = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Office Mac", public_key: compKey.base64url }),
    });
    const { computer } = (await compRes.json()) as {
      computer: { id: string; public_key: string };
    };

    const devRes = await apiFetch("/v1/devices", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Phone", public_key: devKey.base64url }),
    });
    const { device } = (await devRes.json()) as {
      device: { id: string; public_key_hash: string };
    };

    // Fetch JWKS and confirm no private material (`d`) is exposed
    const jwksRes = await apiFetch("/.well-known/jwks.json");
    expect(jwksRes.status).toBe(200);
    const jwks = (await jwksRes.json()) as JwksDocument;
    expect(jwks.keys.length).toBeGreaterThanOrEqual(1);
    for (const k of jwks.keys) {
      expect(k.kty).toBe("EC");
      expect(k.crv).toBe("P-256");
      expect(k.alg).toBe("ES256");
      expect(k.use).toBe("sig");
      expect("d" in k).toBe(false);
    }

    // Issue access pass
    const passRes = await apiFetch(`/v1/computers/${computer.id}/access-pass`, {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ device_id: device.id }),
    });
    expect(passRes.status).toBe(200);
    expect(passRes.headers.get("cache-control")).toBe("no-store");
    const passBody = (await passRes.json()) as {
      token: string;
      expires_at: number;
      computer_id: string;
      computer_public_key: string;
      device_id: string;
    };
    expect(passBody.computer_id).toBe(computer.id);
    expect(passBody.computer_public_key).toBe(compKey.base64url);
    expect(passBody.device_id).toBe(device.id);

    // Offline verification succeeds with exact claims
    const verified = await verifyAccessPassOffline(passBody.token, jwks, {
      expectedIssuer: BASE_URL,
      expectedComputerId: computer.id,
      expectedUserId: owner.user.id,
      expectedDeviceId: device.id,
      expectedDevicePubHash: devKey.hash,
    });
    expect(verified.iss).toBe(BASE_URL);
    expect(verified.aud).toBe(computer.id);
    expect(verified.sub).toBe(owner.user.id);
    expect(verified.device_id).toBe(device.id);
    expect(verified.device_pub_hash).toBe(devKey.hash);
    expect(verified.scope).toBe(ACCESS_PASS_SCOPE);
    expect(verified.exp - verified.iat).toBe(ACCESS_PASS_TTL_SECONDS);

    // Reject expired pass
    await expect(
      verifyAccessPassOffline(passBody.token, jwks, {
        expectedIssuer: BASE_URL,
        expectedComputerId: computer.id,
        nowSeconds: verified.exp + 1,
      }),
    ).rejects.toMatchObject({
      name: "AccessPassVerificationError",
      code: "token_expired",
    });

    // Reject wrong audience
    await expect(
      verifyAccessPassOffline(passBody.token, jwks, {
        expectedIssuer: BASE_URL,
        expectedComputerId: "00000000-0000-0000-0000-000000000999",
      }),
    ).rejects.toMatchObject({
      name: "AccessPassVerificationError",
      code: "invalid_audience",
    });

    // Reject wrong issuer
    await expect(
      verifyAccessPassOffline(passBody.token, jwks, {
        expectedIssuer: "https://other.example",
        expectedComputerId: computer.id,
      }),
    ).rejects.toMatchObject({
      name: "AccessPassVerificationError",
      code: "invalid_issuer",
    });

    // Reject wrong device_pub_hash
    await expect(
      verifyAccessPassOffline(passBody.token, jwks, {
        expectedIssuer: BASE_URL,
        expectedComputerId: computer.id,
        expectedDevicePubHash: compKey.hash,
      }),
    ).rejects.toMatchObject({
      name: "AccessPassVerificationError",
      code: "invalid_device_key",
    });

    // Reject tampered signature (flip first character so actual signature bits change)
    const parts = passBody.token.split(".");
    const firstChar = parts[2]![0]!;
    const tamperedSig = (firstChar === "A" ? "B" : "A") + parts[2]!.slice(1);
    await expect(
      verifyAccessPassOffline(`${parts[0]}.${parts[1]}.${tamperedSig}`, jwks, {
        expectedIssuer: BASE_URL,
        expectedComputerId: computer.id,
      }),
    ).rejects.toMatchObject({
      name: "AccessPassVerificationError",
      code: "invalid_signature",
    });

    // Reject opaque Better Auth browser session token
    await expect(
      verifyAccessPassOffline(owner.bearerToken, jwks, {
        expectedIssuer: BASE_URL,
        expectedComputerId: computer.id,
      }),
    ).rejects.toBeInstanceOf(AccessPassVerificationError);

    // Reject a browser-style session JWT (typ: "JWT" instead of "zerohead-access-pass+jwt")
    // even if signed with the exact same ES256 key!
    const now = Math.floor(Date.now() / 1000);
    const sessionStyleJwt = await mintCustomJwtWithSameKey(
      { alg: "ES256", typ: "JWT", kid: jwks.keys[0]!.kid },
      {
        iss: BASE_URL,
        aud: computer.id,
        sub: owner.user.id,
        device_id: device.id,
        device_pub_hash: devKey.hash,
        scope: ACCESS_PASS_SCOPE,
        jti: crypto.randomUUID(),
        iat: now,
        exp: now + 60,
      },
    );
    await expect(
      verifyAccessPassOffline(sessionStyleJwt, jwks, {
        expectedIssuer: BASE_URL,
        expectedComputerId: computer.id,
      }),
    ).rejects.toMatchObject({
      name: "AccessPassVerificationError",
      code: "invalid_token_type",
    });

    // Confirm protected header on genuine pass has distinct typ
    const genuineHeader = JSON.parse(
      atob(parts[0]!.replace(/-/g, "+").replace(/_/g, "/")),
    ) as { typ: string };
    expect(genuineHeader.typ).toBe(ACCESS_PASS_TYP);
  });
});
