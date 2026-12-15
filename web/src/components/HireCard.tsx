import { UserPlus } from "lucide-react";
import { Link } from "react-router";
import type { HireRequest, Project } from "../api/types";
import { hireFacts } from "../lib/hiring";
import { Card } from "./ui";

/**
 * What an approval of kind `hire_agent` asks (`plan/21`): who the new agent is, the tool it runs
 * on, why, and its first instructions, all as plain text. Approving makes it paused, reporting to
 * the agent that asked; once made it links to its page.
 */
export function HireCard({
  hire,
  askedBy,
  projects,
}: {
  hire: HireRequest;
  askedBy: string;
  /** The company's projects (API level 50): the names of the ones a hire attaches. */
  projects?: Project[];
}) {
  return (
    <div data-testid="hire-request">
      <Card className="space-y-3 p-4">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <UserPlus className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          {askedBy} asks to hire an agent
        </h2>
        <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2">
          {hireFacts(hire, projects).map((fact) => (
            <div key={fact.label} className={fact.label === "Why" ? "sm:col-span-2" : undefined}>
              <dt className="text-xs text-[var(--text-muted)]">{fact.label}</dt>
              <dd className="mt-0.5 break-words whitespace-pre-wrap text-[var(--text)]">{fact.value}</dd>
            </div>
          ))}
        </dl>
        <div>
          <h3 className="mb-1 text-xs text-[var(--text-muted)]">First instructions, as {askedBy} wrote them</h3>
          <p className="max-h-60 overflow-auto rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-2.5 text-sm break-words whitespace-pre-wrap text-[var(--text)]">
            {hire.instructions}
          </p>
        </div>
        {hire.agent_id ? (
          <Link
            to={`/agents/${hire.agent_id}`}
            className="inline-flex min-h-11 items-center text-sm underline underline-offset-2 sm:min-h-0"
          >
            Open {hire.name}
          </Link>
        ) : (
          <p className="text-xs text-[var(--text-muted)]">
            {hire.team_id
              ? `Approving makes ${hire.name} paused, in ${hire.team_name ?? hire.team_id}. Its introduction starts when you resume it.`
              : `Approving makes ${hire.name} paused, reporting to ${askedBy}. Its introduction starts when you resume it.`}
          </p>
        )}
      </Card>
    </div>
  );
}
