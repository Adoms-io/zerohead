import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
import { ArrowLeft, Check, CircleDashed, Download, Plug, RefreshCw, Unplug } from "lucide-react";
import {
  useCheckHarness,
  useConnectHarness,
  useDisconnectHarness,
  useHarnesses,
  useInstallHarness,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasHarnesses } from "../api/serverInfo";
import type { HarnessInfo } from "../api/types";
import { CopyCommand } from "../components/CopyCommand";
import {
  Button,
  Card,
  EmptyState,
  ErrorState,
  InlineAlert,
  Input,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { signInAdvice, signInWords, stateWords } from "../lib/harness";

/**
 * The agent tools: Claude Code, Codex, Cursor, OpenCode and Pi, each installed and connected on
 * purpose. Only a connected tool runs agents. Connect checks that the program runs and records
 * it; where a tool has its own settings file, zerohead adds one visible entry there and
 * Disconnect removes exactly that.
 */
export function AgentToolsPage() {
  const { connection, reconnectNow } = useApi();
  const supported = hasHarnesses(connection.server);
  const query = useHarnesses();
  const loading = supported && query.isLoading;
  const offline =
    supported && query.data === undefined && !query.isError && connection.state !== "connected";

  return (
    <div className="space-y-5" data-testid="agent-tools">
      <PageHeader
        title="Agent tools"
        subtitle="Claude Code, Codex and the others run your agents. Only a tool you connect runs them."
        actions={
          <Link
            to="/settings"
            className="inline-flex min-h-11 items-center gap-1.5 text-sm text-[var(--text-secondary)] hover:text-[var(--text)] sm:min-h-9"
          >
            <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
            Settings
          </Link>
        }
      />
      {!supported && connection.server ? (
        <EmptyState
          title="This computer's zerohead is older than this app"
          description="Update zerohead on the computer to see and connect your agent tools. Until then its agents run as they did."
        />
      ) : loading ? (
        <LoadingState label="Looking for your agent tools…" />
      ) : offline ? (
        <OfflineState resource="agent tools" onReconnect={reconnectNow} />
      ) : query.isError ? (
        <ErrorState
          message={formatErrorMessage(query.error, "Could not load the agent tools.")}
          onRetry={() => void query.refetch()}
        />
      ) : (
        <ul className="space-y-3">
          {(query.data ?? []).map((info) => (
            <li key={info.harness}>
              <ToolCard info={info} />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function ToolCard({ info }: { info: HarnessInfo }) {
  const check = useCheckHarness();
  const connect = useConnectHarness();
  const disconnect = useDisconnectHarness();
  const install = useInstallHarness();
  const [error, setError] = useState<string | null>(null);
  const [confirm, setConfirm] = useState<"install" | "disconnect" | null>(null);
  const [path, setPath] = useState("");
  const checked = useRef(false);

  // One look at a tool that is on this computer when the screen opens: its version and sign-in.
  const present = info.state !== "not_installed";
  const known = info.check !== undefined && info.check !== null;
  const { mutate: runCheck } = check;
  useEffect(() => {
    if (present && !known && !checked.current) {
      checked.current = true;
      runCheck({ harness: info.harness });
    }
  }, [present, known, runCheck, info.harness]);

  const busy = check.isPending || connect.isPending || disconnect.isPending || install.isPending;
  const run = info.install.run ?? null;
  const installing = run?.state === "running";
  const connected = info.state === "connected";

  async function act(work: () => Promise<unknown>) {
    setError(null);
    try {
      await work();
    } catch (err) {
      setError(formatErrorMessage(err, "That did not work."));
    }
  }

  const advice = signInAdvice(info);
  const problem = info.check?.problem ?? null;

  return (
    <Card className="space-y-3 p-4" data-testid={`tool-${info.harness}`} aria-label={info.label}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          {connected && !info.missing ? (
            <Check className="h-4 w-4 text-[var(--success)]" aria-hidden="true" />
          ) : (
            <CircleDashed className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          )}
          {info.label}
        </h2>
        <span className="text-xs text-[var(--text-secondary)]" data-testid="tool-state">
          {stateWords(info)}
        </span>
      </div>

      {present ? (
        <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-3">
          <div className="min-w-0">
            <dt className="text-xs text-[var(--text-muted)]">Where it is</dt>
            <dd className="mt-0.5 break-all font-mono text-xs text-[var(--text)]">{info.path}</dd>
          </div>
          <div className="min-w-0">
            <dt className="text-xs text-[var(--text-muted)]">Version</dt>
            <dd className="mt-0.5 break-words font-mono text-xs text-[var(--text)]">
              {info.version ?? (check.isPending ? "Looking…" : "Not checked")}
            </dd>
          </div>
          <div className="min-w-0">
            <dt className="text-xs text-[var(--text-muted)]">Sign-in</dt>
            <dd className="mt-0.5 text-xs text-[var(--text)]">
              {info.check ? signInWords(info.check.sign_in) : "Not checked"}
            </dd>
          </div>
        </dl>
      ) : null}

      {problem ? <InlineAlert tone="warning">{problem}</InlineAlert> : null}
      {advice ? <p className="text-xs text-[var(--text-secondary)]">{advice}</p> : null}
      {info.check?.note && info.check.sign_in === "unknown" ? (
        <p className="text-xs text-[var(--text-muted)]">{info.check.note}</p>
      ) : null}
      {info.missing ? (
        <InlineAlert tone="warning">
          The program is no longer at {info.path}. Agents that use {info.label} cannot start a run.
          Install it again, or disconnect it and connect it from its new place.
        </InlineAlert>
      ) : null}

      {connected ? (
        <p className="text-xs text-[var(--text-muted)]">
          {info.settings_file ? (
            <>
              zerohead added one entry, <code className="font-mono">zerohead</code>, to{" "}
              <code className="break-all font-mono">{info.settings_file}</code>. It holds no secret.
              Disconnect removes it and nothing else.
            </>
          ) : (
            <>
              zerohead adds nothing to {info.label}&apos;s own settings. It gives {info.label} its
              tools for each run.
            </>
          )}
        </p>
      ) : null}

      {!present && !installing && run?.state !== "failed" ? (
        <div className="space-y-2.5 border-t border-[var(--border)] pt-3">
          {info.install.supported ? (
            <>
              <p className="text-xs text-[var(--text-secondary)]">
                {info.label} is not on this computer. zerohead can install it with{" "}
                <a
                  className="underline"
                  href={info.install.vendor_url}
                  target="_blank"
                  rel="noreferrer"
                >
                  the vendor&apos;s own installer
                </a>
                . This is the command it runs, for you only, without sudo:
              </p>
              <CopyCommand command={info.install.command} label={`${info.label} install command`} />
              {confirm === "install" ? (
                <div className="space-y-2">
                  <p className="text-xs text-[var(--text)]">
                    This runs the vendor&apos;s script on this computer. zerohead does not check it.
                  </p>
                  <div className="flex flex-wrap gap-2">
                    <Button size="sm" variant="ghost" onClick={() => setConfirm(null)}>
                      Cancel
                    </Button>
                    <Button
                      size="sm"
                      variant="primary"
                      disabled={busy}
                      onClick={() => {
                        setConfirm(null);
                        void act(() => install.mutateAsync({ harness: info.harness }));
                      }}
                    >
                      <Download className="h-3.5 w-3.5" aria-hidden="true" />
                      Run the installer
                    </Button>
                  </div>
                </div>
              ) : (
                <Button size="sm" variant="secondary" disabled={busy} onClick={() => setConfirm("install")}>
                  <Download className="h-3.5 w-3.5" aria-hidden="true" />
                  Install {info.label}
                </Button>
              )}
            </>
          ) : (
            <p className="text-xs text-[var(--text-secondary)]">
              zerohead cannot install {info.label} on this computer. Follow{" "}
              <a
                className="underline"
                href={info.install.vendor_url}
                target="_blank"
                rel="noreferrer"
              >
                the vendor&apos;s steps
              </a>
              , then connect it here.
            </p>
          )}
          <form
            className="flex flex-col gap-2 sm:flex-row sm:items-end"
            onSubmit={(event) => {
              event.preventDefault();
              void act(() => connect.mutateAsync({ harness: info.harness, path: path.trim() }));
            }}
          >
            <label className="min-w-0 flex-1 text-xs text-[var(--text-muted)]">
              Installed somewhere zerohead did not look? Its full path:
              <Input
                className="mt-1 font-mono text-xs"
                value={path}
                onChange={(event) => setPath(event.target.value)}
                placeholder={`/home/you/bin/${info.program}`}
                spellCheck={false}
                autoComplete="off"
              />
            </label>
            <Button size="sm" variant="secondary" type="submit" disabled={busy || path.trim() === ""}>
              <Plug className="h-3.5 w-3.5" aria-hidden="true" />
              Connect
            </Button>
          </form>
        </div>
      ) : null}

      {run ? (
        <div className="space-y-2 border-t border-[var(--border)] pt-3" data-testid="install-run">
          <p className="text-xs text-[var(--text-secondary)]" role="status">
            {run.state === "running"
              ? `Installing ${info.label}…`
              : run.state === "succeeded"
                ? `${info.label} was installed. Press Connect to use it.`
                : `The install of ${info.label} failed.`}
          </p>
          {run.error ? <InlineAlert>{run.error}</InlineAlert> : null}
          <pre
            className="max-h-56 overflow-auto rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-2.5 font-mono text-xs whitespace-pre-wrap break-all text-[var(--text-secondary)]"
            aria-label={`${info.label} installer output`}
          >
            {run.output.join("\n")}
          </pre>
          {run.state === "failed" ? (
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => setConfirm("install")}>
              Try again
            </Button>
          ) : null}
          {run.state === "failed" && confirm === "install" ? (
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="ghost" onClick={() => setConfirm(null)}>
                Cancel
              </Button>
              <Button
                size="sm"
                variant="primary"
                disabled={busy}
                onClick={() => {
                  setConfirm(null);
                  void act(() => install.mutateAsync({ harness: info.harness }));
                }}
              >
                Run the installer
              </Button>
            </div>
          ) : null}
        </div>
      ) : null}

      {present && !installing ? (
        <div className="flex flex-wrap items-center gap-2 border-t border-[var(--border)] pt-3">
          {connected ? (
            confirm === "disconnect" ? (
              <>
                <p className="w-full text-xs text-[var(--text)]">
                  Agents that use {info.label} will start no new run until you connect it again. A
                  run that is going finishes.
                </p>
                <Button size="sm" variant="ghost" onClick={() => setConfirm(null)}>
                  Cancel
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={busy}
                  onClick={() => {
                    setConfirm(null);
                    void act(() => disconnect.mutateAsync({ harness: info.harness }));
                  }}
                >
                  <Unplug className="h-3.5 w-3.5" aria-hidden="true" />
                  Disconnect {info.label}
                </Button>
              </>
            ) : (
              <Button size="sm" variant="secondary" disabled={busy} onClick={() => setConfirm("disconnect")}>
                <Unplug className="h-3.5 w-3.5" aria-hidden="true" />
                Disconnect
              </Button>
            )
          ) : (
            <Button
              size="sm"
              variant="primary"
              disabled={busy}
              onClick={() => void act(() => connect.mutateAsync({ harness: info.harness }))}
            >
              <Plug className="h-3.5 w-3.5" aria-hidden="true" />
              {connect.isPending ? "Connecting…" : `Connect ${info.label}`}
            </Button>
          )}
          <Button
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => void act(() => check.mutateAsync({ harness: info.harness }))}
          >
            <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
            {check.isPending ? "Checking…" : "Check again"}
          </Button>
        </div>
      ) : null}

      {error ? <InlineAlert>{error}</InlineAlert> : null}
    </Card>
  );
}
