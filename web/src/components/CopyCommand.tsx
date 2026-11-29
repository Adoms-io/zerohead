import { useState } from "react";
import { Check, Copy } from "lucide-react";
import { Button } from "./ui";

/** A command to run on the computer, in a box of its own, with a button that copies it. */
export function CopyCommand({ command, label }: { command: string; label: string }) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      setState("copied");
    } catch {
      // No clipboard here (an insecure page, or the browser refused): the text can be selected.
      setState("failed");
    }
    setTimeout(() => setState("idle"), 2_000);
  }

  return (
    <div className="flex items-stretch gap-2">
      <code
        aria-label={label}
        className="min-w-0 flex-1 select-all rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] px-3 py-2 font-mono text-xs break-all text-[var(--text)]"
      >
        {command}
      </code>
      <Button size="sm" variant="secondary" onClick={() => void copy()} aria-label={`Copy: ${label}`}>
        {state === "copied" ? (
          <Check className="h-3.5 w-3.5" aria-hidden="true" />
        ) : (
          <Copy className="h-3.5 w-3.5" aria-hidden="true" />
        )}
        {state === "copied" ? "Copied" : state === "failed" ? "Select it" : "Copy"}
      </Button>
    </div>
  );
}
