import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { ApiProvider } from "../api/provider";
import type { Agent, Project, Task, TaskComment } from "../api/types";
import { ZeroheadClient } from "../api/ws";
import { FakeWebSocket, SAMPLE_DEVICE, type SentFrame } from "../test/fakeSocket";
import { TaskDetailPage } from "./TaskDetailPage";

const ADA: Agent = {
  id: "agent-1",
  name: "Ada",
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

const PROJECT: Project = {
  id: "proj-1",
  name: "Core",
  path: "/tmp/core",
  environment: "local",
  created_at: 1,
  updated_at: 1,
};

const TASK_1: Task = {
  id: "task-1",
  number: 1,
  title: "Original title",
  description: "Original description",
  status: "todo",
  kind: "work",
  priority: "medium",
  project_id: "proj-1",
  assignee_agent_id: "agent-1",
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  status_version: 0,
  blocked_by: [],
  created_at: 1000,
  updated_at: 1000,
};

describe("TaskDetailPage", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  function renderTaskDetail(
    taskId: string,
    onFrame: (frame: SentFrame, ws: FakeWebSocket) => void,
  ) {
    window.localStorage.setItem("zerohead.device_token", "tok-1");
    window.localStorage.setItem("zerohead.active_company_id", "comp-1");

    const sockets: FakeWebSocket[] = [];
    const client = new ZeroheadClient({
      createSocket: () => {
        const ws = new FakeWebSocket();
        ws.onSend = onFrame;
        sockets.push(ws);
        return ws;
      },
    });
    const queryClient = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: 30_000 } },
    });

    render(
      <QueryClientProvider client={queryClient}>
        <ApiProvider client={client}>
          <MemoryRouter initialEntries={[`/tasks/${taskId}`]}>
            <Routes>
              <Route path="/tasks/:taskId" element={<TaskDetailPage />} />
              <Route path="/tasks" element={<div>Tasks list</div>} />
            </Routes>
          </MemoryRouter>
        </ApiProvider>
      </QueryClientProvider>,
    );

    return { sockets, client, queryClient };
  }

  it("keeps unsaved title/description when save fails and shows error (I3 regression)", async () => {
    const user = userEvent.setup();
    const { sockets } = renderTaskDetail("task-1", (frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
          ws.replyOk(frame.id, {});
          break;
        case "tasks.get":
          ws.replyOk(frame.id, { task: TASK_1 });
          break;
        case "tasks.list":
          ws.replyOk(frame.id, { tasks: [TASK_1] });
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [ADA] });
          break;
        case "projects.list":
          ws.replyOk(frame.id, { projects: [PROJECT] });
          break;
        case "tasks.comments":
          ws.replyOk(frame.id, { comments: [] });
          break;
        case "runs.list":
          ws.replyOk(frame.id, { runs: [] });
          break;
        case "tasks.update":
          ws.replyError(frame.id, "invalid", "title contains forbidden characters");
          break;
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    const titleInput = await screen.findByLabelText("Title");
    const descInput = screen.getByLabelText("Description");
    expect(titleInput).toHaveValue("Original title");

    await user.clear(titleInput);
    await user.type(titleInput, "Draft title that must stay");
    await user.clear(descInput);
    await user.type(descInput, "Draft body that must stay");

    await user.click(screen.getByRole("button", { name: "Save changes" }));

    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent(
        "title contains forbidden characters",
      );
    });

    // User text MUST NOT be overwritten by server copy on failure
    expect(titleInput).toHaveValue("Draft title that must stay");
    expect(descInput).toHaveValue("Draft body that must stay");
    // Save button remains visible so the user can fix and retry
    expect(screen.getByRole("button", { name: "Save changes" })).toBeInTheDocument();
  });

  it("clears assignee and project with null, posts comments through the hook, and handles Run-now feedback/errors (I7 & M2)", async () => {
    const user = userEvent.setup();
    const updates: Array<Record<string, unknown> | undefined> = [];
    const comments: TaskComment[] = [];
    let currentTask: Task = { ...TASK_1 };
    let failRunNow = true;

    const { sockets } = renderTaskDetail("task-1", (frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
          ws.replyOk(frame.id, {});
          break;
        case "tasks.get":
          ws.replyOk(frame.id, { task: currentTask });
          break;
        case "tasks.list":
          ws.replyOk(frame.id, { tasks: [currentTask] });
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [ADA] });
          break;
        case "projects.list":
          ws.replyOk(frame.id, { projects: [PROJECT] });
          break;
        case "tasks.comments":
          ws.replyOk(frame.id, { comments });
          break;
        case "runs.list":
          ws.replyOk(frame.id, { runs: [] });
          break;
        case "tasks.update": {
          updates.push(frame.params);
          currentTask = {
            ...currentTask,
            ...(frame.params?.assignee_agent_id !== undefined
              ? { assignee_agent_id: frame.params.assignee_agent_id as string | null }
              : {}),
            ...(frame.params?.project_id !== undefined
              ? { project_id: frame.params.project_id as string | null }
              : {}),
          };
          ws.replyOk(frame.id, { task: currentTask });
          break;
        }
        case "tasks.comment": {
          const comment: TaskComment = {
            id: "c-new",
            task_id: "task-1",
            author: "user",
            body: String(frame.params?.body ?? ""),
            created_at: Date.now(),
          };
          comments.push(comment);
          ws.replyOk(frame.id, { comment });
          break;
        }
        case "agents.run_now":
          if (failRunNow) {
            ws.replyError(frame.id, "budget_exceeded", "monthly cap reached");
          } else {
            ws.replyOk(frame.id, {});
          }
          break;
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    await screen.findByLabelText("Title");

    // Run-now surfaces error instead of swallowing rejection (M2)
    await user.click(screen.getByRole("button", { name: "Run Ada on this task" }));
    await waitFor(() => {
      expect(screen.getByRole("alert")).toHaveTextContent(/Budget limit reached/i);
    });

    // Run-now shows confirmation notice on success (M2)
    failRunNow = false;
    await user.click(screen.getByRole("button", { name: "Run Ada on this task" }));
    await waitFor(() => {
      expect(screen.getByRole("status")).toHaveTextContent("Wakeup queued for Ada.");
    });

    // Post a comment through the real useAddTaskComment hook (I7)
    const commentBox = screen.getByLabelText("Write to Ada about this task");
    await user.type(commentBox, "Please verify edge cases.");
    await user.click(screen.getByRole("button", { name: "Send to Ada" }));
    await waitFor(() => {
      // It is said in "What happened" (and listed under Details).
      expect(
        within(screen.getByRole("region", { name: "What happened" })).getByText(
          "Please verify edge cases.",
        ),
      ).toBeInTheDocument();
    });

    // Clear assignee and project -> must send explicit null (I7)
    await user.selectOptions(screen.getByLabelText("Assignee"), "");
    await user.selectOptions(screen.getByLabelText("Project"), "");

    await waitFor(() => {
      expect(updates).toContainEqual(
        expect.objectContaining({ assignee_agent_id: null }),
      );
      expect(updates).toContainEqual(
        expect.objectContaining({ project_id: null }),
      );
    });
  });

  it("renders a clear error state for a 404 task (I7)", async () => {
    const { sockets } = renderTaskDetail("does-not-exist", (frame, ws) => {
      if (frame.method === "auth.login") {
        ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
      } else if (frame.method === "events.subscribe") {
        ws.replyOk(frame.id, {});
      } else if (frame.method === "tasks.get") {
        ws.replyError(frame.id, "not_found", "task does-not-exist not found");
      } else if (frame.method === "tasks.list") {
        ws.replyOk(frame.id, { tasks: [] });
      } else if (frame.method === "agents.list") {
        ws.replyOk(frame.id, { agents: [] });
      } else if (frame.method === "projects.list") {
        ws.replyOk(frame.id, { projects: [] });
      } else if (frame.method === "tasks.comments") {
        ws.replyError(frame.id, "not_found", "task not found");
      } else if (frame.method === "runs.list") {
        ws.replyOk(frame.id, { runs: [] });
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    await waitFor(() => {
      expect(screen.getByText("Could not load task")).toBeInTheDocument();
      expect(screen.getByText("task does-not-exist not found")).toBeInTheDocument();
    });
  });

  it("shows a Handoff link when handoffs/task-<number>.md exists", async () => {
    const { sockets } = renderTaskDetail("task-1", (frame, ws) => {
      switch (frame.method) {
        case "auth.login":
          ws.replyOk(frame.id, { device: SAMPLE_DEVICE });
          break;
        case "events.subscribe":
          ws.replyOk(frame.id, {});
          break;
        case "tasks.get":
          ws.replyOk(frame.id, { task: TASK_1 });
          break;
        case "tasks.list":
          ws.replyOk(frame.id, { tasks: [TASK_1] });
          break;
        case "agents.list":
          ws.replyOk(frame.id, { agents: [ADA] });
          break;
        case "projects.list":
          ws.replyOk(frame.id, { projects: [PROJECT] });
          break;
        case "tasks.comments":
          ws.replyOk(frame.id, { comments: [] });
          break;
        case "runs.list":
          ws.replyOk(frame.id, { runs: [] });
          break;
        case "memory.list":
          ws.replyOk(frame.id, {
            pages: [{ path: "handoffs/task-1.md", title: "Handoff: Task #1" }],
          });
          break;
      }
    });

    await act(async () => {
      sockets[0]!.triggerOpen();
    });

    const handoffLink = await screen.findByRole("link", { name: "Handoff" });
    expect(handoffLink).toHaveAttribute(
      "href",
      "/memory/page/handoffs/task-1.md",
    );
  });
});
