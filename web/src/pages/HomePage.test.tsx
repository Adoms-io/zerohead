import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Agent, AgentHold, Approval, Budget, Run, Task } from "../api/types";
import { ADA, renderInShell, UPDATE_STATUS, type RpcHandlers } from "../test/harness";
import { HomePage } from "./HomePage";

const ROUTES = [
  { index: true, element: <HomePage /> },
  { path: "approvals/:approvalId", element: <div>Approval page</div> },
  { path: "runs/:runId", element: <div>Run page</div> },
  { path: "tasks/:taskId", element: <div>Task page</div> },
  { path: "memory/proposals", element: <div>Proposals page</div> },
  { path: "connectors/:connectorId", element: <div>Connector page</div> },
];

const NOW = Date.now();
const BO: Agent = { ...ADA, id: "agent-2", name: "Bo", title: "Designer" };

const TASK: Task = {
  id: "task-14",
  number: 14,
  title: "Fix the login redirect",
  description: "",
  status: "in_progress",
  kind: "work",
  priority: "medium",
  project_id: null,
  assignee_agent_id: ADA.id,
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  blocked_by: [],
  status_version: 1,
  created_at: 1,
  updated_at: 1,
};

function run(id: string, status: Run["status"], extra: Partial<Run> = {}): Run {
  return {
    id,
    agent_id: ADA.id,
    task_id: TASK.id,
    status,
    started_at: NOW - 180_000,
    finished_at: status === "running" ? null : NOW - 60_000,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 180_000,
    updated_at: NOW - 60_000,
    ...extra,
  };
}

function approval(id: string, createdAt: number, extra: Partial<Approval> = {}): Approval {
  return {
    id,
    kind: "risky_step",
    title: `Run step ${id}`,
    details: "It changes the database.",
    agent_id: ADA.id,
    run_id: "run-0",
    task_id: TASK.id,
    blocked_task: false,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    created_at: createdAt,
    updated_at: createdAt,
    ...extra,
  };
}

const COMPANY_BUDGET: Budget = {
  id: "b-company",
  scope: "company",
  agent_id: null,
  limit_e7: 2_000_000_000,
  warn_percent: 80,
  hard_stop: true,
  reservation_e7: 5_000_000,
  created_at: 1,
  updated_at: 1,
};

async function home(handlers: RpcHandlers, serverApiLevel?: number) {
  return renderInShell({
    entry: "/",
    routes: ROUTES,
    handlers: { "tasks.list": () => ({ tasks: [TASK] }), ...handlers },
    ...(serverApiLevel !== undefined ? { serverApiLevel } : {}),
  });
}

const title = () => screen.getByRole("heading", { level: 1 });

afterEach(() => {
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-agents-state");
});

describe("Home", () => {
  it("shows counted spend, estimates and unpriced usage against the company limit", async () => {
    await home({
      "budgets.list": () => ({ budgets: [COMPANY_BUDGET] }),
      "costs.summary": () => ({
        rows: [{ agent_id: ADA.id, cost_e7: 450_000_000, estimated_cost_e7: 50_000_000,
          unpriced_input_tokens: 100, unpriced_output_tokens: 5 }],
      }),
    });
    const region = await screen.findByRole("region", { name: "Monthly spend" });
    expect(within(region).getByRole("link")).toHaveAttribute("href", "/budgets");
    expect(region).toHaveTextContent("$50.00");
    expect(region).toHaveTextContent("$150.00 remaining");
    expect(region).toHaveTextContent("Includes estimates");
    expect(region).toHaveTextContent("Unpriced usage excluded");
    expect(within(region).getByRole("progressbar")).toHaveAttribute("value", "25");
  });

  it("shows only whole cents remaining when the cost includes a fraction of a cent", async () => {
    await home({
      "budgets.list": () => ({ budgets: [COMPANY_BUDGET] }),
      "costs.summary": () => ({
        rows: [{ agent_id: ADA.id, cost_e7: 35_150_000, estimated_cost_e7: 0,
          unpriced_input_tokens: 0, unpriced_output_tokens: 0 }],
      }),
    });
    const region = await screen.findByRole("region", { name: "Monthly spend" });
    expect(region).toHaveTextContent("$3.52");
    expect(region).toHaveTextContent("$196.48 remaining");
  });

  it("does not show a zero price for exclusively unpriced usage", async () => {
    await home({
      "costs.summary": () => ({
        rows: [{ agent_id: ADA.id, cost_e7: 0, estimated_cost_e7: 0,
          unpriced_input_tokens: 100, unpriced_output_tokens: 5 }],
      }),
    });
    const region = await screen.findByRole("region", { name: "Monthly spend" });
    expect(region).toHaveTextContent("Unpriced");
    expect(region).not.toHaveTextContent("$0.00");
  });

  it("is quiet: one sentence, and what finished today with its cost", async () => {
    const { calls } = await home({
      "agents.list": () => ({ agents: [ADA] }),
      "runs.list": (p) => ({
        runs: p.unseen_failed
          ? []
          : [
              run("done-1", "succeeded", { cost_e7: 4_200_000, result_text: "Fixed. The cookie is cleared now.\n\nAll 14 tests pass." }),
              run("done-2", "succeeded"),
              run("done-3", "cancelled", { task_id: null }),
            ],
      }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("All quiet."));
    expect(screen.getByText("Nobody is working and nothing needs you.")).toBeInTheDocument();
    const finished = screen.getByRole("region", { name: "Finished today" });
    const rows = within(finished).getAllByRole("listitem");
    expect(rows[0]).toHaveTextContent("Ada finished Fix the login redirect");
    // Under it the agent's answer, from the run itself; at the right what it cost and when.
    expect(rows[0]).toHaveTextContent("Fixed. The cookie is cleared now. All 14 tests pass.");
    expect(rows[0]!.querySelector(".run-time")!.textContent).toMatch(/^\$0\.42 · \d\d:\d\d$/);
    // An unknown price is never shown as $0.
    expect(rows[1]).not.toHaveTextContent("$");
    // A row is a link to its task; there is no button on it.
    expect(within(rows[0]!).getByRole("link")).toHaveAttribute("href", "/tasks/task-14");
    expect(within(finished).queryByRole("link", { name: /^Open/ })).toBeNull();
    // A run that was stopped says so in the app's word, and one with no task opens the run.
    expect(rows[2]).toHaveTextContent("Ada's run was stopped");
    expect(within(rows[2]!).getByRole("link")).toHaveAttribute("href", "/runs/done-3");
    // No log is read for a finished row.
    expect(calls.some((c) => c.method === "runs.log")).toBe(false);
    expect(title().querySelector("u")).toBeNull();
    // The failed runs not yet seen are asked for with the new filter.
    expect(calls.some((c) => c.method === "runs.list" && c.params.unseen_failed === true)).toBe(true);
  });

  it("says when there are no agents yet, and that nothing finished today", async () => {
    await home({});
    expect(await screen.findByText(/You have no agents yet/)).toBeInTheDocument();
    expect(screen.getByText("Nothing has finished today.")).toBeInTheDocument();
  });

  it("is working: who works on what and the latest step in words, each row a link to its task", async () => {
    await home({
      "agents.list": () => ({ agents: [ADA, BO] }),
      "runs.list": (p) => ({ runs: p.unseen_failed ? [] : [run("run-1", "running")] }),
      "runs.log": () => ({
        entries: [
          { seq: 1, at: 1, event: { type: "started", pid: 42 } },
          { seq: 2, at: 2, event: { type: "text", text: "Reading the memory page\nLogin flow" } },
          { seq: 3, at: 3, event: { type: "usage", input_tokens: 1, output_tokens: 1, cost_e7: null } },
        ],
      }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("One agent is at work."));
    expect(screen.getByText("Nothing needs you right now.")).toBeInTheDocument();
    const running = screen.getByRole("region", { name: "Running now" });
    expect(running).toHaveTextContent("Ada is working on Fix the login redirect");
    // The latest step the agent took, in one line; pid and usage lines are never shown.
    expect(await within(running).findByText("Reading the memory page Login flow")).toBeInTheDocument();
    expect(running).toHaveTextContent("3 min");
    // The whole row opens the task: no Watch button.
    expect(within(running).getByRole("link")).toHaveAttribute("href", "/tasks/task-14");
    expect(within(running).queryByText("Watch")).toBeNull();
    expect(document.documentElement).toHaveAttribute("data-agents-state", "working");
    // Nothing finished and something is on the screen: "Finished today" is not drawn.
    expect(screen.queryByRole("region", { name: "Finished today" })).toBeNull();
  });

  it("says a file a run touches from the project's folder", async () => {
    await home({
      "agents.list": () => ({ agents: [ADA] }),
      "tasks.list": () => ({ tasks: [{ ...TASK, project_id: "proj-1" }] }),
      "projects.list": () => ({
        projects: [{ id: "proj-1", name: "Website", path: "/work/site", environment: "local", created_at: 1, updated_at: 1 }],
      }),
      "runs.list": (p) => ({ runs: p.unseen_failed ? [] : [run("run-1", "running")] }),
      "runs.log": () => ({
        entries: [{ seq: 1, at: 1, event: { type: "tool_call", name: "Edit", summary: "/work/site/src/auth/session.rs" } }],
      }),
    });
    const running = await screen.findByRole("region", { name: "Running now" });
    expect(await within(running).findByText("Changing src/auth/session.rs.")).toBeInTheDocument();
  });

  it("keeps what finished today on the screen while something needs you", async () => {
    await home({
      "agents.list": () => ({ agents: [ADA] }),
      "approvals.list": () => ({ approvals: [approval("ap-1", 10)] }),
      "runs.list": (p) => ({ runs: p.unseen_failed ? [] : [run("done-1", "succeeded")] }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("One thing needs you."));
    expect(screen.getByRole("region", { name: "Finished today" })).toHaveTextContent("Ada finished Fix the login redirect");
  });

  it("says a failed run once: its card, and not again under Finished today", async () => {
    const failed = run("failed-1", "failed", { seen_at: null });
    await home({
      "agents.list": () => ({ agents: [ADA] }),
      "runs.list": () => ({ runs: [failed] }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("One thing needs you."));
    expect(within(screen.getByRole("main")).getAllByText(/run on Fix the login redirect failed/)).toHaveLength(1);
    expect(screen.queryByRole("region", { name: "Finished today" })).toBeNull();
  });

  it("does not call a run finished while the approval it ended on waits for you", async () => {
    const asked = run("asked-1", "succeeded", { result_text: "Approval requested." });
    const other = run("done-1", "succeeded", { agent_id: BO.id, task_id: null, result_text: "Redrew the footer." });
    await home({
      "agents.list": () => ({ agents: [ADA, BO] }),
      "approvals.list": () => ({ approvals: [approval("ap-1", 10, { run_id: "asked-1" })] }),
      "runs.list": (p) => ({ runs: p.unseen_failed ? [] : [asked, other] }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("One thing needs you."));
    // The request is the card; the run that asked it is not a second line that says "finished".
    expect(screen.getByRole("region", { name: "What needs you" })).toHaveTextContent("Ada asks: Run step ap-1.");
    const finished = screen.getByRole("region", { name: "Finished today" });
    expect(within(finished).getAllByRole("listitem")).toHaveLength(1);
    expect(finished).toHaveTextContent("Bo finished a run");
    expect(finished).not.toHaveTextContent("Ada finished");
    expect(finished).not.toHaveTextContent("Approval requested.");
  });

  it("does not let a run that is a card take one of the five places under Finished today", async () => {
    const asked = run("asked-1", "succeeded", { finished_at: NOW - 1_000 });
    const others = [1, 2, 3, 4, 5].map((n) =>
      run(`done-${n}`, "succeeded", { agent_id: BO.id, task_id: null, finished_at: NOW - n * 60_000 }),
    );
    await home({
      "agents.list": () => ({ agents: [ADA, BO] }),
      "approvals.list": () => ({ approvals: [approval("ap-1", 10, { run_id: "asked-1" })] }),
      "runs.list": (p) => ({ runs: p.unseen_failed ? [] : [asked, ...others] }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("One thing needs you."));
    expect(within(screen.getByRole("region", { name: "Finished today" })).getAllByRole("listitem")).toHaveLength(5);
  });

  it("needs you: at most three cards, the first with the one filled button, then Show all", async () => {
    const user = userEvent.setup();
    const external = approval("ap-x", 5, {
      kind: "external_action",
      title: "Run echo on Stand-in",
      external: {
        connector_id: "c1",
        connector_name: "Stand-in",
        tool: "echo",
        exposed_name: "x_stand_echo",
        arguments_summary: "{}",
        arguments_digest: "d",
      },
    });
    await home({
      "agents.list": () => ({ agents: [ADA, BO] }),
      "approvals.list": () => ({ approvals: [approval("ap-2", 20), approval("ap-1", 10), external] }),
      "memory.proposals": () => ({
        proposals: [
          {
            id: "m1",
            path: "policies/refunds.md",
            content: "# Refund policy\n",
            author: { id: `agent:${BO.id}`, name: "Bo" },
            message: "",
            created_at: 1,
          },
        ],
      }),
      "runs.list": (p) => ({
        runs: p.unseen_failed
          ? [run("failed-1", "failed", { error: "exited with code 1: error: could not connect to the database\nerror: gave up" })]
          : [run("run-9", "running", { agent_id: BO.id, task_id: null })],
      }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("Five things need you."));
    expect(title().querySelector("u")).toHaveTextContent("Five things");
    expect(screen.getByText("Bo keeps working in the meantime.")).toBeInTheDocument();
    const region = screen.getByRole("region", { name: "What needs you" });
    let cards = region.querySelectorAll(".slip");
    expect(cards).toHaveLength(3);
    // Oldest approval first; an outside call names the connector and the tool.
    expect(cards[0]).toHaveTextContent("Ada asks: Run echo on Stand-in.");
    expect(cards[0]).toHaveTextContent("Calls echo on Stand-in.");
    expect(cards[1]).toHaveTextContent("Ada asks: Run step ap-1.");
    expect(cards[1]).toHaveTextContent("Task 14, Fix the login redirect.");
    expect(region.querySelectorAll(".btn-main")).toHaveLength(1);
    expect(cards[0]!.querySelector(".btn-main")).toHaveTextContent("Approve");
    expect(screen.queryByRole("region", { name: "Finished today" })).toBeNull();

    await user.click(within(region).getByRole("button", { name: "Show all 5" }));
    cards = region.querySelectorAll(".slip");
    expect(cards).toHaveLength(5);
    expect(cards[3]).toHaveTextContent("Bo wrote a memory page, Refund policy.");
    expect(within(cards[3] as HTMLElement).getByRole("link", { name: "Read it" })).toHaveAttribute("href", "/memory/proposals");
    expect(cards[4]).toHaveTextContent("Ada's run on Fix the login redirect failed.");
    // The failed card says why: when, then the first line of the error. Open goes to the task.
    expect(cards[4]!.querySelector(".slip-meta")!.textContent).toMatch(
      /^Failed .+ ago\. error: could not connect to the database$/,
    );
    expect(within(cards[4] as HTMLElement).getByRole("link", { name: "Open" })).toHaveAttribute("href", "/tasks/task-14");
    expect(region.querySelectorAll(".btn-main")).toHaveLength(1);
    // Look first opens the task, where the request is the lead.
    expect(within(cards[1] as HTMLElement).getByRole("link", { name: "Look first" })).toHaveAttribute("href", "/tasks/task-14");
    // A run with no task opens the run itself.
    expect(within(screen.getByRole("region", { name: "Running now" })).getByRole("link")).toHaveAttribute("href", "/runs/run-9");
  });

  it("approves only through the app's confirmation, with the details and an optional reason", async () => {
    const user = userEvent.setup();
    const store = { approvals: [approval("ap-1", 10)] };
    const { calls } = await home({
      "agents.list": () => ({ agents: [ADA] }),
      "approvals.list": () => ({ approvals: store.approvals }),
      "approvals.decide": (p) => {
        const decided = { ...store.approvals[0]!, status: "approved", decided_by: "user", decided_at: NOW, reason: (p.reason as string) ?? null };
        store.approvals = [];
        return { approval: decided };
      },
    });
    await user.click(await screen.findByRole("button", { name: "Approve" }));
    const dialog = await screen.findByRole("dialog", { name: "Approve this request?" });
    expect(within(dialog).getByText("It changes the database.")).toBeInTheDocument();
    expect(calls.some((c) => c.method === "approvals.decide")).toBe(false);
    await user.type(within(dialog).getByLabelText("Reason (optional)"), "Backups are fine");
    await user.click(within(dialog).getByRole("button", { name: "Confirm approval" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    // Home says what the decision did, as the approval's own page does.
    expect(await screen.findByTestId("home-decided")).toHaveTextContent(
      "Approved. Ada will run again once, and is shown your reason.",
    );
    expect(calls.find((c) => c.method === "approvals.decide")!.params).toMatchObject({
      approval_id: "ap-1",
      decision: "approved",
      reason: "Backups are fine",
    });
  });

  it("says a rejection made from Home in words too", async () => {
    const user = userEvent.setup();
    const store = { approvals: [approval("ap-1", 10)] };
    await home({
      "agents.list": () => ({ agents: [ADA] }),
      "approvals.list": () => ({ approvals: store.approvals }),
      "approvals.decide": () => {
        const decided = { ...store.approvals[0]!, status: "rejected", decided_by: "user", decided_at: NOW };
        store.approvals = [];
        return { approval: decided };
      },
    });
    await user.click(await screen.findByRole("button", { name: "Approve" }));
    const dialog = await screen.findByRole("dialog", { name: "Approve this request?" });
    await user.click(within(dialog).getByRole("button", { name: "Back" }));
    await user.click(within(dialog).getByRole("button", { name: "Reject" }));
    await user.click(within(dialog).getByRole("button", { name: "Confirm rejection" }));
    expect(await screen.findByTestId("home-decided")).toHaveTextContent("Rejected. Ada will run again once.");
  });

  it("raises an agent's own budget from its card", async () => {
    const user = userEvent.setup();
    const held: Agent = {
      ...BO,
      budget_blocked: true,
      holds: [{ type: "budget_reached", budget_id: "b-bo", scope: "agent" }],
    };
    await home({
      "agents.list": () => ({ agents: [ADA, held] }),
      "budgets.list": () => ({
        budgets: [{ ...COMPANY_BUDGET, id: "b-bo", scope: "agent", agent_id: BO.id, limit_e7: 200_000_000 }],
      }),
      "costs.summary": () => ({
        rows: [{ agent_id: BO.id, cost_e7: 200_000_000, estimated_cost_e7: 0, unpriced_input_tokens: 0, unpriced_output_tokens: 0 }],
      }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("One thing needs you."));
    const card = screen.getByText(/has used up its budget/).closest(".slip") as HTMLElement;
    expect(card).toHaveTextContent("Bo has used up its budget and is held.");
    expect(card).toHaveTextContent("$20.00 of $20.00 this month.");
    await user.click(within(card).getByRole("button", { name: "Raise budget" }));
    const dialog = await screen.findByRole("dialog", { name: "Raise Bo's budget" });
    expect(within(dialog).getByLabelText("Monthly limit (dollars)")).toHaveValue("20");
  });

  it("raises a team's budget from one line when the team is held by it", async () => {
    const user = userEvent.setup();
    const hold: AgentHold = { type: "budget_reached", budget_id: "b-design", scope: "team" };
    const design = { id: "team-design", name: "Design", created_at: 1, updated_at: 1 };
    const inTeam = (agent: Agent): Agent => ({ ...agent, team_id: design.id, budget_blocked: true, holds: [hold] });
    const { calls } = await home(
      {
        "agents.list": () => ({ agents: [inTeam(ADA), inTeam(BO)] }),
        "teams.list": () => ({ teams: [design] }),
        "budgets.list": () => ({
          budgets: [{ ...COMPANY_BUDGET, id: "b-design", scope: "team", team_id: design.id, limit_e7: 100_000_000 }],
        }),
        "costs.summary": () => ({
          rows: [
            { agent_id: ADA.id, cost_e7: 60_000_000, estimated_cost_e7: 0, unpriced_input_tokens: 0, unpriced_output_tokens: 0 },
            { agent_id: BO.id, cost_e7: 40_000_000, estimated_cost_e7: 0, unpriced_input_tokens: 0, unpriced_output_tokens: 0 },
          ],
        }),
        "budgets.set": () => ({ budget: COMPANY_BUDGET }),
      },
      23,
    );
    await waitFor(() => expect(title()).toHaveTextContent("One thing needs you."));
    const card = screen.getByText(/has used up its budget/).closest(".slip") as HTMLElement;
    expect(card).toHaveTextContent("Design has used up its budget, and its agents are held.");
    expect(card).toHaveTextContent("$10.00 of $10.00 this month.");
    await user.click(within(card).getByRole("button", { name: "Raise Design’s budget" }));
    const dialog = await screen.findByRole("dialog", { name: "Raise Design's budget" });
    const limit = within(dialog).getByLabelText("Monthly limit (dollars)");
    expect(limit).toHaveValue("10");
    await user.clear(limit);
    await user.type(limit, "20");
    await user.click(within(dialog).getByRole("button", { name: /save/i }));
    await waitFor(() =>
      expect(calls.find((c) => c.method === "budgets.set")?.params).toMatchObject({
        scope: "team",
        team_id: design.id,
        limit_e7: 200_000_000,
      }),
    );
  });

  it("is stopped by the company budget, with Raise budget as the way out", async () => {
    const user = userEvent.setup();
    const hold: AgentHold = { type: "budget_reached", budget_id: "b-company", scope: "company" };
    await home({
      "agents.list": () => ({ agents: [{ ...ADA, holds: [hold] }, { ...BO, holds: [hold] }] }),
      "budgets.list": () => ({ budgets: [COMPANY_BUDGET] }),
    });
    await waitFor(() => expect(title()).toHaveTextContent("Everything is stopped."));
    expect(title().querySelector("u")).toHaveTextContent("stopped");
    expect(screen.getByText(/\$200\.00 budget is spent, so no agent will start a run\./)).toBeInTheDocument();
    const region = screen.getByRole("region", { name: "What needs you" });
    expect(region).toHaveTextContent("Raise the monthly budget to start again.");
    await user.click(within(region).getByRole("button", { name: "Raise budget" }));
    expect(await screen.findByRole("dialog", { name: "Raise the company budget" })).toBeInTheDocument();
    expect(document.documentElement).toHaveAttribute("data-agents-state", "stopped");
  });

  it("is stopped by a spend fault, acknowledged only after a confirmation that links to Activity", async () => {
    const user = userEvent.setup();
    const { calls } = await home({
      "agents.list": () => ({ agents: [{ ...ADA, holds: [{ type: "spend_fault" }] }] }),
      "budgets.list": () => ({ budgets: [], fault: { raised_at: 1, detail: "disk full" } }),
      "budgets.acknowledge_fault": () => ({}),
    });
    await waitFor(() => expect(title()).toHaveTextContent("Everything is stopped."));
    await user.click(screen.getByRole("button", { name: "Acknowledge" }));
    const dialog = await screen.findByRole("dialog", { name: "Acknowledge the spend fault?" });
    expect(dialog).toHaveTextContent("Spend could not be recorded for this company");
    expect(within(dialog).getByRole("link", { name: "See what happened in Activity" })).toHaveAttribute("href", "/activity");
    expect(calls.some((c) => c.method === "budgets.acknowledge_fault")).toBe(false);
    await user.click(within(dialog).getByRole("button", { name: "Confirm acknowledge" }));
    await waitFor(() => expect(calls.some((c) => c.method === "budgets.acknowledge_fault")).toBe(true));
  });

  it("dispatches directly on Enter (defaulting to the sole active agent) and opens Add details with the draft", async () => {
    const user = userEvent.setup();
    const { calls } = await home({
      "agents.list": () => ({ agents: [ADA] }),
      "tasks.create": (p) => ({
        task: {
          ...TASK,
          id: "task-new",
          number: 25,
          title: String(p.title ?? ""),
          assignee_agent_id: (p.assignee_agent_id as string | undefined) ?? null,
        },
      }),
    });
    const input = await screen.findByLabelText("New task");
    await user.type(input, "Write the December changelog{Enter}");

    await waitFor(() => {
      expect(calls.some((c) => c.method === "tasks.create")).toBe(true);
    });
    const createCall = calls.find((c) => c.method === "tasks.create");
    expect(createCall?.params).toMatchObject({
      title: "Write the December changelog",
      assignee_agent_id: ADA.id,
      status: "todo",
      priority: "medium",
    });
    expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull();
    expect(await screen.findByRole("status")).toHaveTextContent("Task #25 given to Ada.");

    // Add details opens the New task sheet pre-filled without creating anything by itself.
    await user.type(input, "Detailed task");
    await user.click(screen.getByRole("button", { name: "Add details" }));
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect(within(dialog).getByLabelText("Title")).toHaveValue("Detailed task");
    expect(within(dialog).getByLabelText("Assignee")).toHaveValue(ADA.id);
    expect(calls.filter((c) => c.method === "tasks.create")).toHaveLength(1);
  });

  it("defaults Home quick dispatch to Unassigned when 2+ active agents exist", async () => {
    const user = userEvent.setup();
    const { calls } = await home({
      "agents.list": () => ({ agents: [ADA, BO] }),
      "tasks.create": (p) => ({
        task: {
          ...TASK,
          id: "task-multi",
          number: 26,
          title: String(p.title ?? ""),
          assignee_agent_id: (p.assignee_agent_id as string | undefined) ?? null,
        },
      }),
    });
    const selector = await screen.findByLabelText("Assign task to");
    expect(selector).toHaveValue("");

    await user.type(screen.getByLabelText("New task"), "Triage backlog{Enter}");
    await waitFor(() => expect(calls.some((c) => c.method === "tasks.create")).toBe(true));
    const firstCall = calls.find((c) => c.method === "tasks.create");
    expect(firstCall?.params).not.toHaveProperty("assignee_agent_id");
    expect(await screen.findByRole("status")).toHaveTextContent("Task #26 created (unassigned).");

    await user.selectOptions(selector, BO.id);
    await user.type(screen.getByLabelText("New task"), "Design polish{Enter}");
    await waitFor(() => expect(calls.filter((c) => c.method === "tasks.create")).toHaveLength(2));
    expect(calls.filter((c) => c.method === "tasks.create")[1]?.params).toMatchObject({
      title: "Design polish",
      assignee_agent_id: BO.id,
    });
  });

  it("leaves failed runs out on a computer older than the seen mark", async () => {
    // Level 1: no seen_at and no unseen_failed filter, so every failed run would look unseen.
    const { calls } = await home(
      {
        "agents.list": () => ({ agents: [ADA] }),
        "runs.list": () => ({ runs: [run("old-fail", "failed")] }),
      },
      1,
    );
    await waitFor(() => expect(title()).toHaveTextContent("All quiet."));
    expect(calls.some((c) => c.method === "runs.list" && c.params.unseen_failed)).toBe(false);
    expect(screen.queryByRole("region", { name: "What needs you" })).toBeNull();
  });

  describe("while new runs are held for an update", () => {
    const waiting = (runs_going: number) => ({
      ...UPDATE_STATUS,
      phase: { state: "waiting", version: "0.2.0" },
      runs_going,
    });

    it("says it, with one run and with several, and the agents' state is unchanged", async () => {
      const { emitInstall } = await home({ "agents.list": () => ({ agents: [ADA] }), "update.status": () => waiting(1) }, 8);
      const line = await screen.findByTestId("home-update-hold");
      expect(line).toHaveTextContent("Holding new runs to update zerohead. 1 run is still going.");
      await waitFor(() => expect(title()).toHaveTextContent("All quiet."));
      expect(document.documentElement.getAttribute("data-agents-state")).toBe("quiet");
      await emitInstall("update.changed", { status: waiting(2) });
      await waitFor(() =>
        expect(screen.getByTestId("home-update-hold")).toHaveTextContent(
          "Holding new runs to update zerohead. 2 runs are still going.",
        ),
      );
      await emitInstall("update.changed", { status: { ...UPDATE_STATUS, phase: { state: "idle" } } });
      await waitFor(() => expect(screen.queryByTestId("home-update-hold")).toBeNull());
    });

    it("keeps saying it while zerohead restarts and through the trial, in words that fit each", async () => {
      const { emitInstall } = await home({ "agents.list": () => ({ agents: [ADA] }), "update.status": () => waiting(0) }, 8);
      await screen.findByTestId("home-update-hold");
      await emitInstall("update.changed", {
        status: { ...UPDATE_STATUS, phase: { state: "restarting", version: "0.2.0" } },
      });
      await waitFor(() =>
        expect(screen.getByTestId("home-update-hold")).toHaveTextContent(
          "Holding new runs while zerohead restarts to update.",
        ),
      );
      await emitInstall("update.changed", {
        status: { ...UPDATE_STATUS, running: "0.2.0", phase: { state: "trial", version: "0.2.0" } },
      });
      await waitFor(() =>
        expect(screen.getByTestId("home-update-hold")).toHaveTextContent(
          "zerohead 0.2.0 has just started. New runs begin again in a moment.",
        ),
      );
      await emitInstall("update.changed", { status: { ...UPDATE_STATUS, phase: { state: "done", version: "0.2.0" } } });
      await waitFor(() => expect(screen.queryByTestId("home-update-hold")).toBeNull());
    });

    it("says nothing on a computer older than level 8", async () => {
      const { calls } = await home({ "agents.list": () => ({ agents: [ADA] }) }, 7);
      await waitFor(() => expect(title()).toHaveTextContent("All quiet."));
      expect(screen.queryByTestId("home-update-hold")).toBeNull();
      expect(calls.some((c) => c.method === "update.status")).toBe(false);
    });
  });

  it("shows an expired Composio account as needing the owner with a Reconnect link", async () => {
    await home(
      {
        "agents.list": () => ({ agents: [ADA] }),
        "connectors.list": () => ({
          connectors: [
            {
              id: "conn-gmail",
              kind: "composio",
              slug: "gmail",
              name: "Gmail",
              url: "",
              auth: { type: "none" },
              headers: {},
              enabled: true,
              approval: { type: "always" },
              preset: null,
              credential_set: false,
              composio: {
                toolkit: "gmail",
                version: "20260101_00",
                account_id: "ca-1",
                account_status: "expired",
              },
              created_at: 1,
              updated_at: 1,
            },
          ],
        }),
      },
      11,
    );
    await waitFor(() => expect(title()).toHaveTextContent("One thing needs you."));
    const needs = screen.getByRole("region", { name: "What needs you" });
    expect(within(needs).getByRole("listitem")).toHaveTextContent(
      "Gmail needs you to sign in again.",
    );
    const reconnect = within(needs).getByRole("link", { name: "Reconnect" });
    expect(reconnect).toHaveAttribute("href", "/connectors/conn-gmail");
  });
});
