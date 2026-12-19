import { heldTriggerSentence } from "../lib/triggers";
import { useMemo, useState, type ReactNode } from "react";
import { Link } from "react-router";
import { AlertTriangle, CircleAlert, ChevronDown, ChevronRight, X } from "lucide-react";
import {
  useAcknowledgeSpendFault,
  useAssistantThreads,
  useCostsSummary,
  useCreateTask,
  useDismissUpdateNotes,
  useKnownAgents,
  useProjects,
  useRunLog,
  useTasks,
  useUpdateStatus,
  useTaskTeams,
} from "../api/hooks";
import { useApi } from "../api/provider";
import { hasAgentProjects, hasSlashDispatch } from "../api/serverInfo";
import {
  isApiError,
  type AdapterKind,
  type Agent,
  type Approval,
  type Budget,
  type CompanyId,
  type Run,
  type SpendFault,
  type Task,
  type Team,
} from "../api/types";
import { AgentFace } from "../components/AgentFace";
import { ApproveSheet, taskLabel } from "../components/ApproveSheet";
import { ReleaseNotesView } from "../components/ReleaseNotesView";
import { Sheet } from "../components/Sheet";
import { BudgetForm } from "../components/spending/BudgetForm";
import { TaskCreateSheet } from "../components/TaskCreateForm";
import { TaskDockComposer } from "../components/TaskDockComposer";
import { Button, InlineAlert } from "../components/ui";
import {
  agoWords,
  asSentence,
  finishedToday,
  homeSentence,
  NEEDS_SHOWN,
  clockTime,
  proposalTitle,
  shortDuration,
  visibleNeeds,
  type NeedItem,
} from "../lib/agentsState";
import { formatErrorMessage } from "../lib/errors";
import { budgetStatus, totalCosts, utcMonthStart } from "../lib/governance";
import { AGENT_TOOLS_PATH, waitingWords } from "../lib/harness";
import { OPENROUTER_SETTINGS_PATH } from "../lib/openrouter";
import { formatProposalAuthor } from "../lib/memory";
import { deleteSummary, hireSummary } from "../lib/hiring";
import {
  canChangeUpdates,
  dismissLocalWhatsNew,
  holdSentence,
  localDismissedWhatsNew,
  shouldShowPostUpdateBanner,
} from "../lib/updates";
import { errorWords, latestStep } from "../lib/whatHappened";
import { E7_PER_DOLLAR, formatMoneyE7, sumE7 } from "../lib/money";
import { teamPeople } from "../lib/teams";
import { useAgentsState } from "../lib/useAgentsState";
import { useNow, useThisMonth } from "../lib/useNow";

type Dialog =
  | { type: "approve"; approval: Approval }
  | { type: "budget"; scope: "company" }
  | { type: "budget"; scope: "agent"; agent: Agent }
  | { type: "budget"; scope: "team"; team: Team; budget: Budget }
  | { type: "acknowledge"; fault: SpendFault }
  | { type: "task"; title: string; assigneeId: string; projectId: string | null | undefined }
  | null;

// Costs round up to cents. Round available funds down so the summary never
// claims a cent the owner cannot spend.
function remainingBudget(e7: number): string {
  const cent = E7_PER_DOLLAR / 100;
  if (e7 > 0 && e7 < cent) return "Less than $0.01 remaining";
  return formatMoneyE7(e7 - (e7 % cent)) + " remaining";
}

/**
 * Home: the inbox. One sentence says the agents' state, then what needs the owner (at most three
 * cards, then "Show all N"), what is running now, what finished today, and the box to write a task.
 */
export function HomePage() {
  const { activeCompanyId: companyId, connection, hosted, isRemote } = useApi();
  const state = useAgentsState(companyId);
  const { result } = state;
  const tasksQuery = useTasks(companyId);
  const assistantThreads = useAssistantThreads(companyId, { include_archived: true });
  const taskTeams = useTaskTeams(companyId);
  const projectsQuery = useProjects(companyId);
  const canAttachProjects = hasAgentProjects(connection.server);
  const monthRange = useThisMonth();
  const costsQuery = useCostsSummary(companyId, monthRange, "agent");
  const createTask = useCreateTask();
  const dismissNotes = useDismissUpdateNotes();
  const now = useNow(true, 30_000);
  // New runs are held while zerohead updates itself: said in a line; the agents' state is unchanged.
  const updateStatus = useUpdateStatus().data;
  const hold = holdSentence(updateStatus);
  const [localDismissedNotes, setLocalDismissedNotes] = useState(localDismissedWhatsNew);
  const [whatsNewOpen, setWhatsNewOpen] = useState(false);
  const [showAll, setShowAll] = useState(false);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [draft, setDraft] = useState("");
  const [createdTask, setCreatedTask] = useState<Task | null>(null);
  // What the owner's last decision on Home did, said until they leave Home.
  const [decided, setDecided] = useState<string | null>(null);

  const agentsById = useMemo(() => new Map(state.agents.map((a) => [a.id, a])), [state.agents]);
  const tasksById = useMemo(
    () => new Map((tasksQuery.data ?? []).map((t) => [t.id, t])),
    [tasksQuery.data],
  );
  const chatAgentByThread = useMemo(
    () => new Map((assistantThreads.data ?? []).map((t) => [t.id, t.agent_id])),
    [assistantThreads.data],
  );
  const chatHrefFor = (taskId: string | null | undefined) => {
    if (!taskId) return null;
    const agentId = chatAgentByThread.get(taskId);
    return agentId ? `/assistants/${agentId}/${taskId}` : null;
  };
  const known = useKnownAgents(companyId).data;
  const namesById = useMemo(
    () => new Map((known ?? state.agents).map((a) => [a.id, a.name])),
    [known, state.agents],
  );
  const nameOf = (id: string) => namesById.get(id) ?? "An agent";
  const projectPaths = useMemo(
    () => new Map((projectsQuery.data ?? []).map((p) => [p.id as string, p.path])),
    [projectsQuery.data],
  );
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
        You have no agents yet. Add one on{" "}
        <Link to="/agents" state={{ openNewAgent: true }} className="underline underline-offset-2">
          Team
        </Link>,
        then give it a task.
      </>
    );
  }

  const companyBudget = state.budgets.budgets.find((b) => b.scope === "company");
  const totals = costsQuery.data ? totalCosts(costsQuery.data) : null;
  const monthly = companyBudget && totals ? budgetStatus(companyBudget, totals.countedE7) : null;
  const spentByAgent = (agentId: string): number | null => {
    const row = costsQuery.data?.find((r) => r.agent_id === agentId);
    return row ? sumE7([row.cost_e7, row.estimated_cost_e7]) : null;
  };
  const budgetOf = (agentId: string): Budget | undefined =>
    state.budgets.budgets.find((b) => b.scope === "agent" && b.agent_id === agentId);

  const shown = result ? visibleNeeds(result.needs, showAll) : [];
  // A run that is a card above is not said a second time below: one that failed and still needs
  // the owner, and one that ended by asking for an approval that still waits (it has not finished
  // the task; it waits for the answer).
  const carded = new Set(
    result?.needs.flatMap((n) =>
      n.kind === "failed_run" ? [n.run.id] : n.kind === "approval" ? [n.approval.run_id] : [],
    ),
  );
  const done = result ? finishedToday(state.runs.filter((run) => !carded.has(run.id)), now) : [];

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
      case "tool_not_connected": {
        const { tool, agents, runs } = item;
        return (
          <Slip
            say={
              <>
                <b>{tool.label}</b> is not connected.
              </>
            }
            meta={`${waitingWords(tool.label, agents, runs)} ${
              tool.state === "not_installed" ? "Install it first, then connect it." : ""
            }`.trim()}
          >
            <Link to={AGENT_TOOLS_PATH} className={main}>
              Open Agent tools
            </Link>
          </Slip>
        );
      }
      case "openrouter_key_missing": {
        const { agents, runs } = item;
        return (
          <Slip say={<b>OpenRouter key is not set</b>} meta={waitingWords("OpenRouter", agents, runs, "add a key")}>
            <Link to={OPENROUTER_SETTINGS_PATH} className={main}>
              Add key
            </Link>
          </Slip>
        );
      }
      case "approval": {
        const { approval } = item;
        const task = approval.task_id ? tasksById.get(approval.task_id) : undefined;
        const where = approval.external
          ? `Calls ${approval.external.tool} on ${approval.external.connector_name}. `
          : approval.hire
            ? `${hireSummary(approval.hire)} `
            : approval.delete
            ? `${deleteSummary(approval.delete)} `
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
            <Link
              to={
                chatHrefFor(approval.task_id) ??
                (task ? `/tasks/${task.id}` : `/approvals/${approval.id}`)
              }
              className="btn btn-plain"
            >
              Look first
            </Link>
          </Slip>
        );
      }
      case "team_task": {
        const { task, team } = item;
        return (
          <Slip
            say={
              <>
                Pick an agent in <b>{team.name}</b>.
              </>
            }
            meta={`${taskLabel(task)} was given to the team, and nobody above it can pick who does it.`}
          >
            <Link to={`/tasks/${task.id}`} className={main}>
              Pick an agent
            </Link>
          </Slip>
        );
      }
      case "composio_expired": {
        const { connector } = item;
        return (
          <Slip
            say={
              <>
                <b>{connector.name}</b> needs you to sign in again.
              </>
            }
            meta="Calls to this app fail until you reconnect your account."
          >
            <Link to={`/connectors/${connector.id}`} className={main}>
              Reconnect
            </Link>
          </Slip>
        );
      }
      case "trigger_held": {
        const { trigger, appName } = item;
        return (
          <Slip
            say={heldTriggerSentence(trigger, appName)}
            meta={
              trigger.resume === "owner"
                ? "It keeps recording events and creates no task until you let it."
                : "It keeps recording events and creates tasks again when the hour or day turns."
            }
          >
            <Link to={`/connectors/${trigger.connector_id}`} className={main}>
              Look
            </Link>
          </Slip>
        );
      }
      case "held_team": {
        const { team, budget } = item;
        const spent = sumE7(
          teamPeople(team.id, state.agents, state.teams).map((a) => spentByAgent(a.id) ?? 0),
        );
        return (
          <Slip
            say={
              <>
                <b>{team.name}</b> has used up its budget, and its agents are held.
              </>
            }
            meta={`${formatMoneyE7(spent)} of ${formatMoneyE7(budget.limit_e7)} this month. No new run starts for them until you raise ${team.name}'s budget or the month ends.`}
          >
            <button
              type="button"
              className={main}
              onClick={() => setDialog({ type: "budget", scope: "team", team, budget })}
            >
              Raise {team.name}&rsquo;s budget
            </button>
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
        const ownerId = state.proposalAgent(proposal.id);
        const readers = ownerId ? (agentsById.get(ownerId)?.name ?? "its agent") : "agents";
        return (
          <Slip
            say={
              <>
                <b>{formatProposalAuthor(proposal.author, agentsById)}</b> wrote a memory page,{" "}
                {proposalTitle(proposal)}.
              </>
            }
            meta={`It waits for your review before ${readers} can read it.`}
          >
            <Link to={state.proposalHref(proposal.id)} className={main}>
              Read it
            </Link>
          </Slip>
        );
      }
      case "failed_run": {
        const { run } = item;
        const task = run.task_id ? tasksById.get(run.task_id) : undefined;
        // Why it failed, in the program's own first line: the card says it before it is opened.
        const why = errorWords(run.error).first;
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
                {agoWords(run.finished_at ?? run.updated_at, now)}.{why ? ` ${why}` : ""}
              </>
            }
          >
            <Link
              to={chatHrefFor(run.task_id) ?? (task ? `/tasks/${task.id}` : `/runs/${run.id}`)}
              className={main}
            >
              Open
            </Link>
          </Slip>
        );
      }
    }
  }

  const showWhatsNew = shouldShowPostUpdateBanner(
    updateStatus,
    connection.server,
    localDismissedNotes,
  );

  async function dismissWhatsNew() {
    if (!updateStatus) return;
    const version = updateStatus.running;
    if (!canChangeUpdates({ hosted, isRemote })) {
      dismissLocalWhatsNew(version);
      setLocalDismissedNotes(version);
      setWhatsNewOpen(false);
      return;
    }
    try {
      await dismissNotes.mutateAsync(version);
      setWhatsNewOpen(false);
    } catch {
      dismissLocalWhatsNew(version);
      setLocalDismissedNotes(version);
      setWhatsNewOpen(false);
    }
  }

  return (
    <div className="home overview">
      <div className="home-body">
        <div className="col">
          <header className="overview-heading">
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
            {hold ? (
              <p className="sub" role="status" data-testid="home-update-hold">
                {hold}
              </p>
            ) : null}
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

          {showWhatsNew && updateStatus?.installed_notes ? (
            <section className="whats-new" aria-label="What's new" data-testid="home-whats-new">
              <div className="whats-new-row">
                <p className="whats-new-title">
                  Updated to {updateStatus.running} —{" "}
                  <button
                    type="button"
                    className="whats-new-toggle"
                    aria-expanded={whatsNewOpen}
                    onClick={() => setWhatsNewOpen((v) => !v)}
                  >
                    {whatsNewOpen ? (
                      <ChevronDown className="whats-new-chevron" aria-hidden="true" />
                    ) : (
                      <ChevronRight className="whats-new-chevron" aria-hidden="true" />
                    )}
                    What&apos;s new
                  </button>
                </p>
                <button
                  type="button"
                  className="whats-new-dismiss"
                  aria-label={`Dismiss what's new for ${updateStatus.running}`}
                  disabled={dismissNotes.isPending}
                  onClick={() => void dismissWhatsNew()}
                >
                  <X className="icon" aria-hidden="true" />
                </button>
              </div>
              {whatsNewOpen ? (
                <div className="whats-new-body" data-testid="home-whats-new-body">
                  <ReleaseNotesView entries={updateStatus.installed_notes} />
                </div>
              ) : null}
            </section>
          ) : null}

          {result && result.needs.length > 0 ? (
            <section aria-label="What needs you">
              <h2 className="label">Needs your attention</h2>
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

          <div className="overview-summary">
            {result && result.running.length > 0 ? (
              <section aria-labelledby="running-now">
                <h2 className="label" id="running-now">
                  Running now
                </h2>
                <ul className="rows-end">
                  {result.running.map((run) => {
                    const task = run.task_id ? tasksById.get(run.task_id) : undefined;
                    return (
                      <RunningRow
                        key={run.id}
                        companyId={companyId}
                        run={run}
                        name={nameOf(run.agent_id)}
                        adapter={agentsById.get(run.agent_id)?.adapter ?? null}
                        task={task}
                        chatHref={chatHrefFor(run.task_id)}
                        projectPath={projectPaths.get(task?.project_id ?? "") ?? null}
                        now={now}
                      />
                    );
                  })}
                </ul>
              </section>
            ) : null}

            {result && totals && (companyBudget || totals.countedE7 > 0 || totals.hasUnpriced) ? (
              <section aria-labelledby="monthly-spend">
                <h2 className="label" id="monthly-spend">Monthly spend</h2>
                <Link className="monthly-spend" to="/budgets">
                  <strong>
                    {totals.hasUnpriced && !totals.countedE7 ? "Unpriced" : formatMoneyE7(totals.countedE7)}
                  </strong>
                  {companyBudget && monthly ? (
                    <>
                      <span>of {formatMoneyE7(companyBudget.limit_e7)} company budget</span>
                      <progress aria-label="Company budget used" max={100} value={Math.min(100, monthly.percent)} />
                      <span>
                        {monthly.blocksNewRuns
                          ? "New runs held"
                          : monthly.level === "over"
                            ? "Limit reached"
                            : remainingBudget(monthly.remainingE7)}
                      </span>
                    </>
                  ) : null}
                  {totals.hasEstimated ? <span>Includes estimates</span> : null}
                  {totals.hasUnpriced ? <span>Unpriced usage excluded</span> : null}
                </Link>
              </section>
            ) : null}
          </div>

          {/* What finished stays on the screen whatever else is on it; the note that nothing
              finished is said only when the screen would otherwise be empty. */}
          {result && (done.length > 0 || (result.needs.length === 0 && result.running.length === 0)) ? (
            <section aria-labelledby="finished-today">
              <h2 className="label" id="finished-today">
                Finished today
              </h2>
              {done.length === 0 ? (
                <p className="home-note">Nothing has finished today.</p>
              ) : (
                <ul className="rows-end">
                  {done.map((run) => (
                    <FinishedRow
                      key={run.id}
                      run={run}
                      name={nameOf(run.agent_id)}
                      task={run.task_id ? tasksById.get(run.task_id) : undefined}
                      chatHref={chatHrefFor(run.task_id)}
                      now={now}
                    />
                  ))}
                </ul>
              )}
            </section>
          ) : null}
        </div>
      </div>

      <TaskDockComposer
        companyId={companyId}
        slashEnabled={hasSlashDispatch(connection.server)}
        inputId="home-new-task"
        label="New task"
        placeholder="Write a task for your company"
        draft={draft}
        onDraftChange={setDraft}
        agents={state.agents}
        teams={taskTeams}
        canAttachProjects={canAttachProjects}
        projects={projectsQuery.data ?? []}
        createdTask={createdTask}
        isPending={createTask.isPending}
        onCreateTask={(params) => createTask.mutateAsync(params)}
        onOpenDetails={({ title, assigneeId, projectId }) =>
          setDialog({ type: "task", title, assigneeId, projectId })
        }
      />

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
              : dialog.scope === "team"
                ? `Raise ${dialog.team.name}'s budget`
                : `Raise ${dialog.agent.name}'s budget`
          }
        >
          <BudgetForm
            companyId={companyId}
            scope={dialog.scope}
            {...(dialog.scope === "agent" ? { agentId: dialog.agent.id } : {})}
            {...(dialog.scope === "team" ? { teamId: dialog.team.id } : {})}
            subject={
              dialog.scope === "company"
                ? "the whole company"
                : dialog.scope === "team"
                  ? dialog.team.name
                  : dialog.agent.name
            }
            budget={
              dialog.scope === "company"
                ? state.budgets.budgets.find((b) => b.scope === "company")
                : dialog.scope === "team"
                  ? dialog.budget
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
        <TaskCreateSheet
          title="New task"
          companyId={companyId}
          agents={state.agents}
          teams={taskTeams}
          projects={projectsQuery.data ?? []}
          tasks={tasksQuery.data ?? []}
          defaultTitle={dialog.title}
          defaultAssigneeId={dialog.assigneeId}
          defaultProjectId={dialog.projectId}
          canAttachProjects={canAttachProjects}
          submitting={createTask.isPending}
          onSubmit={(params) => createTask.mutateAsync(params)}
          onCreated={(task) => {
            setDraft("");
            close();
            setCreatedTask(task);
          }}
          onCancel={close}
        />
      ) : null}
    </div>
  );
}

function Slip({ say, meta, children }: { say: ReactNode; meta: ReactNode; children: ReactNode }) {
  return (
    <div className="slip">
      <CircleAlert className="slip-icon" aria-hidden="true" />
      <div className="slip-body">
        <p className="slip-say">{say}</p>
        <p className="slip-meta">{meta}</p>
      </div>
      <div className="slip-acts">{children}</div>
    </div>
  );
}

/** A row is a link (plan/17 §4): the whole line opens the chat, task, or run when it has none. */
function rowHref(run: Run, task: Task | undefined, chatHref?: string | null): string {
  if (chatHref) return chatHref;
  return task ? `/tasks/${task.id}` : `/runs/${run.id}`;
}

function RunningRow({
  companyId,
  run,
  name,
  adapter,
  task,
  chatHref,
  projectPath,
  now,
}: {
  companyId: CompanyId;
  run: Run;
  name: string;
  adapter: AdapterKind | null;
  task: Task | undefined;
  chatHref?: string | null;
  projectPath: string | null;
  now: number;
}) {
  const log = useRunLog(companyId, run.id);
  // The same words as the task's page ("What happened"), so both say the same thing.
  const step = latestStep(log.data, { adapter, projectPath });
  return (
    <li>
      <Link to={rowHref(run, task, chatHref)} className="run-row run-link">
        <AgentFace name={name} ring="working" small />
        <div className="run-body">
          <p className="run-title">
            <b>{name}</b> is working{task ? ` on ${task.title}` : ""}
          </p>
          <p className="run-last">{step}</p>
        </div>
        <span className="run-time">{shortDuration(run.started_at ?? run.created_at, now)}</span>
      </Link>
    </li>
  );
}

const ENDED: Record<string, string> = {
  failed: "failed",
  cancelled: "was stopped",
  timed_out: "timed out",
};

function FinishedRow({
  run,
  name,
  task,
  chatHref,
  now,
}: {
  run: Run;
  name: string;
  task: Task | undefined;
  chatHref?: string | null;
  now: number;
}) {
  const ended = ENDED[run.status];
  // An unknown price is said as nothing, never as $0.
  const cost =
    run.cost_e7 != null
      ? formatMoneyE7(run.cost_e7)
      : run.estimated_cost_e7 != null
        ? `Estimated ${formatMoneyE7(run.estimated_cost_e7)}`
        : null;
  const at = clockTime(run.finished_at ?? run.updated_at, now);
  const failed = run.status === "failed" || run.status === "timed_out";
  // Under the title: the agent's answer, or the first line of why it failed.
  const under = failed ? errorWords(run.error).first : ended ? "" : (run.result_text?.trim() ?? "");
  return (
    <li>
      <Link to={rowHref(run, task, chatHref)} className="run-row run-link">
        <AgentFace name={name} small />
        <div className="run-body">
          <p className="run-title">
            {ended ? (
              <>
                <b>{name}</b>&apos;s run{task ? ` on ${task.title}` : ""} {ended}
              </>
            ) : task ? (
              <>
                <b>{name}</b> finished {task.title}
              </>
            ) : (
              <>
                <b>{name}</b> finished a run
              </>
            )}
          </p>
          {under ? (
            <p className="run-last">
              {failed ? <AlertTriangle className="alert-icon" aria-hidden="true" /> : null}
              {under}
            </p>
          ) : null}
        </div>
        <span className="run-time">{cost ? `${cost} · ${at}` : at}</span>
      </Link>
    </li>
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
