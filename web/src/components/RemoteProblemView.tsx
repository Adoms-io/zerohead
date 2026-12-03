import { AlertTriangle, ArrowLeft, Loader2, Monitor, RefreshCw, ShieldAlert, WifiOff } from "lucide-react";
import { useLocation, useNavigate } from "react-router";
import type { Problem } from "../api/problems";
import { useApi } from "../api/provider";
import { listRouteForDetailPath } from "../lib/routes";
import { useNow } from "../lib/useNow";
import { CopyCommand } from "./CopyCommand";
import { Button, Card } from "./ui";

function remoteProblemCopy(
  problem: Problem,
  remoteName: string,
): { title: string; message: string } {
  switch (problem.kind) {
    case "device_removed":
      return {
        title: "Pairing was removed",
        message: `This computer is no longer paired with ${remoteName}. Remove it in Settings → Other computers and add it again with a new pairing code.`,
      };
    case "computer_unlinked":
      return {
        title: `${remoteName} was unlinked`,
        message: `${remoteName} is no longer linked to Connect, so it cannot be reached from here. Link it again on that computer with zerohead connect.`,
      };
    case "key_changed":
      return {
        title: `${remoteName}'s encryption key changed`,
        message: `This computer remembers a different key for ${remoteName}, so it did not connect. If you did not unlink and link that computer again, someone may be interfering. Remove it in Settings → Other computers and pair again only if you expected the change.`,
      };
    default:
      return { title: problem.title, message: problem.message };
  }
}

/**
 * Shown in place of the remote computer's shell when the remote computer is connecting, stopped,
 * or unreachable before data has loaded. Distinguishes local server loss from a remote problem
 * and always provides "Switch back to This computer".
 */
export function RemoteProblemView() {
  const {
    connection,
    localConnection,
    activeRemote,
    remotesError,
    refreshRemotes,
    selectComputer,
    reconnectNow,
  } = useApi();
  const location = useLocation();
  const navigate = useNavigate();

  const waiting = connection.retryAt !== null;
  const now = useNow(waiting);

  const remoteName = activeRemote?.name ?? connection.remote?.name ?? "Other computer";
  const connectDeviceId = activeRemote?.device_id ?? connection.remote?.connect_device_id ?? null;

  const localDown =
    localConnection.state === "reconnecting" ||
    localConnection.state === "disconnected" ||
    ((localConnection.state === "connecting" || localConnection.state === "authenticating") &&
      localConnection.reconnectAttempt > 0);

  const remotesFailed =
    !localDown &&
    remotesError !== null &&
    connection.remote === null &&
    connection.problem === null &&
    connection.state === "connecting";

  const { problem } = connection;
  const retryIn = waiting ? Math.max(0, Math.ceil((connection.retryAt! - now) / 1000)) : null;
  const connecting =
    !localDown &&
    !remotesFailed &&
    (connection.state === "connecting" ||
      connection.state === "authenticating" ||
      connection.state === "unpaired");
  const stopped = !localDown && !remotesFailed && connection.state === "blocked";

  function switchBack() {
    selectComputer(null);
    const listRoute = listRouteForDetailPath(location.pathname);
    if (listRoute) {
      void navigate(listRoute);
    }
  }

  const copy = problem ? remoteProblemCopy(problem, remoteName) : null;

  const title = localDown
    ? "Cannot reach this computer's zerohead server"
    : remotesFailed
      ? "Could not load remembered computers"
      : connecting
        ? `Connecting to ${remoteName}…`
        : (copy?.title ?? `Cannot reach ${remoteName}`);

  const message = localDown
    ? localConnection.state === "reconnecting" || localConnection.reconnectAttempt > 0
      ? `Reconnecting to this computer (attempt ${localConnection.reconnectAttempt})… Make sure zerohead serve is running.`
      : "This computer's zerohead server is currently unreachable."
    : remotesFailed
      ? remotesError
      : connecting
        ? "Opening an encrypted channel through Connect."
        : (copy?.message ?? connection.lastError ?? "");

  const dataKind = localDown
    ? "local_unreachable"
    : remotesFailed
      ? "remotes_error"
      : (problem?.kind ?? (connecting ? "connecting" : "none"));

  const Icon = localDown
    ? WifiOff
    : remotesFailed
      ? AlertTriangle
      : connecting
        ? Loader2
        : stopped
          ? ShieldAlert
          : problem?.kind === "computer_offline"
            ? WifiOff
            : AlertTriangle;

  const canRetry =
    localDown ||
    remotesFailed ||
    (!connecting &&
      problem?.kind !== "computer_unlinked" &&
      problem?.kind !== "device_removed" &&
      problem?.kind !== "key_changed" &&
      problem?.kind !== "app_outdated");

  return (
    <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4 py-8">
      <main className="w-full max-w-md space-y-4">
        <div className="flex items-center gap-2.5">
          <span className="flex h-8 w-8 items-center justify-center rounded-[var(--rounded-control)] border border-[var(--line)] bg-[var(--raised)] text-[var(--text-secondary)]">
            <Monitor className="h-4 w-4" aria-hidden="true" />
          </span>
          <div className="min-w-0">
            <h1 className="truncate text-base font-semibold text-[var(--text)]">{remoteName}</h1>
            <p className="text-xs text-[var(--text-muted)]">Reached through this computer</p>
          </div>
        </div>

        <Card
          className="space-y-4 p-5"
          data-testid="remote-problem"
          data-kind={dataKind}
        >
          <div role={stopped ? "alert" : "status"} aria-live="polite" className="flex items-start gap-3">
            <Icon
              className={`mt-0.5 h-5 w-5 shrink-0 text-[var(--text-secondary)] ${
                connecting ? "animate-spin" : ""
              }`}
              aria-hidden="true"
            />
            <div className="min-w-0 space-y-1">
              <h2 className="text-base font-semibold text-[var(--text)]">{title}</h2>
              <p className="text-sm text-[var(--text-secondary)]">{message}</p>
              {!localDown && retryIn !== null && !stopped ? (
                <p
                  className="text-xs text-[var(--text-muted)] tabular-nums"
                  data-testid="retry-countdown"
                >
                  Trying again in {retryIn}s (attempt {connection.reconnectAttempt}).
                </p>
              ) : null}
            </div>
          </div>

          {!localDown && problem?.kind === "refused" && connectDeviceId ? (
            <div className="space-y-1.5 text-xs text-[var(--text-secondary)]">
              <p>On {remoteName}, this brings this computer back:</p>
              <CopyCommand
                command={`zerohead connect allow ${connectDeviceId}`}
                label="Allow command"
              />
            </div>
          ) : null}

          <div className="flex flex-wrap gap-2">
            {!localDown && !remotesFailed && problem?.kind === "app_outdated" ? (
              <Button variant="primary" onClick={() => window.location.reload()}>
                <RefreshCw className="h-4 w-4" aria-hidden="true" />
                Reload this page
              </Button>
            ) : canRetry ? (
              <Button
                variant="secondary"
                onClick={remotesFailed ? () => void refreshRemotes() : reconnectNow}
                disabled={connecting}
              >
                <RefreshCw className="h-4 w-4" aria-hidden="true" />
                {stopped || remotesFailed ? "Try again" : "Try now"}
              </Button>
            ) : null}

            <Button
              variant={canRetry || problem?.kind === "app_outdated" ? "secondary" : "primary"}
              onClick={switchBack}
            >
              <ArrowLeft className="h-4 w-4" aria-hidden="true" />
              Switch back to This computer
            </Button>
          </div>
        </Card>
      </main>
    </div>
  );
}
