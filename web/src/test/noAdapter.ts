import { afterEach, beforeEach } from "vitest";
import { AVAILABLE_KINDS } from "../lib/agentSettings";
import type { AdapterKind } from "../api/types";

/**
 * For the tests of how the app treats a kind that exists before its adapter. Every kind has an
 * adapter today, so a test stands one in: call this inside a `describe`, and for each test in it
 * the kind is not one that has an adapter. Put back after each test.
 */
export function withoutAdapter(kind: AdapterKind): void {
  const kinds = AVAILABLE_KINDS as AdapterKind[];
  let at = -1;
  beforeEach(() => {
    at = kinds.indexOf(kind);
    if (at >= 0) kinds.splice(at, 1);
  });
  afterEach(() => {
    if (at >= 0 && !kinds.includes(kind)) kinds.splice(at, 0, kind);
  });
}
