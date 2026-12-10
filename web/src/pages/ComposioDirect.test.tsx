import { cleanup, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Connector } from "../api/types";
import { ComposioCard } from "../components/ComposioCard";
import { OutsideToolsCard } from "../components/OutsideToolsCard";
import { renderInShell } from "../test/harness";
import { ConnectorDetailPage } from "./ConnectorDetailPage";
import { ConnectorsPage } from "./ConnectorsPage";

const LEVEL = 27;

const IMPORTED_GMAIL: Connector = {
  id: "conn-gmail",
  kind: "composio",
  slug: "gmail",
  name: "Gmail (alice@example.com)",
  url: "",
  auth: { type: "none" },
  headers: {},
  enabled: true,
  approval: { type: "always" },
  preset: null,
  credential_set: true,
  composio: {
    toolkit: "gmail",
    version: "20260101_00",
    account_id: "ca_gmail_1",
    account_status: "active",
    user_id: "owner-personal",
    imported: true,
  },
  created_at: 1,
  updated_at: 1,
};

const MCP_CONNECTOR: Connector = {
  id: "conn-mcp",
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
  { path: "connectors", element: <ConnectorsPage /> },
  { path: "connectors/:connectorId", element: <ConnectorDetailPage /> },
  {
    path: "settings",
    element: (
      <>
        <OutsideToolsCard />
        <ComposioCard />
      </>
    ),
  },
];

describe("Composio direct and outside calls approval (Build 119)", () => {
  it("Import from Composio sends once and lists what came", async () => {
    let connectors: Connector[] = [];
    const { calls } = await renderInShell({
      entry: "/connectors",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "connectors.list": () => ({ connectors }),
        "connectors.grants": () => ({ grants: [] }),
        "connectors.presets": () => ({ presets: [] }),
        "composio.status": () => ({
          key: { set: true, last_checked_at: null, error: null },
          triggers: { linked: false, on: false },
        }),
        "composio.accounts": () => ({ accounts: [], calls_this_month: 0 }),
        "composio.import": () => {
          connectors = [IMPORTED_GMAIL];
          return { imported: [IMPORTED_GMAIL], expired: [], skipped: 0 };
        },
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: true,
          },
        }),
      },
    });
    const user = userEvent.setup();
    const btn = await screen.findByRole("button", { name: "Import from Composio" });
    await user.click(btn);
    expect(await screen.findByText(/Imported 1: Gmail \(alice@example\.com\)\./)).toBeInTheDocument();
    expect(calls.filter((c) => c.method === "composio.import").map((c) => c.params)).toEqual([
      { company_id: "comp-1" },
    ]);
  });

  it("Outside tools switch sends once and connector per-tool switches say why they are off", async () => {
    let ask = true;
    const { calls } = await renderInShell({
      entry: "/settings",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "composio.status": () => ({
          key: { set: false, last_checked_at: null, error: null },
          triggers: { linked: false, on: false },
        }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: ask,
          },
        }),
        "companies.update_settings": (p) => {
          ask = p.outside_calls_need_approval as boolean;
          return {
            settings: {
              agents_edit_own_instructions: false,
              agents_hire_without_approval: false,
              agents_use_all_connectors: true,
              outside_calls_need_approval: ask,
            },
          };
        },
      },
    });
    const user = userEvent.setup();
    const toggle = await screen.findByRole("switch", {
      name: "Ask me before outside tool calls",
    });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).toBeChecked();
    await user.click(toggle);
    await waitFor(() => expect(toggle).not.toBeChecked());
    expect(
      calls.filter((c) => c.method === "companies.update_settings").map((c) => c.params),
    ).toEqual([{ company_id: "comp-1", outside_calls_need_approval: false }]);

    cleanup();
    await renderInShell({
      entry: `/connectors/${MCP_CONNECTOR.id}`,
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "connectors.get": () => ({ connector: MCP_CONNECTOR }),
        "connectors.list": () => ({ connectors: [MCP_CONNECTOR] }),
        "connectors.grants": () => ({ grants: [] }),
        "connectors.calls": () => ({ calls: [] }),
        "connectors.test": () => ({
          connector_id: MCP_CONNECTOR.id,
          ok: true,
          tools: [{ name: "echo", description: "Echo text", read_only: false }],
          skipped: [],
          skipped_total: 0,
          duration_ms: 5,
        }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: false,
          },
        }),
      },
    });
    const testBtn = await screen.findByRole("button", { name: "Test connection" });
    await user.click(testBtn);
    expect(
      await screen.findByText("Off for every tool while Ask me before outside tool calls is off"),
    ).toBeInTheDocument();
  });

  it("hides Import from Composio and Outside tools below level 27", async () => {
    await renderInShell({
      entry: "/settings",
      routes: ROUTES,
      serverApiLevel: 26,
      handlers: {
        "composio.status": () => ({
          key: { set: true, last_checked_at: null, error: null },
          triggers: { linked: false, on: false },
        }),
      },
    });
    expect(await screen.findByRole("button", { name: "Test key" })).toBeInTheDocument();
    expect(screen.queryByRole("switch", { name: "Ask me before outside tool calls" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Import from Composio" })).toBeNull();

    cleanup();
    await renderInShell({
      entry: "/connectors",
      routes: ROUTES,
      serverApiLevel: 26,
      handlers: {
        "connectors.list": () => ({ connectors: [] }),
        "connectors.grants": () => ({ grants: [] }),
        "connectors.presets": () => ({ presets: [] }),
        "composio.status": () => ({
          key: { set: true, last_checked_at: null, error: null },
          triggers: { linked: false, on: false },
        }),
        "composio.accounts": () => ({ accounts: [], calls_this_month: 0 }),
      },
    });
    expect(await screen.findByText("No connectors yet")).toBeInTheDocument();
    expect(await screen.findByTestId("composio-monthly-calls")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Import from Composio" })).toBeNull();
  });

  it("mentions skipped accounts in the import notice", async () => {
    await renderInShell({
      entry: "/connectors",
      routes: ROUTES,
      serverApiLevel: LEVEL,
      handlers: {
        "connectors.list": () => ({ connectors: [] }),
        "connectors.grants": () => ({ grants: [] }),
        "connectors.presets": () => ({ presets: [] }),
        "composio.status": () => ({
          key: { set: true, last_checked_at: null, error: null },
          triggers: { linked: false, on: false },
        }),
        "composio.accounts": () => ({ accounts: [], calls_this_month: 0 }),
        "composio.import": () => ({ imported: [], expired: [], skipped: 2 }),
        "companies.settings": () => ({
          settings: {
            agents_edit_own_instructions: false,
            agents_hire_without_approval: false,
            agents_use_all_connectors: true,
            outside_calls_need_approval: true,
          },
        }),
      },
    });
    const user = userEvent.setup();
    const btn = await screen.findByRole("button", { name: "Import from Composio" });
    await user.click(btn);
    expect(await screen.findByText("No new active accounts imported (2 skipped).")).toBeInTheDocument();
  });
});
