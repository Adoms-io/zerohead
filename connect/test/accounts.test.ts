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

  it("lets a browser sign up or sign in only from the service's own origin (PROTOCOL.md §3.1)", async () => {
    const password = "SuperSecretPassword123!";
    const attempt = (route: "sign-up" | "sign-in", email: string, headers: Record<string, string>) =>
      apiFetch(`/api/auth/${route}/email`, {
        method: "POST",
        headers: { "Content-Type": "application/json", ...headers },
        body: JSON.stringify({ email, password, name: "Browser" }),
      });
    const refusal = async (response: Response) => {
      expect(response.status).toBe(403);
      return ((await response.json()) as { code: string }).code;
    };
    // What every browser adds to a request made by a page.
    const browser = { "Sec-Fetch-Mode": "cors", "Sec-Fetch-Site": "same-origin" };
    const email = `browser-${crypto.randomUUID()}@example.com`;

    expect(await refusal(await attempt("sign-up", email, browser))).toBe("MISSING_OR_NULL_ORIGIN");
    expect(
      await refusal(await attempt("sign-up", email, { ...browser, Origin: "https://evil.example" })),
    ).toBe("INVALID_ORIGIN");
    // An Origin alone is enough to be checked, and a Referer stands in for a missing Origin.
    expect(await refusal(await attempt("sign-up", email, { Origin: "https://evil.example" }))).toBe(
      "INVALID_ORIGIN",
    );
    expect(
      await refusal(await attempt("sign-up", email, { Referer: "https://evil.example/page" })),
    ).toBe("INVALID_ORIGIN");
    // None of the refused attempts created the account.
    expect((await attempt("sign-up", email, { ...browser, Origin: "https://connect.test" })).status).toBe(200);

    expect(await refusal(await attempt("sign-in", email, browser))).toBe("MISSING_OR_NULL_ORIGIN");
    expect(
      await refusal(await attempt("sign-in", email, { ...browser, Origin: "https://evil.example" })),
    ).toBe("INVALID_ORIGIN");
    expect((await attempt("sign-in", email, { ...browser, Origin: "https://connect.test" })).status).toBe(200);
    // A client that sends none of these headers, such as the computer, is not checked.
    expect((await attempt("sign-in", email, {})).status).toBe(200);
  });

  it("refuses a browser request to /v1 that does not come from the service's own origin (PROTOCOL.md §3.1)", async () => {
    const owner = await signUpUser(`origin-${crypto.randomUUID()}@example.com`);
    const key = await generateP256PublicKey();
    const call = (method: string, path: string, headers: Record<string, string>, body?: unknown) =>
      apiFetch(path, {
        method,
        headers: {
          Cookie: owner.cookie,
          ...(body === undefined ? {} : { "Content-Type": "text/plain" }),
          ...headers,
        },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
    const refused = async (response: Response) => {
      expect(response.status).toBe(403);
      expect(((await response.json()) as { error: { code: string } }).error.code).toBe("invalid_origin");
    };
    const device = { name: "Attacker's phone", public_key: key.base64url };

    // Another site, a sibling subdomain, and an opaque origin, each with the owner's cookie.
    await refused(await call("POST", "/v1/devices", { Origin: "https://evil.example" }, device));
    await refused(await call("POST", "/v1/devices", { Origin: "https://evil.connect.test" }, device));
    await refused(await call("POST", "/v1/devices", { Origin: "http://connect.test" }, device));
    await refused(await call("POST", "/v1/devices", { Origin: "null" }, device));
    // A request the browser itself labels as not same-origin, even without an Origin header.
    await refused(await call("POST", "/v1/devices", { "Sec-Fetch-Site": "same-site" }, device));
    await refused(await call("POST", "/v1/devices", { "Sec-Fetch-Site": "cross-site" }, device));
    await refused(
      await call("POST", "/v1/devices", { Origin: "https://connect.test", "Sec-Fetch-Site": "cross-site" }, device),
    );
    // Reads and the other state-changing routes are covered too.
    await refused(await call("GET", "/v1/me", { Origin: "https://evil.example" }));
    await refused(await call("POST", "/v1/computers", { Origin: "https://evil.example" }, device));
    await refused(await call("DELETE", "/v1/devices/anything", { Origin: "https://evil.example" }));
    await refused(
      await call("PUT", "/v1/devices/anything/push-subscription", { Origin: "https://evil.example" }, {}),
    );
    await refused(
      await call("POST", "/v1/computers/anything/access-pass", { Origin: "https://evil.example" }, {}),
    );
    // A relay socket opened by a page on another origin.
    await refused(
      await call("GET", "/v1/relay/device/anything?device_id=x", {
        Origin: "https://evil.example",
        Upgrade: "websocket",
      }),
    );
    // Nothing above created anything.
    const usage = async () =>
      ((await (await call("GET", "/v1/me", {})).json()) as { usage: unknown }).usage;
    expect(await usage()).toEqual({ computers: 0, devices: 0 });

    // The service's own pages are accepted, with or without the browser's own label.
    const sameOrigin = await call(
      "POST",
      "/v1/devices",
      { Origin: "https://connect.test", "Sec-Fetch-Site": "same-origin" },
      device,
    );
    expect(sameOrigin.status).toBe(201);
    expect((await call("GET", "/v1/me", { "Sec-Fetch-Site": "none" })).status).toBe(200);
    // A client that is not a browser sends neither header and is not affected:
    // the computer's client with its bearer credential, for one.
    const bearer = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Authorization: `Bearer ${owner.bearerToken}` },
      body: JSON.stringify({ name: "Computer", public_key: key.base64url }),
    });
    expect(bearer.status).toBe(201);
    const { credential } = (await bearer.json()) as { credential: string };
    const asComputer = await apiFetch("/v1/computers/me", {
      headers: { Authorization: `Bearer ${credential}` },
    });
    expect(asComputer.status).toBe(200);
    expect(await usage()).toEqual({ computers: 1, devices: 1 });
  });

  it("names the third refusal Better Auth gives a browser sign-in (PROTOCOL.md §3.1)", async () => {
    const response = await apiFetch("/api/auth/sign-in/email", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "Sec-Fetch-Site": "cross-site",
        "Sec-Fetch-Mode": "navigate",
      },
      body: JSON.stringify({ email: "nobody@example.com", password: "irrelevant-password" }),
    });
    expect(response.status).toBe(403);
    expect(((await response.json()) as { code: string }).code).toBe(
      "CROSS_SITE_NAVIGATION_LOGIN_BLOCKED",
    );
  });

  it("resists GET state-changes and cross-origin CSRF, and completes the full RFC 8628 device-code flow", async () => {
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

    const readDeviceCodeRow = () =>
      env.DB.prepare(`SELECT userId, status FROM deviceCode WHERE userCode = ?`)
        .bind(codeBody.user_code)
        .first<{ userId: string | null; status: string }>();

    // 3. Loading GET /device (with or without user_code, even while signed in) changes NOTHING
    //    and renders explicit confirmation + anti-phishing warning + Approve/Deny buttons
    const barePageRes = await apiFetch("/device", { headers: { Cookie: owner.cookie } });
    expect(barePageRes.status).toBe(200);
    expect(await barePageRes.text()).toContain(
      "Approve only a sign-in you started yourself on your own computer",
    );
    expect(await readDeviceCodeRow()).toEqual({ userId: null, status: "pending" });

    const pageRes = await apiFetch(
      `/device?user_code=${encodeURIComponent(codeBody.user_code)}`,
      { headers: { Cookie: owner.cookie } },
    );
    expect(pageRes.status).toBe(200);
    expect(pageRes.headers.get("content-type")).toContain("text/html");
    const html = await pageRes.text();
    expect(html).toContain(codeBody.user_code);
    expect(html).toContain("Approve only a sign-in you started yourself on your own computer");
    expect(html).toContain("never approve a code someone sent you");
    expect(html).toContain("/api/auth/device/approve");
    expect(html).toContain("/api/auth/device/deny");
    expect(html).not.toContain("/api/auth/device?user_code=");

    expect(await readDeviceCodeRow()).toEqual({ userId: null, status: "pending" });

    // 4. Better Auth's GET /api/auth/device is blocked at the router and changes NOTHING
    const blockedGet = await apiFetch(
      `/api/auth/device?user_code=${encodeURIComponent(codeBody.user_code)}`,
      { headers: { Cookie: owner.cookie } },
    );
    expect(blockedGet.status).toBe(405);
    expect(((await blockedGet.json()) as { error: { code: string } }).error.code).toBe(
      "method_not_allowed",
    );
    expect(await readDeviceCodeRow()).toEqual({ userId: null, status: "pending" });

    // 5. Cross-origin and missing-Origin POSTs to verify/approve/deny are ALL rejected and change NOTHING
    for (const path of [
      "/api/auth/device/verify",
      "/api/auth/device/approve",
      "/api/auth/device/deny",
    ]) {
      const crossOriginRes = await apiFetch(path, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Origin: "https://evil.example",
          Cookie: owner.cookie,
        },
        body: JSON.stringify({ userCode: codeBody.user_code }),
      });
      expect(crossOriginRes.status).toBe(403);
      expect(((await crossOriginRes.json()) as { error: { code: string } }).error.code).toBe(
        "invalid_origin",
      );

      const missingOriginRes = await apiFetch(path, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Cookie: owner.cookie,
        },
        body: JSON.stringify({ userCode: codeBody.user_code }),
      });
      expect(missingOriginRes.status).toBe(403);
      expect(((await missingOriginRes.json()) as { error: { code: string } }).error.code).toBe(
        "invalid_origin",
      );

      const crossSiteHeaderRes = await apiFetch(path, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Origin: "https://connect.test",
          "Sec-Fetch-Site": "cross-site",
          Cookie: owner.cookie,
        },
        body: JSON.stringify({ userCode: codeBody.user_code }),
      });
      expect(crossSiteHeaderRes.status).toBe(403);
    }
    expect(await readDeviceCodeRow()).toEqual({ userId: null, status: "pending" });

    // 6. Unauthenticated same-origin POST is rejected with 401
    const unauthApprove = await apiFetch("/api/auth/device/approve", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Origin: "https://connect.test",
      },
      body: JSON.stringify({ userCode: codeBody.user_code }),
    });
    expect(unauthApprove.status).toBe(401);
    expect(await readDeviceCodeRow()).toEqual({ userId: null, status: "pending" });

    // 7. Read-only same-origin POST /api/auth/device/verify inspects metadata WITHOUT claiming
    const verifyRes = await apiFetch("/api/auth/device/verify", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Origin: "https://connect.test",
        Cookie: owner.cookie,
      },
      body: JSON.stringify({ userCode: codeBody.user_code }),
    });
    expect(verifyRes.status).toBe(200);
    expect(await verifyRes.json()).toEqual({
      user_code: codeBody.user_code,
      status: "pending",
      client_id: "zerohead-server",
      scope: "computer:link",
    });
    // Still unclaimed after read-only inspect!
    expect(await readDeviceCodeRow()).toEqual({ userId: null, status: "pending" });

    // 8. Computer polls before approval -> authorization_pending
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

    // 9. Same-origin authenticated POST /api/auth/device/approve claims AND approves atomically
    const approveRes = await apiFetch("/api/auth/device/approve", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Origin: "https://connect.test",
        "Sec-Fetch-Site": "same-origin",
        Cookie: owner.cookie,
      },
      body: JSON.stringify({ userCode: codeBody.user_code }),
    });
    expect(approveRes.status).toBe(200);
    expect(await readDeviceCodeRow()).toEqual({
      userId: owner.user.id,
      status: "approved",
    });

    // 10. Computer polls again -> receives bearer access_token (session token)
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

    // 11. Computer uses that bearer token to register itself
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

    // 12. Computer credential works for /v1/computers/me
    const compMe = await apiFetch("/v1/computers/me", {
      headers: { Authorization: `Bearer ${linkBody.credential}` },
    });
    expect(compMe.status).toBe(200);
    const compMeBody = (await compMe.json()) as { computer: { id: string } };
    expect(compMeBody.computer.id).toBe(linkBody.computer.id);

    // 13. Same-origin POST /api/auth/device/deny claims AND denies directly (without any GET claim)
    const denyCodeRes = await apiFetch("/api/auth/device/code", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ client_id: "zerohead-cli" }),
    });
    const denyCode = (await denyCodeRes.json()) as {
      device_code: string;
      user_code: string;
    };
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

  it("allows unlinking a computer and linking a new one under the free plan", async () => {
    const owner = await signUpUser(`relink-free-${crypto.randomUUID()}@example.com`);
    const key1 = await generateP256PublicKey();
    const key2 = await generateP256PublicKey();

    // Link 1st computer under free plan
    const c1Res = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "Old Laptop", public_key: key1.base64url }),
    });
    expect(c1Res.status).toBe(201);
    const c1 = (await c1Res.json()) as {
      computer: { id: string };
      credential: string;
    };

    // Attempting a 2nd computer while 1st is linked fails with 403
    const blockedRes = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "New Laptop", public_key: key2.base64url }),
    });
    expect(blockedRes.status).toBe(403);

    // Unlink 1st computer (still on free plan)
    const unlinkRes = await apiFetch(`/v1/computers/${c1.computer.id}`, {
      method: "DELETE",
      headers: { Cookie: owner.cookie },
    });
    expect(unlinkRes.status).toBe(200);

    // Old credential is invalidated and free-plan usage is back to 0
    const oldCredRes = await apiFetch("/v1/computers/me", {
      headers: { Authorization: `Bearer ${c1.credential}` },
    });
    expect(oldCredRes.status).toBe(401);

    const meAfterUnlink = (await (
      await apiFetch("/v1/me", { headers: { Cookie: owner.cookie } })
    ).json()) as { plan: { id: string; max_computers: number }; usage: { computers: number } };
    expect(meAfterUnlink.plan.id).toBe("free");
    expect(meAfterUnlink.plan.max_computers).toBe(1);
    expect(meAfterUnlink.usage.computers).toBe(0);

    // Linking a replacement computer under the free plan now succeeds
    const c2Res = await apiFetch("/v1/computers", {
      method: "POST",
      headers: { "Content-Type": "application/json", Cookie: owner.cookie },
      body: JSON.stringify({ name: "New Laptop", public_key: key2.base64url }),
    });
    expect(c2Res.status).toBe(201);
    const c2 = (await c2Res.json()) as {
      computer: { id: string; name: string };
      credential: string;
    };
    expect(c2.computer.id).not.toBe(c1.computer.id);
    expect(c2.computer.name).toBe("New Laptop");

    const newCredRes = await apiFetch("/v1/computers/me", {
      headers: { Authorization: `Bearer ${c2.credential}` },
    });
    expect(newCredRes.status).toBe(200);
    expect(((await newCredRes.json()) as { computer: { id: string } }).computer.id).toBe(
      c2.computer.id,
    );
  });

  it("allows only one registration when two concurrent requests race at the free-tier limit", async () => {
    const owner = await signUpUser(`race-free-${crypto.randomUUID()}@example.com`);
    const [ck1, ck2, dk1, dk2] = await Promise.all([
      generateP256PublicKey(),
      generateP256PublicKey(),
      generateP256PublicKey(),
      generateP256PublicKey(),
    ]);

    // Race two concurrent computer registrations at free-tier limit (max 1)
    const compResponses = await Promise.all([
      apiFetch("/v1/computers", {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ name: "Race Mac A", public_key: ck1.base64url }),
      }),
      apiFetch("/v1/computers", {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ name: "Race Mac B", public_key: ck2.base64url }),
      }),
    ]);

    const compStatuses = compResponses.map((r) => r.status).sort((a, b) => a - b);
    expect(compStatuses).toEqual([201, 403]);
    const compRejected = compResponses.find((r) => r.status === 403)!;
    const compErr = (await compRejected.json()) as {
      error: { code: string; details: { resource: string; limit: number } };
    };
    expect(compErr.error.code).toBe("plan_limit_exceeded");
    expect(compErr.error.details.resource).toBe("computer");
    expect(compErr.error.details.limit).toBe(1);

    const listedComputers = (await (
      await apiFetch("/v1/computers", { headers: { Cookie: owner.cookie } })
    ).json()) as { computers: unknown[] };
    expect(listedComputers.computers).toHaveLength(1);

    // Race two concurrent device registrations at free-tier limit (max 1)
    const devResponses = await Promise.all([
      apiFetch("/v1/devices", {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ name: "Race Phone A", public_key: dk1.base64url }),
      }),
      apiFetch("/v1/devices", {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ name: "Race Phone B", public_key: dk2.base64url }),
      }),
    ]);

    const devStatuses = devResponses.map((r) => r.status).sort((a, b) => a - b);
    expect(devStatuses).toEqual([201, 403]);
    const devRejected = devResponses.find((r) => r.status === 403)!;
    const devErr = (await devRejected.json()) as {
      error: { code: string; details: { resource: string; limit: number } };
    };
    expect(devErr.error.code).toBe("plan_limit_exceeded");
    expect(devErr.error.details.resource).toBe("device");
    expect(devErr.error.details.limit).toBe(1);

    const listedDevices = (await (
      await apiFetch("/v1/devices", { headers: { Cookie: owner.cookie } })
    ).json()) as { devices: unknown[] };
    expect(listedDevices.devices).toHaveLength(1);
  });

  it("lets an account on the unlimited plan link many computers and devices (migration 0004)", async () => {
    const owner = await signUpUser(`unlimited-${crypto.randomUUID()}@example.com`);
    // Which account is on the plan is data in the live database, set by hand; only the plan
    // itself comes from a migration.
    const plan = await env.DB.prepare(
      `SELECT max_computers, max_devices FROM plans WHERE id = 'unlimited'`,
    ).first<{ max_computers: number; max_devices: number }>();
    expect(plan).toEqual({ max_computers: 1_000_000, max_devices: 1_000_000 });
    await env.DB.prepare(
      `INSERT INTO account_plans (user_id, plan_id, updated_at) VALUES (?, 'unlimited', ?)
       ON CONFLICT (user_id) DO UPDATE SET plan_id = 'unlimited', updated_at = excluded.updated_at`,
    )
      .bind(owner.user.id, Date.now())
      .run();

    for (let i = 0; i < 3; i++) {
      const computer = await generateP256PublicKey();
      const linked = await apiFetch("/v1/computers", {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ name: `Computer ${i}`, public_key: computer.base64url }),
      });
      expect(linked.status).toBe(201);
      const device = await generateP256PublicKey();
      const registered = await apiFetch("/v1/devices", {
        method: "POST",
        headers: { "Content-Type": "application/json", Cookie: owner.cookie },
        body: JSON.stringify({ name: `Device ${i}`, public_key: device.base64url }),
      });
      expect(registered.status).toBe(201);
    }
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
