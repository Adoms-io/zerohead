import { useEffect, useMemo, useState } from "react";
import { Link } from "react-router";
import { useKnownAgents, useMemoryPages, useMemoryProposals, useMemorySearch } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasSkills } from "../api/serverInfo";
import { ErrorState, OfflineState } from "../components/ui";
import { agoWords, asSentence, proposalTitle } from "../lib/agentsState";
import { formatErrorMessage } from "../lib/errors";
import {
  PAGES_SHOWN,
  formatMemoryAuthor,
  formatProposalAuthor,
  memoryPageHref,
  memorySentence,
  pagesByRecency,
} from "../lib/memory";
import { useNow } from "../lib/useNow";
import { memoryName, memoryReaders, readOnlyNote, useMemoryScope } from "../lib/memoryScope";
import { SearchSnippet } from "../components/memory/SearchSnippet";
import { useMemoryPathWords } from "../lib/useMemoryPathWords";

const DEBOUNCE_MS = 250;
const SLIPS_SHOWN = 3;

/**
 * Memory: one sentence that says its state, the proposals that wait for the owner (amber), the
 * pages newest first and a search. The change feed, search results page and the proposals'
 * review screen are one link away.
 */
export function MemoryPagesPage() {
  const { activeCompanyId: companyId, connection, reconnectNow } = useApi();
  const pathWords = useMemoryPathWords();
  const scope = useMemoryScope();
  const pagesQuery = useMemoryPages(companyId, undefined, scope.agentId);
  const proposalsQuery = useMemoryProposals(companyId, scope.agentId);
  const agentsQuery = useKnownAgents(companyId);
  const now = useNow(true, 30_000);

  const [input, setInput] = useState("");
  const [query, setQuery] = useState("");
  const [showAll, setShowAll] = useState(false);
  const [showAllSlips, setShowAllSlips] = useState(false);
  useEffect(() => {
    const trimmed = input.trim();
    if (!trimmed) {
      setQuery("");
      return;
    }
    const timer = window.setTimeout(() => setQuery(trimmed), DEBOUNCE_MS);
    return () => window.clearTimeout(timer);
  }, [input]);
  const search = useMemorySearch(companyId, query, { agentId: scope.agentId });

  const pages = useMemo(() => pagesByRecency(pagesQuery.data ?? []), [pagesQuery.data]);
  const proposals = useMemo(
    () => [...(proposalsQuery.data ?? [])].sort((a, b) => a.created_at - b.created_at),
    [proposalsQuery.data],
  );
  const agentsById = useMemo(() => new Map((agentsQuery.data ?? []).map((a) => [a.id, a])), [agentsQuery.data]);
  const existing = useMemo(() => new Set(pages.map((p) => p.path)), [pages]);
  const waitingPaths = useMemo(() => new Set(proposals.map((p) => p.path)), [proposals]);

  const loaded = pagesQuery.data !== undefined;
  const offline = !loaded && !pagesQuery.isError && connection.state !== "connected";
  const loading = !loaded && !pagesQuery.isError && !offline;
  const sentence = loaded ? memorySentence(pages.length, proposals.length, scope.agentName) : null;
  let sub: string | undefined = sentence?.sub;
  if (loading) sub = "Loading your memory.";
  if (offline) sub = "Not connected to zerohead yet, so there is nothing to show.";

  const searching = query.length > 0;
  const hits = search.data ?? [];
  const shownPages = showAll ? pages : pages.slice(0, PAGES_SHOWN);
  const shownSlips = showAllSlips ? proposals : proposals.slice(0, SLIPS_SHOWN);

  if (!companyId) return null;

  return (
    <div className="home memory-page">
      <div className="home-body">
        <div className="col">
          <header className="top">
            <div className="top-text">
              {scope.agentId ? (
                <p className="crumb">
                  <Link to="/agents">Team</Link> /{" "}
                  <Link to={`/agents/${encodeURIComponent(scope.agentId)}`}>{scope.agentName ?? "Agent"}</Link> /
                  Memory
                </p>
              ) : null}
              <h1 className="say">
                {sentence ? (
                  <>
                    {sentence.before}
                    {sentence.underlined ? <u>{sentence.underlined}</u> : null}
                    {sentence.after}
                  </>
                ) : loading ? (
                  "One moment."
                ) : (
                  "Memory"
                )}
              </h1>
              {sub ? <p className="sub">{sub}</p> : null}
            </div>
            {scope.readOnly ? null : (
              <div className="top-acts">
                {hasSkills(connection.server) ? (
                  <Link to={`${scope.base}/skills`} className="btn btn-plain">
                    Skills
                  </Link>
                ) : null}
                <Link to={`${scope.base}/new`} className="btn">
                  New page
                </Link>
              </div>
            )}
          </header>
          {readOnlyNote(scope) ? (
            <p className="home-note" role="note">
              {readOnlyNote(scope)}
            </p>
          ) : null}

          {shownSlips.length > 0 && !scope.readOnly ? (
            <ul className="slips" aria-label="Memory pages waiting for your review">
              {shownSlips.map((proposal) => {
                const author = formatProposalAuthor(proposal.author, agentsById);
                const title = proposalTitle(proposal);
                const isUpdate = existing.has(proposal.path);
                return (
                  <li key={proposal.id} className="slip">
                    <div className="slip-body">
                      <p className="slip-say">
                        <b>{author}</b>{" "}
                        {isUpdate
                          ? `proposes a change to the memory page ${title}.`
                          : `wrote a memory page, ${title}.`}
                      </p>
                      <p className="slip-meta">
                        {isUpdate
                          ? `${scope.agentId ? `${memoryReaders(scope)} reads` : "Agents read"} the old page until you approve the change.`
                          : `It waits for your review before ${memoryReaders(scope)} can read it.`}{" "}
                        {asSentence(`Proposed ${agoWords(proposal.created_at, now)}`)}
                      </p>
                    </div>
                    <div className="slip-acts">
                      <Link to={`${scope.base}/proposals`} className="btn btn-main">
                        Read it
                      </Link>
                    </div>
                  </li>
                );
              })}
              {proposals.length > SLIPS_SHOWN && !showAllSlips ? (
                <li>
                  <button type="button" className="link-btn" onClick={() => setShowAllSlips(true)}>
                    Show all {proposals.length}
                  </button>
                </li>
              ) : null}
            </ul>
          ) : null}

          <nav className="filters" aria-label="Memory">
            <Link to={scope.base} className="filter" aria-current="true">
              Pages
              {loaded ? <span className="filter-count">{pages.length}</span> : null}
            </Link>
            <Link to={`${scope.base}/changes`} className="filter">
              Changes
            </Link>
            <Link to={`${scope.base}/proposals`} className="filter">
              Waiting for review
              {proposalsQuery.data ? (
                <span className="filter-count" data-you={proposals.length > 0 ? "true" : undefined}>
                  {proposals.length}
                </span>
              ) : null}
            </Link>
            <input
              className="search-in"
              type="search"
              placeholder="Search memory"
              aria-label="Search memory"
              autoComplete="off"
              value={input}
              onChange={(e) => setInput(e.target.value)}
            />
          </nav>

          {offline ? (
            <OfflineState resource="memory pages" onReconnect={reconnectNow} />
          ) : pagesQuery.isError ? (
            <ErrorState
              title="Could not load memory pages"
              message={formatErrorMessage(pagesQuery.error, `Could not load ${memoryName(scope)}.`)}
              onRetry={() => void pagesQuery.refetch()}
            />
          ) : searching ? (
            search.isLoading ? (
              <p className="home-note" role="status">
                Searching memory.
              </p>
            ) : search.isError ? (
              <ErrorState
                title="Search failed"
                message={formatErrorMessage(search.error, "Could not search memory.")}
                onRetry={() => void search.refetch()}
              />
            ) : hits.length === 0 ? (
              <p className="home-note" role="status">
                No page matches “{query}”.
              </p>
            ) : (
              <ul className="task-list" aria-label={`Pages matching ${query}`}>
                {hits.map((hit) => (
                  <li key={hit.path}>
                    <Link to={memoryPageHref(hit.path, scope.base)} className="task-row">
                      <span className="task-main">
                        <span className="task-title">{hit.title}</span>
                        <span className="path">{pathWords(hit.path)}</span>
                        {hit.snippet.length > 0 ? <SearchSnippet parts={hit.snippet} /> : null}
                      </span>
                    </Link>
                  </li>
                ))}
              </ul>
            )
          ) : loading || pages.length === 0 ? null : (
            <>
              <ul className="task-list" aria-label="Memory pages">
                {shownPages.map((page) => {
                  const author = page.changed_by
                    ? formatMemoryAuthor(page.changed_by.id, page.changed_by.name, agentsById)
                    : null;
                  const waiting = waitingPaths.has(page.path);
                  return (
                    <li key={page.path}>
                      <Link to={memoryPageHref(page.path, scope.base)} className="task-row">
                        <span className="task-main">
                          <span className="task-title">{page.title}</span>
                          <span className="path">{pathWords(page.path)}</span>
                        </span>
                        <span className="task-state" data-tone={waiting ? "you" : undefined}>
                          {waiting ? (
                            <>
                              <span className="dot" data-tone="you" aria-hidden="true" />
                              A change waits for review
                            </>
                          ) : page.changed_at ? (
                            `${author ? `${author}, ` : ""}${agoWords(page.changed_at, now)}`
                          ) : null}
                        </span>
                      </Link>
                    </li>
                  );
                })}
              </ul>
              {pages.length > PAGES_SHOWN && !showAll ? (
                <p className="raw">
                  <button type="button" onClick={() => setShowAll(true)}>
                    Show all {pages.length}
                  </button>
                </p>
              ) : null}
            </>
          )}
        </div>
      </div>
    </div>
  );
}
