import { useState } from "react";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import type { Agent, Task, TasksCreateParams } from "../api/types";
import { ADA } from "../test/harness";
import { TaskDockComposer, type TaskDockComposerProps } from "./TaskDockComposer";

const BO: Agent = { ...ADA, id: "agent-2", name: "Bo", title: "Designer" };

function makeTask(overrides: Partial<Task> = {}): Task {
  return {
    id: "task-99",
    number: 99,
    title: "Fix the login redirect",
    description: "",
    status: "todo",
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: ADA.id,
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    blocked_by: [],
    status_version: 1,
    created_at: 1,
    updated_at: 1,
    ...overrides,
  };
}

function Harness(
  props: Partial<TaskDockComposerProps> & {
    onCreateTask?: (params: TasksCreateParams) => Promise<Task>;
  },
) {
  const [draft, setDraft] = useState(props.draft ?? "");
  const [isPending, setIsPending] = useState(false);

  return (
    <MemoryRouter>
      <TaskDockComposer
        companyId="company-1"
        inputId="test-new-task"
        label="New task"
        placeholder="Write a task for your company"
        draft={draft}
        onDraftChange={setDraft}
        isPending={props.isPending ?? isPending}
        onOpenDetails={props.onOpenDetails ?? vi.fn()}
        onCreateTask={
          props.onCreateTask
            ? async (params) => {
                setIsPending(true);
                try {
                  return await props.onCreateTask!(params);
                } finally {
                  setIsPending(false);
                }
              }
            : async (params) => makeTask({ title: params.title, assignee_agent_id: params.assignee_agent_id ?? null })
        }
        {...(props.fixedAssignee ? { fixedAssignee: props.fixedAssignee } : {})}
        {...(props.agents ? { agents: props.agents } : {})}
        {...(props.teams ? { teams: props.teams } : {})}
        {...(props.preferredAssignee !== undefined ? { preferredAssignee: props.preferredAssignee } : {})}
      />
    </MemoryRouter>
  );
}

describe("TaskDockComposer", () => {
  it("dispatches immediately on Enter and Send click, clears draft, shows status link, and clears notice on edit", async () => {
    const user = userEvent.setup();
    const onCreateTask = vi.fn(async (params: TasksCreateParams) =>
      makeTask({ id: "task-42", number: 42, title: params.title, assignee_agent_id: ADA.id }),
    );
    render(<Harness fixedAssignee={{ agentId: ADA.id, name: ADA.name }} onCreateTask={onCreateTask} />);

    const input = screen.getByLabelText("New task");
    await user.type(input, "  Fix the login redirect  {Enter}");

    await waitFor(() => expect(onCreateTask).toHaveBeenCalledTimes(1));
    expect(onCreateTask).toHaveBeenCalledWith({
      company_id: "company-1",
      title: "Fix the login redirect",
      description: "",
      status: "todo",
      priority: "medium",
      kind: "work",
      assignee_agent_id: ADA.id,
    });
    expect(input).toHaveValue("");
    const status = await screen.findByRole("status");
    expect(status).toHaveTextContent("Task #42 given to Ada.");
    expect(screen.getByRole("link", { name: "Open" })).toHaveAttribute("href", "/tasks/task-42");

    // Typing again clears the status notice.
    await user.type(input, "Second task");
    expect(screen.queryByRole("status")).toBeNull();

    // Send button click also dispatches directly.
    await user.click(screen.getByRole("button", { name: "Send task to Ada" }));
    await waitFor(() => expect(onCreateTask).toHaveBeenCalledTimes(2));
    expect(onCreateTask).toHaveBeenLastCalledWith(expect.objectContaining({ title: "Second task" }));
  });

  it("does nothing when submitting empty or whitespace-only input", async () => {
    const user = userEvent.setup();
    const onCreateTask = vi.fn(async () => makeTask());
    render(<Harness onCreateTask={onCreateTask} />);

    const input = screen.getByLabelText("New task");
    await user.type(input, "   {Enter}");
    await user.click(screen.getByRole("button", { name: "Send task" }));

    expect(onCreateTask).not.toHaveBeenCalled();
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("ignores a second submit while a creation request is already pending", async () => {
    const user = userEvent.setup();
    let resolveCreate!: (task: Task) => void;
    const onCreateTask = vi.fn(
      () =>
        new Promise<Task>((resolve) => {
          resolveCreate = resolve;
        }),
    );

    render(<Harness fixedAssignee={{ agentId: ADA.id, name: ADA.name }} onCreateTask={onCreateTask} />);

    const input = screen.getByLabelText("New task");
    await user.type(input, "Ship release{Enter}");
    expect(onCreateTask).toHaveBeenCalledTimes(1);
    expect(input).toHaveAttribute("aria-busy", "true");
    expect(screen.getByRole("button", { name: "Send task to Ada" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Add details" })).toBeDisabled();

    // Pressing Enter again while pending must not trigger a second call.
    await user.type(input, "{Enter}");
    expect(onCreateTask).toHaveBeenCalledTimes(1);

    resolveCreate(makeTask({ id: "task-7", number: 7, title: "Ship release" }));
    await waitFor(() => expect(input).toHaveValue(""));
    expect(screen.getByRole("status")).toHaveTextContent("Task #7 given to Ada.");
  });

  it("preserves draft and shows an alert when tasks.create fails", async () => {
    const user = userEvent.setup();
    const onCreateTask = vi.fn(async () => {
      throw new Error("Server unavailable");
    });

    render(<Harness fixedAssignee={{ agentId: ADA.id, name: ADA.name }} onCreateTask={onCreateTask} />);

    const input = screen.getByLabelText("New task");
    await user.type(input, "Keep my text{Enter}");

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Server unavailable");
    expect(input).toHaveValue("Keep my text");
  });

  it("opens Add details with trimmed draft (including when empty) and creates nothing by itself", async () => {
    const user = userEvent.setup();
    const onCreateTask = vi.fn(async () => makeTask());
    const onOpenDetails = vi.fn();

    render(<Harness agents={[ADA]} onCreateTask={onCreateTask} onOpenDetails={onOpenDetails} />);

    await user.click(screen.getByRole("button", { name: "Add details" }));
    expect(onOpenDetails).toHaveBeenLastCalledWith({ title: "", assigneeId: ADA.id });

    await user.type(screen.getByLabelText("New task"), "  Write changelog  ");
    await user.click(screen.getByRole("button", { name: "Add details" }));
    expect(onOpenDetails).toHaveBeenLastCalledWith({ title: "Write changelog", assigneeId: ADA.id });
    expect(onCreateTask).not.toHaveBeenCalled();
  });

  it("defaults to Unassigned when 2+ active agents exist unless changed via Assign task to", async () => {
    const user = userEvent.setup();
    const onCreateTask = vi.fn(async (params: TasksCreateParams) =>
      makeTask({ number: 12, title: params.title, assignee_agent_id: params.assignee_agent_id ?? null }),
    );

    render(<Harness agents={[ADA, BO]} onCreateTask={onCreateTask} />);

    const selector = screen.getByLabelText("Assign task to");
    expect(selector).toHaveValue("");

    await user.type(screen.getByLabelText("New task"), "Unassigned task{Enter}");
    await waitFor(() => expect(onCreateTask).toHaveBeenCalledTimes(1));
    expect(onCreateTask.mock.calls[0]![0]).not.toHaveProperty("assignee_agent_id");
    expect(await screen.findByRole("status")).toHaveTextContent("Task #12 created (unassigned).");

    await user.selectOptions(selector, BO.id);
    await user.type(screen.getByLabelText("New task"), "For Bo{Enter}");
    await waitFor(() => expect(onCreateTask).toHaveBeenCalledTimes(2));
    expect(onCreateTask.mock.calls[1]![0]).toMatchObject({ assignee_agent_id: BO.id });
    expect(await screen.findByRole("status")).toHaveTextContent("Task #12 given to Bo.");
  });
});
