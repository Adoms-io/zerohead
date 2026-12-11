import type { Agent, AdapterKind, HarnessInfo, SignIn } from "../api/types";

/** The adapters that run through an agent tool the owner connects. HTTP and process agents do not. */
export const HARNESS_ADAPTERS: readonly AdapterKind[] = [
  "claude_code",
  "codex",
  "cursor",
  "opencode",
  "pi",
  "antigravity",
];

export function isHarnessAdapter(adapter: AdapterKind): boolean {
  return HARNESS_ADAPTERS.includes(adapter);
}

/** Where the list of agent tools is. */
export const AGENT_TOOLS_PATH = "/settings/agent-tools";

/** "Connect Claude Code first." (the rule's own words, as the server says them). */
export function connectFirst(label: string): string {
  return `Connect ${label} first.`;
}

/** The row of an agent's tool, when it has one. */
export function harnessOf(
  agent: Pick<Agent, "adapter">,
  harnesses: readonly HarnessInfo[] | undefined,
): HarnessInfo | null {
  if (!harnesses || !isHarnessAdapter(agent.adapter)) return null;
  return harnesses.find((h) => h.harness === agent.adapter) ?? null;
}

/**
 * The tool an agent waits for, or null: it has one and it is not connected. Unknown (the list
 * is not loaded, or the computer is too old to have one) is not waiting.
 */
export function waitingFor(
  agent: Pick<Agent, "adapter">,
  harnesses: readonly HarnessInfo[] | undefined,
): HarnessInfo | null {
  const row = harnessOf(agent, harnesses);
  return row && row.state !== "connected" ? row : null;
}

export interface UnconnectedTool {
  harness: HarnessInfo;
  /** The company's active agents that wait for it. */
  agents: Agent[];
}

/** The tools that active agents wait for, one entry each, in the list's order. */
export function unconnectedTools(
  agents: readonly Agent[],
  harnesses: readonly HarnessInfo[] | undefined,
): UnconnectedTool[] {
  if (!harnesses) return [];
  const out: UnconnectedTool[] = [];
  for (const harness of harnesses) {
    if (harness.state === "connected") continue;
    const waiting = agents.filter(
      (agent) => agent.status === "active" && agent.adapter === harness.harness,
    );
    if (waiting.length > 0) out.push({ harness, agents: waiting });
  }
  return out;
}

/** "Ada", "Ada and Bo", "Ada, Bo and Cy". */
export function nameList(names: readonly string[]): string {
  if (names.length <= 1) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}

/** What the state of a tool says, in words. */
export function stateWords(info: HarnessInfo): string {
  if (info.state === "connected") {
    return info.missing ? "Connected, but the program is gone" : "Connected";
  }
  return info.state === "not_connected" ? "Installed, not connected" : "Not installed";
}

/**
 * What Home says under "Claude Code is not connected": who waits and how many runs. With a
 * count: "Ada has 3 runs waiting for Claude Code." Without one: "Ada waits for it and will not
 * start a run."
 */
export function waitingWords(
  label: string,
  agents: readonly Pick<Agent, "id" | "name">[],
  runs: Readonly<Record<string, number>>,
  /** What starts them: "connect it" for a tool, "add a key" for OpenRouter. */
  when = "connect it",
): string {
  const counted = agents.filter((agent) => (runs[agent.id] ?? 0) > 0);
  if (counted.length === 0) {
    return `${nameList(agents.map((a) => a.name))} ${agents.length === 1 ? "waits" : "wait"} for it and will not start a run.`;
  }
  const parts = counted.map((agent) => {
    const n = runs[agent.id] ?? 0;
    return `${agent.name} has ${n} ${n === 1 ? "run" : "runs"}`;
  });
  return `${parts.length === 1 ? parts[0] : nameList(parts)} waiting for ${label}. They start when you ${when}; runs older than 7 days are dropped then.`;
}

/**
 * The line under a tool's name: "Connected · 2.1.4 · signed in", "Installed, not connected",
 * "Not installed". An install in progress, one that failed, and one that finished but left no
 * program zerohead can find say so.
 */
export function toolLine(info: HarnessInfo): string {
  const run = info.install.run;
  if (run?.state === "running") return "Installing…";
  if (info.state === "not_installed") {
    if (run?.state === "succeeded") {
      return "Installed, but zerohead could not find it. Give its full path.";
    }
    if (run?.state === "failed") return "Not installed. The install failed.";
    return "Not installed";
  }
  if (info.state === "connected") {
    if (info.missing) return "Connected, but the program is gone";
    const parts = ["Connected"];
    if (info.version) parts.push(info.version);
    if (info.check?.sign_in === "signed_in") parts.push("signed in");
    if (info.check?.sign_in === "not_signed_in") parts.push("not signed in");
    return parts.join(" · ");
  }
  return "Installed, not connected";
}

export function signInWords(signIn: SignIn): string {
  switch (signIn) {
    case "signed_in":
      return "Signed in";
    case "not_signed_in":
      return "Not signed in";
    case "unknown":
      return "Sign-in not known";
  }
}

/** The program's own name for the sign-in step, for the line that says what to do. */
export function signInAdvice(info: HarnessInfo): string | null {
  if (info.check?.sign_in !== "not_signed_in") return null;
  return `Not signed in. Open ${info.program} once in a terminal and sign in. Agents cannot sign in for you.`;
}
