import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { COMPOSIO_API_LEVEL } from "../api/serverInfo";
import type {
  Agent,
  ComposioToolkit,
  ComposioToolkitToolsResult,
  Connector,
  ConnectorCall,
  ConnectorGrant,
} from "../api/types";
import { ADA, renderInShell, type RpcHandlers } from "../test/harness";
import { ConnectorDetailPage } from "./ConnectorDetailPage";
import { ConnectorsPage } from "./ConnectorsPage";

const ROUTES = [
  { path: "connectors", element: <ConnectorsPage /> },
  { path: "connectors/:connectorId", element: <ConnectorDetailPage /> },
  { path: "settings", element: <div>Settings page</div> },
  { path: "agents/:agentId", element: <div>Agent page</div> },
];

const FEATURED: ComposioToolkit[] = [
  {
    slug: "gmail",
    name: "Gmail",
    description: "Read and send Gmail messages.",
    auth_schemes: ["OAUTH2"],
    managed_auth_schemes: ["OAUTH2"],
    latest_version: "20260101_00",
    featured: true,
  },
  {
    slug: "serpapi",
    name: "SerpApi",
    description: "Search engine results.",
    auth_schemes: ["API_KEY"],
    managed_auth_schemes: [],
    latest_version: "20260101_00",
    featured: false,
  },
];

function gmailConnector(partial: Partial<Connector> = {}): Connector {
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
    ...partial,
  };
}

const GMAIL_TOOLS: ComposioToolkitToolsResult = {
  tools: [
    {
      name: "GMAIL_SEND_EMAIL",
      exposed_name: "x_gmail_GMAIL_SEND_EMAIL",
      description: "Send an email.",
      needs_approval: true,
      read_only: false,
    },
    {
      name: "GMAIL_FETCH_EMAILS",
      exposed_name: "x_gmail_GMAIL_FETCH_EMAILS",
      description: "Read recent messages.",
      needs_approval: true,
      read_only: true,
    },
  ],
  skipped: [],
  skipped_total: 0,
  pinned_version: "20260101_00",
  latest_version: "20260201_00",
};

afterEach(() => {
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("Composio connectors UI", () => {
  it("shows monthly Composio call count and toolkit status on the Connectors page", async () => {
    const handlers: RpcHandlers = {
      "agents.list": () => ({ agents: [ADA] }),
      "connectors.list": () => ({
        connectors: [
          gmailConnector(),
          gmailConnector({
            id: "conn-slack",
            slug: "slack",
            name: "Slack",
            composio: {
              toolkit: "slack",
              version: "20260101_00",
              account_id: "ca-2",
              account_status: "expired",
              imported: false,
            },
          }),
        ],
      }),
      "composio.status": () => ({ key: { set: true } }),
      "composio.accounts": () => ({ accounts: [], month: "2026-12", calls_this_month: 17 }),
    };

    await renderInShell({
      entry: "/connectors",
      routes: ROUTES,
      handlers,
      serverApiLevel: COMPOSIO_API_LEVEL,
    });

    expect(await screen.findByText("17 Composio calls this month")).toBeInTheDocument();
    const main = screen.getByRole("main");
    expect(within(main).getByText("Connected")).toBeInTheDocument();
    expect(within(main).getByText("Sign-in expired")).toBeInTheDocument();
  });

  it("connects a featured Composio toolkit via Connect Link from Add connector", async () => {
    const user = userEvent.setup();
    const openSpy = vi.spyOn(window, "open").mockReturnValue(null);
    const created = gmailConnector({
      composio: {
        toolkit: "gmail",
        version: "20260101_00",
        account_id: "ca-pending",
        account_status: "pending",
        imported: false,
      },
    });
    const list: Connector[] = [];

    const handlers: RpcHandlers = {
      "agents.list": () => ({ agents: [ADA] }),
      "connectors.list": () => ({ connectors: list }),
      "composio.status": () => ({ key: { set: true } }),
      "composio.toolkits": () => ({ toolkits: FEATURED }),
      "composio.connect": (params) => {
        expect(params.toolkit).toBe("gmail");
        list.push(created);
        return {
          connector: created,
          redirect_url: "https://connect.composio.dev/link/abc",
          connected_account_id: "ca-pending",
          status: "pending",
        };
      },
      "composio.toolkit_tools": () => GMAIL_TOOLS,
    };

    await renderInShell({
      entry: "/connectors",
      routes: ROUTES,
      handlers,
      serverApiLevel: COMPOSIO_API_LEVEL,
    });

    await user.click((await screen.findAllByRole("button", { name: "Add connector" }))[0]!);
    await user.click(await screen.findByRole("button", { name: "Connect Gmail" }));

    await waitFor(() => {
      expect(openSpy).toHaveBeenCalledWith(
        "https://connect.composio.dev/link/abc",
        "_blank",
        "noopener,noreferrer",
      );
    });
    expect(await screen.findByText("Waiting for sign-in")).toBeInTheDocument();
    // The popup was blocked (window.open answered null): the page offers the link itself.
    expect(await screen.findByRole("link", { name: "Open sign-in page" })).toHaveAttribute(
      "href",
      "https://connect.composio.dev/link/abc",
    );
  });

  it("shows read-only-first tools, interactive tool picker, version update, and disconnect on a Composio toolkit page", async () => {
    const user = userEvent.setup();
    let current = gmailConnector();
    const grants: ConnectorGrant[] = [];

    const { calls } = await renderInShell({
      entry: "/connectors/conn-gmail",
      routes: ROUTES,
      serverApiLevel: COMPOSIO_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "connectors.list": () => ({ connectors: [current] }),
        "connectors.grants": () => ({ grants }),
        "composio.status": () => ({ key: { set: true } }),
        "composio.accounts": () => ({ accounts: [], month: "2026-12", calls_this_month: 5 }),
        "composio.toolkit_tools": () => GMAIL_TOOLS,
        "connectors.grant": (params) => {
          const g: ConnectorGrant = {
            agent_id: params.agent_id as string,
            connector_id: params.connector_id as string,
            scope: params.scope as ConnectorGrant["scope"],
            created_at: 1,
          };
          grants.push(g);
          return { grant: g };
        },
        "composio.update_version": () => {
          current = {
            ...current,
            composio: { ...current.composio!, version: "20260201_00" },
          };
          return { connector: current };
        },
        "composio.disconnect": () => {
          current = {
            ...current,
            composio: { ...current.composio!, account_id: undefined, account_status: "disconnected" },
          };
          return { connector: current };
        },
      },
    });

    // Tools are grouped into Read tools (first) and Write tools.
    const readSection = await screen.findByTestId("connector-tools-read");
    const writeSection = screen.getByTestId("connector-tools-write");
    expect(within(readSection).getByTestId("connector-tool")).toHaveTextContent("GMAIL_FETCH_EMAILS");
    expect(within(writeSection).getByTestId("connector-tool")).toHaveTextContent("GMAIL_SEND_EMAIL");

    // Interactive tool picker defaults to "Only the tools I pick" and supports "Select read-only".
    await user.selectOptions(screen.getByLabelText("Agent"), ADA.id);
    await user.click(screen.getByRole("button", { name: "Select read-only" }));
    await user.click(screen.getByRole("button", { name: "Grant access" }));

    await waitFor(() => {
      const grantCall = calls.find((c) => c.method === "connectors.grant");
      expect(grantCall?.params.scope).toEqual({
        type: "tools",
        tools: ["GMAIL_FETCH_EMAILS"],
      });
    });

    // Version update button appears when a newer version is reported.
    await user.click(screen.getByRole("button", { name: /Update to 20260201_00/i }));
    await waitFor(() => {
      expect(calls.some((c) => c.method === "composio.update_version")).toBe(true);
    });

    // Disconnect requires confirmation.
    await user.click(screen.getByRole("button", { name: "Disconnect" }));
    await user.click(screen.getByRole("button", { name: "Confirm disconnect" }));
    await waitFor(() => {
      expect(calls.some((c) => c.method === "composio.disconnect")).toBe(true);
    });
  });

  it("names an archived agent's grant and a deleted agent's call on a Composio toolkit page (plan/12)", async () => {
    const now = Date.now();
    const cy: Agent = { ...ADA, id: "agent-3", name: "Cy", status: "paused", archived_at: now - 60_000 };
    const bo: Agent = {
      ...ADA,
      id: "agent-2",
      name: "Bo",
      status: "paused",
      archived_at: now - 120_000,
      deleted_at: now - 60_000,
      adapter_config: {},
    };
    const call: ConnectorCall = {
      id: "call-1",
      run_id: null,
      agent_id: bo.id,
      exposed_name: "x_gmail_GMAIL_FETCH_EMAILS",
      connector_id: "conn-gmail",
      tool: "GMAIL_FETCH_EMAILS",
      started_at: now - 3_600_000,
      duration_ms: 120,
      status: "ok",
      detail: null,
      approved: false,
      approval_id: null,
      arguments_digest: "d",
      arguments_summary: "",
      result_summary: null,
      result_bytes: null,
      created_at: now - 3_600_000,
    };
    await renderInShell({
      entry: "/connectors/conn-gmail",
      routes: ROUTES,
      serverApiLevel: COMPOSIO_API_LEVEL,
      handlers: {
        "agents.list": (p) => ({ agents: p.archived ? [cy] : p.deleted ? [bo] : [ADA] }),
        "connectors.list": () => ({ connectors: [gmailConnector()] }),
        "connectors.grants": () => ({
          grants: [
            { agent_id: cy.id, connector_id: "conn-gmail", scope: { type: "connector" }, created_at: 1 },
          ],
        }),
        "connectors.calls": () => ({ calls: [call] }),
        "composio.status": () => ({ key: { set: true } }),
        "composio.accounts": () => ({ accounts: [], month: "2026-12", calls_this_month: 1 }),
        "composio.toolkit_tools": () => GMAIL_TOOLS,
      },
    });

    const access = (await screen.findByRole("heading", { name: "Who may use it" })).closest("div")!;
    expect(await within(access).findByText("Cy")).toBeInTheDocument();
    // The picker to grant offers the live team only.
    const picker = within(access).getByLabelText("Agent");
    expect(within(picker).queryByRole("option", { name: "Cy" })).toBeNull();
    const calls = (await screen.findByRole("heading", { name: "Calls" })).closest("section")!;
    expect(await within(calls).findByRole("link", { name: "Bo, deleted" })).toHaveAttribute(
      "href",
      `/agents/${bo.id}`,
    );
  });

  it("shows 'Sign-in not finished' with a way to start again for an unfinished sign-in", async () => {
    const unfinished = gmailConnector({
      composio: {
        toolkit: "gmail",
        version: "20260101_00",
        account_id: "ca-unfinished",
        account_status: "failed",
        imported: false,
      },
    });

    await renderInShell({
      entry: "/connectors/conn-gmail",
      routes: ROUTES,
      serverApiLevel: COMPOSIO_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "connectors.list": () => ({ connectors: [unfinished] }),
        "connectors.grants": () => ({ grants: [] }),
        "composio.status": () => ({ key: { set: true } }),
        "composio.accounts": () => ({ accounts: [], month: "2026-12", calls_this_month: 0 }),
        "composio.toolkit_tools": () => GMAIL_TOOLS,
      },
    });

    expect(await screen.findByTestId("composio-account-status")).toHaveTextContent(
      "Sign-in not finished",
    );
    expect(screen.getByRole("button", { name: "Start sign-in again" })).toBeInTheDocument();
  });

  it("collapses large Composio tool lists behind Show all and still filters every tool", async () => {
    const user = userEvent.setup();
    const manyTools: ComposioToolkitToolsResult = {
      ...GMAIL_TOOLS,
      tools: Array.from({ length: 17 }, (_, i) => ({
        name: `GMAIL_TOOL_${i + 1}`,
        exposed_name: `x_gmail_GMAIL_TOOL_${i + 1}`,
        description: `Tool description ${i + 1}`,
        needs_approval: true,
        read_only: i < 2,
      })),
    };

    await renderInShell({
      entry: "/connectors/conn-gmail",
      routes: ROUTES,
      serverApiLevel: COMPOSIO_API_LEVEL,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "connectors.list": () => ({ connectors: [gmailConnector()] }),
        "connectors.grants": () => ({ grants: [] }),
        "composio.status": () => ({ key: { set: true } }),
        "composio.accounts": () => ({ accounts: [], month: "2026-12", calls_this_month: 2 }),
        "composio.toolkit_tools": () => manyTools,
      },
    });

    // 2 read tools + first 12 of 15 write tools render initially (14 total), with Show all 15 write tools.
    expect(await screen.findAllByTestId("connector-tool")).toHaveLength(14);
    expect(screen.getByRole("button", { name: "Show all 15 write tools" })).toBeInTheDocument();

    // Filtering matches tools beyond the initial 12 immediately.
    const filterInput = screen.getByLabelText("Filter toolkit tools");
    await user.type(filterInput, "TOOL_17");
    expect(screen.getAllByTestId("connector-tool")).toHaveLength(1);
    expect(screen.getByTestId("connector-tool")).toHaveTextContent("GMAIL_TOOL_17");

    // Clearing filter and expanding reveals all 17 tools.
    await user.clear(filterInput);
    await user.click(screen.getByRole("button", { name: "Show all 15 write tools" }));
    expect(screen.getAllByTestId("connector-tool")).toHaveLength(17);
  });
});
