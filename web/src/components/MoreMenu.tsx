import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import {
  Activity,
  ClipboardCheck,
  Ellipsis,
  FolderGit2,
  ListChecks,
  Play,
  Plug,
  Settings,
  Wallet,
} from "lucide-react";
import { Link, useLocation } from "react-router";

/** What More holds (plan/07 §3), in this order. */
export const MORE_ITEMS = [
  { to: "/runs", label: "Runs", icon: Play, match: ["/runs"] },
  { to: "/projects", label: "Projects", icon: FolderGit2, match: ["/projects"] },
  { to: "/budgets", label: "Spending", icon: Wallet, match: ["/budgets", "/usage"] },
  { to: "/connectors", label: "Connectors", icon: Plug, match: ["/connectors"] },
  { to: "/activity", label: "Activity", icon: Activity, match: ["/activity"] },
  { to: "/approvals", label: "Approvals", icon: ClipboardCheck, match: ["/approvals"] },
  { to: "/settings", label: "Settings", icon: Settings, match: ["/settings"] },
] as const;

export function isMorePath(pathname: string): boolean {
  return MORE_ITEMS.some((item) => item.match.some((m) => pathname === m || pathname.startsWith(`${m}/`)));
}

/**
 * The More menu: the screens that are not in the main four. `variant` picks the trigger's look
 * (a sidebar item, or a tab of the phone's bottom bar). `setupLeft` adds the setup steps on the
 * phone, where the sidebar's foot is not shown.
 */
export function MoreMenu({
  variant,
  setupLeft = 0,
  onOpenSetup,
}: {
  variant: "side" | "tab";
  setupLeft?: number;
  onOpenSetup?: () => void;
}) {
  const { pathname } = useLocation();
  const current = isMorePath(pathname);
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <button
          type="button"
          className={variant === "side" ? "nav-item" : "tab"}
          data-current={current ? "true" : undefined}
        >
          {variant === "side" ? <Ellipsis className="icon" aria-hidden="true" /> : null}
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
          {MORE_ITEMS.map(({ to, label, icon: Icon, match }) => {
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
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}
