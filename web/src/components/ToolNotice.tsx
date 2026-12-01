import { Link } from "react-router";
import { useHarnesses } from "../api/hooks";
import type { AdapterKind } from "../api/types";
import { AGENT_TOOLS_PATH, connectFirst, waitingFor } from "../lib/harness";

/**
 * "Connect Claude Code first." with the way to the list, where an agent's tool is not connected
 * and so no run starts: Run now, the agent's page and the agent form. Nothing when the tool is
 * connected, or when the computer has no agent tools to ask about.
 */
export function useToolWaiting(adapter: AdapterKind | undefined) {
  const tools = useHarnesses();
  return adapter ? waitingFor({ adapter }, tools.data) : null;
}

export function ToolNotice({
  adapter,
  who,
  className = "",
}: {
  adapter: AdapterKind;
  /** What waits, for the sentence: "Ada", or "This agent". */
  who: string;
  className?: string;
}) {
  const tool = useToolWaiting(adapter);
  if (!tool) return null;
  return (
    <p
      className={`text-xs text-[var(--text-secondary)] ${className}`}
      data-testid="tool-notice"
      role="status"
    >
      <b className="font-semibold text-[var(--text)]">{connectFirst(tool.label)}</b> {who} starts no
      run until it is connected.{" "}
      <Link to={AGENT_TOOLS_PATH} className="underline">
        Open Agent tools
      </Link>
    </p>
  );
}
