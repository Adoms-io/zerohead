import { useMemo } from "react";
import { useParams } from "react-router";
import { useAgent } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasIndependentAgents } from "../../api/serverInfo";
import { MemoryScopeContext, agentMemoryScope } from "../../lib/memoryScope";
import { agentDisplayName } from "../../lib/team";
import { MemoryLayout } from "./MemoryLayout";

/**
 * `/agents/:agentId/memory/*`: the memory screens on that agent's own memory (`plan/14`). Only a
 * computer of level 10 or more knows such memory; an older one is told plainly.
 */
export function AgentMemoryScope() {
  const { agentId } = useParams();
  const { activeCompanyId, connection } = useApi();
  // One agent, archived or deleted too, so its memory is named whatever has become of it.
  const agentQuery = useAgent(activeCompanyId, agentId ?? null);
  const agent = agentQuery.data ?? null;
  const name = agent ? agentDisplayName(agent) : null;
  const deleted = agent?.deleted_at != null;
  const archived = agent?.archived_at != null && !deleted;
  const scope = useMemo(
    () => (agentId ? agentMemoryScope(agentId, name, archived) : null),
    [agentId, name, archived],
  );
  // Nothing is asked of its memory before the agent's own answer says whether it is deleted.
  if (!scope || agentQuery.isLoading) return null;
  // Deleted (`plan/12` §5): its memory went with its folder, so nothing is asked about it.
  if (deleted) {
    return (
      <div className="home">
        <div className="home-body">
          <div className="col">
            <p className="home-note">{`${name} was deleted for good, and its memory with it.`}</p>
          </div>
        </div>
      </div>
    );
  }
  if (connection.server && !hasIndependentAgents(connection.server)) {
    return (
      <div className="home">
        <div className="home-body">
          <div className="col">
            <p className="home-note">This computer's zerohead is too old for an agent's own memory.</p>
          </div>
        </div>
      </div>
    );
  }
  return (
    <MemoryScopeContext.Provider value={scope}>
      <MemoryLayout />
    </MemoryScopeContext.Provider>
  );
}
