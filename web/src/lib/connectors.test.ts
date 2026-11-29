import { describe, expect, it } from "vitest";
import type { Approval } from "../api/types";
import {
  capOutsideText,
  describeApproval,
  describeScope,
  describeTestFailure,
  externalState,
  needsApproval,
  parseToolNames,
} from "./connectors";

describe("connector helpers", () => {
  it("cuts outside text to one line of plain characters", () => {
    expect(capOutsideText("a\n\n  b\tc")).toBe("a b c");
    const cut = capOutsideText("x".repeat(1000));
    expect(cut).toHaveLength(280);
    expect(cut.endsWith("…")).toBe(true);
  });

  it("follows the approval rule the way the server does, including for a tool added later", () => {
    expect(needsApproval({ type: "always" }, "x")).toBe(true);
    expect(needsApproval({ type: "never" }, "x")).toBe(false);
    expect(needsApproval({ type: "only", tools: ["a"] }, "a")).toBe(true);
    expect(needsApproval({ type: "only", tools: ["a"] }, "new")).toBe(false);
    expect(needsApproval({ type: "all_except", tools: ["a"] }, "a")).toBe(false);
    expect(needsApproval({ type: "all_except", tools: ["a"] }, "new")).toBe(true);
    expect(describeApproval({ type: "all_except", tools: ["a", "b"] })).toBe(
      "Everything needs your approval except: a, b.",
    );
    expect(describeApproval({ type: "always" })).toBe("Every call needs your approval.");
  });

  it("describes a scope and parses typed tool names", () => {
    expect(describeScope({ type: "connector" })).toBe("Every tool");
    expect(describeScope({ type: "tools", tools: ["a", "b"] })).toBe("Only a, b");
    expect(parseToolNames(" echo, headers  echo ,, ")).toEqual(["echo", "headers"]);
    expect(parseToolNames("")).toEqual([]);
  });

  it("puts a failure in words", () => {
    expect(describeTestFailure({ kind: "timed_out", stage: "connect", detail: "" })).toBe(
      "The server took too long.",
    );
    expect(describeTestFailure({ kind: "other", stage: "call", detail: "x" })).toBe(
      "The test failed. x",
    );
  });

  it("tells where an outside call's approval stands", () => {
    const base = {
      id: "a",
      status: "pending",
      external: {
        connector_id: "c",
        connector_name: "n",
        tool: "t",
        exposed_name: "x_n_t",
        arguments_summary: "",
        arguments_digest: "d",
      },
    } as unknown as Approval;
    const now = 1_000_000;
    expect(externalState({ ...base, external: undefined }, now)).toBeNull();
    expect(externalState(base, now)).toBe("waiting");
    expect(externalState({ ...base, status: "rejected" }, now)).toBe("rejected");
    const approved = { ...base, status: "approved" } as Approval;
    expect(externalState({ ...approved, external: { ...base.external!, expires_at: now + 1 } }, now)).toBe("ready");
    expect(externalState({ ...approved, external: { ...base.external!, expires_at: now - 1 } }, now)).toBe("expired");
    expect(externalState({ ...approved, external: { ...base.external!, used_at: 5, expires_at: now + 1 } }, now)).toBe("used");
  });
});
