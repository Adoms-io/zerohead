import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, Approval } from "../api/types";
import { SUBAGENT_CONTROL_API_LEVEL } from "../api/serverInfo";
import { HiringCard } from "../components/HiringCard";
import { OwnInstructionsCard } from "../components/OwnInstructionsCard";
import { SubAgentControlCard } from "../components/SubAgentControlCard";
import { ADA, renderInShell } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { ApprovalDetailPage } from "./ApprovalDetailPage";
import { ApprovalsPage } from "./ApprovalsPage";

/** Hiring and own instructions (`plan/21`): the hire in Approvals, the switch, the agent's line. */

const LEVEL = 18;

function hire(partial: Partial<Approval> = {}): Approval {
  return {
    id: "ap-hire",
    kind: "hire_agent",
    title: "Hire Bo",
    details: "Name: Bo",
    agent_id: ADA.id,
    run_id: "run-1",
    task_id: null,
    blocked_task: false,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    hire: {
      name: "Bo",
      title: "Tester",
      adapter: "claude_code",
      instructions: "Test every change before it ships.",
      reason: "Nobody tests our work.",
    },
    created_at: Date.now() - 60_000,
    updated_at: Date.now() - 60_000,
    ...partial,
  };
}

const ROUTES = [
  { path: "approvals", element: <ApprovalsPage /> },
  { path: "approvals/:approvalId", element: <ApprovalDetailPage /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "settings", element: <OwnInstructionsCard /> },
  { path: "hiring", element: <HiringCard /> },
  { path: "subagent-control", element: <SubAgentControlCard /> },
];

async function approvals(decide: (p: Record<string, unknown>) => Approval, entry = "/approvals/ap-hire") {
  const store = { approvals: [hire()] };
  const rendered = await renderInShell({
    entry,
    routes: ROUTES,
    serverApiLevel: LEVEL,
    handlers: {
      "agents.list": () => ({ agents: [ADA] }),
      "agents.get": () => ({ agent: ADA }),
      "approvals.list": () => ({ approvals: store.approvals }),
      "approvals.get": () => ({ approval: store.approvals[0] }),
      "approvals.decide": (params) => {
        store.approvals = [decide(params)];
        return { approval: store.approvals[0] };
      },
    },
  });
  return { user: userEvent.setup(), ...rendered };
}

describe("a hire in Approvals", () => {
  it("the list says who is wanted, in plain words", async () => {
    await approvals(() => hire(), "/approvals");
    expect(await screen.findByTestId("hire-line")).toHaveTextContent(
      "Wants to hire Bo, Tester, on Claude Code.",
    );
  });

  it("shows its fields, and approving sends one decision and says Bo is in the team, paused", async () => {
    const { user, calls } = await approvals((p) =>
      hire({ status: "approved", decided_by: "user", reason: (p.reason as string) ?? null, hire: { ...hire().hire!, agent_id: "agent-bo" } }),
    );
    const card = await screen.findByTestId("hire-request");
    expect(card).toHaveTextContent("Bo");
    expect(card).toHaveTextContent("Tester");
    expect(card).toHaveTextContent("Claude Code");
    expect(card).toHaveTextContent("Nobody tests our work.");
    expect(card).toHaveTextContent("Test every change before it ships.");
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await user.click(screen.getByRole("button", { name: "Confirm approval" }));
    await waitFor(() => expect(calls.filter((c) => c.method === "approvals.decide")).toHaveLength(1));
    expect(await screen.findByText(/Bo is in the team, paused: resume it to start its introduction\./)).toBeInTheDocument();
    expect(within(await screen.findByTestId("hire-request")).getByRole("link", { name: "Open Bo" })).toBeInTheDocument();
  });

  it("a hire the computer refused on approval says why, and that nothing was made", async () => {
    const { user } = await approvals(() =>
      hire({ status: "rejected", decided_by: "user", reason: "Not hired: Claude Code is not a connected agent tool." }),
    );
    await screen.findByTestId("hire-request");
    await user.click(screen.getByRole("button", { name: "Approve" }));
    await user.click(screen.getByRole("button", { name: "Confirm approval" }));
    expect(await screen.findByText(/Not hired: Claude Code is not a connected agent tool\. Nothing was made\./)).toBeInTheDocument();
  });

  it("shows full settings on the hire card, with env secrets as names only", async () => {
    const full = hire({
      hire: {
        name: "Bo",
        title: "Tester",
        adapter: "claude_code",
        model: "opus",
        adapter_config: {
          model: "opus",
          permission_mode: "acceptEdits",
          disallowed_tools: "WebSearch",
          env: { API_TOKEN: { set: true }, EXTRA_KEY: { set: true } },
        },
        heartbeat_interval_s: 300,
        trust: "low",
        can_edit_own_instructions: true,
        use_all_connectors: false,
        team_id: "team-qa",
        team_name: "QA",
        instructions: "Test every change.",
        reason: "Nobody tests our work.",
      },
    });
    await renderInShell({
      entry: "/approvals/ap-hire",
      routes: ROUTES,
      serverApiLevel: 26,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: ADA }),
        "approvals.list": () => ({ approvals: [full] }),
        "approvals.get": () => ({ approval: full }),
      },
    });
    const card = await screen.findByTestId("hire-request");
    expect(card).toHaveTextContent("QA");
    expect(card).toHaveTextContent("Every 5m");
    expect(card).toHaveTextContent("Low");
    expect(card).toHaveTextContent("acceptEdits");
    expect(card).toHaveTextContent("WebSearch");
    expect(card).toHaveTextContent("API_TOKEN");
    expect(card).toHaveTextContent("EXTRA_KEY");
    expect(card).toHaveTextContent("Can change its own instructions");
    expect(card).toHaveTextContent("Uses every connector");
    expect(card).not.toHaveTextContent('"set":true');
  });
});

describe("hiring without approval", () => {
  it("the Settings switch sends the company setting once", async () => {
    let on = false;
    const { calls } = await renderInShell({
      entry: "/hiring",
      routes: ROUTES,
      serverApiLevel: 25,
      handlers: {
        "companies.settings": () => ({ settings: { agents_edit_own_instructions: false, agents_hire_without_approval: on } }),
        "companies.update_settings": (p) => {
          on = p.agents_hire_without_approval as boolean;
          return { settings: { agents_edit_own_instructions: false, agents_hire_without_approval: on } };
        },
      },
    });
    const user = userEvent.setup();
    const toggle = await screen.findByRole("switch", { name: "Agents hire without asking you" });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    await user.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(screen.getByText(/its introduction starts/)).toBeInTheDocument();
    expect(calls.filter((c) => c.method === "companies.update_settings").map((c) => c.params)).toEqual([
      { company_id: "comp-1", agents_hire_without_approval: true },
    ]);
  });

  it("the delete switch sends its setting once, and is drawn only at level 28", async () => {
    let on = false;
    const settings = () => ({
      settings: { agents_edit_own_instructions: false, agents_hire_without_approval: false, agents_delete_without_approval: on },
    });
    const { calls } = await renderInShell({
      entry: "/hiring",
      routes: ROUTES,
      serverApiLevel: 28,
      handlers: {
        "companies.settings": settings,
        "companies.update_settings": (p) => {
          on = p.agents_delete_without_approval as boolean;
          return settings();
        },
      },
    });
    const user = userEvent.setup();
    const name = "Managers delete agents below them without asking you";
    const toggle = await screen.findByRole("switch", { name });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    await user.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(calls.filter((c) => c.method === "companies.update_settings").map((c) => c.params)).toEqual([
      { company_id: "comp-1", agents_delete_without_approval: true },
    ]);
  });

  it("the delete switch is not drawn below level 28", async () => {
    await renderInShell({ entry: "/hiring", routes: ROUTES, serverApiLevel: 27, handlers: {} });
    await screen.findByRole("switch", { name: "Agents hire without asking you" });
    expect(screen.queryByRole("switch", { name: "Managers delete agents below them without asking you" })).toBeNull();
  });

  it("the switch is not drawn below level 25", async () => {
    await renderInShell({ entry: "/hiring", routes: ROUTES, serverApiLevel: 24, handlers: {} });
    expect(screen.queryByRole("switch", { name: "Agents hire without asking you" })).toBeNull();
  });
});

describe("own instructions", () => {
  it("the Settings switch sends the company setting once", async () => {
    let on = false;
    const { calls } = await renderInShell({
      entry: "/settings",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "companies.settings": () => ({ settings: { agents_edit_own_instructions: on } }),
        "companies.update_settings": (p) => {
          on = p.agents_edit_own_instructions as boolean;
          return { settings: { agents_edit_own_instructions: on } };
        },
      },
    });
    const user = userEvent.setup();
    const toggle = await screen.findByRole("switch", { name: "Agents can change their own instructions" });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    await user.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(calls.filter((c) => c.method === "companies.update_settings").map((c) => c.params)).toEqual([
      { company_id: "comp-1", agents_edit_own_instructions: true },
    ]);
  });

  it("the switch is not drawn on an older computer", async () => {
    await renderInShell({ entry: "/settings", routes: ROUTES, serverApiLevel: 15, handlers: {} });
    expect(screen.queryByRole("switch", { name: "Agents can change their own instructions" })).toBeNull();
  });

  it("the agent's line follows the company and saves only its own choice", async () => {
    let agent: Agent = { ...ADA };
    const { calls } = await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [agent] }),
        "agents.get": () => ({ agent }),
        "companies.settings": () => ({ settings: { agents_edit_own_instructions: true } }),
        "agents.update": (p) => {
          agent = { ...agent, can_edit_own_instructions: (p.can_edit_own_instructions as boolean | null) ?? undefined };
          return { agent };
        },
      },
    });
    const user = userEvent.setup();
    const button = await screen.findByRole("button", { name: /^Can change its own instructions\b/ });
    expect(button).toHaveTextContent("Company setting (On)");
    await user.click(button);
    await user.selectOptions(screen.getByLabelText("Can change its own instructions"), "off");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "agents.update").map((c) => c.params)).toEqual([
        { company_id: "comp-1", agent_id: ADA.id, can_edit_own_instructions: false },
      ]),
    );
    expect(await screen.findByRole("button", { name: /^Can change its own instructions\b/ })).toHaveTextContent("Off");
  });
});

describe("sub-agent control", () => {
  it("the Settings switch sends the company setting once", async () => {
    let on = false;
    const settings = () => ({ settings: { agents_full_subagent_control: on } });
    const { calls } = await renderInShell({
      entry: "/subagent-control",
      routes: ROUTES,
      serverApiLevel: SUBAGENT_CONTROL_API_LEVEL,
      handlers: {
        "companies.settings": settings,
        "companies.update_settings": (p) => {
          on = p.agents_full_subagent_control as boolean;
          return settings();
        },
      },
    });
    const user = userEvent.setup();
    const name = "Managing agents have full control of the agents below them";
    const toggle = await screen.findByRole("switch", { name });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    await user.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(screen.getByText(/never get them/)).toBeInTheDocument();
    expect(calls.filter((c) => c.method === "companies.update_settings").map((c) => c.params)).toEqual([
      { company_id: "comp-1", agents_full_subagent_control: true },
    ]);
  });

  it("the switch is not drawn below level 51", async () => {
    await renderInShell({
      entry: "/subagent-control",
      routes: ROUTES,
      serverApiLevel: SUBAGENT_CONTROL_API_LEVEL - 1,
      handlers: {},
    });
    expect(screen.queryByTestId("subagent-control-card")).toBeNull();
  });

  it("the agent's line follows the company and saves only its own choice", async () => {
    let agent: Agent = { ...ADA };
    const { calls } = await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      serverApiLevel: SUBAGENT_CONTROL_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [agent] }),
        "agents.get": () => ({ agent }),
        "companies.settings": () => ({ settings: { agents_full_subagent_control: false } }),
        "agents.update": (p) => {
          agent = { ...agent, full_subagent_control: (p.full_subagent_control as boolean | null) ?? undefined };
          return { agent };
        },
      },
    });
    const user = userEvent.setup();
    const button = await screen.findByRole("button", { name: /^Has full control of its sub-agents\b/ });
    expect(button).toHaveTextContent("Company setting (Off)");
    await user.click(button);
    await user.selectOptions(screen.getByLabelText("Has full control of its sub-agents"), "on");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "agents.update").map((c) => c.params)).toEqual([
        { company_id: "comp-1", agent_id: ADA.id, full_subagent_control: true },
      ]),
    );
    expect(await screen.findByRole("button", { name: /^Has full control of its sub-agents\b/ })).toHaveTextContent("On");
  });

  it("the agent's line is not drawn below level 51", async () => {
    await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      serverApiLevel: SUBAGENT_CONTROL_API_LEVEL - 1,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: ADA }),
      },
    });
    await screen.findByRole("heading", { level: 1, name: ADA.name });
    expect(
      screen.queryByRole("button", { name: /^Has full control of its sub-agents\b/ }),
    ).toBeNull();
  });

  it("a hire's facts name the fallback, the workspace and the start state", async () => {
    const full = hire({
      hire: {
        ...hire().hire!,
        fallback_mode: "off",
        workspace_mode: "in_place",
      },
    });
    await renderInShell({
      entry: "/approvals/ap-hire",
      routes: ROUTES,
      serverApiLevel: SUBAGENT_CONTROL_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: ADA }),
        "approvals.list": () => ({ approvals: [full] }),
        "approvals.get": () => ({ approval: full }),
      },
    });
    const card = await screen.findByTestId("hire-request");
    expect(card).toHaveTextContent("Fallback");
    expect(card).toHaveTextContent("Off");
    expect(card).toHaveTextContent("Workspace");
    expect(card).toHaveTextContent("In place");
  });
});
