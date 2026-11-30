import { describe, expect, it } from "vitest";
import { DEVICE_PAGE_SCRIPT, DEVICE_PAGE_STYLE, devicePageHeaders } from "../src/pages/device.js";
import { apiFetch, BASE_URL, extractSessionCookie, signUpUser } from "./helpers.js";

async function sha256Source(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return `'sha256-${btoa(String.fromCharCode(...new Uint8Array(digest)))}'`;
}

describe("the page for approving a computer's code", () => {
  it("is served with a policy that names the hashes of its own script and style, and nothing else", async () => {
    const response = await apiFetch("/device?user_code=ABCD1234");
    const html = await response.text();
    const style = /<style>([\s\S]*?)<\/style>/.exec(html)![1]!;
    const script = /<script>([\s\S]*?)<\/script>/.exec(html)![1]!;
    // What the page carries is exactly what the policy names.
    expect(style).toBe(DEVICE_PAGE_STYLE);
    expect(script).toBe(DEVICE_PAGE_SCRIPT);
    const csp = response.headers.get("content-security-policy")!;
    expect(csp).toBe(
      [
        "default-src 'none'",
        `script-src ${await sha256Source(script)}`,
        `style-src ${await sha256Source(style)}`,
        "connect-src 'self'",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'none'",
      ].join("; "),
    );
    expect(csp).not.toContain("unsafe-inline");
    expect(response.headers.get("x-frame-options")).toBe("DENY");
    expect(response.headers.get("x-content-type-options")).toBe("nosniff");
    expect(response.headers.get("referrer-policy")).toBe("no-referrer");
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(response.headers.get("strict-transport-security")).toBe("max-age=31536000");
  });

  it("has no inline handler or style attribute the policy would block", async () => {
    const html = await (await apiFetch("/device")).text();
    expect(html).not.toMatch(/\son[a-z]+="/);
    expect(html).not.toMatch(/\sstyle="/);
    expect(html).not.toContain("javascript:");
  });

  it("puts only the escaped code in the body, never in the script or the style", async () => {
    const html = await (await apiFetch(`/device?user_code=${encodeURIComponent('"><script>alert(1)</script>')}`)).text();
    expect(html).not.toContain("<script>alert(1)");
    expect(html).toContain("&lt;script&gt;alert(1)");
    expect(/<script>([\s\S]*?)<\/script>/.exec(html)![1]).toBe(DEVICE_PAGE_SCRIPT);
  });

  it("has the headers on every address that serves it, and a hash that changes if the script does", async () => {
    expect((await apiFetch("/device/")).headers.get("content-security-policy")).toContain("script-src 'sha256-");
    const headers = await devicePageHeaders("http://127.0.0.1:8787");
    expect(headers["Strict-Transport-Security"]).toBeUndefined();
    expect(headers["Content-Security-Policy"]).toContain(await sha256Source(DEVICE_PAGE_SCRIPT));
    expect(headers["Content-Security-Policy"]).not.toContain(await sha256Source(DEVICE_PAGE_SCRIPT + " "));
  });
});

describe("the session token", () => {
  const browser = { origin: BASE_URL, "sec-fetch-site": "same-origin", "content-type": "application/json" };

  async function signUp(headers: Record<string, string>) {
    const email = `tok-${crypto.randomUUID()}@example.com`;
    return apiFetch("/api/auth/sign-up/email", {
      method: "POST",
      headers,
      body: JSON.stringify({ email, password: "Password1234!", name: "Tok" }),
    });
  }

  it("is not in the answers a browser gets, but the cookie is", async () => {
    const response = await signUp(browser);
    expect(response.status).toBe(200);
    expect(response.headers.get("set-auth-token")).toBeNull();
    const body = (await response.json()) as Record<string, unknown>;
    expect(body).not.toHaveProperty("token");
    expect((body["user"] as { email: string }).email).toContain("@example.com");
    const cookie = extractSessionCookie(response.headers);
    expect(cookie).toContain("session_token");

    // The session lookup does not hand it out either, and the cookie still works.
    const session = await apiFetch("/api/auth/get-session", { headers: { ...browser, cookie } });
    const lookup = (await session.json()) as { session?: Record<string, unknown>; user?: unknown };
    expect(lookup.user).toBeTruthy();
    expect(lookup.session).toBeTruthy();
    expect(lookup.session).not.toHaveProperty("token");
    expect((await apiFetch("/v1/me", { headers: { cookie, origin: BASE_URL } })).status).toBe(200);
  });

  it("is dropped from sign-in as well, for a request that says it comes from a browser by any header", async () => {
    const email = `tok-${crypto.randomUUID()}@example.com`;
    await apiFetch("/api/auth/sign-up/email", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ email, password: "Password1234!", name: "T" }) });
    for (const marker of [{ origin: BASE_URL }, { "sec-fetch-site": "same-origin", origin: BASE_URL }] as Array<Record<string, string>>) {
      const response = await apiFetch("/api/auth/sign-in/email", {
        method: "POST",
        headers: { "content-type": "application/json", ...marker },
        body: JSON.stringify({ email, password: "Password1234!" }),
      });
      expect(response.status).toBe(200);
      expect(response.headers.get("set-auth-token")).toBeNull();
      expect(await response.json()).not.toHaveProperty("token");
    }
  });

  it("is not in an answer to a request that carries the session cookie, whatever its other headers", async () => {
    const response = await signUp(browser);
    const cookie = extractSessionCookie(response.headers);
    // A browser without Fetch Metadata sends neither Origin nor Sec-Fetch-Site on a same-origin
    // GET, only the cookie.
    const lookup = await apiFetch("/api/auth/get-session", { headers: { cookie } });
    expect(lookup.status).toBe(200);
    expect(lookup.headers.get("set-auth-token")).toBeNull();
    const body = (await lookup.json()) as { session?: Record<string, unknown>; user?: unknown };
    expect(body.user).toBeTruthy();
    expect(body.session).not.toHaveProperty("token");
    // A bearer token alongside the cookie does not bring it back.
    const both = await apiFetch("/api/auth/get-session", { headers: { cookie, authorization: "Bearer x" } });
    const answer = (await both.json()) as { session?: Record<string, unknown> } | null;
    expect(answer?.session ?? {}).not.toHaveProperty("token");
  });

  it("still goes to a client that is not a browser: sign-up, sign-in, and the command line's device-code sign-in", async () => {
    const response = await signUp({ "content-type": "application/json" });
    expect(response.headers.get("set-auth-token")).toBeTruthy();
    expect(((await response.json()) as { token?: string }).token).toBeTruthy();
    const user = await signUpUser(`cli-${crypto.randomUUID()}@example.com`);
    expect(user.bearerToken).toBeTruthy();
    const session = await apiFetch("/api/auth/get-session", { headers: { authorization: `Bearer ${user.bearerToken}` } });
    expect(((await session.json()) as { session: { token?: string } }).session.token).toBeTruthy();
  });
});
