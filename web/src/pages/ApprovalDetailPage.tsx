import { useEffect, useState } from "react";
import { Link, useParams } from "react-router";
import {
  ArrowLeft,
  Bot,
  CheckCircle2,
  CheckSquare,
  FileText,
  Play,
  XCircle,
} from "lucide-react";
import {
  useAgent,
  useApproval,
  useDecideApproval,
  useMemoryPages,
  useTask,
} from "../api/hooks";
import { useApi } from "../api/provider";
import type { Actor, ApprovalDecision } from "../api/types";
import { useUnsavedGuard } from "../components/UnsavedGuard";
import { ExternalActionCard } from "../components/connectors/ExternalActionCard";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import {
  Button,
  Card,
  ErrorState,
  Field,
  InlineAlert,
  LoadingState,
  OfflineState,
  Textarea,
} from "../components/ui";
import { describeDecideError, findApprovalDecisionPath } from "../lib/approvals";
import { formatErrorMessage } from "../lib/errors";
import { formatActor, formatTimestamp } from "../lib/format";
import { memoryPageHref } from "../lib/memory";

const MAX_REASON = 2000;

export function ApprovalDetailPage() {
  const { approvalId } = useParams<{ approvalId: string }>();
  const { activeCompanyId } = useApi();
  // Keying by company + approval resets any armed confirmation, reason draft, error or banner
  // immediately when navigating directly from one approval to another or switching companies.
  return (
    <ApprovalDetailView
      key={`${activeCompanyId ?? ""}:${approvalId ?? ""}`}
      approvalId={approvalId}
    />
  );
}

function ApprovalDetailView({ approvalId }: { approvalId: string | undefined }) {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const { setUnsavedGuard } = useUnsavedGuard();

  const approvalQuery = useApproval(activeCompanyId, approvalId ?? null);
  const approval = approvalQuery.data;
  const agentQuery = useAgent(activeCompanyId, approval?.agent_id ?? null);
  const taskQuery = useTask(activeCompanyId, approval?.task_id ?? null);
  const memoryQuery = useMemoryPages(activeCompanyId);
  const decide = useDecideApproval();

  const [reason, setReason] = useState("");
  const [choice, setChoice] = useState<ApprovalDecision | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [confirmation, setConfirmation] = useState<string | null>(null);

  const isPending = approval?.status === "pending";

  // Text typed as a reason is unsaved until the decision is made.
  useEffect(() => {
    setUnsavedGuard(isPending === true && reason.trim().length > 0);
    return () => setUnsavedGuard(false);
  }, [isPending, reason, setUnsavedGuard]);

  const back = (
    <Link
      to="/approvals"
      className="inline-flex min-h-11 items-center gap-1.5 text-sm font-medium text-[var(--text-muted)] hover:text-[var(--text)]"
    >
      <ArrowLeft className="h-4 w-4" aria-hidden="true" />
      Approvals
    </Link>
  );

  if (approvalQuery.isLoading) return <LoadingState label="Loading approval…" />;

  if (!approval && !approvalQuery.isError && connection.state !== "connected") {
    return (
      <div className="space-y-4">
        {back}
        <OfflineState resource="this approval" onReconnect={reconnectNow} />
      </div>
    );
  }

  if (approvalQuery.isError || !approval || !activeCompanyId) {
    return (
      <div className="space-y-4">
        {back}
        <ErrorState
          title="Could not load approval"
          message={formatErrorMessage(
            approvalQuery.error,
            "This approval may not exist.",
          )}
          onRetry={() => void approvalQuery.refetch()}
        />
      </div>
    );
  }

  const companyId = activeCompanyId;
  const agentName = agentQuery.data?.name ?? `Agent ${approval.agent_id.slice(0, 8)}`;
  const task = taskQuery.data;
  const decisionPath = findApprovalDecisionPath(
    approval.id,
    (memoryQuery.data ?? []).map((p) => p.path),
  );

  async function submit() {
    if (!choice) return;
    setError(null);
    const trimmed = reason.trim();
    try {
      await decide.mutateAsync({
        company_id: companyId,
        approval_id: approval!.id,
        decision: choice,
        ...(trimmed ? { reason: trimmed } : {}),
      });
      setConfirmation(
        choice === "approved"
          ? `Approved. ${agentName} will run again once${trimmed ? ", and is shown your reason" : ""}.`
          : `Rejected. ${agentName} will run again once${trimmed ? ", and is shown your reason" : ""}.`,
      );
      setReason("");
      setChoice(null);
    } catch (err) {
      const described = describeDecideError(err);
      setError(described.message);
      if (described.stale) {
        setChoice(null);
        setReason("");
      }
    }
  }

  return (
    <div className="space-y-4">
      {back}

      {confirmation ? (
        <InlineAlert tone="success" className="text-sm">
          {confirmation}
        </InlineAlert>
      ) : null}
      {error ? <InlineAlert className="text-sm">{error}</InlineAlert> : null}

      <Card className="space-y-3 p-4">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          <span className="rounded bg-[var(--surface-subtle)] px-1.5 py-0.5 font-medium text-[var(--text-secondary)] break-all">
            {approval.kind}
          </span>
          {approval.status === "pending" ? (
            <span className="rounded bg-[var(--warning-soft)] px-1.5 py-0.5 font-semibold text-[var(--warning)]">
              Waiting for you
            </span>
          ) : approval.status === "approved" ? (
            <span className="inline-flex items-center gap-1 font-semibold text-[var(--success)]">
              <CheckCircle2 className="h-3.5 w-3.5" aria-hidden="true" />
              Approved
            </span>
          ) : (
            <span className="inline-flex items-center gap-1 font-semibold text-[var(--danger)]">
              <XCircle className="h-3.5 w-3.5" aria-hidden="true" />
              Rejected
            </span>
          )}
        </div>

        <h1 className="text-lg font-semibold break-words text-[var(--text)]">
          {approval.title}
        </h1>

        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-sm">
          <Link
            to={`/agents/${approval.agent_id}`}
            className="inline-flex min-h-11 items-center gap-1.5 font-medium text-[var(--text)] hover:text-[var(--accent-text)] sm:min-h-0"
          >
            <Bot className="h-4 w-4 text-[var(--accent)]" aria-hidden="true" />
            {agentName}
          </Link>
          {approval.task_id ? (
            <Link
              to={`/tasks/${approval.task_id}`}
              className="inline-flex min-h-11 min-w-0 items-center gap-1.5 text-[var(--accent-text)] hover:underline sm:min-h-0"
            >
              <CheckSquare className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span className="break-words">
                {task ? `#${task.number} ${task.title}` : `Task ${approval.task_id.slice(0, 8)}`}
              </span>
            </Link>
          ) : null}
          <Link
            to={`/runs/${approval.run_id}`}
            className="inline-flex min-h-11 items-center gap-1.5 text-[var(--accent-text)] hover:underline sm:min-h-0"
          >
            <Play className="h-4 w-4 shrink-0" aria-hidden="true" />
            The run that asked
          </Link>
        </div>

        <p className="text-xs text-[var(--text-muted)] tabular-nums">
          Asked {formatTimestamp(approval.created_at)}
        </p>

        {approval.external ? null : (
          <div className="border-t border-[var(--border)] pt-3">
            <h2 className="mb-1 text-xs font-semibold tracking-wide text-[var(--text-muted)] uppercase">
              Details written by the agent
            </h2>
            {approval.details.trim() ? (
              <SafeMarkdown content={approval.details} />
            ) : (
              <p className="text-sm text-[var(--text-muted)]">The agent gave no details.</p>
            )}
          </div>
        )}
      </Card>

      {approval.external ? <ExternalActionCard approval={approval} /> : null}

      {approval.status === "pending" ? (
        <Card className="space-y-3 p-4">
          <h2 className="text-sm font-semibold text-[var(--text)]">Your decision</h2>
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
                {choice === "approved" ? "Approve" : "Reject"} this request? {agentName}{" "}
                will be woken once and told your decision.
              </p>
              <div className="grid grid-cols-2 gap-2">
                <Button
                  variant="ghost"
                  disabled={decide.isPending}
                  onClick={() => setChoice(null)}
                >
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
      ) : (
        <Card className="space-y-2 p-4 text-sm">
          <h2 className="text-sm font-semibold text-[var(--text)]">The decision</h2>
          <dl className="grid grid-cols-1 gap-2 sm:grid-cols-3">
            <div>
              <dt className="text-xs text-[var(--text-muted)]">Decided by</dt>
              <dd className="mt-0.5 font-medium text-[var(--text)]">
                {formatActor((approval.decided_by ?? "system") as Actor, new Map())}
              </dd>
            </div>
            <div>
              <dt className="text-xs text-[var(--text-muted)]">When</dt>
              <dd className="mt-0.5 text-[var(--text)] tabular-nums">
                {formatTimestamp(approval.decided_at)}
              </dd>
            </div>
            <div>
              <dt className="text-xs text-[var(--text-muted)]">Reason</dt>
              <dd className="mt-0.5 break-words text-[var(--text)]">
                {approval.reason ? approval.reason : "No reason given."}
              </dd>
            </div>
          </dl>
          {decisionPath ? (
            <Link
              to={memoryPageHref(decisionPath)}
              className="inline-flex min-h-11 items-center gap-1.5 text-sm font-medium text-[var(--accent-text)] underline underline-offset-2 sm:min-h-0"
            >
              <FileText className="h-4 w-4" aria-hidden="true" />
              Decision page in company memory
            </Link>
          ) : null}
        </Card>
      )}
    </div>
  );
}
