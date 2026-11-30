import { useMemo, useState, type ReactNode } from "react";
import { Link } from "react-router";
import { AlertTriangle, CornerDownLeft } from "lucide-react";
import {
  useAcknowledgeSpendFault,
  useCostsSummary,
  useCreateTask,
  useProjects,
  useRunLog,
  useTasks,
} from "../api/hooks";
import { useApi } from "../api/provider";
import {
  isApiError,
  type Agent,
  type Approval,
  type Budget,
  type CompanyId,
  type Run,
  type SpendFault,
  type Task,
} from "../api/types";
import { AgentFace } from "../components/AgentFace";
import { ApprovalDecision } from "../components/ApprovalDecision";
import { ExternalActionCard } from "../components/connectors/ExternalActionCard";
import { SafeMarkdown } from "../components/memory/SafeMarkdown";
import { latestStep } from "../components/RunLogView";
import { Sheet } from "../components/Sheet";
import { BudgetForm } from "../components/spending/BudgetForm";
import { TaskCreateForm } from "../components/TaskCreateForm";
import { Button, InlineAlert } from "../components/ui";
import {
  agoWords,
  asSentence,
  finishedToday,
  homeSentence,
  NEEDS_SHOWN,
  proposalTitle,
  shortAgo,
  shortDuration,
  visibleNeeds,
  type NeedItem,
} from "../lib/agentsState";
import { formatErrorMessage } from "../lib/errors";
import { utcMonthStart } from "../lib/governance";
import { formatProposalAuthor } from "../lib/memory";
import { formatMoneyE7, sumE7 } from "../lib/money";
import { useAgentsState } from "../lib/useAgentsState";
import { useNow, useThisMonth } from "../lib/useNow";

type Dialog =
  | { type: "approve"; approval: Approval }
  | { type: "budget"; scope: "company" }
  | { type: "budget"; scope: "agent"; agent: Agent }
  | { type: "acknowledge"; fault: SpendFault }
  | { type: "task"; title: string }
  | null;

function taskLabel(task: Task | undefined): string | null {
  return task ? `Task ${task.number}, ${task.title}` : null;
}

/**
 * Home: the inbox. One sentence says the agents' state, then what needs the owner (at most three
 * cards, then "Show all N"), what is running now, what finished today, and the box to write a task.
 */
export function HomePage() {
  const { activeCompanyId: companyId, connection } = useApi();
  const state = useAgentsState(companyId);
  const { result } = state;
  const tasksQuery = useTasks(companyId);
  const projectsQuery = useProjects(companyId);
  const monthRange = useThisMonth();
  const costsQuery = useCostsSummary(companyId, monthRange, "agent");
  const createTask = useCreateTask();
  const now = useNow(true, 30_000);
  const [showAll, setShowAll] = useState(false);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [draft, setDraft] = useState("");
  // What the owner's last decision on Home did, said until they leave Home.
  const [decided, setDecided] = useState<string | null>(null);

  const agentsById = useMemo(() => new Map(state.agents.map((a) => [a.id, a])), [state.agents]);
  const tasksById = useMemo(
    () => new Map((tasksQuery.data ?? []).map((t) => [t.id, t])),
    [tasksQuery.data],
  );
  const nameOf = (id: string) => agentsById.get(id)?.name ?? "An agent";
  const close = () => setDialog(null);

  if (!companyId) return null;

  const sentence = result
    ? homeSentence(result, nameOf, { now, formatMoney: formatMoneyE7 })
    : null;

  let sub: ReactNode = sentence?.sub;
  if (!result) {
    sub =
      connection.state === "connected"
        ? "Looking at what your agents are doing."
        : "Not connected to zerohead yet, so there is nothing to show.";
  } else if (state.agents.length === 0) {
    sub = (
      <>
        You have no agents yet. Add one on <Link to="/agents" className="underline underline-offset-2">Team</Link>,
        then give it a task.
      </>
    );
  }

  const spentByAgent = (agentId: string): number | null => {
    const row = costsQuery.data?.find((r) => r.agent_id === agentId);
    return row ? sumE7([row.cost_e7, row.estimated_cost_e7]) : null;
  };
  const budgetOf = (agentId: string): Budget | undefined =>
    state.budgets.budgets.find((b) => b.scope === "agent" && b.agent_id === agentId);

  const shown = result ? visibleNeeds(result.needs, showAll) : [];
  const done = result ? finishedToday(state.runs, now) : [];

  function card(item: NeedItem, first: boolean) {
    const main = first ? "btn btn-main" : "btn";
    switch (item.kind) {
      case "spend_fault":
        return (
          <Slip
            say="Spend could not be recorded."
            meta="No run starts until you acknowledge it. The missing spend is not reconstructed."
          >
            <button type="button" className={main} onClick={() => setDialog({ type: "acknowledge", fault: item.fault })}>
              Acknowledge
            </button>
          </Slip>
        );
      case "company_budget": {
        const reset = new Date(utcMonthStart(now, 1)).toLocaleDateString("en-GB", {
          day: "numeric",
          month: "long",
          timeZone: "UTC",
        });
        return (
          <Slip say="Raise the monthly budget to start again." meta={`Or wait: it resets on ${reset}.`}>
            <button type="button" className={main} onClick={() => setDialog({ type: "budget", scope: "company" })}>
              Raise budget
            </button>
          </Slip>
        );
      }
      case "approval": {
        const { approval } = item;
        const task = approval.task_id ? tasksById.get(approval.task_id) : undefined;
        const where = approval.external
          ? `Calls ${approval.external.tool} on ${approval.external.connector_name}. `
          : task
            ? `${taskLabel(task)}. `
            : "";
        return (
          <Slip
            say={
              <>
                <b>{nameOf(approval.agent_id)}</b> asks: {asSentence(approval.title)}
              </>
            }
            meta={`${where}Asked ${agoWords(approval.created_at, now)}.`}
          >
            <button type="button" className={main} onClick={() => setDialog({ type: "approve", approval })}>
              Approve
            </button>
            <Link to={`/approvals/${approval.id}`} className="btn btn-plain">
              Look first
            </Link>
          </Slip>
        );
      }
      case "held_agent": {
        const { agent } = item;
        const budget = budgetOf(agent.id);
        const spent = spentByAgent(agent.id);
        const amounts =
          budget && spent !== null
            ? `${formatMoneyE7(spent)} of ${formatMoneyE7(budget.limit_e7)} this month. `
            : "";
        return (
          <Slip
            say={
              <>
                <b>{agent.name}</b> has used up its budget and is held.
              </>
            }
            meta={`${amounts}No new run starts for it until you raise its budget or the month ends.`}
          >
            <button type="button" className={main} onClick={() => setDialog({ type: "budget", scope: "agent", agent })}>
              Raise budget
            </button>
          </Slip>
        );
      }
      case "proposal": {
        const { proposal } = item;
        return (
          <Slip
            say={
              <>
                <b>{formatProposalAuthor(proposal.author, agentsById)}</b> wrote a memory page,{" "}
                {proposalTitle(proposal)}.
              </>
            }
            meta="It waits for your review before agents can read it."
          >
            <Link to="/memory/proposals" className={main}>
              Read it
            </Link>
          </Slip>
        );
      }
      case "failed_run": {
        const { run } = item;
        const task = run.task_id ? tasksById.get(run.task_id) : undefined;
        return (
          <Slip
            say={
              <>
                <b>{nameOf(run.agent_id)}</b>&apos;s run{task ? ` on ${task.title}` : ""} failed.
              </>
            }
            meta={
              <>
                <span className="text-[var(--light)]">Failed</span>{" "}
                {agoWords(run.finished_at ?? run.updated_at, now)}. Open it to see what happened.
              </>
            }
          >
            <Link to={`/runs/${run.id}`} className={main}>
              Open
            </Link>
          </Slip>
        );
      }
    }
  }

  return (
    <div className="home">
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
              ) : (
                "One moment."
              )}
            </h1>
            <p className="sub">{sub}</p>
            {decided ? (
              <p className="sub" role="status" data-testid="home-decided">
                {decided}
              </p>
            ) : null}
            {state.failed ? (
              <p className="sub">
                Part of this could not be loaded, so it may be incomplete.{" "}
                <button type="button" className="underline underline-offset-2 cursor-pointer" onClick={state.retry}>
                  Try again
                </button>
              </p>
            ) : null}
          </header>

          {result && result.needs.length > 0 ? (
            <section aria-label="What needs you">
              <ul className="slips">
                {shown.map((item, index) => (
                  <li key={item.key}>{card(item, index === 0)}</li>
                ))}
                {result.needs.length > NEEDS_SHOWN ? (
                  <li className="more-toggle">
                    <button
                      type="button"
                      className="btn btn-plain"
                      aria-expanded={showAll}
                      onClick={() => setShowAll((v) => !v)}
                    >
                      {showAll ? "Show fewer" : `Show all ${result.needs.length}`}
                    </button>
                  </li>
                ) : null}
              </ul>
            </section>
          ) : null}

          {result && result.running.length > 0 ? (
            <section aria-labelledby="running-now">
              <h2 className="label" id="running-now">
                Running now
              </h2>
              <ul>
                {result.running.map((run) => (
                  <RunningRow
                    key={run.id}
                    companyId={companyId}
                    run={run}
                    name={nameOf(run.agent_id)}
                    taskTitle={run.task_id ? (tasksById.get(run.task_id)?.title ?? null) : null}
                    now={now}
                  />
                ))}
              </ul>
            </section>
          ) : null}

          {result && result.state !== "needs" ? (
            <section aria-labelledby="finished-today">
              <h2 className="label" id="finished-today">
                Finished today
              </h2>
              {done.length === 0 ? (
                <p className="home-note">Nothing has finished today.</p>
              ) : (
                <ul>
                  {done.map((run) => (
                    <FinishedRow
                      key={run.id}
                      run={run}
                      name={nameOf(run.agent_id)}
                      task={run.task_id ? tasksById.get(run.task_id) : undefined}
                      now={now}
                    />
                  ))}
                </ul>
              )}
            </section>
          ) : null}
        </div>
      </div>

      <div className="home-dock">
        <div className="col">
          <form
            className="write"
            onSubmit={(e) => {
              e.preventDefault();
              setDialog({ type: "task", title: draft.trim() });
            }}
          >
            <label className="sr-only" htmlFor="home-new-task">
              New task
            </label>
            <input
              id="home-new-task"
              type="text"
              placeholder="Write a task for your company"
              autoComplete="off"
              value={draft}
              onChange={(e) => setDraft(e.target.value)}
            />
            <button type="submit" className="icon-btn" aria-label="Create the task">
              <CornerDownLeft className="icon" aria-hidden="true" />
            </button>
          </form>
        </div>
      </div>

      {dialog?.type === "approve" ? (
        <ApproveSheet
          companyId={companyId}
          approval={dialog.approval}
          agentName={nameOf(dialog.approval.agent_id)}
          task={dialog.approval.task_id ? tasksById.get(dialog.approval.task_id) : undefined}
          now={now}
          onClose={close}
          onDecided={(message) => {
            setDecided(message);
            close();
          }}
        />
      ) : null}

      {dialog?.type === "budget" ? (
        <Sheet
          open
          onOpenChange={(open) => {
            if (!open) close();
          }}
          title={
            dialog.scope === "company"
              ? "Raise the company budget"
              : `Raise ${dialog.agent.name}'s budget`
          }
        >
          <BudgetForm
            companyId={companyId}
            scope={dialog.scope}
            {...(dialog.scope === "agent" ? { agentId: dialog.agent.id } : {})}
            subject={dialog.scope === "company" ? "the whole company" : dialog.agent.name}
            budget={
              dialog.scope === "company"
                ? state.budgets.budgets.find((b) => b.scope === "company")
                : budgetOf(dialog.agent.id)
            }
            onDone={close}
          />
        </Sheet>
      ) : null}

      {dialog?.type === "acknowledge" ? (
        <AcknowledgeSheet companyId={companyId} fault={dialog.fault} onClose={close} />
      ) : null}

      {dialog?.type === "task" ? (
        <Sheet
          open
          onOpenChange={(open) => {
            if (!open) close();
          }}
          title="New task"
          description="Pick the agent and the project. Assigning an active agent starts a run."
        >
          <TaskCreateForm
            companyId={companyId}
            agents={state.agents}
            projects={projectsQuery.data ?? []}
            tasks={tasksQuery.data ?? []}
            defaultTitle={dialog.title}
            submitting={createTask.isPending}
            onSubmit={async (params) => {
              await createTask.mutateAsync(params);
              setDraft("");
              close();
            }}
            onCancel={close}
          />
        </Sheet>
      ) : null}
    </div>
  );
}

function Slip({ say, meta, children }: { say: ReactNode; meta: ReactNode; children: ReactNode }) {
  return (
    <div className="slip">
      <div className="slip-body">
        <p className="slip-say">{say}</p>
        <p className="slip-meta">{meta}</p>
      </div>
      <div className="slip-acts">{children}</div>
    </div>
  );
}

function RunningRow({
  companyId,
  run,
  name,
  taskTitle,
  now,
}: {
  companyId: CompanyId;
  run: Run;
  name: string;
  taskTitle: string | null;
  now: number;
}) {
  const log = useRunLog(companyId, run.id);
  const step = latestStep(log.data);
  return (
    <li className="run-row">
      <AgentFace name={name} ring="working" />
      <div className="run-body">
        <p className="run-title">
          <b>{name}</b> is working{taskTitle ? ` on ${taskTitle}` : ""}
        </p>
        <p className="run-last" title={step}>
          {step}
        </p>
      </div>
      <div className="run-side">
        <span className="run-time">{shortDuration(run.started_at ?? run.created_at, now)}</span>
        <Link to={`/runs/${run.id}`} className="btn" aria-label={`Watch ${name}'s run`}>
          Watch
        </Link>
      </div>
    </li>
  );
}

const ENDED: Record<string, string> = {
  failed: "failed",
  cancelled: "was cancelled",
  timed_out: "timed out",
};

function FinishedRow({
  run,
  name,
  task,
  now,
}: {
  run: Run;
  name: string;
  task: Task | undefined;
  now: number;
}) {
  const ended = ENDED[run.status];
  const cost =
    run.cost_e7 != null
      ? `Cost ${formatMoneyE7(run.cost_e7)}.`
      : run.estimated_cost_e7 != null
        ? `Estimated cost ${formatMoneyE7(run.estimated_cost_e7)}.`
        : null;
  const failed = run.status === "failed" || run.status === "timed_out";
  return (
    <li className="run-row">
      <AgentFace name={name} />
      <div className="run-body">
        <p className="run-title">
          {ended ? (
            <>
              <b>{name}</b>&apos;s run{task ? ` on ${task.title}` : ""} {ended}
            </>
          ) : task ? (
            <>
              <b>{name}</b> worked on {task.title}
            </>
          ) : (
            <>
              <b>{name}</b> finished a run
            </>
          )}
        </p>
        <p className="run-last">
          {failed ? (
            <span className="inline-flex items-center gap-1">
              <AlertTriangle className="h-3.5 w-3.5" aria-hidden="true" />
              {run.status === "failed" ? "Failed." : "Timed out."}
            </span>
          ) : null}
          {failed ? " " : ""}
          {[task ? `Task ${task.number}.` : null, cost].filter(Boolean).join(" ")}
        </p>
      </div>
      <div className="run-side">
        <span className="run-time">{shortAgo(run.finished_at ?? run.updated_at, now)}</span>
        <Link to={`/runs/${run.id}`} className="btn" aria-label={`Open ${name}'s run`}>
          Open
        </Link>
      </div>
    </li>
  );
}

function ApproveSheet({
  companyId,
  approval,
  agentName,
  task,
  now,
  onClose,
  onDecided,
}: {
  companyId: CompanyId;
  approval: Approval;
  agentName: string;
  task: Task | undefined;
  now: number;
  onClose: () => void;
  /** The decision was saved; the message is the one the approval's own page shows. */
  onDecided: (message: string) => void;
}) {
  const [stale, setStale] = useState<string | null>(null);
  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title="Approve this request?"
      description={`${agentName} asked ${agoWords(approval.created_at, now)}.`}
    >
      <div className="space-y-4">
        {stale ? <InlineAlert className="text-sm">{stale}</InlineAlert> : null}
        <div className="space-y-2">
          <p className="text-sm font-semibold break-words text-[var(--text)]">{approval.title}</p>
          {taskLabel(task) ? (
            <p className="text-xs text-[var(--text-muted)]">{taskLabel(task)}</p>
          ) : null}
          {approval.external ? (
            <ExternalActionCard approval={approval} />
          ) : approval.details.trim() ? (
            <SafeMarkdown content={approval.details} />
          ) : (
            <p className="text-sm text-[var(--text-muted)]">The agent gave no details.</p>
          )}
          <Link
            to={`/approvals/${approval.id}`}
            onClick={onClose}
            className="inline-flex min-h-11 items-center text-sm underline underline-offset-2 sm:min-h-0"
          >
            Open the approval
          </Link>
        </div>
        {stale ? null : (
          <ApprovalDecision
            companyId={companyId}
            approval={approval}
            agentName={agentName}
            initialChoice="approved"
            onDecided={onDecided}
            onStale={setStale}
          />
        )}
      </div>
    </Sheet>
  );
}

function AcknowledgeSheet({
  companyId,
  fault,
  onClose,
}: {
  companyId: CompanyId;
  fault: SpendFault;
  onClose: () => void;
}) {
  const acknowledge = useAcknowledgeSpendFault();
  const [error, setError] = useState<string | null>(null);

  async function confirm() {
    setError(null);
    try {
      await acknowledge.mutateAsync({ company_id: companyId });
      onClose();
    } catch (err) {
      setError(
        isApiError(err) && err.code === "conflict"
          ? "This fault was already acknowledged, maybe from another device."
          : formatErrorMessage(err, "Could not acknowledge the fault."),
      );
    }
  }

  return (
    <Sheet
      open
      onOpenChange={(open) => {
        if (!open && !acknowledge.isPending) onClose();
      }}
      title="Acknowledge the spend fault?"
    >
      <div className="space-y-4 text-sm">
        <p className="leading-relaxed text-[var(--text-secondary)]">
          Spend could not be recorded for this company, so no run can start. Acknowledging lets
          runs start again. The spend that was not recorded is not reconstructed and stays missing
          from this month&apos;s total. Raising a budget does not clear this.
        </p>
        {fault.detail ? (
          <p className="font-mono text-xs break-words text-[var(--text)]">{fault.detail}</p>
        ) : null}
        <p>
          <Link to="/activity" onClick={onClose} className="underline underline-offset-2">
            See what happened in Activity
          </Link>
        </p>
        {error ? <InlineAlert>{error}</InlineAlert> : null}
        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="ghost" disabled={acknowledge.isPending} onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" disabled={acknowledge.isPending} onClick={() => void confirm()}>
            {acknowledge.isPending ? "Acknowledging…" : "Confirm acknowledge"}
          </Button>
        </div>
      </div>
    </Sheet>
  );
}
