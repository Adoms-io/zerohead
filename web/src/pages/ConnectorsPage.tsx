import { useMemo, useState } from "react";
import { Link, useNavigate } from "react-router";
import { Plug, Plus } from "lucide-react";
import {
  useAgents,
  useCompanySettings,
  useComposioAccounts,
  useComposioStatus,
  useConnectorGrants,
  useConnectorPresets,
  useConnectors,
  useImportComposio,
} from "../api/hooks";
import { useApi } from "../api/provider";
import {
  hasAllConnectors,
  hasComposio,
  hasComposioDirect,
  hasConnectorToolControls,
} from "../api/serverInfo";
import { AddConnectorForm } from "../components/connectors/AddConnectorForm";
import { Sheet } from "../components/Sheet";
import {
  Button,
  EmptyState,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import {
  describeAccountStatus,
  describeComposioImport,
  describeMonthlyCalls,
} from "../lib/composio";
import { describeAuth } from "../lib/connectors";
import { formatErrorMessage } from "../lib/errors";

export function ConnectorsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const connectorsQuery = useConnectors(activeCompanyId);
  const grantsQuery = useConnectorGrants(activeCompanyId);
  const presetsQuery = useConnectorPresets();
  const composioSupported = hasComposio(connection.server);
  const composioStatus = useComposioStatus();
  const composioAccounts = useComposioAccounts(activeCompanyId);
  const importComposio = useImportComposio();
  const agentsQuery = useAgents(activeCompanyId);
  const settingsQuery = useCompanySettings(activeCompanyId);
  const navigate = useNavigate();
  const [adding, setAdding] = useState(false);
  const [importNotice, setImportNotice] = useState<string | null>(null);
  const [importError, setImportError] = useState<string | null>(null);

  const explicitByConnector = useMemo(() => {
    const byConn = new Map<string, Set<string>>();
    for (const grant of grantsQuery.data ?? []) {
      let set = byConn.get(grant.connector_id);
      if (!set) {
        set = new Set();
        byConn.set(grant.connector_id, set);
      }
      set.add(grant.agent_id);
    }
    return byConn;
  }, [grantsQuery.data]);
  const supportsToolControls = hasConnectorToolControls(connection.server);
  const settingsPending = supportsToolControls && settingsQuery.isLoading;
  const granularAccessOn = Boolean(settingsQuery.data?.granular_connector_access);
  const allConnectorsOn =
    hasAllConnectors(connection.server) && Boolean(settingsQuery.data?.agents_use_all_connectors);
  const agents = agentsQuery.data ?? [];

  const connectors = connectorsQuery.data ?? [];
  const offline =
    connectorsQuery.data === undefined &&
    !connectorsQuery.isError &&
    connection.state !== "connected";
  const showMonthlyCalls =
    composioSupported &&
    composioAccounts.data !== undefined &&
    (Boolean(composioStatus.data?.key.set) ||
      connectors.some((c) => c.kind === "composio") ||
      composioAccounts.data.calls_this_month > 0);

  const keySet = Boolean(composioStatus.data?.key.set);
  const canImport = hasComposioDirect(connection.server) && keySet && Boolean(activeCompanyId);

  async function runImport() {
    if (!activeCompanyId || importComposio.isPending) return;
    setImportNotice(null);
    setImportError(null);
    try {
      const res = await importComposio.mutateAsync({ company_id: activeCompanyId });
      setImportNotice(describeComposioImport(res));
    } catch (err) {
      setImportError(formatErrorMessage(err, "Could not import accounts from Composio."));
    }
  }

  return (
    <div className="space-y-4">
      <PageHeader
        title="Connectors"
        subtitle="Outside services your agents can use, only where you allow it."
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {canImport ? (
              <Button
                variant="secondary"
                size="sm"
                disabled={importComposio.isPending}
                onClick={() => void runImport()}
              >
                {importComposio.isPending ? "Importing…" : "Import from Composio"}
              </Button>
            ) : null}
            <Button
              variant="primary"
              size="sm"
              disabled={!activeCompanyId}
              onClick={() => setAdding(true)}
            >
              <Plus className="h-4 w-4" aria-hidden="true" />
              Add connector
            </Button>
          </div>
        }
      />

      {importError ? <InlineAlert>{importError}</InlineAlert> : null}
      {importNotice ? <InlineAlert tone="success">{importNotice}</InlineAlert> : null}

      {showMonthlyCalls && composioAccounts.data ? (
        <p className="text-xs text-[var(--text-secondary)] tabular-nums" data-testid="composio-monthly-calls">
          {describeMonthlyCalls(composioAccounts.data.calls_this_month)}
        </p>
      ) : null}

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
            const explicitSet = explicitByConnector.get(connector.id);
            const granted = explicitSet?.size ?? 0;
            const disabledCount = connector.disabled_tools?.length ?? 0;
            const accessText = (() => {
              if (supportsToolControls && settingsPending) {
                return connector.enabled ? null : "switched off";
              }
              if (supportsToolControls && !granularAccessOn) {
                return connector.enabled ? "all agents" : "switched off";
              }
              if (allConnectorsOn && connector.enabled) {
                const excluded = agents.filter(
                  (a) => a.use_all_connectors === false && !explicitSet?.has(a.id),
                ).length;
                if (agents.length > 0 && excluded === agents.length && granted === 0) {
                  return "no agent may use it";
                }
                if (excluded === 0) return "every agent may use it";
                return `every agent except ${excluded} may use it`;
              }
              const optedIn =
                hasAllConnectors(connection.server) && connector.enabled
                  ? agents.filter((a) => a.use_all_connectors === true && !explicitSet?.has(a.id))
                      .length
                  : 0;
              const effective = granted + optedIn;
              return effective === 0
                ? "no agent may use it"
                : `${effective} agent${effective === 1 ? "" : "s"} may use it`;
            })();
            const composio = connector.kind === "composio" ? connector.composio : undefined;
            return (
              <li
                key={connector.id}
                className="rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3.5"
              >
                <div className="flex flex-wrap items-center gap-2 text-xs">
                  <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-mono text-[var(--text-secondary)]">
                    x_{connector.slug}_
                  </span>
                  {composio ? (
                    <>
                      <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[var(--text-secondary)]">
                        Composio
                      </span>
                      <span
                        className={`rounded px-1.5 py-0.5 font-semibold ${
                          composio.account_status === "active"
                            ? "bg-[var(--success-soft)] text-[var(--success)]"
                            : composio.account_status === "expired"
                              ? "bg-[var(--warning-soft)] text-[var(--warning)]"
                              : "bg-[var(--surface-subtle)] text-[var(--text-secondary)]"
                        }`}
                      >
                        {describeAccountStatus(composio.account_status)}
                      </span>
                    </>
                  ) : connector.preset ? (
                    <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[var(--text-secondary)]">
                      preset
                    </span>
                  ) : null}
                  {!connector.enabled ? (
                    <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-semibold text-[var(--text-secondary)]">
                      Off
                    </span>
                  ) : null}
                  {disabledCount > 0 ? (
                    <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[var(--text-secondary)] tabular-nums">
                      {disabledCount} {disabledCount === 1 ? "tool" : "tools"} disabled
                    </span>
                  ) : null}
                </div>
                <Link
                  to={`/connectors/${connector.id}`}
                  className="mt-1 flex min-h-11 items-center text-sm font-semibold break-words text-[var(--text)] hover:text-[var(--accent-text)]"
                >
                  {connector.name}
                </Link>
                {composio ? (
                  <p className="text-xs text-[var(--text-muted)]">
                    Toolkit <span className="font-mono">{composio.toolkit}</span> · pinned{" "}
                    <span className="font-mono">{composio.version}</span>
                  </p>
                ) : (
                  <p className="text-xs break-all text-[var(--text-muted)]">{connector.url}</p>
                )}
                {composio ? (
                  accessText ? (
                    <p className="mt-1 text-xs text-[var(--text-secondary)]">{accessText}</p>
                  ) : null
                ) : (
                  <p className="mt-1 text-xs text-[var(--text-secondary)]">
                    {describeAuth(connector.auth)}
                    {connector.auth.type !== "none"
                      ? connector.credential_set
                        ? " · credential set"
                        : " · no credential"
                      : ""}
                    {accessText ? ` · ${accessText}` : ""}
                  </p>
                )}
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
            onCreated={(connector, meta) => {
              setAdding(false);
              void navigate(`/connectors/${connector.id}`, {
                ...(meta?.redirectUrl ? { state: { redirectUrl: meta.redirectUrl } } : {}),
              });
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
