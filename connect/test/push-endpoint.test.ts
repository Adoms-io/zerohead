import { describe, expect, it } from "vitest";
import { ConnectError } from "../src/errors.js";
import { validatePushEndpoint } from "../src/push/endpoint.js";

function code(fn: () => unknown): string {
  try {
    fn();
  } catch (err) {
    expect(err).toBeInstanceOf(ConnectError);
    return (err as ConnectError).code;
  }
  throw new Error("expected validatePushEndpoint to throw");
}

describe("validatePushEndpoint loopback flag", () => {
  const loopback = [
    "http://127.0.0.1:9/push/abc",
    "http://localhost:8787/wpush",
    "http://[::1]:9443/push",
  ];

  it("rejects loopback, http, and custom ports when the flag is off", () => {
    for (const endpoint of loopback) {
      expect(code(() => validatePushEndpoint(endpoint))).toBe("invalid_push_endpoint");
      expect(code(() => validatePushEndpoint(endpoint, undefined, false))).toBe(
        "invalid_push_endpoint",
      );
    }
    expect(code(() => validatePushEndpoint("https://127.0.0.1/internal", undefined, true))).toBe(
      "invalid_push_endpoint",
    );
  });

  it("accepts only loopback http with an explicit port when the flag is on", () => {
    for (const endpoint of loopback) {
      const accepted = validatePushEndpoint(endpoint, undefined, true);
      expect(accepted.startsWith("http://")).toBe(true);
    }
    const rejected = [
      "http://127.0.0.1/push",
      "http://localhost/push",
      "http://[::1]/push",
      "http://user:pw@127.0.0.1:9/push",
      "http://evil.example:9/push",
      "http://127.0.0.1.evil.example:9/push",
      "https://127.0.0.1/push",
      "https://fcm.googleapis.com:8443/fcm/send/x",
    ];
    for (const endpoint of rejected) {
      expect(code(() => validatePushEndpoint(endpoint, undefined, true))).toBe(
        "invalid_push_endpoint",
      );
    }
    expect(
      validatePushEndpoint("https://fcm.googleapis.com/fcm/send/abc", undefined, true),
    ).toContain("fcm.googleapis.com");
  });
});
