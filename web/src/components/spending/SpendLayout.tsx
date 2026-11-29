import { Coins, Gauge, Wallet } from "lucide-react";
import { NavLink, Outlet } from "react-router";

const TABS = [
  { to: "/budgets", label: "Budgets", icon: Wallet, end: true },
  { to: "/budgets/costs", label: "Costs", icon: Coins, end: true },
  { to: "/usage", label: "Usage", icon: Gauge, end: true },
];

/** Tabs shared by the spending screens: budgets, costs and subscription usage. */
export function SpendLayout() {
  return (
    <div className="space-y-4">
      <nav
        aria-label="Spending sections"
        className="flex items-center gap-1 rounded-xl border border-[var(--border)] bg-[var(--surface)] p-1"
      >
        {TABS.map(({ to, label, icon: Icon, end }) => (
          <NavLink
            key={to}
            to={to}
            end={end}
            className={({ isActive }) =>
              `flex min-h-11 flex-1 items-center justify-center gap-1.5 rounded-lg px-2 py-2 text-sm font-medium whitespace-nowrap transition-colors ${
                isActive
                  ? "bg-[var(--accent-soft)] text-[var(--accent-text)]"
                  : "text-[var(--text-secondary)] hover:bg-[var(--surface-hover)] hover:text-[var(--text)]"
              }`
            }
          >
            <Icon className="hidden h-4 w-4 shrink-0 sm:block" aria-hidden="true" />
            <span>{label}</span>
          </NavLink>
        ))}
      </nav>
      <Outlet />
    </div>
  );
}
