import * as Dialog from "@radix-ui/react-dialog";
import { X } from "lucide-react";
import type { ComponentPropsWithoutRef, ReactNode } from "react";

export interface SheetProps {
  open: boolean;
  busy?: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  size?: "md" | "lg";
  onEscapeKeyDown?: ComponentPropsWithoutRef<typeof Dialog.Content>["onEscapeKeyDown"];
  children: ReactNode;
}

/**
 * Responsive modal: slides up as a bottom sheet on phones (<640px)
 * and renders as a centered dialog on larger screens.
 */
export function Sheet({
  open,
  busy = false,
  onOpenChange,
  title,
  description,
  size = "md",
  onEscapeKeyDown,
  children,
}: SheetProps) {
  const maxWidthClass = size === "lg" ? "sm:max-w-xl" : "sm:max-w-lg";
  return (
    <Dialog.Root open={open} onOpenChange={(next) => { if (next || !busy) onOpenChange(next); }}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-[var(--overlay)] backdrop-blur-[1px]" />
        <Dialog.Content
          onEscapeKeyDown={(event) => {
            if (busy) event.preventDefault();
            else onEscapeKeyDown?.(event);
          }}
          onPointerDownOutside={(event) => { if (busy) event.preventDefault(); }}
          className={`fixed inset-x-0 bottom-0 z-50 flex max-h-[90dvh] flex-col rounded-t-2xl border-t border-[var(--border)] bg-[var(--surface)] shadow-2xl sm:inset-auto sm:top-1/2 sm:left-1/2 sm:w-full ${maxWidthClass} sm:-translate-x-1/2 sm:-translate-y-1/2 sm:rounded-2xl sm:border`}
        >
          <div className="mx-auto mt-2 h-1 w-10 rounded-full bg-[var(--border-strong)] sm:hidden" />
          <div className="flex items-start justify-between gap-3 border-b border-[var(--border)] px-4 py-3.5 sm:px-5">
            <div className="min-w-0">
              <Dialog.Title className="text-base font-semibold text-[var(--text)]">
                {title}
              </Dialog.Title>
              {description ? (
                <Dialog.Description className="mt-0.5 text-xs text-[var(--text-muted)]">
                  {description}
                </Dialog.Description>
              ) : (
                <Dialog.Description className="sr-only">{title}</Dialog.Description>
              )}
            </div>
            <Dialog.Close asChild>
              <button
                type="button"
                aria-label="Close"
                disabled={busy}
                className="flex h-11 w-11 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)] cursor-pointer"
              >
                <X className="h-4 w-4" aria-hidden="true" />
              </button>
            </Dialog.Close>
          </div>
          <div className="overflow-y-auto px-4 py-4 pb-[calc(1rem+env(safe-area-inset-bottom))] sm:px-5 sm:pb-5">
            {children}
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
