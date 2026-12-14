import { useCallback, useEffect, useRef, useState } from "react";
import { Loader2, Mail } from "lucide-react";
import { NewsByEmailBox } from "../components/NewsByEmailBox";
import { Button, Card, InlineAlert } from "../components/ui";
import { HostedFrame, accountErrorMessage } from "./screens";
import {
  DeviceRequestError,
  confirmMarketing,
  getMarketing,
  resendMarketingConfirmation,
  setMarketing,
  type ConfirmResult,
  type Confirmation,
  type MarketingView,
} from "./service";

/** What to say when a tick was stored and its confirmation email did not go. */
function unsentWords(confirmation: Confirmation | null): string | null {
  if (confirmation === "limited") return "Too many confirmation emails. Try Send it again later.";
  if (confirmation === "failed") return "The confirmation email could not be sent. Try Send it again.";
  return null;
}

/**
 * Settings → News by email, on the hosted app, for a signed-in account (plan/18 §7). The box is
 * ticked while the choice is pending or on. One press is one call.
 */
export function NewsByEmailCard() {
  const [view, setView] = useState<MarketingView | "loading" | "failed">("loading");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Set before the first await, so a second press in the same moment sends nothing.
  const calling = useRef(false);

  const load = useCallback(async () => {
    setView("loading");
    try {
      setView(await getMarketing());
    } catch {
      setView("failed");
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  // If this lazy chunk finishes loading after SettingsPage's initial hash scroll, bring it into view.
  useEffect(() => {
    if (typeof window !== "undefined" && window.location.hash === "#news-by-email") {
      document.getElementById("news-by-email")?.scrollIntoView?.({ block: "start" });
    }
  }, []);

  async function once(work: () => Promise<void>) {
    if (calling.current) return;
    calling.current = true;
    setBusy(true);
    setError(null);
    setNote(null);
    try {
      await work();
    } catch (err) {
      if (err instanceof DeviceRequestError && err.status === 429) {
        setNote("Too many confirmation emails. Try again later.");
      } else if (err instanceof DeviceRequestError && err.status === 409) {
        // Nothing is waiting for a confirmation any more: show the choice as it is now.
        await load();
      } else {
        setError(accountErrorMessage(err));
      }
    } finally {
      calling.current = false;
      setBusy(false);
    }
  }

  const choose = (optIn: boolean) =>
    once(async () => {
      const answer = await setMarketing(optIn);
      setView(answer.marketing);
      setNote(unsentWords(answer.confirmation));
    });

  const sendAgain = () =>
    once(async () => {
      const answer = await resendMarketingConfirmation();
      setView(answer.marketing);
      setNote(answer.confirmation === "sent" ? "Sent. Check your email to confirm." : unsentWords(answer.confirmation));
    });

  return (
    <Card id="news-by-email" className="space-y-3 p-4" data-testid="news-by-email">
      <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
        <Mail className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
        News by email
      </h2>
      {view === "loading" ? (
        <p className="text-xs text-[var(--text-muted)]">Loading…</p>
      ) : view === "failed" ? (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <p className="text-xs text-[var(--text-muted)]">Could not read your choice.</p>
          <Button size="sm" variant="secondary" onClick={() => void load()}>
            Try again
          </Button>
        </div>
      ) : (
        <>
          <NewsByEmailBox checked={view.status !== "off"} onChange={(optIn) => void choose(optIn)} disabled={busy} />
          {view.status === "pending" && !view.can_send ? (
            <p className="text-xs text-[var(--text-secondary)]" role="status">
              The confirmation email can't be sent yet. Your choice is kept.
            </p>
          ) : view.status === "pending" ? (
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-xs text-[var(--text-secondary)]" role="status">
                {note ?? "Check your email to confirm."}
              </p>
              <Button size="sm" variant="secondary" onClick={() => void sendAgain()} disabled={busy}>
                Send it again
              </Button>
            </div>
          ) : null}
          {error ? <InlineAlert>{error}</InlineAlert> : null}
        </>
      )}
    </Card>
  );
}

const RESULT_WORDS: Record<ConfirmResult, string> = {
  confirmed: "Confirmed. We will email you news about zerohead.",
  already_confirmed: "This was already confirmed. Nothing changed.",
  expired: "This link has run out. Sign in and press Send it again in Settings.",
  not_valid: "This link no longer works. A newer one was sent, or the choice was turned off.",
};

/**
 * Where the link of a confirmation email opens (`/confirm-email#t=<token>`). Opening it changes
 * nothing, because mail scanners open links too: only the button confirms. No session is needed;
 * the token is the link's own.
 */
export function ConfirmEmailScreen({ token }: { token: string }) {
  const [result, setResult] = useState<ConfirmResult | null>(token ? null : "not_valid");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const calling = useRef(false);

  async function confirm() {
    if (calling.current) return;
    calling.current = true;
    setBusy(true);
    setError(null);
    try {
      setResult(await confirmMarketing(token));
    } catch (err) {
      setError(accountErrorMessage(err));
    } finally {
      calling.current = false;
      setBusy(false);
    }
  }

  return (
    <HostedFrame title="zerohead" subtitle="News by email">
      <Card className="space-y-4 p-5" data-testid="confirm-email">
        <h2 className="text-base font-semibold text-[var(--text)]">Email me news about zerohead?</h2>
        {result ? (
          <>
            <p className="text-sm text-[var(--text-secondary)]" role="status">
              {RESULT_WORDS[result]}
            </p>
            <a
              href="/"
              className="inline-flex min-h-11 items-center text-sm font-medium text-[var(--text)] underline underline-offset-2"
            >
              Open zerohead
            </a>
          </>
        ) : (
          <>
            <p className="text-sm text-[var(--text-secondary)]">
              Someone asked for news about zerohead at this address. If that was you, confirm it
              here. Resend sends the email, and you can unsubscribe at any time.
            </p>
            {error ? <InlineAlert>{error}</InlineAlert> : null}
            <Button variant="primary" className="w-full" onClick={() => void confirm()} disabled={busy}>
              {busy ? <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" /> : null}
              Yes, email me news
            </Button>
            <p className="text-xs text-[var(--text-muted)]">If it was not you, close this page. Nothing is sent.</p>
          </>
        )}
      </Card>
    </HostedFrame>
  );
}
