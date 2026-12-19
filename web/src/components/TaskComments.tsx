import { InvocationText } from "./slash/SlashInvocationChip";
import { useRef, useState } from "react";
import type { FormEvent, KeyboardEvent } from "react";
import { Bot, MessageSquare, Send, Terminal, User } from "lucide-react";
import type { Agent, AgentId, Attachment, CompanyId, TaskComment } from "../api/types";
import { MediaUploads, useMediaUploads } from "./attachments/MediaUploads";
import { AttachmentGallery } from "./attachments/AttachmentGallery";
import { formatErrorMessage } from "../lib/errors";
import { formatActor, formatRelativeTime, formatTimestamp } from "../lib/format";
import { Button, Textarea } from "./ui";

export interface TaskCommentsProps {
  comments: TaskComment[];
  agentsById: Map<AgentId, Agent>;
  companyId?: CompanyId | null;
  attachments?: Attachment[];
  loading?: boolean;
  submitting?: boolean;
  /** The task's page writes from its docked box, so it asks for the list only. */
  listOnly?: boolean;
  onAddComment?: (body: string, stagedUploadIds?: string[]) => Promise<TaskComment>;
}

export function TaskComments({
  comments,
  agentsById,
  companyId,
  attachments = [],
  loading = false,
  submitting: saving = false,
  listOnly = false,
  onAddComment,
}: TaskCommentsProps) {
  const media = useMediaUploads(companyId);
  const sending = useRef(false);
  const [pending, setPending] = useState(false);
  const submitting = saving || pending;
  const [body, setBody] = useState("");
  const [error, setError] = useState<string | null>(null);

  async function submitComment() {
    if (submitting || sending.current || !onAddComment) return;
    const trimmed = body.trim();
    if (!trimmed) {
      setError("Write a comment before sending.");
      return;
    }
    setError(null);
    sending.current = true;
    setPending(true);
    try {
      await media.submitStaged((ids) => onAddComment(trimmed, ids));
      setBody("");
    } catch (err) {
      setError(formatErrorMessage(err, "Could not post comment."));
    } finally {
      sending.current = false;
      setPending(false);
    }
  }

  function handleSubmit(e: FormEvent) {
    e.preventDefault();
    void submitComment();
  }

  function handleKeyDown(e: KeyboardEvent<HTMLTextAreaElement>) {
    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
      e.preventDefault();
      void submitComment();
    }
  }

  return (
    <section aria-label="Comments" className="space-y-3">
      <div className="flex items-center justify-between">
        <h2 className="flex items-center gap-2 text-sm font-semibold text-[var(--text)]">
          <MessageSquare className="h-4 w-4 text-[var(--text-muted)]" aria-hidden="true" />
          Comments
          <span className="rounded-full bg-[var(--surface-subtle)] px-2 py-0.5 text-xs font-medium text-[var(--text-muted)] tabular-nums">
            {comments.length}
          </span>
        </h2>
      </div>

      {loading ? (
        <p className="text-sm text-[var(--text-muted)]">Loading comments…</p>
      ) : comments.length === 0 ? (
        <p className="rounded-lg border border-dashed border-[var(--border-strong)] px-3.5 py-4 text-sm text-[var(--text-muted)]">
          No comments yet. Commenting on an assigned task wakes the agent.
        </p>
      ) : (
        <ul className="space-y-2.5">
          {comments.map((comment) => {
            const isSystem = comment.author === "system";
            const isAgent = comment.author.startsWith("agent:");
            const actorLabel = formatActor(comment.author, agentsById);

            return (
              <li
                key={comment.id}
                className={`rounded-xl border px-3.5 py-3 text-sm ${
                  isSystem
                    ? "border-[var(--border)] bg-[var(--surface-subtle)]"
                    : "border-[var(--border)] bg-[var(--surface)]"
                }`}
              >
                <div className="mb-1.5 flex items-center justify-between gap-2 text-xs">
                  <span className="inline-flex items-center gap-1.5 font-medium text-[var(--text)]">
                    {isSystem ? (
                      <Terminal
                        className="h-3.5 w-3.5 text-[var(--text-muted)]"
                        aria-hidden="true"
                      />
                    ) : isAgent ? (
                      <Bot className="h-3.5 w-3.5 text-[var(--accent)]" aria-hidden="true" />
                    ) : (
                      <User className="h-3.5 w-3.5 text-[var(--text-muted)]" aria-hidden="true" />
                    )}
                    {actorLabel}
                  </span>
                  <time
                    dateTime={new Date(comment.created_at).toISOString()}
                    title={formatTimestamp(comment.created_at)}
                    className="text-[var(--text-muted)] tabular-nums"
                  >
                    {formatRelativeTime(comment.created_at)}
                  </time>
                </div>
                <div className="whitespace-pre-wrap break-words text-[var(--text-secondary)]">
                  <InvocationText invocation={comment.invocation} text={comment.body} />
                </div>
                {companyId ? (
                  <AttachmentGallery
                    attachments={attachments.filter((a) => a.comment_id === comment.id)}
                    scope={{ companyId }}
                    allowDelete={media.enabled}
                  />
                ) : null}
              </li>
            );
          })}
        </ul>
      )}

      {listOnly ? null : (
        <form {...media.dropTarget(submitting)} onSubmit={handleSubmit} className="space-y-2 pt-1">
          <label htmlFor="task-comment-input" className="sr-only">
            Add a comment
          </label>
          <Textarea
            id="task-comment-input"
            rows={3}
            placeholder="Add a comment… (Ctrl+Enter to send)"
            value={body}
            onChange={(e) => setBody(e.target.value)}
            onKeyDown={handleKeyDown}
            readOnly={submitting}
            aria-busy={submitting}
          />
          <MediaUploads queue={media} label="Attach to comment" disabled={submitting} />
          {error ? (
            <p role="alert" className="text-xs text-[var(--danger)]">
              {error}
            </p>
          ) : null}
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs text-[var(--text-muted)]">
              Commenting wakes the assigned agent
            </span>
            <Button type="submit" variant="primary" size="sm" disabled={submitting}>
              <Send className="h-3.5 w-3.5" aria-hidden="true" />
              {submitting ? "Sending…" : "Comment"}
            </Button>
          </div>
        </form>
      )}
    </section>
  );
}
