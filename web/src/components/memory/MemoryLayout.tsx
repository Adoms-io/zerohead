import type { ReactNode } from "react";
import { NavLink, Outlet, useLocation } from "react-router";
import { BookOpen, History, Inbox, Search, Sparkles } from "lucide-react";
import { useMemoryProposals } from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasSkills } from "../../api/serverInfo";
import { memoryScreenPath, readOnlyNote, useMemoryScope } from "../../lib/memoryScope";

const TABS = [
  { to: "", label: "Pages", icon: BookOpen, match: "pages" as const },
  { to: "/skills", label: "Skills", icon: Sparkles, match: "skills" as const },
  { to: "/search", label: "Search", icon: Search, match: "search" as const },
  { to: "/changes", label: "Changes", icon: History, match: "changes" as const },
  {
    to: "/proposals",
    label: "Proposals",
    icon: Inbox,
    match: "proposals" as const,
  },
];

/**
 * The memory screens, for company memory or an agent's own (the scope says which); the paths
 * below are read as if under "/memory".
 */
export function MemoryLayout({ children }: { children?: ReactNode }) {
  const { activeCompanyId, connection } = useApi();
  const location = useLocation();
  const scope = useMemoryScope();
  const proposalsQuery = useMemoryProposals(activeCompanyId, scope.agentId);
  const pendingCount = proposalsQuery.data?.length ?? 0;
  const pathname = memoryScreenPath(location.pathname) ?? location.pathname;
  const visibleTabs = hasSkills(connection.server)
    ? TABS
    : TABS.filter((tab) => tab.match !== "skills");

  function isTabActive(match: (typeof TABS)[number]["match"]): boolean {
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

  // The list and one page are drawn after the mockup and fill the working area themselves; they
  // link to the rest, which keeps its tabs until it is redrawn.
  if (pathname === "/memory" || pathname === "/memory/" || pathname.startsWith("/memory/page/")) {
    return <>{children ?? <Outlet />}</>;
  }

  const note = readOnlyNote(scope);
  return (
    <div className="space-y-4">
      {note ? (
        <p className="home-note" role="note">
          {note}
        </p>
      ) : null}
      <nav
        aria-label="Memory sections"
        className="flex items-center gap-1 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-1"
      >
        {visibleTabs.map(({ to, label, icon: Icon, match }) => {
          const active = isTabActive(match);
          const showBadge = match === "proposals" && pendingCount > 0;
          return (
            <NavLink
              key={to}
              to={`${scope.base}${to}`}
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
                  className="inline-flex min-w-5 items-center justify-center rounded-full bg-[var(--accent-solid)] px-1.5 py-0.5 text-[11px] leading-none font-semibold text-[var(--accent-solid-text)] tabular-nums"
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
  );
}
