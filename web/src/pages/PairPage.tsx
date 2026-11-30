import { useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";
import { useLocation, useNavigate } from "react-router";
import { ArrowRight, KeyRound, Loader2, ShieldAlert, Terminal } from "lucide-react";
import { useApi } from "../api/provider";
import { getDefaultDeviceName } from "../api/storage";
import { Button, Card, Field, InlineAlert, Input } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";

function extractCodeFromLocation(hash: string, search: string): string | null {
  const hashClean = hash.startsWith("#") ? hash.slice(1) : hash;
  const hashParams = new URLSearchParams(hashClean);
  const fromHash = hashParams.get("code");
  if (fromHash && fromHash.trim()) return fromHash.trim();

  const searchParams = new URLSearchParams(search);
  const fromSearch = searchParams.get("code");
  if (fromSearch && fromSearch.trim()) return fromSearch.trim();
  return null;
}

export function PairPage() {
  const { pairWithCode, connection, token } = useApi();
  const location = useLocation();
  const navigate = useNavigate();

  const alreadyPaired = Boolean(token) && connection.state !== "revoked";
  const urlCode = extractCodeFromLocation(location.hash, location.search);

  const [code, setCode] = useState(urlCode ?? "");
  const [deviceName, setDeviceName] = useState(() => getDefaultDeviceName());
  const [submitting, setSubmitting] = useState(false);
  const [autoPairing, setAutoPairing] = useState(false);
  const [pendingConfirmCode, setPendingConfirmCode] = useState<string | null>(
    null,
  );
  const [error, setError] = useState<string | null>(null);

  const handledUrlCodeRef = useRef<string | null>(null);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (!urlCode || handledUrlCodeRef.current === urlCode) return;
    handledUrlCodeRef.current = urlCode;

    // Remove the one-time code from the URL immediately so reloads or history
    // navigation never re-expose or re-submit it.
    navigate(location.pathname, { replace: true });

    // If this browser is already paired, do not silently create a duplicate
    // device and replace the existing token — ask the user to confirm.
    if (alreadyPaired) {
      setCode(urlCode);
      setPendingConfirmCode(urlCode);
      return;
    }

    setAutoPairing(true);
    setSubmitting(true);
    setError(null);

    pairWithCode({
      code: urlCode,
      device_name: getDefaultDeviceName(),
    })
      .then(() => {
        if (!mountedRef.current) return;
        navigate("/tasks", { replace: true });
      })
      .catch((err: unknown) => {
        if (!mountedRef.current) return;
        setError(
          formatErrorMessage(
            err,
            "Pairing failed. Check the code and try again.",
          ),
        );
        setAutoPairing(false);
        setSubmitting(false);
      });
  }, [urlCode, alreadyPaired, location.pathname, navigate, pairWithCode]);

  async function handleSubmit(e: FormEvent) {
    e.preventDefault();
    const trimmedCode = code.trim();
    const trimmedName = deviceName.trim();
    if (!trimmedCode) {
      setError("Enter the pairing code printed by zerohead.");
      return;
    }
    if (!trimmedName) {
      setError("Enter a name for this device.");
      return;
    }

    setSubmitting(true);
    setError(null);
    try {
      await pairWithCode({ code: trimmedCode, device_name: trimmedName });
      setPendingConfirmCode(null);
      navigate("/tasks", { replace: true });
    } catch (err) {
      setError(
        formatErrorMessage(
          err,
          "Could not pair this device. Make sure the server is reachable.",
        ),
      );
      setSubmitting(false);
    }
  }

  return (
    <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4 py-8">
      <div className="w-full max-w-md space-y-4">
        <div className="flex items-center gap-2.5">
          <span className="flex h-9 w-9 items-center justify-center rounded-xl bg-[var(--accent-solid)] text-base font-bold text-[var(--accent-solid-text)]">
            z
          </span>
          <div>
            <h1 className="text-lg font-semibold text-[var(--text)]">zerohead</h1>
            <p className="text-xs text-[var(--text-muted)]">
              Pair this device to connect
            </p>
          </div>
        </div>

        {connection.state === "revoked" ? (
          <div
            role="alert"
            className="flex items-start gap-2.5 rounded-xl border border-[var(--danger)]/35 bg-[var(--danger-soft)] p-3.5 text-sm"
          >
            <ShieldAlert
              className="mt-0.5 h-4 w-4 shrink-0 text-[var(--danger)]"
              aria-hidden="true"
            />
            <div>
              <p className="font-medium text-[var(--text)]">This device was revoked</p>
              <p className="mt-0.5 text-xs text-[var(--text-secondary)]">
                Generate a new pairing code on the server to connect again.
              </p>
            </div>
          </div>
        ) : null}

        {alreadyPaired && !autoPairing ? (
          <div
            role="status"
            className="space-y-2.5 rounded-xl border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3.5 text-sm"
          >
            <p className="font-medium text-[var(--text)]">
              This browser is already paired
            </p>
            <p className="text-xs text-[var(--text-secondary)]">
              {pendingConfirmCode
                ? "A pairing link was opened, but this browser already has a device session. Pairing again will create a new device entry and replace the current local token."
                : "You are already signed in to zerohead. Return to your workspace, or pair again below to replace this device's local session."}
            </p>
            <div>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => navigate("/tasks", { replace: true })}
              >
                Return to workspace
                <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
              </Button>
            </div>
          </div>
        ) : null}

        <Card className="p-5">
          {autoPairing && submitting && !error ? (
            <div className="flex flex-col items-center gap-3 py-6 text-center">
              <Loader2
                className="h-6 w-6 animate-spin text-[var(--accent)]"
                aria-hidden="true"
              />
              <div>
                <p className="text-sm font-medium text-[var(--text)]">
                  Pairing device…
                </p>
                <p className="mt-0.5 text-xs text-[var(--text-muted)]">
                  Exchanging one-time code for a device token
                </p>
              </div>
            </div>
          ) : (
            <form onSubmit={handleSubmit} className="space-y-4">
              <div className="rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-3 text-xs text-[var(--text-secondary)]">
                <div className="flex items-center gap-1.5 font-medium text-[var(--text)]">
                  <Terminal className="h-3.5 w-3.5" aria-hidden="true" />
                  How to get a pairing code
                </div>
                <p className="mt-1">
                  Run{" "}
                  <code className="rounded bg-[var(--surface)] px-1.5 py-0.5 font-mono text-[var(--text)]">
                    zerohead pair
                  </code>{" "}
                  on the machine running zerohead, or open the link it printed on
                  first start. Codes work once for 10 minutes.
                </p>
              </div>

              <Field
                label="Pairing code"
                htmlFor="pairing-code"
                hint="Case, spaces and dashes don't matter (for example K7QF-2MXW)."
              >
                <Input
                  id="pairing-code"
                  name="code"
                  placeholder="K7QF-2MXW"
                  autoComplete="one-time-code"
                  autoCapitalize="characters"
                  className="font-mono tracking-wider uppercase"
                  value={code}
                  onChange={(e) => setCode(e.target.value)}
                  disabled={submitting}
                />
              </Field>

              <Field
                label="Device name"
                htmlFor="device-name"
                hint="Shown in Settings so you can recognise or revoke this device later."
              >
                <Input
                  id="device-name"
                  name="device_name"
                  placeholder="Phone"
                  value={deviceName}
                  onChange={(e) => setDeviceName(e.target.value)}
                  maxLength={100}
                  disabled={submitting}
                />
              </Field>

              {error ? <InlineAlert>{error}</InlineAlert> : null}

              <Button
                type="submit"
                variant="primary"
                className="w-full"
                disabled={submitting}
              >
                {submitting ? (
                  <>
                    <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
                    Pairing…
                  </>
                ) : (
                  <>
                    <KeyRound className="h-4 w-4" aria-hidden="true" />
                    {alreadyPaired ? "Replace pairing & connect" : "Pair device"}
                  </>
                )}
              </Button>
            </form>
          )}
        </Card>
      </div>
    </div>
  );
}
