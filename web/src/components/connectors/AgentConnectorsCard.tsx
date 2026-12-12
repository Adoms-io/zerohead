import { Link } from "react-router";
import { useAgents, useCompanySettings, useConnectorGrants, useConnectors } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasAllConnectors, hasConnectorToolControls } from "../../api/serverInfo";
import type { AgentId } from "../../api/types";
import { describeScope } from "../../lib/connectors";
import { CONNECTORS_SETTINGS_PATH } from "../../lib/settings";
import { ConnectorCalls } from "./ConnectorCalls";
import { Card } from "../ui";

/** What one agent may use from outside, and the calls it made. Grants are set from the
 *  connector's own screen, not here. */
export function AgentConnectorsCard({ agentId }: { agentId: AgentId }) {
  const { activeCompanyId, connection } = useApi();
  const grantsQuery = useConnectorGrants(activeCompanyId, { agent_id: agentId });
  const connectorsQuery = useConnectors(activeCompanyId);
  const agentsQuery = useAgents(activeCompanyId);
  const settingsQuery = useCompanySettings(activeCompanyId);
  const connectors = new Map((connectorsQuery.data ?? []).map((c) => [c.id, c]));
  const grants = grantsQuery.data ?? [];
  const agent = (agentsQuery.data ?? []).find((a) => a.id === agentId);
  const allPossible = hasAllConnectors(connection.server);
  const supportsToolControls = hasConnectorToolControls(connection.server);
  const granularAccessOn = Boolean(settingsQuery.data?.granular_connector_access);
  const defaultAllAccess = supportsToolControls && !granularAccessOn;
  const loading =
    grantsQuery.isLoading ||
    (allPossible && (agentsQuery.isLoading || settingsQuery.isLoading));
  const effectiveAll =
    agent !== undefined &&
    allPossible &&
    (agent.use_all_connectors ?? settingsQuery.data?.agents_use_all_connectors ?? false);
  const fromCompany = agent?.use_all_connectors == null;
  return (
    <Card className="space-y-3 p-4">
      <h2 className="text-sm font-semibold text-[var(--text)]">Connectors</h2>
      {loading ? (
        <p className="text-sm text-[var(--text-muted)]">Loading…</p>
      ) : defaultAllAccess ? (
        agent === undefined ? (
          <p className="text-sm text-[var(--text-secondary)]">
            This agent may use no connector.{" "}
            <Link
              to="/connectors"
              className="font-medium text-[var(--accent-text)] underline underline-offset-2"
            >
              Connectors
            </Link>
          </p>
        ) : (
          <p className="text-sm text-[var(--text-secondary)]">
            All enabled connectors and enabled tools are available to this agent.{" "}
            <Link
              to={CONNECTORS_SETTINGS_PATH}
              className="font-medium text-[var(--accent-text)] underline underline-offset-2"
            >
              Enable granular control in Settings
            </Link>{" "}
            to restrict access.
          </p>
        )
      ) : grants.length === 0 ? (
        <p className="text-sm text-[var(--text-secondary)]">
          {effectiveAll
            ? `This agent may use every enabled connector${fromCompany ? " (company setting)" : ""}. `
            : "This agent may use no connector. "}
          <Link
            to="/connectors"
            className="font-medium text-[var(--accent-text)] underline underline-offset-2"
          >
            Connectors
          </Link>
        </p>
      ) : (
        <div className="space-y-2">
          <ul aria-label="Granted connectors" className="space-y-1.5">
            {grants.map((grant) => {
              const connector = connectors.get(grant.connector_id);
              return (
                <li key={grant.connector_id} className="text-sm">
                  <Link
                    to={`/connectors/${grant.connector_id}`}
                    className="font-medium text-[var(--accent-text)] hover:underline"
                  >
                    {connector?.name ?? `Connector ${grant.connector_id.slice(0, 8)}`}
                  </Link>
                  <span className="text-xs text-[var(--text-muted)]">
                    {" "}
                    · {describeScope(grant.scope)}
                  </span>
                </li>
              );
            })}
          </ul>
          {effectiveAll ? (
            <p className="text-xs text-[var(--text-muted)]">
              Every other enabled connector is also usable
              {fromCompany ? " (company setting)" : ""}.
            </p>
          ) : null}
        </div>
      )}
      <div className="space-y-2 border-t border-[var(--border)] pt-3">
        <h3 className="text-xs font-semibold tracking-wide text-[var(--text-muted)] uppercase">
          Its calls
        </h3>
        <ConnectorCalls filter={{ agent_id: agentId }} showAgent={false} />
      </div>
    </Card>
  );
}
