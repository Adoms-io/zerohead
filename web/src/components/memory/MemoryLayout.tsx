import {
  createContext,
  useCallback,
  useContext,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type ReactNode,
} from "react";
import { NavLink, Outlet, useLocation, useNavigate } from "react-router";
import { BookOpen, History, Inbox, Search } from "lucide-react";
import { useMemoryProposals } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { ConfirmDialog } from "./ConfirmDialog";

interface UnsavedGuardContextValue {
  setUnsavedGuard: (dirty: boolean) => void;
  confirmLeave: (onConfirm: () => void) => void;
}

const UnsavedGuardContext = createContext<UnsavedGuardContextValue>({
  setUnsavedGuard: () => {},
  confirmLeave: (onConfirm) => onConfirm(),
});

export function useMemoryUnsavedGuard(): UnsavedGuardContextValue {
  return useContext(UnsavedGuardContext);
}

const TABS = [
  { to: "/memory", label: "Pages", icon: BookOpen, match: "pages" as const },
  { to: "/memory/search", label: "Search", icon: Search, match: "search" as const },
  { to: "/memory/changes", label: "Changes", icon: History, match: "changes" as const },
  {
    to: "/memory/proposals",
    label: "Proposals",
    icon: Inbox,
    match: "proposals" as const,
  },
];

export function MemoryLayout({ children }: { children?: ReactNode }) {
  const { activeCompanyId } = useApi();
  const location = useLocation();
  const navigate = useNavigate();
  const proposalsQuery = useMemoryProposals(activeCompanyId);
  const pendingCount = proposalsQuery.data?.length ?? 0;

  const isDirtyRef = useRef(false);
  const pendingActionRef = useRef<(() => void) | null>(null);
  const [confirmOpen, setConfirmOpen] = useState(false);

  const setUnsavedGuard = useCallback((dirty: boolean) => {
    isDirtyRef.current = dirty;
  }, []);

  const confirmLeave = useCallback((onConfirm: () => void) => {
    if (!isDirtyRef.current) {
      onConfirm();
      return;
    }
    pendingActionRef.current = onConfirm;
    setConfirmOpen(true);
  }, []);

  const guardValue = useMemo(
    () => ({ setUnsavedGuard, confirmLeave }),
    [setUnsavedGuard, confirmLeave],
  );

  function isTabActive(match: (typeof TABS)[number]["match"]): boolean {
    const pathname = location.pathname;
    if (match === "pages") {
      return (
        pathname === "/memory" ||
        pathname === "/memory/" ||
        pathname === "/memory/new" ||
        pathname.startsWith("/memory/page/")
      );
    }
    return pathname === `/memory/${match}` || pathname.startsWith(`/memory/${match}/`);
  }

  function handleTabClick(e: MouseEvent<HTMLAnchorElement>, to: string) {
    if (!isDirtyRef.current) return;
    if (location.pathname === to) return;
    e.preventDefault();
    confirmLeave(() => {
      isDirtyRef.current = false;
      void navigate(to);
    });
  }

  return (
    <UnsavedGuardContext.Provider value={guardValue}>
      <div className="space-y-4">
        <nav
          aria-label="Memory sections"
          className="flex items-center gap-1 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-1"
        >
          {TABS.map(({ to, label, icon: Icon, match }) => {
            const active = isTabActive(match);
            const showBadge = match === "proposals" && pendingCount > 0;
            return (
              <NavLink
                key={to}
                to={to}
                onClick={(e) => handleTabClick(e, to)}
                aria-current={active ? "page" : undefined}
                className={`flex min-h-11 flex-auto items-center justify-center gap-1 rounded-lg px-2 py-2 text-xs font-medium whitespace-nowrap transition-colors sm:flex-1 sm:gap-1.5 sm:px-3 sm:text-sm ${
                  active
                    ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                    : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
                }`}
              >
                <Icon className="hidden h-4 w-4 shrink-0 sm:block" aria-hidden="true" />
                <span>{label}</span>
                {showBadge ? (
                  <span
                    aria-label={`${pendingCount} pending proposal${pendingCount === 1 ? "" : "s"}`}
                    className="inline-flex min-w-5 items-center justify-center rounded-full bg-[var(--accent-solid)] px-1.5 py-0.5 text-[11px] leading-none font-semibold text-white tabular-nums"
                  >
                    {pendingCount > 99 ? "99+" : pendingCount}
                  </span>
                ) : null}
              </NavLink>
            );
          })}
        </nav>

        {children ?? <Outlet />}
      </div>

      <ConfirmDialog
        open={confirmOpen}
        onOpenChange={(open) => {
          setConfirmOpen(open);
          if (!open) pendingActionRef.current = null;
        }}
        title="Discard unsaved changes?"
        description="You have unsaved text in the editor. Leaving now will discard your draft."
        confirmLabel="Discard changes"
        cancelLabel="Keep editing"
        confirmVariant="danger"
        onConfirm={() => {
          const action = pendingActionRef.current;
          pendingActionRef.current = null;
          isDirtyRef.current = false;
          setConfirmOpen(false);
          action?.();
        }}
      />
    </UnsavedGuardContext.Provider>
  );
}
