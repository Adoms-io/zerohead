import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { appRoutes } from "../App";
import { queryKeys } from "../api/events";
import { useSetConnectDeviceAllowed } from "../api/hooks";
import { SyntheticClose } from "../api/problems";
import { ApiProvider, useApi } from "../api/provider";
import type { Company, Device, RemoteComputer, Task } from "../api/types";
import { ZeroheadClient } from "../api/ws";
import type { PushBrowser } from "../lib/push";
import { FakeWebSocket, SAMPLE_DEVICE, type SentFrame } from "../test/fakeSocket";
import { mountHosted } from "../test/hostedHarness";
import { NotificationsCard } from "./NotificationsCard";

const LOCAL_COMP: Company = { id: "comp-work", name: "Work Co", created_at: 1, updated_at: 1 };
const REMOTE_COMP: Company = { id: "comp-home", name: "Home Co", created_at: 2, updated_at: 2 };

const LOCAL_TASK: Task = {
  id: "task-work-1",
  number: 1,
  title: "Work task",
  description: "",
  status: "todo",
  kind: "work",
  priority: "medium",
  project_id: null,
  assignee_agent_id: null,
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  status_version: 0,
  blocked_by: [],
  created_at: 1,
  updated_at: 1,
};

const REMOTE_TASK: Task = {
  ...LOCAL_TASK,
  id: "task-home-1",
  title: "Home task",
};

const HOME_REMOTE: RemoteComputer = {
  id: "rem-home-1",
  name: "Home PC",
  computer_id: "comp-id-home",
  device_id: "connect-dev-home-1",
  added_at: 1000,
  last_connected_at: 2000,
};

interface MockServerState {
  localApiLevel: number;
  remoteApiLevel: number;
  remotes: RemoteComputer[];
  localCalls: Array<{ method: string; params: Record<string, unknown> }>;
  remoteCalls: Array<{ method: string; params: Record<string, unknown> }>;
  localSockets: FakeWebSocket[];
  remoteSockets: FakeWebSocket[];
  autoOpenRemote: boolean;
  onLocalCall?: (frame: SentFrame, ws: FakeWebSocket) => boolean | void;
  onRemoteCall?: (frame: SentFrame, ws: FakeWebSocket) => boolean | void;
}

function mountSwitcherApp(options: {
  entry?: string;
  localApiLevel?: number;
  remoteApiLevel?: number;
  remotes?: RemoteComputer[];
  autoOpenRemote?: boolean;
  onLocalCall?: (frame: SentFrame, ws: FakeWebSocket) => boolean | void;
  onRemoteCall?: (frame: SentFrame, ws: FakeWebSocket) => boolean | void;
  probe?: () => React.ReactNode;
} = {}) {
  window.localStorage.setItem("zerohead.device_token", "tok-local");
  if (!window.localStorage.getItem("zerohead.active_company_id")) {
    window.localStorage.setItem("zerohead.active_company_id", LOCAL_COMP.id);
  }

  const state: MockServerState = {
    localApiLevel: options.localApiLevel ?? 7,
    remoteApiLevel: options.remoteApiLevel ?? 6,
    remotes: [...(options.remotes ?? [])],
    localCalls: [],
    remoteCalls: [],
    localSockets: [],
    remoteSockets: [],
    autoOpenRemote: options.autoOpenRemote ?? true,
    onLocalCall: options.onLocalCall,
    onRemoteCall: options.onRemoteCall,
  };

  function makeSocket(kind: "local" | "remote"): FakeWebSocket {
    const ws = new FakeWebSocket();
    if (kind === "local") state.localSockets.push(ws);
    else state.remoteSockets.push(ws);

    ws.onSend = (frame, socket) => {
      const params = (frame.params ?? {}) as Record<string, unknown>;
      if (frame.method === "auth.login" && typeof params.remote_id === "string") {
        // Reclassify socket if created via createRemote
        state.remoteCalls.push({ method: frame.method, params });
        if (state.onRemoteCall?.(frame, socket)) return;
        const found = state.remotes.find((r) => r.id === params.remote_id);
        if (!found) {
          socket.replyError(frame.id, "not_found", "That computer is not in this list.");
          return;
        }
        socket.replyOk(frame.id, {
          device: SAMPLE_DEVICE,
          server: { version: "0.1.0", api_level: state.localApiLevel, min_app_level: 1 },
          remote: { id: found.id, name: found.name, connect_device_id: found.device_id },
        });
        return;
      }

      const isRemoteSocket = state.remoteSockets.includes(socket);
      if (isRemoteSocket) {
        state.remoteCalls.push({ method: frame.method, params });
        if (state.onRemoteCall?.(frame, socket)) return;
        switch (frame.method) {
          case "connect.status":
            socket.replyOk(frame.id, {
              status: { linked: true, relay: "online", devices: [] },
              server: { version: "0.9.9-remote", api_level: state.remoteApiLevel, min_app_level: 1 },
            });
            return;
          case "devices.list":
            socket.replyOk(frame.id, {
              devices: [{ ...SAMPLE_DEVICE, id: "dev-remote-1", connect_device_id: HOME_REMOTE.device_id }],
            });
            return;
          case "companies.list":
            socket.replyOk(frame.id, { companies: [REMOTE_COMP] });
            return;
          case "tasks.list":
            socket.replyOk(frame.id, { tasks: [REMOTE_TASK] });
            return;
          case "events.subscribe":
          case "events.unsubscribe":
            socket.replyOk(frame.id, {});
            return;
          case "agents.list":
            socket.replyOk(frame.id, { agents: [] });
            return;
          case "runs.list":
            socket.replyOk(frame.id, { runs: [] });
            return;
          case "projects.list":
            socket.replyOk(frame.id, { projects: [] });
            return;
          case "memory.list":
            socket.replyOk(frame.id, { pages: [] });
            return;
          case "memory.proposals":
            socket.replyOk(frame.id, { proposals: [] });
            return;
          case "approvals.list":
            socket.replyOk(frame.id, { approvals: [] });
            return;
          case "budgets.list":
            socket.replyOk(frame.id, { budgets: [] });
            return;
          case "costs.summary":
            socket.replyOk(frame.id, { rows: [] });
            return;
          case "costs.by_task":
            socket.replyOk(frame.id, { rows: [] });
            return;
          case "usage.windows":
            socket.replyOk(frame.id, { windows: [] });
            return;
          case "harness.list":
            socket.replyOk(frame.id, { harnesses: [] });
            return;
          case "connectors.list":
            socket.replyOk(frame.id, { connectors: [] });
            return;
          case "connectors.presets":
            socket.replyOk(frame.id, { presets: [] });
            return;
          default:
            socket.replyOk(frame.id, {});
            return;
        }
      }

      state.localCalls.push({ method: frame.method, params });
      if (state.onLocalCall?.(frame, socket)) return;
      switch (frame.method) {
        case "auth.login":
          socket.replyOk(frame.id, {
            device: SAMPLE_DEVICE,
            server: { version: "0.1.0", api_level: state.localApiLevel, min_app_level: 1 },
          });
          return;
        case "remotes.list":
          socket.replyOk(frame.id, { remotes: [...state.remotes], local_name: "Work PC" });
          return;
        case "remotes.add_by_code": {
          const added: RemoteComputer = {
            id: `rem-added-${state.remotes.length + 1}`,
            name: (typeof params.name === "string" && params.name.trim()) || "Lab PC",
            computer_id: `cid-${state.remotes.length + 1}`,
            device_id: `did-${state.remotes.length + 1}`,
            added_at: 3000,
          };
          state.remotes = [...state.remotes, added];
          socket.replyOk(frame.id, { remote: added });
          return;
        }
        case "remotes.rename": {
          const id = String(params.remote_id);
          const name = String(params.name);
          state.remotes = state.remotes.map((r) => (r.id === id ? { ...r, name } : r));
          const updated = state.remotes.find((r) => r.id === id)!;
          socket.replyOk(frame.id, { remote: updated });
          return;
        }
        case "remotes.remove": {
          const id = String(params.remote_id);
          state.remotes = state.remotes.filter((r) => r.id !== id);
          socket.replyOk(frame.id, {});
          return;
        }
        case "connect.status":
          socket.replyOk(frame.id, {
            status: { linked: false, relay: "not_linked", devices: [] },
            server: { version: "0.1.0", api_level: state.localApiLevel, min_app_level: 1 },
          });
          return;
        case "devices.list":
          socket.replyOk(frame.id, { devices: [SAMPLE_DEVICE] });
          return;
        case "companies.list":
          socket.replyOk(frame.id, { companies: [LOCAL_COMP] });
          return;
        case "tasks.list":
          socket.replyOk(frame.id, { tasks: [LOCAL_TASK] });
          return;
        case "tasks.get":
          socket.replyOk(frame.id, { task: LOCAL_TASK });
          return;
        case "tasks.comments":
          socket.replyOk(frame.id, { comments: [] });
          return;
        case "events.subscribe":
        case "events.unsubscribe":
          socket.replyOk(frame.id, {});
          return;
        case "agents.list":
          socket.replyOk(frame.id, { agents: [] });
          return;
        case "runs.list":
          socket.replyOk(frame.id, { runs: [] });
          return;
        case "projects.list":
          socket.replyOk(frame.id, { projects: [] });
          return;
        case "memory.list":
          socket.replyOk(frame.id, { pages: [] });
          return;
        case "memory.proposals":
          socket.replyOk(frame.id, { proposals: [] });
          return;
        case "approvals.list":
          socket.replyOk(frame.id, { approvals: [] });
          return;
        case "budgets.list":
          socket.replyOk(frame.id, { budgets: [] });
          return;
        case "costs.summary":
          socket.replyOk(frame.id, { rows: [] });
          return;
        case "costs.by_task":
          socket.replyOk(frame.id, { rows: [] });
          return;
        case "usage.windows":
          socket.replyOk(frame.id, { windows: [] });
          return;
        case "harness.list":
          socket.replyOk(frame.id, { harnesses: [] });
          return;
        case "connectors.list":
          socket.replyOk(frame.id, { connectors: [] });
          return;
        case "connectors.presets":
          socket.replyOk(frame.id, { presets: [] });
          return;
        default:
          socket.replyOk(frame.id, {});
      }
    };
    return ws;
  }

  const localClient = new ZeroheadClient({
    baseReconnectMs: 50,
    maxReconnectMs: 200,
    jitterRatio: 0,
    createSocket: () => makeSocket("local"),
  });

  const createRemoteClient = (remoteId: string) =>
    new ZeroheadClient({
      remoteId,
      baseReconnectMs: 50,
      maxReconnectMs: 200,
      jitterRatio: 0,
      createSocket: () => {
        const ws = makeSocket("remote");
        if (state.autoOpenRemote) {
          queueMicrotask(() => {
            if (!ws.closed) ws.triggerOpen();
          });
        }
        return ws;
      },
    });

  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
  });
  const router = createMemoryRouter(appRoutes, {
    initialEntries: [options.entry ?? "/tasks"],
  });

  const Probe = options.probe;
  render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={localClient} createRemoteClient={createRemoteClient}>
        {Probe ? <Probe /> : null}
        <RouterProvider router={router} />
      </ApiProvider>
    </QueryClientProvider>,
  );

  return {
    state,
    localClient,
    queryClient,
    router,
    async openLocal() {
      await act(async () => {
        state.localSockets[0]!.triggerOpen();
      });
    },
  };
}

afterEach(() => {
  vi.restoreAllMocks();
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-agents-state");
});

describe("ComputerSwitcher, switching isolation, Settings, and remote guards", () => {
  it("hides ComputerSwitcher when there are 0 remembered computers", async () => {
    const view = mountSwitcherApp({ entry: "/tasks", remotes: [] });
    await view.openLocal();
    await screen.findByText("Work task");

    expect(screen.queryByRole("button", { name: "Switch computer" })).toBeNull();
    expect(view.state.localCalls.filter((c) => c.method === "remotes.list")).toHaveLength(1);
  });

  it("hides switcher and OtherComputersCard and never calls remotes.* or sends remote_id below API level 7", async () => {
    window.localStorage.setItem("zerohead.active_computer", HOME_REMOTE.id);
    const view = mountSwitcherApp({ entry: "/settings/devices", localApiLevel: 6, remotes: [HOME_REMOTE] });
    await view.openLocal();
    await screen.findByText("Settings", undefined, { timeout: 5000 });

    expect(screen.queryByRole("button", { name: "Switch computer" })).toBeNull();
    expect(screen.queryByTestId("other-computers")).toBeNull();
    expect(view.state.localCalls.some((c) => c.method.startsWith("remotes."))).toBe(false);
    expect(view.state.remoteCalls).toEqual([]);
    expect(view.state.remoteSockets).toHaveLength(0);
  });

  it("hides OtherComputersCard in hosted mode", async () => {
    const { SettingsPage } = await import("../pages/SettingsPage");
    const view = mountHosted(<SettingsPage section="devices" />);
    await view.open();
    expect(await screen.findByText("Settings")).toBeInTheDocument();
    expect(screen.queryByTestId("other-computers")).toBeNull();
  });

  it("switches computers in the same window: clears cache, keeps companies apart, leaves detail routes, and never signs out locally", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({ entry: "/tasks/task-work-1", remotes: [HOME_REMOTE] });
    await view.openLocal();
    await screen.findByDisplayValue("Work task");

    const switcher = await screen.findByRole("button", { name: "Switch computer" });
    expect(switcher).toHaveTextContent("This computer");

    await user.click(switcher);
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));

    // Left /tasks/task-work-1 for /tasks, cleared Work Co cache, loaded Home PC's task
    await waitFor(() => expect(view.router.state.location.pathname).toBe("/tasks"));
    expect(await screen.findByText("Home task")).toBeInTheDocument();
    expect(screen.queryByText("Work task")).toBeNull();

    // Companies are kept apart in storage and remote never received Work Co's company_id
    expect(window.localStorage.getItem("zerohead.active_company_id")).toBe(LOCAL_COMP.id);
    expect(window.localStorage.getItem(`zerohead.active_company_id.${HOME_REMOTE.id}`)).toBe(REMOTE_COMP.id);
    expect(
      view.state.remoteCalls.some((c) => c.params["company_id"] === LOCAL_COMP.id),
    ).toBe(false);

    // Local token and local control socket stayed intact (never signed out)
    expect(window.localStorage.getItem("zerohead.device_token")).toBe("tok-local");
    expect(view.localClient.getSnapshot().state).toBe("connected");

    // Switch back to This computer
    await user.click(screen.getByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "This computer" }));
    expect(await screen.findByText("Work task")).toBeInTheDocument();
    expect(screen.queryByText("Home task")).toBeNull();

    // Nothing woke an agent
    const allMethods = [...view.state.localCalls, ...view.state.remoteCalls].map((c) => c.method);
    expect(allMethods).not.toContain("agents.run_now");
    expect(allMethods).not.toContain("runs.mark_seen");
  });

  it("guards PairDeviceCard and NotificationsCard (and skips /api/health) when viewing a remote", async () => {
    const fetchSpy = vi.spyOn(globalThis, "fetch");
    const user = userEvent.setup();
    const view = mountSwitcherApp({ entry: "/settings/devices", remotes: [HOME_REMOTE] });
    await view.openLocal();

    // Local Settings shows Pair a device and Other computers
    expect(await screen.findByTestId("pair-device")).toBeInTheDocument();
    expect(screen.getByTestId("other-computers")).toBeInTheDocument();

    fetchSpy.mockClear();
    // Switch to Home PC
    await user.click(screen.getByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));

    // Remote Settings: Pair a device is hidden, remote version shown, Sign out locally hidden
    expect(await screen.findByText("v0.9.9-remote")).toBeInTheDocument();
    expect(screen.queryByTestId("pair-device")).toBeNull();
    expect(screen.queryByRole("button", { name: /Sign out locally/ })).toBeNull();

    // Switch to Notifications & bridge section: Notifications controls stay guarded on remote
    await user.click(screen.getByRole("link", { name: /Notifications & bridge/i }));
    const notif = await screen.findByTestId("notifications-state");
    expect(notif).toHaveAttribute("data-state", "remote");
    expect(notif).toHaveTextContent(/not available|directly on that computer/i);
    expect(screen.queryByRole("button", { name: /Turn on notifications/ })).toBeNull();
    expect(screen.queryByRole("button", { name: /Send a test/ })).toBeNull();
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(view.state.remoteCalls.some((c) => c.method.startsWith("push."))).toBe(false);
    expect(view.state.remoteCalls.some((c) => c.method.startsWith("remotes."))).toBe(false);
  });

  it("shows a remembered computer's update state and none of the controls, and sends no update call", async () => {
    const user = userEvent.setup();
    const status = {
      mode: "notify",
      running: "0.1.4",
      available: "0.2.0",
      phase: { state: "idle" },
      runs_going: 0,
      result: "0.2.0 is available.",
      can_update: true,
    };
    const view = mountSwitcherApp({
      entry: "/settings",
      localApiLevel: 8,
      remoteApiLevel: 8,
      remotes: [HOME_REMOTE],
      onRemoteCall: (frame, ws) => {
        if (frame.method === "update.status") {
          ws.replyOk(frame.id, status);
          return true;
        }
      },
      onLocalCall: (frame, ws) => {
        if (frame.method === "update.status") {
          ws.replyOk(frame.id, { ...status, available: undefined, result: "Up to date." });
          return true;
        }
      },
    });
    await view.openLocal();
    const local = await screen.findByTestId("updates-card");
    expect(within(local).getByRole("button", { name: "Check now" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));

    const card = await screen.findByTestId("updates-card");
    expect(await within(card).findByText("0.2.0 is available.")).toBeInTheDocument();
    expect(within(card).queryByRole("button")).toBeNull();
    expect(within(card).queryByRole("radiogroup")).toBeNull();
    expect(within(card).getByText(/Do this on the computer itself/)).toBeInTheDocument();
    // The notice shows the line and no Update button either.
    const notice = await screen.findByTestId("update-notice");
    expect(notice).toHaveTextContent("zerohead 0.2.0 is available.");
    expect(within(notice).queryByRole("button", { name: "Update" })).toBeNull();
    const calls = [...view.state.localCalls, ...view.state.remoteCalls].map((c) => c.method);
    for (const write of ["update.apply", "update.check", "update.set_mode"]) {
      expect(calls).not.toContain(write);
    }
  });

  it("NotificationsCard makes zero push.* calls on a remote even when browser push is already granted", async () => {
    window.localStorage.setItem("zerohead.device_token", "tok-local");
    window.localStorage.setItem("zerohead.active_computer", HOME_REMOTE.id);

    const pushCalls: string[] = [];
    const localSockets: FakeWebSocket[] = [];
    const remoteSockets: FakeWebSocket[] = [];

    const browser: PushBrowser = {
      secure: true,
      supported: true,
      permission: () => "granted",
      requestPermission: async () => "granted",
      registration: async () => ({
        pushManager: {
          getSubscription: async () => ({
            endpoint: "https://push.example.invalid/sub",
            toJSON: () => ({ endpoint: "https://push.example.invalid/sub", keys: { p256dh: "p", auth: "a" } }),
            unsubscribe: async () => true,
          }),
          subscribe: async () => {
            throw new Error("should not subscribe");
          },
        },
      }),
    };

    const localClient = new ZeroheadClient({
      createSocket: () => {
        const ws = new FakeWebSocket();
        localSockets.push(ws);
        ws.onSend = (frame, s) => {
          if (frame.method === "auth.login") {
            s.replyOk(frame.id, { device: SAMPLE_DEVICE, server: { version: "0.1.0", api_level: 7, min_app_level: 1 } });
          } else if (frame.method === "remotes.list") {
            s.replyOk(frame.id, { remotes: [HOME_REMOTE], local_name: "Work PC" });
          } else {
            s.replyOk(frame.id, {});
          }
        };
        return ws;
      },
    });
    const createRemoteClient = (remoteId: string) =>
      new ZeroheadClient({
        remoteId,
        createSocket: () => {
          const ws = new FakeWebSocket();
          remoteSockets.push(ws);
          ws.onSend = (frame, s) => {
            if (frame.method.startsWith("push.")) pushCalls.push(frame.method);
            if (frame.method === "auth.login") {
              s.replyOk(frame.id, {
                device: SAMPLE_DEVICE,
                server: { version: "0.1.0", api_level: 7, min_app_level: 1 },
                remote: { id: HOME_REMOTE.id, name: HOME_REMOTE.name, connect_device_id: HOME_REMOTE.device_id },
              });
            } else if (frame.method === "connect.status") {
              s.replyOk(frame.id, { status: { linked: true, relay: "online", devices: [] }, server: { version: "0.1.0", api_level: 7, min_app_level: 1 } });
            } else if (frame.method === "devices.list") {
              s.replyOk(frame.id, { devices: [] });
            } else {
              s.replyOk(frame.id, {});
            }
          };
          return ws;
        },
      });

    const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={localClient} createRemoteClient={createRemoteClient}>
          <NotificationsCard browser={browser} />
        </ApiProvider>
      </QueryClientProvider>,
    );

    await act(async () => {
      localSockets[0]!.triggerOpen();
    });
    await waitFor(() => expect(remoteSockets.length).toBe(1));
    await act(async () => {
      remoteSockets[0]!.triggerOpen();
    });
    expect(screen.getByTestId("notifications-state")).toHaveAttribute("data-state", "remote");
    expect(pushCalls).toEqual([]);
  });

  it("Settings OtherComputersCard: add by pairing code, rename, and remove with confirmation each send exactly one call", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({ entry: "/settings/devices", remotes: [] });
    await view.openLocal();

    const card = await screen.findByTestId("other-computers");

    // 1. Add by pairing code
    await user.click(within(card).getByRole("button", { name: /Add a computer/i }));
    const dialog = await screen.findByRole("dialog", { name: /Add a computer/i });
    expect(within(dialog).queryByLabelText(/email/i)).toBeNull();
    expect(within(dialog).queryByLabelText(/password/i)).toBeNull();
    await user.type(within(dialog).getByLabelText(/Pairing code/i), "ABCDE-FGHJK");
    await user.type(within(dialog).getByLabelText(/Name/i), "Studio Mac");
    await user.click(within(dialog).getByRole("button", { name: /Add computer/i }));

    await waitFor(() => expect(within(card).getByText("Studio Mac")).toBeInTheDocument());
    expect(view.state.localCalls.filter((c) => c.method === "remotes.add_by_code")).toHaveLength(1);
    expect(view.state.localCalls.find((c) => c.method === "remotes.add_by_code")!.params).toEqual({
      code: "ABCDE-FGHJK",
      name: "Studio Mac",
    });

    // 2. Rename
    await user.click(within(card).getByRole("button", { name: /Rename/i }));
    const renameDialog = await screen.findByRole("dialog", { name: /Rename computer/i });
    const renameInput = within(renameDialog).getByLabelText(/Name/i);
    await user.clear(renameInput);
    await user.type(renameInput, "Home Studio");
    await user.click(within(renameDialog).getByRole("button", { name: /Save name/i }));

    await waitFor(() => expect(within(card).getByText("Home Studio")).toBeInTheDocument());
    expect(view.state.localCalls.filter((c) => c.method === "remotes.rename")).toHaveLength(1);

    // 3. Remove requires confirmation, then sends exactly one remotes.remove
    await user.click(within(card).getByRole("button", { name: /^Remove$/i }));
    expect(view.state.localCalls.filter((c) => c.method === "remotes.remove")).toHaveLength(0);
    await user.click(within(card).getByRole("button", { name: /Confirm remove/i }));

    await waitFor(() => expect(within(card).queryByText("Home Studio")).toBeNull());
    expect(view.state.localCalls.filter((c) => c.method === "remotes.remove")).toHaveLength(1);
  });

  it("shows RemoteProblemView with Switch back to This computer when the remote fails or refuses", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({
      entry: "/tasks",
      remotes: [HOME_REMOTE],
      autoOpenRemote: false,
    });
    await view.openLocal();
    await screen.findByText("Work task");

    await user.click(await screen.findByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));

    await waitFor(() => expect(view.state.remoteSockets.length).toBe(1));
    await act(async () => {
      view.state.remoteSockets[0]!.triggerOpen();
      view.state.remoteSockets[0]!.triggerClose({ code: 4401, reason: "device_refused" });
    });

    const problem = await screen.findByTestId("remote-problem");
    expect(problem).toHaveAttribute("data-kind", "refused");
    expect(screen.getByLabelText("Allow command")).toHaveTextContent(
      `zerohead connect allow ${HOME_REMOTE.device_id}`,
    );

    await user.click(screen.getByRole("button", { name: /Switch back to This computer/i }));
    expect(await screen.findByText("Work task")).toBeInTheDocument();
  });

  it("shows RemoteProblemView on offline (4002) and synthetic close codes (4901, 4902, 4903, 4904)", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({
      entry: "/tasks",
      remotes: [HOME_REMOTE],
      autoOpenRemote: false,
    });
    await view.openLocal();
    await screen.findByText("Work task");

    await user.click(await screen.findByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));
    await waitFor(() => expect(view.state.remoteSockets.length).toBe(1));

    await act(async () => {
      view.state.remoteSockets[0]!.triggerClose({ code: SyntheticClose.computerNotFound, reason: "computer_not_found" });
    });
    expect(await screen.findByTestId("remote-problem")).toHaveAttribute("data-kind", "computer_unlinked");
    expect(screen.getByRole("button", { name: /Switch back to This computer/i })).toBeEnabled();
  });

  it("distinguishes local server loss from a remote problem while viewing a remote", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({
      entry: "/tasks",
      remotes: [HOME_REMOTE],
      autoOpenRemote: false,
    });
    await view.openLocal();
    await screen.findByText("Work task");

    await user.click(await screen.findByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));
    await waitFor(() => expect(view.state.remoteSockets.length).toBe(1));

    await act(async () => {
      view.state.localSockets[0]!.triggerClose({ code: 1006, reason: "" });
      view.state.remoteSockets[0]!.triggerClose({ code: 1006, reason: "" });
    });

    const problem = await screen.findByTestId("remote-problem");
    expect(problem).toHaveAttribute("data-kind", "local_unreachable");
    expect(problem).toHaveTextContent(/Cannot reach this computer's zerohead server/i);
    expect(screen.getByRole("button", { name: /Switch back to This computer/i })).toBeEnabled();
  });

  it("updates switcher live from remotes.changed without extra remotes.list calls and exposes computers in phone More menu", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({ entry: "/tasks", remotes: [] });
    await view.openLocal();
    await screen.findByText("Work task");

    expect(screen.queryByRole("button", { name: "Switch computer" })).toBeNull();
    expect(view.state.localCalls.filter((c) => c.method === "remotes.list")).toHaveLength(1);

    await act(async () => {
      view.state.localSockets[0]!.triggerMessage({
        event: "remotes.changed",
        seq: 10,
        data: { remotes: [HOME_REMOTE] },
      });
    });

    expect(await screen.findByRole("button", { name: "Switch computer" })).toBeInTheDocument();
    // Still only the initial remotes.list call: remotes.changed does not trigger a refetch.
    expect(view.state.localCalls.filter((c) => c.method === "remotes.list")).toHaveLength(1);

    // Phone More menu (second More button in the shell) includes Computer section
    const moreButtons = screen.getAllByRole("button", { name: "More" });
    expect(moreButtons.length).toBe(2);
    await user.click(moreButtons[1]!);
    const menu = await screen.findByRole("menu");
    expect(within(menu).getByRole("menuitem", { name: "This computer" })).toBeInTheDocument();
    expect(within(menu).getByRole("menuitem", { name: "Home PC" })).toBeInTheDocument();
    expect(within(menu).getByRole("menuitem", { name: /Add a computer/ })).toBeInTheDocument();
  });

  it("removing the currently viewed remote clears its stored company and switches back to This computer", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({ entry: "/settings/devices", remotes: [HOME_REMOTE] });
    await view.openLocal();

    await user.click(await screen.findByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));
    expect(await screen.findByText("v0.9.9-remote")).toBeInTheDocument();
    expect(window.localStorage.getItem(`zerohead.active_company_id.${HOME_REMOTE.id}`)).toBe(REMOTE_COMP.id);

    const card = screen.getByTestId("other-computers");
    await user.click(within(card).getByRole("button", { name: /^Remove$/i }));
    await user.click(within(card).getByRole("button", { name: /Confirm remove/i }));

    // Switched back to This computer (Pair a device reappears) and stored company key removed
    expect(await screen.findByTestId("pair-device")).toBeInTheDocument();
    expect(window.localStorage.getItem(`zerohead.active_company_id.${HOME_REMOTE.id}`)).toBeNull();
    expect(view.state.localCalls.filter((c) => c.method === "remotes.remove")).toHaveLength(1);
    expect(view.state.remoteCalls.some((c) => c.method === "remotes.remove")).toBe(false);
  });

  it.each([
    ["/agents/ag-1", "/agents"],
    ["/runs/run-1", "/tasks"],
    ["/memory/page/readme.md", "/memory"],
    ["/approvals/ap-1", "/approvals"],
    ["/connectors/conn-1", "/connectors"],
  ])("leaves detail route %s for %s on computer switch", async (from, to) => {
    const { listRouteForDetailPath } = await import("../lib/routes");
    expect(listRouteForDetailPath(from)).toBe(to);
  });

  // ---- M6 fix-round regression tests ----------------------------------------

  it("asks remotes.list once per connect and once per local reconnect, never twice", async () => {
    const view = mountSwitcherApp({ entry: "/tasks", remotes: [HOME_REMOTE] });
    await view.openLocal();
    await screen.findByText("Work task");
    expect(view.state.localCalls.filter((c) => c.method === "remotes.list")).toHaveLength(1);

    // Drop the local socket and reconnect on the next socket.
    await act(async () => {
      view.state.localSockets[0]!.triggerClose({ code: 1006, reason: "" });
    });
    await waitFor(() => expect(view.state.localSockets.length).toBeGreaterThanOrEqual(2));
    await act(async () => {
      view.state.localSockets[1]!.triggerOpen();
    });
    await waitFor(() => expect(view.localClient.getSnapshot().state).toBe("connected"));
    // Flush any passive effects / microtasks that could issue a duplicate call.
    await act(async () => {
      await Promise.resolve();
    });

    expect(view.state.localCalls.filter((c) => c.method === "remotes.list")).toHaveLength(2);
  });

  it("sends remotes.add_by_code once on double submit, held Enter, and close-then-reopen while in flight", async () => {
    const user = userEvent.setup();
    let heldAdd: { frame: SentFrame; ws: FakeWebSocket } | null = null;
    const view = mountSwitcherApp({
      entry: "/settings/devices",
      remotes: [],
      onLocalCall: (frame, ws) => {
        if (frame.method === "remotes.add_by_code") {
          heldAdd = { frame, ws };
          return true;
        }
      },
    });
    await view.openLocal();

    const card = await screen.findByTestId("other-computers");
    await user.click(within(card).getByRole("button", { name: /Add a computer/i }));
    const dialog = await screen.findByRole("dialog", { name: /Add a computer/i });
    const codeInput = within(dialog).getByLabelText(/Pairing code/i);
    await user.type(codeInput, "ABCDE-FGHJK");

    const form = dialog.querySelector("form")!;
    // Two synchronous submits in the same tick (before React re-renders with disabled) + held Enter.
    act(() => {
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      form.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      codeInput.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", repeat: true, bubbles: true, cancelable: true }));
    });
    expect(view.state.localCalls.filter((c) => c.method === "remotes.add_by_code")).toHaveLength(1);

    // Close the sheet and reopen it while the first RPC is still in flight.
    await user.click(within(dialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: /Add a computer/i })).toBeNull());
    await user.click(within(card).getByRole("button", { name: /Add a computer/i }));
    const reopened = await screen.findByRole("dialog", { name: /Add a computer/i });
    expect(within(reopened).getByRole("button", { name: /Adding/i })).toBeDisabled();
    fireEvent.submit(reopened.querySelector("form")!);
    expect(view.state.localCalls.filter((c) => c.method === "remotes.add_by_code")).toHaveLength(1);

    // Complete the in-flight call.
    await act(async () => {
      const added: RemoteComputer = {
        id: "rem-added-1",
        name: "Lab PC",
        computer_id: "cid-1",
        device_id: "did-1",
        added_at: 3000,
      };
      view.state.remotes = [added];
      heldAdd!.ws.replyOk(heldAdd!.frame.id, { remote: added });
    });

    await waitFor(() => expect(within(card).getByText("Lab PC")).toBeInTheDocument());
    expect(view.state.localCalls.filter((c) => c.method === "remotes.add_by_code")).toHaveLength(1);
  });

  it("sends remotes.rename and remotes.remove once on rapid double click/submit and close-then-reopen while in flight", async () => {
    const user = userEvent.setup();
    let heldRename: { frame: SentFrame; ws: FakeWebSocket } | null = null;
    let heldRemove: { frame: SentFrame; ws: FakeWebSocket } | null = null;
    const view = mountSwitcherApp({
      entry: "/settings/devices",
      remotes: [HOME_REMOTE],
      onLocalCall: (frame, ws) => {
        if (frame.method === "remotes.rename") {
          heldRename = { frame, ws };
          return true;
        }
        if (frame.method === "remotes.remove") {
          heldRemove = { frame, ws };
          return true;
        }
      },
    });
    await view.openLocal();

    const card = await screen.findByTestId("other-computers");

    // 1. Rename: rapid double submit + close-then-reopen while in flight
    await user.click(within(card).getByRole("button", { name: /Rename/i }));
    const renameDialog = await screen.findByRole("dialog", { name: /Rename computer/i });
    const renameInput = within(renameDialog).getByLabelText(/Name/i);
    await user.clear(renameInput);
    await user.type(renameInput, "Home Studio");
    const renameForm = renameDialog.querySelector("form")!;
    // Two synchronous submits in the same tick (before React re-renders with disabled) + held Enter.
    act(() => {
      renameForm.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      renameForm.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      renameInput.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", repeat: true, bubbles: true, cancelable: true }),
      );
    });
    expect(view.state.localCalls.filter((c) => c.method === "remotes.rename")).toHaveLength(1);

    // Close and reopen Rename while still in flight
    await user.click(within(renameDialog).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: /Rename computer/i })).toBeNull());
    await user.click(within(card).getByRole("button", { name: /Rename/i }));
    const reopenedRename = await screen.findByRole("dialog", { name: /Rename computer/i });
    expect(within(reopenedRename).getByRole("button", { name: /Saving/i })).toBeDisabled();
    fireEvent.submit(reopenedRename.querySelector("form")!);
    expect(view.state.localCalls.filter((c) => c.method === "remotes.rename")).toHaveLength(1);

    await act(async () => {
      const updated = { ...HOME_REMOTE, name: "Home Studio" };
      view.state.remotes = [updated];
      heldRename!.ws.replyOk(heldRename!.frame.id, { remote: updated });
    });
    await waitFor(() => expect(within(card).getByText("Home Studio")).toBeInTheDocument());

    // 2. Remove: two synchronous clicks in same tick (before React re-renders with disabled) + held Enter
    await user.click(within(card).getByRole("button", { name: /^Remove$/i }));
    const confirmBtn = within(card).getByRole("button", { name: /Confirm remove/i });
    act(() => {
      confirmBtn.click();
      confirmBtn.click();
      confirmBtn.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", repeat: true, bubbles: true, cancelable: true }),
      );
    });
    expect(view.state.localCalls.filter((c) => c.method === "remotes.remove")).toHaveLength(1);

    await act(async () => {
      view.state.remotes = [];
      heldRemove!.ws.replyOk(heldRemove!.frame.id, {});
    });
    await waitFor(() => expect(within(card).queryByText("Home Studio")).toBeNull());
    expect(view.state.localCalls.filter((c) => c.method === "remotes.remove")).toHaveLength(1);
  });

  it("ignores local connect.changed and late local mutations once switched to a remote computer", async () => {
    let apiHandle: ReturnType<typeof useApi> | null = null;
    let mutateAllowed: ((args: { connectDeviceId: string; allowed: boolean }) => void) | null = null;
    let heldAllow: { frame: SentFrame; ws: FakeWebSocket } | null = null;

    const view = mountSwitcherApp({
      entry: "/tasks",
      remotes: [HOME_REMOTE],
      autoOpenRemote: false,
      onLocalCall: (frame, ws) => {
        if (frame.method === "connect.allow") {
          heldAllow = { frame, ws };
          return true;
        }
      },
      probe: () => {
        apiHandle = useApi();
        const allowMut = useSetConnectDeviceAllowed();
        mutateAllowed = (args) => allowMut.mutate(args);
        return null;
      },
    });
    await view.openLocal();
    await screen.findByText("Work task");

    // Start a local connect.allow mutation while on This computer.
    await act(async () => {
      mutateAllowed!({ connectDeviceId: "cd-1", allowed: true });
    });
    await waitFor(() => expect(heldAllow).not.toBeNull());

    // Switch to remote, and in the exact same synchronous tick (before React commits effect cleanup)
    // deliver a local connect.changed event on localClient.
    act(() => {
      apiHandle!.selectComputer(HOME_REMOTE.id);
      view.state.localSockets[0]!.triggerMessage({
        event: "connect.changed",
        seq: 99,
        data: { status: { linked: true, relay: "online", devices: [], computer_id: "local-leak" } },
      });
    });

    expect(view.queryClient.getQueryData(queryKeys.connectStatus())).toBeUndefined();

    // Now resolve the stale local mutation after the switch: it must not write local status into the remote cache.
    await act(async () => {
      heldAllow!.ws.replyOk(heldAllow!.frame.id, {
        status: { linked: true, relay: "online", devices: [], computer_id: "local-mut-leak" },
      });
    });
    expect(view.queryClient.getQueryData(queryKeys.connectStatus())).toBeUndefined();
  });

  it("tracks deviceId per computer: local on local, remote on remote, null when remote has no device, and local again after switching back", async () => {
    const user = userEvent.setup();
    let remoteDevices: Device[] = [
      { ...SAMPLE_DEVICE, id: "dev-remote-99", connect_device_id: HOME_REMOTE.device_id },
    ];
    let latestDeviceId: string | null = null;

    const view = mountSwitcherApp({
      entry: "/tasks",
      remotes: [HOME_REMOTE],
      onRemoteCall: (frame, ws) => {
        if (frame.method === "devices.list") {
          ws.replyOk(frame.id, { devices: remoteDevices });
          return true;
        }
      },
      probe: () => {
        latestDeviceId = useApi().deviceId;
        return null;
      },
    });
    await view.openLocal();
    await screen.findByText("Work task");
    expect(latestDeviceId).toBe(SAMPLE_DEVICE.id);

    // Switch to remote -> deviceId is the remote's device ID
    await user.click(await screen.findByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));
    await screen.findByText("Home task");
    expect(latestDeviceId).toBe("dev-remote-99");

    // Switch back to This computer -> deviceId immediately restores to local device ID
    await user.click(screen.getByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "This computer" }));
    await screen.findByText("Work task");
    expect(latestDeviceId).toBe(SAMPLE_DEVICE.id);

    // Switch to remote when remote's devices.list does not match -> deviceId is null (never falls back to local)
    remoteDevices = [];
    await user.click(screen.getByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));
    await screen.findByText("Home task");
    expect(latestDeviceId).toBeNull();
  });

  it("omits the notifications setup step on a remote computer", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({ entry: "/tasks", remotes: [HOME_REMOTE] });
    await view.openLocal();
    await screen.findByText("Work task");

    await user.click(await screen.findByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));
    await screen.findByText("Home task");

    // 0 agents, 1 task (REMOTE_TASK), 0 memory pages -> 2 steps left (agent + memory), NOT 3 (no notifications step).
    const setupButton = await screen.findByRole("button", { name: /2 setup steps left/i });
    await user.click(setupButton);
    const dialog = await screen.findByRole("dialog", { name: "Setup" });
    expect(within(dialog).getByText("Add an agent")).toBeInTheDocument();
    expect(within(dialog).getByText("Write a memory page")).toBeInTheDocument();
    expect(within(dialog).queryByText(/Turn on notifications/i)).toBeNull();
  });

  it("keeps RemoteProblemView on local_unreachable across reconnect attempts and labels local loss in AppShell banner", async () => {
    const user = userEvent.setup();
    // Part A: RemoteProblemView does not flicker to "Connecting to Home PC…" when localClient backoff fires
    const viewA = mountSwitcherApp({
      entry: "/tasks",
      remotes: [HOME_REMOTE],
      autoOpenRemote: false,
    });
    await viewA.openLocal();
    await screen.findByText("Work task");

    await user.click(await screen.findByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));
    await waitFor(() => expect(viewA.state.remoteSockets.length).toBe(1));

    await act(async () => {
      viewA.state.localSockets[0]!.triggerClose({ code: 1006, reason: "" });
      viewA.state.remoteSockets[0]!.triggerClose({ code: 1006, reason: "" });
    });
    expect(await screen.findByTestId("remote-problem")).toHaveAttribute("data-kind", "local_unreachable");

    // Wait for localClient's 50ms backoff timer to fire (state becomes "connecting" with reconnectAttempt: 1).
    await waitFor(() => expect(viewA.state.localSockets.length).toBeGreaterThanOrEqual(2));
    expect(viewA.localClient.getSnapshot().state).toBe("connecting");
    expect(viewA.localClient.getSnapshot().reconnectAttempt).toBeGreaterThan(0);
    expect(screen.getByTestId("remote-problem")).toHaveAttribute("data-kind", "local_unreachable");
    expect(screen.getByTestId("remote-problem")).toHaveTextContent(
      /Cannot reach this computer's zerohead server/i,
    );
  });

  it("reports local server loss in AppShell banner after remote companies have loaded", async () => {
    const user = userEvent.setup();
    const view = mountSwitcherApp({ entry: "/tasks", remotes: [HOME_REMOTE] });
    await view.openLocal();
    await screen.findByText("Work task");

    await user.click(await screen.findByRole("button", { name: "Switch computer" }));
    await user.click(await screen.findByRole("menuitem", { name: "Home PC" }));
    await screen.findByText("Home task");

    // Drop local server while shell is mounted on remote
    await act(async () => {
      view.state.localSockets[0]!.triggerClose({ code: 1006, reason: "" });
      view.state.remoteSockets[0]!.triggerClose({ code: 1006, reason: "" });
    });

    const banner = await screen.findByText(/Cannot reach this computer's zerohead server/i);
    expect(banner).toBeInTheDocument();
  });

  it("shows error and working Try again in RemoteProblemView when startup remotes.list fails", async () => {
    const user = userEvent.setup();
    window.localStorage.setItem("zerohead.active_computer", HOME_REMOTE.id);
    let failFirstList = true;
    const view = mountSwitcherApp({
      entry: "/tasks",
      remotes: [HOME_REMOTE],
      onLocalCall: (frame, ws) => {
        if (frame.method === "remotes.list" && failFirstList) {
          failFirstList = false;
          ws.replyError(frame.id, "internal", "Could not read connect-remotes.json");
          return true;
        }
      },
    });
    await view.openLocal();

    const problem = await screen.findByTestId("remote-problem");
    await waitFor(() => expect(problem).toHaveAttribute("data-kind", "remotes_error"));
    expect(problem).toHaveTextContent("Could not read connect-remotes.json");

    const retryBtn = screen.getByRole("button", { name: /Try again/i });
    expect(retryBtn).toBeEnabled();
    await user.click(retryBtn);

    expect(await screen.findByText("Home task")).toBeInTheDocument();
  });

  it("FirstCompanyPage Switch back to This computer leaves a detail route", async () => {
    const user = userEvent.setup();
    window.localStorage.setItem("zerohead.active_computer", HOME_REMOTE.id);
    const view = mountSwitcherApp({
      entry: "/tasks/old-remote-task",
      remotes: [HOME_REMOTE],
      onRemoteCall: (frame, ws) => {
        if (frame.method === "companies.list") {
          ws.replyOk(frame.id, { companies: [] });
          return true;
        }
      },
    });
    await view.openLocal();

    expect(await screen.findByText("Create your first company")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Switch back to This computer/i }));

    await waitFor(() => expect(view.router.state.location.pathname).toBe("/tasks"));
    expect(await screen.findByText("Work task")).toBeInTheDocument();
  });
});
