import { Link } from "react-router";
import { Bot } from "lucide-react";
import { useHarnesses } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasHarnesses } from "../../api/serverInfo";
import { Card } from "../../components/ui";
import { AGENT_TOOLS_PATH } from "../../lib/harness";

/** The agent tools in one line, with the way to the list. Left out on a computer that has none. */
export function AgentToolsSummaryCard() {
  const { connection } = useApi();
  const tools = useHarnesses();
  if (!hasHarnesses(connection.server)) return null;
  const list = tools.data ?? [];
  const connected = list.filter((tool) => tool.state === "connected").length;
  return (
    <Card id="agent-tools" className="space-y-2 p-4" data-testid="agent-tools-summary">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <Bot className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          Agent tools
        </h2>
        <Link
          to={AGENT_TOOLS_PATH}
          className="inline-flex min-h-11 items-center text-sm text-[var(--text)] underline sm:min-h-9"
        >
          Open the list
        </Link>
      </div>
      <p className="text-xs text-[var(--text-secondary)]">
        {tools.data === undefined
          ? "Claude Code, Codex, Cursor, OpenCode, Pi and Antigravity run your agents once you connect them."
          : connected === 0
            ? "No agent tool is connected, so no agent runs. Connect the ones you use."
            : `${connected} of ${list.length} agent tools are connected. Only a connected tool runs agents.`}
      </p>
    </Card>
  );
}
