import * as Dialog from "@radix-ui/react-dialog";
import { X } from "lucide-react";
import type { ReactNode } from "react";

/**
 * The screen the full agent form opens on: the whole window in the page's own colour, one
 * column and a large title, as the New agent steps are drawn (`styles/dialog.css`), with the
 * form's own pieces in `styles/form.css`. Still a dialog to a screen reader and the keyboard
 * (Esc closes, focus stays inside); nothing floats over a dimmed app.
 */
export function AgentFormScreen({
  open,
  onOpenChange,
  title,
  children,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  children: ReactNode;
}) {
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Content className="onboard-screen af-screen" aria-describedby={undefined}>
          <div className="onboard-top">
            <div className="onboard-top-inner">
              <Dialog.Close asChild>
                <button type="button" aria-label="Close" className="onboard-close">
                  <X size={17} strokeWidth={1.75} aria-hidden="true" />
                </button>
              </Dialog.Close>
            </div>
          </div>
          <div className="af-scroll">
            <div className="af-head">
              <Dialog.Title className="onboard-title">{title}</Dialog.Title>
            </div>
            {children}
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
