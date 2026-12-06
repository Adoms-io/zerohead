import { useCallback, useEffect, useState } from "react";
import { CheckCircle2, Circle } from "lucide-react";
import { Link } from "react-router";
import { useAgents, useMemoryPages, useTasks } from "../api/hooks";
import { useApi } from "../api/provider";
import { readStorage, writeStorage } from "../api/storage";
import type { CompanyId } from "../api/types";
import { setupSteps, type SetupStep } from "../lib/agentsState";
import { browserPushEnv, readPushState, type PushBrowser } from "../lib/push";
import { Sheet } from "./Sheet";

/** The owner said "not now" to notifications, in this browser. */
export const NOTIFICATIONS_DISMISSED_KEY = "zerohead.setup.notifications_dismissed";

/**
 * The setup steps of the selected company, or null until what they depend on is known.
 * Notifications are checked in this browser, again whenever the window gets focus,
 * and omitted when viewing a remote computer where notifications are off.
 */
export function useSetupSteps(companyId: CompanyId | null, browser?: PushBrowser) {
  const { isRemote } = useApi();
  const agents = useAgents(companyId);
  const tasks = useTasks(companyId);
  const pages = useMemoryPages(companyId);
  const [pushOn, setPushOn] = useState<boolean | null>(null);
  const [dismissed, setDismissed] = useState(() => readStorage(NOTIFICATIONS_DISMISSED_KEY) === "1");

  const check = useCallback(async () => {
    if (isRemote) return;
    try {
      const state = await readPushState(browser ?? browserPushEnv());
      setPushOn(state.kind === "on");
    } catch {
      setPushOn(false);
    }
  }, [browser, isRemote]);

  useEffect(() => {
    if (isRemote) return;
    void check();
    const onFocus = () => void check();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [check, isRemote]);

  const dismissNotifications = useCallback(() => {
    writeStorage(NOTIFICATIONS_DISMISSED_KEY, "1");
    setDismissed(true);
  }, []);

  const known =
    agents.data !== undefined &&
    tasks.data !== undefined &&
    pages.data !== undefined &&
    (isRemote || pushOn !== null);
  const steps: SetupStep[] | null = known
    ? setupSteps({
        agents: agents.data!.length,
        tasks: tasks.data!.length,
        memoryPages: pages.data!.length,
        notificationsDone: pushOn === true || dismissed,
        includeNotifications: !isRemote,
      })
    : null;
  return { steps, left: steps ? steps.filter((s) => !s.done).length : 0, dismissNotifications, recheck: check };
}

export function SetupSheet({
  open,
  onOpenChange,
  steps,
  onDismissNotifications,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  steps: SetupStep[];
  onDismissNotifications: () => void;
}) {
  return (
    <Sheet
      open={open}
      onOpenChange={onOpenChange}
      title="Setup"
      description={
        steps.length === 3
          ? "Three first steps. Each is done once it exists."
          : "Four first steps. Each is done once it exists."
      }
    >
      <ul className="divide-y divide-[var(--border)]">
        {steps.map((step) => (
          <li key={step.key} className="flex min-h-12 flex-wrap items-center gap-3 py-2 text-sm">
            {step.done ? (
              <CheckCircle2 className="h-4 w-4 shrink-0 text-[var(--text-secondary)]" aria-hidden="true" />
            ) : (
              <Circle className="h-4 w-4 shrink-0 text-[var(--text-muted)]" aria-hidden="true" />
            )}
            <span className={`min-w-0 flex-1 ${step.done ? "text-[var(--text-muted)]" : "text-[var(--text)]"}`}>
              {step.label}
              <span className="sr-only">{step.done ? ", done" : ", not done yet"}</span>
            </span>
            {step.done ? (
              <span className="text-xs text-[var(--text-muted)]">Done</span>
            ) : (
              <span className="flex items-center gap-1">
                {step.key === "notifications" ? (
                  <button
                    type="button"
                    onClick={onDismissNotifications}
                    className="btn btn-plain"
                  >
                    Not now
                  </button>
                ) : null}
                <Link
                  to={step.to}
                  state={step.key === "agent" ? { openNewAgent: true } : undefined}
                  className="btn"
                  onClick={() => onOpenChange(false)}
                >
                  {step.key === "notifications" ? "Open Settings" : "Go"}
                </Link>
              </span>
            )}
          </li>
        ))}
      </ul>
    </Sheet>
  );
}
