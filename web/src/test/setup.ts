import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";

// In Vitest's jsdom environment, AbortController/AbortSignal come from jsdom
// while Request comes from Node's undici, causing `new Request(url, { signal })`
// inside React Router v7's data router to throw a cross-realm TypeError.
// Feature-detect this mismatch and omit the incompatible signal in tests.
const NativeRequest = globalThis.Request;
if (typeof NativeRequest === "function") {
  let signalMismatch = false;
  try {
    new NativeRequest("http://localhost/", {
      signal: new AbortController().signal,
    });
  } catch {
    signalMismatch = true;
  }
  if (signalMismatch) {
    const PatchedRequest = class extends NativeRequest {
      constructor(input: RequestInfo | URL, init?: RequestInit) {
        if (init && "signal" in init) {
          const { signal: _foreignSignal, ...rest } = init;
          super(input, rest);
        } else {
          super(input, init);
        }
      }
    };
    Object.defineProperty(globalThis, "Request", {
      configurable: true,
      writable: true,
      value: PatchedRequest,
    });
  }
}

afterEach(() => {
  cleanup();
});
