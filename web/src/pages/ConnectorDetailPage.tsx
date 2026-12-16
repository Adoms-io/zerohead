import { useMemo, useState } from "react";
import { Link, useLocation, useNavigate, useParams } from "react-router";
import {
  ArrowLeft,
  ArrowUpCircle,
  Check,
  CheckCircle2,
  ExternalLink,
  KeyRound,
  Pencil,
  PlugZap,
  RefreshCw,
  Trash2,
  Unlink,
  X,
} from "lucide-react";
import {
  useAgents,
  useCompanySettings,
  useComposioAccounts,
  useComposioToolkitTools,
  useConnectComposio,
  useConnectorGrants,
  useConnectors,
  useDeleteConnector,
  useDisconnectComposio,
  useGrantConnector,
  useRevokeConnector,
  useSetConnectorCredential,
  useSetToolApproval,
  useTestConnector,
  useKnownAgents,
  useUpdateComposioVersion,
  useUpdateConnector,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type {
  Agent,
  CompanyId,
  Connector,
  ConnectorGrantScope,
  ConnectorTestResult,
  ConnectorToolInfo,
} from "../api/types";
import { ConnectorCalls } from "../components/connectors/ConnectorCalls";
import { ConnectorToolsList } from "../components/connectors/ConnectorToolsList";
import { TriggersCard } from "../components/TriggersCard";
import {
  hasAllConnectors,
  hasComposioDirect,
  hasConnectorToolControls,
  hasTriggers,
} from "../api/serverInfo";
import { CONNECTORS_SETTINGS_PATH } from "../lib/settings";
import {
  Button,
  Card,
  ErrorState,
  Field,
  InlineAlert,
  Input,
  LoadingState,
  OfflineState,
  Select,
} from "../components/ui";
import {
  describeAccountStatus,
  describeMonthlyCalls,
  hasNewerVersion,
  sortToolsReadOnlyFirst,
} from "../lib/composio";
import {
  describeApproval,
  describeAuth,
  describeScope,
  describeTestFailure,
  parseToolNames,
} from "../lib/connectors";
import { formatErrorMessage } from "../lib/errors";

export function ConnectorDetailPage() {
  const { connectorId } = useParams<{ connectorId: string }>();
  const { activeCompanyId } = useApi();
  return (
    <ConnectorDetailView
      key={`${activeCompanyId ?? ""}:${connectorId ?? ""}`}
      connectorId={connectorId}
    />
  );
}

function ConnectorDetailView({ connectorId }: { connectorId: string | undefined }) {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const location = useLocation();
  const initialRedirectUrl =
    (location.state as { redirectUrl?: string } | null)?.redirectUrl ?? null;
  const connectorsQuery = useConnectors(activeCompanyId);
  const connector = connectorsQuery.data?.find((c) => c.id === connectorId);
  const isComposio = connector?.kind === "composio" && Boolean(connector.composio);
  const composioToolsQuery = useComposioToolkitTools(
    activeCompanyId,
    connector?.id ?? null,
    "",
    Boolean(isComposio),
  );

  const back = (
    <Link
      to="/connectors"
      className="inline-flex min-h-11 items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
    >
      <ArrowLeft className="h-4 w-4" aria-hidden="true" />
      Connectors
    </Link>
  );

  if (connectorsQuery.isLoading) return <LoadingState label="Loading connector…" />;
  if (!connector && !connectorsQuery.isError && connection.state !== "connected") {
    return (
      <div className="space-y-4">
        {back}
        <OfflineState resource="this connector" onReconnect={reconnectNow} />
      </div>
    );
  }
  if (connectorsQuery.isError || !connector || !activeCompanyId) {
    return (
      <div className="space-y-4">
        {back}
        <ErrorState
          title="Could not load the connector"
          message={formatErrorMessage(
            connectorsQuery.error,
            "This connector may have been removed.",
          )}
          onRetry={() => void connectorsQuery.refetch()}
        />
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {back}
      {isComposio ? (
        <ComposioHeader
          companyId={activeCompanyId}
          connector={connector}
          initialRedirectUrl={initialRedirectUrl}
          latestVersion={composioToolsQuery.data?.latest_version ?? null}
        />
      ) : (
        <Header companyId={activeCompanyId} connector={connector} />
      )}
      {isComposio && hasTriggers(connection.server) ? (
        <TriggersCard companyId={activeCompanyId} connector={connector} />
      ) : null}
      <AccessCard
        companyId={activeCompanyId}
        connector={connector}
        availableTools={isComposio ? composioToolsQuery.data?.tools : undefined}
      />
      {isComposio ? (
        <ComposioToolsCard
          companyId={activeCompanyId}
          connector={connector}
          toolsQuery={composioToolsQuery}
        />
      ) : (
        <ToolsCard companyId={activeCompanyId} connector={connector} />
      )}
      <section aria-labelledby="calls-heading" className="space-y-2.5">
        <h2 id="calls-heading" className="text-sm font-semibold text-[var(--text)]">
          Calls
        </h2>
        <ConnectorCalls filter={{ connector_id: connector.id }} />
      </section>
      <RemoveCard companyId={activeCompanyId} connector={connector} />
    </div>
  );
}

function ConnectorNameHeading({
  companyId,
  connector,
  onError,
}: {
  companyId: CompanyId;
  connector: Connector;
  onError: (message: string | null) => void;
}) {
  const update = useUpdateConnector();
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(connector.name);

  function start() {
    onError(null);
    setDraft(connector.name);
    setEditing(true);
  }

  function cancel() {
    setEditing(false);
    setDraft(connector.name);
    onError(null);
  }

  async function save(e: React.FormEvent) {
    e.preventDefault();
    const trimmed = draft.trim();
    if (!trimmed) {
      onError("Name cannot be empty.");
      return;
    }
    if (trimmed === connector.name) {
      cancel();
      return;
    }
    onError(null);
    try {
      await update.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        name: trimmed,
      });
      setEditing(false);
    } catch (err) {
      onError(formatErrorMessage(err, "Could not rename the connector."));
    }
  }

  if (editing) {
    return (
      <form className="flex min-w-0 items-center gap-1.5" onSubmit={(e) => void save(e)}>
        <input
          aria-label="Connector name"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.preventDefault();
              cancel();
            }
          }}
          autoFocus
          maxLength={120}
          disabled={update.isPending}
          className="h-8 min-w-[12rem] rounded-md border border-[var(--border)] bg-[var(--page)] px-2.5 text-base font-semibold text-[var(--text)] focus:outline-none focus:ring-1 focus:ring-[var(--accent)]"
        />
        <button
          type="submit"
          aria-label="Save name"
          disabled={update.isPending}
          className="flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-[var(--success)] hover:bg-[var(--surface-hover)] cursor-pointer"
        >
          <Check className="h-4 w-4" aria-hidden="true" />
        </button>
        <button
          type="button"
          aria-label="Cancel rename"
          disabled={update.isPending}
          onClick={cancel}
          className="flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--surface-hover)] cursor-pointer"
        >
          <X className="h-4 w-4" aria-hidden="true" />
        </button>
      </form>
    );
  }

  return (
    <div className="flex min-w-0 items-center gap-1.5">
      <h1 className="text-lg font-semibold break-words text-[var(--text)]">{connector.name}</h1>
      <button
        type="button"
        aria-label="Rename connector"
        title="Rename connector"
        onClick={start}
        className="flex h-11 w-11 sm:h-7 sm:w-7 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)] cursor-pointer"
      >
        <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
      </button>
    </div>
  );
}

function ComposioHeader({
  companyId,
  connector,
  initialRedirectUrl,
  latestVersion,
}: {
  companyId: CompanyId;
  connector: Connector;
  initialRedirectUrl: string | null;
  latestVersion: string | null;
}) {
  const composio = connector.composio!;
  const update = useUpdateConnector();
  const connect = useConnectComposio();
  const disconnect = useDisconnectComposio();
  const updateVersion = useUpdateComposioVersion();
  const accountsQuery = useComposioAccounts(companyId);

  const [redirectUrl, setRedirectUrl] = useState<string | null>(initialRedirectUrl);
  const [confirmDisconnect, setConfirmDisconnect] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const newer = hasNewerVersion(composio.version, latestVersion);
  const canDisconnect =
    composio.account_status === "active" ||
    composio.account_status === "pending" ||
    composio.account_status === "expired";

  async function toggleEnabled() {
    setError(null);
    setNotice(null);
    try {
      await update.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        enabled: !connector.enabled,
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not change the connector."));
    }
  }

  async function reconnect() {
    setError(null);
    setNotice(null);
    try {
      const res = await connect.mutateAsync({
        company_id: companyId,
        toolkit: composio.toolkit,
        connector_id: connector.id,
        name: connector.name,
      });
      if (res.redirect_url) {
        setRedirectUrl(res.redirect_url);
        window.open(res.redirect_url, "_blank", "noopener,noreferrer");
        setNotice("Sign-in page opened. Complete sign-in there; zerohead updates automatically.");
      } else {
        setNotice("Account connected.");
      }
    } catch (err) {
      setError(formatErrorMessage(err, "Could not start sign-in."));
    }
  }

  async function doDisconnect() {
    setError(null);
    setNotice(null);
    try {
      await disconnect.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
      });
      setConfirmDisconnect(false);
      setRedirectUrl(null);
      setNotice("Account disconnected. Approvals given before are no longer usable.");
    } catch (err) {
      setError(formatErrorMessage(err, "Could not disconnect the account."));
    }
  }

  async function doUpdateVersion() {
    if (!latestVersion) return;
    setError(null);
    setNotice(null);
    try {
      await updateVersion.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        version: latestVersion,
      });
      setNotice(
        `Updated to ${latestVersion}. Approvals given before are no longer usable.`,
      );
    } catch (err) {
      setError(formatErrorMessage(err, "Could not update the toolkit version."));
    }
  }

  return (
    <Card className="space-y-3 p-4">
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}
      <div className="flex flex-wrap items-center gap-2">
        <ConnectorNameHeading companyId={companyId} connector={connector} onError={setError} />
        <span
          data-testid="composio-account-status"
          className={`rounded px-1.5 py-0.5 text-xs font-semibold ${
            composio.account_status === "active"
              ? "bg-[var(--success-soft)] text-[var(--success)]"
              : composio.account_status === "expired"
                ? "bg-[var(--warning-soft)] text-[var(--warning)]"
                : "bg-[var(--surface-subtle)] text-[var(--text-secondary)]"
          }`}
        >
          {describeAccountStatus(composio.account_status)}
        </span>
        {!connector.enabled ? (
          <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-xs font-semibold text-[var(--text-secondary)]">
            Off
          </span>
        ) : null}
        {composio.imported ? (
          <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-xs text-[var(--text-secondary)]">
            From your Composio project
          </span>
        ) : null}
      </div>

      <p className="text-xs text-[var(--text-muted)]">
        Composio · <span className="font-mono">{composio.toolkit}</span> · pinned{" "}
        <span className="font-mono" data-testid="pinned-version">
          {composio.version}
        </span>
        {accountsQuery.data ? (
          <>
            {" · "}
            <span className="tabular-nums">
              {describeMonthlyCalls(accountsQuery.data.calls_this_month)}
            </span>
          </>
        ) : null}
      </p>

      {composio.account_status === "pending" && redirectUrl ? (
        <div className="rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3 text-xs text-[var(--text-secondary)]">
          <p>
            Waiting for sign-in to finish in the other tab. If it did not open, open it here:
          </p>
          <a
            href={redirectUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="mt-1.5 inline-flex items-center gap-1 font-medium text-[var(--accent-text)] underline underline-offset-2"
          >
            <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
            Open sign-in page
          </a>
        </div>
      ) : null}

      {composio.account_status === "expired" ? (
        <InlineAlert>
          Your sign-in for {connector.name} expired. Reconnect so agents can use it again.
        </InlineAlert>
      ) : null}

      {composio.account_status === "failed" ? (
        <p className="rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3 text-xs text-[var(--text-secondary)]">
          Sign-in was not finished. Start sign-in again to connect {connector.name}.
        </p>
      ) : null}

      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          variant={composio.account_status === "active" ? "secondary" : "primary"}
          disabled={connect.isPending || disconnect.isPending}
          onClick={() => void reconnect()}
        >
          <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
          {connect.isPending
            ? "Opening…"
            : composio.account_status === "disconnected"
              ? "Connect"
              : composio.account_status === "failed"
                ? "Start sign-in again"
                : "Reconnect"}
        </Button>

        <Button
          size="sm"
          variant="secondary"
          disabled={update.isPending}
          onClick={() => void toggleEnabled()}
        >
          {connector.enabled ? "Turn off" : "Turn on"}
        </Button>

        {newer && latestVersion ? (
          <Button
            size="sm"
            variant="secondary"
            disabled={updateVersion.isPending}
            onClick={() => void doUpdateVersion()}
          >
            <ArrowUpCircle className="h-3.5 w-3.5" aria-hidden="true" />
            {updateVersion.isPending ? "Updating…" : `Update to ${latestVersion}`}
          </Button>
        ) : null}

        {canDisconnect && !confirmDisconnect ? (
          <Button
            size="sm"
            variant="ghost"
            disabled={connect.isPending || disconnect.isPending}
            onClick={() => setConfirmDisconnect(true)}
          >
            <Unlink className="h-3.5 w-3.5" aria-hidden="true" />
            Disconnect
          </Button>
        ) : null}
      </div>

      {!connector.enabled ? (
        <p className="text-xs text-[var(--text-muted)]">
          Off: agents cannot see its tools and calls are refused.
        </p>
      ) : null}

      {confirmDisconnect ? (
        <div
          role="group"
          aria-label="Confirm disconnecting account"
          className="space-y-2 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3"
        >
          <p className="text-xs text-[var(--text)]">
            Disconnect {connector.name}? Agents will no longer be able to call its tools until you
            sign in again, and approvals given before stop working.
          </p>
          <div className="flex flex-wrap gap-2">
            <Button
              size="sm"
              variant="ghost"
              disabled={disconnect.isPending}
              onClick={() => setConfirmDisconnect(false)}
            >
              Keep connected
            </Button>
            <Button
              size="sm"
              variant="danger"
              disabled={disconnect.isPending}
              onClick={() => void doDisconnect()}
            >
              {disconnect.isPending ? "Disconnecting…" : "Confirm disconnect"}
            </Button>
          </div>
        </div>
      ) : null}
    </Card>
  );
}

function ComposioToolsCard({
  companyId,
  connector,
  toolsQuery,
}: {
  companyId: CompanyId;
  connector: Connector;
  toolsQuery: ReturnType<typeof useComposioToolkitTools>;
}) {
  const { connection } = useApi();
  const settingsQuery = useCompanySettings(companyId);
  const supportsToolControls = hasConnectorToolControls(connection.server);
  const outsideCallsOff =
    hasComposioDirect(connection.server) && settingsQuery.data?.outside_calls_need_approval === false;
  const setApproval = useSetToolApproval();
  const update = useUpdateConnector();
  const [error, setError] = useState<string | null>(null);

  const tools = useMemo(() => toolsQuery.data?.tools ?? [], [toolsQuery.data?.tools]);
  const readCount = useMemo(() => tools.filter((t) => t.read_only).length, [tools]);
  const writeCount = tools.length - readCount;
  const disabledSet = useMemo(
    () => new Set(connector.disabled_tools ?? []),
    [connector.disabled_tools],
  );
  const enabledCount = useMemo(
    () => tools.filter((t) => !disabledSet.has(t.name)).length,
    [tools, disabledSet],
  );

  async function toggleApproval(tool: string, next: boolean) {
    setError(null);
    try {
      await setApproval.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        tool,
        needs_approval: next,
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not change the approval setting."));
    }
  }

  async function requireAll() {
    setError(null);
    try {
      await update.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        approval: { type: "always" },
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not change the approval setting."));
    }
  }

  async function setDisabledTools(disabledTools: string[]) {
    if (update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        disabled_tools: disabledTools,
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not update enabled tools."));
    }
  }

  return (
    <Card className="space-y-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-baseline gap-2">
          <h2 className="text-sm font-semibold text-[var(--text)]">Tools</h2>
          {toolsQuery.data ? (
            <span className="text-xs text-[var(--text-muted)] tabular-nums">
              {supportsToolControls
                ? `${enabledCount} of ${tools.length} enabled`
                : `${tools.length} ${tools.length === 1 ? "tool" : "tools"}`}
              {readCount > 0 ? ` · ${readCount} read · ${writeCount} write` : ""}
            </span>
          ) : null}
        </div>
        <Button
          size="sm"
          variant="secondary"
          disabled={toolsQuery.isFetching}
          onClick={() => void toolsQuery.refetch()}
        >
          <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
          {toolsQuery.isFetching ? "Loading…" : "Refresh tools"}
        </Button>
      </div>
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      <p className="text-xs text-[var(--text-secondary)]" data-testid="approval-rule">
        {describeApproval(connector.approval)}
      </p>

      {toolsQuery.isLoading ? (
        <LoadingState label="Loading toolkit tools…" />
      ) : toolsQuery.isError ? (
        <InlineAlert>
          {formatErrorMessage(toolsQuery.error, "Could not load tools from Composio.")}
        </InlineAlert>
      ) : toolsQuery.data ? (
        <div className="space-y-2.5">
          <ConnectorToolsList
            connector={connector}
            tools={tools}
            supportsToolControls={supportsToolControls}
            outsideCallsOff={outsideCallsOff}
            approvalPending={setApproval.isPending}
            updatePending={update.isPending}
            onToggleApproval={toggleApproval}
            onRequireAllApproval={requireAll}
            onSetDisabledTools={setDisabledTools}
            filterLabel="Filter toolkit tools"
          />
          {toolsQuery.data.skipped_total > 0 ? (
            <p className="text-xs text-[var(--text-muted)]">
              {toolsQuery.data.skipped_total} tool{toolsQuery.data.skipped_total === 1 ? "" : "s"} not
              passed on (zerohead only accepts plain names of a sensible size):{" "}
              {toolsQuery.data.skipped
                .map((s) => `${s.name} (${s.reason.replace(/_/g, " ")})`)
                .join(", ")}
            </p>
          ) : null}
          <p className="text-xs text-[var(--text-muted)]">
            Descriptions are Composio&apos;s own words, shown here as plain text.
          </p>
        </div>
      ) : null}
    </Card>
  );
}

function Header({ companyId, connector }: { companyId: CompanyId; connector: Connector }) {
  const update = useUpdateConnector();
  const setCredential = useSetConnectorCredential();
  const [replacing, setReplacing] = useState(false);
  const [credential, setCredentialText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  async function toggle() {
    setError(null);
    setNotice(null);
    try {
      await update.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        enabled: !connector.enabled,
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not change the connector."));
    }
  }

  async function replace(event: React.FormEvent) {
    event.preventDefault();
    setError(null);
    setNotice(null);
    try {
      await setCredential.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        credential,
      });
      // Nothing of it stays in the page.
      setCredentialText("");
      setReplacing(false);
      setNotice("Credential replaced. Approvals given before are no longer usable.");
    } catch (err) {
      setError(formatErrorMessage(err, "Could not replace the credential."));
    }
  }

  return (
    <Card className="space-y-3 p-4">
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}
      <div className="flex flex-wrap items-center gap-2">
        <ConnectorNameHeading companyId={companyId} connector={connector} onError={setError} />
        <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-mono text-xs text-[var(--text-secondary)]">
          x_{connector.slug}_
        </span>
        {connector.preset ? (
          <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-xs text-[var(--text-secondary)]">
            preset
          </span>
        ) : null}
        <span
          className={`rounded px-1.5 py-0.5 text-xs font-semibold ${
            connector.enabled
              ? "bg-[var(--success-soft)] text-[var(--success)]"
              : "bg-[var(--surface-subtle)] text-[var(--text-secondary)]"
          }`}
        >
          {connector.enabled ? "On" : "Off"}
        </span>
      </div>
      <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2">
        <div className="sm:col-span-2">
          <dt className="text-xs text-[var(--text-muted)]">Address</dt>
          <dd className="mt-0.5 font-mono text-xs break-all text-[var(--text-secondary)]">
            {connector.url}
          </dd>
        </div>
        <div>
          <dt className="text-xs text-[var(--text-muted)]">Authentication</dt>
          <dd className="mt-0.5 text-[var(--text)]">{describeAuth(connector.auth)}</dd>
        </div>
        {connector.auth.type !== "none" ? (
          <div>
            <dt className="text-xs text-[var(--text-muted)]">Credential</dt>
            <dd className="mt-0.5 flex items-center gap-2 text-[var(--text)]">
              <KeyRound className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
              <span data-testid="credential-state">
                {connector.credential_set ? "Set" : "Not set"}
              </span>
              {!replacing ? (
                <Button size="sm" variant="secondary" onClick={() => setReplacing(true)}>
                  Replace
                </Button>
              ) : null}
            </dd>
          </div>
        ) : null}
      </dl>
      {replacing ? (
        <form
          onSubmit={(event) => void replace(event)}
          className="space-y-2.5 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3"
        >
          <Field
            label="New credential"
            htmlFor="replace-credential"
            hint="Typed once. The old one is deleted, and approvals given for it stop working."
          >
            <Input
              id="replace-credential"
              type="password"
              autoComplete="new-password"
              value={credential}
              required
              onChange={(event) => setCredentialText(event.target.value)}
            />
          </Field>
          <div className="grid grid-cols-2 gap-2">
            <Button
              variant="ghost"
              disabled={setCredential.isPending}
              onClick={() => {
                setCredentialText("");
                setReplacing(false);
              }}
            >
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={setCredential.isPending}>
              {setCredential.isPending ? "Saving…" : "Save credential"}
            </Button>
          </div>
        </form>
      ) : null}
      <div className="border-t border-[var(--border)] pt-3">
        <Button size="sm" variant="secondary" disabled={update.isPending} onClick={() => void toggle()}>
          {connector.enabled ? "Turn off" : "Turn on"}
        </Button>
        <p className="mt-1.5 text-xs text-[var(--text-muted)]">
          {connector.enabled
            ? "Turned off, its tools disappear for every agent and calls are refused."
            : "Off: no agent sees its tools and calls are refused."}
        </p>
      </div>
    </Card>
  );
}

function ToolsCard({ companyId, connector }: { companyId: CompanyId; connector: Connector }) {
  const test = useTestConnector();
  const { connection } = useApi();
  const settingsQuery = useCompanySettings(companyId);
  const supportsToolControls = hasConnectorToolControls(connection.server);
  const outsideCallsOff =
    hasComposioDirect(connection.server) && settingsQuery.data?.outside_calls_need_approval === false;
  const setApproval = useSetToolApproval();
  const update = useUpdateConnector();
  const [error, setError] = useState<string | null>(null);
  const result: ConnectorTestResult | undefined = test.data;

  const tools = useMemo(() => (result?.ok ? result.tools : []), [result]);
  const readCount = useMemo(() => tools.filter((t) => t.read_only).length, [tools]);
  const writeCount = tools.length - readCount;
  const disabledSet = useMemo(
    () => new Set(connector.disabled_tools ?? []),
    [connector.disabled_tools],
  );
  const enabledCount = useMemo(
    () => tools.filter((t) => !disabledSet.has(t.name)).length,
    [tools, disabledSet],
  );

  async function runTest() {
    setError(null);
    try {
      await test.mutateAsync({ company_id: companyId, connector_id: connector.id });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not test the connector."));
    }
  }

  async function toggleApproval(tool: string, next: boolean) {
    setError(null);
    try {
      await setApproval.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        tool,
        needs_approval: next,
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not change the approval setting."));
    }
  }

  async function requireAll() {
    setError(null);
    try {
      await update.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        approval: { type: "always" },
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not change the approval setting."));
    }
  }

  async function setDisabledTools(disabledTools: string[]) {
    if (update.isPending) return;
    setError(null);
    try {
      await update.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        disabled_tools: disabledTools,
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not update enabled tools."));
    }
  }

  return (
    <Card className="space-y-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-baseline gap-2">
          <h2 className="text-sm font-semibold text-[var(--text)]">Tools</h2>
          {result?.ok ? (
            <span className="text-xs text-[var(--text-muted)] tabular-nums">
              {supportsToolControls
                ? `${enabledCount} of ${tools.length} enabled`
                : `${tools.length} ${tools.length === 1 ? "tool" : "tools"}`}
              {readCount > 0 ? ` · ${readCount} read · ${writeCount} write` : ""}
            </span>
          ) : null}
        </div>
        <Button
          size="sm"
          variant="secondary"
          disabled={test.isPending}
          onClick={() => void runTest()}
        >
          <PlugZap className="h-3.5 w-3.5" aria-hidden="true" />
          {test.isPending ? "Testing…" : "Test connection"}
        </Button>
      </div>
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      <p className="text-sm text-[var(--text-secondary)]" data-testid="approval-rule">
        {describeApproval(connector.approval)}
      </p>
      {!result?.ok && connector.approval.type !== "always" ? (
        <Button size="sm" variant="ghost" disabled={update.isPending} onClick={() => void requireAll()}>
          Require approval for every tool
        </Button>
      ) : null}

      {result && !result.ok && result.error ? (
        <InlineAlert data-testid="test-failure">{describeTestFailure(result.error)}</InlineAlert>
      ) : null}
      {result?.ok ? (
        <div className="space-y-2.5">
          <InlineAlert tone="success">
            <span className="inline-flex items-center gap-1.5">
              <CheckCircle2 className="h-3.5 w-3.5" aria-hidden="true" />
              Connected. The server offers {result.tools.length} tool
              {result.tools.length === 1 ? "" : "s"} zerohead can pass on.
            </span>
          </InlineAlert>
          {result.tools.length > 0 ? (
            <ConnectorToolsList
              connector={connector}
              tools={result.tools}
              supportsToolControls={supportsToolControls}
              outsideCallsOff={outsideCallsOff}
              approvalPending={setApproval.isPending}
              updatePending={update.isPending}
              onToggleApproval={toggleApproval}
              onRequireAllApproval={requireAll}
              onSetDisabledTools={setDisabledTools}
              filterLabel="Filter connector tools"
            />
          ) : null}
          {result.skipped_total > 0 ? (
            <p className="text-xs text-[var(--text-muted)]">
              {result.skipped_total} tool{result.skipped_total === 1 ? "" : "s"} not passed on
              (zerohead only accepts plain names of a sensible size):{" "}
              {result.skipped.map((s) => `${s.name} (${s.reason.replace(/_/g, " ")})`).join(", ")}
            </p>
          ) : null}
          <p className="text-xs text-[var(--text-muted)]">
            Descriptions are the server's own words, shown here as plain text.
          </p>
        </div>
      ) : null}
    </Card>
  );
}

function AccessCard({
  companyId,
  connector,
  availableTools,
}: {
  companyId: CompanyId;
  connector: Connector;
  availableTools?: readonly ConnectorToolInfo[] | undefined;
}) {
  const isComposio = connector.kind === "composio";
  const { connection } = useApi();
  const settingsQuery = useCompanySettings(companyId);
  const agentsQuery = useAgents(companyId);
  const grantsQuery = useConnectorGrants(companyId, { connector_id: connector.id });
  const grant = useGrantConnector();
  const revoke = useRevokeConnector();
  const knownQuery = useKnownAgents(companyId);
  const agents: Agent[] = agentsQuery.data ?? [];
  // Existing grants are records (an archived agent's stays, inert); the picker offers the live team.
  const names = useMemo(
    () => new Map((knownQuery.data ?? agents).map((a) => [a.id, a.name])),
    [knownQuery.data, agents],
  );
  const [agentId, setAgentId] = useState("");
  const [whole, setWhole] = useState(!isComposio);
  const [toolText, setToolText] = useState("");
  const [pickedTools, setPickedTools] = useState<string[]>([]);
  const [pickerFilter, setPickerFilter] = useState("");
  const [showGrantForm, setShowGrantForm] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const sortedTools = useMemo(
    () => (availableTools ? sortToolsReadOnlyFirst(availableTools) : []),
    [availableTools],
  );
  const hasPicker = sortedTools.length > 0;
  const filteredPickerTools = useMemo(() => {
    const q = pickerFilter.trim().toLowerCase();
    if (!q) return sortedTools;
    return sortedTools.filter(
      (t) => t.name.toLowerCase().includes(q) || t.description.toLowerCase().includes(q),
    );
  }, [sortedTools, pickerFilter]);

  function togglePicked(name: string) {
    setPickedTools((prev) =>
      prev.includes(name) ? prev.filter((item) => item !== name) : [...prev, name],
    );
  }

  function selectReadOnly() {
    setPickedTools(sortedTools.filter((t) => t.read_only).map((t) => t.name));
  }

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    setError(null);
    const tools = hasPicker ? pickedTools : parseToolNames(toolText);
    if (!whole && tools.length === 0) {
      setError(
        hasPicker
          ? "Pick at least one tool, or grant the whole connector."
          : "Name at least one tool, or grant the whole connector.",
      );
      return;
    }
    const scope: ConnectorGrantScope = whole
      ? { type: "connector" }
      : { type: "tools", tools };
    try {
      await grant.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        agent_id: agentId,
        scope,
      });
      setToolText("");
      setPickedTools([]);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not grant access."));
    }
  }

  async function remove(id: string) {
    setError(null);
    try {
      await revoke.mutateAsync({
        company_id: companyId,
        connector_id: connector.id,
        agent_id: id,
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not take the access away."));
    }
  }

  const grants = grantsQuery.data ?? [];
  const supportsAllConnectors = hasAllConnectors(connection.server);
  const supportsToolControls = hasConnectorToolControls(connection.server);
  const settingsPending = supportsAllConnectors && settingsQuery.isLoading;
  const granularAccessOn = Boolean(settingsQuery.data?.granular_connector_access);
  const disabledSet = useMemo(
    () => new Set(connector.disabled_tools ?? []),
    [connector.disabled_tools],
  );
  const filteredReadPickerTools = useMemo(
    () => filteredPickerTools.filter((t) => t.read_only === true),
    [filteredPickerTools],
  );
  const filteredWritePickerTools = useMemo(
    () => filteredPickerTools.filter((t) => t.read_only !== true),
    [filteredPickerTools],
  );

  if (supportsToolControls && settingsPending) {
    return (
      <Card className="p-4">
        <p className="text-xs text-[var(--text-muted)]">Loading access settings…</p>
      </Card>
    );
  }

  if (supportsToolControls && !granularAccessOn) {
    return (
      <Card className="p-4" data-testid="connector-access-default-note">
        <p className="text-xs text-[var(--text-secondary)]">
          All agents can use enabled tools ·{" "}
          <Link
            to={CONNECTORS_SETTINGS_PATH}
            className="font-medium text-[var(--accent-text)] underline underline-offset-2"
          >
            Enable granular control in Settings
          </Link>
        </p>
      </Card>
    );
  }

  const allConnectorsOn =
    supportsAllConnectors && Boolean(settingsQuery.data?.agents_use_all_connectors);
  const collapseGrantByDefault = allConnectorsOn || settingsPending;
  const explicitIds = new Set(grants.map((g) => g.agent_id));
  const excluded = allConnectorsOn
    ? agents.filter((a) => a.use_all_connectors === false && !explicitIds.has(a.id))
    : [];
  const optedIn =
    supportsAllConnectors && !allConnectorsOn
      ? agents.filter((a) => a.use_all_connectors === true && !explicitIds.has(a.id))
      : [];

  const renderPickerList = (items: readonly ConnectorToolInfo[], label: string) => (
    <ul
      aria-label={label}
      className="grid grid-cols-1 gap-1.5 sm:grid-cols-2 lg:grid-cols-3"
    >
      {items.map((tool) => {
        const checked = pickedTools.includes(tool.name);
        const isDisabled = disabledSet.has(tool.name);
        return (
          <li
            key={tool.name}
            className="rounded-lg border border-[var(--border)] bg-[var(--surface)] px-2.5"
          >
            <label className="flex min-h-11 cursor-pointer items-center gap-2 py-1.5 text-xs">
              <input
                type="checkbox"
                className="h-4 w-4 shrink-0 cursor-pointer accent-[var(--accent-solid)]"
                checked={checked}
                onChange={() => togglePicked(tool.name)}
              />
              <span className="font-mono font-medium break-all text-[var(--text)]">
                {tool.name}
                {isDisabled ? (
                  <span className="ml-1 font-sans font-normal text-[var(--text-muted)]">
                    (disabled)
                  </span>
                ) : null}
              </span>
            </label>
          </li>
        );
      })}
    </ul>
  );
  return (
    <Card className="space-y-3 p-4">
      <h2 className="text-sm font-semibold text-[var(--text)]">Who may use it</h2>
      {allConnectorsOn ? (
        <p className="text-xs text-[var(--text-secondary)]">
          {connector.enabled
            ? "Every agent can use it (company setting)"
            : "Switched off. When on, every agent can use it (company setting)"}
          {excluded.length > 0 ? `, except: ${excluded.map((a) => a.name).join(", ")}` : ""}.
        </p>
      ) : optedIn.length > 0 ? (
        <p className="text-xs text-[var(--text-secondary)]">
          {connector.enabled
            ? "Agents that can use every connector: "
            : "Switched off. When on, agents that can use every connector: "}
          {optedIn.map((a) => a.name).join(", ")}.
        </p>
      ) : (
        <p className="text-xs text-[var(--text-muted)]">
          An agent sees and can call nothing from a connector until you grant it.
        </p>
      )}
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      {grants.length === 0 ? (
        <p className="text-sm text-[var(--text-secondary)]">
          {allConnectorsOn || optedIn.length > 0
            ? "No explicit grants."
            : "No agent may use this connector."}
        </p>
      ) : (
        <ul className="divide-y divide-[var(--border)] overflow-hidden rounded-xl border border-[var(--border)]">
          {grants.map((g) => (
            <li key={g.agent_id} className="flex items-center justify-between gap-3 px-3 py-2">
              <div className="min-w-0 text-sm">
                <Link
                  to={`/agents/${g.agent_id}`}
                  className="font-medium text-[var(--accent-text)] hover:underline"
                >
                  {names.get(g.agent_id) ?? `Agent ${g.agent_id.slice(0, 8)}`}
                </Link>
                <p className="text-xs break-words text-[var(--text-muted)]">
                  {describeScope(g.scope)}
                </p>
              </div>
              <Button
                size="sm"
                variant="ghost"
                aria-label={`Take access away from ${names.get(g.agent_id) ?? g.agent_id}`}
                disabled={revoke.isPending}
                onClick={() => void remove(g.agent_id)}
              >
                Revoke
              </Button>
            </li>
          ))}
        </ul>
      )}
      {collapseGrantByDefault ? (
        <div className="border-t border-[var(--border)] pt-3">
          <Button
            size="sm"
            variant="ghost"
            aria-expanded={showGrantForm}
            onClick={() => {
              setShowGrantForm((v) => {
                if (v) setError(null);
                return !v;
              });
            }}
          >
            {showGrantForm ? "Hide" : "Customize per agent"}
          </Button>
        </div>
      ) : null}
      {!collapseGrantByDefault || showGrantForm ? (
        <form
          onSubmit={(event) => void submit(event)}
          className={
            collapseGrantByDefault ? "space-y-3" : "space-y-3 border-t border-[var(--border)] pt-3"
          }
        >
          <h3 className="text-xs font-semibold tracking-wide text-[var(--text-muted)] uppercase">
            Give an agent access
          </h3>
          <Field label="Agent" htmlFor="grant-agent">
            <Select
              id="grant-agent"
              value={agentId}
              required
              onChange={(event) => setAgentId(event.target.value)}
            >
              <option value="">Choose an agent…</option>
              {agents.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
            </Select>
          </Field>
          <Field label="What it may use" htmlFor="grant-scope">
            <Select
              id="grant-scope"
              value={whole ? "connector" : "tools"}
              onChange={(event) => setWhole(event.target.value === "connector")}
            >
              <option value="tools">
                {hasPicker ? "Only the tools I pick" : "Only the tools I name"}
              </option>
              <option value="connector">Every tool of this connector</option>
            </Select>
          </Field>
          {!whole ? (
            hasPicker ? (
              <div className="space-y-2" data-testid="grant-tool-picker">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="text-xs font-medium text-[var(--text-secondary)]">
                    Pick tools ({pickedTools.length} selected)
                  </span>
                  <div className="flex flex-wrap gap-1.5">
                    {sortedTools.some((t) => t.read_only) ? (
                      <Button size="sm" variant="secondary" onClick={selectReadOnly}>
                        Select read-only
                      </Button>
                    ) : null}
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => setPickedTools(sortedTools.map((t) => t.name))}
                    >
                      Select all
                    </Button>
                    {pickedTools.length > 0 ? (
                      <Button size="sm" variant="ghost" onClick={() => setPickedTools([])}>
                        Clear
                      </Button>
                    ) : null}
                  </div>
                </div>
                {sortedTools.length > 5 ? (
                  <Input
                    aria-label="Filter tools to grant"
                    placeholder="Filter tools…"
                    className="min-h-11 text-base"
                    value={pickerFilter}
                    onChange={(event) => setPickerFilter(event.target.value)}
                  />
                ) : null}
                <div className="max-h-64 space-y-2.5 overflow-y-auto rounded-xl border border-[var(--border)] bg-[var(--surface-subtle)] p-2.5">
                  {filteredReadPickerTools.length > 0 && filteredWritePickerTools.length > 0 ? (
                    <>
                      <div className="space-y-1.5">
                        <p className="text-[11px] font-semibold tracking-wide text-[var(--text-muted)] uppercase">
                          Read tools ({filteredReadPickerTools.length})
                        </p>
                        {renderPickerList(filteredReadPickerTools, "Pick read tools to grant")}
                      </div>
                      <div className="space-y-1.5">
                        <p className="text-[11px] font-semibold tracking-wide text-[var(--text-muted)] uppercase">
                          Write tools ({filteredWritePickerTools.length})
                        </p>
                        {renderPickerList(filteredWritePickerTools, "Pick write tools to grant")}
                      </div>
                    </>
                  ) : (
                    renderPickerList(filteredPickerTools, "Pick tools to grant")
                  )}
                </div>
              </div>
            ) : (
              <Field
                label="Tool names"
                htmlFor="grant-tools"
                hint="Separated by commas. Test the connection to see the names."
              >
                <Input
                  id="grant-tools"
                  value={toolText}
                  autoCapitalize="none"
                  onChange={(event) => setToolText(event.target.value)}
                />
              </Field>
            )
          ) : null}
          <Button type="submit" variant="primary" disabled={grant.isPending || !agentId}>
            {grant.isPending ? "Saving…" : "Grant access"}
          </Button>
        </form>
      ) : null}
    </Card>
  );
}

function RemoveCard({ companyId, connector }: { companyId: CompanyId; connector: Connector }) {
  const remove = useDeleteConnector();
  const navigate = useNavigate();
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function confirm() {
    setError(null);
    try {
      await remove.mutateAsync({ company_id: companyId, connector_id: connector.id });
      void navigate("/connectors");
    } catch (err) {
      setError(formatErrorMessage(err, "Could not remove the connector."));
      setConfirming(false);
    }
  }

  return (
    <div className="space-y-2.5 border-t border-[var(--border)] pt-3">
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      {!confirming ? (
        <Button variant="danger" size="sm" onClick={() => setConfirming(true)}>
          <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
          Remove connector
        </Button>
      ) : (
        <div
          role="group"
          aria-label="Confirm removing the connector"
          className="space-y-2.5 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3"
        >
          <p className="text-sm text-[var(--text)]">
            Remove {connector.name}? Its credential and every grant are deleted, and approvals
            waiting on it stop working. The history of its calls stays.
          </p>
          <div className="grid grid-cols-2 gap-2">
            <Button variant="ghost" disabled={remove.isPending} onClick={() => setConfirming(false)}>
              Keep it
            </Button>
            <Button variant="danger" disabled={remove.isPending} onClick={() => void confirm()}>
              {remove.isPending ? "Removing…" : "Remove it"}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
