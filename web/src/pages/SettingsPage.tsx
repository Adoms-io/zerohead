import { lazy, Suspense, useState } from "react";
import { Link } from "react-router";
import {
  ArrowLeft,
  Bot,
  LogOut,
  RefreshCw,
  Shield,
  Smartphone,
  Terminal,
  Trash2,
  Wifi,
} from "lucide-react";
import { useDevices, useHarnesses, useHealth, useRevokeDevice } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasHarnesses } from "../api/serverInfo";
import type { Device } from "../api/types";
import { ConnectionPill } from "../components/Badges";
import { OpenRouterCard } from "../components/OpenRouterCard";
import { ChatBridgeCard } from "../components/ChatBridgeCard";
import { ComposioCard } from "../components/ComposioCard";
import { NotificationsCard } from "../components/NotificationsCard";
import { OtherComputersCard } from "../components/OtherComputersCard";
import { OwnInstructionsCard } from "../components/OwnInstructionsCard";
import { ExportCompanyCard } from "../components/ExportCompanyCard";
import { CompanySkillsApprovalCard } from "../components/CompanySkillsApprovalCard";
import { WorkspaceSettingsCard } from "../components/WorkspaceSettingsCard";
import { HiringCard } from "../components/HiringCard";
import { ConnectorsForAgentsCard } from "../components/ConnectorsForAgentsCard";
import { DefaultFallbackCard } from "../components/DefaultFallbackCard";
import { OutsideToolsCard } from "../components/OutsideToolsCard";
import { PairDeviceCard } from "../components/PairDeviceCard";
import { RemoteAccessCard } from "../components/RemoteAccessCard";
import { ThemeCard } from "../components/ThemeCard";
import { UpdatesCard } from "../components/UpdatesCard";
import { useHosted } from "../hosted/context";
import {
  Button,
  Card,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime, formatTimestamp } from "../lib/format";
import { AGENT_TOOLS_PATH } from "../lib/harness";

// The hosted app's own card. In the build the computer serves this is `null`, and the code is not
// part of the bundle.
const NewsByEmailCard = __ZEROHEAD_HOSTED__
  ? lazy(() => import("../hosted/marketing").then((m) => ({ default: m.NewsByEmailCard })))
  : null;

export function SettingsPage() {
  const {
    client,
    connection,
    deviceId,
    isRemote,
    activeRemote,
    selectComputer,
    unpairLocal,
    reconnectNow,
  } = useApi();
  const hosted = useHosted();
  const [confirmForget, setConfirmForget] = useState(false);
  const [sessionError, setSessionError] = useState<string | null>(null);
  const devicesQuery = useDevices();
  const healthQuery = useHealth();
  const revokeDevice = useRevokeDevice();

  const [confirmRevokeId, setConfirmRevokeId] = useState<string | null>(null);
  const [revokeError, setRevokeError] = useState<string | null>(null);

  const devices = devicesQuery.data ?? [];
  const currentDeviceId = connection.device?.id ?? deviceId;
  const hasConnectDevices = devices.some((device) => device.connect_device_id);
  const currentDevice =
    connection.device ??
    devices.find((d) => d.id === currentDeviceId) ??
    null;

  const isOfflineUnloaded =
    devicesQuery.data === undefined &&
    !devicesQuery.isError &&
    connection.state !== "connected";

  async function handleRevoke(device: Device) {
    setRevokeError(null);
    try {
      await revokeDevice.mutateAsync(device.id);
      setConfirmRevokeId(null);
      // Hosted or proxied remote: the remote computer closes its session itself, never local sign-out.
      if (device.id === currentDeviceId && !hosted && !isRemote) {
        unpairLocal();
      }
    } catch (err) {
      setRevokeError(formatErrorMessage(err, "Could not revoke device."));
    }
  }

  return (
    <div className="space-y-5">
      <PageHeader
        title="Settings"
        subtitle="Connection state, this device, the theme and paired devices."
      />

      {/* Connection card */}
      <Card className="space-y-3 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
            <Wifi className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
            Connection
          </h2>
          <Button size="sm" variant="secondary" onClick={reconnectNow}>
            <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
            Reconnect
          </Button>
        </div>

        <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-3">
          <div>
            <dt className="text-xs text-[var(--text-muted)]">Status</dt>
            <dd className="mt-1">
              <ConnectionPill state={connection.state} />
            </dd>
          </div>
          <div>
            <dt className="text-xs text-[var(--text-muted)]">Server version</dt>
            <dd className="mt-0.5 font-mono text-xs text-[var(--text)]">
              {hosted || isRemote
                ? connection.server?.version
                  ? `v${connection.server.version}`
                  : connection.server
                    ? "Not reported"
                    : "Checking…"
                : healthQuery.data
                  ? `v${healthQuery.data.version}`
                  : healthQuery.isLoading
                    ? "Checking…"
                    : "Unreachable"}
            </dd>
          </div>
          <div>
            <dt className="text-xs text-[var(--text-muted)]">Last connected</dt>
            <dd className="mt-0.5 text-xs text-[var(--text-secondary)] tabular-nums">
              {connection.lastConnectedAt
                ? formatTimestamp(connection.lastConnectedAt)
                : "—"}
            </dd>
          </div>
        </dl>

        <p className="break-all font-mono text-xs text-[var(--text-muted)]">
          {hosted
            ? `${hosted.computer.name} through ${hosted.serviceUrl}`
            : isRemote
              ? `${activeRemote?.name ?? connection.remote?.name ?? "Other computer"} through this computer`
              : client.getUrl()}
        </p>

        {connection.lastError ? (
          <p className="text-xs text-[var(--text-secondary)]">
            Last notice: {connection.lastError}
          </p>
        ) : null}
      </Card>

      {/* This device */}
      <Card className="space-y-3 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
            <Smartphone className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
            This device
          </h2>
          {hosted ? null : isRemote ? (
            <Button size="sm" variant="secondary" onClick={() => selectComputer(null)}>
              <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
              Switch back to This computer
            </Button>
          ) : (
            <Button size="sm" variant="secondary" onClick={unpairLocal}>
              <LogOut className="h-3.5 w-3.5" aria-hidden="true" />
              Sign out locally
            </Button>
          )}
        </div>

        {currentDevice ? (
          <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-3">
            <div>
              <dt className="text-xs text-[var(--text-muted)]">Name</dt>
              <dd className="mt-0.5 font-medium text-[var(--text)]">
                {currentDevice.name}
              </dd>
            </div>
            <div>
              <dt className="text-xs text-[var(--text-muted)]">Device ID</dt>
              <dd className="mt-0.5 break-all font-mono text-xs text-[var(--text-secondary)]">
                {currentDevice.id}
              </dd>
            </div>
            <div>
              <dt className="text-xs text-[var(--text-muted)]">Paired</dt>
              <dd className="mt-0.5 text-xs text-[var(--text-secondary)] tabular-nums">
                {formatTimestamp(currentDevice.created_at)}
              </dd>
            </div>
          </dl>
        ) : (
          <p className="text-xs text-[var(--text-muted)]">
            Waiting for connection details…
          </p>
        )}

        {hosted ? (
          <div className="space-y-2.5 border-t border-[var(--border)] pt-3">
            <p className="text-xs text-[var(--text-muted)]">
              {hosted.account
                ? `Signed in as ${hosted.account.user.email}. Signing out ends the account session at the service; this device and its key stay, so signing in again reuses them.`
                : `Paired with a code. This device reaches ${hosted.computer.name} only, and has no account.`}
            </p>
            {sessionError ? <InlineAlert>{sessionError}</InlineAlert> : null}
            <div className="flex flex-wrap gap-2">
              {hosted.account ? (
                <>
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => void hosted.signOut().catch((err: unknown) => setSessionError(formatErrorMessage(err, "Could not sign out.")))}
                  >
                    <LogOut className="h-3.5 w-3.5" aria-hidden="true" />
                    Sign out
                  </Button>
                  <Button size="sm" variant="secondary" onClick={hosted.switchComputer}>
                    Choose another computer
                  </Button>
                </>
              ) : null}
              {confirmForget ? (
                <>
                  <Button size="sm" variant="ghost" onClick={() => setConfirmForget(false)}>
                    Cancel
                  </Button>
                  <Button
                    size="sm"
                    variant="danger"
                    onClick={() =>
                      void hosted.forgetDevice().catch((err: unknown) =>
                        setSessionError(formatErrorMessage(err, "Could not forget this device.")),
                      )
                    }
                  >
                    Forget this device
                  </Button>
                </>
              ) : (
                <Button size="sm" variant="ghost" onClick={() => setConfirmForget(true)}>
                  Forget this device…
                </Button>
              )}
            </div>
            {confirmForget ? (
              <p className="text-xs text-[var(--text-secondary)]">
                {hosted.account
                  ? "This removes the key from this browser and the device from your account. To use this browser again, register it again."
                  : "This removes the key from this browser and the device from your computer. To use this browser again, pair it again with a new code."}
              </p>
            ) : null}
          </div>
        ) : null}
      </Card>

      <AgentToolsSummary />

      <OwnInstructionsCard />
      <CompanySkillsApprovalCard />
      <WorkspaceSettingsCard />
      <HiringCard />
      <ConnectorsForAgentsCard />
      <OutsideToolsCard />
      <DefaultFallbackCard />
      <ExportCompanyCard />

      <ComposioCard />

      <OpenRouterCard />
      <ChatBridgeCard />

      <ThemeCard />

      <UpdatesCard />

      <NotificationsCard />

      {/* The account's own choice, at the service: a device paired with a code has no account. */}
      {NewsByEmailCard && hosted?.account ? (
        <Suspense fallback={null}>
          <NewsByEmailCard />
        </Suspense>
      ) : null}

      {hosted || isRemote ? null : <PairDeviceCard />}

      <OtherComputersCard />

      <RemoteAccessCard />

      {/* Paired devices list */}
      <Card className="space-y-3 p-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
            <Shield className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
            Paired devices
          </h2>
          <span className="text-xs text-[var(--text-muted)] tabular-nums">
            {devices.length} total
          </span>
        </div>

        {hosted || isRemote ? null : (
          <div className="rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] px-3 py-2 text-xs text-[var(--text-secondary)]">
            <span className="inline-flex items-center gap-1.5 font-medium text-[var(--text)]">
              <Terminal className="h-3.5 w-3.5" aria-hidden="true" />
              Pair another device:
            </span>{" "}
            run <code className="font-mono text-[var(--text)]">zerohead pair</code> on the
            server and open the printed link on your phone or browser.
          </div>
        )}
        {hasConnectDevices ? (
          <p className="text-xs text-[var(--text-muted)]" data-testid="connect-revoke-note">
            A device that connects through Connect is also <strong>refused</strong> when you
            revoke it here, so it cannot come straight back with a new pass. Only{" "}
            <strong>Allow</strong>, in Remote access above, lets it in again.
          </p>
        ) : null}

        {revokeError ? <InlineAlert>{revokeError}</InlineAlert> : null}

        {devicesQuery.isLoading ? (
          <LoadingState label="Loading paired devices…" />
        ) : isOfflineUnloaded ? (
          <OfflineState resource="paired devices" onReconnect={reconnectNow} />
        ) : devicesQuery.isError ? (
          <ErrorState
            message={formatErrorMessage(
              devicesQuery.error,
              "Could not load paired devices.",
            )}
            onRetry={() => void devicesQuery.refetch()}
          />
        ) : (
          <ul className="divide-y divide-[var(--border)] rounded-lg border border-[var(--border)]">
            {devices.map((device) => {
              const isCurrent = device.id === currentDeviceId;
              const confirming = confirmRevokeId === device.id;

              return (
                <li
                  key={device.id}
                  className="flex flex-col gap-2.5 px-3.5 py-3 sm:flex-row sm:items-center sm:justify-between"
                >
                  <div className="min-w-0 space-y-0.5">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-medium text-[var(--text)] break-words">
                        {device.name}
                      </span>
                      {isCurrent ? (
                        <span className="rounded bg-[var(--accent-soft)] px-1.5 py-0.5 text-xs font-medium text-[var(--accent-text)]">
                          This device
                        </span>
                      ) : null}
                      {device.connect_device_id ? (
                        <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 text-xs font-medium text-[var(--text-secondary)]">
                          Connect
                        </span>
                      ) : null}
                    </div>
                    <p className="text-xs text-[var(--text-muted)] tabular-nums">
                      Paired {formatRelativeTime(device.created_at)} · Last seen{" "}
                      {formatRelativeTime(device.last_seen_at)}
                    </p>
                    {confirming && device.connect_device_id ? (
                      <p className="text-xs text-[var(--text)]">
                        Revoking also refuses this device on the computer
                        {isCurrent ? " and ends your own session" : ""}. Only Allow brings it
                        back.
                      </p>
                    ) : null}
                  </div>

                  <div className="flex shrink-0 items-center gap-2">
                    {confirming ? (
                      <>
                        <Button
                          size="sm"
                          variant="ghost"
                          onClick={() => setConfirmRevokeId(null)}
                          disabled={revokeDevice.isPending}
                        >
                          Cancel
                        </Button>
                        <Button
                          size="sm"
                          variant="danger"
                          disabled={revokeDevice.isPending}
                          onClick={() => void handleRevoke(device)}
                        >
                          {revokeDevice.isPending ? "Revoking…" : "Confirm revoke"}
                        </Button>
                      </>
                    ) : (
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => setConfirmRevokeId(device.id)}
                      >
                        <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        Revoke
                      </Button>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </Card>
    </div>
  );
}

/** The agent tools in one line, with the way to the list. Left out on a computer that has none. */
function AgentToolsSummary() {
  const { connection } = useApi();
  const tools = useHarnesses();
  if (!hasHarnesses(connection.server)) return null;
  const list = tools.data ?? [];
  const connected = list.filter((tool) => tool.state === "connected").length;
  return (
    <Card className="space-y-2 p-4" data-testid="agent-tools-summary">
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
