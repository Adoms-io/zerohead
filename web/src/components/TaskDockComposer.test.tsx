import { useState } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import type { Agent, Project, Task, TasksCreateParams, Team } from "../api/types";
import { ADA } from "../test/harness";
import { TaskDockComposer, type TaskDockComposerProps } from "./TaskDockComposer";

const BO: Agent = { ...ADA, id: "agent-2", name: "Bo", title: "Designer" };
const PAUSED_ADA: Agent = { ...ADA, status: "paused" };
const PROJECT: Project = { id: "project-1", name: "Website", path: "/repo/website", environment: "local", created_at: 1, updated_at: 1 };
const ADA_WITH_DEFAULT: Agent = { ...ADA, project_ids: [PROJECT.id], default_project_id: PROJECT.id };
const ADA_TWO: Agent = {
  ...ADA,
  project_ids: [PROJECT.id, "project-2"],
  default_project_id: PROJECT.id,
};
const PROJECT_2: Project = { id: "project-2", name: "Docs", path: "/repo/docs", environment: "local", created_at: 1, updated_at: 1 };

const PARENT_TEAM: Team = {
  id: "team-1",
  name: "Product",
  created_at: 1,
  updated_at: 1,
};
const CHILD_TEAM: Team = {
  id: "team-2",
  name: "Design",
  parent_team_id: "team-1",
  created_at: 1,
  updated_at: 1,
};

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
        {...(props.canAttachProjects !== undefined ? { canAttachProjects: props.canAttachProjects } : {})}
        {...(props.projects !== undefined ? { projects: props.projects } : {})}
        {...(props.createdTask !== undefined ? { createdTask: props.createdTask } : {})}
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
    expect(onOpenDetails).toHaveBeenLastCalledWith({ title: "", assigneeId: ADA.id, projectId: undefined });

    await user.type(screen.getByLabelText("New task"), "  Write changelog  ");
    await user.click(screen.getByRole("button", { name: "Add details" }));
    expect(onOpenDetails).toHaveBeenLastCalledWith({ title: "Write changelog", assigneeId: ADA.id, projectId: undefined });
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

  it("dispatches to a team with teamPath status and passes team:<id> to Add details", async () => {
    const user = userEvent.setup();
    const onOpenDetails = vi.fn();
    const onCreateTask = vi.fn(async (params: TasksCreateParams) =>
      makeTask({
        number: 21,
        title: params.title,
        assignee_agent_id: null,
        ...(params.assignee_team_id ? { assignee_team_id: params.assignee_team_id } : {}),
      }),
    );

    render(
      <Harness
        agents={[ADA, BO]}
        teams={[PARENT_TEAM, CHILD_TEAM]}
        onCreateTask={onCreateTask}
        onOpenDetails={onOpenDetails}
      />,
    );

    const selector = screen.getByLabelText("Assign task to");
    await user.selectOptions(selector, "team:team-2");
    await user.type(screen.getByLabelText("New task"), "Design review");
    await user.click(screen.getByRole("button", { name: "Add details" }));
    expect(onOpenDetails).toHaveBeenLastCalledWith({
      title: "Design review",
      assigneeId: "team:team-2",
      projectId: undefined,
    });

    await user.click(screen.getByRole("button", { name: "Send task" }));
    await waitFor(() => expect(onCreateTask).toHaveBeenCalledTimes(1));
    expect(onCreateTask.mock.calls[0]![0]).toMatchObject({ assignee_team_id: "team-2" });
    expect(onCreateTask.mock.calls[0]![0]).not.toHaveProperty("assignee_agent_id");
    expect(await screen.findByRole("status")).toHaveTextContent("Task #21 given to Product › Design.");
  });

  it("attaches the assignee's default project when the assignee has one (API level 50)", async () => {
    const user = userEvent.setup();
    const onCreateTask = vi.fn(async (params: TasksCreateParams) =>
      makeTask({ number: 30, title: params.title, project_id: params.project_id ?? null }),
    );

    render(
      <Harness
        agents={[ADA_WITH_DEFAULT]}
        projects={[PROJECT]}
        canAttachProjects
        onCreateTask={onCreateTask}
      />,
    );

    await user.type(screen.getByLabelText("New task"), "Ship release{Enter}");
    await waitFor(() => expect(onCreateTask).toHaveBeenCalledTimes(1));
    expect(onCreateTask.mock.calls[0]![0]).toMatchObject({
      assignee_agent_id: ADA.id,
      project_id: PROJECT.id,
    });
    expect(screen.getByLabelText("Project")).toHaveValue(PROJECT.id);
  });

  it("sends an explicit null project when No project is chosen even though the assignee has a default", async () => {
    const user = userEvent.setup();
    const onOpenDetails = vi.fn();
    const onCreateTask = vi.fn(async (params: TasksCreateParams) =>
      makeTask({ number: 31, title: params.title, project_id: params.project_id ?? null }),
    );

    render(
      <Harness
        agents={[ADA_TWO]}
        projects={[PROJECT, PROJECT_2]}
        canAttachProjects
        onCreateTask={onCreateTask}
        onOpenDetails={onOpenDetails}
      />,
    );

    const details = screen.getByRole("button", { name: "Add details" });
    await user.click(details);
    expect(onOpenDetails).toHaveBeenLastCalledWith(expect.objectContaining({ projectId: undefined }));
    await user.selectOptions(screen.getByLabelText("Project"), "");
    await user.click(details);
    expect(onOpenDetails).toHaveBeenLastCalledWith(expect.objectContaining({ projectId: null }));
    await user.type(screen.getByLabelText("New task"), "Ship release{Enter}");
    await waitFor(() => expect(onCreateTask).toHaveBeenCalledTimes(1));
    expect(onCreateTask.mock.calls[0]![0]).toHaveProperty("project_id", null);
  });

  it("shows no Project selector and sends no project below API level 50", async () => {
    const user = userEvent.setup();
    const onCreateTask = vi.fn(async (params: TasksCreateParams) =>
      makeTask({ number: 32, title: params.title, project_id: params.project_id ?? null }),
    );

    render(
      <Harness
        agents={[ADA_WITH_DEFAULT]}
        projects={[PROJECT]}
        onCreateTask={onCreateTask}
      />,
    );

    expect(screen.queryByLabelText("Project")).toBeNull();
    await user.type(screen.getByLabelText("New task"), "Ship release{Enter}");
    await waitFor(() => expect(onCreateTask).toHaveBeenCalledTimes(1));
    expect(onCreateTask.mock.calls[0]![0]).not.toHaveProperty("project_id");
  });

  it("replaces an error notice when createdTask arrives externally", async () => {
    const user = userEvent.setup();
    const onCreateTask = vi.fn(async () => {
      throw new Error("Temporary failure");
    });

    const { rerender } = render(
      <Harness fixedAssignee={{ agentId: ADA.id, name: ADA.name }} onCreateTask={onCreateTask} createdTask={null} />,
    );

    await user.type(screen.getByLabelText("New task"), "Try dock{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("Temporary failure");

    rerender(
      <Harness
        fixedAssignee={{ agentId: ADA.id, name: ADA.name }}
        onCreateTask={onCreateTask}
        createdTask={makeTask({ id: "task-ext", number: 55, title: "Via sheet", assignee_agent_id: ADA.id })}
      />,
    );

    expect(screen.queryByRole("alert")).toBeNull();
    expect(await screen.findByRole("status")).toHaveTextContent("Task #55 given to Ada.");
  });

  it("honors preferredAssignee when valid and defaults to Unassigned when only paused agents exist", () => {
    const { rerender } = render(<Harness agents={[ADA, BO]} preferredAssignee={BO.id} />);
    expect(screen.getByLabelText("Assign task to")).toHaveValue(BO.id);

    rerender(<Harness agents={[PAUSED_ADA]} />);
    expect(screen.getByLabelText("Assign task to")).toHaveValue("");
  });

  it("clears manualTarget when removed and does not resurrect it if the target returns", async () => {
    const user = userEvent.setup();
    const { rerender } = render(<Harness agents={[ADA, BO]} />);
    const selector = screen.getByLabelText("Assign task to");

    await user.selectOptions(selector, BO.id);
    expect(selector).toHaveValue(BO.id);

    // Bo is removed (e.g., archived/deleted): falls back to sole active Ada and clears manualTarget.
    rerender(<Harness agents={[ADA]} />);
    await waitFor(() => expect(selector).toHaveValue(ADA.id));

    // Bo returns: manualTarget was cleared, so selection does not resurrect Bo.
    rerender(<Harness agents={[ADA, BO]} />);
    expect(selector).toHaveValue("");
  });

  it("ignores synchronous double-submit before re-render", async () => {
    let resolveCreate!: (task: Task) => void;
    const onCreateTask = vi.fn(
      () =>
        new Promise<Task>((resolve) => {
          resolveCreate = resolve;
        }),
    );

    render(
      <MemoryRouter>
        <TaskDockComposer
          companyId="company-1"
          inputId="test-new-task"
          label="New task"
          placeholder="Write a task for your company"
          draft="Double submit"
          onDraftChange={vi.fn()}
          fixedAssignee={{ agentId: ADA.id, name: ADA.name }}
          isPending={false}
          onCreateTask={onCreateTask}
          onOpenDetails={vi.fn()}
        />
      </MemoryRouter>,
    );

    const form = screen.getByLabelText("New task").closest("form")!;
    fireEvent.submit(form);
    fireEvent.submit(form);
    expect(onCreateTask).toHaveBeenCalledTimes(1);

    resolveCreate(makeTask({ id: "task-1", number: 1 }));
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Task #1 given to Ada."));
  });
});
