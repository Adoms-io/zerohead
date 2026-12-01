import { describe, expect, it } from "vitest";
import type { Agent, HarnessInfo } from "../api/types";
import {
  connectFirst,
  isHarnessAdapter,
  nameList,
  signInAdvice,
  stateWords,
  unconnectedTools,
  waitingFor,
} from "./harness";

function tool(over: Partial<HarnessInfo> & Pick<HarnessInfo, "harness">): HarnessInfo {
  return {
    label: over.harness,
    program: over.harness,
    state: "not_installed",
    install: { supported: true, command: "curl x | bash", vendor_url: "https://v.test" },
    ...over,
  } as HarnessInfo;
}

function agent(id: string, adapter: Agent["adapter"], status: Agent["status"] = "active"): Agent {
  return { id, name: id, adapter, status } as unknown as Agent;
}

describe("agent tools", () => {
  it("only five adapters run through a tool", () => {
    for (const a of ["claude_code", "codex", "cursor", "opencode", "pi"] as const) {
      expect(isHarnessAdapter(a)).toBe(true);
    }
    expect(isHarnessAdapter("http")).toBe(false);
    expect(isHarnessAdapter("process")).toBe(false);
  });

  it("an agent waits only for a tool that is known and not connected", () => {
    const list = [
      tool({ harness: "claude_code", state: "not_connected" }),
      tool({ harness: "codex", state: "connected" }),
    ];
    expect(waitingFor(agent("a", "claude_code"), list)?.harness).toBe("claude_code");
    expect(waitingFor(agent("a", "codex"), list)).toBeNull();
    expect(waitingFor(agent("a", "http"), list)).toBeNull();
    // Not loaded, or an older computer: not waiting.
    expect(waitingFor(agent("a", "claude_code"), undefined)).toBeNull();
  });

  it("lists each unconnected tool once, with its active agents", () => {
    const list = [
      tool({ harness: "claude_code", state: "not_installed" }),
      tool({ harness: "codex", state: "not_connected" }),
      tool({ harness: "pi", state: "not_connected" }),
    ];
    const found = unconnectedTools(
      [agent("a", "claude_code"), agent("b", "claude_code"), agent("c", "codex", "paused")],
      list,
    );
    expect(found.map((f) => f.harness.harness)).toEqual(["claude_code"]);
    expect(found[0]!.agents.map((x) => x.id)).toEqual(["a", "b"]);
    expect(unconnectedTools([agent("a", "claude_code")], undefined)).toEqual([]);
  });

  it("says things in plain words", () => {
    expect(connectFirst("Claude Code")).toBe("Connect Claude Code first.");
    expect(nameList(["Ada"])).toBe("Ada");
    expect(nameList(["Ada", "Bo"])).toBe("Ada and Bo");
    expect(nameList(["Ada", "Bo", "Cy"])).toBe("Ada, Bo and Cy");
    expect(stateWords(tool({ harness: "pi", state: "connected", missing: true }))).toMatch(/gone/);
    expect(stateWords(tool({ harness: "pi", state: "not_connected" }))).toBe(
      "Installed, not connected",
    );
    const signedOut = tool({
      harness: "codex",
      program: "codex",
      check: { sign_in: "not_signed_in", checked_at: 1, version: "1" } as HarnessInfo["check"],
    });
    expect(signInAdvice(signedOut)).toContain("Open codex once");
    expect(signInAdvice(tool({ harness: "codex" }))).toBeNull();
  });
});
