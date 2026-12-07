import { useMemo, useState } from "react";
import { useKnownAgents, useMemoryChangeDiff, useMemoryChanges, useUndoMemoryChange } from "../../api/hooks";
import { isApiError, type Agent, type AgentId, type CompanyId, type MemoryChange } from "../../api/types";
import { agoWords } from "../../lib/agentsState";
import { formatErrorMessage } from "../../lib/errors";
import { changeToPageWords, formatMemoryAuthor } from "../../lib/memory";
import { scopeParams, useMemoryScope } from "../../lib/memoryScope";
import { AgentFace } from "../AgentFace";
import { ErrorState, InlineAlert } from "../ui";
import { ConfirmDialog } from "./ConfirmDialog";
import { DiffView } from "./DiffView";

/** Changes shown before "Show all". */
export const HISTORY_SHOWN = 5;

function Diff({
  companyId,
  agentId,
  change,
}: {
  companyId: CompanyId;
  agentId: AgentId | null;
  change: MemoryChange;
}) {
  const diff = useMemoryChangeDiff(companyId, change.id, agentId);
  return (
    <div className="diff-box">
      {diff.isLoading ? (
        <p className="home-note">Loading what changed.</p>
      ) : diff.isError ? (
        <ErrorState
          title="Could not load diff"
          message={formatErrorMessage(diff.error, "Could not load this change's diff.")}
          onRetry={() => void diff.refetch()}
        />
      ) : (
        <DiffView diff={diff.data?.diff ?? ""} />
      )}
    </div>
  );
}

/**
 * One memory page's history of commits: who changed what and when, what each change did (its
 * diff, one click away) and Undo, which asks first. Undo reverts one change and records a new
 * one; later changes that conflict with it leave everything as it was.
 */
export function PageHistory({
  companyId,
  agentId = null,
  path,
  now,
  onPageRemoved,
}: {
  companyId: CompanyId;
  /** The agent whose own memory the page is in; `null` for company memory. */
  agentId?: AgentId | null;
  path: string;
  now: number;
  /** Called after an undo of the change that wrote this page: the undo has removed it. */
  onPageRemoved?: () => void;
}) {
  const changes = useMemoryChanges(companyId, { path, agentId });
  const agentsQuery = useKnownAgents(companyId);
  const undo = useUndoMemoryChange();
  const { readOnly } = useMemoryScope();
  const [showAll, setShowAll] = useState(false);
  const [openId, setOpenId] = useState<string | null>(null);
  const [target, setTarget] = useState<MemoryChange | null>(null);
  const [undoError, setUndoError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const agentsById = useMemo<Map<AgentId, Agent>>(
    () => new Map((agentsQuery.data ?? []).map((a) => [a.id, a])),
    [agentsQuery.data],
  );
  const list = useMemo(() => {
    const seen = new Set<string>();
    const out: MemoryChange[] = [];
    for (const page of changes.data?.pages ?? []) {
      for (const change of page.changes) {
        if (!seen.has(change.id)) {
          seen.add(change.id);
          out.push(change);
        }
      }
    }
    return out;
  }, [changes.data]);

  async function confirmUndo() {
    if (!target) return;
    setUndoError(null);
    setNotice(null);
    try {
      await undo.mutateAsync({ company_id: companyId, ...scopeParams(agentId), change_id: target.id });
      const removesPage = target.paths.find((p) => p.path === path)?.action === "added";
      setTarget(null);
      setNotice("Change undone. A new undo entry has been added to the history.");
      if (removesPage) onPageRemoved?.();
    } catch (err) {
      setUndoError(
        isApiError(err) && err.code === "conflict"
          ? "This change cannot be undone because later changes conflict with it. Everything was left as it was."
          : formatErrorMessage(err, "Could not undo this change."),
      );
    }
  }

  const shown = showAll ? list : list.slice(0, HISTORY_SHOWN);

  return (
    <section aria-labelledby="page-history-title">
      <h2 className="label" id="page-history-title">
        History
      </h2>
      {notice ? <InlineAlert tone="success">{notice}</InlineAlert> : null}
      {changes.isLoading ? (
        <p className="home-note">Loading its history.</p>
      ) : changes.isError ? (
        <ErrorState
          title="Could not load the history"
          message={formatErrorMessage(changes.error, "Could not load this page's history.")}
          onRetry={() => void changes.refetch()}
        />
      ) : list.length === 0 ? (
        <p className="home-note">No change to this page has been recorded yet.</p>
      ) : (
        <ol aria-label="History of this page">
          {shown.map((change) => {
            const author = formatMemoryAuthor(change.author_id, change.author_name, agentsById);
            const open = openId === change.id;
            return (
              <li key={change.id}>
                <div className="run-row">
                  <AgentFace name={author} small />
                  <div className="run-body">
                    <p className="run-title">
                      <b>{author}</b> {changeToPageWords(change, path)}
                    </p>
                    <p className="run-last" title={change.message}>
                      {change.message}
                    </p>
                  </div>
                  <span className="run-side">
                    <span className="run-time">{agoWords(change.changed_at, now)}</span>
                    <button
                      type="button"
                      className="btn btn-plain"
                      aria-expanded={open}
                      onClick={() => setOpenId(open ? null : change.id)}
                    >
                      {open ? "Hide changes" : "Show changes"}
                    </button>
                    {readOnly ? null : (
                      <button
                        type="button"
                        className="btn"
                        onClick={() => {
                          setUndoError(null);
                          setTarget(change);
                        }}
                      >
                        Undo
                      </button>
                    )}
                  </span>
                </div>
                {open ? <Diff companyId={companyId} agentId={agentId} change={change} /> : null}
              </li>
            );
          })}
        </ol>
      )}
      {list.length > HISTORY_SHOWN && !showAll ? (
        <p className="raw">
          <button type="button" onClick={() => setShowAll(true)}>
            Show all {list.length}
          </button>
        </p>
      ) : null}
      {(showAll || list.length <= HISTORY_SHOWN) && changes.hasNextPage ? (
        <p className="raw">
          <button
            type="button"
            disabled={changes.isFetchingNextPage}
            onClick={() => void changes.fetchNextPage()}
          >
            {changes.isFetchingNextPage ? "Loading older…" : "Load older"}
          </button>
        </p>
      ) : null}

      <ConfirmDialog
        open={target !== null}
        onOpenChange={(next) => {
          if (!next) {
            setTarget(null);
            setUndoError(null);
          }
        }}
        title="Undo this change?"
        description={
          target
            ? `This will revert "${target.message}" and record a new undo commit in the history.`
            : ""
        }
        confirmLabel={undo.isPending ? "Undoing…" : "Undo change"}
        confirmVariant="danger"
        busy={undo.isPending}
        error={undoError}
        onConfirm={confirmUndo}
      />
    </section>
  );
}
