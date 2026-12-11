import { useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Copy,
  ExternalLink,
  GitBranch,
  GitMerge,
  GitPullRequest,
  Trash2,
} from "lucide-react";
import {
  useDiscardWorktree,
  useMergeWorktree,
  useOpenWorktreePr,
  useWorktreeDiff,
  useWorktreeFileDiff,
} from "../../api/hooks";
import { useApi } from "../../api/provider";
import { hasWorktrees } from "../../api/serverInfo";
import type {
  CompanyId,
  Task,
  WorktreeFileDiff,
  WorktreeMergeStrategy,
} from "../../api/types";
import { formatErrorMessage } from "../../lib/errors";
import { ConfirmSheet } from "../ConfirmSheet";
import { InlineAlert } from "../ui";

const STRATEGY_LABELS: Record<WorktreeMergeStrategy, string> = {
  squash: "Squash & merge",
  merge_commit: "Merge commit",
  fast_forward: "Fast-forward only",
};

export function TaskWorktreePanel({
  companyId,
  task,
}: {
  companyId: CompanyId;
  task: Task;
}) {
  const { connection } = useApi();
  const supported = hasWorktrees(connection.server);
  const diffQuery = useWorktreeDiff(supported ? companyId : null, supported ? task.id : null);
  const fileDiffMutation = useWorktreeFileDiff();
  const mergeMutation = useMergeWorktree();
  const openPrMutation = useOpenWorktreePr();
  const discardMutation = useDiscardWorktree();

  const [expanded, setExpanded] = useState(false);
  const [mergeOpen, setMergeOpen] = useState(false);
  const [strategy, setStrategy] = useState<WorktreeMergeStrategy>("squash");
  const [commitMessage, setCommitMessage] = useState(`Task #${task.number}: ${task.title}`);
  const [cleanup, setCleanup] = useState(true);
  const [conflicts, setConflicts] = useState<string[]>([]);
  const [prResultUrl, setPrResultUrl] = useState<string | null>(null);
  const [copied, setCopied] = useState<"path" | "branch" | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [filePatches, setFilePatches] = useState<Record<string, string>>({});
  const [openFile, setOpenFile] = useState<string | null>(null);
  const [confirmDiscard, setConfirmDiscard] = useState<{
    dirtyFiles: number;
    unmergedCommits: number;
  } | null>(null);

  useEffect(() => {
    setFilePatches({});
  }, [diffQuery.dataUpdatedAt]);

  if (!supported) return null;
  const diff = diffQuery.data;
  if (!diff) return null;

  const { worktree } = diff;
  const active = worktree.status === "active";
  const isRemoteSession = typeof __ZEROHEAD_HOSTED__ !== "undefined" && __ZEROHEAD_HOSTED__;
  const totalInsertions = diff.files.reduce((sum, f) => sum + f.insertions, 0);
  const totalDeletions = diff.files.reduce((sum, f) => sum + f.deletions, 0);

  async function copyText(kind: "path" | "branch", text: string) {
    try {
      await navigator.clipboard.writeText(text);
      setCopied(kind);
      setTimeout(() => setCopied((prev) => (prev === kind ? null : prev)), 1500);
    } catch {
      // Clipboard may be unavailable in test environments.
    }
  }

  async function toggleFile(file: WorktreeFileDiff) {
    if (openFile === file.path) {
      setOpenFile(null);
      return;
    }
    setOpenFile(file.path);
    if (filePatches[file.path] !== undefined) return;
    try {
      const res = await fileDiffMutation.mutateAsync({
        company_id: companyId,
        task_id: task.id,
        path: file.path,
      });
      setFilePatches((prev) => ({
        ...prev,
        [file.path]: res.patch || (res.binary ? "Binary file changed." : "No diff output."),
      }));
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not load file diff."));
    }
  }

  async function handleMerge() {
    setActionError(null);
    setConflicts([]);
    try {
      const res = await mergeMutation.mutateAsync({
        company_id: companyId,
        task_id: task.id,
        strategy,
        commit_message: commitMessage.trim() || undefined,
        cleanup,
      });
      if (!res.merged && res.conflicts.length > 0) {
        setConflicts(res.conflicts);
      } else if (res.merged) {
        setMergeOpen(false);
      }
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not merge worktree."));
    }
  }

  async function handleOpenPr() {
    setActionError(null);
    try {
      const res = await openPrMutation.mutateAsync({
        company_id: companyId,
        task_id: task.id,
      });
      const url = res.pr_url ?? res.compare_url ?? null;
      setPrResultUrl(url);
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not push branch or open pull request."));
    }
  }

  async function handleDiscardClick() {
    setActionError(null);
    try {
      const res = await discardMutation.mutateAsync({
        company_id: companyId,
        task_id: task.id,
        force: false,
      });
      if (!res.discarded) {
        setConfirmDiscard({
          dirtyFiles: res.dirty_files,
          unmergedCommits: res.unmerged_commits,
        });
      }
    } catch (err) {
      setActionError(formatErrorMessage(err, "Could not discard worktree."));
    }
  }

  async function handleForceDiscard() {
    await discardMutation.mutateAsync({
      company_id: companyId,
      task_id: task.id,
      force: true,
    });
    setConfirmDiscard(null);
  }

  const effectivePrUrl = worktree.pr_url ?? prResultUrl;
  const confirmParts: string[] = [];
  if (confirmDiscard) {
    if (confirmDiscard.dirtyFiles > 0) {
      confirmParts.push(
        `${confirmDiscard.dirtyFiles} uncommitted ${confirmDiscard.dirtyFiles === 1 ? "file" : "files"}`,
      );
    }
    if (confirmDiscard.unmergedCommits > 0) {
      confirmParts.push(
        `${confirmDiscard.unmergedCommits} unmerged ${confirmDiscard.unmergedCommits === 1 ? "commit" : "commits"}`,
      );
    }
  }

  return (
    <section
      aria-label="Worktree changes"
      className="rounded-lg border border-[var(--line)] bg-[var(--surface)] px-4 py-3 space-y-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2 min-w-0">
          <GitBranch className="h-4 w-4 shrink-0 text-[var(--text-secondary)]" aria-hidden="true" />
          <span className="font-mono text-xs text-[var(--text)] break-all">{worktree.branch}</span>
          <span className="text-xs text-[var(--text-muted)]">
            {worktree.status === "active"
              ? `+${totalInsertions} -${totalDeletions} · ${diff.ahead} ahead${diff.behind > 0 ? ` · ${diff.behind} behind` : ""}`
              : worktree.status}
            {diff.dirty_count > 0 ? ` · ${diff.dirty_count} uncommitted` : ""}
          </span>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            className="btn btn-plain text-xs"
            onClick={() => void copyText("branch", worktree.branch)}
          >
            <Copy className="h-3.5 w-3.5" aria-hidden="true" />
            {copied === "branch" ? "Copied branch" : "Copy branch"}
          </button>
          <button
            type="button"
            className="btn btn-plain text-xs"
            onClick={() => void copyText("path", worktree.path)}
          >
            <Copy className="h-3.5 w-3.5" aria-hidden="true" />
            {copied === "path" ? "Copied path" : "Copy path"}
          </button>
          {active && !isRemoteSession ? (
            <>
              <button
                type="button"
                className="btn btn-plain text-xs"
                onClick={() => setMergeOpen((prev) => !prev)}
                disabled={mergeMutation.isPending}
              >
                <GitMerge className="h-3.5 w-3.5" aria-hidden="true" />
                Merge into {worktree.base_branch}
              </button>
              <button
                type="button"
                className="btn btn-plain text-xs"
                onClick={() => void handleOpenPr()}
                disabled={openPrMutation.isPending}
              >
                <GitPullRequest className="h-3.5 w-3.5" aria-hidden="true" />
                {openPrMutation.isPending ? "Opening PR…" : "Open PR"}
              </button>
              <button
                type="button"
                className="btn btn-plain text-xs"
                onClick={() => void handleDiscardClick()}
                disabled={discardMutation.isPending}
              >
                <Trash2 className="h-3.5 w-3.5" aria-hidden="true" />
                Discard
              </button>
            </>
          ) : null}
        </div>
      </div>

      {active && isRemoteSession ? (
        <p className="text-xs text-[var(--text-muted)]">
          Merge, pull request, and discard actions are available on the computer itself.
        </p>
      ) : null}

      {effectivePrUrl ? (
        <p className="text-xs text-[var(--text-secondary)]">
          <a
            href={effectivePrUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="inline-flex items-center gap-1 underline text-[var(--text)]"
          >
            <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
            {worktree.pr_url ? "Open pull request" : "Compare and open pull request"}
          </a>
        </p>
      ) : null}

      {actionError ? <InlineAlert className="text-xs">{actionError}</InlineAlert> : null}

      {conflicts.length > 0 ? (
        <div className="rounded border border-[var(--line)] px-3 py-2 space-y-1 text-xs text-[var(--text)]">
          <p className="font-medium">
            Merge aborted cleanly because these files conflict with {worktree.base_branch}:
          </p>
          <ul className="list-disc pl-5 font-mono text-[var(--text-secondary)]">
            {conflicts.map((file) => (
              <li key={file}>{file}</li>
            ))}
          </ul>
        </div>
      ) : null}

      {mergeOpen && active ? (
        <div className="rounded border border-[var(--line)] p-3 space-y-3">
          <div className="flex flex-wrap items-center gap-3">
            <label className="text-xs text-[var(--text-secondary)]" htmlFor="wt-strategy">
              Strategy
            </label>
            <select
              id="wt-strategy"
              className="rounded border border-[var(--field-line)] bg-[var(--bg)] px-2 py-1 text-xs text-[var(--text)]"
              value={strategy}
              onChange={(e) => setStrategy(e.target.value as WorktreeMergeStrategy)}
            >
              {(Object.keys(STRATEGY_LABELS) as WorktreeMergeStrategy[]).map((key) => (
                <option key={key} value={key}>
                  {STRATEGY_LABELS[key]}
                </option>
              ))}
            </select>
            <label className="inline-flex items-center gap-1.5 text-xs text-[var(--text-secondary)]">
              <input
                type="checkbox"
                checked={cleanup}
                onChange={(e) => setCleanup(e.target.checked)}
              />
              Clean up worktree
            </label>
          </div>
          {strategy !== "fast_forward" ? (
            <div className="space-y-1">
              <label className="block text-xs text-[var(--text-secondary)]" htmlFor="wt-commit-msg">
                Commit message
              </label>
              <input
                id="wt-commit-msg"
                type="text"
                value={commitMessage}
                onChange={(e) => setCommitMessage(e.target.value)}
                className="w-full rounded border border-[var(--field-line)] bg-[var(--bg)] px-2.5 py-1.5 text-xs text-[var(--text)]"
              />
            </div>
          ) : null}
          <div className="flex items-center gap-2">
            <button
              type="button"
              className="btn btn-main text-xs"
              disabled={mergeMutation.isPending}
              onClick={() => void handleMerge()}
            >
              {mergeMutation.isPending ? "Merging…" : `Confirm merge into ${worktree.base_branch}`}
            </button>
            <button
              type="button"
              className="btn btn-plain text-xs"
              onClick={() => setMergeOpen(false)}
            >
              Cancel
            </button>
          </div>
        </div>
      ) : null}

      {active && diff.files.length > 0 ? (
        <div className="space-y-2">
          <button
            type="button"
            className="inline-flex items-center gap-1 text-xs text-[var(--text-secondary)] hover:text-[var(--text)]"
            aria-expanded={expanded}
            onClick={() => setExpanded((prev) => !prev)}
          >
            {expanded ? (
              <ChevronDown className="h-3.5 w-3.5" aria-hidden="true" />
            ) : (
              <ChevronRight className="h-3.5 w-3.5" aria-hidden="true" />
            )}
            Changes ({diff.files.length} {diff.files.length === 1 ? "file" : "files"}
            {diff.files_truncated ? "+" : ""})
          </button>

          {expanded ? (
            <ul className="divide-y divide-[var(--line)] border-t border-[var(--line)]">
              {diff.files.map((file) => {
                const isOpen = openFile === file.path;
                return (
                  <li key={file.path} className="py-1.5">
                    <button
                      type="button"
                      className="flex w-full items-center justify-between gap-2 text-left text-xs"
                      onClick={() => void toggleFile(file)}
                    >
                      <span className="font-mono text-[var(--text)] break-all">
                        <span className="mr-2 text-[var(--text-muted)]">{file.status}</span>
                        {file.path}
                        {file.untracked ? " (untracked)" : ""}
                      </span>
                      <span className="shrink-0 font-mono text-[var(--text-muted)]">
                        {file.binary ? "binary" : `+${file.insertions} -${file.deletions}`}
                      </span>
                    </button>
                    {isOpen ? (
                      <pre className="mt-2 max-h-80 overflow-auto rounded border border-[var(--line)] bg-[var(--bg)] p-2.5 font-mono text-xs text-[var(--text-secondary)] whitespace-pre-wrap">
                        {filePatches[file.path] ?? "Loading diff…"}
                      </pre>
                    ) : null}
                  </li>
                );
              })}
            </ul>
          ) : null}
        </div>
      ) : null}

      <ConfirmSheet
        open={confirmDiscard !== null}
        title="Discard worktree?"
        body={`Discard ${confirmParts.join(" and ")} on ${worktree.branch}? This cannot be undone.`}
        action="Discard worktree"
        onConfirm={handleForceDiscard}
        onClose={() => setConfirmDiscard(null)}
      />
    </section>
  );
}
