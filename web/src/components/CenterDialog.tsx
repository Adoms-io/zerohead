import * as Dialog from "@radix-ui/react-dialog";
import { X } from "lucide-react";
import type { ReactNode } from "react";

export interface CenterDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  /** Quiet step count under the title, such as "1 of 3". */
  stepLabel?: string;
  description?: string;
  children: ReactNode;
}

/**
 * Centred modal dialog styled from the design tokens (Newsreader title, flat stone surface,
 * focus trapped, Escape and Close invoke `onOpenChange(false)`).
 */
export function CenterDialog({
  open,
  onOpenChange,
  title,
  stepLabel,
  description,
  children,
}: CenterDialogProps) {
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="cdialog-overlay" />
        <Dialog.Content className="cdialog">
          <div className="cdialog-head">
            <div className="cdialog-head-text">
              <Dialog.Title className="cdialog-title">{title}</Dialog.Title>
              {stepLabel ? <p className="cdialog-step">{stepLabel}</p> : null}
              <Dialog.Description className="sr-only">
                {description ?? title}
              </Dialog.Description>
            </div>
            <Dialog.Close asChild>
              <button type="button" aria-label="Close" className="cdialog-close">
                <X className="icon" aria-hidden="true" />
              </button>
            </Dialog.Close>
          </div>
          <div className="cdialog-body">{children}</div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
