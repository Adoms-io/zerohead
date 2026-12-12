import { useState } from "react";
import type { FormEvent } from "react";
import { CheckCircle2, Loader2, LogIn, Smartphone, UserPlus } from "lucide-react";
import {
  useConnectAccount,
  useConnectOffer,
  useConnectStatus,
  usePairCancel,
  usePairStart,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasMarketingOptIn, hasPairing } from "../api/serverInfo";
import { formatErrorMessage } from "../lib/errors";
import { useNow } from "../lib/useNow";
import { CopyCommand } from "./CopyCommand";
import { NewsByEmailBox } from "./NewsByEmailBox";
import { Button, Card, ErrorState, Field, InlineAlert, Input, LoadingState } from "./ui";

/** The code, the way the person types it, and where it was made. Only `connect.pair_start` returns it. */
interface ShownCode {
  code: string;
  expiresAt: number;
  serviceUrl: string;
  linkUrl: string;
}

/** The service's address without the scheme, as a person reads it out. */
function addressOf(url: string): string {
  return url.replace(/^https?:\/\//, "").replace(/\/+$/, "");
}

function minutesLeft(expiresAt: number, now: number): string {
  const seconds = Math.max(0, Math.round((expiresAt - now) / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** Sign in or create the account this computer links to. The password goes in one request and is cleared. */
function AccountForm({ serviceUrl, onLinked }: { serviceUrl: string; onLinked: () => void }) {
  const account = useConnectAccount();
  const { connection } = useApi();
  // An older computer would not pass the choice on, so it is not offered there.
  const canAskForNews = hasMarketingOptIn(connection.server);
  // The password goes over this page's connection to the server in the clear unless the page is
  // secure (https, or this computer itself). Nothing is asked of a page that is not.
  const secure = typeof window === "undefined" || window.isSecureContext !== false;
  const [mode, setMode] = useState<"sign_up" | "sign_in">("sign_up");
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [news, setNews] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setError(null);
    try {
      await account.mutateAsync({
        mode,
        email: email.trim(),
        password,
        ...(mode === "sign_up" && name.trim() ? { name: name.trim() } : {}),
        // Only a tick is said, and only to a computer that knows the field.
        ...(mode === "sign_up" && canAskForNews && news ? { marketing_opt_in: true } : {}),
      });
      setPassword("");
      onLinked();
    } catch (err) {
      setPassword("");
      setError(formatErrorMessage(err, "Could not sign in."));
    } finally {
      // The password was in the mutation's variables; they go now, worked or not.
      account.reset();
    }
  }

  const busy = account.isPending;
  if (!secure) {
    return (
      <p className="text-sm text-[var(--text-secondary)]" data-testid="pair-account">
        Open zerohead on this computer to sign in.
      </p>
    );
  }
  return (
    <div className="space-y-3" data-testid="pair-account">
      <p className="text-sm text-[var(--text-secondary)]">
        To reach this computer from another device, it needs an account at{" "}
        <span className="font-mono text-xs text-[var(--text)]">{addressOf(serviceUrl)}</span>. Sign
        in, or create one now. Your password goes to that service and is not kept on this computer.
      </p>
      <div role="tablist" aria-label="Account" className="grid grid-cols-2 gap-1 rounded-lg bg-[var(--surface-subtle)] p-1">
        {(
          [
            ["sign_up", "Create account"],
            ["sign_in", "Sign in"],
          ] as const
        ).map(([value, label]) => (
          <button
            key={value}
            type="button"
            role="tab"
            aria-selected={mode === value}
            onClick={() => {
              setMode(value);
              setError(null);
            }}
            className={`min-h-11 rounded-md text-sm font-medium transition-colors sm:min-h-9 ${
              mode === value
                ? "bg-[var(--surface)] text-[var(--text)] shadow-sm"
                : "text-[var(--text-muted)] hover:text-[var(--text)]"
            }`}
          >
            {label}
          </button>
        ))}
      </div>
      <form onSubmit={(event) => void submit(event)} className="space-y-3">
        {mode === "sign_up" ? (
          <Field label="Your name" htmlFor="pair-account-name">
            <Input
              id="pair-account-name"
              autoComplete="name"
              value={name}
              onChange={(event) => setName(event.target.value)}
              disabled={busy}
            />
          </Field>
        ) : null}
        <Field label="Email" htmlFor="pair-account-email">
          <Input
            id="pair-account-email"
            type="email"
            autoComplete="email"
            value={email}
            onChange={(event) => setEmail(event.target.value)}
            disabled={busy}
            required
          />
        </Field>
        <Field
          label="Password"
          htmlFor="pair-account-password"
          hint={mode === "sign_up" ? "At least 8 characters. There is no password reset yet, so keep it safe." : undefined}
        >
          <Input
            id="pair-account-password"
            type="password"
            autoComplete={mode === "sign_up" ? "new-password" : "current-password"}
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            disabled={busy}
            required
          />
        </Field>
        {mode === "sign_up" && canAskForNews ? (
          <NewsByEmailBox checked={news} onChange={setNews} disabled={busy} />
        ) : null}
        {error ? <InlineAlert>{error}</InlineAlert> : null}
        <Button type="submit" variant="primary" disabled={busy}>
          {busy ? (
            <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
          ) : mode === "sign_up" ? (
            <UserPlus className="h-4 w-4" aria-hidden="true" />
          ) : (
            <LogIn className="h-4 w-4" aria-hidden="true" />
          )}
          {mode === "sign_up" ? "Create account and continue" : "Sign in and continue"}
        </Button>
      </form>
    </div>
  );
}

/** Settings → Pair a device: link this computer if needed, then show a code another device enters at the service. */
export function PairDeviceCard() {
  const { connection } = useApi();
  const statusQuery = useConnectStatus();
  const offer = useConnectOffer();
  const start = usePairStart();
  const cancel = usePairCancel();
  const [shown, setShown] = useState<ShownCode | null>(null);
  const [error, setError] = useState<string | null>(null);
  const status = statusQuery.data;
  const pairing = status?.pairing ?? null;
  const now = useNow(shown !== null && pairing?.phase === "waiting");

  // The code is shown while the computer says that very code (its expiry is its mark) is waiting.
  // A status that has not caught up yet, or one that says nothing of a code, hides it; it is never
  // shown for another code.
  const showing = shown !== null && pairing?.phase === "waiting" && pairing.expires_at === shown.expiresAt;

  async function newCode() {
    setError(null);
    try {
      const answer = await start.mutateAsync();
      setShown({
        code: answer.code,
        expiresAt: answer.expires_at,
        serviceUrl: answer.service_url,
        linkUrl: answer.link_url,
      });
    } catch (err) {
      setShown(null);
      setError(formatErrorMessage(err, "Could not get a code."));
    }
  }

  async function stop() {
    setError(null);
    setShown(null);
    try {
      await cancel.mutateAsync();
    } catch (err) {
      setError(formatErrorMessage(err, "Could not take the code back."));
    }
  }

  const heading = (
    <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
      <Smartphone className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
      Pair a device
    </h2>
  );

  if (connection.server && !hasPairing(connection.server)) {
    return (
      <Card id="pair-device" className="space-y-2.5 p-4" data-testid="pair-device">
        {heading}
        <p className="text-sm text-[var(--text-secondary)]">
          This computer runs a version of zerohead that cannot show a pairing code. Update it, then
          come back here. Until then, link it from the command line (see Remote access below).
        </p>
      </Card>
    );
  }

  if (!status) {
    return (
      <Card id="pair-device" className="space-y-2.5 p-4" data-testid="pair-device">
        {heading}
        {statusQuery.isError ? (
          <ErrorState
            message={formatErrorMessage(statusQuery.error, "Could not load the Connect status.")}
            onRetry={() => void statusQuery.refetch()}
          />
        ) : (
          <LoadingState label="Loading…" />
        )}
      </Card>
    );
  }

  const serviceUrl = status.service_url ?? offer.data ?? "https://connect.zerohead.app";
  const paired = pairing?.phase === "paired" ? pairing : null;
  const pairedDevice = paired?.connect_device_id
    ? status.devices.find((device) => device.connect_device_id === paired.connect_device_id)
    : undefined;

  return (
    <Card id="pair-device" className="space-y-3 p-4" data-testid="pair-device">
      {heading}

      {!status.linked ? (
        <AccountForm serviceUrl={serviceUrl} onLinked={() => setError(null)} />
      ) : paired ? (
        <div className="space-y-3" data-testid="pair-done">
          <p className="flex items-start gap-2 text-sm text-[var(--text)]">
            <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0 text-[var(--success)]" aria-hidden="true" />
            <span>
              Paired: <strong className="font-semibold">{paired.device_name ?? "a new device"}</strong>
              {pairedDevice && pairedDevice.sessions > 0 ? " · connected now" : " · waiting for it to connect"}
            </span>
          </p>
          <p className="text-xs text-[var(--text-muted)]">
            It is in Remote access below, where you can refuse or remove it. Not you? Remove it there
            now.
          </p>
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="secondary" disabled={start.isPending} onClick={() => void newCode()}>
              Pair another device
            </Button>
            <Button size="sm" variant="ghost" disabled={cancel.isPending} onClick={() => void stop()}>
              Done
            </Button>
          </div>
        </div>
      ) : shown && showing ? (
        <div className="space-y-3" data-testid="pair-code">
          <p className="text-sm text-[var(--text-secondary)]">
            On the other device, open{" "}
            <strong className="font-mono text-[var(--text)]">{addressOf(shown.serviceUrl)}</strong> and
            type this code. No account is needed there.
          </p>
          <p
            aria-label="Pairing code"
            className="select-all rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] px-4 py-3 text-center font-mono text-2xl font-semibold tracking-[0.2em] text-[var(--text)] tabular-nums"
            data-testid="pair-code-value"
          >
            {shown.code}
          </p>
          <p className="text-xs text-[var(--text-muted)] tabular-nums" role="status">
            Waiting for the device… The code works once and runs out in {minutesLeft(shown.expiresAt, now)}.
          </p>
          <div className="space-y-1.5">
            <p className="text-xs text-[var(--text-secondary)]">Or open this link on the other device:</p>
            <CopyCommand command={shown.linkUrl} label="Pairing link" />
          </div>
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="secondary" disabled={start.isPending} onClick={() => void newCode()}>
              New code
            </Button>
            <Button size="sm" variant="ghost" disabled={cancel.isPending} onClick={() => void stop()}>
              Cancel
            </Button>
          </div>
          <p className="text-xs text-[var(--text-muted)]">
            Anyone who enters the code first gets in, so show it only to the device you mean.
          </p>
        </div>
      ) : (
        <div className="space-y-3">
          <p className="text-sm text-[var(--text-secondary)]">
            {pairing?.phase === "waiting"
              ? "A code is on show, but not on this screen. Get a new one to see it here."
              : pairing?.phase === "expired"
                ? "The code ran out. Get a new one."
                : `Connect another phone or computer to this one. This computer is linked to ${status.account?.email ?? "your account"}. You get a code, and type it at ${addressOf(serviceUrl)} on the other device.`}
          </p>
          <div className="flex flex-wrap gap-2">
            <Button variant="primary" size="sm" disabled={start.isPending} onClick={() => void newCode()}>
              {start.isPending ? <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" /> : null}
              {pairing?.phase === "waiting" || pairing?.phase === "expired" ? "New code" : "Pair a device"}
            </Button>
            {pairing?.phase === "waiting" ? (
              <Button size="sm" variant="ghost" disabled={cancel.isPending} onClick={() => void stop()}>
                Cancel the code
              </Button>
            ) : null}
          </div>
          {/* The computer keeps no account session, so the choice is changed at the service. */}
          <p className="text-xs text-[var(--text-muted)]">
            News by email is set in Settings at {addressOf(serviceUrl)}.
          </p>
        </div>
      )}

      {error ? <InlineAlert>{error}</InlineAlert> : null}
    </Card>
  );
}
