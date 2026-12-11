import { useMemo } from "react";
import { Link, useSearchParams } from "react-router";
import { AlertTriangle } from "lucide-react";
import { useApprovals, useKnownAgents, useProjects, useRuns, useTasks } from "../api/hooks";
import { useApi } from "../api/provider";
import { hasSeenMark } from "../api/serverInfo";
import type { AgentId, TaskId } from "../api/types";
import { AgentFace } from "../components/AgentFace";
import { LiveStep } from "../components/run/LiveStep";
import { ErrorState, OfflineState } from "../components/ui";
import { clockTime } from "../lib/agentsState";
import { formatErrorMessage } from "../lib/errors";
import { formatMoneyE7 } from "../lib/money";
import { RUN_FILTERS, filterRuns, parseRunFilter, runCounts, runState, runSub, runsSentence } from "../lib/runs";
import { useNow } from "../lib/useNow";

/**
 * Runs (plan/17 §6): the newest 100, each a link to its run that says who worked on what, what
 * it is doing or how it ended, for how long, what it cost and when it started. Only a run that
 * is going has its log read. Nothing here acts on a run, and nothing here marks one seen.
 */
export function RunsPage() {
  const { activeCompanyId: companyId, connection, reconnectNow } = useApi();
  const [searchParams, setSearchParams] = useSearchParams();
  const filter = parseRunFilter(searchParams.get("show"));
  const agentFilter = searchParams.get("agent") ?? "";
  const taskFilter = searchParams.get("task") ?? "";
  const hasExtra = Boolean(agentFilter || taskFilter);

  const asked = useMemo(
    () => ({
      ...(agentFilter ? { agent_id: agentFilter as AgentId } : {}),
      ...(taskFilter ? { task_id: taskFilter as TaskId } : {}),
      limit: 100,
    }),
    [agentFilter, taskFilter],
  );
  const runsQuery = useRuns(companyId, asked);
  // Names on past runs include archived agents.
  const agents = useKnownAgents(companyId).data ?? [];
  const tasks = useTasks(companyId).data ?? [];
  const projects = useProjects(companyId).data ?? [];
  const approvals = useApprovals(companyId, "pending").data ?? [];
  const runs = runsQuery.data;
  const now = useNow((runs ?? []).some((run) => run.status === "running"), 15_000);
  const seenMark = hasSeenMark(connection.server);

  /** The request each run ended on that still waits for the owner, by the run. */
  const askedBy = useMemo(
    () => new Map(approvals.filter((a) => a.status === "pending").map((a) => [a.run_id as string, a])),
    [approvals],
  );
  const agentsById = useMemo(() => new Map(agents.map((a) => [a.id, a])), [agents]);
  const tasksById = useMemo(() => new Map(tasks.map((t) => [t.id, t])), [tasks]);
  const projectPaths = useMemo(() => new Map(projects.map((p) => [p.id as string, p.path])), [projects]);

  const search = (change: Record<string, string>) => {
    const next = new URLSearchParams(searchParams);
    for (const [key, value] of Object.entries(change)) {
      if (value) next.set(key, value);
      else next.delete(key);
    }
    const text = next.toString();
    return text ? `?${text}` : "";
  };

  const offline = runs === undefined && !runsQuery.isError && connection.state !== "connected";
  const sentence = runs
    ? runsSentence(runs, now, { seenMark, asked: new Set(askedBy.keys()), filtered: hasExtra })
    : null;
  const counts = runs ? runCounts(runs) : null;
  const shown = runs ? filterRuns(runs, filter) : [];

  if (!companyId) return null;

  return (
    <div className="home runs-page">
      <div className="home-body">
        <div className="col">
          <header>
            <h1 className="say">
              {sentence ? (
                <>
                  {sentence.before}
                  {sentence.underlined ? <u>{sentence.underlined}</u> : null}
                  {sentence.after}
                </>
              ) : runsQuery.isError ? (
                "Runs"
              ) : (
                "One moment."
              )}
            </h1>
            {sentence ? <p className="sub">{sentence.sub}</p> : null}
          </header>

          <nav className="filters" aria-label="Show runs">
            {RUN_FILTERS.map(({ key, label }) => (
              <Link
                key={key}
                to={{ search: search({ show: key === "all" ? "" : key }) }}
                className="filter"
                aria-current={filter === key ? "true" : undefined}
              >
                {label}
                {counts ? <span className="filter-count">{counts[key]}</span> : null}
              </Link>
            ))}
          </nav>

          <details className="more-filters" open={hasExtra || undefined}>
            <summary>More filters{hasExtra ? " (on)" : ""}</summary>
            <div className="more-filters-body">
              <label>
                <span>Agent</span>
                <select
                  aria-label="Filter by agent"
                  value={agentFilter}
                  onChange={(e) => setSearchParams(search({ agent: e.target.value }), { replace: true })}
                >
                  <option value="">Any agent</option>
                  {agents.map((agent) => (
                    <option key={agent.id} value={agent.id}>
                      {agent.name}
                    </option>
                  ))}
                </select>
              </label>
              <label>
                <span>Task</span>
                <select
                  aria-label="Filter by task"
                  value={taskFilter}
                  onChange={(e) => setSearchParams(search({ task: e.target.value }), { replace: true })}
                >
                  <option value="">Any task</option>
                  {tasks.map((task) => (
                    <option key={task.id} value={task.id}>
                      {task.title}
                    </option>
                  ))}
                </select>
              </label>
              {hasExtra ? (
                <button
                  type="button"
                  className="btn btn-plain"
                  onClick={() => setSearchParams(search({ agent: "", task: "" }), { replace: true })}
                >
                  Clear filters
                </button>
              ) : null}
            </div>
          </details>

          {offline ? (
            <OfflineState resource="runs" onReconnect={reconnectNow} />
          ) : runsQuery.isError ? (
            <ErrorState
              message={formatErrorMessage(runsQuery.error, "Could not load runs.")}
              onRetry={() => void runsQuery.refetch()}
            />
          ) : !runs || runs.length === 0 ? null : shown.length === 0 ? (
            // With no run at all the title and the line under it say so already. All is never
            // empty while there is a run, so this is Going or Failed.
            <p className="home-note" role="status">
              {filter === "failed" ? "No run failed." : "No run is going."}
            </p>
          ) : (
            <ul className="task-list">
              {shown.map((run) => {
                const agent = agentsById.get(run.agent_id);
                const name = agent?.name ?? "An agent";
                const task = run.task_id ? tasksById.get(run.task_id) : undefined;
                const request = askedBy.get(run.id) ?? null;
                const state = runState(run, now, { asked: request !== null, seenMark });
                const cost =
                  run.cost_e7 != null
                    ? formatMoneyE7(run.cost_e7)
                    : run.estimated_cost_e7 != null
                      ? `Estimated ${formatMoneyE7(run.estimated_cost_e7)}`
                      : "";
                const sub = runSub(run, request);
                return (
                  <li key={run.id}>
                    <Link to={`/runs/${run.id}`} className="task-row">
                      <AgentFace name={name} ring={state.ring} />
                      <span className="task-main">
                        <span className="task-title" data-by="true">
                          <b>{name}</b>
                          {task ? ` on ${task.title}` : run.task_id ? " on a task" : ", with no task"}
                        </span>
                        {run.status === "running" ? (
                          <LiveStep
                            companyId={companyId}
                            runId={run.id}
                            adapter={run.effective_adapter ?? agent?.adapter ?? null}
                            projectPath={projectPaths.get(task?.project_id ?? "") ?? null}
                          />
                        ) : sub ? (
                          <span className="task-sub" data-now={request ? "true" : undefined} title={sub}>
                            {sub}
                          </span>
                        ) : null}
                      </span>
                      <span className="task-state" data-tone={state.tone === "plain" ? undefined : state.tone}>
                        {state.alert ? (
                          <AlertTriangle className="alert-icon" aria-hidden="true" />
                        ) : (
                          <span
                            className="dot"
                            data-tone={state.tone === "plain" ? undefined : state.tone}
                            aria-hidden="true"
                          />
                        )}
                        {state.text}
                      </span>
                      {/* Always there, so the states line up whether or not a cost is known. */}
                      <span className="task-cost">{cost}</span>
                      <span className="task-at">{clockTime(run.started_at ?? run.created_at, now)}</span>
                    </Link>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </div>
    </div>
  );
}
