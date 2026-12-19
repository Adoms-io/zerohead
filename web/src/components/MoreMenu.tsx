import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import {
  Activity,
  BookOpen,
  BookMarked,
  Check,
  ClipboardCheck,
  Ellipsis,
  FolderGit2,
  Images,
  ListChecks,
  MessageSquare,
  Monitor,
  Plug,
  Plus,
  Repeat,
  Settings,
  Users,
  Wallet,
} from "lucide-react";
import { Link, useLocation, useNavigate } from "react-router";
import { useApi } from "../api/provider";
import { hasAssistants, hasInbox, hasMediaLibrary, hasRemotes, hasRoutines, hasStandaloneChat, hasPersonalSkills, type ServerInfo } from "../api/serverInfo";
import type { RemoteId } from "../api/types";
import { listRouteForDetailPath } from "../lib/routes";
import { useUnsavedGuard } from "./UnsavedGuard";

/** What More holds (plan/07 §3), in this order. */
export const MORE_ITEMS = [
  // Only on a computer that keeps routines (`ROUTINES_API_LEVEL`).
  { to: "/routines", label: "Routines", icon: Repeat, match: ["/routines"] },
  { to: "/media", label: "Media", icon: Images, match: ["/media"] },
  { to: "/projects", label: "Projects", icon: FolderGit2, match: ["/projects"] },
  { to: "/budgets", label: "Spending", icon: Wallet, match: ["/budgets", "/usage"] },
  { to: "/connectors", label: "Connectors", icon: Plug, match: ["/connectors"] },
  { to: "/activity", label: "Activity", icon: Activity, match: ["/activity"] },
  { to: "/approvals", label: "Approvals", icon: ClipboardCheck, match: ["/approvals"] },
  { to: "/settings", label: "Settings", icon: Settings, match: ["/settings"] },
] as const;

export function visibleMoreItems(server: ServerInfo | null, hasCompanies: boolean) {
  if (!hasCompanies) return MORE_ITEMS.filter((item) => item.to === "/settings");
  return MORE_ITEMS.filter((item) =>
    (item.to !== "/routines" || hasRoutines(server)) &&
    (item.to !== "/media" || hasMediaLibrary(server)),
  );
}

export function isMorePath(pathname: string): boolean {
  return MORE_ITEMS.some((item) => item.match.some((m) => pathname === m || pathname.startsWith(`${m}/`)));
}

/**
 * The More menu: the screens that are not in the main four. `variant` picks the trigger's look
 * (a sidebar item, or a tab of the phone's bottom bar). `setupLeft` adds the setup steps on the
 * phone, where the sidebar's foot is not shown; on the phone the computer switcher also sits here
 * so the top agent strip stays untouched.
 */
export function MoreMenu({
  variant,
  hasCompanies = true,
  setupLeft = 0,
  onOpenSetup,
  onAddComputer,
}: {
  variant: "side" | "tab";
  hasCompanies?: boolean;
  setupLeft?: number;
  onOpenSetup?: () => void;
  onAddComputer?: () => void;
}) {
  const { pathname } = useLocation();
  const navigate = useNavigate();
  const { hosted, connection, localConnection, remotes, activeRemoteId, selectComputer } = useApi();
  const inboxOn = hasInbox(connection.server);
  const assistantsOn = hasAssistants(connection.server);
  const standaloneChatOn = hasStandaloneChat(connection.server);
  const { confirmLeave } = useUnsavedGuard();
  const skillsCurrent = /^\/skills(?:\/|$)/.test(pathname);
  const memoryInMore = hasCompanies && variant === "tab" && inboxOn;
  const teamInMore = hasCompanies && variant === "tab" && assistantsOn;
  const assistantsInMore = hasCompanies && variant === "tab" && assistantsOn && standaloneChatOn;
  const current =
    (isMorePath(pathname) && (variant === "tab" || !/^\/(projects|budgets)(\/|$)/.test(pathname))) ||
    (assistantsInMore && (pathname === "/assistants" || pathname.startsWith("/assistants/"))) ||
    (variant === "tab" && skillsCurrent) ||
    (memoryInMore && (pathname === "/memory" || pathname.startsWith("/memory/"))) ||
    (teamInMore && (pathname === "/agents" || pathname.startsWith("/agents/")));

  const showPhoneComputers =
    variant === "tab" &&
    !hosted &&
    hasRemotes(localConnection.server) &&
    (remotes.length > 0 || activeRemoteId !== null);

  function switchComputer(nextId: RemoteId | null) {
    if (nextId === activeRemoteId) return;
    confirmLeave(() => {
      selectComputer(nextId);
      const listRoute = listRouteForDetailPath(pathname);
      if (listRoute) {
        void navigate(listRoute);
      }
    });
  }

  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <button
          type="button"
          className={variant === "side" ? "nav-item" : "tab"}
          data-current={current ? "true" : undefined}
        >
          <Ellipsis className="icon" aria-hidden="true" />
          More
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          className="menu"
          side={variant === "side" ? "right" : "top"}
          align="end"
          sideOffset={8}
          collisionPadding={8}
        >
          {assistantsInMore ? (
            <DropdownMenu.Item asChild>
              <Link
                to="/assistants"
                className="menu-item"
                data-current={
                  pathname === "/assistants" || pathname.startsWith("/assistants/")
                    ? "true"
                    : undefined
                }
                aria-current={
                  pathname === "/assistants" || pathname.startsWith("/assistants/")
                    ? "page"
                    : undefined
                }
              >
                <MessageSquare className="icon" aria-hidden="true" />
                Assistants
              </Link>
            </DropdownMenu.Item>
          ) : null}
          {teamInMore ? (
            <DropdownMenu.Item asChild>
              <Link
                to="/agents"
                className="menu-item"
                data-current={pathname === "/agents" || pathname.startsWith("/agents/") ? "true" : undefined}
                aria-current={pathname === "/agents" || pathname.startsWith("/agents/") ? "page" : undefined}
              >
                <Users className="icon" aria-hidden="true" />
                Team
              </Link>
            </DropdownMenu.Item>
          ) : null}
          {variant === "tab" && hasPersonalSkills(connection.server) && (
            <DropdownMenu.Item asChild>
              <Link
                to="/skills"
                className="menu-item"
                data-current={skillsCurrent ? "true" : undefined}
                aria-current={skillsCurrent ? "page" : undefined}
              >
                <BookMarked className="icon" aria-hidden="true" />
                Skills
              </Link>
            </DropdownMenu.Item>
          )}
          {memoryInMore ? (
            <DropdownMenu.Item asChild>
              <Link
                to="/memory"
                className="menu-item"
                data-current={pathname === "/memory" || pathname.startsWith("/memory/") ? "true" : undefined}
                aria-current={pathname === "/memory" || pathname.startsWith("/memory/") ? "page" : undefined}
              >
                <BookOpen className="icon" aria-hidden="true" />
                Memory
              </Link>
            </DropdownMenu.Item>
          ) : null}
          {!hasCompanies ? (
            <DropdownMenu.Item asChild>
              <Link
                to="/"
                className="menu-item"
                data-current={pathname === "/" ? "true" : undefined}
                aria-current={pathname === "/" ? "page" : undefined}
              >
                <Plus className="icon" aria-hidden="true" />
                Create company
              </Link>
            </DropdownMenu.Item>
          ) : null}
          {visibleMoreItems(connection.server, hasCompanies).map(({ to, label, icon: Icon, match }) => {
            const here = match.some((m) => pathname === m || pathname.startsWith(`${m}/`));
            return (
              <DropdownMenu.Item key={to} asChild>
                <Link
                  to={to}
                  className="menu-item"
                  data-current={here ? "true" : undefined}
                  aria-current={here ? "page" : undefined}
                >
                  <Icon className="icon" aria-hidden="true" />
                  {label}
                </Link>
              </DropdownMenu.Item>
            );
          })}
          {variant === "tab" && setupLeft > 0 && onOpenSetup ? (
            <DropdownMenu.Item className="menu-item" onSelect={onOpenSetup}>
              <ListChecks className="icon" aria-hidden="true" />
              {setupLeft} setup {setupLeft === 1 ? "step" : "steps"} left
            </DropdownMenu.Item>
          ) : null}
          {showPhoneComputers ? (
            <>
              <DropdownMenu.Separator className="menu-sep" />
              <DropdownMenu.Label className="menu-label">Computer</DropdownMenu.Label>
              <DropdownMenu.Item
                className="menu-item"
                data-current={activeRemoteId === null ? "true" : undefined}
                onSelect={() => switchComputer(null)}
              >
                <Monitor className="icon" aria-hidden="true" />
                <span className="computer-menu-label">This computer</span>
                {activeRemoteId === null ? (
                  <Check className="menu-check" aria-hidden="true" />
                ) : null}
              </DropdownMenu.Item>
              {remotes.map((remote) => {
                const selected = remote.id === activeRemoteId;
                return (
                  <DropdownMenu.Item
                    key={remote.id}
                    className="menu-item"
                    data-current={selected ? "true" : undefined}
                    onSelect={() => switchComputer(remote.id)}
                  >
                    <Monitor className="icon" aria-hidden="true" />
                    <span className="computer-menu-label">{remote.name}</span>
                    {selected ? (
                      <Check className="menu-check" aria-hidden="true" />
                    ) : null}
                  </DropdownMenu.Item>
                );
              })}
              {onAddComputer ? (
                <DropdownMenu.Item className="menu-item" onSelect={onAddComputer}>
                  <Plus className="icon" aria-hidden="true" />
                  Add a computer…
                </DropdownMenu.Item>
              ) : null}
            </>
          ) : null}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}
