import { Link } from "react-router";
import { useConnectorGrants, useConnectors } from "../../api/hooks";
import { useApi } from "../../api/provider";
import type { AgentId } from "../../api/types";
import { describeScope } from "../../lib/connectors";
import { ConnectorCalls } from "./ConnectorCalls";
import { Card } from "../ui";

/** What one agent may use from outside, and the calls it made. Grants are set from the
 *  connector's own screen, not here. */
export function AgentConnectorsCard({ agentId }: { agentId: AgentId }) {
  const { activeCompanyId } = useApi();
  const grantsQuery = useConnectorGrants(activeCompanyId, { agent_id: agentId });
  const connectorsQuery = useConnectors(activeCompanyId);
  const connectors = new Map((connectorsQuery.data ?? []).map((c) => [c.id, c]));
  const grants = grantsQuery.data ?? [];
  return (
    <Card className="space-y-3 p-4">
      <h2 className="text-sm font-semibold text-[var(--text)]">Connectors</h2>
      {grantsQuery.isLoading ? (
        <p className="text-sm text-[var(--text-muted)]">Loading…</p>
      ) : grants.length === 0 ? (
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
