import { useState } from "react";
import { Globe, Link2Off, ShieldCheck, ShieldOff, Smartphone, Trash2 } from "lucide-react";
import { useConnectStatus, useRemoveConnectDevice, useSetConnectDeviceAllowed } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasPairing } from "../api/serverInfo";
import type { ConnectDevice, ConnectStatus, RelayState } from "../api/types";
import { useHosted } from "../hosted/context";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime } from "../lib/format";
import { useNow } from "../lib/useNow";
import { CopyCommand } from "./CopyCommand";
import { Button, Card, ErrorState, InlineAlert, LoadingState, OfflineState } from "./ui";

const RELAY_LABELS: Record<RelayState, { label: string; tone: string; sentence: string }> = {
  not_linked: {
    label: "Not linked",
    tone: "text-[var(--text-muted)]",
    sentence: "This computer is not linked to Connect.",
  },
  connecting: {
    label: "Connecting",
    tone: "text-[var(--accent)]",
    sentence: "Connecting to the service.",
  },
  online: {
    label: "Online",
    tone: "text-[var(--success)]",
    sentence: "Connected. Your linked devices can reach this computer.",
  },
  offline: {
    label: "Offline",
    tone: "text-[var(--text-secondary)]",
    sentence: "The service cannot be reached. This computer keeps trying.",
  },
  replaced: {
    label: "Replaced",
    tone: "text-[var(--text-secondary)]",
    sentence:
      "Another connection took this computer's place at the service, so this one stopped. Restart zerohead on this computer to connect again.",
  },
  unlinked: {
    label: "Unlinked",
    tone: "text-[var(--danger)]",
    sentence:
      "The service no longer knows this computer. Link it again with zerohead connect.",
  },
  failed: {
    label: "Failed",
    tone: "text-[var(--danger)]",
    sentence: "The link could not start.",
  },
};

/**
 * The link command. The hosted app names its own address, which every version of the program
 * takes; the computer's own app leaves it to the program, which defaults to zerohead Connect.
 */
function linkCommand(serviceUrl: string | null): string {
  return serviceUrl ? `zerohead connect --url ${serviceUrl}` : "zerohead connect";
}

function DeviceRow({
  device,
  isThisDevice,
  onChange,
  onRemove,
  busy,
}: {
  device: ConnectDevice;
  isThisDevice: boolean;
  onChange: (device: ConnectDevice, allowed: boolean) => void;
  /** Absent when the computer cannot remove a device (an older one). */
  onRemove?: (device: ConnectDevice) => void;
  busy: boolean;
}) {
  const [confirming, setConfirming] = useState(false);
  const [removing, setRemoving] = useState(false);
  return (
    <li className="flex flex-col gap-2.5 px-3.5 py-3 sm:flex-row sm:items-center sm:justify-between">
      <div className="min-w-0 space-y-0.5">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-sm font-medium break-words text-[var(--text)]">{device.name}</span>
          {isThisDevice ? (
            <span className="rounded bg-[var(--accent-soft)] px-1.5 py-0.5 text-xs font-medium text-[var(--accent-text)]">
              This device
            </span>
          ) : null}
          {device.refused ? (
            <span className="rounded bg-[var(--danger-soft)] px-1.5 py-0.5 text-xs font-medium text-[var(--danger)]">
              Refused
            </span>
          ) : null}
        </div>
        <p className="text-xs text-[var(--text-muted)] tabular-nums">
          Last seen {formatRelativeTime(device.last_seen_at)} ·{" "}
          {device.sessions === 0
            ? "no open session"
            : `${device.sessions} open session${device.sessions === 1 ? "" : "s"}`}
        </p>
      </div>
      <div className="flex shrink-0 flex-wrap items-center gap-2">
        {device.refused ? (
          <Button size="sm" variant="secondary" disabled={busy} onClick={() => onChange(device, true)}>
            <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" />
            Allow
          </Button>
        ) : confirming ? (
          <>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirming(false)}>
              Cancel
            </Button>
            <Button
              size="sm"
              variant="danger"
              disabled={busy}
              onClick={() => {
                setConfirming(false);
                onChange(device, false);
              }}
            >
              {isThisDevice ? "Refuse and end my session" : "Confirm refuse"}
            </Button>
          </>
        ) : (
          <Button
            size="sm"
            variant="secondary"
            disabled={busy}
            onClick={() => (isThisDevice ? setConfirming(true) : onChange(device, false))}
          >
            <ShieldOff className="h-3.5 w-3.5" aria-hidden="true" />
            Refuse
          </Button>
        )}
        {onRemove && !removing ? (
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setRemoving(true)}>
            <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
            Remove
          </Button>
        ) : null}
        {removing ? (
          <>
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => setRemoving(false)}>
              Cancel
            </Button>
            <Button
              size="sm"
              variant="danger"
              disabled={busy}
              onClick={() => {
                setRemoving(false);
                onRemove?.(device);
              }}
            >
              Remove for good
            </Button>
          </>
        ) : null}
      </div>
      {removing ? (
        <p className="text-xs text-[var(--text)] sm:basis-full">
          {isThisDevice ? "This is the device you are using: removing it ends your session. " : ""}
          Removing keeps this device out and, if it was paired with a code, deletes it at the
          service. To use it again it has to be paired again.
        </p>
      ) : null}
      {confirming && isThisDevice ? (
        <p className="text-xs text-[var(--text)] sm:basis-full">
          This is the device you are using. Refusing it ends your session on this computer, and
          only Allow, from another device or with zerohead connect allow on the computer, lets it
          back in.
        </p>
      ) : null}
    </li>
  );
}

function Linked({ status }: { status: ConnectStatus }) {
  const hosted = useHosted();
  const { connection, isRemote } = useApi();
  const setAllowed = useSetConnectDeviceAllowed();
  const remove = useRemoveConnectDevice();
  const [error, setError] = useState<string | null>(null);
  const relay = RELAY_LABELS[status.relay];
  const now = useNow(status.retry_at !== null);
  const own =
    hosted?.device.id ??
    connection.device?.connect_device_id ??
    connection.remote?.connect_device_id ??
    null;

  const retryIn =
    status.retry_at !== null && status.retry_at > now
      ? Math.ceil((status.retry_at - now) / 1000)
      : null;

  async function removeDevice(device: ConnectDevice) {
    setError(null);
    try {
      await remove.mutateAsync(device.connect_device_id);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not remove the device."));
    }
  }

  async function change(device: ConnectDevice, allowed: boolean) {
    setError(null);
    try {
      await setAllowed.mutateAsync({ connectDeviceId: device.connect_device_id, allowed });
    } catch (err) {
      setError(
        formatErrorMessage(err, allowed ? "Could not allow the device." : "Could not refuse the device."),
      );
    }
  }

  return (
    <>
      <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2">
        <div>
          <dt className="text-xs text-[var(--text-muted)]">Account</dt>
          <dd className="mt-0.5 break-words text-[var(--text)]">
            {status.account ? `${status.account.name} · ${status.account.email}` : "—"}
          </dd>
        </div>
        <div>
          <dt className="text-xs text-[var(--text-muted)]">Service</dt>
          <dd className="mt-0.5 font-mono text-xs break-all text-[var(--text-secondary)]">
            {status.service_url ?? "—"}
          </dd>
        </div>
        <div>
          <dt className="text-xs text-[var(--text-muted)]">Relay</dt>
          <dd className={`mt-0.5 font-medium ${relay.tone}`} data-testid="relay-state" data-state={status.relay}>
            {relay.label}
          </dd>
        </div>
        <div>
          <dt className="text-xs text-[var(--text-muted)]">Computer ID</dt>
          <dd className="mt-0.5 font-mono text-xs break-all text-[var(--text-secondary)]">
            {status.computer_id ?? "—"}
          </dd>
        </div>
      </dl>
      <p className="text-sm text-[var(--text-secondary)]" data-testid="relay-sentence">
        {status.relay === "online" ? relay.sentence : (status.detail ?? relay.sentence)}
        {retryIn !== null ? ` Next try in ${retryIn}s.` : ""}
      </p>

      <div>
        <h3 className="flex items-center gap-2 text-xs font-semibold tracking-wide text-[var(--text-muted)] uppercase">
          <Smartphone className="h-3.5 w-3.5" aria-hidden="true" />
          Devices that connect through Connect
        </h3>
        {error ? <InlineAlert className="mt-2">{error}</InlineAlert> : null}
        {status.devices.length === 0 ? (
          <p className="mt-2 text-sm text-[var(--text-muted)]">
            {hosted || isRemote
              ? "None yet. Open Pair a device on that computer, or open the hosted app on a phone or another computer, sign in to the same account and choose this computer."
              : "None yet. Use Pair a device above, or open the hosted app on a phone or another computer, sign in to the same account and choose this computer."}
          </p>
        ) : (
          <ul className="mt-2 divide-y divide-[var(--border)] rounded-lg border border-[var(--border)]">
            {status.devices.map((device) => (
              <DeviceRow
                key={device.connect_device_id}
                device={device}
                isThisDevice={own === device.connect_device_id}
                busy={setAllowed.isPending || remove.isPending}
                onChange={(d, allowed) => void change(d, allowed)}
                onRemove={hasPairing(connection.server) ? (d) => void removeDevice(d) : undefined}
              />
            ))}
          </ul>
        )}
      </div>

      <div className="space-y-1.5 rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3 text-xs text-[var(--text-secondary)]">
        <p className="flex items-center gap-1.5 font-medium text-[var(--text)]">
          <Link2Off className="h-3.5 w-3.5" aria-hidden="true" />
          To unlink this computer, run this on it:
        </p>
        <CopyCommand command="zerohead disconnect" label="Unlink command" />
      </div>
    </>
  );
}

function NotLinked() {
  const hosted = useHosted();
  const { isRemote } = useApi();
  return (
    <div className="space-y-2.5 text-sm text-[var(--text-secondary)]">
      <p>
        This computer is not linked to zerohead Connect, so it cannot be reached from outside
        this network. Linking starts on the computer, from the command line:
      </p>
      <CopyCommand command={linkCommand(hosted?.serviceUrl ?? null)} label="Link command" />
      <p className="text-xs text-[var(--text-muted)]">
        {hosted
          ? ""
          : "Replace <address> with the address of your Connect service. "}
        It prints a link and a short code. Open the link in a browser signed in to your account,
        check that the code matches, and approve. The computer then keeps one outbound connection
        to the service; nothing on it accepts inbound connections.
      </p>
      {hosted || isRemote ? null : (
        <p className="text-xs text-[var(--text-muted)]">
          Or link it from here: Pair a device, above, signs in for you and shows a code.
        </p>
      )}
    </div>
  );
}

/** Settings → Remote access: whether this computer is linked to Connect, and who connects. */
export function RemoteAccessCard() {
  const { connection, reconnectNow } = useApi();
  const statusQuery = useConnectStatus();
  const status = statusQuery.data;

  return (
    <Card className="space-y-3 p-4" data-testid="remote-access">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Globe className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        Remote access
      </h2>
      {status ? (
        status.linked ? (
          <Linked status={status} />
        ) : (
          <NotLinked />
        )
      ) : statusQuery.isError ? (
        <ErrorState
          message={formatErrorMessage(statusQuery.error, "Could not load the Connect status.")}
          onRetry={() => void statusQuery.refetch()}
        />
      ) : connection.state !== "connected" ? (
        <OfflineState resource="the Remote access status" onReconnect={reconnectNow} />
      ) : (
        <LoadingState label="Loading Remote access…" />
      )}
    </Card>
  );
}
