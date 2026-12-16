import { useMemo, useState } from "react";
import { Link, useNavigate } from "react-router";
import { Check, Pencil, Plug, Plus, Search, X } from "lucide-react";
import {
  useAgents,
  useCompanySettings,
  useComposioAccounts,
  useComposioStatus,
  useConnectorGrants,
  useConnectorPresets,
  useConnectors,
  useImportComposio,
  useUpdateConnector,
} from "../api/hooks";
import { useApi } from "../api/provider";
import {
  hasAllConnectors,
  hasComposio,
  hasComposioDirect,
  hasConnectorToolControls,
} from "../api/serverInfo";
import type { CompanyId, Connector } from "../api/types";
import { AddConnectorForm } from "../components/connectors/AddConnectorForm";
import { Sheet } from "../components/Sheet";
import {
  Button,
  EmptyState,
  ErrorState,
  InlineAlert,
  Input,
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
  const updateConnector = useUpdateConnector();
  const agentsQuery = useAgents(activeCompanyId);
  const settingsQuery = useCompanySettings(activeCompanyId);
  const navigate = useNavigate();
  const [adding, setAdding] = useState(false);
  const [filter, setFilter] = useState("");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draftName, setDraftName] = useState("");
  const [renameError, setRenameError] = useState<string | null>(null);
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
  const filteredConnectors = useMemo(() => {
    const q = filter.trim().toLowerCase();
    if (!q) return connectors;
    return connectors.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.slug.toLowerCase().includes(q) ||
        (c.composio?.toolkit.toLowerCase().includes(q) ?? false) ||
        c.url.toLowerCase().includes(q),
    );
  }, [connectors, filter]);

  function startRename(connector: Connector) {
    setRenameError(null);
    setEditingId(connector.id);
    setDraftName(connector.name);
  }

  function cancelRename() {
    setEditingId(null);
    setDraftName("");
    setRenameError(null);
  }

  async function saveRename(companyId: CompanyId, connector: Connector) {
    const trimmed = draftName.trim();
    if (!trimmed) {
      setRenameError("Name cannot be empty.");
      return;
    }
    if (trimmed === connector.name) {
      cancelRename();
      return;
    }
    setRenameError(null);
    try {
      await updateConnector.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        name: trimmed,
      });
      setEditingId(null);
      setDraftName("");
    } catch (err) {
      setRenameError(formatErrorMessage(err, "Could not rename connector."));
    }
  }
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
    <div className="w-full space-y-4 px-4 py-5 sm:px-6">
      <PageHeader
        title="Connectors"
        subtitle="Outside services your agents can use, only where you allow it."
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {connectors.length > 6 ? (
              <div className="relative w-48 sm:w-56">
                <Search
                  className="pointer-events-none absolute top-1/2 left-2.5 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]"
                  aria-hidden="true"
                />
                <Input
                  aria-label="Filter connectors"
                  placeholder="Filter connectors…"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                  className="h-8 pl-8 text-xs"
                />
              </div>
            ) : null}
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
      {renameError ? <InlineAlert>{renameError}</InlineAlert> : null}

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
      ) : filteredConnectors.length === 0 ? (
        <p className="text-xs text-[var(--text-muted)]">No connectors match “{filter.trim()}”.</p>
      ) : (
        <ul className="grid grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4 2xl:grid-cols-5">
          {filteredConnectors.map((connector) => {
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
            const isEditing = editingId === connector.id;
            return (
              <li
                key={connector.id}
                className="group flex flex-col justify-between gap-2 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-3 transition-colors hover:border-[var(--border-strong,var(--border))]"
              >
                <div className="space-y-1.5">
                  <div className="flex items-start justify-between gap-2">
                    {isEditing && activeCompanyId ? (
                      <form
                        className="flex min-w-0 flex-1 items-center gap-1"
                        onSubmit={(e) => {
                          e.preventDefault();
                          void saveRename(activeCompanyId, connector);
                        }}
                      >
                        <input
                          aria-label={`Rename ${connector.name}`}
                          value={draftName}
                          onChange={(e) => setDraftName(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Escape") {
                              e.preventDefault();
                              cancelRename();
                            }
                          }}
                          autoFocus
                          maxLength={120}
                          disabled={updateConnector.isPending}
                          className="h-7 min-w-0 flex-1 rounded-md border border-[var(--border)] bg-[var(--page)] px-2 text-sm font-semibold text-[var(--text)] focus:outline-none focus:ring-1 focus:ring-[var(--accent)]"
                        />
                        <button
                          type="submit"
                          aria-label="Save name"
                          disabled={updateConnector.isPending}
                          className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-[var(--success)] hover:bg-[var(--surface-hover)] cursor-pointer"
                        >
                          <Check className="h-3.5 w-3.5" aria-hidden="true" />
                        </button>
                        <button
                          type="button"
                          aria-label="Cancel rename"
                          disabled={updateConnector.isPending}
                          onClick={cancelRename}
                          className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--surface-hover)] cursor-pointer"
                        >
                          <X className="h-3.5 w-3.5" aria-hidden="true" />
                        </button>
                      </form>
                    ) : (
                      <div className="flex min-w-0 flex-1 items-center gap-1">
                        <Link
                          to={`/connectors/${connector.id}`}
                          title={connector.name}
                          className="min-w-0 truncate text-sm font-semibold leading-snug text-[var(--text)] hover:text-[var(--accent-text)]"
                        >
                          {connector.name}
                        </Link>
                        {activeCompanyId ? (
                          <button
                            type="button"
                            aria-label={`Rename ${connector.name}`}
                            title="Rename connector"
                            onClick={() => startRename(connector)}
                            className="flex h-11 w-11 sm:h-6 sm:w-6 shrink-0 items-center justify-center rounded text-[var(--text-muted)] sm:opacity-0 transition-opacity hover:bg-[var(--surface-hover)] hover:text-[var(--text)] sm:focus-visible:opacity-100 sm:group-hover:opacity-100 cursor-pointer"
                          >
                            <Pencil className="h-3 w-3" aria-hidden="true" />
                          </button>
                        ) : null}
                      </div>
                    )}
                    <div className="flex shrink-0 items-center gap-1 text-[11px]">
                      {composio ? (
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
                    </div>
                  </div>

                  <div className="flex flex-wrap items-center gap-1.5 text-[11px] text-[var(--text-muted)]">
                    <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-mono text-[var(--text-secondary)]">
                      x_{connector.slug}_
                    </span>
                    {composio ? (
                      <>
                        <span>Composio</span>
                        <span>·</span>
                        <span className="truncate font-mono" title={`Toolkit ${composio.toolkit} · pinned ${composio.version}`}>
                          {composio.toolkit}@{composio.version}
                        </span>
                      </>
                    ) : (
                      <span className="min-w-0 truncate" title={connector.url}>
                        {connector.url}
                      </span>
                    )}
                  </div>
                </div>

                <div className="flex items-center justify-between gap-2 border-t border-[var(--border)] pt-2 text-[11px] text-[var(--text-secondary)]">
                  {composio ? (
                    <span className="truncate">{accessText ?? ""}</span>
                  ) : (
                    <span className="truncate">
                      {describeAuth(connector.auth)}
                      {connector.auth.type !== "none"
                        ? connector.credential_set
                          ? " · credential set"
                          : " · no credential"
                        : ""}
                      {accessText ? ` · ${accessText}` : ""}
                    </span>
                  )}
                  {disabledCount > 0 ? (
                    <span className="shrink-0 rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-[var(--text-secondary)] tabular-nums">
                      {disabledCount} {disabledCount === 1 ? "tool" : "tools"} disabled
                    </span>
                  ) : null}
                </div>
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
