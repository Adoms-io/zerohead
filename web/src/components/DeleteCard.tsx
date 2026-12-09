import { UserMinus } from "lucide-react";
import type { DeleteRequest } from "../api/types";
import { Card } from "./ui";

/**
 * What an approval of kind `delete_agent` asks (`plan/23`): which agent, its role, who asks and
 * why, as plain text. Approving archives it if it is not archived yet and deletes it for good.
 */
export function DeleteCard({ request, askedBy, why }: { request: DeleteRequest; askedBy: string; why: string }) {
  const facts = [
    { label: "Agent", value: request.name },
    { label: "Role", value: request.title },
    { label: "Asked by", value: askedBy },
    { label: "Why", value: why.trim() || "No reason given." },
  ];
  return (
    <div data-testid="delete-request">
      <Card className="space-y-3 p-4">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <UserMinus className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          {askedBy} asks to delete an agent for good
        </h2>
        <dl className="grid grid-cols-1 gap-3 text-sm sm:grid-cols-2">
          {facts.map((fact) => (
            <div key={fact.label} className={fact.label === "Why" ? "sm:col-span-2" : undefined}>
              <dt className="text-xs text-[var(--text-muted)]">{fact.label}</dt>
              <dd className="mt-0.5 break-words whitespace-pre-wrap text-[var(--text)]">{fact.value}</dd>
            </div>
          ))}
        </dl>
        <p className="text-xs text-[var(--text-muted)]">
          Approving deletes {request.name} for good: its settings, instructions and own memory go,
          and it cannot be restored. Its past runs and costs keep its name.
        </p>
      </Card>
    </div>
  );
}
