import { useRef, useState } from "react";
import { Link } from "react-router";
import { KeyRound, Plug, Trash2 } from "lucide-react";
import {
  useComposioCliInstall,
  useComposioCliLogin,
  useComposioCliLogout,
  useComposioCliStatus,
  useComposioStatus,
  useImportComposio,
  useRemoveComposioKey,
  useSetComposioKey,
  useSetComposioTriggers,
  useTestComposioKey,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasComposio, hasComposioCli, hasComposioDirect, hasTriggers } from "../api/serverInfo";
import { canChangeComposioKey, describeComposioImport } from "../lib/composio";
import { formatErrorMessage } from "../lib/errors";
import { formatTimestamp } from "../lib/format";
import { REMOTE_ACCESS_SETTINGS_PATH } from "../lib/settings";
import { Button, Card, Field, InlineAlert, Input } from "./ui";

/**
 * Settings → Composio (`plan/11` milestones 1 and 4): the owner's own Composio project key,
 * sealed on the computer and never shown again. Hidden below COMPOSIO_API_LEVEL; read-only in
 * remote (hosted or other-computer) sessions.
 */
export function ComposioCard() {
  const { activeCompanyId, connection, hosted, isRemote } = useApi();
  const statusQuery = useComposioStatus();
  const cliQuery = useComposioCliStatus();
  const cliLogin = useComposioCliLogin();
  const cliLogout = useComposioCliLogout();
  const cliInstall = useComposioCliInstall();
  const setKey = useSetComposioKey();
  const removeKey = useRemoveComposioKey();
  const testKey = useTestComposioKey();
  const importComposio = useImportComposio();
  const setTriggers = useSetComposioTriggers();

  const [apiKey, setApiKey] = useState("");
  const [replacing, setReplacing] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [confirmOff, setConfirmOff] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [showKey, setShowKey] = useState(false);
  const lock = useRef(false);

  if (!hasComposio(connection.server)) return null;

  const status = statusQuery.data;
  const cli = hasComposioCli(connection.server) ? cliQuery.data : undefined;
  const cliOffered = Boolean(cli?.offered);
  const signedIn = cli?.phase === "signed_in";
  const keySet = status?.key.set ?? false;
  const mayChange = canChangeComposioKey({ hosted, isRemote });
  const busy =
    setKey.isPending ||
    removeKey.isPending ||
    testKey.isPending ||
    importComposio.isPending ||
    setTriggers.isPending ||
    cliLogin.isPending ||
    cliLogout.isPending ||
    cliInstall.isPending;
  const triggers = hasTriggers(connection.server) && keySet ? status?.triggers : undefined;

  async function save(event: React.FormEvent) {
    event.preventDefault();
    if (lock.current) return;
    const trimmed = apiKey.trim();
    if (!trimmed) return;
    lock.current = true;
    setProblem(null);
    setNotice(null);
    try {
      await setKey.mutateAsync({ api_key: trimmed });
      setApiKey("");
      setReplacing(false);
      setNotice("Key saved and verified with Composio.");
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not save the Composio API key."));
    } finally {
      lock.current = false;
    }
  }

  async function runTest() {
    if (lock.current) return;
    lock.current = true;
    setProblem(null);
    setNotice(null);
    try {
      const res = await testKey.mutateAsync();
      if (res.ok) {
        setNotice("Key is working.");
      } else {
        setProblem(res.status.error ?? "Composio rejected the saved key.");
      }
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not test the Composio key."));
    } finally {
      lock.current = false;
    }
  }

  async function switchTriggers(on: boolean) {
    if (lock.current) return;
    lock.current = true;
    setProblem(null);
    setNotice(null);
    try {
      await setTriggers.mutateAsync({ on });
      setConfirmOff(false);
    } catch (err) {
      setProblem(
        formatErrorMessage(err, on ? "Could not turn on triggers." : "Could not turn off triggers."),
      );
    } finally {
      lock.current = false;
    }
  }

  async function runImport() {
    if (lock.current) return;
    lock.current = true;
    setProblem(null);
    setNotice(null);
    try {
      const res = await importComposio.mutateAsync(
        activeCompanyId ? { company_id: activeCompanyId } : {},
      );
      setNotice(describeComposioImport(res));
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not import accounts from Composio."));
    } finally {
      lock.current = false;
    }
  }

  async function confirmRemoveKey() {
    if (lock.current) return;
    lock.current = true;
    setProblem(null);
    setNotice(null);
    try {
      await removeKey.mutateAsync();
      setConfirmRemove(false);
      setReplacing(false);
      setNotice("Composio key removed.");
    } catch (err) {
      setProblem(formatErrorMessage(err, "Could not remove the Composio key."));
    } finally {
      lock.current = false;
    }
  }

  return (
    <Card id="composio" className="space-y-3 p-4" data-testid="composio-card">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <Plug className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          Composio
        </h2>
        <span
          data-testid="composio-key-state"
          className={`rounded px-1.5 py-0.5 text-xs font-semibold ${
            keySet
              ? "bg-[var(--success-soft)] text-[var(--success)]"
              : "bg-[var(--surface-subtle)] text-[var(--text-secondary)]"
          }`}
        >
          {signedIn ? "Signed in" : status || cli ? (keySet ? "Set" : "Not set") : "Checking…"}
        </span>
      </div>

      <p className="text-xs leading-relaxed text-[var(--text-secondary)]">
        {cliOffered
          ? "Connect Gmail, Slack and other apps by signing in to Composio on this computer. zerohead runs Composio's CLI here and does not keep a key."
          : "Connect Gmail, Google Calendar, Slack, GitHub, Linear, Notion and other apps through your own Composio project. zerohead seals your project key on this computer and never sends it back to the app."}
      </p>

      {cliOffered && cli ? (
        <div className="space-y-2" data-testid="composio-cli">
          {cli.phase === "signed_in" ? (
            <p className="text-xs text-[var(--text)]">Signed in as {cli.email ?? "your Composio account"}.</p>
          ) : null}
          {cli.phase === "waiting" ? (
            <p className="text-xs text-[var(--text)]">Waiting for you to sign in…</p>
          ) : null}
          {cli.consumer_notice ? (
            <p className="text-xs leading-relaxed text-[var(--text-secondary)]">{cli.consumer_notice}</p>
          ) : null}
          {cli.error ? <InlineAlert>{cli.error}</InlineAlert> : null}
          {cli.install.command && cli.phase === "missing" ? (
            <p className="font-mono text-xs break-all text-[var(--text-secondary)]">{cli.install.command}</p>
          ) : null}
          {mayChange ? (
            <div className="flex flex-wrap gap-2">
              {cli.phase === "missing" && cli.install.command ? (
                <Button
                  size="sm"
                  variant="primary"
                  disabled={busy}
                  onClick={() =>
                    void cliInstall
                      .mutateAsync({ confirm: cli.install.command ?? "" })
                      .catch((err) =>
                        setProblem(formatErrorMessage(err, "Could not install Composio's CLI.")),
                      )
                  }
                >
                  {cliInstall.isPending ? "Installing…" : "Install"}
                </Button>
              ) : null}
              {cli.phase === "signed_out" || cli.phase === "wrong_version" ? (
                <Button
                  size="sm"
                  variant="primary"
                  disabled={busy || cli.phase === "wrong_version"}
                  onClick={() =>
                    void cliLogin
                      .mutateAsync()
                      .catch((err) => setProblem(formatErrorMessage(err, "Could not start sign-in.")))
                  }
                >
                  Sign in
                </Button>
              ) : null}
              {cli.phase === "waiting" && cli.login_url ? (
                <a
                  className="inline-flex min-h-8 items-center text-xs font-medium text-[var(--accent-text)] underline underline-offset-2"
                  href={cli.login_url}
                  target="_blank"
                  rel="noreferrer"
                >
                  Open the sign-in page
                </a>
              ) : null}
              {cli.phase === "waiting" || cli.phase === "signed_in" ? (
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={() =>
                    void cliLogout
                      .mutateAsync()
                      .catch((err) => setProblem(formatErrorMessage(err, "Could not sign out.")))
                  }
                >
                  {cli.phase === "waiting" ? "Cancel" : "Sign out"}
                </Button>
              ) : null}
            </div>
          ) : (
            <p className="text-xs text-[var(--text-secondary)]">Do this on the computer itself.</p>
          )}
        </div>
      ) : null}
      {cli && !cli.offered ? (
        <p className="text-xs text-[var(--text-secondary)]">
          On Windows, Composio uses a project key.
        </p>
      ) : null}

      {status?.verified_at ? (
        <p className="text-xs text-[var(--text-muted)] tabular-nums">
          Last verified {formatTimestamp(status.verified_at)}.
        </p>
      ) : null}

      {status?.error ? <InlineAlert>{status.error}</InlineAlert> : null}
      {problem ? <InlineAlert>{problem}</InlineAlert> : null}
      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}

      {cliOffered && !keySet && !replacing && !showKey ? (
        <div className="space-y-1.5 border-t border-[var(--border)] pt-3">
          <p className="text-xs leading-relaxed text-[var(--text-secondary)]">
            CLI sign-in connects one account per app for tools, not triggers. Triggers and multiple
            accounts for the same app need a Composio project API key.
          </p>
          {mayChange ? (
            <Button size="sm" variant="ghost" onClick={() => setShowKey(true)}>
              Use a project key instead
            </Button>
          ) : null}
        </div>
      ) : null}

      {!mayChange ? (
        <p className="text-xs text-[var(--text-secondary)]">
          Do this on the computer itself. You can see whether a key is set from here, and not
          change it.
        </p>
      ) : (cliOffered && !keySet && !replacing && !showKey) ? null : !keySet || replacing ? (
        <form onSubmit={(event) => void save(event)} className="space-y-3">
          <Field
            label="Composio API key"
            htmlFor="composio-api-key"
            hint="The API key of a project on the Composio platform, which starts with ak_ (open your project, then Settings, API Keys). Not your account's key under Sessions & API Key. Typed once, verified with Composio, then sealed on this computer and never shown again."
          >
            <Input
              id="composio-api-key"
              type="password"
              autoComplete="new-password"
              value={apiKey}
              required
              disabled={busy}
              onChange={(event) => setApiKey(event.target.value)}
            />
          </Field>
          <div className="flex flex-wrap gap-2">
            <Button type="submit" size="sm" variant="primary" disabled={busy || !apiKey.trim()}>
              <KeyRound className="h-3.5 w-3.5" aria-hidden="true" />
              {setKey.isPending ? "Checking…" : "Save and test key"}
            </Button>
            {replacing ? (
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  setApiKey("");
                  setReplacing(false);
                }}
              >
                Cancel
              </Button>
            ) : null}
          </div>
        </form>
      ) : (
        <div className="space-y-2.5">
          <div className="flex flex-wrap gap-2">
            <Button
              size="sm"
              variant="secondary"
              disabled={busy}
              onClick={() => void runTest()}
            >
              {testKey.isPending ? "Testing…" : "Test key"}
            </Button>
            {hasComposioDirect(connection.server) ? (
              <Button
                size="sm"
                variant="secondary"
                disabled={busy}
                onClick={() => void runImport()}
              >
                {importComposio.isPending ? "Importing…" : "Import from Composio"}
              </Button>
            ) : null}
            <Button
              size="sm"
              variant="secondary"
              disabled={busy}
              onClick={() => {
                setProblem(null);
                setNotice(null);
                setConfirmRemove(false);
                setReplacing(true);
              }}
            >
              Replace key
            </Button>
            {!confirmRemove ? (
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  setProblem(null);
                  setNotice(null);
                  setConfirmRemove(true);
                }}
              >
                <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                Remove key
              </Button>
            ) : null}
          </div>
          {confirmRemove ? (
            <div className="space-y-2 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3">
              <p className="text-xs text-[var(--text)]">
                Remove the Composio key? Agents will not be able to run Composio tools until you
                save a key again.
              </p>
              <div className="flex flex-wrap gap-2">
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setConfirmRemove(false)}
                >
                  Cancel
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={busy}
                  onClick={() => void confirmRemoveKey()}
                >
                  {removeKey.isPending ? "Removing…" : "Confirm remove"}
                </Button>
              </div>
            </div>
          ) : null}
        </div>
      )}
      {triggers ? (
        <div className="space-y-2 border-t border-[var(--border)] pt-3" data-testid="composio-triggers">
          <p className="text-xs leading-relaxed text-[var(--text-secondary)]">
            {triggers.on ? (
              "Triggers are on. Composio sends events, such as a new email, to zerohead Connect, which keeps them encrypted for this computer until it takes them."
            ) : triggers.linked ? (
              "Triggers are off. Turned on, Composio sends events, such as a new email, to zerohead Connect, which keeps them encrypted for this computer. Add triggers on each app's page."
            ) : (
              <>
                Triggers need this computer linked to zerohead Connect, which receives events while
                it sleeps.{" "}
                <Link to={REMOTE_ACCESS_SETTINGS_PATH} className="underline">
                  Link it in Settings → Remote access
                </Link>{" "}
                first.
              </>
            )}
          </p>
          {mayChange && triggers.on && !confirmOff ? (
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirmOff(true)}>
              Turn off triggers
            </Button>
          ) : null}
          {mayChange && !triggers.on && triggers.linked ? (
            <Button
              size="sm"
              variant="secondary"
              disabled={busy}
              onClick={() => void switchTriggers(true)}
            >
              {setTriggers.isPending ? "Turning on…" : "Turn on triggers"}
            </Button>
          ) : null}
          {mayChange && triggers.on && confirmOff ? (
            <div className="space-y-2 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3">
              <p className="text-xs text-[var(--text)]">
                Turn off triggers? Composio stops sending events to this computer, and events
                waiting at zerohead Connect are dropped. Your triggers stay, and work again when
                you turn triggers back on.
              </p>
              <div className="flex flex-wrap gap-2">
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirmOff(false)}>
                  Keep them on
                </Button>
                <Button
                  size="sm"
                  variant="danger"
                  disabled={busy}
                  onClick={() => void switchTriggers(false)}
                >
                  {setTriggers.isPending ? "Turning off…" : "Turn them off"}
                </Button>
              </div>
            </div>
          ) : null}
        </div>
      ) : null}
    </Card>
  );
}
