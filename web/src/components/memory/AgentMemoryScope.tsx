import { useMemo } from "react";
import { useParams } from "react-router";
import { useAgents } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasIndependentAgents } from "../../api/serverInfo";
import { MemoryScopeContext, agentMemoryScope } from "../../lib/memoryScope";
import { MemoryLayout } from "./MemoryLayout";

/**
 * `/agents/:agentId/memory/*`: the memory screens on that agent's own memory (`plan/14`). Only a
 * computer of level 10 or more knows such memory; an older one is told plainly.
 */
export function AgentMemoryScope() {
  const { agentId } = useParams();
  const { activeCompanyId, connection } = useApi();
  const agents = useAgents(activeCompanyId);
  const agent = agents.data?.find((a) => a.id === agentId) ?? null;
  const scope = useMemo(
    () => (agentId ? agentMemoryScope(agentId, agent?.name ?? null) : null),
    [agentId, agent?.name],
  );
  if (!scope) return null;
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
