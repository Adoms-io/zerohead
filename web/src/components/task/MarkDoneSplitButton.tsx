import { useEffect, useId, useRef, useState } from "react";
import type { KeyboardEvent } from "react";
import { Check, ChevronDown } from "lucide-react";

export interface MarkDoneSplitButtonProps {
  /** Number of recursive open, non-chat descendant subtasks under this task. */
  openSubtaskCount: number;
  /** Whether the connected server supports `include_subtasks` on `tasks.update` (API level 48+). */
  cascadeSupported: boolean;
  /** True while a task update request is in flight. */
  pending: boolean;
  /** Marks only the current task done (without sending `include_subtasks`). */
  onMarkDone: () => void;
  /** Marks the current task and all open non-chat descendants done atomically. */
  onMarkDoneWithSubtasks: () => void;
}

/**
 * Quick "Mark as done" action for an open task's header bar.
 *
 * Renders a single calm outline button when there are no open subtasks (or the server is below
 * API level 48), and a flat hairline split button with a keyboard-accessible dropdown when open
 * subtasks can be closed together in one transaction.
 */
export function MarkDoneSplitButton({
  openSubtaskCount,
  cascadeSupported,
  pending,
  onMarkDone,
  onMarkDoneWithSubtasks,
}: MarkDoneSplitButtonProps) {
  const showSplit = cascadeSupported && openSubtaskCount > 0;
  const [menuOpen, setMenuOpen] = useState(false);
  const menuId = useId();
  const containerRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const itemRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const focusIndexOnOpen = useRef<number | null>(null);

  // Close the popover if the split disappears or a mutation starts.
  useEffect(() => {
    if (!showSplit || pending) {
      setMenuOpen(false);
    }
  }, [showSplit, pending]);

  // Move focus into the menu when opened.
  useEffect(() => {
    if (!menuOpen) return;
    const items = itemRefs.current.filter((el): el is HTMLButtonElement => el !== null);
    if (items.length === 0) return;
    const requested = focusIndexOnOpen.current ?? 0;
    focusIndexOnOpen.current = null;
    const target = items[Math.max(0, Math.min(requested, items.length - 1))];
    target?.focus();
  }, [menuOpen]);

  // Dismiss on outside pointer press.
  useEffect(() => {
    if (!menuOpen) return;
    const onPointerDown = (event: MouseEvent | PointerEvent) => {
      if (containerRef.current && !containerRef.current.contains(event.target as Node)) {
        setMenuOpen(false);
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    return () => document.removeEventListener("pointerdown", onPointerDown);
  }, [menuOpen]);

  function openMenuAt(index: number) {
    focusIndexOnOpen.current = index;
    setMenuOpen(true);
  }

  function closeMenuAndReturnFocus() {
    setMenuOpen(false);
    triggerRef.current?.focus();
  }

  function onTriggerKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
    if (pending) return;
    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        openMenuAt(0);
        break;
      case "ArrowUp":
        event.preventDefault();
        openMenuAt(Number.MAX_SAFE_INTEGER);
        break;
      case "Escape":
        if (menuOpen) {
          event.preventDefault();
          setMenuOpen(false);
        }
        break;
    }
  }

  function onMenuKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const items = itemRefs.current.filter((el): el is HTMLButtonElement => el !== null);
    const activeIndex = items.findIndex((el) => el === document.activeElement);
    switch (event.key) {
      case "Escape":
        event.preventDefault();
        closeMenuAndReturnFocus();
        break;
      case "ArrowDown":
        event.preventDefault();
        if (items.length > 0) {
          items[(activeIndex + 1 + items.length) % items.length]?.focus();
        }
        break;
      case "ArrowUp":
        event.preventDefault();
        if (items.length > 0) {
          items[(activeIndex - 1 + items.length) % items.length]?.focus();
        }
        break;
      case "Home":
        event.preventDefault();
        items[0]?.focus();
        break;
      case "End":
        event.preventDefault();
        items[items.length - 1]?.focus();
        break;
      case "Tab":
        setMenuOpen(false);
        break;
    }
  }

  if (!showSplit) {
    return (
      <button
        type="button"
        className="btn task-done-single"
        disabled={pending}
        aria-busy={pending || undefined}
        onClick={onMarkDone}
      >
        <Check className="task-done-icon" aria-hidden="true" />
        <span>Mark as done</span>
      </button>
    );
  }

  const cascadeLabel =
    openSubtaskCount === 1
      ? "Mark this and 1 subtask as done"
      : `Mark this and ${openSubtaskCount} subtasks as done`;

  return (
    <div className="split-btn" ref={containerRef}>
      <button
        type="button"
        className="btn split-btn-main"
        disabled={pending}
        aria-busy={pending || undefined}
        onClick={() => {
          setMenuOpen(false);
          onMarkDone();
        }}
      >
        <Check className="task-done-icon" aria-hidden="true" />
        <span>Mark as done</span>
      </button>
      <button
        ref={triggerRef}
        type="button"
        className="btn split-btn-toggle"
        disabled={pending}
        aria-label="More mark as done options"
        aria-haspopup="menu"
        aria-expanded={menuOpen}
        aria-controls={menuOpen ? menuId : undefined}
        onClick={() => {
          if (menuOpen) {
            setMenuOpen(false);
          } else {
            openMenuAt(0);
          }
        }}
        onKeyDown={onTriggerKeyDown}
      >
        <ChevronDown className="split-btn-chevron" aria-hidden="true" />
      </button>
      {menuOpen ? (
        <div
          id={menuId}
          role="menu"
          aria-label="Mark as done options"
          className="split-menu"
          onKeyDown={onMenuKeyDown}
        >
          <button
            ref={(el) => {
              itemRefs.current[0] = el;
            }}
            type="button"
            role="menuitem"
            className="split-menu-item"
            disabled={pending}
            onClick={() => {
              setMenuOpen(false);
              onMarkDoneWithSubtasks();
            }}
          >
            {cascadeLabel}
          </button>
        </div>
      ) : null}
    </div>
  );
}
