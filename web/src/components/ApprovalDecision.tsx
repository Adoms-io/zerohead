import { useEffect, useState } from "react";
import { CheckCircle2, XCircle } from "lucide-react";
import { useDecideApproval } from "../api/hooks";
import type { Approval, ApprovalDecision as Decision, CompanyId } from "../api/types";
import { describeDecideError } from "../lib/approvals";
import { useUnsavedGuard } from "./UnsavedGuard";
import { Button, Card, Field, InlineAlert, Textarea } from "./ui";

const MAX_REASON = 2000;

/**
 * The owner's decision on a pending approval: an optional reason, then Approve or Reject, then a
 * confirmation. Nothing is sent before the confirmation. `initialChoice` opens it at the
 * confirmation (Home's Approve), where Back returns to the two choices.
 */
export function ApprovalDecision({
  companyId,
  approval,
  agentName,
  initialChoice = null,
  onDecided,
  onStale,
}: {
  companyId: CompanyId;
  approval: Approval;
  agentName: string;
  initialChoice?: Decision | null;
  /** The decision was saved; the message says what happens next. */
  onDecided: (message: string) => void;
  /** The approval was decided elsewhere or no longer exists: this form is out of date. */
  onStale: (message: string) => void;
}) {
  const { setUnsavedGuard } = useUnsavedGuard();
  const decide = useDecideApproval();
  const [reason, setReason] = useState("");
  const [choice, setChoice] = useState<Decision | null>(initialChoice);
  const [error, setError] = useState<string | null>(null);

  // Text typed as a reason is unsaved until the decision is made.
  useEffect(() => {
    setUnsavedGuard(reason.trim().length > 0);
    return () => setUnsavedGuard(false);
  }, [reason, setUnsavedGuard]);

  async function submit() {
    if (!choice) return;
    setError(null);
    const trimmed = reason.trim();
    try {
      await decide.mutateAsync({
        company_id: companyId,
        approval_id: approval.id,
        decision: choice,
        ...(trimmed ? { reason: trimmed } : {}),
      });
      setReason("");
      setChoice(null);
      onDecided(
        `${choice === "approved" ? "Approved" : "Rejected"}. ${agentName} will run again once${
          trimmed ? ", and is shown your reason" : ""
        }.`,
      );
    } catch (err) {
      const described = describeDecideError(err);
      if (described.stale) {
        setChoice(null);
        setReason("");
        onStale(described.message);
      } else {
        setError(described.message);
      }
    }
  }

  return (
    <Card className="space-y-3 p-4">
      <h2 className="text-sm font-semibold text-[var(--text)]">Your decision</h2>
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}
      <Field
        label="Reason (optional)"
        htmlFor="approval-reason"
        hint={`${agentName} is shown this the next time it runs.`}
      >
        <Textarea
          id="approval-reason"
          rows={3}
          maxLength={MAX_REASON}
          value={reason}
          onChange={(e) => setReason(e.target.value)}
          disabled={decide.isPending}
        />
      </Field>

      {choice === null ? (
        <div className="grid grid-cols-2 gap-2">
          <Button variant="primary" onClick={() => setChoice("approved")}>
            <CheckCircle2 className="h-4 w-4" aria-hidden="true" />
            Approve
          </Button>
          <Button variant="danger" onClick={() => setChoice("rejected")}>
            <XCircle className="h-4 w-4" aria-hidden="true" />
            Reject
          </Button>
        </div>
      ) : (
        <div
          role="group"
          aria-label="Confirm your decision"
          className="space-y-2.5 rounded-lg border border-[var(--border-strong)] bg-[var(--surface-subtle)] p-3"
        >
          <p className="text-sm text-[var(--text)]">
            {choice === "approved" ? "Approve" : "Reject"} this request? {agentName} will be
            woken once and told your decision.
          </p>
          <div className="grid grid-cols-2 gap-2">
            <Button variant="ghost" disabled={decide.isPending} onClick={() => setChoice(null)}>
              Back
            </Button>
            <Button
              variant={choice === "approved" ? "primary" : "danger"}
              disabled={decide.isPending}
              onClick={() => void submit()}
            >
              {decide.isPending
                ? "Saving…"
                : choice === "approved"
                  ? "Confirm approval"
                  : "Confirm rejection"}
            </Button>
          </div>
        </div>
      )}
    </Card>
  );
}
