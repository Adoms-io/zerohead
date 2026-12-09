import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type {
  Agent,
  Budget,
  BudgetIncident,
  CostSummaryRow,
  UsageWindow,
} from "../api/types";
import { SPEND_FAULT_HOLD_REASON } from "../lib/governance";
import { SpendLayout } from "../components/spending/SpendLayout";
import { ADA, renderInShell, RpcFailure, type RpcHandlers } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { AgentsPage } from "./AgentsPage";
import { BudgetsPage } from "./BudgetsPage";
import { CostsPage } from "./CostsPage";
import { RunDetailPage } from "./RunDetailPage";
import { UsagePage } from "./UsagePage";

const BOB: Agent = { ...ADA, id: "agent-2", name: "Bob", title: "Intern", reports_to: "agent-1" };

function budget(partial: Partial<Budget> = {}): Budget {
  return {
    id: "b-company",
    scope: "company",
    agent_id: null,
    limit_e7: 100_000_000, // $10
    warn_percent: 80,
    hard_stop: true,
    reservation_e7: 5_000_000,
    created_at: 1,
    updated_at: 1,
    ...partial,
  };
}

const ROUTES = [
  {
    element: <SpendLayout />,
    children: [
      { path: "budgets", element: <BudgetsPage /> },
      { path: "budgets/costs", element: <CostsPage /> },
      { path: "usage", element: <UsagePage /> },
    ],
  },
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "runs/:runId", element: <RunDetailPage /> },
];

function row(partial: Partial<CostSummaryRow>): CostSummaryRow {
  return {
    agent_id: "agent-1",
    cost_e7: 0,
    estimated_cost_e7: 0,
    unpriced_input_tokens: 0,
    unpriced_output_tokens: 0,
    ...partial,
  };
}

function incident(partial: Partial<BudgetIncident> = {}): BudgetIncident {
  return {
    id: "inc-1",
    budget_id: "b-company",
    budget_scope: "company",
    budget_agent_id: null,
    agent_id: null,
    kind: "warning",
    month: "2026-11",
    spend_e7: 8_000_000,
    limit_e7: 10_000_000,
    reservation_e7: 5_000_000,
    created_at: 1000,
    ...partial,
  };
}

function handlers(extra: RpcHandlers = {}): RpcHandlers {
  return {
    "agents.list": () => ({ agents: [ADA, BOB] }),
    ...extra,
  };
}

describe("Budgets screen", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  it("shows this month's priced spend against the budget with the warning point marked, per company and per agent", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({
          budgets: [
            budget(),
            budget({ id: "b-bob", scope: "agent", agent_id: "agent-2", limit_e7: 20_000_000, warn_percent: 50 }),
          ],
        }),
        "costs.summary": () => ({
          rows: [
            row({ agent_id: "agent-1", cost_e7: 30_000_000 }),
            row({ agent_id: "agent-2", cost_e7: 15_000_000 }),
          ],
        }),
      }),
    });

    expect(await screen.findByTestId("company-spent")).toHaveTextContent("$4.50");
    const company = screen.getByRole("progressbar", { name: /Company budget: \$4\.50 of \$10\.00/ });
    expect(company).toHaveAttribute("aria-valuenow", "45");
    const bob = screen.getByRole("progressbar", { name: /Bob's budget: \$1\.50 of \$2\.00/ });
    expect(bob).toHaveAttribute("aria-valuenow", "75");
    // The warning point is a mark on the bar, at the configured percent.
    expect(within(company).getByTestId("budget-warn-mark")).toHaveStyle({ left: "80%" });
    expect(within(bob).getByTestId("budget-warn-mark")).toHaveStyle({ left: "50%" });
    // Over the warning point is said in words, not only by colour.
    expect(screen.getByText(/Warning point reached · 75%/)).toBeInTheDocument();
    expect(screen.getByText(/Within budget · 45%/)).toBeInTheDocument();
    expect(screen.getByText("warns at 80% · stops runs at the limit")).toBeInTheDocument();
  });

  it("says why a budget that looks fine still holds runs: what is left is less than the amount held back", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({
          budgets: [budget({ limit_e7: 6_000_000, reservation_e7: 5_000_000 })], // $0.60 limit, $0.50 held back
        }),
        "costs.summary": () => ({ rows: [row({ cost_e7: 3_000_000 })] }), // $0.30 spent
        "agents.list": () => ({ agents: [{ ...ADA, budget_blocked: true, hold_reason: "monthly budget reached" }] }),
      }),
    });
    expect(await screen.findByText(/Within budget · 50%/)).toBeInTheDocument();
    const why = screen.getByTestId("budget-blocks-runs");
    expect(why).toHaveTextContent(
      "$0.30 is left, which is less than the $0.50 held back per run, so no new run starts. Raise the limit or lower the amount held back.",
    );
    expect(screen.getByText(/or lower the amount held back per run\./)).toBeInTheDocument();
  });

  it("does not say it when the budget has room for another run", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({ budgets: [budget()] }),
        "costs.summary": () => ({ rows: [row({ cost_e7: 3_000_000 })] }),
      }),
    });
    await screen.findByText(/Within budget/);
    expect(screen.queryByTestId("budget-blocks-runs")).toBeNull();
  });

  it("says 'over the limit' in words when the budget is spent", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({ budgets: [budget()] }),
        "costs.summary": () => ({ rows: [row({ cost_e7: 120_000_000 })] }),
      }),
    });
    expect(await screen.findByText(/Over the limit · 120%/)).toBeInTheDocument();
    // The bar itself is capped at full.
    expect(screen.getByRole("progressbar", { name: /Company budget/ })).toHaveAttribute("aria-valuenow", "100");
  });

  it("shows unpriced usage as tokens beside the dollars, never as $0.00, and says once that it is left out", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "costs.summary": () => ({
          rows: [
            row({ agent_id: "agent-1", cost_e7: 0, unpriced_input_tokens: 1200, unpriced_output_tokens: 340 }),
            row({ agent_id: "agent-2", cost_e7: 25_000_000, unpriced_input_tokens: 5, unpriced_output_tokens: 6 }),
          ],
        }),
      }),
    });
    // Priced spend is only Bob's $2.50.
    expect(await screen.findByTestId("company-spent")).toHaveTextContent("$2.50");
    const notes = screen.getAllByText(/has no price reported/i);
    expect(notes).toHaveLength(1);
    expect(notes[0]).toHaveTextContent("1,205 input and 346 output tokens");
    expect(notes[0]).toHaveTextContent(/never as \$0\.00/);
    expect(notes[0]).toHaveTextContent(/not counted in any dollar total or budget/);

    const adaCard = screen.getByRole("link", { name: "Ada" }).closest("li")!;
    expect(adaCard).toHaveTextContent("no price reported: 1,200 in / 340 out tokens");
    // Ada has no priced usage: the card says so instead of "$0.00".
    expect(adaCard).toHaveTextContent("no priced usage");
    expect(adaCard).not.toHaveTextContent("$0.00");
  });

  it("lists budget incidents from budgets.incidents with amounts, budget scope, and Load older", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({
          budgets: [budget(), budget({ id: "b-bob", scope: "agent", agent_id: "agent-2" })],
        }),
        "budgets.incidents": (params) =>
          params.before === "i2"
            ? {
                incidents: [
                  incident({
                    id: "i3",
                    budget_id: "b-company",
                    budget_scope: "company",
                    agent_id: "agent-1",
                    kind: "blocked",
                    month: "2026-10",
                    spend_e7: 6_000_000,
                    limit_e7: 10_000_000,
                    reservation_e7: 5_000_000,
                    created_at: 500,
                  }),
                ],
              }
            : {
                incidents: [
                  incident({
                    id: "i1",
                    budget_id: "b-bob",
                    budget_scope: "agent",
                    budget_agent_id: "agent-2",
                    agent_id: "agent-2",
                    kind: "stop",
                    month: "2026-11",
                    spend_e7: 20_000_000,
                    limit_e7: 20_000_000,
                    created_at: 2000,
                  }),
                  incident({
                    id: "i2",
                    budget_id: "b-company",
                    budget_scope: "company",
                    kind: "warning",
                    month: "2026-11",
                    spend_e7: 80_000_000,
                    limit_e7: 100_000_000,
                    created_at: 1000,
                  }),
                ],
                next_before: "i2",
              },
      }),
    });
    const section = await screen.findByRole("region", { name: "Budget incidents" });
    const items = within(section).getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(items[0]).toHaveTextContent("Limit reached: runs stopped");
    expect(items[0]).toHaveTextContent("Bob's budget");
    expect(items[0]).toHaveTextContent("$2.00 of $2.00 limit");
    expect(items[0]).toHaveTextContent("2026-11");
    expect(items[1]).toHaveTextContent("Warning point reached");
    expect(items[1]).toHaveTextContent("Company budget");
    expect(items[1]).toHaveTextContent("$8.00 of $10.00 limit");
    // Does not read activity.list for incidents.
    expect(calls.some((c) => c.method === "activity.list")).toBe(false);

    await user.click(within(section).getByRole("button", { name: "Load older" }));
    await waitFor(() => expect(within(section).getAllByRole("listitem")).toHaveLength(3));
    const third = within(section).getAllByRole("listitem")[2]!;
    expect(third).toHaveTextContent("Run blocked by the budget");
    expect(third).toHaveTextContent("$0.60 of $1.00 limit ($0.50 held back per run)");
    expect(third).toHaveTextContent("Ada held");
    expect(within(section).queryByRole("button", { name: "Load older" })).toBeNull();
  });

  it("an agent held by its budget says which budget holds it on the spending screen too", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "agents.list": () => ({
          agents: [
            {
              ...ADA,
              budget_blocked: true,
              hold_reason: "monthly budget reached",
              holds: [{ type: "budget_reached", budget_id: "b-company", scope: "company" }],
            },
          ],
        }),
      }),
    });
    expect(
      await screen.findByText(/Held by the company monthly budget\. No new run starts for this agent\./),
    ).toBeInTheDocument();
  });

  it("shows estimates separately from priced spend, explains where they come from, and counts them against the budget bar", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({ budgets: [budget({ limit_e7: 10_000_000 })] }), // $1.00 limit
        "costs.summary": () => ({
          rows: [row({ agent_id: "agent-1", cost_e7: 3_000_000, estimated_cost_e7: 5_000_000 })],
        }),
      }),
    });
    expect(await screen.findByTestId("company-spent")).toHaveTextContent("$0.30");
    expect(screen.getByTestId("company-estimated")).toHaveTextContent("+ $0.50 estimated");
    expect(screen.getByTestId("estimates-notice")).toHaveTextContent(
      /runs that ended without reporting usage/i,
    );
    // Bar counts $0.30 + $0.50 = $0.80 of $1.00 (80% -> warning).
    const bar = screen.getByRole("progressbar", { name: /Company budget: \$0\.80 of \$1\.00/ });
    expect(bar).toHaveAttribute("aria-valuenow", "80");
    expect(screen.getByText(/Warning point reached · 80%/)).toBeInTheDocument();
  });

  it("says 'no priced usage' instead of $0.00 on the company card when all usage is unpriced", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "costs.summary": () => ({
          rows: [row({ agent_id: "agent-1", cost_e7: 0, unpriced_input_tokens: 400, unpriced_output_tokens: 50 })],
        }),
      }),
    });
    const spent = await screen.findByTestId("company-spent");
    expect(spent).toHaveTextContent("no priced usage");
    expect(spent).not.toHaveTextContent("$0.00");
  });

  it("renders a full striped over-limit bar for a $0.00 budget with $0.00 spent", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({ budgets: [budget({ limit_e7: 0 })] }),
        "costs.summary": () => ({ rows: [] }),
      }),
    });
    const bar = await screen.findByRole("progressbar", { name: /Company budget: \$0\.00 of \$0\.00/ });
    expect(bar).toHaveAttribute("aria-valuenow", "100");
    expect(screen.getByText(/Over the limit · 0%/)).toBeInTheDocument();
  });

  it("shows the spend-recording fault banner with run link, confirmation, live clear, and conflict handling", async () => {
    const user = userEvent.setup();
    let fault: { raised_at: number; run_id?: string; detail: string } | undefined = {
      raised_at: Date.UTC(2026, 10, 29, 12, 0),
      run_id: "run-bad-1",
      detail: "could not record the cost of run run-bad-1: disk full",
    };
    const { calls, emit } = await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({ budgets: [], ...(fault ? { fault } : {}) }),
        "budgets.acknowledge_fault": () => {
          fault = undefined;
          return {};
        },
        "agents.list": () => ({
          agents: [
            {
              ...ADA,
              budget_blocked: Boolean(fault),
              hold_reason: fault ? SPEND_FAULT_HOLD_REASON : null,
              holds: fault ? [{ type: "spend_fault" }] : [],
            },
          ],
        }),
      }),
    });

    const banner = await screen.findByTestId("spend-fault-banner");
    expect(banner).toHaveTextContent("Spend could not be recorded");
    expect(banner).toHaveTextContent("Missing spend is not reconstructed.");
    expect(banner).toHaveTextContent("disk full");
    expect(within(banner).getByRole("link", { name: "Open run" })).toHaveAttribute("href", "/runs/run-bad-1");

    // Held agent on the spending screen also names the spend fault, not a monthly budget.
    const adaCard = screen.getByRole("link", { name: "Ada" }).closest("li")!;
    expect(adaCard).toHaveTextContent(/spend could not be recorded/i);
    expect(adaCard).not.toHaveTextContent(/Held by a monthly budget/i);

    // Acknowledge requires confirmation first.
    await user.click(within(banner).getByRole("button", { name: "Acknowledge" }));
    expect(calls.some((c) => c.method === "budgets.acknowledge_fault")).toBe(false);
    expect(within(banner).getByText(/Missing spend from the failed record is not reconstructed/)).toBeInTheDocument();
    await user.click(within(banner).getByRole("button", { name: "Confirm acknowledge" }));

    await waitFor(() => expect(screen.queryByTestId("spend-fault-banner")).toBeNull());
    expect(calls.find((c) => c.method === "budgets.acknowledge_fault")?.params).toEqual({
      company_id: "comp-1",
    });

    // A live budget.fault_raised event brings the banner back immediately; budget.fault_cleared removes it.
    fault = { raised_at: Date.UTC(2026, 10, 29, 13, 0), detail: "second write failed" };
    await emit("budget.fault_raised", { fault });
    expect(await screen.findByTestId("spend-fault-banner")).toHaveTextContent("second write failed");
    fault = undefined;
    await emit("budget.fault_cleared", {});
    await waitFor(() => expect(screen.queryByTestId("spend-fault-banner")).toBeNull());
  });

  it("sets a budget: parses dollars exactly, sends integers, and closes", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.set": (params) => ({ budget: budget({ limit_e7: params.limit_e7 as number }) }),
      }),
    });
    await user.click(await screen.findByRole("button", { name: "Set a budget" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Monthly limit (dollars)"), "19.99");
    const warn = within(dialog).getByLabelText("Warn at (percent of the limit)");
    await user.clear(warn);
    await user.type(warn, "65");
    await user.click(within(dialog).getByLabelText("Stop runs when the limit is reached"));
    const reserve = within(dialog).getByLabelText("Held back per run (dollars)");
    await user.clear(reserve);
    await user.type(reserve, "0.1");
    await user.click(within(dialog).getByRole("button", { name: "Set budget" }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const set = calls.find((c) => c.method === "budgets.set")!;
    expect(set.params).toEqual({
      company_id: "comp-1",
      scope: "company",
      limit_e7: 199_900_000,
      warn_percent: 65,
      hard_stop: false,
      reservation_e7: 1_000_000,
    });
  });

  it("sets an agent's budget with that agent's id", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({ "budgets.set": () => ({ budget: budget({ scope: "agent", agent_id: "agent-2" }) }) }),
    });
    await user.click(await screen.findByRole("button", { name: "Set budget for Bob" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Monthly limit (dollars)"), "3");
    await user.click(within(dialog).getByRole("button", { name: "Set budget" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.find((c) => c.method === "budgets.set")!.params).toMatchObject({
      scope: "agent",
      agent_id: "agent-2",
      limit_e7: 30_000_000,
      warn_percent: 80,
      hard_stop: true,
      reservation_e7: 5_000_000,
    });
  });

  it("rejects bad input with a reason next to the field and sends nothing", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({ entry: "/budgets", routes: ROUTES, handlers: handlers() });
    await user.click(await screen.findByRole("button", { name: "Set a budget" }));
    const dialog = await screen.findByRole("dialog");
    const limit = within(dialog).getByLabelText("Monthly limit (dollars)");
    const submit = within(dialog).getByRole("button", { name: "Set budget" });

    await user.click(submit);
    expect(within(dialog).getByText(/Enter an amount in dollars/)).toBeInTheDocument();

    for (const [text, message] of [
      ["-5", /cannot be negative/],
      ["$5", /Leave out \$, commas and spaces/],
      ["1,000", /Leave out \$, commas and spaces/],
      ["1e3", /only digits/],
      ["0.00000001", /at most 7 decimal places/],
    ] as const) {
      await user.clear(limit);
      await user.type(limit, text);
      await user.click(submit);
      expect(await within(dialog).findByText(message), text).toBeInTheDocument();
    }

    await user.clear(limit);
    await user.type(limit, "5");
    const warn = within(dialog).getByLabelText("Warn at (percent of the limit)");
    for (const bad of ["0", "101", "abc", "", "7.5"]) {
      await user.clear(warn);
      if (bad) await user.type(warn, bad);
      await user.click(submit);
      expect(await within(dialog).findByText("Enter a whole number from 1 to 100."), bad).toBeInTheDocument();
    }
    await user.clear(warn);
    await user.type(warn, "80");
    const reserve = within(dialog).getByLabelText("Held back per run (dollars)");
    await user.clear(reserve);
    await user.type(reserve, "-1");
    await user.click(submit);
    expect(await within(dialog).findByText(/cannot be negative/)).toBeInTheDocument();
    expect(calls.some((c) => c.method === "budgets.set")).toBe(false);
  });

  it("a failed save keeps everything that was typed and says nothing was changed", async () => {
    const user = userEvent.setup();
    let fail = true;
    const { calls } = await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.set": () => {
          if (fail) throw new RpcFailure("internal", "the database is busy");
          return { budget: budget() };
        },
      }),
    });
    await user.click(await screen.findByRole("button", { name: "Set a budget" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Monthly limit (dollars)"), "12.34");
    const warn = within(dialog).getByLabelText("Warn at (percent of the limit)");
    await user.clear(warn);
    await user.type(warn, "70");
    await user.click(within(dialog).getByLabelText("Stop runs when the limit is reached"));
    await user.click(within(dialog).getByRole("button", { name: "Set budget" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("the database is busy");
    expect(alert).toHaveTextContent("Nothing was changed; what you typed is still here.");
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    expect(within(dialog).getByLabelText("Monthly limit (dollars)")).toHaveValue("12.34");
    expect(within(dialog).getByLabelText("Warn at (percent of the limit)")).toHaveValue("70");
    expect(within(dialog).getByLabelText("Stop runs when the limit is reached")).not.toBeChecked();

    // Trying again with the same text works.
    fail = false;
    await user.click(within(dialog).getByRole("button", { name: "Set budget" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.filter((c) => c.method === "budgets.set")).toHaveLength(2);
  });

  it("changes an existing budget (form starts from the saved values) and removes it after a confirmation", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      handlers: handlers({
        "budgets.list": () => ({
          budgets: [budget({ limit_e7: 123_456_789, reservation_e7: 0, warn_percent: 90, hard_stop: false })],
        }),
        "budgets.delete": () => ({}),
      }),
    });
    await user.click(await screen.findByRole("button", { name: "Change budget", description: "" }).catch(
      () => screen.getAllByRole("button", { name: "Change budget" })[0]!,
    ));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByLabelText("Monthly limit (dollars)")).toHaveValue("12.3456789");
    expect(within(dialog).getByLabelText("Warn at (percent of the limit)")).toHaveValue("90");
    expect(within(dialog).getByLabelText("Held back per run (dollars)")).toHaveValue("0");
    expect(within(dialog).getByLabelText("Stop runs when the limit is reached")).not.toBeChecked();
    expect(within(dialog).getByText(/Off: reaching the limit only warns/)).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Remove budget" }));
    expect(calls.some((c) => c.method === "budgets.delete")).toBe(false);
    await user.click(within(dialog).getByRole("button", { name: "Confirm remove" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.find((c) => c.method === "budgets.delete")!.params).toEqual({
      company_id: "comp-1",
      budget_id: "b-company",
    });
  });
});

describe("Costs screen", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  it("splits priced cost, estimates, and unpriced tokens into separate columns, by agent and by day, and never shows unpriced as $0.00", async () => {
    const { calls } = await renderInShell({
      entry: "/budgets/costs",
      routes: ROUTES,
      handlers: handlers({
        "costs.summary": (params) =>
          params.group_by === "day"
            ? {
                rows: [
                  { day: "2026-11-27", cost_e7: 5_000_000, estimated_cost_e7: 0, unpriced_input_tokens: 0, unpriced_output_tokens: 0 },
                  { day: "2026-11-28", cost_e7: 0, estimated_cost_e7: 4_000_000, unpriced_input_tokens: 700, unpriced_output_tokens: 80 },
                ],
              }
            : {
                rows: [
                  row({ agent_id: "agent-1", cost_e7: 5_000_000 }),
                  row({ agent_id: "agent-2", cost_e7: 0, estimated_cost_e7: 4_000_000, unpriced_input_tokens: 700, unpriced_output_tokens: 80 }),
                ],
              },
      }),
    });
    expect(await screen.findByTestId("costs-total")).toHaveTextContent("$0.50");
    expect(screen.getByTestId("costs-estimated-total")).toHaveTextContent("$0.40");
    expect(screen.getByText(/Estimates come from runs that ended without reporting usage/)).toBeInTheDocument();
    expect(screen.getByText(/Some usage has no price reported \(700 input \/ 80 output tokens\)/)).toBeInTheDocument();

    const byAgent = screen.getByRole("table", { name: "By agent" });
    const headers = within(byAgent).getAllByRole("columnheader").map((h) => h.textContent);
    expect(headers).toEqual(["Agent", "Priced", "Estimated", "No price reported"]);
    const bobRow = within(byAgent).getByRole("row", { name: /Bob/ });
    const cells = within(bobRow).getAllByRole("cell");
    expect(cells[0]).toHaveTextContent("—"); // priced cost: none, not $0.00
    expect(cells[0]).not.toHaveTextContent("$");
    expect(cells[1]).toHaveTextContent("$0.40"); // estimate still shown when cost_e7 === 0
    expect(cells[2]).toHaveTextContent("700 in / 80 out");
    const adaRow = within(byAgent).getByRole("row", { name: /Ada/ });
    expect(within(adaRow).getAllByRole("cell")[0]).toHaveTextContent("$0.50");
    expect(within(adaRow).getAllByRole("cell")[1]).toHaveTextContent("—");
    expect(within(adaRow).getAllByRole("cell")[2]).toHaveTextContent("—");

    const byDay = screen.getByRole("table", { name: "By day (UTC)" });
    const dayRows = within(byDay).getAllByRole("row").slice(1);
    expect(dayRows[0]).toHaveTextContent("2026-11-28"); // newest first
    expect(dayRows[1]).toHaveTextContent("2026-11-27");

    expect(screen.getByText(/Days and months are UTC/)).toBeInTheDocument();
    expect(calls.filter((c) => c.method === "costs.summary").map((c) => c.params.group_by).sort()).toEqual(["agent", "day"]);
  });

  it("says 'no priced usage' instead of $0.00 under Priced total when all usage in the period is unpriced", async () => {
    await renderInShell({
      entry: "/budgets/costs",
      routes: ROUTES,
      handlers: handlers({
        "costs.summary": () => ({
          rows: [row({ agent_id: "agent-1", cost_e7: 0, unpriced_input_tokens: 300, unpriced_output_tokens: 40 })],
        }),
      }),
    });
    const total = await screen.findByTestId("costs-total");
    expect(total).toHaveTextContent("no priced usage");
    expect(total).not.toHaveTextContent("$0.00");
  });

  it("asks the server for each period on UTC boundaries", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/budgets/costs",
      routes: ROUTES,
      handlers: handlers({ "costs.summary": () => ({ rows: [row({ cost_e7: 1_000_000 })] }) }),
    });
    await screen.findByTestId("costs-total");
    const first = calls.filter((c) => c.method === "costs.summary").at(-1)!.params;
    expect(new Date(first.from as number).toISOString()).toMatch(/-01T00:00:00\.000Z$/);
    expect(new Date(first.to as number).toISOString()).toMatch(/-01T00:00:00\.000Z$/);
    expect(first.from).toBeLessThan(first.to as number);

    await user.click(screen.getByRole("button", { name: "Last 7 days" }));
    await waitFor(() => {
      const last = calls.filter((c) => c.method === "costs.summary").at(-1)!.params;
      expect((last.to as number) - (last.from as number)).toBe(7 * 86_400_000);
      expect((last.from as number) % 86_400_000).toBe(0);
    });
    await user.click(screen.getByRole("button", { name: "Last month" }));
    await waitFor(() => {
      const last = calls.filter((c) => c.method === "costs.summary").at(-1)!.params;
      const to = new Date(last.to as number);
      expect(to.getUTCDate()).toBe(1);
      expect(to.getTime()).toBe(first.from);
    });
  });

  it("an empty period explains itself", async () => {
    await renderInShell({ entry: "/budgets/costs", routes: ROUTES, handlers: handlers() });
    expect(await screen.findByText("No usage in this period")).toBeInTheDocument();
  });
});

describe("Subscription usage screen", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  const NOW = Date.now();
  const FULL: UsageWindow = {
    adapter: "claude_code",
    label: "five_hour",
    used_pct: 100,
    resets_at: NOW + 2 * 3_600_000,
    observed_at: NOW - 120_000,
  };

  it("shows how full each window is, when it resets and when it was observed; a full window says agents are held until the reset", async () => {
    await renderInShell({
      entry: "/usage",
      routes: ROUTES,
      handlers: handlers({
        "usage.windows": () => ({
          windows: [
            FULL,
            { ...FULL, label: "seven_day", used_pct: 41.25, resets_at: NOW + 3 * 86_400_000 },
            { adapter: "codex", label: "weekly", used_pct: 12, resets_at: null, observed_at: NOW - 5000 },
          ],
        }),
        "agents.list": () => ({ agents: [{ ...ADA, usage_limited_until: FULL.resets_at }, BOB] }),
      }),
    });
    const claude = await screen.findByRole("region", { name: "Claude Code" });
    expect(within(claude).getByText("100% used")).toBeInTheDocument();
    expect(within(claude).getByText("41.3% used")).toBeInTheDocument();
    expect(within(claude).getByRole("progressbar", { name: "Five-hour window: 100% used" })).toHaveAttribute("aria-valuenow", "100");
    expect(within(claude).getByText(/This window is full\. Agents of this type are held until it resets at/)).toBeInTheDocument();
    expect(within(claude).getAllByText(/Resets .*\(\d{4}-\d\d-\d\d \d\d:\d\d UTC\)/, { selector: "p" })).toHaveLength(2);
    expect(within(claude).getAllByText(/last observed/)[0]).toHaveTextContent("last observed 2m ago");
    expect(within(claude).getByText("held")).toBeInTheDocument();
    expect(within(claude).getByRole("link", { name: "Ada" })).toHaveAttribute("href", "/agents/agent-1");

    const codex = screen.getByRole("region", { name: "Codex" });
    expect(within(codex).getByText("running normally")).toBeInTheDocument();
    expect(within(codex).getByText("No reset time reported", { exact: false })).toBeInTheDocument();
    expect(within(codex).queryByText(/This window is full/)).toBeNull();
  });

  it("an empty install explains where windows come from and offers a next step", async () => {
    await renderInShell({ entry: "/usage", routes: ROUTES, handlers: handlers() });
    expect(await screen.findByText("No usage windows reported yet")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "See recent runs" })).toHaveAttribute("href", "/runs");
  });

  it("lets the owner clear an exhausted usage window behind a confirmation and shows the 8-day cap", async () => {
    const user = userEvent.setup();
    let windows: UsageWindow[] = [
      {
        adapter: "claude_code",
        label: "seven_day",
        used_pct: 100,
        resets_at: NOW + 365 * 86_400_000, // 1 year away -> capped at 8 days
        observed_at: NOW - 60_000,
      },
    ];
    const { calls } = await renderInShell({
      entry: "/usage",
      routes: ROUTES,
      handlers: handlers({
        "usage.windows": () => ({ windows }),
        "usage.clear": (params) => {
          windows = windows.filter(
            (w) => !(w.adapter === params.adapter && w.label === params.label),
          );
          return { windows };
        },
      }),
    });

    const claude = await screen.findByRole("region", { name: "Claude Code" });
    expect(within(claude).getByText(/capped at 8 days from when it was seen/i)).toBeInTheDocument();
    await user.click(within(claude).getByRole("button", { name: "Clear this limit" }));
    expect(calls.some((c) => c.method === "usage.clear")).toBe(false);
    expect(within(claude).getByText(/reported reset time was wrong/i)).toBeInTheDocument();
    await user.click(within(claude).getByRole("button", { name: "Confirm clear" }));

    await waitFor(() =>
      expect(screen.getByText("No usage windows reported yet")).toBeInTheDocument(),
    );
    expect(calls.find((c) => c.method === "usage.clear")?.params).toEqual({
      adapter: "claude_code",
      label: "seven_day",
    });
  });
});

describe("Why an agent is held", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  const IN_AN_HOUR = Date.now() + 3_600_000;

  // Team says the hold in a few words (the sidebar's); the rule and what ends it are on the page.
  const holdsOn = async (agent: Record<string, unknown>, extra: Record<string, (p: Record<string, unknown>) => unknown> = {}) => {
    await renderInShell({
      entry: `/agents/${agent.id}`,
      routes: ROUTES,
      handlers: { "agents.list": () => ({ agents: [agent] }), "agents.get": () => ({ agent }), ...extra },
    });
    return within(await screen.findByRole("list", { name: "Why this agent is not running" }));
  };

  it("an agent's page says which rule holds it and what ends it", async () => {
    const holds = await holdsOn({ ...ADA, budget_blocked: true, hold_reason: "monthly budget reached" });
    expect(holds.getByText(/Held by a monthly budget/)).toBeInTheDocument();
    expect(holds.getByText(/ends when the month rolls over \(\d{4}-\d\d-01 00:00 UTC\) or when you raise or remove the budget/i)).toBeInTheDocument();
    expect(holds.getByRole("link", { name: "Open budgets" })).toHaveAttribute("href", "/budgets");
  });

  it("an agent's page says its usage window, its hourly limit and the approval it waits for", async () => {
    const holds = await holdsOn(
      { ...BOB, usage_limited_until: IN_AN_HOUR, limited_until: IN_AN_HOUR },
      {
        "approvals.list": () => ({
          approvals: [
            {
              id: "ap-1", kind: "plan", title: "t", details: "", agent_id: "agent-2", run_id: "r", task_id: null,
              blocked_task: false, status: "pending", decided_by: null, decided_at: null, reason: null,
              created_at: 1, updated_at: 1,
            },
          ],
        }),
      },
    );
    expect(holds.getByText(/Claude Code subscription usage window is full/)).toBeInTheDocument();
    expect(holds.getByText(/run again when the window resets at/)).toBeInTheDocument();
    expect(holds.getByText(/Held by the hourly run limit/)).toBeInTheDocument();
    expect(holds.getByText(/ZEROHEAD_RUNS_PER_HOUR/)).toBeInTheDocument();
    expect(holds.getByText("Waiting for you: 1 pending approval.")).toBeInTheDocument();
    expect(holds.getByText(/runs again, once, after you decide/)).toBeInTheDocument();
    expect(holds.getByRole("link", { name: "Open approvals" })).toHaveAttribute("href", "/approvals");
  });

  it("Team says each held agent in a few words", async () => {
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({
          agents: [
            { ...ADA, budget_blocked: true, hold_reason: "monthly budget reached", holds: [{ type: "budget_reached", budget_id: "b-1", scope: "agent" }] },
            { ...BOB, usage_limited_until: IN_AN_HOUR, limited_until: IN_AN_HOUR },
          ],
        }),
      },
    });
    const main = within(screen.getByRole("main"));
    expect(await main.findByText("Held, budget used up")).toBeInTheDocument();
    expect(main.getByText(/Paused until .*usage window full/)).toBeInTheDocument();
  });

  it("an agent's page shows the same explanation, and a refused 'Run now' says what ends the budget hold", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents/agent-1",
      routes: ROUTES,
      handlers: {
        "agents.get": () => ({ agent: { ...ADA, budget_blocked: true, hold_reason: "monthly budget reached" } }),
        "agents.run_now": () => {
          throw new RpcFailure("budget_exceeded", "monthly budget reached");
        },
      },
    });
    expect(await screen.findByText(/Held by a monthly budget/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Run now" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("monthly budget reached");
    expect(alert).toHaveTextContent(/until the month rolls over \(\d{4}-\d\d-01 00:00 UTC\) or you raise or remove the budget/);
  });

  it("a free agent shows no hold", async () => {
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      handlers: { "agents.list": () => ({ agents: [ADA] }) },
    });
    // The sidebar names the agents too: look only at the screen.
    await within(screen.getByRole("main")).findByText("Ada");
    expect(screen.queryByRole("list", { name: "Why this agent is not running" })).toBeNull();
  });

  it("probes: shows spend fault, waiting on running run and unknown hold reason, and budget_fault on Run now", async () => {
    const user = userEvent.setup();
    const fault = await holdsOn(
      { ...ADA, budget_blocked: true, hold_reason: SPEND_FAULT_HOLD_REASON },
      {
        "agents.run_now": () => {
          throw new RpcFailure("budget_fault", "spend could not be recorded");
        },
      },
    );
    expect(fault.getByText(/spend could not be recorded/i)).toBeInTheDocument();
    expect(fault.getByText(/acknowledge the fault/i)).toBeInTheDocument();
    expect(fault.queryByText(/Held by a monthly budget/i)).toBeNull();
    await user.click(screen.getByRole("button", { name: "Run now" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent(/Spend could not be recorded for this company/i);
    expect(alert).toHaveTextContent(/acknowledge it/i);
  });

  it("probes: a run still going and a reason the app does not know", async () => {
    const waiting = await holdsOn({
      ...BOB,
      hold_reason: "waiting for a running run to finish",
      holds: [{ type: "budget_reserved", budget_id: "b-company", scope: "company" }],
    });
    expect(waiting.getByText(/Waiting for a running run to finish under the company budget/i)).toBeInTheDocument();
    expect(waiting.getByText(/No action needed/i)).toBeInTheDocument();
  });

  it("probes: a hold reason the app does not know is shown as written", async () => {
    const unknown = await holdsOn({ ...ADA, id: "agent-3", name: "Cal", hold_reason: "manual compliance freeze" });
    expect(unknown.getByText(/manual compliance freeze/)).toBeInTheDocument();
    expect(unknown.queryByText(/monthly budget/i)).toBeNull();
  });
});

describe("A run's cost", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  const RUN = {
    id: "run-1", agent_id: "agent-1", task_id: null, status: "succeeded", started_at: 1000, finished_at: 5000,
    exit_code: 0, error: null, session_id: null, result_text: null, input_tokens: 120, output_tokens: 30,
    cost_e7: null, created_at: 1, updated_at: 1,
  };

  it("an unpriced run says 'No price reported' with its tokens, never $0.00", async () => {
    await renderInShell({
      entry: "/runs/run-1",
      routes: ROUTES,
      handlers: { "runs.get": () => ({ run: RUN }), "runs.log": () => ({ entries: [] }), "agents.get": () => ({ agent: ADA }) },
    });
    expect(await screen.findByText("No price reported")).toBeInTheDocument();
    expect(screen.getByText("120 tokens in, 30 out")).toBeInTheDocument();
    expect(screen.queryByText("$0.00")).toBeNull();
  });

  it("a priced run shows its exact cost", async () => {
    await renderInShell({
      entry: "/runs/run-1",
      routes: ROUTES,
      handlers: { "runs.get": () => ({ run: { ...RUN, cost_e7: 3_000_000 } }), "runs.log": () => ({ entries: [] }), "agents.get": () => ({ agent: ADA }) },
    });
    expect(await screen.findByText("$0.30")).toBeInTheDocument();
    expect(screen.queryByText("No price reported")).toBeNull();
    await act(async () => undefined);
  });

  it("a run charged an estimate shows the estimate clearly and notes no usage was reported", async () => {
    await renderInShell({
      entry: "/runs/run-1",
      routes: ROUTES,
      handlers: {
        "runs.get": () => ({
          run: {
            ...RUN,
            status: "timed_out",
            input_tokens: null,
            output_tokens: null,
            cost_e7: null,
            estimated_cost_e7: 5_000_000,
          },
        }),
        "runs.log": () => ({ entries: [] }),
        "agents.get": () => ({ agent: ADA }),
      },
    });
    expect(await screen.findByText("Estimated $0.50")).toBeInTheDocument();
    expect(screen.getByText("An estimate: the run ended without reporting its usage.")).toBeInTheDocument();
    await act(async () => undefined);
  });
});

describe("Team budgets (plan/22 milestone 2)", () => {
  const DESIGN = { id: "team-design", name: "Design", parent_agent_id: "agent-1", created_at: 2, updated_at: 2 };
  const KIT: Agent = { ...ADA, id: "agent-3", name: "Kit", title: "Designer", team_id: DESIGN.id, reports_to: "agent-1" };
  const teamHandlers = (extra: RpcHandlers = {}) =>
    handlers({
      "agents.list": () => ({ agents: [ADA, BOB, KIT] }),
      "teams.list": () => ({ teams: [DESIGN] }),
      "costs.summary": () => ({
        rows: [row({ agent_id: "agent-1", cost_e7: 30_000_000 }), row({ agent_id: "agent-3", cost_e7: 15_000_000 })],
      }),
      ...extra,
    });

  it("shows each team's spend, its people's, against its budget", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      serverApiLevel: 20,
      handlers: teamHandlers({
        "budgets.list": () => ({
          budgets: [budget({ id: "b-design", scope: "team", agent_id: null, team_id: DESIGN.id, limit_e7: 20_000_000 })],
        }),
      }),
    });
    const team = await screen.findByRole("region", { name: "By team" });
    expect(within(team).getByRole("progressbar", { name: /Design's budget: \$1\.50 of \$2\.00/ })).toBeInTheDocument();
    expect(within(team).getByText(/1 agent/)).toBeInTheDocument();
  });

  it("sets a team's budget with the team's id", async () => {
    const user = userEvent.setup();
    const { calls } = await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      serverApiLevel: 20,
      handlers: teamHandlers({
        "budgets.list": () => ({ budgets: [] }),
        "budgets.set": () => ({ budget: budget({ scope: "team", team_id: DESIGN.id }) }),
      }),
    });
    await user.click(await screen.findByRole("button", { name: "Set budget for Design" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Monthly limit (dollars)"), "3");
    await user.click(within(dialog).getByRole("button", { name: "Set budget" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    const sets = calls.filter((c) => c.method === "budgets.set");
    expect(sets).toHaveLength(1);
    expect(sets[0]!.params).toMatchObject({ scope: "team", team_id: DESIGN.id, limit_e7: 30_000_000 });
    expect(sets[0]!.params).not.toHaveProperty("agent_id");
  });

  it("offers no team budget below level 20", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      serverApiLevel: 19,
      handlers: teamHandlers({ "budgets.list": () => ({ budgets: [] }) }),
    });
    await screen.findByRole("button", { name: "Set budget for Bob" });
    expect(screen.queryByRole("region", { name: "By team" })).toBeNull();
  });

  it("names a team's budget in an incident", async () => {
    await renderInShell({
      entry: "/budgets",
      routes: ROUTES,
      serverApiLevel: 20,
      handlers: teamHandlers({
        "budgets.list": () => ({ budgets: [] }),
        "budgets.incidents": () => ({
          incidents: [incident({ budget_scope: "team", budget_team_id: DESIGN.id, kind: "stop" })],
        }),
      }),
    });
    expect(await screen.findByText(/Design's budget · 2026-11/)).toBeInTheDocument();
  });
});
