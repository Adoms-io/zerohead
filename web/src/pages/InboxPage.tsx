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
import { hasInbox, hasSkills } from "../api/serverInfo";
import type { InboxItem } from "../api/types";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import { RunFeedbackBar } from "../components/skills/RunFeedbackBar";
import { ErrorState, InlineAlert, OfflineState } from "../components/ui";
import { formatErrorMessage } from "../lib/errors";
import { formatRelativeTime } from "../lib/format";
import {
  INBOX_KIND_LABEL,
  cleanInboxText,
  inboxBodyPreview,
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
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const busyAll = useRef(false);
  const busyItems = useRef<Set<string>>(new Set());

  const entityNames = useMemo(() => {
    const map = new Map<string, string>();
    for (const agent of known.data ?? []) {
      map.set(agent.id.toLowerCase(), agent.name);
    }
    return map;
  }, [known.data]);

  const independentAgentIds = useMemo(
    () => new Set((known.data ?? []).filter((a) => a.independent).map((a) => a.id)),
    [known.data],
  );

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
  const firstSkillProposalId = needsYou.find((i) => i.kind === "skill_proposal" && i.proposal_id)?.id;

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
    const isIndependentProposal = Boolean(item.agent_id && independentAgentIds.has(item.agent_id));
    const isUnread = item.read_at == null && item.done_at == null;
    const target = inboxTargetLink(item, chatAgentByThread, independentAgentIds);
    const who = item.agent_id ? agentNameOf(known.data, item.agent_id) : null;
    const when = formatRelativeTime(item.updated_at);
    const canAnswerInline =
      isNeeds &&
      (item.kind === "question" || item.kind === "action_needed" || item.kind === "decision");
    const displayTitle = cleanInboxText(item.title, entityNames, { fallbackIfEmpty: true });
    const plainBody = cleanInboxText(item.body, entityNames);
    const displayBody = cleanInboxText(item.body, entityNames, { escapeMarkdown: true });
    const { preview, truncated } = inboxBodyPreview(plainBody, {
      needsAnswer: isNeeds,
      title: displayTitle,
    });
    const hasFeedbackBar =
      hasSkills(connection.server) && Boolean(item.run_id && item.kind !== "skill_proposal");
    const hasDetails = truncated || hasFeedbackBar;
    const isExpanded = Boolean(expanded[item.id]);

    return (
      <li
        key={item.id}
        className="inbox-item"
        data-needs={isNeeds ? "true" : undefined}
        data-unread={isUnread ? "true" : undefined}
        data-earlier={mode === "earlier" ? "true" : undefined}
        data-has-details={hasDetails ? "true" : undefined}
        data-expandable={hasDetails && !isExpanded ? "true" : undefined}
        onClick={(e) => {
          if (!hasDetails || isExpanded) return;
          const el = e.target as HTMLElement | null;
          if (el?.closest("a, button, textarea, input, summary, select, label")) return;
          if (window.getSelection()?.toString()) return;
          setExpanded((prev) => ({ ...prev, [item.id]: true }));
        }}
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

        <h3 className="inbox-item-title">{displayTitle}</h3>

        {!isExpanded ? (
          preview ? (
            <p className="inbox-item-preview" data-needs={isNeeds ? "true" : undefined}>
              {preview}
            </p>
          ) : null
        ) : hasDetails ? (
          <div id={`inbox-details-${item.id}`} className="inbox-item-expanded">
            {displayBody && (preview !== "" || truncated) ? (
              <div className="inbox-item-body">
                <SafeMarkdown content={displayBody} className="needs-md" />
              </div>
            ) : null}
            {hasFeedbackBar && item.run_id ? (
              <RunFeedbackBar
                runId={item.run_id}
                agentId={item.agent_id}
                agentName={who}
                taskTitle={displayTitle}
                resultExcerpt={displayBody}
                inboxItemId={item.id}
              />
            ) : null}
          </div>
        ) : null}

        {canAnswerInline && item.kind === "decision" && (item.options?.length ?? 0) > 0 ? (
          <div className="inbox-options" role="group" aria-label={`Options for ${displayTitle}`}>
            {item.options!.map((option) => (
              <button
                key={option}
                type="button"
                className="btn"
                disabled={answer.isPending}
                onClick={() => void onAnswer(item, option)}
              >
                {cleanInboxText(option, entityNames, { fallbackIfEmpty: true })}
              </button>
            ))}
          </div>
        ) : null}

        {canAnswerInline && (item.kind === "question" || item.kind === "action_needed") ? (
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
              aria-label={
                item.kind === "action_needed"
                  ? `Reply to ${displayTitle}`
                  : `Answer ${displayTitle}`
              }
              placeholder={
                item.kind === "action_needed"
                  ? "Confirm what you did or reply…"
                  : "Write your answer…"
              }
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
          <div className="inbox-options" role="group" aria-label={`Review ${displayTitle}`}>
            <button
              type="button"
              className={item.id === firstSkillProposalId ? "btn btn-main" : "btn"}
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

        {hasDetails || target ? (
          <div className="inbox-item-actions">
            {hasDetails ? (
              <button
                type="button"
                className="btn btn-plain"
                aria-expanded={isExpanded}
                aria-controls={`inbox-details-${item.id}`}
                onClick={() =>
                  setExpanded((prev) => ({ ...prev, [item.id]: !prev[item.id] }))
                }
              >
                {isExpanded ? "Hide details" : "Details"}
              </button>
            ) : null}
            {target ? (
              isUnread ? (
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
              )
            ) : null}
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
              <ul className="inbox-list" data-kind="needs" data-testid="inbox-needs-list">
                {needsYou.map((item) => renderItem(item, "needs"))}
              </ul>
            </section>
          ) : null}

          {toRead.length > 0 ? (
            <section className="inbox-section" aria-labelledby="inbox-toread-heading">
              <h2 className="label" id="inbox-toread-heading">
                To read
              </h2>
              <ul className="inbox-list" data-kind="rows" data-testid="inbox-toread-list">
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
              <ul className="inbox-list" data-kind="rows">
                {earlier.map((item) => renderItem(item, "earlier"))}
              </ul>
            </details>
          ) : null}
        </div>
      </div>
    </div>
  );
}
