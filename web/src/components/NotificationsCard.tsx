import { useCallback, useEffect, useMemo, useState } from "react";
import { Bell, BellOff, BellRing } from "lucide-react";
import { useApi } from "../api/provider";
import { useHosted } from "../hosted/context";
import {
  browserPushEnv,
  disablePush,
  enablePush,
  readPushState,
  reregisterPush,
  type PushBrowser,
  type PushServer,
  type PushState,
} from "../lib/push";
import { formatErrorMessage } from "../lib/errors";
import { Button, Card, InlineAlert } from "./ui";

const STATE_TEXT: Record<PushState["kind"], string> = {
  checking: "Checking this device…",
  insecure:
    "Not available here: notifications need a secure page (https, or this computer's own localhost), and this address is plain http.",
  unsupported:
    "Not available here: this browser cannot receive push notifications. On an iPhone or iPad, add zerohead to the Home Screen first.",
  blocked:
    "Blocked in this browser's settings. Allow notifications for this site there, then come back and turn them on.",
  off: "Off on this device.",
  on: "On for this device.",
};

/**
 * Turns notifications on or off for this device and sends a test. The browser's APIs come in
 * through `browser` so tests can replace them; by default it is the real browser.
 */
export function NotificationsCard({ browser: injected }: { browser?: PushBrowser }) {
  const { client, connection, isRemote } = useApi();
  const hosted = useHosted();
  const browser = useMemo(() => injected ?? browserPushEnv(), [injected]);
  const server = useMemo<PushServer>(
    () =>
      hosted?.pushServer ?? {
        publicKey: async () => (await client.rpc("push.public_key")).public_key,
        subscribe: async (subscription) => {
          await client.rpc("push.subscribe", { subscription });
        },
        unsubscribe: async (endpoint) => {
          await client.rpc("push.unsubscribe", endpoint ? { endpoint } : {});
        },
        test: async () => {
          await client.rpc("push.test");
        },
      },
    [client, hosted],
  );

  const [state, setState] = useState<PushState>({ kind: "checking" });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setState(await readPushState(browser));
  }, [browser]);

  useEffect(() => {
    if (isRemote) return;
    let cancelled = false;
    void (async () => {
      const next = await readPushState(browser);
      if (cancelled) return;
      setState(next);
    })();
    return () => {
      cancelled = true;
    };
  }, [browser, isRemote]);

  // Wait for the WebSocket connection before re-registering an existing browser subscription
  // (for example after re-pairing), and retry briefly on transient failure.
  useEffect(() => {
    if (isRemote) return;
    if (state.kind !== "on" || connection.state !== "connected") return;
    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let attempts = 0;

    const attempt = () => {
      attempts += 1;
      void reregisterPush(browser, server).catch(() => {
        if (cancelled || attempts >= 3) return;
        timer = setTimeout(attempt, attempts * 1500);
      });
    };

    attempt();
    return () => {
      cancelled = true;
      if (timer !== null) clearTimeout(timer);
    };
  }, [state.kind, connection.state, browser, server, isRemote]);

  if (isRemote) {
    return (
      <Card className="space-y-3 p-4">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <BellOff className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          Notifications on this device
        </h2>
        <p
          data-testid="notifications-state"
          data-state="remote"
          className="text-sm text-[var(--text-secondary)]"
        >
          Notifications for a remote computer are not available through this computer. Manage them
          directly on that computer or in the hosted app.
        </p>
      </Card>
    );
  }

  async function run(action: () => Promise<void>, failure: string) {
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await action();
    } catch (err) {
      setError(formatErrorMessage(err, failure));
    } finally {
      setBusy(false);
    }
  }

  const canAct = state.kind === "off" || state.kind === "on";

  return (
    <Card className="space-y-3 p-4">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        {state.kind === "on" ? (
          <BellRing className="h-4 w-4 text-[var(--success)]" aria-hidden="true" />
        ) : state.kind === "off" || state.kind === "checking" ? (
          <Bell className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        ) : (
          <BellOff className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        )}
        Notifications on this device
      </h2>

      <p data-testid="notifications-state" data-state={state.kind} className="text-sm text-[var(--text-secondary)]">
        {STATE_TEXT[state.kind]}
      </p>
      <p className="text-xs text-[var(--text-muted)]">
        You get one when an agent asks for an approval, a run fails, a budget warning or stop
        happens, spend cannot be recorded, or a subscription window fills.
      </p>

      {error ? <InlineAlert>{error}</InlineAlert> : null}
      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}

      {canAct ? (
        <div className="flex flex-wrap items-center gap-2">
          {state.kind === "off" ? (
            <Button
              variant="primary"
              disabled={busy}
              onClick={() =>
                void run(async () => {
                  const result = await enablePush(browser, server);
                  if (result.kind === "blocked") {
                    setState({ kind: "blocked" });
                  } else if (result.kind === "dismissed") {
                    setNotice("No permission was given, so notifications stay off.");
                    await refresh();
                  } else {
                    setState({ kind: "on" });
                    setNotice("Notifications are on for this device.");
                  }
                }, "Could not turn notifications on.")
              }
            >
              {busy ? "Turning on…" : "Turn on notifications"}
            </Button>
          ) : (
            <>
              <Button
                variant="secondary"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    await server.test();
                    setNotice("Test sent. It can take a few seconds to arrive.");
                  }, "Could not send the test.")
                }
              >
                Send a test
              </Button>
              <Button
                variant="ghost"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    const { computerTold } = await disablePush(browser, server);
                    setState({ kind: "off" });
                    setNotice(
                      computerTold
                        ? "Notifications are off for this device."
                        : "Notifications are off for this device. The computer could not be reached, so it was not told; it will stop sending when it finds nothing to deliver to.",
                    );
                  }, "Could not turn notifications off.")
                }
              >
                Turn off
              </Button>
            </>
          )}
        </div>
      ) : null}
    </Card>
  );
}
