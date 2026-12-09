import { useCallback } from "react";
import { useTeams } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasTeamMemory } from "../api/serverInfo";
import { teamMemoryPath } from "./memory";

/**
 * How the memory screens say a page's path: a team's folder by its team's name (plan/22
 * milestone 4, level 22). Below that level, or while the teams load, the path as it is.
 */
export function useMemoryPathWords(): (path: string) => string {
  const { activeCompanyId, connection } = useApi();
  const teams = useTeams(hasTeamMemory(connection.server) ? activeCompanyId : null).data;
  return useCallback((path: string) => teamMemoryPath(path, teams ?? []), [teams]);
}
