import type { Env } from "./env.js";
import { ConnectError, errorResponse } from "./errors.js";

/**
 * The hosted web app (built from `web/` with `pnpm --dir web build:hosted`), served from the
 * service's own address. It is the only place the app runs, and the owner trusts it with the
 * keys of their device, so every response that carries it says what the page may do.
 */

/** Paths the service answers itself. Nothing below them is ever the app. */
const SERVICE_PREFIXES = ["/v1/", "/api/", "/.well-known/"];

/**
 * The page may load scripts, styles, fonts, images, its manifest and its service worker only
 * from its own address, and connect only there (the API and the relay socket). It has no inline
 * script and no `eval`, cannot be shown inside another page, and cannot be turned into a base
 * for other addresses or post a form anywhere else.
 */
export function contentSecurityPolicy(origin: string): string {
  const socket = origin.replace(/^http/, "ws");
  return [
    "default-src 'none'",
    "script-src 'self'",
    "style-src 'self'",
    "img-src 'self'",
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

export function appHeaders(url: URL): Record<string, string> {
  return {
    "Content-Security-Policy": contentSecurityPolicy(url.origin),
    "X-Content-Type-Options": "nosniff",
    "Referrer-Policy": "no-referrer",
    "X-Frame-Options": "DENY",
    "Permissions-Policy": "camera=(), microphone=(), geolocation=(), payment=(), usb=()",
    "Cross-Origin-Opener-Policy": "same-origin",
    "Cross-Origin-Resource-Policy": "same-origin",
    // The page, the manifest and the service worker are always fetched fresh, so the hosted app
    // is always the latest. Only hashed files are kept.
    "Cache-Control": isHashed(url.pathname) ? "public, max-age=31536000, immutable" : "no-store",
  };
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
  let response = await env.ASSETS.fetch(request);
  if (response.status === 404 && isPageNavigation(request)) {
    // An address inside the app (the app's own router knows it): the app's page.
    response = await env.ASSETS.fetch(new Request(`${url.origin}/`, request));
  }
  const headers = new Headers(response.headers);
  for (const [name, value] of Object.entries(appHeaders(url))) headers.set(name, value);
  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers,
  });
}
