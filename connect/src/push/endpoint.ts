import { ConnectError } from "../errors.js";

/**
 * Exact hostnames of recognized browser Web Push services.
 * Extend this list when adding support for new push providers.
 */
export const PUSH_ALLOWED_EXACT_HOSTS: readonly string[] = [
  "fcm.googleapis.com",
  "updates.push.services.mozilla.com",
];

/**
 * Hostname suffixes of recognized browser Web Push services.
 * Each entry begins with a leading dot so only genuine subdomains match.
 */
export const PUSH_ALLOWED_HOST_SUFFIXES: readonly string[] = [
  ".push.apple.com",
  ".notify.windows.com",
];

const MAX_PUSH_ENDPOINT_LENGTH = 2048;

function parseExtraAllowedHosts(raw: string | undefined): {
  exact: string[];
  suffixes: string[];
} {
  const exact: string[] = [];
  const suffixes: string[] = [];
  if (!raw) {
    return { exact, suffixes };
  }
  for (const part of raw.split(",")) {
    const entry = part.trim().toLowerCase();
    if (!entry) continue;
    if (entry.startsWith(".")) {
      if (entry.length > 1) {
        suffixes.push(entry);
      }
    } else {
      exact.push(entry);
    }
  }
  return { exact, suffixes };
}

function matchesSuffix(host: string, suffix: string): boolean {
  if (!host.endsWith(suffix)) return false;
  const prefix = host.slice(0, host.length - suffix.length);
  return prefix.length > 0 && !prefix.endsWith(".") && !prefix.startsWith(".");
}

export function isAllowedPushHost(
  hostname: string,
  extraAllowedHostsRaw?: string,
): boolean {
  const host = hostname.toLowerCase();
  if (host.length === 0 || host.endsWith(".")) {
    return false;
  }

  for (const allowed of PUSH_ALLOWED_EXACT_HOSTS) {
    if (host === allowed) return true;
  }
  for (const suffix of PUSH_ALLOWED_HOST_SUFFIXES) {
    if (matchesSuffix(host, suffix)) return true;
  }

  const extra = parseExtraAllowedHosts(extraAllowedHostsRaw);
  for (const allowed of extra.exact) {
    if (host === allowed) return true;
  }
  for (const suffix of extra.suffixes) {
    if (matchesSuffix(host, suffix)) return true;
  }

  return false;
}

/** True only when the local interop flag is explicitly enabled. */
export function allowPushLoopback(raw: string | undefined): boolean {
  return raw === "1" || raw === "true";
}

function isLoopbackHttp(url: URL): boolean {
  if (url.protocol !== "http:" || url.port === "") return false;
  const host = url.hostname.toLowerCase();
  return host === "127.0.0.1" || host === "localhost" || host === "::1" || host === "[::1]";
}

/**
 * Validates that a push subscription endpoint is an HTTPS URL targeting an
 * allowlisted browser push service on the default HTTPS port (443) with no
 * embedded credentials.
 *
 * When `allowLoopback` is true, `http://127.0.0.1`, `http://localhost`, and
 * `http://[::1]` with an explicit port are also accepted. The default remains
 * the public https allowlist. Production leaves the flag unset.
 */
export function validatePushEndpoint(
  raw: unknown,
  extraAllowedHostsRaw?: string,
  allowLoopback = false,
): string {
  if (
    typeof raw !== "string" ||
    raw.trim().length === 0 ||
    raw.length > MAX_PUSH_ENDPOINT_LENGTH
  ) {
    throw new ConnectError(
      400,
      "invalid_push_endpoint",
      "endpoint must be a valid https URL on an allowed push service",
    );
  }

  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new ConnectError(
      400,
      "invalid_push_endpoint",
      "endpoint must be a valid https URL on an allowed push service",
    );
  }

  if (url.username !== "" || url.password !== "") {
    throw new ConnectError(
      400,
      "invalid_push_endpoint",
      "Push subscription endpoint must not include credentials",
    );
  }

  if (allowLoopback && isLoopbackHttp(url)) {
    return url.toString();
  }

  if (url.protocol !== "https:") {
    throw new ConnectError(
      400,
      "invalid_push_endpoint",
      "Push subscription endpoint must use https",
    );
  }

  if (url.port !== "") {
    throw new ConnectError(
      400,
      "invalid_push_endpoint",
      "Push subscription endpoint must use the default HTTPS port (443)",
    );
  }

  if (!isAllowedPushHost(url.hostname, extraAllowedHostsRaw)) {
    throw new ConnectError(
      400,
      "invalid_push_endpoint",
      "Push subscription endpoint host is not on the allowed push service list",
    );
  }

  return url.toString();
}
