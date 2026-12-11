import { useMemo, useRef, useState } from "react";
import { Link, useNavigate } from "react-router";
import {
  useAnswerInbox,
  useApproveMemoryProposal,
  useAssistantThreads,
  useInbox,
  useKnownAgents,
  useMarkAllInboxRead,
  useMarkInboxRead,
  useRejectMemoryProposal,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasInbox } from "../api/serverInfo";
import type { InboxItem } from "../api/types";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import { RunFeedbackBar } from "../components/skills/RunFeedbackBar";
import { ErrorState, InlineAlert, OfflineState } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime } from "../lib/format";
import {
  INBOX_KIND_LABEL,
  inboxSubtitle,
  inboxTargetLink,
  needsAnswer,
  partitionInbox,
} from "../lib/inbox";
import { agentNameOf } from "./RoutinesPage";

/**
 * The owner's Inbox (`plan/29`): one list of everything that wants the owner's eyes,
 * split into Needs you (open until answered), To read (unread informational items), and
 * Earlier (read/done items kept for 30 days).
 */
export function InboxPage() {
  const { activeCompanyId, connection, reconnectNow } = useApi();
  const inbox = useInbox(activeCompanyId);
  const known = useKnownAgents(activeCompanyId);
  const assistantThreads = useAssistantThreads(activeCompanyId, { include_archived: true });
  const chatAgentByThread = useMemo(() => {
    const map = new Map<string, string>();
    for (const thread of assistantThreads.data ?? []) {
      map.set(thread.id, thread.agent_id);
    }
    return map;
  }, [assistantThreads.data]);
  const markRead = useMarkInboxRead();
  const markAllRead = useMarkAllInboxRead();
  const answer = useAnswerInbox();
  const approveProposal = useApproveMemoryProposal();
  const rejectProposal = useRejectMemoryProposal();
  const navigate = useNavigate();

  const [error, setError] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const busyAll = useRef(false);
  const busyItems = useRef<Set<string>>(new Set());

  if (connection.server && !hasInbox(connection.server)) {
    return (
      <div className="home">
        <div className="home-body">
          <div className="col">
            <h1 className="say">Inbox</h1>
            <p className="sub">Update zerohead on this computer to use the Inbox.</p>
          </div>
        </div>
      </div>
    );
  }

  if (!activeCompanyId || !inbox.data) {
    const offline = inbox.data === undefined && connection.state !== "connected";
    return (
      <div className="home">
        <div className="home-body">
          <div className="col">
            <h1 className="say">{inbox.isError ? "Inbox" : "One moment."}</h1>
            {offline ? (
              <OfflineState resource="the Inbox" onReconnect={reconnectNow} />
            ) : inbox.isError ? (
              <ErrorState message="Could not load the Inbox." onRetry={() => void inbox.refetch()} />
            ) : (
              <p className="sub">Loading your Inbox.</p>
            )}
          </div>
        </div>
      </div>
    );
  }

  const companyId = activeCompanyId;
  const { needsYou, toRead, earlier } = partitionInbox(inbox.data.items);
  const unreadCount = inbox.data.unread_count;

  async function onMarkAllRead() {
    if (busyAll.current || unreadCount === 0) return;
    busyAll.current = true;
    setError(null);
    try {
      await markAllRead.mutateAsync({ company_id: companyId });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not mark all read."));
    } finally {
      busyAll.current = false;
    }
  }

  async function onMarkOneRead(item: InboxItem, goTo?: string) {
    if (busyItems.current.has(item.id)) return;
    busyItems.current.add(item.id);
    setError(null);
    try {
      if (item.read_at == null || (!needsAnswer(item.kind) && item.done_at == null)) {
        await markRead.mutateAsync({ company_id: companyId, item_id: item.id });
      }
      if (goTo) void navigate(goTo);
    } catch (err) {
      setError(formatErrorMessage(err, "Could not mark this item read."));
    } finally {
      busyItems.current.delete(item.id);
    }
  }

  async function onAnswer(item: InboxItem, choice?: string) {
    if (busyItems.current.has(item.id)) return;
    const text = (drafts[item.id] ?? "").trim();
    if (!choice && !text) {
      setError("Write an answer first.");
      return;
    }
    busyItems.current.add(item.id);
    setError(null);
    try {
      await answer.mutateAsync({
        company_id: companyId,
        item_id: item.id,
        ...(choice ? { choice } : {}),
        ...(text ? { body: text } : {}),
      });
      setDrafts((prev) => {
        const next = { ...prev };
        delete next[item.id];
        return next;
      });
    } catch (err) {
      setError(formatErrorMessage(err, "Could not send your answer."));
    } finally {
      busyItems.current.delete(item.id);
    }
  }

  function renderItem(item: InboxItem, mode: "needs" | "to_read" | "earlier") {
    const isNeeds = mode === "needs";
    const independentAgentIds = new Set(
      (known.data ?? []).filter((a) => a.independent).map((a) => a.id),
    );
    const isIndependentProposal = Boolean(item.agent_id && independentAgentIds.has(item.agent_id));
    const isUnread = item.read_at == null && item.done_at == null;
    const target = inboxTargetLink(item, chatAgentByThread, independentAgentIds);
    const who = item.agent_id ? agentNameOf(known.data, item.agent_id) : null;
    const when = formatRelativeTime(item.updated_at);
    const canAnswerInline =
      isNeeds && (item.kind === "question" || item.kind === "decision");

    return (
      <li
        key={item.id}
        className="inbox-item"
        data-needs={isNeeds ? "true" : undefined}
        data-unread={isUnread ? "true" : undefined}
        data-earlier={mode === "earlier" ? "true" : undefined}
      >
        <div className="inbox-item-head">
          <div className="inbox-item-meta">
            {isUnread ? (
              <span
                className="inbox-unread-dot"
                data-needs={isNeeds ? "true" : "false"}
                aria-label="Unread"
              />
            ) : null}
            <span className="inbox-kind" data-needs={isNeeds ? "true" : undefined}>
              {INBOX_KIND_LABEL[item.kind]}
            </span>
            {who ? <span>· {who}</span> : null}
            {when ? <span>· {when}</span> : null}
          </div>
          {isUnread ? (
            <button
              type="button"
              className="btn btn-plain"
              disabled={markRead.isPending}
              onClick={() => void onMarkOneRead(item)}
            >
              Mark read
            </button>
          ) : null}
        </div>

        <h3 className="inbox-item-title">{item.title}</h3>

        {item.body ? (
          <div className="inbox-item-body">
            <SafeMarkdown content={item.body} className="needs-md" />
          </div>
        ) : null}

        {canAnswerInline && item.kind === "decision" && (item.options?.length ?? 0) > 0 ? (
          <div className="inbox-options" role="group" aria-label={`Options for ${item.title}`}>
            {item.options!.map((option) => (
              <button
                key={option}
                type="button"
                className="btn"
                disabled={answer.isPending}
                onClick={() => void onAnswer(item, option)}
              >
                {option}
              </button>
            ))}
          </div>
        ) : null}

        {canAnswerInline && item.kind === "question" ? (
          <form
            className="inbox-reply"
            onSubmit={(e) => {
              e.preventDefault();
              void onAnswer(item);
            }}
          >
            <textarea
              className="inbox-reply-input"
              rows={2}
              aria-label={`Answer ${item.title}`}
              placeholder="Write your answer…"
              value={drafts[item.id] ?? ""}
              onChange={(e) =>
                setDrafts((prev) => ({ ...prev, [item.id]: e.target.value }))
              }
              disabled={answer.isPending}
            />
            <button type="submit" className="btn" disabled={answer.isPending}>
              Send
            </button>
          </form>
        ) : null}

        {isNeeds && item.kind === "skill_proposal" && item.proposal_id ? (
          <div className="inbox-options" role="group" aria-label={`Review ${item.title}`}>
            <button
              type="button"
              className="btn btn-main"
              disabled={approveProposal.isPending || rejectProposal.isPending}
              onClick={async () => {
                if (!activeCompanyId || !item.proposal_id) return;
                setError(null);
                try {
                  await approveProposal.mutateAsync({
                    company_id: activeCompanyId,
                    proposal_id: item.proposal_id,
                    ...(isIndependentProposal && item.agent_id ? { agent_id: item.agent_id } : {}),
                  });
                } catch (err) {
                  setError(formatErrorMessage(err, "Could not approve skill proposal."));
                }
              }}
            >
              Approve
            </button>
            <button
              type="button"
              className="btn"
              disabled={approveProposal.isPending || rejectProposal.isPending}
              onClick={async () => {
                if (!activeCompanyId || !item.proposal_id) return;
                setError(null);
                try {
                  await rejectProposal.mutateAsync({
                    company_id: activeCompanyId,
                    proposal_id: item.proposal_id,
                    ...(isIndependentProposal && item.agent_id ? { agent_id: item.agent_id } : {}),
                  });
                } catch (err) {
                  setError(formatErrorMessage(err, "Could not reject skill proposal."));
                }
              }}
            >
              Reject
            </button>
          </div>
        ) : null}

        {item.run_id && item.kind !== "skill_proposal" ? (
          <RunFeedbackBar
            runId={item.run_id}
            agentId={item.agent_id}
            agentName={who}
            taskTitle={item.title}
            resultExcerpt={item.body}
            inboxItemId={item.id}
          />
        ) : null}

        {target ? (
          <div className="inbox-item-actions">
            {isUnread ? (
              <button
                type="button"
                className="btn btn-plain"
                onClick={() => void onMarkOneRead(item, target.to)}
              >
                {target.label}
              </button>
            ) : (
              <Link to={target.to} className="btn btn-plain">
                {target.label}
              </Link>
            )}
          </div>
        ) : null}
      </li>
    );
  }

  return (
    <div className="home inbox-page">
      <div className="home-body">
        <div className="col">
          <header className="top">
            <div className="top-text">
              <h1 className="say">Inbox</h1>
              <p className="sub">{inboxSubtitle(needsYou.length, toRead.length)}</p>
            </div>
            <div className="top-acts">
              <button
                type="button"
                className="btn btn-plain"
                disabled={unreadCount === 0 || markAllRead.isPending}
                onClick={() => void onMarkAllRead()}
              >
                Mark all read
              </button>
            </div>
          </header>

          {error ? <InlineAlert className="mt-4">{error}</InlineAlert> : null}

          {needsYou.length > 0 ? (
            <section className="inbox-section" aria-labelledby="inbox-needs-heading">
              <h2 className="label" id="inbox-needs-heading">
                Needs you
              </h2>
              <ul className="inbox-list" data-testid="inbox-needs-list">
                {needsYou.map((item) => renderItem(item, "needs"))}
              </ul>
            </section>
          ) : null}

          {toRead.length > 0 ? (
            <section className="inbox-section" aria-labelledby="inbox-toread-heading">
              <h2 className="label" id="inbox-toread-heading">
                To read
              </h2>
              <ul className="inbox-list" data-testid="inbox-toread-list">
                {toRead.map((item) => renderItem(item, "to_read"))}
              </ul>
            </section>
          ) : null}

          {needsYou.length === 0 && toRead.length === 0 ? (
            <p className="home-note" data-testid="inbox-empty">
              Nothing waiting for you right now.
            </p>
          ) : null}

          {earlier.length > 0 ? (
            <details className="inbox-earlier" data-testid="inbox-earlier">
              <summary>Earlier ({earlier.length})</summary>
              <ul className="inbox-list">
                {earlier.map((item) => renderItem(item, "earlier"))}
              </ul>
            </details>
          ) : null}
        </div>
      </div>
    </div>
  );
}
