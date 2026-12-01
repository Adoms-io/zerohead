import type { HarnessInfo } from "../api/types";

const LABELS: Record<string, [string, string]> = {
  claude_code: ["Claude Code", "claude"],
  codex: ["Codex", "codex"],
  cursor: ["Cursor", "cursor-agent"],
  opencode: ["OpenCode", "opencode"],
  pi: ["Pi", "pi"],
};

/** One row of `harness.list`, not installed unless a test says otherwise. */
export function tool(harness: HarnessInfo["harness"], over: Partial<HarnessInfo> = {}): HarnessInfo {
  const [label, program] = LABELS[harness]!;
  return {
    harness,
    label,
    program,
    state: "not_installed",
    install: {
      supported: true,
      command: `curl -fsSL https://vendor.test/${program}/install.sh | bash`,
      vendor_url: `https://vendor.test/${program}`,
    },
    ...over,
  } as HarnessInfo;
}

/** The five tools: Claude Code connected, Codex found but not connected, the rest not installed. */
export function fiveTools(): HarnessInfo[] {
  return [
    tool("claude_code", {
      state: "connected",
      path: "/home/me/.local/bin/claude",
      version: "2.1.332 (Claude Code)",
      connected_at: 1,
      check: { version: "2.1.332 (Claude Code)", sign_in: "signed_in", checked_at: 1 },
    }),
    tool("codex", { state: "not_connected", path: "/usr/bin/codex" }),
    tool("cursor"),
    tool("opencode"),
    tool("pi"),
  ];
}
