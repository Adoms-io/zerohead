import { useEffect, useRef, useState } from "react";
import type { FormEvent, KeyboardEvent } from "react";
import { KeyRound, Loader2 } from "lucide-react";
import { useApi } from "../api/provider";
import type { RemoteComputer } from "../api/types";
import { formatErrorMessage } from "../lib/errors";
import { Sheet } from "./Sheet";
import { Button, Field, InlineAlert, Input } from "./ui";

export interface AddComputerSheetProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onAdded?: (remote: RemoteComputer) => void;
}

/**
 * Adds another zerohead computer to this computer's remembered list using a pairing code.
 * Pairing code only, against this computer's configured Connect service; the code is sent once
 * to `remotes.add_by_code` and never kept in the browser.
 */
export function AddComputerSheet({ open, onOpenChange, onAdded }: AddComputerSheetProps) {
  const { addRemoteByCode } = useApi();
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const submittingRef = useRef(false);
  // Bumped each time the sheet closes: an add that finishes for a sheet since dismissed completes
  // (the list is already updated) but must not call `onAdded` or close a reopened sheet.
  const dismissalsRef = useRef(0);
  useEffect(() => {
    if (!open) dismissalsRef.current += 1;
  }, [open]);
  const [error, setError] = useState<string | null>(null);

  function handleOpenChange(next: boolean) {
    if (!next) {
      setCode("");
      setName("");
      setError(null);
    }
    onOpenChange(next);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLFormElement>) {
    if (
      event.repeat &&
      (event.key === "Enter" ||
        (event.key === " " && event.target instanceof HTMLButtonElement))
    ) {
      event.preventDefault();
    }
  }

  async function handleSubmit(event: FormEvent) {
    event.preventDefault();
    if (submittingRef.current) return;
    const trimmedCode = code.trim();
    if (!trimmedCode) {
      setError("Enter the pairing code shown on the other computer.");
      return;
    }
    const trimmedName = name.trim();
    submittingRef.current = true;
    const dismissals = dismissalsRef.current;
    setBusy(true);
    setError(null);
    try {
      const remote = await addRemoteByCode({
        code: trimmedCode,
        ...(trimmedName ? { name: trimmedName } : {}),
      });
      if (dismissals === dismissalsRef.current) {
        setCode("");
        setName("");
        onOpenChange(false);
        onAdded?.(remote);
      }
    } catch (err) {
      setError(formatErrorMessage(err, "Could not add that computer."));
    } finally {
      submittingRef.current = false;
      setBusy(false);
    }
  }

  return (
    <Sheet
      open={open}
      onOpenChange={handleOpenChange}
      title="Add a computer"
      description="On the other computer, open zerohead, go to Settings → Pair a device, and enter the code it shows."
    >
      <form
        onSubmit={(event) => void handleSubmit(event)}
        onKeyDown={handleKeyDown}
        className="space-y-4"
      >
        <Field label="Pairing code" htmlFor="add-computer-code">
          <Input
            id="add-computer-code"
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
            autoFocus
          />
        </Field>

        <Field
          label="Name (optional)"
          htmlFor="add-computer-name"
          hint="Leave blank to use the other computer's own name."
        >
          <Input
            id="add-computer-name"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder="Home PC"
            maxLength={100}
            disabled={busy}
          />
        </Field>

        {error ? <InlineAlert>{error}</InlineAlert> : null}

        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={() => handleOpenChange(false)} disabled={busy}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={busy}>
            {busy ? (
              <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
            ) : (
              <KeyRound className="h-4 w-4" aria-hidden="true" />
            )}
            {busy ? "Adding…" : "Add computer"}
          </Button>
        </div>
      </form>
    </Sheet>
  );
}
