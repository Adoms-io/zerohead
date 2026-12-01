import { useState } from "react";
import { AlertTriangle, Loader2, RefreshCw, Replace, ShieldAlert, WifiOff } from "lucide-react";
import { useApi } from "../api/provider";
import { CopyCommand } from "../components/CopyCommand";
import { Button, Card, InlineAlert } from "../components/ui";
import { useNow } from "../lib/useNow";
import { useHosted } from "./context";
import { HostedFrame } from "./screens";

/**
 * Shown instead of the app while the computer cannot be reached and nothing is loaded yet. It
 * always says why and what to do, and every way of leaving it is a button: no endless spinner.
 */
export default function ProblemScreen() {
  const { connection, reconnectNow } = useApi();
  const hosted = useHosted();
  const [forgetting, setForgetting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const waiting = connection.retryAt !== null;
  const now = useNow(waiting);
  if (!hosted) return null;

  const { problem } = connection;
  const retryIn = waiting ? Math.max(0, Math.ceil((connection.retryAt! - now) / 1000)) : null;
  const connecting =
    connection.state === "connecting" ||
    connection.state === "authenticating" ||
    connection.state === "unpaired";
  const stopped = connection.state === "blocked";

  async function run(action: () => Promise<void>) {
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(err instanceof Error ? err.message : "That did not work.");
    }
  }

  const Icon = connecting
    ? Loader2
    : stopped
      ? ShieldAlert
      : problem?.kind === "computer_offline"
        ? WifiOff
        : AlertTriangle;

  return (
    <HostedFrame
      title={hosted.computer.name}
      subtitle="Reaching your computer"
      account={hosted.account}
      onSignOut={hosted.account ? () => void run(hosted.signOut) : undefined}
    >
      <Card className="space-y-4 p-5" data-testid="connection-problem" data-kind={problem?.kind ?? (connecting ? "connecting" : "none")}>
        <div role={stopped ? "alert" : "status"} aria-live="polite" className="flex items-start gap-3">
          <Icon
            className={`mt-0.5 h-5 w-5 shrink-0 ${
              connecting ? "animate-spin text-[var(--accent)]" : stopped ? "text-[var(--danger)]" : "text-[var(--text-secondary)]"
            }`}
            aria-hidden="true"
          />
          <div className="min-w-0 space-y-1">
            <h2 className="text-base font-semibold text-[var(--text)]">
              {connecting
                ? `Connecting to ${hosted.computer.name}…`
                : (problem?.title ?? "The computer cannot be reached")}
            </h2>
            <p className="text-sm text-[var(--text-secondary)]">
              {connecting
                ? "Opening an encrypted channel through the service."
                : (problem?.message ?? connection.lastError ?? "")}
            </p>
            {retryIn !== null && !stopped ? (
              <p className="text-xs text-[var(--text-muted)] tabular-nums" data-testid="retry-countdown">
                Trying again in {retryIn}s (attempt {connection.reconnectAttempt}).
              </p>
            ) : null}
          </div>
        </div>

        {problem?.kind === "refused" ? (
          <div className="space-y-1.5 text-xs text-[var(--text-secondary)]">
            <p>On the computer, this brings the device back:</p>
            <CopyCommand command={`zerohead connect allow ${hosted.device.id}`} label="Allow command" />
          </div>
        ) : null}

        {error ? <InlineAlert>{error}</InlineAlert> : null}

        <div className="flex flex-wrap gap-2">
          {problem?.kind === "signed_out" ? (
            <Button variant="primary" onClick={hosted.refresh}>
              Sign in
            </Button>
          ) : problem?.kind === "device_removed" ? (
            <Button variant="primary" onClick={hosted.refresh}>
              <Replace className="h-4 w-4" aria-hidden="true" />
              {hosted.account ? "Register this device again" : "Pair this device again"}
            </Button>
          ) : problem?.kind === "app_outdated" ? (
            <Button variant="primary" onClick={() => window.location.reload()}>
              <RefreshCw className="h-4 w-4" aria-hidden="true" />
              Reload this page
            </Button>
          ) : problem?.kind === "computer_unlinked" ? null : (
            <Button variant="primary" onClick={reconnectNow} disabled={connecting}>
              <RefreshCw className="h-4 w-4" aria-hidden="true" />
              {stopped ? "Try again" : "Try now"}
            </Button>
          )}
          {hosted.account ? (
            <Button variant="secondary" onClick={hosted.switchComputer}>
              Choose another computer
            </Button>
          ) : null}
          {problem?.kind === "key_changed" ? (
            forgetting ? (
              <>
                <Button variant="ghost" onClick={() => setForgetting(false)}>
                  Cancel
                </Button>
                <Button variant="danger" onClick={() => void run(hosted.forgetDevice)}>
                  Forget this device
                </Button>
              </>
            ) : (
              <Button variant="ghost" onClick={() => setForgetting(true)}>
                Forget this device…
              </Button>
            )
          ) : null}
        </div>
      </Card>
    </HostedFrame>
  );
}
