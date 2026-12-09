import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type { Agent, Task, Team } from "../api/types";
import { TaskMetadataCard, type TaskPatchFields } from "../components/task/TaskMetadataCard";
import { ADA, renderInShell } from "../test/harness";
import { HomePage } from "./HomePage";
import { TaskDetailPage } from "./TaskDetailPage";

// plan/22 milestone 3: a task given to a team, Home's "Pick an agent in Design" and the
// assignee menu's teams.

const ROUTES = [
  { index: true, element: <HomePage /> },
  { path: "tasks/:taskId", element: <div>Task page</div> },
];
const main = () => within(screen.getByRole("main"));

const CORA: Agent = { ...ADA, id: "agent-cora", name: "Cora", title: "CTO", created_at: 1 };
const DESIGN: Team = { id: "team-design", name: "Design", parent_agent_id: CORA.id, created_at: 2, updated_at: 2 };
const DEE: Agent = { ...ADA, id: "agent-dee", name: "Dee", title: "Designer", reports_to: CORA.id, team_id: DESIGN.id, created_at: 3 };
const TASK: Task = {
  id: "task-7",
  number: 7,
  title: "Draw the new logo",
  description: "",
  status: "todo",
  kind: "work",
  priority: "medium",
  project_id: null,
  assignee_agent_id: null,
  assignee_team_id: DESIGN.id,
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  blocked_by: [],
  status_version: 0,
  created_at: 1,
  updated_at: 1,
};

function handlers(task: Task, agents: Agent[] = [CORA, DEE]) {
  return {
    "agents.list": () => ({ agents }),
    "teams.list": () => ({ teams: [DESIGN] }),
    "tasks.list": () => ({ tasks: [task] }),
  };
}

describe("A task given to a team, on Home", () => {
  it("says Pick an agent in Design when Cora let it go without picking", async () => {
    await renderInShell({ entry: "/", routes: ROUTES, handlers: handlers(TASK), serverApiLevel: 21 });
    expect(await main().findByText(/Pick an agent in/)).toHaveTextContent("Pick an agent in Design.");
    expect(main().getByRole("link", { name: "Pick an agent" })).toHaveAttribute("href", `/tasks/${TASK.id}`);
  });

  it("says nothing while Cora, the agent above, is asked and active", async () => {
    const asked = { ...TASK, asked_agent_id: CORA.id };
    await renderInShell({ entry: "/", routes: ROUTES, handlers: handlers(asked), serverApiLevel: 21 });
    await main().findByRole("heading", { level: 1 });
    expect(main().queryByText(/Pick an agent in/)).toBeNull();
  });

  it("says it when Cora is paused", async () => {
    const asked = { ...TASK, asked_agent_id: CORA.id };
    const paused = { ...CORA, status: "paused" as const };
    await renderInShell({ entry: "/", routes: ROUTES, handlers: handlers(asked, [paused, DEE]), serverApiLevel: 21 });
    expect(await main().findByText(/Pick an agent in/)).toBeInTheDocument();
  });

  it("says nothing on a computer below level 21", async () => {
    await renderInShell({ entry: "/", routes: ROUTES, handlers: handlers(TASK), serverApiLevel: 20 });
    await main().findByRole("heading", { level: 1 });
    expect(main().queryByText(/Pick an agent in/)).toBeNull();
  });
});

describe("A task given to a team, on its page", () => {
  const PAGE_ROUTES = [{ path: "tasks/:taskId", element: <TaskDetailPage /> }];
  function page(task: Task, agents: Agent[], serverApiLevel = 21) {
    return renderInShell({
      entry: `/tasks/${task.id}`,
      routes: PAGE_ROUTES,
      handlers: {
        ...handlers(task, agents),
        "tasks.get": () => ({ task }),
        "tasks.comments": () => ({ comments: [] }),
        "runs.list": () => ({ runs: [] }),
      },
      serverApiLevel,
    });
  }

  it("names the team and asks the owner to pick an agent when nobody above can", async () => {
    await page(TASK, [{ ...CORA, status: "paused" }, DEE]);
    await main().findByRole("heading", { level: 1, name: TASK.title });
    expect(await main().findByText("Given to Design")).toBeInTheDocument();
    expect(await main().findByText("Pick an agent")).toBeInTheDocument();
  });

  it("names the team and says it is with its team while Cora picks", async () => {
    await page({ ...TASK, asked_agent_id: CORA.id }, [CORA, DEE]);
    expect(await main().findByText("Given to Design")).toBeInTheDocument();
    expect(main().getByText("With its team")).toBeInTheDocument();
    expect(main().queryByText("Pick an agent")).toBeNull();
  });
});

describe("The assignee menu", () => {
  function card(task: Task, teams: Team[] | undefined, sent: TaskPatchFields[]) {
    render(
      <TaskMetadataCard
        task={task}
        agents={[CORA, DEE]}
        teams={teams}
        projects={[]}
        parentCandidates={[]}
        assignee={null}
        runningNow={false}
        onPatch={async (changes) => {
          sent.push(changes);
          return true;
        }}
        onRunAssignee={async () => {}}
      />,
    );
    return screen.getByLabelText("Assignee") as HTMLSelectElement;
  }

  it("shows the task's team and gives it to an agent or to a team", async () => {
    const user = userEvent.setup();
    const sent: TaskPatchFields[] = [];
    const menu = card(TASK, [DESIGN], sent);
    expect(menu.value).toBe(`team:${DESIGN.id}`);
    expect(within(menu).getByRole("option", { name: "Design (team)" })).toBeInTheDocument();
    await user.selectOptions(menu, DEE.id);
    await user.selectOptions(menu, "");
    expect(sent).toEqual([{ assignee_agent_id: DEE.id }, { assignee_agent_id: null, assignee_team_id: null }]);
  });

  it("offers no team below level 21", () => {
    const menu = card({ ...TASK, assignee_team_id: undefined, assignee_agent_id: DEE.id } as Task, undefined, []);
    expect(within(menu).queryByRole("option", { name: /\(team\)/ })).toBeNull();
  });
});
