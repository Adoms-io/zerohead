import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { appRoutes } from "../App";
import { ApiProvider } from "../api/provider";
import {
  INSTANCE_SETTINGS_API_LEVEL,
  STANDALONE_CHAT_API_LEVEL,
  SUBAGENT_CONTROL_API_LEVEL,
} from "../api/serverInfo";
import { ZeroheadClient } from "../api/ws";
import {
  parseSettingsSection,
  sectionForSettingsHash,
  SETTINGS_PATHS,
} from "../lib/settings";
import { FakeWebSocket, SAMPLE_DEVICE } from "../test/fakeSocket";
import { COMPANY, renderInShell, type RpcHandlers } from "../test/harness";
import { AgentToolsPage } from "./AgentToolsPage";
import { SettingsPage } from "./SettingsPage";

afterEach(() => {
  cleanup();
  window.localStorage.clear();
});

const ROUTES = [
  { path: "settings", element: <SettingsPage /> },
  { path: "settings/agent-tools", element: <AgentToolsPage /> },
  { path: "settings/:section", element: <SettingsPage /> },
];

const FULL_HANDLERS: RpcHandlers = {
  "companies.list": () => ({
    companies: [{ ...COMPANY, name: "Acme Labs" }],
  }),
  "companies.settings": () => ({
    settings: {
      agents_edit_own_instructions: false,
      agents_hire_without_approval: false,
      agents_use_all_connectors: true,
      granular_connector_access: false,
      agents_full_subagent_control: false,
      outside_calls_need_approval: true,
      agents_delete_without_approval: false,
      company_skills_need_approval: false,
      default_workspace_mode: "shared",
      low_trust_requires_sandbox: false,
      default_fallback_chain: [],
    },
  }),
  "devices.list": () => ({
    devices: [
      {
        id: "dev-1",
        name: "Workstation",
        created_at: 1,
        last_seen_at: 2,
      },
    ],
  }),
  "connect.status": () => ({
    status: {
      linked: false,
      relay: "offline",
      devices: [],
    },
  }),
  "remotes.list": () => ({ remotes: [] }),
  "harness.list": () => ({ harnesses: [] }),
  "openrouter.status": () => ({ key: { set: false } }),
  "composio.status": () => ({ key: { set: false }, triggers: false, linked: false }),
  "composio.cli_status": () => ({ installed: false, logged_in: false }),
  "update.status": () => ({
    mode: "notify",
    running: "0.16.0",
    available: null,
    phase: { state: "idle" },
    runs_going: 0,
    can_update: true,
  }),
  "instance.settings": () => ({
    settings: {
      max_runs: 2,
      default_max_runs: 2,
      min_max_runs: 1,
      max_max_runs: 64,
      max_runs_source: "default",
    },
  }),
  "chat.status": () => ({ channels: [] }),
};

async function mountZeroCompanyApp(entry: string) {
  window.localStorage.setItem("zerohead.device_token", "tok-zero");
  const sockets: FakeWebSocket[] = [];
  const client = new ZeroheadClient({
    createSocket: () => {
      const ws = new FakeWebSocket();
      ws.onSend = (frame, socket) => {
        if (frame.method === "auth.login") {
          socket.replyOk(frame.id, {
            device: SAMPLE_DEVICE,
            server: {
              version: "0.16.0",
              api_level: STANDALONE_CHAT_API_LEVEL,
              min_app_level: 1,
            },
          });
          return;
        }
        if (frame.method === "companies.list") {
          socket.replyOk(frame.id, { companies: [] });
          return;
        }
        if (frame.method === "standalone_chat.list") {
          socket.replyOk(frame.id, { chats: [] });
          return;
        }
        if (frame.method === "devices.list") {
          socket.replyOk(frame.id, { devices: [SAMPLE_DEVICE] });
          return;
        }
        if (frame.method === "remotes.list") {
          socket.replyOk(frame.id, { remotes: [], local_name: "This computer" });
          return;
        }
        if (frame.method === "update.status") {
          socket.replyOk(frame.id, {
            mode: "notify",
            running: "0.16.0",
            available: null,
            phase: { state: "idle" },
            runs_going: 0,
            can_update: true,
          });
          return;
        }
        if (frame.method === "harness.list") {
          socket.replyOk(frame.id, { harnesses: [] });
          return;
        }
        if (frame.method === "openrouter.status") {
          socket.replyOk(frame.id, { key: { set: false } });
          return;
        }
        if (frame.method === "composio.status") {
          socket.replyOk(frame.id, { key: { set: false }, triggers: false, linked: false });
          return;
        }
        if (frame.method === "composio.cli_status") {
          socket.replyOk(frame.id, { installed: false, logged_in: false });
          return;
        }
        socket.replyOk(frame.id, {});
      };
      sockets.push(ws);
      return ws;
    },
  });
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
  });
  const router = createMemoryRouter(appRoutes, { initialEntries: [entry] });
  render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={client}>
        <RouterProvider router={router} />
      </ApiProvider>
    </QueryClientProvider>,
  );
  await act(async () => {
    sockets[0]!.triggerOpen();
  });
  return { router };
}

describe("settings path helpers", () => {
  it("parses valid sections and rejects unknown ones", () => {
    expect(parseSettingsSection("general")).toBe("general");
    expect(parseSettingsSection("company")).toBe("company");
    expect(parseSettingsSection("tools")).toBe("tools");
    expect(parseSettingsSection("notifications")).toBe("notifications");
    expect(parseSettingsSection("devices")).toBe("devices");
    expect(parseSettingsSection("agent-tools")).toBeNull();
    expect(parseSettingsSection("unknown")).toBeNull();
    expect(parseSettingsSection(undefined)).toBeNull();
  });

  it("maps card hashes to their owning section", () => {
    expect(sectionForSettingsHash("#openrouter")).toBe("tools");
    expect(sectionForSettingsHash("composio")).toBe("tools");
    expect(sectionForSettingsHash("#other-computers")).toBe("devices");
    expect(sectionForSettingsHash("#chat-bridge")).toBe("notifications");
    expect(sectionForSettingsHash("#connectors")).toBe("company");
    expect(sectionForSettingsHash("#appearance")).toBe("general");
    expect(sectionForSettingsHash("#concurrency")).toBe("general");
    expect(sectionForSettingsHash("#unknown")).toBeNull();
    expect(sectionForSettingsHash("")).toBeNull();
  });
});

describe("SettingsPage sections (plan/45)", () => {
  it("splits all cards across five URL-addressable sections and navigates between them", async () => {
    const user = userEvent.setup();
    const { router } = await renderInShell({
      entry: "/settings",
      routes: ROUTES,
      serverApiLevel: SUBAGENT_CONTROL_API_LEVEL,
      handlers: FULL_HANDLERS,
    });

    // Default /settings renders General
    const page = await screen.findByTestId("settings-page");
    expect(page).toHaveAttribute("data-section", "general");
    const nav = screen.getByRole("navigation", { name: "Settings sections" });
    expect(within(nav).getByRole("link", { name: "General" })).toHaveAttribute(
      "aria-current",
      "page",
    );
    expect(await within(nav).findByText("Acme Labs")).toBeInTheDocument();
    expect(screen.getByLabelText("Theme")).toBeInTheDocument();
    expect(await screen.findByTestId("updates-card")).toBeInTheDocument();
    expect(screen.queryByTestId("concurrency-card")).toBeNull();
    expect(screen.queryByTestId("hiring-card")).toBeNull();
    expect(screen.queryByTestId("remote-access")).toBeNull();

    // Company section: all 9 company policy & bundle cards, with active company name in subtitle
    await user.click(within(nav).getByRole("link", { name: /Company/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe(SETTINGS_PATHS.company));
    expect(screen.getByText(/Policies, defaults and bundles for Acme Labs/)).toBeInTheDocument();
    expect(await screen.findByTestId("own-instructions-card")).toBeInTheDocument();
    expect(screen.getByTestId("hiring-card")).toBeInTheDocument();
    expect(screen.getByTestId("company-skills-approval-card")).toBeInTheDocument();
    expect(screen.getByTestId("subagent-control-card")).toBeInTheDocument();
    expect(screen.getByTestId("connectors-for-agents-card")).toBeInTheDocument();
    expect(screen.getByTestId("outside-tools-card")).toBeInTheDocument();
    expect(screen.getByTestId("workspace-settings-card")).toBeInTheDocument();
    expect(screen.getByText("Default fallback models")).toBeInTheDocument();
    expect(screen.getByTestId("export-company-card")).toBeInTheDocument();

    // Tools & integrations section
    await user.click(within(nav).getByRole("link", { name: /Tools & integrations/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe(SETTINGS_PATHS.tools));
    expect(await screen.findByTestId("agent-tools-summary")).toBeInTheDocument();
    expect(screen.getByTestId("openrouter-card")).toBeInTheDocument();
    expect(screen.getByTestId("composio-card")).toBeInTheDocument();
    expect(screen.queryByTestId("hiring-card")).toBeNull();

    // Notifications & bridge section
    await user.click(within(nav).getByRole("link", { name: /Notifications & bridge/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe(SETTINGS_PATHS.notifications));
    expect(await screen.findByText("Notifications on this device")).toBeInTheDocument();
    expect(screen.getByTestId("chat-bridge-card")).toBeInTheDocument();

    // Devices & remote section
    await user.click(within(nav).getByRole("link", { name: /Devices & remote/ }));
    await waitFor(() => expect(router.state.location.pathname).toBe(SETTINGS_PATHS.devices));
    expect(await screen.findByRole("heading", { name: "Connection" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "This device" })).toBeInTheDocument();
    expect(screen.getByTestId("pair-device")).toBeInTheDocument();
    expect(screen.getByTestId("remote-access")).toBeInTheDocument();
    expect(screen.getByTestId("other-computers")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Paired devices" })).toBeInTheDocument();
  });

  it("redirects legacy /settings#<hash> deep links to their owning section while keeping the hash", async () => {
    const cases: Array<[string, string, string]> = [
      ["/settings#updates", "/settings/general", "updates-card"],
      ["/settings#openrouter", "/settings/tools", "openrouter-card"],
      ["/settings#other-computers", "/settings/devices", "other-computers"],
      ["/settings#chat-bridge", "/settings/notifications", "chat-bridge-card"],
      ["/settings#composio", "/settings/tools", "composio-card"],
      ["/settings#connectors", "/settings/company", "connectors-for-agents-card"],
    ];

    for (const [entry, expectedPath, testId] of cases) {
      const scrollSpy = vi.fn();
      const origScroll = HTMLElement.prototype.scrollIntoView;
      HTMLElement.prototype.scrollIntoView = scrollSpy;
      try {
        const { router } = await renderInShell({
          entry,
          routes: ROUTES,
          serverApiLevel: SUBAGENT_CONTROL_API_LEVEL,
          handlers: FULL_HANDLERS,
        });
        await waitFor(() => expect(router.state.location.pathname).toBe(expectedPath));
        expect(router.state.location.hash).toBe(entry.slice("/settings".length));
        expect(await screen.findByTestId(testId)).toBeInTheDocument();
        await waitFor(() => expect(scrollSpy).toHaveBeenCalled());
      } finally {
        HTMLElement.prototype.scrollIntoView = origScroll;
        cleanup();
      }
    }
  });

  it("redirects unknown /settings/:section routes to /settings/general", async () => {
    const { router } = await renderInShell({
      entry: "/settings/does-not-exist",
      routes: ROUTES,
      serverApiLevel: SUBAGENT_CONTROL_API_LEVEL,
      handlers: FULL_HANDLERS,
    });
    await waitFor(() => expect(router.state.location.pathname).toBe(SETTINGS_PATHS.general));
    expect(await screen.findByLabelText("Theme")).toBeInTheDocument();
  });

  it("allows /settings/* in zero-company mode, hides Company nav, and explains /settings/company", async () => {
    await mountZeroCompanyApp("/settings/company");

    const nav = await screen.findByRole("navigation", { name: "Settings sections" });
    expect(within(nav).queryByRole("link", { name: /Company/ })).toBeNull();
    expect(within(nav).getByRole("link", { name: "General" })).toBeInTheDocument();
    expect(within(nav).getByRole("link", { name: /Tools & integrations/ })).toBeInTheDocument();
    expect(await screen.findByTestId("settings-no-company")).toBeInTheDocument();
  });

  it("shows calm fallback messages on older servers when a section has no supported cards", async () => {
    await renderInShell({
      entry: "/settings/company",
      routes: ROUTES,
      serverApiLevel: 3,
      handlers: FULL_HANDLERS,
    });
    expect(await screen.findByTestId("settings-company-unsupported")).toBeInTheDocument();
    expect(screen.queryByText("Autonomy and approvals")).toBeNull();
    cleanup();

    await renderInShell({
      entry: "/settings/tools",
      routes: ROUTES,
      serverApiLevel: 3,
      handlers: FULL_HANDLERS,
    });
    expect(await screen.findByTestId("settings-tools-unsupported")).toBeInTheDocument();
  });

  it("shows ConcurrencyCard in General at INSTANCE_SETTINGS_API_LEVEL and supports #concurrency", async () => {
    const { router } = await renderInShell({
      entry: "/settings#concurrency",
      routes: ROUTES,
      serverApiLevel: INSTANCE_SETTINGS_API_LEVEL,
      handlers: FULL_HANDLERS,
    });
    await waitFor(() => expect(router.state.location.pathname).toBe(SETTINGS_PATHS.general));
    expect(router.state.location.hash).toBe("#concurrency");
    expect(await screen.findByTestId("concurrency-card")).toBeInTheDocument();
    expect(await screen.findByLabelText("Maximum concurrent runs")).toHaveValue(2);
  });
});
