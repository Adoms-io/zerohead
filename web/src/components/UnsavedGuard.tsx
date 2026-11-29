import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { useBlocker } from "react-router";
import { ConfirmDialog } from "./memory/ConfirmDialog";

export interface UnsavedGuardContextValue {
  setUnsavedGuard: (dirty: boolean) => void;
  confirmLeave: (onConfirm: () => void) => void;
}

const UnsavedGuardContext = createContext<UnsavedGuardContextValue>({
  setUnsavedGuard: () => {},
  confirmLeave: (onConfirm) => onConfirm(),
});

export function useUnsavedGuard(): UnsavedGuardContextValue {
  return useContext(UnsavedGuardContext);
}

/**
 * Router-level unsaved-changes guard. Must be mounted inside a React Router
 * data router (`createBrowserRouter` / `createMemoryRouter`).
 *
 * Intercepts:
 * - all client-side route transitions (shell nav, bottom bar, Memory tabs,
 *   arbitrary `<Link>`s, `navigate()`, browser Back and Forward) via `useBlocker`;
 * - non-URL transitions (Cancel button in the editor, switching company) via
 *   `confirmLeave`;
 * - closing or reloading the browser tab via `beforeunload`.
 */
export function UnsavedGuardProvider({ children }: { children: ReactNode }) {
  const isDirtyRef = useRef(false);
  const [isDirty, setIsDirty] = useState(false);
  const pendingActionRef = useRef<(() => void) | null>(null);
  const [pendingOpen, setPendingOpen] = useState(false);

  const setUnsavedGuard = useCallback((dirty: boolean) => {
    isDirtyRef.current = dirty;
    setIsDirty(dirty);
  }, []);

  const confirmLeave = useCallback((onConfirm: () => void) => {
    if (!isDirtyRef.current) {
      onConfirm();
      return;
    }
    pendingActionRef.current = onConfirm;
    setPendingOpen(true);
  }, []);

  const blocker = useBlocker(({ currentLocation, nextLocation }) => {
    if (!isDirtyRef.current) return false;
    return (
      currentLocation.pathname !== nextLocation.pathname ||
      currentLocation.search !== nextLocation.search ||
      currentLocation.hash !== nextLocation.hash
    );
  });

  useEffect(() => {
    if (!isDirty) return;
    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = "";
    };
    window.addEventListener("beforeunload", onBeforeUnload);
    return () => {
      window.removeEventListener("beforeunload", onBeforeUnload);
    };
  }, [isDirty]);

  const dialogOpen = blocker.state === "blocked" || pendingOpen;

  const value = useMemo(
    () => ({ setUnsavedGuard, confirmLeave }),
    [setUnsavedGuard, confirmLeave],
  );

  return (
    <UnsavedGuardContext.Provider value={value}>
      {children}
      <ConfirmDialog
        open={dialogOpen}
        onOpenChange={(open) => {
          if (open) return;
          if (blocker.state === "blocked") {
            blocker.reset();
          }
          pendingActionRef.current = null;
          setPendingOpen(false);
        }}
        title="Discard unsaved changes?"
        description="You have unsaved text in the editor. Leaving now will discard your draft."
        confirmLabel="Discard changes"
        cancelLabel="Keep editing"
        confirmVariant="danger"
        onConfirm={() => {
          isDirtyRef.current = false;
          setIsDirty(false);
          if (blocker.state === "blocked") {
            blocker.proceed();
            return;
          }
          const action = pendingActionRef.current;
          pendingActionRef.current = null;
          setPendingOpen(false);
          action?.();
        }}
      />
    </UnsavedGuardContext.Provider>
  );
}
