import { cleanup, screen, waitFor } from "@testing-library/react";
import { COMPANY, renderInShell, renderWithApi as render } from "../test/harness";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Agent, Project, Task } from "../api/types";
import { TaskCreateForm } from "./TaskCreateForm";

const AGENTS: Agent[] = [
  {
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
  },
];

const PROJECTS: Project[] = [
  {
    id: "proj-1",
    name: "Core",
    path: "/tmp/core",
    environment: "local",
    created_at: 1,
    updated_at: 1,
  },
];

/** An agent with a default project, for the API level 50 project behaviour. */
const ADA_WITH_DEFAULT: Agent = {
  ...AGENTS[0]!,
  project_ids: ["proj-1"],
  default_project_id: "proj-1",
};

const EXISTING_TASKS: Task[] = [
  {
    id: "task-1",
    number: 1,
    title: "Design schema",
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
  },
];

describe("TaskCreateForm", () => {
  it("validates required title and submits a complete TasksCreateParams payload", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn().mockResolvedValue(undefined);

    render(
      <TaskCreateForm
        companyId="comp-1"
        agents={AGENTS}
        projects={PROJECTS}
        tasks={EXISTING_TASKS}
        onSubmit={onSubmit}
      />,
    );

    // Submitting empty shows validation error
    await user.click(screen.getByRole("button", { name: "Create task" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Title is required.");
    expect(onSubmit).not.toHaveBeenCalled();

    // Fill out fields
    await user.type(screen.getByLabelText("Title"), "  Ship PWA  ");
    await user.type(screen.getByLabelText("Description"), "Works offline.");
    await user.selectOptions(screen.getByLabelText("Assignee"), "agent-1");
    await user.click(screen.getByText("More options"));
    await user.selectOptions(screen.getByLabelText("Priority"), "high");
    await user.selectOptions(screen.getByLabelText("Project"), "proj-1");
    await user.selectOptions(screen.getByLabelText("Parent task"), "task-1");
    await user.click(screen.getByLabelText(/Design schema/));

    await user.click(screen.getByRole("button", { name: "Create task" }));

    expect(onSubmit).toHaveBeenCalledTimes(1);
    expect(onSubmit).toHaveBeenCalledWith({
      company_id: "comp-1",
      title: "Ship PWA",
      description: "Works offline.",
      status: "todo",
      priority: "high",
      kind: "work",
      assignee_agent_id: "agent-1",
      project_id: "proj-1",
      parent_task_id: "task-1",
      blocked_by: ["task-1"],
    });
  });

  it("submits the task form with IDs from completed staged uploads", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn().mockResolvedValue(EXISTING_TASKS[0]);
    await renderInShell({
      entry: "/create",
      serverApiLevel: 52,
      routes: [{ path: "create", element: <TaskCreateForm companyId={COMPANY.id}
        agents={[]} projects={[]} tasks={[]} defaultTitle="Review" onSubmit={onSubmit} /> }],
      handlers: {
        "attachments.upload_start": () => ({ upload_id: "queued", chunk_size: 512 }),
        "attachments.upload_chunk": () => ({ received_bytes: 3 }),
      },
    });
    await user.upload(screen.getByLabelText("Attach photos or videos"), new File(["abc"], "ref.png", { type: "image/png" }));
    await user.click(screen.getByRole("button", { name: "Create task" }));
    await waitFor(() => expect(onSubmit).toHaveBeenCalledWith(expect.objectContaining({
      title: "Review", staged_upload_ids: ["queued"],
    })));
  });

  it("asks for a title and an assignee; the rest waits under More options with its defaults", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <TaskCreateForm
        companyId="comp-1"
        agents={AGENTS}
        projects={PROJECTS}
        tasks={EXISTING_TASKS}
        defaultAssigneeId="agent-1"
        onSubmit={onSubmit}
      />,
    );
    for (const hidden of ["Status", "Priority", "Kind", "Project", "Parent task"]) {
      expect(screen.getByLabelText(hidden)).not.toBeVisible();
    }
    expect(screen.getByLabelText("Assignee")).toHaveValue("agent-1");
    await user.type(screen.getByLabelText("Title"), "Ship it{Enter}");
    expect(onSubmit).toHaveBeenCalledWith({
      company_id: "comp-1",
      title: "Ship it",
      status: "todo",
      priority: "medium",
      kind: "work",
      assignee_agent_id: "agent-1",
    });
  });

  it("at level 50 sends an explicit null when the owner picks No project", async () => {
    const user = userEvent.setup();
    const onSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <TaskCreateForm
        companyId="comp-1"
        agents={[ADA_WITH_DEFAULT]}
        projects={PROJECTS}
        tasks={EXISTING_TASKS}
        defaultAssigneeId="agent-1"
        canAttachProjects
        defaultProjectId={undefined}
        onSubmit={onSubmit}
      />,
    );
    // The assignee's default project is chosen for the owner; they change it to No project.
    expect(screen.getByLabelText("Project")).toHaveValue("proj-1");
    await user.type(screen.getByLabelText("Title"), "Ship it{Enter}");
    expect(onSubmit).toHaveBeenCalledWith({
      company_id: "comp-1",
      title: "Ship it",
      status: "todo",
      priority: "medium",
      kind: "work",
      assignee_agent_id: "agent-1",
      project_id: "proj-1",
    });

    // Opening the sheet with the owner's own No project choice sends an explicit null, never
    // "inherit the assignee's default".
    cleanup();
    const nullSubmit = vi.fn().mockResolvedValue(undefined);
    render(
      <TaskCreateForm
        companyId="comp-1"
        agents={[ADA_WITH_DEFAULT]}
        projects={PROJECTS}
        tasks={EXISTING_TASKS}
        defaultAssigneeId="agent-1"
        canAttachProjects
        defaultProjectId={null}
        onSubmit={nullSubmit}
      />,
    );
    await user.type(screen.getByLabelText("Title"), "Ship it{Enter}");
    expect(nullSubmit).toHaveBeenCalledWith({
      company_id: "comp-1",
      title: "Ship it",
      status: "todo",
      priority: "medium",
      kind: "work",
      assignee_agent_id: "agent-1",
      project_id: null,
    });
  });
});
