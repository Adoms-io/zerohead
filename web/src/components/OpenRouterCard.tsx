import { useEffect, useRef, useState } from "react";
import { Link, useLocation } from "react-router";
import { KeyRound, Route } from "lucide-react";
import {
  useHarnesses,
  useOpenRouterStatus,
  useRemoveOpenRouterKey,
  useSetOpenRouterKey,
  useTestOpenRouterKey,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasOpenRouter } from "../api/serverInfo";
import { canChangeComposioKey } from "../lib/composio";
import { formatErrorMessage } from "../lib/errors";
import { formatTimestamp } from "../lib/format";
import { AGENT_TOOLS_PATH } from "../lib/harness";
import { OPENROUTER_ADAPTERS } from "../lib/openrouter";
import { ConfirmSheet } from "./ConfirmSheet";
import { Button, Card, Field, InlineAlert, Input } from "./ui";

/**
 * Settings → OpenRouter (`plan/15`): one key for the install, which Pi and OpenCode agents on an
 * OpenRouter model get in each run's environment. Sealed on the computer and never shown again.
 * Hidden below OPENROUTER_API_LEVEL; read-only in a remote session. No green and no red: the
 * state is a plain word, and what went wrong is plain text.
 */
export function OpenRouterCard() {
  const { connection, hosted, isRemote } = useApi();
  const statusQuery = useOpenRouterStatus();
  const tools = useHarnesses();
  const setKey = useSetOpenRouterKey();
  const removeKey = useRemoveOpenRouterKey();
  const testKey = useTestOpenRouterKey();
  const location = useLocation();

  const [apiKey, setApiKey] = useState("");
  const [replacing, setReplacing] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const lock = useRef(false);

  const shown = hasOpenRouter(connection.server);
  // Home's "Add key" opens /settings#openrouter: bring the card into view.
  useEffect(() => {
    if (shown && location.hash === "#openrouter") document.getElementById("openrouter")?.scrollIntoView?.({ block: "start" });
  }, [shown, location.hash]);

  if (!shown) return null;

  const status = statusQuery.data;
  const keySet = status?.key.set ?? false;
  const mayChange = canChangeComposioKey({ hosted, isRemote });
  const busy = setKey.isPending || removeKey.isPending || testKey.isPending;
  const toolConnected = (tools.data ?? []).some(
    (tool) => OPENROUTER_ADAPTERS.includes(tool.harness) && tool.state === "connected",
  );

  async function once(work: () => Promise<void>) {
    if (lock.current) return;
    lock.current = true;
    setProblem(null);
    setNotice(null);
    try {
      await work();
    } finally {
      lock.current = false;
    }
  }

  const save = (event: React.FormEvent) => {
    event.preventDefault();
    const typed = apiKey.trim();
    if (!typed) return;
    void once(async () => {
      try {
        await setKey.mutateAsync({ api_key: typed });
        setApiKey("");
        setReplacing(false);
        setNotice("Key saved. OpenRouter accepted it.");
      } catch (err) {
        setProblem(formatErrorMessage(err, "Could not save the OpenRouter key."));
      }
    });
  };

  const runTest = () =>
    void once(async () => {
      try {
        const res = await testKey.mutateAsync();
        if (res.ok) setNotice("OpenRouter accepted the key.");
        // The refusal in `status.error` is already shown from the query cache.
        else if (!res.status.error) setProblem("OpenRouter refused the saved key.");
      } catch (err) {
        setProblem(formatErrorMessage(err, "Could not test the OpenRouter key."));
      }
    });

  return (
    <Card className="space-y-3 p-4 scroll-mt-4" data-testid="openrouter-card" id="openrouter">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <Route className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          OpenRouter
        </h2>
        <span data-testid="openrouter-key-state" className="text-xs text-[var(--text-secondary)]">
          {status ? (keySet ? "Set" : "Not set") : "Checking…"}
        </span>
      </div>

      <p className="text-xs leading-relaxed text-[var(--text-secondary)]">
        Run Pi and OpenCode agents on models from OpenRouter with one key. zerohead seals the key
        on this computer, passes it only in each run's environment, and never writes it to your
        tool folders.
      </p>

      {status?.verified_at ? (
        <p className="text-xs text-[var(--text-muted)] tabular-nums">
          Last verified {formatTimestamp(status.verified_at)}.
        </p>
      ) : null}

      {status?.error ? (
        <InlineAlert tone="warning" role="alert">
          {status.error}
        </InlineAlert>
      ) : null}
      {problem ? (
        <InlineAlert tone="warning" role="alert">
          {problem}
        </InlineAlert>
      ) : null}
      {notice ? <InlineAlert tone="warning">{notice}</InlineAlert> : null}

      {!mayChange ? (
        <p className="text-xs text-[var(--text-secondary)]">
          Do this on the computer itself. You can see whether a key is set from here, and not
          change it.
        </p>
      ) : !keySet || replacing ? (
        <form onSubmit={save} className="space-y-3">
          <Field
            label="OpenRouter key"
            htmlFor="openrouter-api-key"
            hint="Typed once. Checked with OpenRouter, then sealed on this computer and never shown again."
          >
            <Input
              id="openrouter-api-key"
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
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="secondary" disabled={busy} onClick={runTest}>
            {testKey.isPending ? "Testing…" : "Test key"}
          </Button>
          <Button
            size="sm"
            variant="secondary"
            disabled={busy}
            onClick={() => {
              setProblem(null);
              setNotice(null);
              setReplacing(true);
            }}
          >
            Replace key
          </Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirmRemove(true)}>
            Remove key
          </Button>
        </div>
      )}

      {mayChange && tools.data && !toolConnected ? (
        <p className="text-xs text-[var(--text-secondary)]">
          <Link to={AGENT_TOOLS_PATH} className="underline underline-offset-2">
            Connect Pi or OpenCode in Agent tools
          </Link>{" "}
          to run agents on OpenRouter.
        </p>
      ) : null}

      <p className="text-xs text-[var(--text-muted)]">
        If you saved an OpenRouter key inside OpenCode itself, OpenCode uses that key first.
      </p>

      <ConfirmSheet
        open={confirmRemove}
        title="Remove the OpenRouter key?"
        body="Agents using OpenRouter will wait until you add a key again."
        action="Remove key"
        onClose={() => setConfirmRemove(false)}
        onConfirm={async () => {
          await removeKey.mutateAsync();
          setConfirmRemove(false);
          setReplacing(false);
          setNotice("OpenRouter key removed.");
        }}
      />
    </Card>
  );
}
