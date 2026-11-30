import { useMemo, useState } from "react";
import { Link, useNavigate } from "react-router";
import { Plug, Plus } from "lucide-react";
import {
  useAgents,
  useConnectorGrants,
  useConnectorPresets,
  useConnectors,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { AddConnectorForm } from "../components/connectors/AddConnectorForm";
import { Sheet } from "../components/Sheet";
import {
  Button,
  EmptyState,
  ErrorState,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { describeAuth } from "../lib/connectors";
import { formatErrorMessage } from "../lib/errors";

export function ConnectorsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const connectorsQuery = useConnectors(activeCompanyId);
  const grantsQuery = useConnectorGrants(activeCompanyId);
  const presetsQuery = useConnectorPresets();
  useAgents(activeCompanyId);
  const navigate = useNavigate();
  const [adding, setAdding] = useState(false);

  const grantCounts = useMemo(() => {
    const counts = new Map<string, number>();
    for (const grant of grantsQuery.data ?? []) {
      counts.set(grant.connector_id, (counts.get(grant.connector_id) ?? 0) + 1);
    }
    return counts;
  }, [grantsQuery.data]);

  const connectors = connectorsQuery.data ?? [];
  const offline =
    connectorsQuery.data === undefined &&
    !connectorsQuery.isError &&
    connection.state !== "connected";

  return (
    <div className="space-y-4">
      <PageHeader
        title="Connectors"
        subtitle="Outside services your agents can use, only where you allow it."
        actions={
          <Button
            variant="primary"
            size="sm"
            disabled={!activeCompanyId}
            onClick={() => setAdding(true)}
          >
            <Plus className="h-4 w-4" aria-hidden="true" />
            Add connector
          </Button>
        }
      />

      {connectorsQuery.isLoading ? (
        <LoadingState label="Loading connectors…" />
      ) : offline ? (
        <OfflineState resource="connectors" onReconnect={reconnectNow} />
      ) : connectorsQuery.isError ? (
        <ErrorState
          message={formatErrorMessage(connectorsQuery.error, "Could not load connectors.")}
          onRetry={() => void connectorsQuery.refetch()}
        />
      ) : connectors.length === 0 ? (
        <EmptyState
          icon={<Plug className="h-5 w-5" aria-hidden="true" />}
          title="No connectors yet"
          description="An agent can use nothing outside zerohead until you add a connector and say which agents may use it."
          action={
            <Button variant="primary" onClick={() => setAdding(true)}>
              Add connector
            </Button>
          }
        />
      ) : (
        <ul className="space-y-2.5">
          {connectors.map((connector) => {
            const granted = grantCounts.get(connector.id) ?? 0;
            return (
              <li
                key={connector.id}
                className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3.5"
              >
                <div className="flex flex-wrap items-center gap-2 text-xs">
                  <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-mono text-[var(--text-secondary)]">
                    x_{connector.slug}_
                  </span>
                  {connector.preset ? (
                    <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[var(--text-secondary)]">
                      preset
                    </span>
                  ) : null}
                  {!connector.enabled ? (
                    <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-semibold text-[var(--text-secondary)]">
                      Off
                    </span>
                  ) : null}
                </div>
                <Link
                  to={`/connectors/${connector.id}`}
                  className="mt-1 flex min-h-11 items-center text-sm font-semibold break-words text-[var(--text)] hover:text-[var(--accent-text)]"
                >
                  {connector.name}
                </Link>
                <p className="text-xs break-all text-[var(--text-muted)]">{connector.url}</p>
                <p className="mt-1 text-xs text-[var(--text-secondary)]">
                  {describeAuth(connector.auth)}
                  {connector.auth.type !== "none"
                    ? connector.credential_set
                      ? " · credential set"
                      : " · no credential"
                    : ""}
                  {" · "}
                  {granted === 0
                    ? "no agent may use it"
                    : `${granted} agent${granted === 1 ? "" : "s"} may use it`}
                </p>
              </li>
            );
          })}
        </ul>
      )}

      <Sheet
        open={adding}
        onOpenChange={setAdding}
        title="Add a connector"
        description="An agent sees nothing of it until you grant it."
      >
        {activeCompanyId && presetsQuery.data ? (
          <AddConnectorForm
            companyId={activeCompanyId}
            presets={presetsQuery.data}
            onCancel={() => setAdding(false)}
            onCreated={(connector) => {
              setAdding(false);
              void navigate(`/connectors/${connector.id}`);
            }}
          />
        ) : presetsQuery.isError ? (
          <ErrorState message={formatErrorMessage(presetsQuery.error, "Could not load presets.")} />
        ) : (
          <LoadingState label="Loading presets…" />
        )}
      </Sheet>
    </div>
  );
}
