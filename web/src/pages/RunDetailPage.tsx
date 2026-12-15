import { useMemo, useState, type ReactNode } from "react";
import { Link, useParams, useSearchParams } from "react-router";
import { AlertTriangle, ArrowLeft } from "lucide-react";
import {
  useAgent,
  useApprovals,
  useCancelRun,
  useConnectors,
  useMarkFailedRunsSeen,
  useMarkInboxReadForTarget,
  useMemoryPages,
  useProjects,
  useRun,
  useRunLog,
  useTask,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasIndependentAgents } from "../api/serverInfo";
import { AgentFace } from "../components/AgentFace";
import { RunFeedbackBar } from "../components/skills/RunFeedbackBar";
import { ConfirmSheet } from "../components/ConfirmSheet";
import { RawLog } from "../components/run/RawLog";
import { Parts, Story } from "../components/run/Story";
import { ErrorState, LoadingState, OfflineState } from "../components/ui";
import { clockTime } from "../lib/agentsState";
import { formatErrorMessage } from "../lib/errors";
import { formatFallbackRunSentence, formatTaskOverrideRunSentence } from "../lib/fallback";
import { ADAPTER_LABELS } from "../lib/format";
import { agentMemoryBase } from "../lib/memoryScope";
import { formatMoneyE7 } from "../lib/money";
import { runFacts, tokenWords } from "../lib/runs";
import { agentDisplayName } from "../lib/team";
import { useNow } from "../lib/useNow";
import { describeRun, rawLines, runLead, runStory, type RunInput } from "../lib/whatHappened";

function Frame({ children }: { children: ReactNode }) {
  return (
    <div className="home run-page">
      <div className="home-body">
        <div className="col">{children}</div>
      </div>
    </div>
  );
}

/**
 * Where a run lives: its task, or for a run with no task (a scheduled wake-up) its agent.
 * Before the run is known, Tasks.
 */
function runHome(run: { task_id: string | null; agent_id: string } | undefined) {
  if (!run) return { to: "/tasks", label: "Back to tasks" };
  if (run.task_id) return { to: `/tasks/${run.task_id}`, label: "Back to the task" };
  return { to: `/agents/${run.agent_id}`, label: "Back to the agent" };
}

function Back({ to, label }: { to: string; label: string }) {
  return (
    <Link
      to={to}
      className="inline-flex min-h-10 items-center gap-1.5 text-sm text-[var(--text-muted)] hover:text-[var(--text)]"
    >
      <ArrowLeft className="h-4 w-4" aria-hidden="true" />
      {label}
    </Link>
  );
}

/** The error's last lines: what the lead of a failed run shows of it. */
const ERROR_LINES = 12;

/**
 * One run (plan/17 §5): what matters now under the title, then the run in words (the task page's
 * passages, for this run alone) or as the raw log, which the address chooses (`?view=raw`). What
 * only a person looking for a fault needs is under Technical details. Stop asks first; nothing
 * else here acts, and an approval is answered on the task.
 */
export function RunDetailPage() {
  const { runId } = useParams<{ runId: string }>();
  const [searchParams] = useSearchParams();
  const { activeCompanyId, connection, reconnectNow } = useApi();

  const runQuery = useRun(activeCompanyId, runId ?? null);
  const logQuery = useRunLog(activeCompanyId, runId ?? null);
  const cancelRun = useCancelRun();
  const [stopping, setStopping] = useState(false);

  const run = runQuery.data;
  const shownRuns = useMemo(() => (run ? [run] : undefined), [run]);
  // Opening a failed run marks it seen and marks its Inbox items read.
  useMarkFailedRunsSeen(activeCompanyId, shownRuns);
  useMarkInboxReadForTarget(activeCompanyId, runId ? { run_id: runId } : {});
  const agentQuery = useAgent(activeCompanyId, run?.agent_id ?? null);
  const taskQuery = useTask(activeCompanyId, run?.task_id ?? null);
  const approvals = useApprovals(activeCompanyId, "pending").data;
  const projects = useProjects(activeCompanyId).data;
  const connectors = useConnectors(activeCompanyId).data;
  const agent = agentQuery.data;
  const task = taskQuery.data;
  // An agent that works on its own reads and writes its own memory (plan/14).
  const ownAgentId = hasIndependentAgents(connection.server) && agent?.independent ? agent.id : null;
  const memoryBase = ownAgentId ? agentMemoryBase(ownAgentId) : "/memory";
  const pages = useMemoryPages(activeCompanyId, undefined, ownAgentId).data;

  const live = run?.status === "running" || run?.status === "queued";
  const now = useNow(Boolean(live), 15_000);

  const agentName = agent ? agentDisplayName(agent) : "An agent";
  const projectPath = task?.project_id ? (projects?.find((p) => p.id === task.project_id)?.path ?? null) : null;
  // The request this run ended on, while it waits: the lead, in amber.
  const asked = run ? (approvals?.find((a) => a.run_id === run.id && a.status === "pending") ?? null) : null;

  const told = useMemo(() => {
    if (!run) return null;
    const titles = new Map((pages ?? []).map((p) => [p.path, p.title]));
    const primaryAdapter = agent?.adapter ?? null;
    const context = {
      adapter: run.effective_adapter ?? primaryAdapter,
      connectors: (connectors ?? []).map((c) => ({ slug: c.slug, name: c.name })),
      pageTitle: (path: string) => titles.get(path),
      projectPath,
    };
    const input: RunInput = {
      run,
      agentName,
      adapter: context.adapter,
      primaryAdapter,
      entries: logQuery.data,
    };
    const steps = describeRun(logQuery.data, context, {
      live,
      keyPrefix: `${run.id}:`,
      // The request that waits is the lead: it is not said a second time in the list.
      leaveOut: asked ? ["approval_request"] : [],
    });
    const lead = runLead(input, steps, { asked, page: "run" });
    return {
      lead,
      story: runStory(input, steps, { answerIsLead: lead?.kind === "answer", asking: asked !== null }),
      raw: rawLines(logQuery.data, context, { live }),
    };
  }, [run, logQuery.data, agent?.adapter, agentName, connectors, pages, projectPath, asked, live]);

  if (runQuery.isLoading) {
    return (
      <Frame>
        <LoadingState label="Loading run…" />
      </Frame>
    );
  }

  if (!run && !runQuery.isError && connection.state !== "connected") {
    return (
      <Frame>
        <div className="space-y-4">
          <Back {...runHome(run)} />
          <OfflineState resource="this run" onReconnect={reconnectNow} />
        </div>
      </Frame>
    );
  }

  if (runQuery.isError || !run || !activeCompanyId || !told) {
    return (
      <Frame>
        <div className="space-y-4">
          <Back {...runHome(run)} />
          <ErrorState
            title="Could not load run"
            message={formatErrorMessage(runQuery.error, "This run may not exist.")}
            onRetry={() => void runQuery.refetch()}
          />
        </div>
      </Frame>
    );
  }

  const companyId = activeCompanyId;
  const { lead, story, raw } = told;
  const view = searchParams.get("view") === "raw" ? "raw" : "words";
  const started = run.started_at ?? run.created_at;
  const facts = runFacts(run, now, { asked: asked !== null });
  const ended = !live;
  const tokens = ended ? tokenWords(run.input_tokens, run.output_tokens) : null;
  // What a run costs is known when it ends. An unknown price is never said as $0.
  const cost = !ended
    ? null
    : run.cost_e7 != null
      ? formatMoneyE7(run.cost_e7)
      : run.estimated_cost_e7 != null
        ? `Estimated ${formatMoneyE7(run.estimated_cost_e7)}`
        : tokens
          ? "No price reported"
          : null;
  const taskHref = run.task_id ? `/tasks/${run.task_id}` : null;
  const fallbackSentence = formatFallbackRunSentence(run, agent?.adapter);
  const taskOverrideSentence = formatTaskOverrideRunSentence(run, agent?.adapter);
  const modelSourceLabel =
    run.model_source === "task_override"
      ? "Task override"
      : run.model_source === "fallback"
        ? "Fallback"
        : run.model_source === "agent_default"
          ? "Agent default"
          : null;
  const effectiveModelSummary = [
    run.effective_adapter ? (ADAPTER_LABELS[run.effective_adapter] ?? run.effective_adapter) : null,
    run.effective_model ?? null,
    run.effective_effort ? `(${run.effective_effort})` : null,
  ]
    .filter(Boolean)
    .join(" ");
  const session = raw.tech.session ?? run.session_id;
  const process = [raw.tech.pid !== null ? `pid ${raw.tech.pid}` : null, run.exit_code !== null ? `exit ${run.exit_code}` : null]
    .filter(Boolean)
    .join(", ");
  const windows = raw.tech.windows
    .map(
      (w) =>
        `${w.label} ${Math.round(w.used_pct)}% used${w.resets_at !== null ? `, resets ${clockTime(w.resets_at, now)}` : ""}`,
    )
    .join(" · ");

  return (
    <div className="home run-page">
      <div className="home-body">
        <div className="col">
          <header>
            <p className="crumb">
              {run.task_id ? (
                <>
                  <Link to="/tasks">Tasks</Link> /{" "}
                  <Link to={`/tasks/${run.task_id}`}>{task ? task.number : "Task"}</Link> /{" "}
                </>
              ) : (
                <>
                  <Link to="/agents">Team</Link> /{" "}
                  <Link to={`/agents/${run.agent_id}`}>{agentName}</Link> /{" "}
                </>
              )}
              {new Date(started).toLocaleDateString("en-GB", { day: "numeric", month: "long" })},{" "}
              {new Date(started).toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" })}
            </p>
            <h1 className="say">{task ? `${agentName} on ${task.title}` : `${agentName}'s run`}</h1>
            <div className="meta-row">
              <Link to={`/agents/${run.agent_id}`} className="who">
                <AgentFace name={agentName} ring={run.status === "running" ? "working" : asked ? "you" : null} small />
                {agentName}
              </Link>
              <span>
                {facts.live ? null : facts.alert ? (
                  <AlertTriangle className="alert-icon" aria-hidden="true" />
                ) : (
                  <span className="dot" aria-hidden="true" />
                )}
                {facts.state}
              </span>
              {tokens ? <span>{tokens}</span> : null}
              {cost ? <span>{cost}</span> : null}
              {fallbackSentence ? (
                <span>
                  {ADAPTER_LABELS[run.effective_adapter!] ?? run.effective_adapter} (fallback)
                </span>
              ) : null}
              {taskHref ? <Link to={taskHref}>Open the task</Link> : null}
              {/* The computer stops a run that is running, not one that has not started. */}
              {run.status === "running" ? (
                <button type="button" className="btn btn-plain meta-end" onClick={() => setStopping(true)}>
                  Stop
                </button>
              ) : null}
            </div>
          </header>

          {fallbackSentence ? (
            <p className="lead-note" data-testid="fallback-run-note">
              {fallbackSentence}
            </p>
          ) : taskOverrideSentence ? (
            <p className="lead-note" data-testid="task-override-run-note">
              {taskOverrideSentence}
            </p>
          ) : null}

          {lead ? (
            <section className="lead" aria-label="Now">
              {lead.kind === "live" ? (
                <p className="lead-now">
                  <span className="dot" data-tone="alive" aria-hidden="true" />
                  <Parts parts={lead.step.parts} base={memoryBase} />
                </p>
              ) : lead.kind === "asked" ? (
                <>
                  <p className="lead-now you-text">
                    <span className="dot" data-tone="you" aria-hidden="true" />
                    {lead.text}
                  </p>
                  <p className="lead-note">
                    {/* An approval is decided where its details are: never from a run. */}
                    <Link to={taskHref ?? `/approvals/${asked?.id ?? ""}`} className="lead-link">
                      {taskHref ? "Answer on the task" : "Look at the request"}
                    </Link>
                  </p>
                </>
              ) : lead.kind === "failed" ? (
                <>
                  <p className="lead-now">
                    <AlertTriangle className="alert-icon" aria-hidden="true" />
                    {lead.text}
                  </p>
                  {lead.error.length > 0 ? <pre className="cmd">{lead.error.slice(-ERROR_LINES).join("\n")}</pre> : null}
                  <p className="lead-note">
                    {lead.note}
                    {taskHref ? (
                      <>
                        {" "}
                        <Link to={taskHref}>Write to {agentName} on the task</Link> to have it try again.
                      </>
                    ) : null}
                  </p>
                </>
              ) : (
                <p className="lead-now">{lead.text}</p>
              )}
            </section>
          ) : null}

          {run.status !== "queued" && run.status !== "running" ? (
            <RunFeedbackBar
              runId={run.id}
              agentId={run.agent_id}
              agentName={agentName}
              taskTitle={taskQuery.data?.title}
              resultExcerpt={run.result_text}
            />
          ) : null}

          <nav className="filters" aria-label="Show the run">
            <Link to={{ search: "" }} className="filter" aria-current={view === "words" ? "true" : undefined}>
              In words
            </Link>
            <Link to={{ search: "?view=raw" }} className="filter" aria-current={view === "raw" ? "true" : undefined}>
              Raw log
            </Link>
          </nav>

          {logQuery.isError ? (
            <ErrorState
              message={formatErrorMessage(logQuery.error, "Could not load run log.")}
              onRetry={() => void logQuery.refetch()}
            />
          ) : view === "words" ? (
            <section aria-label="What happened" className="run-words">
              {/* Keyed by the run: a fold opened on one run is not open on the next. */}
              <Story key={run.id} passages={story} now={now} base={memoryBase} />
            </section>
          ) : (
            // Keyed by the run, as the words are: how far back one run's log was opened, and
            // whether it follows the newest line, are not carried to the next.
            <RawLog
              key={run.id}
              lines={raw.lines}
              live={live}
              loading={logQuery.isLoading}
              agentName={agentName}
              now={now}
            />
          )}

          <details className="tech">
            <summary>Technical details</summary>
            <dl>
              <dt>Run</dt>
              <dd>{run.id.slice(0, 8)}</dd>
              {effectiveModelSummary ? (
                <>
                  <dt>Model</dt>
                  <dd>{effectiveModelSummary}</dd>
                </>
              ) : null}
              {modelSourceLabel ? (
                <>
                  <dt>Model source</dt>
                  <dd>{modelSourceLabel}</dd>
                </>
              ) : null}
              {session ? (
                <>
                  <dt>Session</dt>
                  <dd>{session}</dd>
                </>
              ) : null}
              {process ? (
                <>
                  <dt>Process</dt>
                  <dd>{process}</dd>
                </>
              ) : null}
              {windows ? (
                <>
                  <dt>Usage window</dt>
                  <dd>{windows}</dd>
                </>
              ) : null}
              {ended && run.cost_e7 == null && run.estimated_cost_e7 != null ? (
                <>
                  <dt>Cost</dt>
                  <dd>An estimate: the run ended without reporting its usage.</dd>
                </>
              ) : null}
            </dl>
          </details>
        </div>
      </div>

      <ConfirmSheet
        open={stopping}
        title={`Stop ${agentName}'s run?`}
        body="It ends now. What it changed so far stays."
        action="Stop the run"
        onConfirm={async () => {
          await cancelRun.mutateAsync({ company_id: companyId, run_id: run.id });
          setStopping(false);
        }}
        onClose={() => setStopping(false)}
      />
    </div>
  );
}
