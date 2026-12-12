import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { ComposioToolkitToolsResult, Connector } from "../api/types";
import { ConnectorsForAgentsCard } from "../components/ConnectorsForAgentsCard";
import { AgentConnectorsCard } from "../components/connectors/AgentConnectorsCard";
import { CONNECTOR_TOOL_CONTROLS_API_LEVEL } from "../api/serverInfo";
import { ADA, renderInShell } from "../test/harness";
import { AgentDetailPage } from "./AgentDetailPage";
import { ConnectorDetailPage } from "./ConnectorDetailPage";
import { ConnectorsPage } from "./ConnectorsPage";

const LEVEL = CONNECTOR_TOOL_CONTROLS_API_LEVEL;

function gmailConnector(over: Partial<Connector> = {}): Connector {
  return {
    id: "conn-gmail",
    kind: "composio",
    slug: "gmail",
    name: "Gmail",
    url: "",
    auth: { type: "none" },
    headers: {},
    enabled: true,
    approval: { type: "always" },
    disabled_tools: [],
    preset: null,
    credential_set: false,
    composio: {
      toolkit: "gmail",
      version: "20260101_00",
      account_id: "ca-1",
      account_status: "active",
      imported: false,
    },
    created_at: 1,
    updated_at: 1,
    ...over,
  };
}

const GMAIL_TOOLS: ComposioToolkitToolsResult = {
  toolkit: "gmail",
  pinned_version: "20260101_00",
  latest_version: null,
  tools: [
    {
      name: "GMAIL_FETCH_EMAILS",
      exposed_name: "x_gmail_GMAIL_FETCH_EMAILS",
      description: "Fetch messages from Gmail.",
      needs_approval: true,
      read_only: true,
    },
    {
      name: "GMAIL_LIST_LABELS",
      exposed_name: "x_gmail_GMAIL_LIST_LABELS",
      description: "List Gmail labels.",
      needs_approval: true,
      read_only: true,
    },
    {
      name: "GMAIL_SEND_EMAIL",
      exposed_name: "x_gmail_GMAIL_SEND_EMAIL",
      description: "Send an email message.",
      needs_approval: true,
      read_only: false,
    },
    {
      name: "GMAIL_DELETE_MESSAGE",
      exposed_name: "x_gmail_GMAIL_DELETE_MESSAGE",
      description: "Permanently delete a message.",
      needs_approval: true,
      read_only: false,
    },
  ],
  skipped: [],
  skipped_total: 0,
};

const ROUTES = [
  { path: "settings", element: <ConnectorsForAgentsCard /> },
  { path: "agents/:agentId", element: <AgentDetailPage /> },
  { path: "connectors", element: <ConnectorsPage /> },
  { path: "connectors/:connectorId", element: <ConnectorDetailPage /> },
  { path: "archived-card", element: <AgentConnectorsCard agentId="archived-1" /> },
];

describe("connector tool controls and granular access (plan/41)", () => {
  it("splits Read/Write tools, toggles descriptions, and handles single, section, and bulk enable/disable", async () => {
    const user = userEvent.setup();
    let current = gmailConnector();

    const { calls } = await renderInShell({
      entry: "/connectors/conn-gmail",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: true,
            granular_connector_access: false,
          },
        }),
        "connectors.list": () => ({ connectors: [current] }),
        "connectors.grants": () => ({ grants: [] }),
        "composio.status": () => ({ key: { set: true } }),
        "composio.accounts": () => ({ accounts: [], month: "2026-12", calls_this_month: 0 }),
        "composio.toolkit_tools": () => GMAIL_TOOLS,
        "connectors.update": (params) => {
          current = {
            ...current,
            disabled_tools: (params.disabled_tools as string[] | undefined) ?? current.disabled_tools,
          };
          return { connector: current };
        },
      },
    });

    const readSection = await screen.findByTestId("connector-tools-read");
    const writeSection = screen.getByTestId("connector-tools-write");
    expect(within(readSection).getAllByTestId("connector-tool")).toHaveLength(2);
    expect(within(writeSection).getAllByTestId("connector-tool")).toHaveLength(2);

    // Descriptions are hidden by default.
    expect(screen.queryByText("Fetch messages from Gmail.")).toBeNull();
    expect(screen.queryByText("Send an email message.")).toBeNull();

    // Per-tool info button toggles only that tool's description.
    const infoBtn = screen.getByRole("button", { name: "Description for GMAIL_FETCH_EMAILS" });
    expect(infoBtn).toHaveAttribute("aria-expanded", "false");
    await user.click(infoBtn);
    expect(infoBtn).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByText("Fetch messages from Gmail.")).toBeInTheDocument();
    expect(screen.queryByText("Send an email message.")).toBeNull();

    // Top toggle shows/hides all descriptions.
    await user.click(screen.getByRole("button", { name: "Show descriptions" }));
    expect(screen.getByText("Send an email message.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Hide descriptions" }));
    expect(screen.queryByText("Send an email message.")).toBeNull();

    // Single tool disable switch sends connectors.update with disabled_tools.
    const delSwitch = within(writeSection).getByRole("switch", {
      name: "Enable GMAIL_DELETE_MESSAGE",
    });
    expect(delSwitch).toBeChecked();
    await user.click(delSwitch);
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "connectors.update").at(-1)?.params).toEqual({
        company_id: "comp-1",
        connector_id: "conn-gmail",
        disabled_tools: ["GMAIL_DELETE_MESSAGE"],
      }),
    );

    // Section-level Disable all on Write tools disables all write tools while keeping read tools enabled.
    await user.click(within(writeSection).getByRole("button", { name: "Disable all" }));
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "connectors.update").at(-1)?.params).toEqual({
        company_id: "comp-1",
        connector_id: "conn-gmail",
        disabled_tools: ["GMAIL_DELETE_MESSAGE", "GMAIL_SEND_EMAIL"],
      }),
    );

    // Top-level Disable all tools disables every tool in one call.
    await user.click(screen.getByRole("button", { name: "Disable all tools" }));
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "connectors.update").at(-1)?.params).toEqual({
        company_id: "comp-1",
        connector_id: "conn-gmail",
        disabled_tools: [
          "GMAIL_FETCH_EMAILS",
          "GMAIL_LIST_LABELS",
          "GMAIL_DELETE_MESSAGE",
          "GMAIL_SEND_EMAIL",
        ],
      }),
    );

    // Top-level Enable all tools clears disabled_tools in one call.
    await user.click(screen.getByRole("button", { name: "Enable all tools" }));
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "connectors.update").at(-1)?.params).toEqual({
        company_id: "comp-1",
        connector_id: "conn-gmail",
        disabled_tools: [],
      }),
    );
  });

  it("Settings shows Granular connector control off by default and reveals Every agent can use every connector when turned on", async () => {
    const user = userEvent.setup();
    let granular = false;
    const { calls } = await renderInShell({
      entry: "/settings",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            granular_connector_access: granular,
          },
        }),
        "companies.update_settings": (p) => {
          if (typeof p.granular_connector_access === "boolean") {
            granular = p.granular_connector_access;
          }
          return {
            settings: {
              agents_edit_own_instructions: false,
              agents_hire_without_approval: false,
              agents_use_all_connectors: true,
              granular_connector_access: granular,
            },
          };
        },
      },
    });

    const toggle = await screen.findByRole("switch", { name: "Granular connector control" });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    expect(screen.queryByRole("switch", { name: "Every agent can use every connector" })).toBeNull();

    await user.click(toggle);
    await waitFor(() => expect(toggle).toBeChecked());
    expect(
      await screen.findByRole("switch", { name: "Every agent can use every connector" }),
    ).toBeChecked();
    expect(calls.filter((c) => c.method === "companies.update_settings").map((c) => c.params)).toEqual([
      { company_id: "comp-1", granular_connector_access: true },
    ]);
  });

  it("hides Who may use it and agent Uses every connector when granular control is off, and shows archived agents get nothing", async () => {
    await renderInShell({
      entry: "/connectors/conn-gmail",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            granular_connector_access: false,
          },
        }),
        "connectors.list": () => ({ connectors: [gmailConnector()] }),
        "connectors.grants": () => ({ grants: [] }),
        "composio.status": () => ({ key: { set: true } }),
        "composio.accounts": () => ({ accounts: [], month: "2026-12", calls_this_month: 0 }),
        "composio.toolkit_tools": () => GMAIL_TOOLS,
      },
    });

    expect(await screen.findByTestId("connector-access-default-note")).toHaveTextContent(
      "All agents can use enabled tools",
    );
    expect(screen.queryByRole("heading", { name: "Who may use it" })).toBeNull();

    // Agent detail page hides Uses every connector when granular control is off.
    await renderInShell({
      entry: `/agents/${ADA.id}`,
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: ADA }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            granular_connector_access: false,
          },
        }),
        "connectors.list": () => ({ connectors: [gmailConnector()] }),
        "connectors.grants": () => ({ grants: [] }),
      },
    });
    expect(
      await screen.findByText(/All enabled connectors and enabled tools are available to this agent/),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Uses every connector\b/ })).toBeNull();

    // Archived agent card still reports no connector access.
    await renderInShell({
      entry: "/archived-card",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            granular_connector_access: false,
          },
        }),
        "connectors.list": () => ({ connectors: [gmailConnector()] }),
        "connectors.grants": () => ({ grants: [] }),
      },
    });
    expect(await screen.findByText(/This agent may use no connector/)).toBeInTheDocument();
  });
});
