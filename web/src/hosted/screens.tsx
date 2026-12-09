import { useCallback, useEffect, useState } from "react";
import type { FormEvent, ReactNode } from "react";
import {
  CheckCircle2,
  KeyRound,
  Laptop,
  Loader2,
  LogIn,
  LogOut,
  Pencil,
  RefreshCw,
  Smartphone,
  Trash2,
  UserPlus,
} from "lucide-react";
import { getDefaultDeviceName } from "../api/storage";
import { CopyCommand } from "../components/CopyCommand";
import { NewsByEmailBox } from "../components/NewsByEmailBox";
import { Button, Card, ErrorState, Field, InlineAlert, Input, LoadingState } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime } from "../lib/format";
import type { DeviceClient } from "./device";
import {
  DeviceRequestError,
  listDevices,
  removeDevice,
  renameComputer,
  signIn,
  signUp,
  type AccountInfo,
  type ComputerRecord,
  type DeviceRecord,
  type PairedSession,
} from "./service";

/** What the service says when a sign-in or sign-up is refused, in words. */
export function accountErrorMessage(error: unknown): string {
  if (error instanceof DeviceRequestError) {
    switch (error.code) {
      case "INVALID_EMAIL_OR_PASSWORD":
        return "The email or the password is wrong.";
      case "USER_ALREADY_EXISTS":
      case "USER_ALREADY_EXISTS_USE_ANOTHER_EMAIL":
        return "An account with this email already exists. Sign in instead.";
      case "PASSWORD_TOO_SHORT":
        return "Use a password of at least 8 characters.";
      case "PASSWORD_TOO_LONG":
        return "That password is too long (at most 128 characters).";
      case "INVALID_EMAIL":
        return "That does not look like an email address.";
      case "invalid_pairing_code":
        return "That code is not right, or it ran out. Check it, or ask your computer for a new one.";
      case "rate_limited":
        return "Too many wrong codes. Wait a few minutes and try again.";
      case "too_many_paired_devices":
        return "This computer already has the most devices it can pair. Remove one on the computer first.";
      case "MISSING_OR_NULL_ORIGIN":
      case "INVALID_ORIGIN":
      case "CROSS_SITE_NAVIGATION_LOGIN_BLOCKED":
        return "The service refused this request because it did not come from its own page. Open the app from the service's address.";
    }
    if (error.status === 429) return "Too many attempts. Wait a minute and try again.";
    return error.message;
  }
  return error instanceof TypeError
    ? "Could not reach the service. Check your connection and try again."
    : formatErrorMessage(error, "Something went wrong.");
}

/** The page around every screen before a computer is open. */
export function HostedFrame({
  title,
  subtitle,
  account,
  onSignOut,
  children,
  wide = false,
}: {
  title: string;
  subtitle?: string;
  account?: AccountInfo | null;
  onSignOut?: () => void;
  children: ReactNode;
  wide?: boolean;
}) {
  return (
    <div className="flex min-h-dvh items-center justify-center bg-[var(--bg)] px-4 py-8">
      <main className={`w-full space-y-4 ${wide ? "max-w-xl" : "max-w-md"}`}>
        <div className="flex items-center gap-2.5">
          <span className="flex h-9 w-9 items-center justify-center rounded-xl bg-[var(--accent-solid)] text-base font-bold text-[var(--accent-solid-text)]">
            z
          </span>
          <div className="min-w-0">
            <h1 className="text-lg font-semibold text-[var(--text)]">{title}</h1>
            {subtitle ? <p className="text-xs text-[var(--text-muted)]">{subtitle}</p> : null}
          </div>
        </div>
        {children}
        {account ? (
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-[var(--text-muted)]">
            <span className="min-w-0 break-all">Signed in as {account.user.email}</span>
            {onSignOut ? (
              <Button size="sm" variant="ghost" className="-ml-2.5" onClick={onSignOut}>
                <LogOut className="h-3.5 w-3.5" aria-hidden="true" />
                Sign out
              </Button>
            ) : null}
          </div>
        ) : null}
      </main>
    </div>
  );
}

// ---------------------------------------------------------------------------------------------
// Sign in, create account

/** What the page needs to pair a device with a code. */
export interface PairingProps {
  deviceClient: DeviceClient;
  onPaired: (paired: PairedSession) => void;
  /** A code a link carried (`#code=`), to fill the field in. Never used until the button is pressed. */
  initialCode?: string;
}

/** Where the person types the code their computer shows. No account, no sign-in. */
export function PairByCodeCard({ deviceClient, onPaired, initialCode = "" }: PairingProps) {
  const [code, setCode] = useState(initialCode);
  const [name, setName] = useState(() => getDefaultDeviceName());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!code.trim()) {
      setError("Type the code your computer shows.");
      return;
    }
    if (!name.trim()) {
      setError("Give this device a name, so you can tell it apart on your computer.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const paired = await deviceClient.pair(code.trim(), name.trim());
      onPaired(paired);
    } catch (err) {
      setError(accountErrorMessage(err));
      setBusy(false);
    }
  }

  return (
    <Card className="space-y-4 p-5" data-testid="pair-by-code">
      <div className="space-y-1">
        <h2 className="text-base font-semibold text-[var(--text)]">Enter your pairing code</h2>
        <p className="text-sm text-[var(--text-secondary)]">
          On your computer, open zerohead, go to Settings and press Pair a device. Type the code it
          shows. No account is needed.
        </p>
      </div>
      <form onSubmit={(event) => void submit(event)} className="space-y-4">
        <Field label="Pairing code" htmlFor="pairing-code">
          <Input
            id="pairing-code"
            name="pairing-code"
            value={code}
            onChange={(event) => setCode(event.target.value)}
            autoComplete="off"
            autoCapitalize="characters"
            autoCorrect="off"
            spellCheck={false}
            maxLength={32}
            placeholder="ABCDE-FGHJK"
            className="font-mono text-base tracking-wider uppercase"
            disabled={busy}
          />
        </Field>
        <Field
          label="Name of this device"
          htmlFor="pairing-device-name"
          hint="Your computer shows it, so you can recognise or refuse this device."
        >
          <Input
            id="pairing-device-name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            maxLength={100}
            disabled={busy}
          />
        </Field>
        {error ? <InlineAlert>{error}</InlineAlert> : null}
        <Button type="submit" variant="primary" className="w-full" disabled={busy}>
          {busy ? (
            <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
          ) : (
            <KeyRound className="h-4 w-4" aria-hidden="true" />
          )}
          Pair this device
        </Button>
      </form>
      <p className="text-xs text-[var(--text-muted)]">
        Pair only with a computer of yours. This browser keeps a key that never leaves it, and can
        be removed on your computer at any time.
      </p>
    </Card>
  );
}

export function SignInScreen({
  onDone,
  notice,
  pairing,
}: {
  onDone: () => void;
  notice?: string | null;
  pairing?: PairingProps;
}) {
  const [mode, setMode] = useState<"in" | "up">("in");
  const [name, setName] = useState("");
  const [email, setEmail] = useState("");
  const [password, setPassword] = useState("");
  const [news, setNews] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(event: FormEvent) {
    event.preventDefault();
    setError(null);
    if (mode === "up" && !name.trim()) {
      setError("Enter your name.");
      return;
    }
    setBusy(true);
    try {
      if (mode === "up") await signUp(name.trim(), email.trim(), password, news);
      else await signIn(email.trim(), password);
      onDone();
    } catch (err) {
      setError(accountErrorMessage(err));
      setBusy(false);
    }
  }

  return (
    <HostedFrame title="zerohead" subtitle="Reach your computer from anywhere">
      {pairing ? (
        <>
          <PairByCodeCard {...pairing} />
          <p className="text-center text-xs text-[var(--text-muted)]">Or sign in to your account</p>
        </>
      ) : null}
      <Card className="space-y-4 p-5">
        <div role="tablist" aria-label="Account" className="grid grid-cols-2 gap-1 rounded-lg bg-[var(--surface-subtle)] p-1">
          {(
            [
              ["in", "Sign in"],
              ["up", "Create account"],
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

        {notice ? <InlineAlert tone="warning">{notice}</InlineAlert> : null}

        <form onSubmit={(event) => void submit(event)} className="space-y-4">
          {mode === "up" ? (
            <Field label="Your name" htmlFor="account-name">
              <Input
                id="account-name"
                name="name"
                autoComplete="name"
                value={name}
                onChange={(event) => setName(event.target.value)}
                disabled={busy}
              />
            </Field>
          ) : null}
          <Field label="Email" htmlFor="account-email">
            <Input
              id="account-email"
              name="email"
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
            htmlFor="account-password"
            hint={mode === "up" ? "At least 8 characters." : undefined}
          >
            <Input
              id="account-password"
              name="password"
              type="password"
              autoComplete={mode === "up" ? "new-password" : "current-password"}
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              disabled={busy}
              required
            />
          </Field>
          {mode === "up" ? <NewsByEmailBox checked={news} onChange={setNews} disabled={busy} /> : null}
          {error ? <InlineAlert>{error}</InlineAlert> : null}
          <Button type="submit" variant="primary" className="w-full" disabled={busy}>
            {busy ? (
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
            ) : mode === "up" ? (
              <UserPlus className="h-4 w-4" aria-hidden="true" />
            ) : (
              <LogIn className="h-4 w-4" aria-hidden="true" />
            )}
            {mode === "up" ? "Create account" : "Sign in"}
          </Button>
        </form>

        <ul className="space-y-1 text-xs text-[var(--text-muted)]">
          <li>The free plan covers 1 computer and 1 other device.</li>
          <li>
            Everything between this device and your computer is end-to-end encrypted; the service
            only carries it.
          </li>
          <li>
            An address is not checked when you sign up, and there is no password reset yet, so
            keep your password safe. We email only those who ask for news.
          </li>
        </ul>
      </Card>
    </HostedFrame>
  );
}

// ---------------------------------------------------------------------------------------------
// This device

export function DeviceScreen({
  account,
  deviceClient,
  onRegistered,
  onSignOut,
}: {
  account: AccountInfo;
  deviceClient: DeviceClient;
  onRegistered: (device: DeviceRecord) => void;
  onSignOut: () => void;
}) {
  const [name, setName] = useState(() => getDefaultDeviceName());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [limit, setLimit] = useState(false);
  const [others, setOthers] = useState<DeviceRecord[] | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [confirmId, setConfirmId] = useState<string | null>(null);

  async function register(event?: FormEvent) {
    event?.preventDefault();
    const trimmed = name.trim();
    if (!trimmed) {
      setError("Enter a name for this device.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      onRegistered(await deviceClient.register(trimmed));
    } catch (err) {
      if (err instanceof DeviceRequestError && err.code === "plan_limit_exceeded") {
        setLimit(true);
        listDevices().then(setOthers, () => setOthers([]));
      } else {
        setError(accountErrorMessage(err));
      }
      setBusy(false);
    }
  }

  async function remove(device: DeviceRecord) {
    setRemoving(device.id);
    setError(null);
    try {
      await removeDevice(device.id);
      setOthers((list) => (list ?? []).filter((entry) => entry.id !== device.id));
      setConfirmId(null);
    } catch (err) {
      setError(accountErrorMessage(err));
    } finally {
      setRemoving(null);
    }
  }

  return (
    <HostedFrame
      title="This device"
      subtitle="Register this browser once"
      account={account}
      onSignOut={onSignOut}
    >
      <Card className="space-y-4 p-5">
        <form onSubmit={(event) => void register(event)} className="space-y-4">
          <p className="flex items-start gap-2 text-sm text-[var(--text-secondary)]">
            <KeyRound className="mt-0.5 h-4 w-4 shrink-0 text-[var(--text-muted)]" aria-hidden="true" />
            <span>
              This browser makes a key that never leaves it, and the service remembers only its
              public half. Your computer lets this device in with that key.
            </span>
          </p>
          <Field
            label="Device name"
            htmlFor="hosted-device-name"
            hint="Shown in Settings → Remote access on your computer, so you can recognise or refuse it."
          >
            <Input
              id="hosted-device-name"
              value={name}
              onChange={(event) => setName(event.target.value)}
              maxLength={100}
              disabled={busy}
            />
          </Field>
          {error ? <InlineAlert>{error}</InlineAlert> : null}
          <Button type="submit" variant="primary" className="w-full" disabled={busy}>
            {busy ? (
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
            ) : (
              <Smartphone className="h-4 w-4" aria-hidden="true" />
            )}
            Register this device
          </Button>
        </form>

        {limit ? (
          <div
            role="alert"
            data-testid="device-limit"
            className="space-y-3 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3.5 text-sm"
          >
            <p className="font-medium text-[var(--text)]">Your plan has no room for another device</p>
            <p className="text-xs text-[var(--text-secondary)]">
              The free plan covers 1 computer and {account.plan.max_devices} other device
              {account.plan.max_devices === 1 ? "" : "s"}, and{" "}
              {account.usage.devices} {account.usage.devices === 1 ? "is" : "are"} registered. To
              use this browser, remove one of them, then register again. A larger plan is not
              available yet.
            </p>
            {others === null ? (
              <LoadingState label="Loading your devices…" />
            ) : (
              <ul className="divide-y divide-[var(--border)] rounded-lg border border-[var(--border)] bg-[var(--surface)]">
                {others.map((device) => (
                  <li key={device.id} className="flex flex-wrap items-center justify-between gap-2 px-3 py-2.5">
                    <div className="min-w-0">
                      <p className="text-sm font-medium break-words text-[var(--text)]">{device.name}</p>
                      <p className="text-xs text-[var(--text-muted)]">
                        Registered {formatRelativeTime(device.created_at)}
                      </p>
                    </div>
                    {confirmId === device.id ? (
                      <div className="flex items-center gap-2">
                        <Button size="sm" variant="ghost" disabled={removing !== null} onClick={() => setConfirmId(null)}>
                          Cancel
                        </Button>
                        <Button
                          size="sm"
                          variant="danger"
                          disabled={removing !== null}
                          onClick={() => void remove(device)}
                        >
                          Remove it
                        </Button>
                      </div>
                    ) : (
                      <Button size="sm" variant="secondary" onClick={() => setConfirmId(device.id)}>
                        <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                        Remove
                      </Button>
                    )}
                  </li>
                ))}
              </ul>
            )}
            <Button variant="primary" disabled={busy} onClick={() => void register()}>
              Register this device again
            </Button>
          </div>
        ) : null}
      </Card>
    </HostedFrame>
  );
}

// ---------------------------------------------------------------------------------------------
// Computers

/** A computer's name in the list, with Rename: the new name is saved on the service, once per press. */
function ComputerName({
  computer,
  onRenamed,
}: {
  computer: ComputerRecord;
  onRenamed: (computer: ComputerRecord) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function save(event: FormEvent) {
    event.preventDefault();
    if (busy || draft === null) return;
    const name = draft.trim();
    if (!name || name === computer.name) {
      setDraft(null);
      setError(null);
      return;
    }
    setBusy(true);
    try {
      onRenamed(await renameComputer(computer.id, name));
      setDraft(null);
      setError(null);
    } catch (err) {
      setError(accountErrorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  if (draft === null) {
    return (
      <p className="flex items-center gap-2 text-sm font-medium break-words text-[var(--text)]">
        <Laptop className="h-4 w-4 shrink-0 text-[var(--text-muted)]" aria-hidden="true" />
        {computer.name}
        <Button
          size="sm"
          variant="ghost"
          aria-label={`Rename ${computer.name}`}
          onClick={() => setDraft(computer.name)}
        >
          <Pencil className="h-3.5 w-3.5" aria-hidden="true" />
        </Button>
      </p>
    );
  }
  return (
    <form className="space-y-2" onSubmit={(event) => void save(event)}>
      <Input
        aria-label="Computer name"
        value={draft}
        maxLength={100}
        autoFocus
        onChange={(event) => setDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            setDraft(null);
            setError(null);
          }
        }}
      />
      {error ? <InlineAlert>{error}</InlineAlert> : null}
      <span className="flex gap-2">
        <Button size="sm" variant="primary" type="submit" disabled={busy}>
          Save
        </Button>
        <Button
          size="sm"
          variant="ghost"
          type="button"
          onClick={() => {
            setDraft(null);
            setError(null);
          }}
        >
          Cancel
        </Button>
      </span>
    </form>
  );
}

export function ComputersScreen({
  account,
  deviceClient,
  autoOpen,
  preferredId,
  onOpen,
  onSignOut,
  onForget,
}: {
  account: AccountInfo;
  deviceClient: DeviceClient;
  /**
   * Open a computer at once when there is no choice to make: the only one, or the one opened
   * last, as long as it is online.
   */
  autoOpen: boolean;
  preferredId: string | null;
  onOpen: (computer: ComputerRecord) => void;
  onSignOut: () => void;
  onForget: () => void;
}) {
  const [computers, setComputers] = useState<ComputerRecord[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [reloading, setReloading] = useState(false);
  const [confirmForget, setConfirmForget] = useState(false);

  const load = useCallback(async () => {
    setReloading(true);
    try {
      const list = await deviceClient.listComputers();
      setComputers(list);
      setError(null);
    } catch (err) {
      setError(accountErrorMessage(err));
    } finally {
      setReloading(false);
    }
  }, [deviceClient]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    if (!autoOpen || !computers) return;
    const only = computers.length === 1 ? computers[0] : undefined;
    const chosen = only ?? computers.find((computer) => computer.id === preferredId);
    if (chosen?.online) onOpen(chosen);
  }, [autoOpen, preferredId, computers, onOpen]);

  const serviceUrl = window.location.origin;

  return (
    <HostedFrame
      title="Your computers"
      subtitle="Pick the one to open"
      account={account}
      onSignOut={onSignOut}
    >
      {error ? <ErrorState message={error} onRetry={() => void load()} /> : null}
      {computers === null && !error ? <LoadingState label="Loading your computers…" /> : null}

      {computers && computers.length === 0 ? (
        <Card className="space-y-3 p-5">
          <p className="flex items-center gap-2 text-sm font-medium text-[var(--text)]">
            <Laptop className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
            No computer is linked to this account yet
          </p>
          <p className="text-sm text-[var(--text-secondary)]">
            Linking starts on the computer. Run this there, then approve the code it prints:
          </p>
          <CopyCommand command={`zerohead connect --url ${serviceUrl}`} label="Link command" />
          <Button variant="secondary" onClick={() => void load()} disabled={reloading}>
            <RefreshCw className="h-4 w-4" aria-hidden="true" />
            Check again
          </Button>
        </Card>
      ) : null}

      {computers && computers.length > 0 ? (
        <Card className="overflow-hidden">
          <ul className="divide-y divide-[var(--border)]">
            {computers.map((computer) => (
              <li key={computer.id} className="px-4 py-3.5">
                <div className="flex items-center justify-between gap-3">
                  <div className="min-w-0">
                    <ComputerName
                      computer={computer}
                      onRenamed={(renamed) =>
                        setComputers((list) =>
                          list ? list.map((one) => (one.id === renamed.id ? { ...one, name: renamed.name } : one)) : list,
                        )
                      }
                    />
                    <p
                      className={`mt-0.5 flex items-center gap-1.5 text-xs ${
                        computer.online ? "text-[var(--success)]" : "text-[var(--text-muted)]"
                      }`}
                      data-testid={`computer-${computer.online ? "online" : "offline"}`}
                    >
                      <span
                        className={`h-1.5 w-1.5 rounded-full ${
                          computer.online ? "bg-[var(--success)]" : "bg-[var(--border-strong)]"
                        }`}
                        aria-hidden="true"
                      />
                      {computer.online ? "Online" : "Offline"}
                      {!computer.online && computer.last_seen_at
                        ? ` · last seen ${formatRelativeTime(computer.last_seen_at)}`
                        : ""}
                    </p>
                  </div>
                  {computer.online ? (
                    <Button variant="primary" size="sm" onClick={() => onOpen(computer)}>
                      Open
                    </Button>
                  ) : (
                    <Button variant="secondary" size="sm" disabled={reloading} onClick={() => void load()}>
                      <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                      Retry
                    </Button>
                  )}
                </div>
                {!computer.online ? (
                  <p className="mt-2 text-xs text-[var(--text-secondary)]">
                    This computer is not connected to Connect right now. Check that it is on and
                    online and that zerohead is running, then retry.
                  </p>
                ) : null}
              </li>
            ))}
          </ul>
        </Card>
      ) : null}

      <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-[var(--text-muted)]">
        <span className="flex items-center gap-1.5">
          <CheckCircle2 className="h-3.5 w-3.5 text-[var(--success)]" aria-hidden="true" />
          This device is registered
        </span>
        {confirmForget ? (
          <span className="flex items-center gap-2">
            <Button size="sm" variant="ghost" onClick={() => setConfirmForget(false)}>
              Cancel
            </Button>
            <Button size="sm" variant="danger" onClick={onForget}>
              Forget it
            </Button>
          </span>
        ) : (
          <Button size="sm" variant="ghost" onClick={() => setConfirmForget(true)}>
            Forget this device
          </Button>
        )}
      </div>
      {confirmForget ? (
        <p className="text-xs text-[var(--text-secondary)]">
          This removes the key from this browser and the device from your account. To use this
          browser again, register it again.
        </p>
      ) : null}
    </HostedFrame>
  );
}
