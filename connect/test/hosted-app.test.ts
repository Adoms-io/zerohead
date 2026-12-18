import { describe, expect, it } from "vitest";
import { appHeaders, contentSecurityPolicy } from "../src/hosted-app.js";
import { BASE_URL } from "./helpers.js";
import { env, exports } from "cloudflare:workers";

const navigate = { "Sec-Fetch-Mode": "navigate", Accept: "text/html" };

async function get(path: string, headers: Record<string, string> = {}) {
  return exports.default.fetch(new Request(`${BASE_URL}${path}`, { headers }));
}

describe("the hosted app", () => {
  it("serves the app's page for an address inside the app", async () => {
    for (const path of ["/", "/tasks", "/settings", "/approvals/abc", "/memory/page/notes/readme.md"]) {
      const response = await get(path, navigate);
      expect(response.status, path).toBe(200);
      expect(await response.text(), path).toContain('<div id="root">');
    }
  });

  it("serves the app's files", async () => {
    const script = await get("/assets/index-Abc123xyz.js");
    expect(script.status).toBe(200);
    expect(await script.text()).toContain("fixture");
    expect((await get("/sw.js")).status).toBe(200);
    expect((await get("/manifest.webmanifest")).status).toBe(200);
  });

  it("does not turn a missing file into the app's page", async () => {
    const response = await get("/assets/missing-Abc123xyz.js");
    expect(response.status).toBe(404);
    expect(await response.text()).not.toContain('<div id="root">');
    // A page address with a dot in it (a memory page) is still the app.
    const page = await get("/memory/page/notes/readme.md", { Accept: "text/html" });
    expect(await page.text()).toContain('<div id="root">');
  });

  it("never shadows the service's own routes", async () => {
    const health = await get("/health", navigate);
    expect(await health.json()).toEqual({ ok: true, service: "zerohead-connect" });

    const jwks = await get("/.well-known/jwks.json", navigate);
    expect(((await jwks.json()) as { keys: unknown[] }).keys.length).toBeGreaterThan(0);

    const device = await get("/device?user_code=ABCD1234", navigate);
    expect(device.status).toBe(200);
    expect(await device.text()).toContain("Approve Computer");

    const vapid = await get("/v1/push/vapid-public-key", navigate);
    expect(((await vapid.json()) as { vapid_public_key: string }).vapid_public_key).toHaveLength(87);

    // An account route and a /v1 route answer as the service, not with the app.
    const session = await get("/api/auth/get-session", navigate);
    expect(session.headers.get("content-type")).not.toContain("text/html");
    const me = await get("/v1/me", navigate);
    expect(me.status).toBe(401);
    expect(((await me.json()) as { error: { code: string } }).error.code).toBe("unauthenticated");

    // A relay socket address without an upgrade is the service's refusal.
    const relay = await get("/v1/relay/device/abc?device_id=x", navigate);
    expect(relay.status).toBe(426);
  });

  it("answers an address of the service that does not exist with the service's error, not the app", async () => {
    for (const path of ["/v1/nothing", "/api/nothing", "/.well-known/nothing"]) {
      const response = await get(path, navigate);
      expect(response.status, path).toBe(404);
      expect(((await response.json()) as { error: { code: string } }).error.code).toBe("not_found");
    }
  });

  it("refuses to change anything through the app's addresses", async () => {
    const response = await exports.default.fetch(new Request(`${BASE_URL}/tasks`, { method: "POST", body: "x" }));
    expect(response.status).toBe(405);
  });

  it("puts the policy and the other headers on every response that carries the app", async () => {
    const paths = ["/", "/tasks", "/assets/index-Abc123xyz.js", "/sw.js", "/manifest.webmanifest", "/assets/missing-Abc123xyz.js"];
    for (const path of paths) {
      const response = await get(path, navigate);
      const csp = response.headers.get("content-security-policy") ?? "";
      const nonce = /'nonce-([^']+)'/.exec(csp)?.[1];
      const isPage = (response.headers.get("content-type") ?? "").includes("text/html");
      expect(csp, path).toBe(contentSecurityPolicy(BASE_URL, isPage ? nonce : undefined));
      expect(Boolean(nonce), path).toBe(isPage);
      expect(response.headers.get("x-content-type-options"), path).toBe("nosniff");
      expect(response.headers.get("referrer-policy"), path).toBe("no-referrer");
      expect(response.headers.get("x-frame-options"), path).toBe("DENY");
      expect(response.headers.get("permissions-policy"), path).toBe(
        "camera=(), microphone=(self), geolocation=(), payment=(), usb=()",
      );
      expect(csp, path).toContain("frame-ancestors 'none'");
    }
  });

  it("gives each page its own nonce for styles, in the policy and in the page, and never the same twice", async () => {
    const seen = new Set<string>();
    for (const path of ["/", "/", "/tasks", "/settings"]) {
      const response = await get(path, navigate);
      const nonce = /style-src 'self' 'nonce-([A-Za-z0-9_-]{24})'/.exec(response.headers.get("content-security-policy") ?? "")?.[1];
      expect(nonce, path).toBeTruthy();
      const body = await response.text();
      expect(body).toContain(`<meta name="csp-nonce" content="${nonce}" />`);
      expect(body).not.toContain("__CSP_NONCE__");
      seen.add(nonce!);
    }
    expect(seen.size).toBe(4);
    // Scripts never get one: only what the app's dialogs need.
    expect((await get("/", navigate)).headers.get("content-security-policy")).toMatch(/script-src 'self';/);
  });

  it("allows nothing but its own address", () => {
    const csp = contentSecurityPolicy("https://connect.example");
    const directives = Object.fromEntries(csp.split("; ").map((d) => [d.split(" ")[0], d.split(" ").slice(1)]));
    expect(directives["default-src"]).toEqual(["'none'"]);
    for (const name of ["script-src", "style-src", "font-src", "manifest-src", "worker-src"]) {
      expect(directives[name], name).toEqual(["'self'"]);
    }
    expect(directives["img-src"]).toEqual(["'self'", "blob:"]);
    expect(directives["media-src"]).toEqual(["'self'", "blob:"]);
    expect(directives["connect-src"]).toEqual(["'self'", "wss://connect.example"]);
    expect(directives["form-action"]).toEqual(["'self'"]);
    expect(directives["object-src"]).toEqual(["'none'"]);
    expect(directives["base-uri"]).toEqual(["'none'"]);
    expect(directives["frame-ancestors"]).toEqual(["'none'"]);
    expect(csp).not.toContain("unsafe-inline");
    expect(csp).not.toContain("unsafe-eval");
    expect(csp).not.toContain("data:");
    expect(csp).not.toContain("*");
    expect(contentSecurityPolicy("https://connect.example", "abc")).toContain("style-src 'self' 'nonce-abc'");
    // On a loopback address the socket is plain ws, and only to that same address.
    expect(contentSecurityPolicy("http://127.0.0.1:8787")).toContain("connect-src 'self' ws://127.0.0.1:8787");
  });

  it("never keeps the page, and keeps hashed files for a year", async () => {
    expect((await get("/", navigate)).headers.get("cache-control")).toBe("no-store");
    expect((await get("/tasks", navigate)).headers.get("cache-control")).toBe("no-store");
    expect((await get("/sw.js")).headers.get("cache-control")).toBe("no-store");
    expect((await get("/manifest.webmanifest")).headers.get("cache-control")).toBe("no-store");
    expect((await get("/assets/index-Abc123xyz.js")).headers.get("cache-control")).toBe(
      "public, max-age=31536000, immutable",
    );
    expect((await get("/assets/index-Qrs456tuv.css")).headers.get("cache-control")).toContain("immutable");
    // What was not found is never kept: not the 404, and not the app's page standing in for a file.
    expect((await get("/assets/missing-Abc123xyz.js")).headers.get("cache-control")).toBe("no-store");
    const stood = await get("/assets/missing-Abc123xyz.js", navigate);
    expect(await stood.text()).toContain('<div id="root">');
    expect(stood.headers.get("cache-control")).toBe("no-store");
    expect(appHeaders("https://x.test", { immutable: true })["Cache-Control"]).toContain("immutable");
    expect(appHeaders("https://x.test")["Cache-Control"]).toBe("no-store");
  });

  it("still refuses a /v1 request from another origin", async () => {
    const foreign = await get("/v1/computers", { Origin: "https://evil.example", "Sec-Fetch-Site": "cross-site" });
    expect(foreign.status).toBe(403);
    expect(((await foreign.json()) as { error: { code: string } }).error.code).toBe("invalid_origin");
    const sameOriginPage = await get("/v1/computers", { Origin: BASE_URL, "Sec-Fetch-Site": "same-origin" });
    expect(sameOriginPage.status).toBe(401);
  });
});

describe("the edges of serving the app", () => {
  it("keeps the service's routes with a trailing slash", async () => {
    const device = await get("/device/?user_code=ABCD1234", navigate);
    expect(await device.text()).toContain("Approve Computer");
    const health = await get("/health/", navigate);
    expect(await health.json()).toEqual({ ok: true, service: "zerohead-connect" });
    const jwks = await get("/.well-known/jwks.json/", navigate);
    expect(((await jwks.json()) as { keys: unknown[] }).keys.length).toBeGreaterThan(0);
  });

  it("sends a page without the asset's ETag, and never answers a conditional request with a 304", async () => {
    const stored = await env.ASSETS.fetch(new Request(`${BASE_URL}/`));
    const etag = stored.headers.get("etag");
    expect(etag).toBeTruthy();
    const page = await get("/", navigate);
    expect(page.headers.get("etag")).toBeNull();
    for (const conditional of [{ "If-None-Match": etag! }, { "If-None-Match": "*" }, { "If-Modified-Since": new Date(Date.now() + 1e9).toUTCString() }] as Array<Record<string, string>>) {
      const again = await get("/", { ...navigate, ...conditional });
      expect(again.status).toBe(200);
      expect(await again.text()).toContain('<div id="root">');
    }
    const deep = await get("/tasks", { ...navigate, "If-None-Match": etag! });
    expect(deep.status).toBe(200);
  });

  it("asks browsers to keep using https, when the service runs on https", async () => {
    expect((await get("/", navigate)).headers.get("strict-transport-security")).toBe("max-age=31536000");
    expect((await get("/assets/index-Abc123xyz.js")).headers.get("strict-transport-security")).toBe("max-age=31536000");
    expect(appHeaders("https://connect.example")["Strict-Transport-Security"]).toBe("max-age=31536000");
    expect(appHeaders("http://127.0.0.1:8787")["Strict-Transport-Security"]).toBeUndefined();
  });
});
