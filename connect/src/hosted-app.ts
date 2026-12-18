import type { Env } from "./env.js";
import { getIssuer } from "./env.js";
import { ConnectError, errorResponse } from "./errors.js";

/**
 * The hosted web app (built from `web/` with `pnpm --dir web build:hosted`), served from the
 * service's own address. It is the only place the app runs, and the owner trusts it with the
 * keys of their device, so every response that carries it says what the page may do.
 */

/** Sent when the service runs on https: the browser keeps using https for it for a year. */
export const HSTS = "max-age=31536000";

/** Paths the service answers itself. Nothing below them is ever the app. */
const SERVICE_PREFIXES = ["/v1/", "/api/", "/.well-known/"];

/**
 * The page may load scripts, styles, fonts, images, its manifest and its service worker only
 * from its own address, and connect only there (the API and the relay socket). It has no inline
 * script and no `eval`, cannot be shown inside another page, and cannot be turned into a base
 * for other addresses or post a form anywhere else.
 *
 * The one thing beyond that is a nonce for styles, on the page only. The dialogs and menus of
 * the app (Radix) lock page scrolling by adding a small `<style>` element when they open, and
 * that library puts the page's nonce on it. A nonce is made for each response and is not
 * guessable, and the page cannot run a script of its own to use it, so this lets in exactly
 * those elements and nothing else.
 */
export function contentSecurityPolicy(origin: string, nonce?: string): string {
  const socket = origin.replace(/^http/, "ws");
  return [
    "default-src 'none'",
    "script-src 'self'",
    nonce ? `style-src 'self' 'nonce-${nonce}'` : "style-src 'self'",
    "img-src 'self' blob:",
    "media-src 'self' blob:",
    "font-src 'self'",
    // `'self'` covers the WebSocket in current browsers; the explicit address covers the rest.
    `connect-src 'self' ${socket}`,
    "manifest-src 'self'",
    "worker-src 'self'",
    "base-uri 'none'",
    "form-action 'self'",
    "frame-ancestors 'none'",
    "object-src 'none'",
  ].join("; ");
}

/** Files with a hash in their name never change, so they are kept for a year. */
function isHashed(pathname: string): boolean {
  return /^\/assets\/[^/]+-[A-Za-z0-9_-]{6,}\.[a-z0-9]+$/.test(pathname);
}

/**
 * `origin` is the service's own address (`BETTER_AUTH_URL`), not what a proxy in front of it
 * says: it is the address the owner trusts, and the one the Origin checks use.
 */
export function appHeaders(
  origin: string,
  options: { nonce?: string; immutable?: boolean } = {},
): Record<string, string> {
  return {
    "Content-Security-Policy": contentSecurityPolicy(origin, options.nonce),
    "X-Content-Type-Options": "nosniff",
    "Referrer-Policy": "no-referrer",
    "X-Frame-Options": "DENY",
    "Permissions-Policy": "camera=(), microphone=(self), geolocation=(), payment=(), usb=()",
    "Cross-Origin-Opener-Policy": "same-origin",
    "Cross-Origin-Resource-Policy": "same-origin",
    ...(origin.startsWith("https:") ? { "Strict-Transport-Security": HSTS } : {}),
    // The page, the manifest and the service worker are always fetched fresh, so the hosted app
    // is always the latest. Only a hashed file that was really found is kept: a missing chunk
    // during a rollout (a 404, or the app's page standing in for it) must not stick for a year.
    "Cache-Control": options.immutable ? "public, max-age=31536000, immutable" : "no-store",
  };
}

/** What `web/vite.config.ts` puts in the page's `<meta name="csp-nonce">`. */
const NONCE_PLACEHOLDER = "__CSP_NONCE__";

function randomNonce(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(18));
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_");
}

/** The browser is asking for a page, not for a script or an image that is not there. */
function isPageNavigation(request: Request): boolean {
  return (
    request.headers.get("sec-fetch-mode") === "navigate" ||
    (request.headers.get("accept") ?? "").includes("text/html")
  );
}

/** Serves the app: the file that was asked for, or the app's page for any address inside the app. */
export async function serveApp(request: Request, env: Env): Promise<Response> {
  const url = new URL(request.url);
  if (SERVICE_PREFIXES.some((prefix) => url.pathname.startsWith(prefix))) {
    // An address of the service that does not exist is not a page of the app.
    return errorResponse(new ConnectError(404, "not_found", "Not found"));
  }
  if (request.method !== "GET" && request.method !== "HEAD") {
    return errorResponse(new ConnectError(405, "method_not_allowed", "Method not allowed"));
  }
  // Never a `304`: a page carries a nonce that is new each time, so it is always sent whole.
  const plain = new Request(request);
  plain.headers.delete("if-none-match");
  plain.headers.delete("if-modified-since");
  let response = await env.ASSETS.fetch(plain);
  if (response.status === 404 && isPageNavigation(request)) {
    // An address inside the app (the app's own router knows it): the app's page.
    response = await env.ASSETS.fetch(new Request(`${url.origin}/`, plain));
  }
  const headers = new Headers(response.headers);
  // The page carries a fresh nonce, in its policy and in a <meta> element the app reads once.
  const isPage = (headers.get("content-type") ?? "").includes("text/html");
  const nonce = isPage ? randomNonce() : undefined;
  // The asset's ETag is for the file as stored, not for a page with its own nonce.
  if (isPage) headers.delete("etag");
  const immutable = response.status === 200 && !isPage && isHashed(url.pathname);
  for (const [name, value] of Object.entries(appHeaders(new URL(getIssuer(env)).origin, { nonce, immutable }))) {
    headers.set(name, value);
  }
  if (nonce && request.method === "GET") {
    return new Response((await response.text()).replaceAll(NONCE_PLACEHOLDER, nonce), {
      status: response.status,
      statusText: response.statusText,
      headers,
    });
  }
  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers,
  });
}
