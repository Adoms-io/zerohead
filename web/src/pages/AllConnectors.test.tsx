import { screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, Connector } from "../api/types";
import { ConnectorsForAgentsCard } from "../components/ConnectorsForAgentsCard";
import { ADA, renderInShell } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { ConnectorDetailPage } from "./ConnectorDetailPage";

const LEVEL = 26;

const CONNECTOR: Connector = {
  id: "conn-1",
  kind: "mcp",
  slug: "stand",
  name: "Stand-in",
  url: "http://127.0.0.1:9/mcp",
  auth: { type: "none" },
  headers: {},
  enabled: true,
  approval: { type: "always" },
  preset: null,
  credential_set: false,
  created_at: 1,
  updated_at: 1,
};

const ROUTES = [
  { path: "settings", element: <ConnectorsForAgentsCard /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "connectors/:connectorId", element: <ConnectorDetailPage /> },
];

describe("connectors for every agent (Part A)", () => {
  it("the Settings switch sends the company setting once", async () => {
    let on = true;
    const { calls } = await renderInShell({
      entry: "/settings",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: on,
          },
        }),
        "companies.update_settings": (p) => {
          on = p.agents_use_all_connectors as boolean;
          return {
            settings: {
              agents_edit_own_instructions: false,
              agents_hire_without_approval: false,
              agents_use_all_connectors: on,
            },
          };
        },
      },
    });
    const user = userEvent.setup();
    const toggle = await screen.findByRole("switch", { name: "Every agent can use every connector" });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).toBeChecked();
    await user.click(toggle);
    await waitFor(() => expect(toggle).not.toBeChecked());
    expect(calls.filter((c) => c.method === "companies.update_settings").map((c) => c.params)).toEqual([
      { company_id: "comp-1", agents_use_all_connectors: false },
    ]);
  });

  it("the Settings switch and agent line are hidden below level 26", async () => {
    await renderInShell({ entry: "/settings", routes: ROUTES, serverApiLevel: 25, handlers: {} });
    expect(screen.queryByRole("switch", { name: "Every agent can use every connector" })).toBeNull();

    await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      serverApiLevel: 25,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: ADA }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: false,
          },
        }),
      },
    });
    expect(screen.queryByRole("button", { name: /^Uses every connector\b/ })).toBeNull();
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
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
          },
        }),
        "agents.update": (p) => {
          agent = { ...agent, use_all_connectors: (p.use_all_connectors as boolean | null) ?? undefined };
          return { agent };
        },
      },
    });
    const user = userEvent.setup();
    const button = await screen.findByRole("button", { name: /^Uses every connector\b/ });
    expect(button).toHaveTextContent("Company setting (On)");
    await user.click(button);
    await user.selectOptions(screen.getByLabelText("Uses every connector"), "off");
    await user.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "agents.update").map((c) => c.params)).toEqual([
        { company_id: "comp-1", agent_id: ADA.id, use_all_connectors: false },
      ]),
    );
    expect(await screen.findByRole("button", { name: /^Uses every connector\b/ })).toHaveTextContent("Off");
  });

  it("a connector's grants section notes when every agent can use it and lists exceptions", async () => {
    const bo: Agent = { ...ADA, id: "agent-2", name: "Bo", use_all_connectors: false };
    await renderInShell({
      entry: `/connectors/${CONNECTOR.id}`,
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA, bo] }),
        "connectors.list": () => ({ connectors: [CONNECTOR] }),
        "connectors.grants": () => ({ grants: [] }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
          },
        }),
      },
    });
    expect(
      await screen.findByText(/Every agent can use it \(company setting\), except: Bo/),
    ).toBeInTheDocument();
  });
});
