import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiProvider } from "./api/provider";
import type { Activity, Agent, Company, Project, Run, Task } from "./api/types";
import { ZeroheadClient } from "./api/ws";
import { appRoutes } from "./App";
import { FakeWebSocket, SAMPLE_DEVICE, type SentFrame } from "./test/fakeSocket";

const COMP_A: Company = { id: "comp-a", name: "Alpha", created_at: 1, updated_at: 1 };
const COMP_B: Company = { id: "comp-b", name: "Beta", created_at: 2, updated_at: 2 };

const TASK_A: Task = {
  id: "task-a1",
  number: 1,
  title: "Alpha task",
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

const TASK_B: Task = {
  ...TASK_A,
  id: "task-b1",
  title: "Beta task",
};

/** Opens a screen from the shell: the four main ones are links, the rest sit under More. */
async function go(user: ReturnType<typeof userEvent.setup>, name: string) {
  if (["Home", "Tasks", "Team", "Memory"].includes(name)) {
    await user.click(screen.getAllByRole("link", { name: new RegExp(`^${name}`) })[0]!);
    return;
  }
  await user.click(screen.getAllByRole("button", { name: "More" })[0]!);
  await user.click(await screen.findByRole("menuitem", { name }));
}

describe("App resilience: reconnects, company switch, resume, and revocation", () => {
  afterEach(() => {
    vi.useRealTimers();
    window.localStorage.clear();
  });

  function mountApp(
    initialEntry: string,
    handler: (frame: SentFrame, ws: FakeWebSocket) => void,
    clientOverrides: Partial<ConstructorParameters<typeof ZeroheadClient>[0]> = {},
  ) {
    window.localStorage.setItem("zerohead.device_token", "tok-live");
    window.localStorage.setItem("zerohead.active_company_id", COMP_A.id);

    const sockets: FakeWebSocket[] = [];
    const client = new ZeroheadClient({
      baseReconnectMs: 50,
      maxReconnectMs: 200,
      jitterRatio: 0,
      createSocket: () => {
        const ws = new FakeWebSocket();
        ws.onSend = handler;
        sockets.push(ws);
        return ws;
      },
      ...clientOverrides,
    });
    const queryClient = new QueryClient({
      defaultOptions: {
        queries: { staleTime: 30_000, retry: false, refetchOnWindowFocus: false },
      },
    });

    const router = createMemoryRouter(appRoutes, {
      initialEntries: [initialEntry],
    });

    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <RouterProvider router={router} />
        </ApiProvider>
      </QueryClientProvider>,
    );

    return { sockets, client, queryClient, router };
  }

  function defaultHandler(
    extra?: (frame: SentFrame, ws: FakeWebSocket) => boolean | void,
  ) {
    return (frame: SentFrame, ws: FakeWebSocket) => {
      if (extra?.(frame, ws)) return;
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "companies.list":
          ws.replyOk(frame.id, { companies: [COMP_A, COMP_B] });
          break;
        case "events.subscribe":
        case "events.unsubscribe":
          ws.replyOk(frame.id, {});
          break;
        case "tasks.list": {
          const cid = frame.params?.company_id;
          ws.replyOk(frame.id, { tasks: cid === COMP_B.id ? [TASK_B] : [TASK_A] });
          break;
        }
        case "tasks.get":
          ws.replyOk(frame.id, { task: TASK_A });
          break;
        case "tasks.comments":
          ws.replyOk(frame.id, { comments: [] });
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [] });
          break;
        case "projects.list":
          ws.replyOk(frame.id, { projects: [] });
          break;
        case "runs.list":
          ws.replyOk(frame.id, { runs: [] });
          break;
        case "devices.list":
          ws.replyOk(frame.id, { devices: [SAMPLE_DEVICE] });
          break;
      }
    };
  }

  it.each([
    [53, "/skills", "Create your first company"],
    [53, "/skills/skills%2Fexample.md", "Create your first company"],
    [54, "/skills", "Skills"],
  ] as const)("gates zero-company skills at level %i on %s", async (level, path, title) => {
    const { sockets } = mountApp(
      path,
      defaultHandler((frame, ws) => {
        switch (frame.method) {
          case "auth.login":
            ws.replyOk(frame.id, {
              device: SAMPLE_DEVICE,
              server: { version: "0.1.0", api_level: level, min_app_level: 1 },
            });
            return true;
          case "companies.list":
            ws.replyOk(frame.id, { companies: [] });
            return true;
          case "personal_skills.list":
            ws.replyOk(frame.id, { skills: [] });
            return true;
        }
      }),
    );
    await act(async () => sockets[0]!.triggerOpen());
    expect(await screen.findByRole("heading", { name: title })).toBeVisible();
    expect(sockets[0]!.sent.some((f) => f.method === "personal_skills.list")).toBe(level >= 54);
  });

  it("keeps the app shell and unsaved comment draft mounted across a reconnect cycle (I2 regression)", async () => {
    const user = userEvent.setup();
    const { sockets } = mountApp("/tasks/task-a1", defaultHandler());

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    const commentBox = await screen.findByLabelText("Write a comment on this task");
    await user.type(commentBox, "Half-written comment draft");
    expect(commentBox).toHaveValue("Half-written comment draft");

    // Drop the socket -> enters reconnecting -> connecting -> authenticating -> connected
    await act(async () => {
      sockets[0]!.triggerClose();
    });

    expect(screen.getByText(/Connection lost\. Reconnecting/i)).toBeInTheDocument();
    // Comment box MUST STILL BE MOUNTED with the user's draft text!
    expect(screen.getByLabelText("Write a comment on this task")).toHaveValue(
      "Half-written comment draft",
    );

    // Wait for reconnect timer to open a second socket (state = "connecting")
    await waitFor(() => {
      expect(sockets.length).toBeGreaterThanOrEqual(2);
    });
    expect(screen.getByText(/Reconnecting to zerohead/i)).toBeInTheDocument();
    expect(screen.getByLabelText("Write a comment on this task")).toHaveValue(
      "Half-written comment draft",
    );

    // Complete reconnect
    await act(async () => {
      sockets[1]!.triggerOpen();
    });

    await waitFor(() => {
      expect(screen.queryByText(/Reconnecting/i)).not.toBeInTheDocument();
    });
    expect(screen.getByLabelText("Write a comment on this task")).toHaveValue(
      "Half-written comment draft",
    );
  });

  it("invalidates and refetches company data when switching A -> B -> A within staleTime and leaves detail route (I4 & M9 regression)", async () => {
    const user = userEvent.setup();
    let alphaTaskListCount = 0;

    const { sockets } = mountApp(
      "/tasks/task-a1",
      defaultHandler((frame, ws) => {
        if (frame.method === "tasks.list" && frame.params?.company_id === COMP_A.id) {
          alphaTaskListCount += 1;
          const title =
            alphaTaskListCount >= 2 ? "Alpha task updated while away" : TASK_A.title;
          ws.replyOk(frame.id, { tasks: [{ ...TASK_A, title }] });
          return true;
        }
        return false;
      }),
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    await screen.findByDisplayValue("Alpha task");
    const countAfterFirstLoad = alphaTaskListCount;

    // Switch Alpha -> Beta from the company switcher (desktop or mobile button)
    const switchers = screen.getAllByRole("button", { name: "Switch company" });
    await user.click(switchers[0]!);
    await user.click(await screen.findByRole("menuitem", { name: "Beta" }));

    // Should leave the Alpha detail page and show Beta's tasks list (M9)
    await waitFor(() => {
      expect(screen.getByText("Beta task")).toBeInTheDocument();
    });

    // Switch Beta -> Alpha within staleTime (30s): MUST refetch Alpha tasks (I4)
    const switchers2 = screen.getAllByRole("button", { name: "Switch company" });
    await user.click(switchers2[0]!);
    await user.click(await screen.findByRole("menuitem", { name: "Alpha" }));

    await waitFor(() => {
      expect(alphaTaskListCount).toBeGreaterThan(countAfterFirstLoad);
      expect(screen.getByText("Alpha task updated while away")).toBeInTheDocument();
    });
  });

  it("probes socket liveness on visibilitychange and reconnects when dead (I5 regression)", async () => {
    let dropDevicesList = false;
    const { sockets, client } = mountApp(
      "/tasks",
      defaultHandler((frame) => {
        if (frame.method === "devices.list" && dropDevicesList) {
          // Simulate a half-open dead mobile socket that never answers
          return true;
        }
        return false;
      }),
      { livenessTimeoutMs: 60 },
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });
    await screen.findByText("Alpha task");
    expect(client.getSnapshot().state).toBe("connected");

    dropDevicesList = true;
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "visible",
    });
    document.dispatchEvent(new Event("visibilitychange"));

    // After livenessTimeoutMs, dead socket must be closed and replaced, never staying "connected"
    await waitFor(() => {
      expect(sockets[0]!.closed).toBe(true);
      expect(sockets.length).toBeGreaterThanOrEqual(2);
      expect(client.getSnapshot().state).toBe("connecting");
    });
    expect(screen.getByText(/Reconnecting to zerohead/i)).toBeInTheDocument();
  });

  it("creates a task through TasksPage and useCreateTask hook (I7)", async () => {
    const user = userEvent.setup();
    const created: Array<Record<string, unknown> | undefined> = [];
    const tasks: Task[] = [TASK_A];

    const { sockets } = mountApp(
      "/tasks",
      defaultHandler((frame, ws) => {
        if (frame.method === "tasks.list") {
          ws.replyOk(frame.id, { tasks: [...tasks] });
          return true;
        }
        if (frame.method === "tasks.create") {
          created.push(frame.params);
          const next: Task = {
            ...TASK_A,
            id: "task-created",
            number: 2,
            title: String(frame.params?.title ?? ""),
          };
          tasks.push(next);
          ws.replyOk(frame.id, { task: next });
          return true;
        }
        return false;
      }),
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });
    await screen.findByText("Alpha task");

    // The box at the bottom dispatches directly via useCreateTask.
    await user.type(screen.getByLabelText("New task"), "Wired via hook{Enter}");

    await waitFor(() => {
      expect(created).toContainEqual(
        expect.objectContaining({ company_id: COMP_A.id, title: "Wired via hook" }),
      );
      expect(screen.getByText("Wired via hook")).toBeInTheDocument();
    });
  });

  it("clears credentials and displays revoked state on PairPage when device is revoked (I7)", async () => {
    const { sockets } = mountApp(
      "/tasks",
      defaultHandler((frame, ws) => {
        if (frame.method === "auth.login") {
          ws.replyError(frame.id, "unauthenticated", "device token revoked");
          return true;
        }
        return false;
      }),
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    await waitFor(() => {
      expect(screen.getByText("This device was revoked")).toBeInTheDocument();
    });
    expect(window.localStorage.getItem("zerohead.device_token")).toBeNull();
  });

  it("never shows the previous company's data on any list screen after switching companies while disconnected (N1 regression)", async () => {
    const user = userEvent.setup();
    const COMP_C: Company = { id: "comp-c", name: "Gamma", created_at: 3, updated_at: 3 };

    const AGENT_A: Agent = {
      id: "agent-a1",
      name: "Alpha Agent",
      title: "Engineer",
      reports_to: null,
      adapter: "claude_code",
      adapter_config: {},
      status: "active",
      trust: "trusted",
      heartbeat_interval_s: null,
      instructions: "",
      created_at: 1,
      updated_at: 1,
    };
    const PROJECT_A: Project = {
      id: "proj-a1",
      name: "Alpha Repo",
      path: "/tmp/alpha",
      environment: "local",
      created_at: 1,
      updated_at: 1,
    };
    const RUN_A: Run = {
      id: "run-a1",
      agent_id: "agent-a1",
      task_id: "task-a1",
      status: "succeeded",
      started_at: 1000,
      finished_at: 2000,
      exit_code: 0,
      error: null,
      session_id: null,
      result_text: "Alpha run output",
      input_tokens: 10,
      output_tokens: 5,
      cost_e7: null,
      created_at: 1000,
      updated_at: 2000,
    };
    const ACTIVITY_A: Activity = {
      id: "act-a1",
      actor: "user",
      action: "alpha.audit.event",
      entity_type: "task",
      entity_id: "task-a1",
      details: null,
      created_at: 2000,
    };
    const TASK_C: Task = {
      ...TASK_A,
      id: "task-c1",
      title: "Gamma cached task",
    };
    const ACTIVITY_C: Activity = {
      id: "act-c1",
      actor: "user",
      action: "gamma.cached.event",
      entity_type: "task",
      entity_id: "task-c1",
      details: null,
      created_at: 3000,
    };

    const { sockets, router } = mountApp(
      "/tasks",
      defaultHandler((frame, ws) => {
        switch (frame.method) {
          case "companies.list":
            ws.replyOk(frame.id, { companies: [COMP_A, COMP_B, COMP_C] });
            return true;
          case "tasks.list": {
            const cid = frame.params?.company_id;
            ws.replyOk(frame.id, {
              tasks: cid === COMP_A.id ? [TASK_A] : cid === COMP_C.id ? [TASK_C] : [TASK_B],
            });
            return true;
          }
          case "agents.list": {
            const cid = frame.params?.company_id;
            ws.replyOk(frame.id, { agents: cid === COMP_A.id ? [AGENT_A] : [] });
            return true;
          }
          case "projects.list": {
            const cid = frame.params?.company_id;
            ws.replyOk(frame.id, { projects: cid === COMP_A.id ? [PROJECT_A] : [] });
            return true;
          }
          case "runs.list": {
            const cid = frame.params?.company_id;
            ws.replyOk(frame.id, { runs: cid === COMP_A.id ? [RUN_A] : [] });
            return true;
          }
          case "activity.list": {
            const cid = frame.params?.company_id;
            ws.replyOk(frame.id, {
              activity:
                cid === COMP_A.id
                  ? [ACTIVITY_A]
                  : cid === COMP_C.id
                    ? [ACTIVITY_C]
                    : [],
            });
            return true;
          }
          default:
            return false;
        }
      }),
      { baseReconnectMs: 60_000, maxReconnectMs: 60_000 },
    );

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    // Load all 5 list screens for Alpha (Company A) while connected
    expect(await screen.findByText("Alpha task")).toBeInTheDocument();

    await go(user, "Team");
    expect(await within(screen.getByRole("main")).findByText("Alpha Agent")).toBeInTheDocument();

    // Runs is not in the menus; its list is still reached by its address.
    await act(() => router.navigate("/runs"));
    expect(await screen.findByText("Alpha run output")).toBeInTheDocument();

    await go(user, "Projects");
    expect(await screen.findByText("Alpha Repo")).toBeInTheDocument();

    await go(user, "Activity");
    expect(await screen.findByText("alpha.audit.event")).toBeInTheDocument();

    // Also pre-load Gamma (Company C) on Activity & Tasks, then return to Alpha on Activity
    await user.click(screen.getAllByRole("button", { name: "Switch company" })[0]!);
    await user.click(await screen.findByRole("menuitem", { name: "Gamma" }));
    expect(await screen.findByText("gamma.cached.event")).toBeInTheDocument();
    await go(user, "Tasks");
    expect(await screen.findByText("Gamma cached task")).toBeInTheDocument();

    await user.click(screen.getAllByRole("button", { name: "Switch company" })[0]!);
    await user.click(await screen.findByRole("menuitem", { name: "Alpha" }));
    await go(user, "Activity");
    expect(await screen.findByText("alpha.audit.event")).toBeInTheDocument();

    // Disconnect socket (no reconnect will fire within this test)
    await act(async () => {
      sockets[0]!.triggerClose();
    });
    expect(screen.getByText(/Cached data may be out of date/i)).toBeInTheDocument();

    // Switch Alpha -> Beta (unloaded) while disconnected
    await user.click(screen.getAllByRole("button", { name: "Switch company" })[0]!);
    await user.click(await screen.findByRole("menuitem", { name: "Beta" }));

    // 1. Activity screen: MUST NOT show Alpha's activity; shows offline state
    expect(screen.queryByText("alpha.audit.event")).not.toBeInTheDocument();
    expect(screen.getByText(/Offline — cannot load activity/i)).toBeInTheDocument();

    // 2. Tasks screen: MUST NOT show Alpha's task; shows offline state
    await go(user, "Tasks");
    expect(await screen.findByText(/Offline — cannot load tasks/i)).toBeInTheDocument();
    expect(screen.queryByText("Alpha task")).not.toBeInTheDocument();

    // 3. Agents screen: MUST NOT show Alpha's agent; shows offline state
    await go(user, "Team");
    expect(await screen.findByText(/Offline — cannot load agents/i)).toBeInTheDocument();
    expect(screen.queryByText("Alpha Agent")).not.toBeInTheDocument();

    // 4. Runs screen: MUST NOT show Alpha's run; shows offline state
    await act(() => router.navigate("/runs"));
    expect(await screen.findByText(/Offline — cannot load runs/i)).toBeInTheDocument();
    expect(screen.queryByText("Alpha run output")).not.toBeInTheDocument();

    // 5. Projects screen: MUST NOT show Alpha's project; shows offline state
    await go(user, "Projects");
    expect(await screen.findByText(/Offline — cannot load projects/i)).toBeInTheDocument();
    expect(screen.queryByText("Alpha Repo")).not.toBeInTheDocument();

    // Now switch Beta -> Gamma (cached) while still disconnected:
    // Gamma's cached data MUST be shown (nothing from Alpha) with the out-of-date banner
    await go(user, "Activity");
    await user.click(screen.getAllByRole("button", { name: "Switch company" })[0]!);
    await user.click(await screen.findByRole("menuitem", { name: "Gamma" }));
    expect(await screen.findByText("gamma.cached.event")).toBeInTheDocument();
    expect(screen.queryByText("alpha.audit.event")).not.toBeInTheDocument();
    expect(screen.getByText(/Cached data may be out of date/i)).toBeInTheDocument();

    await go(user, "Tasks");
    expect(await screen.findByText("Gamma cached task")).toBeInTheDocument();
    expect(screen.queryByText("Alpha task")).not.toBeInTheDocument();
  });
});
