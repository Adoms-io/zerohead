import { screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, Team } from "../api/types";
import { ADA, renderInShell } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { AgentsPage } from "./AgentsPage";
import { TasksPage } from "./TasksPage";

const ROUTES = [
  { path: "agents", element: <AgentsPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "tasks", element: <TasksPage /> },
];
const main = () => within(screen.getByRole("main"));

const CORA: Agent = { ...ADA, id: "agent-cora", name: "Cora", title: "CTO", created_at: 1 };
const DESIGN: Team = {
  id: "team-design",
  name: "Design",
  parent_agent_id: CORA.id,
  created_at: 2,
  updated_at: 2,
};
const DEE: Agent = {
  ...ADA,
  id: "agent-dee",
  name: "Dee",
  title: "Designer",
  reports_to: CORA.id,
  team_id: DESIGN.id,
  created_at: 3,
};

const handlers = (calls: string[] = []) => ({
  "agents.list": () => ({ agents: [CORA, DEE] }),
  "teams.list": () => {
    calls.push("teams.list");
    return { teams: [DESIGN] };
  },
  "teams.create": (params: Record<string, unknown>) => {
    calls.push(`teams.create ${JSON.stringify(params)}`);
    return { team: { ...DESIGN, id: "team-new", name: String(params.name) } };
  },
});

describe("Teams on the Team page", () => {
  it("asks nothing about teams of a computer below level 19, and offers no New team", async () => {
    const calls: string[] = [];
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers: handlers(calls), serverApiLevel: 18 });
    await screen.findByRole("list", { name: "Your team" });
    expect(main().queryByRole("button", { name: "New team" })).toBeNull();
    expect(calls).not.toContain("teams.list");
  });

  it("draws a team under its agent, with its people inside it", async () => {
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers: handlers(), serverApiLevel: 19 });
    const tree = within(await screen.findByRole("list", { name: "Your team" }));
    const team = await tree.findByRole("button", { name: /^Team Design/ });
    expect(team).toHaveAccessibleName(/under Cora/);
    const dee = tree.getByRole("link", { name: /Dee/ });
    expect(Number(dee.getAttribute("data-depth"))).toBeGreaterThan(Number(team.getAttribute("data-depth")));
  });

  it("New team sends one teams.create with the name and the place", async () => {
    const user = userEvent.setup();
    const calls: string[] = [];
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers: handlers(calls), serverApiLevel: 19 });
    await user.click(await main().findByRole("button", { name: "New team" }));
    const sheet = within(await screen.findByRole("dialog"));
    await user.type(sheet.getByLabelText("Name"), "Developers");
    await user.selectOptions(sheet.getByLabelText("Sits under"), `agent:${CORA.id}`);
    await user.click(sheet.getByRole("button", { name: "Create team" }));
    await screen.findByRole("button", { name: "New team" });
    const creates = calls.filter((c) => c.startsWith("teams.create"));
    expect(creates).toHaveLength(1);
    expect(creates[0]).toContain('"name":"Developers"');
    expect(creates[0]).toContain(`"agent_id":"${CORA.id}"`);
  });

  it("a team's sheet says what its people spent against its budget, at level 20", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/agents",
      routes: ROUTES,
      serverApiLevel: 20,
      handlers: {
        ...handlers(),
        "budgets.list": () => ({
          budgets: [
            {
              id: "b-design",
              scope: "team",
              agent_id: null,
              team_id: DESIGN.id,
              limit_e7: 20_000_000,
              warn_percent: 80,
              hard_stop: true,
              reservation_e7: 0,
              created_at: 1,
              updated_at: 1,
            },
          ],
        }),
        "costs.summary": () => ({
          rows: [{ agent_id: DEE.id, cost_e7: 5_000_000, estimated_cost_e7: 0, unpriced_input_tokens: 0, unpriced_output_tokens: 0 }],
        }),
      },
    });
    await user.click(await main().findByRole("button", { name: /^Team Design/ }));
    const sheet = within(await screen.findByRole("dialog"));
    expect(sheet.getByText("Budget: $0.50 of $2.00 this month")).toBeInTheDocument();
    expect(sheet.getByRole("link", { name: "Change it in Spending" })).toHaveAttribute("href", "/budgets");
  });

  it("the sidebar names the team over its people", async () => {
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers: handlers(), serverApiLevel: 19 });
    expect(await screen.findByRole("list", { name: /Design/ })).toHaveTextContent("Dee");
  });
});

describe("Teams on one agent's page", () => {
  it("in a team, Reports to is not a button and the Team line names its team", async () => {
    await renderInShell({ entry: `/agents/${DEE.id}`, routes: ROUTES, handlers: { ...handlers(), "agents.get": () => ({ agent: DEE }) }, serverApiLevel: 19 });
    const team = await main().findByRole("button", { name: /^Team/ });
    expect(team).toHaveTextContent("Design");
    expect(main().queryByRole("button", { name: /^Reports to/ })).toBeNull();
    expect(main().getByText(/through Design/)).toBeInTheDocument();
  });
});
