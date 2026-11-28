import { env } from "cloudflare:workers";
import { describe, expect, it } from "vitest";
import {
  apiFetch,
  extractSessionCookie,
  generateP256PublicKey,
  signUpUser,
} from "./helpers.js";

describe("Accounts, Device-Code Flow, Computers, Devices & Plan Limits", () => {
  it("supports email/password sign-up, sign-in, session lookup, and disables /api/auth/token", async () => {
    const email = `alice-${crypto.randomUUID()}@example.com`;
    const password = "SuperSecretPassword123!";

    const signupRes = await apiFetch("/api/auth/sign-up/email", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ email, password, name: "Alice" }),
    });
    expect(signupRes.status).toBe(200);
    const signupBody = (await signupRes.json()) as {
      token: string;
      user: { id: string; email: string; name: string };
    };
    expect(signupBody.user.email).toBe(email);
    expect(signupBody.token).toBeTruthy();

    // Wrong password rejected
    const badLogin = await apiFetch("/api/auth/sign-in/email", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ email, password: "wrong-password" }),
    });
    expect(badLogin.status).toBe(401);

    // Valid sign-in succeeds and sets cookie + bearer header
    const loginRes = await apiFetch("/api/auth/sign-in/email", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ email, password }),
    });
    expect(loginRes.status).toBe(200);
    const cookie = extractSessionCookie(loginRes.headers);
    const bearer = loginRes.headers.get("set-auth-token");
    expect(cookie).toContain("better-auth.session_token");
    expect(bearer).toBeTruthy();

    // Both cookie and bearer auth work on /v1/me
    const meByCookie = await apiFetch("/v1/me", { headers: { Cookie: cookie } });
    expect(meByCookie.status).toBe(200);
    const meBody = (await meByCookie.json()) as {
      user: { email: string };
      plan: { id: string; max_computers: number; max_devices: number };
      usage: { computers: number; devices: number };
    };
    expect(meBody.user.email).toBe(email);
    expect(meBody.plan).toEqual({ id: "free", max_computers: 1, max_devices: 1 });
    expect(meBody.usage).toEqual({ computers: 0, devices: 0 });

    const meByBearer = await apiFetch("/v1/me", {
      headers: { Authorization: `Bearer ${bearer}` },
    });
    expect(meByBearer.status).toBe(200);

    // Better Auth session-JWT endpoint /api/auth/token must be disabled
    const tokenEndpoint = await apiFetch("/api/auth/token", {
      headers: { Cookie: cookie },
    });
    expect(tokenEndpoint.status).toBe(404);
  });

  it("completes the full RFC 8628 device-code sign-in flow and links a computer", async () => {
    const owner = await signUpUser(`device-flow-${crypto.randomUUID()}@example.com`);

    // 1. Unknown client_id rejected
    const badClientRes = await apiFetch("/api/auth/device/code", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ client_id: "unknown-client" }),
    });
    expect(badClientRes.status).toBe(400);

    // 2. Computer requests device & user codes
    const codeRes = await apiFetch("/api/auth/device/code", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ client_id: "zerohead-server", scope: "computer:link" }),
    });
    expect(codeRes.status).toBe(200);
    const codeBody = (await codeRes.json()) as {
      device_code: string;
      user_code: string;
      verification_uri: string;
      verification_uri_complete: string;
      expires_in: number;
      interval: number;
    };
    expect(codeBody.device_code.length).toBeGreaterThan(10);
    expect(codeBody.user_code.length).toBe(8);
    expect(codeBody.verification_uri).toBe("https://connect.test/device");
    expect(codeBody.verification_uri_complete).toContain(codeBody.user_code);

    // 3. Approval HTML page renders with the user code prefilled
    const pageRes = await apiFetch(`/device?user_code=${encodeURIComponent(codeBody.user_code)}`);
    expect(pageRes.status).toBe(200);
    expect(pageRes.headers.get("content-type")).toContain("text/html");
    const html = await pageRes.text();
    expect(html).toContain(codeBody.user_code);
    expect(html).toContain("/api/auth/device/approve");

    // 4. Computer polls before approval -> authorization_pending
    const pendingRes = await apiFetch("/api/auth/device/token", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        grant_type: "urn:ietf:params:oauth:grant-type:device_code",
        device_code: codeBody.device_code,
        client_id: "zerohead-server",
      }),
    });
    expect(pendingRes.status).toBe(400);
    const pendingBody = (await pendingRes.json()) as { error: string };
    expect(pendingBody.error).toBe("authorization_pending");

    // 5. Signed-in owner verifies/claims the user_code via GET /api/auth/device
    const verifyRes = await apiFetch(
      `/api/auth/device?user_code=${encodeURIComponent(codeBody.user_code)}`,
      { headers: { Cookie: owner.cookie } },
    );
    expect(verifyRes.status).toBe(200);
    const verifyBody = (await verifyRes.json()) as {
      status: string;
      client_id: string;
      user_code: string;
    };
    expect(verifyBody.status).toBe("pending");
    expect(verifyBody.client_id).toBe("zerohead-server");

    // 6. Owner approves the device code (browser sends Origin header with Cookie)
    const approveRes = await apiFetch("/api/auth/device/approve", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Origin: "https://connect.test",
        Cookie: owner.cookie,
      },
      body: JSON.stringify({ userCode: codeBody.user_code }),
    });
    expect(approveRes.status).toBe(200);

    // 7. Computer polls again -> receives bearer access_token (session token)
    const tokenRes = await apiFetch("/api/auth/device/token", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        grant_type: "urn:ietf:params:oauth:grant-type:device_code",
        device_code: codeBody.device_code,
        client_id: "zerohead-server",
      }),
    });
    expect(tokenRes.status).toBe(200);
    const tokenBody = (await tokenRes.json()) as {
      access_token: string;
      token_type: string;
    };
    expect(tokenBody.token_type).toBe("Bearer");
    expect(tokenBody.access_token).toBeTruthy();

    // 8. Computer uses that bearer token to register itself
    const compKey = await generateP256PublicKey();
    const linkRes = await apiFetch("/v1/computers", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${tokenBody.access_token}`,
      },
      body: JSON.stringify({
        name: "Headless Linux Box",
        public_key: compKey.base64url,
      }),
    });
    expect(linkRes.status).toBe(201);
    const linkBody = (await linkRes.json()) as {
      computer: { id: string; name: string; public_key: string };
      credential: string;
    };
    expect(linkBody.computer.name).toBe("Headless Linux Box");
    expect(linkBody.computer.public_key).toBe(compKey.base64url);
    expect(linkBody.credential.startsWith("zhc_")).toBe(true);

    // 9. Computer credential works for /v1/computers/me
    const compMe = await apiFetch("/v1/computers/me", {
      headers: { Authorization: `Bearer ${linkBody.credential}` },
    });
    expect(compMe.status).toBe(200);
    const compMeBody = (await compMe.json()) as { computer: { id: string } };
    expect(compMeBody.computer.id).toBe(linkBody.computer.id);

    // 10. Device denial flow works too
    const denyCodeRes = await apiFetch("/api/auth/device/code", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ client_id: "zerohead-cli" }),
    });
    const denyCode = (await denyCodeRes.json()) as {
      device_code: string;
      user_code: string;
    };
    await apiFetch(`/api/auth/device?user_code=${encodeURIComponent(denyCode.user_code)}`, {
      headers: { Cookie: owner.cookie },
    });
    const denyRes = await apiFetch("/api/auth/device/deny", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Origin: "https://connect.test",
        Cookie: owner.cookie,
      },
      body: JSON.stringify({ userCode: denyCode.user_code }),
    });
    expect(denyRes.status).toBe(200);
    const deniedPoll = await apiFetch("/api/auth/device/token", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        grant_type: "urn:ietf:params:oauth:grant-type:device_code",
        device_code: denyCode.device_code,
        client_id: "zerohead-cli",
      }),
    });
    expect(deniedPoll.status).toBe(400);
    expect(((await deniedPoll.json()) as { error: string }).error).toBe("access_denied");
  });

  it("enforces the free-tier one-computer limit, supports rename/unlink, and honors plan data changes", async () => {
    const owner = await signUpUser(`comp-limit-${crypto.randomUUID()}@example.com`);
    const key1 = await generateP256PublicKey();
    const key2 = await generateP256PublicKey();

    // Rejects invalid public key
    const badKeyRes = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Bad Key", public_key: "not-a-valid-p256-key" }),
    });
    expect(badKeyRes.status).toBe(400);
    expect(((await badKeyRes.json()) as { error: { code: string } }).error.code).toBe(
      "invalid_public_key",
    );

    // 1st computer succeeds
    const c1Res = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Mac Studio", public_key: key1.base64url }),
    });
    expect(c1Res.status).toBe(201);
    const c1 = (await c1Res.json()) as {
      computer: { id: string; name: string };
      credential: string;
    };

    // 2nd computer hits free-tier limit with typed error
    const c2Blocked = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Second Mac", public_key: key2.base64url }),
    });
    expect(c2Blocked.status).toBe(403);
    const limitErr = (await c2Blocked.json()) as {
      error: {
        code: string;
        details: { resource: string; plan: string; limit: number; current: number };
      };
    };
    expect(limitErr.error.code).toBe("plan_limit_exceeded");
    expect(limitErr.error.details).toEqual({
      resource: "computer",
      plan: "free",
      limit: 1,
      current: 1,
    });

    // List and rename computer
    const renameRes = await apiFetch(`/v1/computers/${c1.computer.id}`, {
      method: "PATCH",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Mac Studio M4" }),
    });
    expect(renameRes.status).toBe(200);
    expect(((await renameRes.json()) as { computer: { name: string } }).computer.name).toBe(
      "Mac Studio M4",
    );

    const listRes = await apiFetch("/v1/computers", { headers: { Cookie: owner.cookie } });
    expect(listRes.status).toBe(200);
    const listed = (await listRes.json()) as {
      computers: Array<{ id: string; name: string; online: boolean }>;
    };
    expect(listed.computers).toHaveLength(1);
    expect(listed.computers[0]?.name).toBe("Mac Studio M4");
    expect(listed.computers[0]?.online).toBe(false);

    // Upgrading plan via data change in D1 allows a 2nd computer
    await env.DB.prepare(
      `INSERT OR IGNORE INTO plans (id, max_computers, max_devices, created_at) VALUES ('pro', 3, 5, ?)`,
    )
      .bind(Date.now())
      .run();
    await env.DB.prepare(
      `UPDATE account_plans SET plan_id = 'pro', updated_at = ? WHERE user_id = ?`,
    )
      .bind(Date.now(), owner.user.id)
      .run();

    const c2Allowed = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Second Mac", public_key: key2.base64url }),
    });
    expect(c2Allowed.status).toBe(201);

    // Unlinking invalidates credential and removes computer
    const unlinkRes = await apiFetch(`/v1/computers/${c1.computer.id}`, {
      method: "DELETE",
      headers: { Cookie: owner.cookie },
    });
    expect(unlinkRes.status).toBe(200);

    const oldCredRes = await apiFetch("/v1/computers/me", {
      headers: { Authorization: `Bearer ${c1.credential}` },
    });
    expect(oldCredRes.status).toBe(401);
  });

  it("enforces the free-tier one-device limit, supports list/remove, and isolates accounts", async () => {
    const alice = await signUpUser(`dev-alice-${crypto.randomUUID()}@example.com`);
    const bob = await signUpUser(`dev-bob-${crypto.randomUUID()}@example.com`);
    const dk1 = await generateP256PublicKey();
    const dk2 = await generateP256PublicKey();

    // 1st device succeeds
    const d1Res = await apiFetch("/v1/devices", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: alice.cookie },
      body: JSON.stringify({ name: "Alice iPhone", public_key: dk1.base64url }),
    });
    expect(d1Res.status).toBe(201);
    const d1 = (await d1Res.json()) as {
      device: { id: string; name: string; public_key_hash: string };
    };
    expect(d1.device.public_key_hash).toBe(dk1.hash);

    // 2nd device hits free-tier limit
    const d2Blocked = await apiFetch("/v1/devices", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: alice.cookie },
      body: JSON.stringify({ name: "Alice iPad", public_key: dk2.base64url }),
    });
    expect(d2Blocked.status).toBe(403);
    const d2Err = (await d2Blocked.json()) as {
      error: {
        code: string;
        details: { resource: string; plan: string; limit: number; current: number };
      };
    };
    expect(d2Err.error.code).toBe("plan_limit_exceeded");
    expect(d2Err.error.details).toEqual({
      resource: "device",
      plan: "free",
      limit: 1,
      current: 1,
    });

    // Cross-account isolation: Bob cannot see or delete Alice's device
    const bobList = await apiFetch("/v1/devices", { headers: { Cookie: bob.cookie } });
    expect(((await bobList.json()) as { devices: unknown[] }).devices).toHaveLength(0);

    const bobDelete = await apiFetch(`/v1/devices/${d1.device.id}`, {
      method: "DELETE",
      headers: { Cookie: bob.cookie },
    });
    expect(bobDelete.status).toBe(404);

    // Alice removes her device -> frees slot for a new device
    const aliceDelete = await apiFetch(`/v1/devices/${d1.device.id}`, {
      method: "DELETE",
      headers: { Cookie: alice.cookie },
    });
    expect(aliceDelete.status).toBe(200);

    const d2NowAllowed = await apiFetch("/v1/devices", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: alice.cookie },
      body: JSON.stringify({ name: "Alice iPad", public_key: dk2.base64url }),
    });
    expect(d2NowAllowed.status).toBe(201);
  });
});
