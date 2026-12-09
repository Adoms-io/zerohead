import { useMemo, useState } from "react";
import { Link } from "react-router";
import { Bot, Check, Code, Eye, Inbox, X } from "lucide-react";
import {
  useKnownAgents,
  useApproveMemoryProposal,
  useMemoryPages,
  useMemoryProposals,
  useRejectMemoryProposal,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { isApiError, type Agent, type AgentId, type MemoryProposal } from "../api/types";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import {
  Button,
  Card,
  EmptyState,
  ErrorState,
  InlineAlert,
  LoadingState,
  OfflineState,
  PageHeader,
} from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime, formatTimestamp } from "../lib/format";
import { formatProposalAuthor } from "../lib/memory";
import { memoryName, scopeParams, useMemoryScope } from "../lib/memoryScope";
import { useMemoryPathWords } from "../lib/useMemoryPathWords";

const STALE_PROPOSAL_MESSAGE =
  "This page changed after the proposal was made. Reject it and let the agent propose again.";

function ProposalCard({
  proposal,
  agentsById,
  pageExists,
  busyAction,
  error,
  onApprove,
  onReject,
}: {
  proposal: MemoryProposal;
  agentsById: Map<AgentId, Agent>;
  pageExists: boolean;
  busyAction: "approve" | "reject" | null;
  error: string | null;
  onApprove: () => void;
  onReject: () => void;
}) {
  const pathWords = useMemoryPathWords();
  const [viewMode, setViewMode] = useState<"rendered" | "raw">("rendered");
  const { readOnly } = useMemoryScope();
  const authorLabel = formatProposalAuthor(proposal.author, agentsById);
  const busy = busyAction !== null;

  return (
    <Card className="space-y-3 p-4">
      <div className="flex flex-col gap-2 sm:flex-row sm:items-start sm:justify-between">
        <div className="min-w-0 space-y-1">
          <div className="flex flex-wrap items-center gap-2 text-xs">
            <span className="inline-flex items-center gap-1 font-semibold text-[var(--text)]">
              <Bot className="h-3.5 w-3.5 text-[var(--accent)]" aria-hidden="true" />
              {authorLabel}
            </span>
            <span className="rounded-md border border-[var(--warning)]/35 bg-[var(--warning-soft)] px-1.5 py-0.5 font-medium text-[var(--warning)]">
              {pageExists ? "Update" : "New page"}
            </span>
            <time
              dateTime={new Date(proposal.created_at).toISOString()}
              title={formatTimestamp(proposal.created_at)}
              className="text-[var(--text-muted)] tabular-nums"
            >
              {formatRelativeTime(proposal.created_at)}
            </time>
          </div>

          <p className="font-mono text-xs text-[var(--text-secondary)] break-all">
            {pathWords(proposal.path)}
          </p>

          <p className="text-sm font-medium text-[var(--text)] break-words">
            {proposal.message}
          </p>
        </div>

        <div
          role="group"
          aria-label={`Content view for ${proposal.path}`}
          className="inline-flex self-start rounded-lg border border-[var(--border)] bg-[var(--surface-subtle)] p-0.5"
        >
          <button
            type="button"
            aria-pressed={viewMode === "rendered"}
            onClick={() => setViewMode("rendered")}
            className={`inline-flex min-h-11 sm:min-h-9 items-center gap-1 rounded-md px-2.5 text-xs font-medium cursor-pointer ${
              viewMode === "rendered"
                ? "bg-[var(--surface)] text-[var(--text)] shadow-xs"
                : "text-[var(--text-secondary)] hover:text-[var(--text)]"
            }`}
          >
            <Eye className="h-3.5 w-3.5" aria-hidden="true" />
            Rendered
          </button>
          <button
            type="button"
            aria-pressed={viewMode === "raw"}
            onClick={() => setViewMode("raw")}
            className={`inline-flex min-h-11 sm:min-h-9 items-center gap-1 rounded-md px-2.5 text-xs font-medium cursor-pointer ${
              viewMode === "raw"
                ? "bg-[var(--surface)] text-[var(--text)] shadow-xs"
                : "text-[var(--text-secondary)] hover:text-[var(--text)]"
            }`}
          >
            <Code className="h-3.5 w-3.5" aria-hidden="true" />
            Raw
          </button>
        </div>
      </div>

      <div className="rounded-lg border border-[var(--border)] bg-[var(--bg)] p-3.5">
        {viewMode === "rendered" ? (
          <SafeMarkdown content={proposal.content} />
        ) : (
          <pre className="overflow-x-auto font-mono text-xs leading-relaxed text-[var(--text)] whitespace-pre-wrap break-words">
            {proposal.content}
          </pre>
        )}
      </div>

      {error ? <InlineAlert>{error}</InlineAlert> : null}

      {readOnly ? null : (
      <div className="flex flex-wrap justify-end gap-2 pt-1">
        <Button
          size="sm"
          variant="danger"
          disabled={busy}
          onClick={onReject}
        >
          <X className="h-4 w-4" aria-hidden="true" />
          {busyAction === "reject" ? "Rejecting…" : "Reject"}
        </Button>
        <Button
          size="sm"
          variant="primary"
          disabled={busy}
          onClick={onApprove}
        >
          <Check className="h-4 w-4" aria-hidden="true" />
          {busyAction === "approve" ? "Approving…" : "Approve"}
        </Button>
      </div>
      )}
    </Card>
  );
}

export function MemoryProposalsPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const scope = useMemoryScope();
  const proposalsQuery = useMemoryProposals(activeCompanyId, scope.agentId);
  const pagesQuery = useMemoryPages(activeCompanyId, undefined, scope.agentId);
  const agentsQuery = useKnownAgents(activeCompanyId);
  const approveProposal = useApproveMemoryProposal();
  const rejectProposal = useRejectMemoryProposal();

  const [busyById, setBusyById] = useState<Record<string, "approve" | "reject">>({});
  const [errorById, setErrorById] = useState<Record<string, string>>({});
  const [notice, setNotice] = useState<string | null>(null);

  const agentsById = useMemo(
    () => new Map((agentsQuery.data ?? []).map((a) => [a.id, a])),
    [agentsQuery.data],
  );
  const existingPaths = useMemo(
    () => new Set((pagesQuery.data ?? []).map((p) => p.path)),
    [pagesQuery.data],
  );

  // Show newest proposals first
  const proposals = useMemo(
    () =>
      (proposalsQuery.data ?? [])
        .slice()
        .sort((a, b) => b.created_at - a.created_at),
    [proposalsQuery.data],
  );

  const isOfflineUnloaded =
    proposalsQuery.data === undefined &&
    !proposalsQuery.isError &&
    connection.state !== "connected";

  async function handleApprove(proposal: MemoryProposal) {
    if (!activeCompanyId) return;
    setNotice(null);
    setErrorById((prev) => {
      const next = { ...prev };
      delete next[proposal.id];
      return next;
    });
    setBusyById((prev) => ({ ...prev, [proposal.id]: "approve" }));
    try {
      await approveProposal.mutateAsync({
        company_id: activeCompanyId,
        ...scopeParams(scope.agentId),
        proposal_id: proposal.id,
      });
      setNotice(`Approved proposal for ${proposal.path}.`);
    } catch (err) {
      setErrorById((prev) => ({
        ...prev,
        [proposal.id]:
          isApiError(err) && err.code === "conflict"
            ? STALE_PROPOSAL_MESSAGE
            : formatErrorMessage(err, "Could not approve proposal."),
      }));
    } finally {
      setBusyById((prev) => {
        const next = { ...prev };
        delete next[proposal.id];
        return next;
      });
    }
  }

  async function handleReject(proposal: MemoryProposal) {
    if (!activeCompanyId) return;
    setNotice(null);
    setErrorById((prev) => {
      const next = { ...prev };
      delete next[proposal.id];
      return next;
    });
    setBusyById((prev) => ({ ...prev, [proposal.id]: "reject" }));
    try {
      await rejectProposal.mutateAsync({
        company_id: activeCompanyId,
        ...scopeParams(scope.agentId),
        proposal_id: proposal.id,
      });
      setNotice(`Rejected proposal for ${proposal.path}.`);
    } catch (err) {
      setErrorById((prev) => ({
        ...prev,
        [proposal.id]: formatErrorMessage(err, "Could not reject proposal."),
      }));
    } finally {
      setBusyById((prev) => {
        const next = { ...prev };
        delete next[proposal.id];
        return next;
      });
    }
  }

  return (
    <div className="space-y-4">
      <PageHeader
        title="Proposals"
        subtitle="Memory changes from low-trust agents waiting for your approval."
      />

      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}

      {proposalsQuery.isLoading ? (
        <LoadingState label="Loading proposals…" />
      ) : isOfflineUnloaded ? (
        <OfflineState resource="memory proposals" onReconnect={reconnectNow} />
      ) : proposalsQuery.isError ? (
        <ErrorState
          title="Could not load proposals"
          message={formatErrorMessage(
            proposalsQuery.error,
            "Could not load pending proposals.",
          )}
          onRetry={() => void proposalsQuery.refetch()}
        />
      ) : proposals.length === 0 ? (
        <EmptyState
          icon={<Inbox className="h-5 w-5" aria-hidden="true" />}
          title="No pending proposals"
          description={`When an agent with low trust writes to ${memoryName(scope)}, its changes wait here until you approve or reject them.`}
          action={
            <Link to="/agents">
              <Button variant="secondary">Manage agent trust</Button>
            </Link>
          }
        />
      ) : (
        <ul aria-label="Pending memory proposals" className="space-y-3">
          {proposals.map((proposal) => (
            <li key={proposal.id}>
              <ProposalCard
                proposal={proposal}
                agentsById={agentsById}
                pageExists={existingPaths.has(proposal.path)}
                busyAction={busyById[proposal.id] ?? null}
                error={errorById[proposal.id] ?? null}
                onApprove={() => void handleApprove(proposal)}
                onReject={() => void handleReject(proposal)}
              />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
