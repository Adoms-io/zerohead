import { useEffect, useRef, useState } from "react";
import { Link } from "react-router";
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
import { ToolIcon } from "../components/agent/toolIcons";
import { formatErrorMessage } from "../lib/errors";
import { signInAdvice, toolLine } from "../lib/harness";
import { SETTINGS_PATHS } from "../lib/settings";

/**
 * The agent tools: Claude Code, Codex, Cursor, OpenCode and Pi, each installed and connected on
 * purpose. Only a connected tool runs agents. One quiet row per tool, with one main action; the
 * rest (where it is, the install command, the path field, the install log) is under Details.
 */
export function AgentToolsPage() {
  const { connection, reconnectNow } = useApi();
  const supported = hasHarnesses(connection.server);
  const query = useHarnesses();
  const offline =
    supported && query.data === undefined && !query.isError && connection.state !== "connected";

  let body;
  if (!supported && connection.server) {
    body = (
      <p className="home-note">
        This computer&apos;s zerohead is older than this app. Update zerohead on the computer to see and
        connect your agent tools. Until then its agents run as they did.
      </p>
    );
  } else if (query.isError) {
    body = (
      <p className="home-note" role="alert">
        {formatErrorMessage(query.error, "Could not load the agent tools.")}{" "}
        <button type="button" className="btn btn-plain" onClick={() => void query.refetch()}>
          Try again
        </button>
      </p>
    );
  } else if (offline) {
    body = (
      <p className="home-note" role="status">
        Not connected to zerohead, so the agent tools cannot be shown.{" "}
        <button type="button" className="btn btn-plain" onClick={reconnectNow}>
          Reconnect
        </button>
      </p>
    );
  } else if (query.data === undefined) {
    body = (
      <p className="home-note" role="status">
        Looking for your agent tools…
      </p>
    );
  } else {
    body = (
      <ul className="tool-list">
        {query.data.map((info) => (
          <ToolRow key={info.harness} info={info} />
        ))}
      </ul>
    );
  }

  return (
    <div className="home tools-page" data-testid="agent-tools">
      <div className="home-body">
        <div className="col">
          <header>
            <h1 className="say">Agent tools</h1>
            <p className="sub">
              Claude Code, Codex and the others run your agents. Only a tool you connect runs them.{" "}
              <Link to={SETTINGS_PATHS.tools} className="underline underline-offset-2">
                Settings
              </Link>
            </p>
          </header>
          {body}
        </div>
      </div>
    </div>
  );
}

type Step = "install" | "disconnect" | null;

function ToolRow({ info }: { info: HarnessInfo }) {
  const check = useCheckHarness();
  const connect = useConnectHarness();
  const disconnect = useDisconnectHarness();
  const install = useInstallHarness();
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [step, setStep] = useState<Step>(null);
  const [open, setOpen] = useState(false);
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
  const lostAfterInstall = info.state === "not_installed" && run?.state === "succeeded";
  // The details open themselves for what needs a look: an install, a failure, a lost program.
  const showDetails = open || installing || run?.state === "failed" || lostAfterInstall || step !== null;

  async function act<T>(work: () => Promise<T>, then?: (answer: T) => void) {
    setError(null);
    setNotice(null);
    try {
      const answer = await work();
      then?.(answer);
    } catch (err) {
      setError(formatErrorMessage(err, "That did not work."));
    }
  }

  const connectNow = () =>
    act(() => connect.mutateAsync({ harness: info.harness }));
  const runInstaller = () => {
    setStep(null);
    void act(() => install.mutateAsync({ harness: info.harness, confirm: info.install.command }));
  };

  // The one main action of the row.
  let action: React.ReactNode = null;
  if (installing) {
    action = null;
  } else if (connected) {
    action =
      step === "disconnect" ? null : (
        <button
          type="button"
          className="btn btn-plain"
          disabled={busy}
          onClick={() => setStep("disconnect")}
          aria-label={`Disconnect ${info.label}`}
        >
          Disconnect
        </button>
      );
  } else if (present) {
    action = (
      <button
        type="button"
        className="btn btn-main"
        disabled={busy}
        onClick={() => void connectNow()}
        aria-label={`Connect ${info.label}`}
      >
        {connect.isPending ? "Connecting…" : "Connect"}
      </button>
    );
  } else if (info.install.supported && !lostAfterInstall) {
    action = (
      <button
        type="button"
        className="btn"
        disabled={busy}
        onClick={() => setStep("install")}
        aria-label={`Install ${info.label}`}
      >
        {run?.state === "failed" ? "Try again" : "Install"}
      </button>
    );
  }

  const advice = signInAdvice(info);
  const problem = info.check?.problem ?? null;

  return (
    <li className="tool-row" data-testid={`tool-${info.harness}`} aria-label={info.label}>
      <div className="tool-line">
        <span className="tool-main">
          <span className="tool-name">
            <ToolIcon harness={info.harness} className="tool-row-icon" />
            {info.label}
          </span>
          <span className="tool-state" data-testid="tool-state">
            {toolLine(info)}
          </span>
        </span>
        <span className="tool-act">{action}</span>
      </div>

      {step === "disconnect" ? (
        <div className="tool-ask">
          <p>
            Agents that use {info.label} will start no new run until you connect it again. A run that is
            going finishes.
          </p>
          <span className="tool-asks">
            <button type="button" className="btn btn-plain" onClick={() => setStep(null)}>
              Cancel
            </button>
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() => {
                setStep(null);
                void act(
                  () => disconnect.mutateAsync({ harness: info.harness }),
                  (answer) => setNotice(answer.notice ?? null),
                );
              }}
              aria-label={`Disconnect ${info.label}`}
            >
              Disconnect {info.label}
            </button>
          </span>
        </div>
      ) : null}

      {notice ? (
        <p className="tool-note" role="status">
          {notice}
        </p>
      ) : null}
      {error ? (
        <p className="tool-note" role="alert">
          {error}
        </p>
      ) : null}

      <details
        className="tool-details"
        open={showDetails}
        onToggle={(event) => setOpen((event.currentTarget as HTMLDetailsElement).open)}
      >
        <summary>Details</summary>
        <div className="tool-body">
          {present ? (
            <dl className="tool-facts">
              <div>
                <dt>Where it is</dt>
                <dd className="tool-path">{info.path}</dd>
              </div>
              <div>
                <dt>Version</dt>
                <dd>{info.version ?? (check.isPending ? "Looking…" : "Not checked")}</dd>
              </div>
              <div>
                <dt>Sign-in</dt>
                <dd>
                  {info.check
                    ? info.check.sign_in === "signed_in"
                      ? "Signed in"
                      : info.check.sign_in === "not_signed_in"
                        ? "Not signed in"
                        : "Not known"
                    : "Not checked"}
                </dd>
              </div>
            </dl>
          ) : null}
          {problem ? <p className="tool-note">{problem}</p> : null}
          {advice ? <p className="tool-note">{advice}</p> : null}
          {info.check?.note && info.check.sign_in === "unknown" ? (
            <p className="tool-note">{info.check.note}</p>
          ) : null}
          {info.missing ? (
            <p className="tool-note">
              The program is no longer at {info.path}. Agents that use {info.label} cannot start a run.
              Install it again, or disconnect it and connect it from its new place.
            </p>
          ) : null}
          {connected ? (
            <p className="tool-note">
              {info.settings_file ? (
                <>
                  zerohead added one entry, <code>zerohead</code>, to <code>{info.settings_file}</code>.
                  It holds no secret. While {info.label} is connected, zerohead puts it back before each
                  run. Disconnect removes it and nothing else.
                </>
              ) : (
                <>
                  zerohead adds nothing to {info.label}&apos;s own settings. It gives {info.label} its
                  tools for each run.
                </>
              )}
            </p>
          ) : null}

          {!present ? (
            <>
              {info.install.supported ? (
                <>
                  <p className="tool-note">
                    zerohead can install {info.label} with{" "}
                    <a href={info.install.vendor_url} target="_blank" rel="noreferrer">
                      the vendor&apos;s own installer
                    </a>
                    . This is the command it runs, for you only, without sudo:
                  </p>
                  <CopyCommand command={info.install.command} label={`${info.label} install command`} />
                  {step === "install" ? (
                    <div className="tool-ask">
                      <p>This runs the vendor&apos;s script on this computer. zerohead does not check it.</p>
                      <span className="tool-asks">
                        <button type="button" className="btn btn-plain" onClick={() => setStep(null)}>
                          Cancel
                        </button>
                        <button type="button" className="btn btn-main" disabled={busy} onClick={runInstaller}>
                          Run the installer
                        </button>
                      </span>
                    </div>
                  ) : null}
                </>
              ) : (
                <p className="tool-note">
                  zerohead cannot install {info.label} on this computer. Follow{" "}
                  <a href={info.install.vendor_url} target="_blank" rel="noreferrer">
                    the vendor&apos;s steps
                  </a>
                  , then connect it here.
                </p>
              )}
              <form
                className="tool-path-form"
                onSubmit={(event) => {
                  event.preventDefault();
                  void act(() => connect.mutateAsync({ harness: info.harness, path: path.trim() }));
                }}
              >
                <label>
                  Installed somewhere else? Give its full path.
                  <input
                    className="tool-field"
                    value={path}
                    onChange={(event) => setPath(event.target.value)}
                    placeholder={`/home/you/bin/${info.program}`}
                    spellCheck={false}
                    autoComplete="off"
                  />
                </label>
                <button type="submit" className="btn" disabled={busy || path.trim() === ""}>
                  Connect
                </button>
              </form>
            </>
          ) : null}

          {run ? (
            <div data-testid="install-run">
              <p className="tool-note" role="status">
                {run.state === "running"
                  ? `Installing ${info.label}…`
                  : run.state === "succeeded"
                    ? `The installer of ${info.label} finished.`
                    : `The install of ${info.label} failed.`}
              </p>
              {run.error ? <p className="tool-note">{run.error}</p> : null}
              <pre className="tool-log" aria-label={`${info.label} installer output`}>
                {run.output.join("\n")}
              </pre>
            </div>
          ) : null}

          {present ? (
            <button
              type="button"
              className="btn btn-plain tool-check"
              disabled={busy}
              onClick={() => void act(() => check.mutateAsync({ harness: info.harness }))}
            >
              {check.isPending ? "Checking…" : "Check again"}
            </button>
          ) : null}
        </div>
      </details>
    </li>
  );
}
