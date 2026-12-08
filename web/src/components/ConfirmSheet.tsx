import { useRef, useState } from "react";
import { formatErrorMessage } from "../lib/errors";
import { Sheet } from "./Sheet";
import { InlineAlert } from "./ui";

/**
 * A question with two answers: the action and Go back. It starts on Go back, so Enter held or
 * pressed twice sends nothing. The action is sent once per press (a second press while it is on
 * its way does nothing), and an error is said under the question.
 */
export function ConfirmSheet({
  open,
  title,
  body,
  action,
  onConfirm,
  onClose,
}: {
  open: boolean;
  title: string;
  body: string;
  action: string;
  onConfirm: () => Promise<void>;
  onClose: () => void;
}) {
  const sending = useRef(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function confirm() {
    if (sending.current) return;
    sending.current = true;
    setBusy(true);
    setError(null);
    try {
      await onConfirm();
    } catch (err) {
      setError(formatErrorMessage(err, "That did not work."));
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }

  return (
    <Sheet
      open={open}
      onOpenChange={(next) => {
        if (!next && !sending.current) {
          setError(null);
          onClose();
        }
      }}
      title={title}
    >
      <div className="space-y-4">
        <p className="text-sm text-[var(--text)]">{body}</p>
        {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
        <div className="slip-acts">
          <button type="button" className="btn btn-main" disabled={busy} onClick={() => void confirm()}>
            {action}
          </button>
          <button
            type="button"
            className="btn btn-plain"
            // The sheet keeps the focus where it already is when it opens.
            autoFocus
            disabled={busy}
            onClick={() => {
              setError(null);
              onClose();
            }}
          >
            Go back
          </button>
        </div>
      </div>
    </Sheet>
  );
}
