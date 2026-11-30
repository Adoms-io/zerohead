import { useEffect, useState } from "react";
import {
  Activity,
  BookOpen,
  Bot,
  CheckSquare,
  ClipboardCheck,
  Download,
  FolderGit2,
  Loader2,
  Play,
  Plug,
  RefreshCw,
  Settings,
  Wallet,
  WifiOff,
  X,
} from "lucide-react";
import { Link, NavLink, Outlet, useLocation, useNavigate } from "react-router";
import { useApprovals, useMemoryProposals } from "../api/hooks";
import { useApi } from "../api/provider";
import type { Company } from "../api/types";
import {
  dismissPwaUpdate,
  getPwaUpdateState,
  subscribePwaUpdate,
} from "../lib/pwa";
import { useNow } from "../lib/useNow";
import { ConnectionPill } from "./Badges";
import { CompanySwitcher } from "./CompanySwitcher";
import { UnsavedGuardProvider } from "./UnsavedGuard";
import { Button } from "./ui";

const NAV_ITEMS = [
  { to: "/tasks", label: "Tasks", icon: CheckSquare },
  { to: "/memory", label: "Memory", icon: BookOpen },
  { to: "/agents", label: "Agents", icon: Bot },
  { to: "/runs", label: "Runs", icon: Play },
  { to: "/projects", label: "Projects", icon: FolderGit2 },
  { to: "/activity", label: "Activity", icon: Activity },
];

export function AppShell({ companies }: { companies: Company[] }) {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const [pwaUpdate, setPwaUpdate] = useState(() => getPwaUpdateState());
  const proposalsQuery = useMemoryProposals(activeCompanyId);
  const pendingProposals = proposalsQuery.data?.length ?? 0;
  const approvalsQuery = useApprovals(activeCompanyId, "pending");
  const waitingApprovals = approvalsQuery.data?.length ?? 0;
  const approvalsLabel =
    waitingApprovals > 0
      ? `Approvals, ${waitingApprovals} waiting`
      : "Approvals";
  const location = useLocation();
  const navigate = useNavigate();
  const spendingActive =
    location.pathname.startsWith("/budgets") || location.pathname.startsWith("/usage");

  useEffect(() => subscribePwaUpdate(setPwaUpdate), []);

  // A tapped notification asks the open app to go to its screen (see public/push-sw.js).
  useEffect(() => {
    const container = typeof navigator === "undefined" ? undefined : navigator.serviceWorker;
    if (!container?.addEventListener) return;
    const onMessage = (event: MessageEvent) => {
      const data = event.data as { type?: unknown; url?: unknown } | null;
      if (
        data?.type === "zerohead:navigate" &&
        typeof data.url === "string" &&
        /^\/(?!\/)/.test(data.url)
      ) {
        void navigate(data.url);
      }
    };
    container.addEventListener("message", onMessage);
    return () => container.removeEventListener?.("message", onMessage);
  }, [navigate]);

  const showConnectionBanner =
    connection.state === "blocked" ||
    connection.state === "reconnecting" ||
    connection.state === "disconnected" ||
    connection.state === "connecting" ||
    connection.state === "authenticating";

  const isConnecting =
    connection.state === "connecting" || connection.state === "authenticating";

  const now = useNow(connection.retryAt !== null);
  const retryIn =
    connection.retryAt !== null && connection.state === "reconnecting"
      ? ` Next try in ${Math.max(0, Math.ceil((connection.retryAt - now) / 1000))}s.`
      : "";
  const bannerMessage =
    connection.problem && connection.state !== "connecting"
      ? `${connection.problem.title}. ${connection.problem.message}${retryIn} Cached data may be out of date.`
      : connection.state === "reconnecting"
      ? `Connection lost. Reconnecting (attempt ${connection.reconnectAttempt})… Cached data may be out of date.`
      : connection.state === "connecting"
        ? "Reconnecting to zerohead… Cached data may be out of date."
        : connection.state === "authenticating"
          ? "Signing in to zerohead… Cached data may be out of date."
          : "Disconnected from the zerohead server. Cached data may be out of date.";

  return (
    <UnsavedGuardProvider>
    <div className="flex min-h-dvh flex-col bg-[var(--bg)] md:flex-row">
      {/* Desktop sidebar */}
      <aside className="hidden md:sticky md:top-0 md:flex md:h-dvh md:w-60 md:shrink-0 md:flex-col md:border-r md:border-[var(--border)] md:bg-[var(--surface-sidebar)]">
        <div className="flex items-center gap-2 border-b border-[var(--border)] px-4 py-3.5">
          <span className="flex h-7 w-7 items-center justify-center rounded-lg bg-[var(--accent-solid)] text-sm font-bold text-[var(--accent-solid-text)]">
            z
          </span>
          <span className="text-sm font-semibold tracking-tight text-[var(--text)]">
            zerohead
          </span>
        </div>

        <div className="p-3">
          <CompanySwitcher companies={companies} />
        </div>

        <nav aria-label="Main navigation" className="flex-1 space-y-0.5 px-2 py-1">
          {NAV_ITEMS.map(({ to, label, icon: Icon }) => (
            <NavLink
              key={to}
              to={to}
              className={({ isActive }) =>
                `flex items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium transition-colors ${
                  isActive
                    ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                    : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
                }`
              }
            >
              <Icon className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span className="flex-1">{label}</span>
              {to === "/memory" && pendingProposals > 0 ? (
                <span
                  data-testid="memory-proposals-badge-desktop"
                  aria-label={`${pendingProposals} pending proposal${pendingProposals === 1 ? "" : "s"}`}
                  className="inline-flex min-w-5 items-center justify-center rounded-full bg-[var(--accent-solid)] px-1.5 py-0.5 text-[11px] leading-none font-semibold text-[var(--accent-solid-text)] tabular-nums"
                >
                  {pendingProposals > 99 ? "99+" : pendingProposals}
                </span>
              ) : null}
            </NavLink>
          ))}
          <NavLink
            to="/approvals"
            className={({ isActive }) =>
              `flex items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium transition-colors ${
                isActive
                  ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                  : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
              }`
            }
          >
            <ClipboardCheck className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span className="flex-1">Approvals</span>
            {waitingApprovals > 0 ? (
              <span
                data-testid="approvals-badge-desktop"
                aria-label={`${waitingApprovals} approval${waitingApprovals === 1 ? "" : "s"} waiting`}
                className="inline-flex min-w-5 items-center justify-center rounded-full bg-[var(--accent-solid)] px-1.5 py-0.5 text-[11px] leading-none font-semibold text-[var(--accent-solid-text)] tabular-nums"
              >
                {waitingApprovals > 99 ? "99+" : waitingApprovals}
              </span>
            ) : null}
          </NavLink>
          <NavLink
            to="/budgets"
            className={`flex items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium transition-colors ${
              spendingActive
                ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
            }`}
          >
            <Wallet className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>Spending</span>
          </NavLink>
          <NavLink
            to="/connectors"
            className={({ isActive }) =>
              `flex items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium transition-colors ${
                isActive
                  ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                  : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
              }`
            }
          >
            <Plug className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>Connectors</span>
          </NavLink>
          <NavLink
            to="/settings"
            className={({ isActive }) =>
              `flex items-center gap-2.5 rounded-lg px-3 py-2 text-sm font-medium transition-colors ${
                isActive
                  ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                  : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
              }`
            }
          >
            <Settings className="h-4 w-4 shrink-0" aria-hidden="true" />
            <span>Settings</span>
          </NavLink>
        </nav>

        <div className="border-t border-[var(--border)] px-4 py-3">
          <Link
            to="/settings"
            className="flex items-center justify-between rounded-lg py-0.5 hover:opacity-80"
          >
            <ConnectionPill state={connection.state} />
            {connection.device ? (
              <span className="max-w-[110px] truncate text-xs text-[var(--text-muted)]">
                {connection.device.name}
              </span>
            ) : null}
          </Link>
        </div>
      </aside>

      {/* Mobile top header */}
      <header className="sticky top-0 z-30 flex items-center justify-between gap-2 border-b border-[var(--border)] bg-[var(--surface)]/95 px-3 py-2 backdrop-blur md:hidden">
        <div className="min-w-0 flex-1">
          <CompanySwitcher companies={companies} />
        </div>
        <div className="flex shrink-0 items-center gap-1.5">
          <Link
            to="/approvals"
            aria-label={approvalsLabel}
            className="relative flex min-h-11 min-w-11 items-center justify-center rounded-lg border border-[var(--border-strong)] bg-[var(--bg)] text-[var(--text-secondary)]"
          >
            <ClipboardCheck className="h-5 w-5" aria-hidden="true" />
            {waitingApprovals > 0 ? (
              <span
                data-testid="approvals-badge-mobile"
                aria-hidden="true"
                className="absolute -top-1.5 -right-1.5 inline-flex min-w-5 items-center justify-center rounded-full bg-[var(--accent-solid)] px-1 py-0.5 text-[11px] leading-none font-semibold text-[var(--accent-solid-text)] tabular-nums"
              >
                {waitingApprovals > 99 ? "99+" : waitingApprovals}
              </span>
            ) : null}
          </Link>
          <Link
            to="/budgets"
            aria-label="Spending"
            className="flex min-h-11 min-w-11 items-center justify-center rounded-lg border border-[var(--border-strong)] bg-[var(--bg)] text-[var(--text-secondary)]"
          >
            <Wallet className="h-5 w-5" aria-hidden="true" />
          </Link>
          <Link
            to="/connectors"
            aria-label="Connectors"
            className="flex min-h-11 min-w-11 items-center justify-center rounded-lg border border-[var(--border-strong)] bg-[var(--bg)] text-[var(--text-secondary)]"
          >
            <Plug className="h-5 w-5" aria-hidden="true" />
          </Link>
          <Link
            to="/settings"
            aria-label={`Connection: ${connection.state}. Open settings`}
            className="flex min-h-11 items-center gap-1.5 rounded-lg border border-[var(--border-strong)] bg-[var(--bg)] px-3 text-xs font-medium text-[var(--text-secondary)]"
          >
            <ConnectionPill state={connection.state} compact />
            <Settings className="h-4 w-4" aria-hidden="true" />
          </Link>
        </div>
      </header>

      {/* Main content area */}
      <div className="flex min-w-0 flex-1 flex-col">
        {showConnectionBanner ? (
          <div
            role="status"
            aria-live="polite"
            className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border)] bg-[var(--surface-subtle)] px-4 py-2 text-xs text-[var(--text)]"
          >
            <div className="flex items-center gap-2">
              {isConnecting ? (
                <Loader2
                  className="h-4 w-4 shrink-0 animate-spin text-[var(--text-secondary)]"
                  aria-hidden="true"
                />
              ) : (
                <WifiOff
                  className="h-4 w-4 shrink-0 text-[var(--text-secondary)]"
                  aria-hidden="true"
                />
              )}
              <span>{bannerMessage}</span>
            </div>
            {!isConnecting ? (
              <Button size="sm" variant="secondary" onClick={reconnectNow}>
                <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
                Reconnect
              </Button>
            ) : null}
          </div>
        ) : null}

        {pwaUpdate.needRefresh ? (
          <div
            role="status"
            aria-live="polite"
            className="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--accent)]/30 bg-[var(--accent-soft)] px-4 py-2 text-xs text-[var(--text)]"
          >
            <div className="flex items-center gap-2">
              <Download
                className="h-4 w-4 shrink-0 text-[var(--accent-text)]"
                aria-hidden="true"
              />
              <span>A new version of zerohead is ready.</span>
            </div>
            <div className="flex items-center gap-1.5">
              <Button
                size="sm"
                variant="primary"
                onClick={() => void pwaUpdate.applyUpdate()}
              >
                Reload
              </Button>
              <button
                type="button"
                aria-label="Dismiss update notice"
                onClick={dismissPwaUpdate}
                className="flex h-9 w-9 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] cursor-pointer"
              >
                <X className="h-4 w-4" aria-hidden="true" />
              </button>
            </div>
          </div>
        ) : null}

        <main className="mx-auto w-full max-w-5xl flex-1 px-3 py-4 pb-6 sm:px-5 md:px-6 md:py-6 md:pb-8">
          <Outlet key={activeCompanyId ?? "none"} />
        </main>
      </div>

      {/* Mobile bottom navigation */}
      <nav
        aria-label="Primary navigation"
        className="sticky bottom-0 z-30 grid grid-cols-6 border-t border-[var(--border)] bg-[var(--surface)]/95 pb-[env(safe-area-inset-bottom)] backdrop-blur md:hidden"
      >
        {NAV_ITEMS.map(({ to, label, icon: Icon }) => (
          <NavLink
            key={to}
            to={to}
            className={({ isActive }) =>
              `flex min-h-14 flex-col items-center justify-center gap-1 px-0.5 py-2 text-[11px] font-medium transition-colors ${
                isActive
                  ? "text-[var(--accent-text)]"
                  : "text-[var(--text-muted)]"
              }`
            }
          >
            <span className="relative inline-flex items-center justify-center">
              <Icon className="h-5 w-5" aria-hidden="true" />
              {to === "/memory" && pendingProposals > 0 ? (
                <span
                  data-testid="memory-proposals-badge-mobile"
                  aria-label={`${pendingProposals} pending proposal${pendingProposals === 1 ? "" : "s"}`}
                  className="absolute -top-1.5 -right-2.5 inline-flex min-w-4 items-center justify-center rounded-full bg-[var(--accent-solid)] px-1 py-0.5 text-[10px] leading-none font-semibold text-[var(--accent-solid-text)] tabular-nums"
                >
                  {pendingProposals > 99 ? "99+" : pendingProposals}
                </span>
              ) : null}
            </span>
            <span className="max-w-full truncate">{label}</span>
          </NavLink>
        ))}
      </nav>
    </div>
    </UnsavedGuardProvider>
  );
}
