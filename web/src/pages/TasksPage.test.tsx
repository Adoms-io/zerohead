import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Agent, AgentHold, Approval, Run, Task, TaskCostRow } from "../api/types";
import { ADA, NEVER_ANSWERED, RpcFailure, renderInShell, type RpcHandlers } from "../test/harness";
import { TasksPage } from "./TasksPage";

const ROUTES = [
  { path: "tasks", element: <TasksPage /> },
  { path: "tasks/:taskId", element: <div>One task</div> },
];

const NOW = Date.now();
const BO: Agent = { ...ADA, id: "agent-2", name: "Bo", title: "Designer" };

function task(number: number, title: string, extra: Partial<Task> = {}): Task {
  return {
    id: `task-${number}`,
    number,
    title,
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
    created_at: NOW - 3_600_000,
    updated_at: NOW - 600_000 - number,
    ...extra,
  };
}

function run(id: string, taskId: string, status: Run["status"], extra: Partial<Run> = {}): Run {
  return {
    id,
    agent_id: ADA.id,
    task_id: taskId,
    status,
    started_at: NOW - 180_000,
    finished_at: status === "running" ? null : NOW - 60_000,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 180_000,
    updated_at: NOW - 60_000,
    ...extra,
  };
}

function approval(id: string, taskId: string): Approval {
  return {
    id,
    kind: "risky_step",
    title: "Run the migration",
    details: "It changes the database.",
    agent_id: ADA.id,
    run_id: "run-0",
    task_id: taskId,
    blocked_task: false,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    created_at: NOW - 240_000,
    updated_at: NOW - 240_000,
  };
}

const WAITING = task(14, "Fix the login redirect");
const FAILED = task(15, "Answer the refund question", { status: "in_progress" });
const RUNNING = task(16, "Compare competitor pricing", { status: "in_progress" });
const NOBODY = task(17, "Write the December changelog", { assignee_agent_id: null });
const DONE = task(18, "Update the pricing page", { status: "done" });

const COSTS: TaskCostRow[] = [
  { task_id: "task-18", cost_e7: 4_200_000, unpriced: false },
  { task_id: "task-16", cost_e7: 380_000, unpriced: true },
  { task_id: "task-15", cost_e7: null, unpriced: true },
];

const FULL: RpcHandlers = {
  "agents.list": () => ({ agents: [ADA, BO] }),
  "tasks.list": () => ({ tasks: [WAITING, FAILED, RUNNING, NOBODY, DONE] }),
  "approvals.list": () => ({ approvals: [approval("ap-1", "task-14")] }),
  "runs.list": (p) => ({
    runs: p.unseen_failed
      ? [run("run-f", "task-15", "failed")]
      : [run("run-r", "task-16", "running"), run("run-f", "task-15", "failed")],
  }),
  "costs.by_task": () => ({ rows: COSTS }),
  "projects.list": () => ({
    projects: [{ id: "proj-1", name: "Website", path: "/work/site", environment: "local", created_at: 1, updated_at: 1 }],
  }),
};

afterEach(() => {
  window.localStorage.clear();
});

async function tasks(handlers: RpcHandlers = FULL, entry = "/tasks", serverApiLevel?: number) {
  return renderInShell({
    entry,
    routes: ROUTES,
    handlers,
    ...(serverApiLevel !== undefined ? { serverApiLevel } : {}),
  });
}

const title = () => screen.getByRole("heading", { level: 1 });
const rows = () => Array.from(screen.getByRole("main").querySelectorAll<HTMLElement>("a.task-row"));
const rowOf = (name: RegExp) => within(screen.getByRole("main")).getByRole("link", { name });

describe("Tasks", () => {
  it("says there are no tasks yet, in a sentence, and the box to write one is there", async () => {
    await tasks({});
    await waitFor(() => expect(title()).toHaveTextContent("No tasks yet."));
    expect(screen.getByText("Write one below and give it to an agent.")).toBeInTheDocument();
    expect(screen.queryByRole("status")).toBeNull();
    expect(screen.getByLabelText("New task")).toBeInTheDocument();
  });

  it("says what is happening while it loads", async () => {
    await tasks({ "tasks.list": () => NEVER_ANSWERED });
    expect(title()).toHaveTextContent("One moment.");
    expect(screen.getByText("Loading your tasks.")).toBeInTheDocument();
    expect(rows()).toHaveLength(0);
  });

  it("says when it could not load", async () => {
    await tasks({
      "tasks.list": () => {
        throw new RpcFailure("internal", "the database is locked");
      },
    });
    expect(await screen.findByText("the database is locked")).toBeInTheDocument();
  });

  it("titles the list with what waits on the owner, and lists what waits first", async () => {
    await tasks();
    await waitFor(() => expect(title()).toHaveTextContent("Two tasks wait on you."));
    expect(title().querySelector("u")).toHaveTextContent("Two tasks");
    // Four open and one running; "finished today" counts a done task of this device's day.
    expect(screen.getByText(/Four open, one running/)).toBeInTheDocument();
    // Open (the default): the two that wait, then the one that runs, then the rest.
    await waitFor(() => expect(rows()).toHaveLength(4));
    expect(rows().map((r) => r.textContent)).toEqual([
      expect.stringContaining("Fix the login redirect"),
      expect.stringContaining("Answer the refund question"),
      expect.stringContaining("Compare competitor pricing"),
      expect.stringContaining("Write the December changelog"),
    ]);
  });

  it("groups the list: what waits on you, then each agent in the Team's order, then Unassigned", async () => {
    await tasks({
      ...FULL,
      "tasks.list": () => ({
        tasks: [WAITING, FAILED, RUNNING, NOBODY, DONE, task(19, "Draw the new logo", { assignee_agent_id: BO.id })],
      }),
    });
    await waitFor(() => expect(rows()).toHaveLength(5));
    const main = within(screen.getByRole("main"));
    const headings = main.getAllByRole("heading", { level: 2 });
    // The face's letter is hidden: the heading's name is the agent's.
    expect(headings.map((h) => h.textContent?.replace(/^[A-Z](?=[A-Z])/, ""))).toEqual([
      "Waiting on you",
      "Ada",
      "Bo",
      "Unassigned",
    ]);
    const section = (name: string) => main.getByRole("heading", { level: 2, name }).closest("section")!;
    expect(within(section("Waiting on you")).getAllByRole("link").map((l) => l.textContent)).toEqual([
      expect.stringContaining("Fix the login redirect"),
      expect.stringContaining("Answer the refund question"),
    ]);
    // An agent's heading links to its page; its rows do not name it again.
    expect(within(section("Ada")).getByRole("link", { name: "Ada" })).toHaveAttribute("href", `/agents/${ADA.id}`);
    expect(rowOf(/Compare competitor pricing/)).not.toHaveTextContent("Ada.");
    expect(within(section("Bo")).getByRole("link", { name: /Draw the new logo/ })).toBeInTheDocument();
    expect(within(section("Unassigned")).getByRole("link", { name: /Write the December changelog/ })).toBeInTheDocument();
  });

  it("draws All together as one list, each row naming its agent, and keeps the choice on this device", async () => {
    const user = userEvent.setup();
    await tasks();
    await waitFor(() => expect(rows()).toHaveLength(4));
    const switcher = within(screen.getByRole("group", { name: "Show the list" }));
    // By agent is the default.
    expect(switcher.getByRole("button", { name: "By agent" })).toHaveAttribute("aria-pressed", "true");
    await user.click(switcher.getByRole("button", { name: "All together" }));
    expect(switcher.getByRole("button", { name: "All together" })).toHaveAttribute("aria-pressed", "true");
    expect(within(screen.getByRole("main")).queryAllByRole("heading", { level: 2 })).toHaveLength(0);
    // What waits still comes first, and each row says who has it.
    expect(rows().map((r) => r.textContent)).toEqual([
      expect.stringContaining("Fix the login redirect"),
      expect.stringContaining("Answer the refund question"),
      expect.stringContaining("Compare competitor pricing"),
      expect.stringContaining("Write the December changelog"),
    ]);
    expect(rowOf(/Write the December changelog/)).toHaveTextContent("Nobody yet.");
    expect(window.localStorage.getItem("zerohead.tasks_grouping")).toBe("flat");
  });

  it("opens on the choice kept on this device", async () => {
    window.localStorage.setItem("zerohead.tasks_grouping", "flat");
    await tasks();
    await waitFor(() => expect(rows()).toHaveLength(4));
    expect(screen.getByRole("button", { name: "All together" })).toHaveAttribute("aria-pressed", "true");
  });

  it("draws one section when the agent filter is on", async () => {
    await tasks(FULL, `/tasks?agent=${ADA.id}`);
    await waitFor(() => expect(rows()).toHaveLength(3));
    const headings = within(screen.getByRole("main")).getAllByRole("heading", { level: 2 });
    expect(headings).toHaveLength(1);
    expect(headings[0]).toHaveAccessibleName("Ada");
    // What waits still comes first inside it.
    expect(rows()[0]).toHaveTextContent("Fix the login redirect");
  });

  it("says each state in words, with the agent, the project and the cost", async () => {
    await tasks();
    await waitFor(() => expect(rows()).toHaveLength(4));
    // A row that waits says the question, in place of who has it: the face says who.
    const waiting = rowOf(/Fix the login redirect/);
    expect(waiting).toHaveTextContent("Ada asks: Run the migration.");
    expect(waiting).not.toHaveTextContent("Task 14.");
    expect(waiting).toHaveTextContent("Waiting on you");
    expect(waiting).toHaveAttribute("href", "/tasks/task-14");
    // A failed run not yet opened is amber "Failed".
    expect(rowOf(/Answer the refund question/)).toHaveTextContent("Failed");
    // A run going says how long; its cost is priced, and some usage is not.
    const running = rowOf(/Compare competitor pricing/);
    expect(running).toHaveTextContent("Running, 3 min");
    // A failed row stays as it was.
    expect(rowOf(/Answer the refund question/)).toHaveTextContent("Task 15. Ada.");
    expect(within(running).getByLabelText("$0.04 so far, and some usage has no price")).toHaveTextContent("$0.04+");
    // Under Unassigned, a row does not say "Nobody yet" a second time.
    expect(rowOf(/Write the December changelog/)).toHaveTextContent("Task 17.");
    expect(rowOf(/Write the December changelog/)).not.toHaveTextContent("Nobody yet.");
    expect(rowOf(/Write the December changelog/)).toHaveTextContent("Needs an agent");
    // No usage report at all: no cost, and never $0.
    expect(rowOf(/Write the December changelog/)).not.toHaveTextContent("$");
    // Usage with no price at all says so.
    expect(rowOf(/Answer the refund question/)).toHaveTextContent("No price");
  });

  it("says the live step on a row that is running, and reads a log only for such a row", async () => {
    const { calls } = await tasks({
      ...FULL,
      "runs.log": () => ({
        entries: [
          { seq: 1, at: 1, event: { type: "text", text: "Looking at the prices." } },
          { seq: 2, at: 2, event: { type: "tool_call", name: "Bash", summary: "cargo test" } },
        ],
      }),
    });
    await waitFor(() => expect(rows()).toHaveLength(4));
    const running = rowOf(/Compare competitor pricing/);
    await waitFor(() => expect(running).toHaveTextContent("Running the tests."));
    expect(running).not.toHaveTextContent("Task 16.");
    // The run that is going is the only one whose log is asked for.
    const logs = calls.filter((c) => c.method === "runs.log");
    expect(logs.map((c) => c.params.run_id)).toEqual(["run-r"]);
  });

  it("keeps the filter in the address, and each filter shows what it names", async () => {
    const user = userEvent.setup();
    const { router } = await tasks();
    await waitFor(() => expect(rows()).toHaveLength(4));
    const filters = screen.getByRole("navigation", { name: "Show tasks" });
    expect(within(filters).getByRole("link", { name: /^Open/ })).toHaveAttribute("aria-current", "true");

    await user.click(within(filters).getByRole("link", { name: /^Waiting on you/ }));
    expect(router.state.location.search).toBe("?show=waiting");
    await waitFor(() => expect(rows()).toHaveLength(2));
    expect(within(filters).getByRole("link", { name: /^Waiting on you/ })).toHaveAttribute("aria-current", "true");

    await user.click(within(filters).getByRole("link", { name: "Finished" }));
    await waitFor(() => expect(rows()).toHaveLength(1));
    expect(rowOf(/Update the pricing page/)).toHaveTextContent("Finished 10 minutes ago");
    expect(rowOf(/Update the pricing page/)).toHaveTextContent("$0.42");

    await user.click(within(filters).getByRole("link", { name: "All" }));
    await waitFor(() => expect(rows()).toHaveLength(5));

    // Back keeps the choice before it.
    await act(() => router.navigate(-1));
    await waitFor(() => expect(rows()).toHaveLength(1));
    expect(router.state.location.search).toBe("?show=finished");
  });

  it("opens on the filter the address names, and says when nothing is in it", async () => {
    await tasks({ ...FULL, "approvals.list": () => ({ approvals: [] }), "runs.list": () => ({ runs: [] }) }, "/tasks?show=waiting");
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Nothing waits on you."));
    expect(rows()).toHaveLength(0);
  });

  it("is quiet about waiting when the computer has no seen mark: only approvals count", async () => {
    await tasks(FULL, "/tasks?show=waiting", 1);
    await waitFor(() => expect(rows()).toHaveLength(1));
    expect(rowOf(/Fix the login redirect/)).toBeInTheDocument();
  });

  it("asks for the costs in one call, and not at all of a computer that cannot say", async () => {
    const asked: string[] = [];
    const handlers: RpcHandlers = {
      ...FULL,
      "costs.by_task": () => {
        asked.push("by_task");
        return { rows: COSTS };
      },
    };
    await tasks(handlers);
    await waitFor(() => expect(rows()).toHaveLength(4));
    expect(asked).toEqual(["by_task"]);
    document.body.innerHTML = "";

    const old: string[] = [];
    await tasks(
      {
        ...FULL,
        "costs.by_task": () => {
          old.push("by_task");
          return { rows: COSTS };
        },
      },
      "/tasks",
      2,
    );
    await waitFor(() => expect(rows()).toHaveLength(4));
    expect(old).toEqual([]);
    expect(screen.queryByText("$0.38")).toBeNull();
  });

  it("narrows by agent and project under More filters, and lets the filters go", async () => {
    const user = userEvent.setup();
    await tasks();
    await waitFor(() => expect(rows()).toHaveLength(4));
    await user.click(screen.getByText("More filters"));
    await user.selectOptions(screen.getByLabelText("Filter by assignee"), "__unassigned__");
    await waitFor(() => expect(rows()).toHaveLength(1));
    expect(rowOf(/Write the December changelog/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear filters" }));
    await waitFor(() => expect(rows()).toHaveLength(4));
  });

  it("says an agent's hold on its task, in amber words", async () => {
    const hold = { type: "budget_reached", scope: "agent" } as AgentHold;
    await tasks({
      ...FULL,
      "agents.list": () => ({ agents: [{ ...ADA, holds: [hold] }] }),
      "approvals.list": () => ({ approvals: [] }),
      "runs.list": () => ({ runs: [] }),
    });
    await waitFor(() => expect(rowOf(/Write the December changelog/)).toBeInTheDocument());
    expect(rowOf(/Fix the login redirect/)).toHaveTextContent("Held, budget used up");
  });

  it("dispatches directly from the dock on Enter and opens Add details with the draft", async () => {
    const user = userEvent.setup();
    const { calls } = await tasks({
      ...FULL,
      "tasks.create": (p) => ({
        task: task(31, String(p.title ?? ""), {
          id: "task-direct",
          assignee_agent_id: (p.assignee_agent_id as string | undefined) ?? null,
        }),
      }),
    });
    await waitFor(() => expect(rows()).toHaveLength(4));

    const input = screen.getByLabelText("New task");
    await user.type(input, "Quick footer check{Enter}");
    await waitFor(() => expect(calls.some((c) => c.method === "tasks.create")).toBe(true));
    expect(calls.find((c) => c.method === "tasks.create")?.params).toMatchObject({
      title: "Quick footer check",
      description: "",
      status: "todo",
      priority: "medium",
      kind: "work",
    });
    expect(screen.queryByRole("dialog", { name: "New task" })).toBeNull();
    expect(await screen.findByRole("status")).toHaveTextContent("Task #31");

    await user.type(input, "Check the footer");
    await user.click(screen.getByRole("button", { name: "Add details" }));
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect(within(dialog).getByLabelText("Title")).toHaveValue("Check the footer");
  });

  it("pre-selects the dock target when ?agent=<id> is in the URL", async () => {
    await tasks(FULL, `/tasks?agent=${BO.id}`);
    await waitFor(() => expect(screen.getByLabelText("Assign task to")).toHaveValue(BO.id));
  });
});

describe("Tasks board", () => {
  const parent = task(20, "Publish the guide", { project_id: "proj-1", priority: "high" });
  const child = task(21, "Edit the guide", { parent_task_id: parent.id, status: "done" });
  const grandchild = task(22, "Check the links", { parent_task_id: child.id, status: "backlog" });
  const cancelled = task(23, "Print copies", { status: "cancelled" });

  async function board(initial: Task[], search = "", handlers: RpcHandlers = {}, level = 48) {
    let items = initial;
    const result = await tasks(
      {
        ...FULL,
        "teams.list": () => ({ teams: [] }),
        "tasks.list": () => ({ tasks: items }),
        "tasks.update": (params) => {
          const updated = { ...items.find((t) => t.id === params.task_id)!, status: params.status as Task["status"] };
          items = items.map((t) => t.id === updated.id ? updated : t);
          return { task: updated };
        },
        ...handlers,
      },
      `/tasks?view=board${search}`,
      level,
    );
    await screen.findByRole("region", { name: "Task board" });
    return { ...result, updates: () => result.calls.filter((c) => c.method === "tasks.update").map((c) => c.params) };
  }

  function column(name: string) {
    return screen.getByRole("region", { name });
  }

  function transfer() {
    const data = new Map<string, string>();
    return {
      get types() { return [...data.keys()]; },
      setData(type: string, value: string) { data.set(type, value); },
      getData(type: string) { return data.get(type) ?? ""; },
    };
  }

  function startDrag(item: Task) {
    const card = screen.getByRole("button", { name: `Move ${item.title}` }).closest("li")!;
    const dataTransfer = transfer();
    fireEvent.dragStart(card, { dataTransfer });
    return { card, dataTransfer };
  }

  function drop(item: Task, destination: string) {
    const { card, dataTransfer } = startDrag(item);
    fireEvent.dragOver(column(destination), { dataTransfer });
    fireEvent.drop(column(destination), { dataTransfer });
    fireEvent.dragEnd(card, { dataTransfer });
  }

  async function moveToDone() {
    const user = userEvent.setup();
    const trigger = screen.getByRole("button", { name: `Move ${parent.title}` });
    trigger.focus();
    await user.keyboard("{Enter}");
    await user.click(await screen.findByRole("menuitem", { name: "Done" }));
  }

  it("keeps the draft, list preference and filters when switching views", async () => {
    const user = userEvent.setup();
    const query = `?show=all&status=todo&agent=${ADA.id}&project=proj-1`;
    const otherAgent = task(24, "Other agent", { assignee_agent_id: BO.id, project_id: "proj-1" });
    const otherStatus = task(25, "Other status", { status: "blocked", project_id: "proj-1" });
    const { router } = await tasks({
      ...FULL,
      "tasks.list": () => ({ tasks: [parent, WAITING, otherAgent, otherStatus] }),
    }, `/tasks${query}`);
    const toggle = within(screen.getByRole("group", { name: "Task view" }));
    expect(toggle.getByRole("button", { name: "List" })).toHaveAttribute("aria-pressed", "true");
    const listKey = router.state.location.key;
    await user.click(toggle.getByRole("button", { name: "List" }));
    expect(router.state.location.key).toBe(listKey);
    await user.click(screen.getByRole("button", { name: "All together" }));
    await user.type(screen.getByLabelText("New task"), "Keep writing");
    await user.click(toggle.getByRole("button", { name: "Board" }));
    expect(router.state.location.search).toBe(`${query}&view=board`);
    const boardKey = router.state.location.key;
    await user.click(toggle.getByRole("button", { name: "Board" }));
    expect(router.state.location.key).toBe(boardKey);
    expect(screen.queryByRole("group", { name: "Show the list" })).toBeNull();
    const cards = within(column("Task board")).getAllByRole("link");
    expect(cards).toHaveLength(1);
    expect(cards[0]).toHaveTextContent("Publish the guide");
    expect(cards[0]).toHaveTextContent("High priority · Website");
    expect(cards[0]).toHaveTextContent("Ada");
    expect(screen.getByLabelText("New task")).toHaveValue("Keep writing");
    await user.click(toggle.getByRole("button", { name: "List" }));
    expect(router.state.location.search).toBe(query);
    expect(screen.getByRole("button", { name: "All together" })).toHaveAttribute("aria-pressed", "true");
  });

  it("counts the visible cards, preserves live states and includes Cancelled with finished work", async () => {
    const user = userEvent.setup();
    const { router } = await board([WAITING, FAILED, RUNNING, DONE, cancelled]);
    const headings = () => within(column("Task board")).getAllByRole("heading").map((h) => h.textContent);
    expect(headings()).toEqual(["Backlog 0", "To do 1", "In progress 2", "In review 0", "Blocked 0", "Done 0"]);
    expect(column("Backlog 0")).toHaveTextContent("No tasks here.");
    expect(column("Done 0")).toHaveTextContent("Drop here to finish a task.");
    expect(column("In progress 2")).toHaveTextContent("Running, 3 min");
    expect(column("To do 1")).toHaveTextContent("Waiting on you");
    const filters = within(screen.getByRole("navigation", { name: "Show tasks" }));
    await user.click(filters.getByRole("link", { name: /^Waiting/ }));
    expect(router.state.location.search).toBe("?view=board&show=waiting");
    expect(within(column("Task board")).getAllByRole("link")).toHaveLength(2);
    expect(column("In progress 1")).toHaveTextContent(FAILED.title);
    await user.click(filters.getByRole("link", { name: "Finished" }));
    expect(headings()).toEqual(["Done 1", "Cancelled 1"]);
    expect(column("Done 1")).toHaveTextContent(DONE.title);
    expect(column("Cancelled 1")).toHaveTextContent(cancelled.title);
    await user.click(filters.getByRole("link", { name: "All" }));
    expect(headings()).toHaveLength(7);
    await user.click(screen.getByText("More filters"));
    await user.selectOptions(screen.getByLabelText("Filter by status"), "cancelled");
    expect(headings()).toEqual(["Cancelled 1"]);
    await user.click(within(column("Cancelled 1")).getByRole("link"));
    expect(router.state.location.pathname).toBe(`/tasks/${cancelled.id}`);
  });

  it("ignores a same-column drop and moves a card to the empty Done target under Open", async () => {
    const { updates, router } = await board([{ ...parent, blocked_by: [child.id, cancelled.id] }, child, cancelled]);
    drop(parent, "To do 1");
    expect(updates()).toEqual([]);
    drop(parent, "Done 0");
    await waitFor(() => expect(column("To do 0")).toBeInTheDocument());
    expect(column("Done 0")).not.toHaveTextContent(parent.title);
    expect(updates()).toEqual([{ company_id: expect.any(String), task_id: parent.id, status: "done" }]);
    expect(router.state.location.pathname).toBe("/tasks");
  });

  it("ignores drags from buttons, unrelated payloads and mismatched task IDs", async () => {
    const { updates } = await board([parent]);
    const destination = column("Done 0");
    const external = transfer();
    external.setData("text/plain", parent.id);
    const button = screen.getByRole("button", { name: `Move ${parent.title}` });
    expect(fireEvent.dragStart(button, { dataTransfer: external })).toBe(false);
    expect(external.types).toEqual(["text/plain"]);

    const { dataTransfer } = startDrag(parent);
    fireEvent.dragOver(destination, { dataTransfer: external });
    expect(destination).not.toHaveAttribute("data-target");
    fireEvent.drop(destination, { dataTransfer: external });
    fireEvent.dragOver(destination, { dataTransfer });
    expect(destination).not.toHaveAttribute("data-target");

    const wrong = startDrag(parent).dataTransfer;
    wrong.setData("application/x-zerohead-task", child.id);
    expect(fireEvent.drop(destination, { dataTransfer: wrong })).toBe(true);
    expect(updates()).toEqual([]);
  });

  it("keeps the latest target highlighted and clears it when the drag ends outside the board", async () => {
    await board([parent]);
    const { dataTransfer } = startDrag(parent);
    const first = column("Blocked 0");
    const second = column("Done 0");
    fireEvent.dragOver(first, { dataTransfer });
    fireEvent.dragOver(second, { dataTransfer });
    fireEvent.dragLeave(first, { dataTransfer });
    expect(second).toHaveAttribute("data-target", "true");
    fireEvent.dragEnd(window, { dataTransfer });
    expect(second).not.toHaveAttribute("data-target");
  });

  it.each(["blocked", "done"] as const)("cancels a drag when a live change moves the card to %s", async (status) => {
    const items = [parent];
    const { updates, emit } = await board(items);
    const { dataTransfer } = startDrag(parent);
    const destination = column("In review 0");
    fireEvent.dragOver(destination, { dataTransfer });
    expect(destination).toHaveAttribute("data-target", "true");
    items[0] = { ...parent, status };
    await emit("task.updated", { task: items[0] });
    await waitFor(() => expect(destination).not.toHaveAttribute("data-target"));
    // Returning to the original column must not revive the drag.
    items[0] = parent;
    await emit("task.updated", { task: parent });
    await screen.findByRole("region", { name: "To do 1" });
    fireEvent.dragOver(destination, { dataTransfer });
    expect(destination).not.toHaveAttribute("data-target");
    fireEvent.drop(destination, { dataTransfer });
    expect(updates()).toEqual([]);
  });

  it("announces a keyboard move and focuses the board when Open hides the completed card", async () => {
    const user = userEvent.setup();
    await board([parent]);
    screen.getByRole("button", { name: `Move ${parent.title}` }).focus();
    await user.keyboard("{Enter}");
    await screen.findByRole("menuitem", { name: "Done" });
    await user.keyboard("d{Enter}");
    expect(await screen.findByText("Moved Publish the guide to Done.")).toHaveAttribute("role", "status");
    await waitFor(() => expect(column("Task board")).toHaveFocus());
    expect(screen.getByText("Nothing is open.", { selector: "p" })).toHaveAttribute("role", "status");
  });

  it("announces empty filters and keeps only Cancelled for that explicit status under Open", async () => {
    await board([parent], "&status=cancelled");
    expect(screen.getByText("No task matches these filters.")).toHaveAttribute("role", "status");
    expect(within(column("Task board")).getAllByRole("heading")).toHaveLength(1);
    expect(column("Cancelled 0")).toBeInTheDocument();
  });

  it("moves by keyboard without navigating and restores focus on the moved card", async () => {
    const user = userEvent.setup();
    const { updates } = await board([parent]);
    const trigger = () => screen.getByRole("button", { name: `Move ${parent.title}` });
    trigger().focus();
    await user.keyboard("{Enter}");
    await screen.findByRole("menuitem", { name: "In progress" });
    await user.keyboard("{Home}{Enter}");
    await waitFor(() => expect(column("In progress 1")).toHaveTextContent(parent.title));
    expect(updates()[0]).toMatchObject({ task_id: parent.id, status: "in_progress" });
    await waitFor(() => expect(trigger()).toHaveFocus());
  });

  it("rejects an open blocker outside the filter before prompting or updating", async () => {
    const { updates } = await board([{ ...parent, blocked_by: [NOBODY.id] }, child, grandchild, NOBODY], "&project=proj-1");
    drop(parent, "Done 0");
    expect(screen.getByRole("alert")).toHaveTextContent(/blocked by #17.*December changelog/);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(updates()).toEqual([]);
    expect(column("To do 1")).toHaveTextContent(parent.title);
  });

  it("re-announces identical errors, allows dismissal and clears errors on a filter change", async () => {
    const user = userEvent.setup();
    await board([{ ...parent, blocked_by: [NOBODY.id] }, NOBODY]);
    drop(parent, "Done 0");
    const first = screen.getByRole("alert");
    drop(parent, "Done 0");
    expect(screen.getByRole("alert")).not.toBe(first);
    await user.click(screen.getByRole("button", { name: "Dismiss error" }));
    expect(screen.queryByRole("alert")).toBeNull();
    drop(parent, "Done 0");
    expect(screen.getByRole("alert")).toBeInTheDocument();
    await user.click(screen.getByText("More filters"));
    await user.selectOptions(screen.getByLabelText("Filter by project"), "proj-1");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("only allows an internal open blocker to close with its parent", async () => {
    const user = userEvent.setup();
    const { updates } = await board([{ ...parent, blocked_by: [grandchild.id] }, child, grandchild], "&project=proj-1");
    drop(parent, "Done 0");
    await user.click(await screen.findByRole("button", { name: "Complete this task only" }));
    expect(screen.getByRole("alert")).toHaveTextContent("blocked by #22");
    expect(updates()).toEqual([]);
    await moveToDone();
    await user.click(await screen.findByRole("button", { name: "Complete this task and open subtasks" }));
    await waitFor(() => expect(updates()).toEqual([
      expect.objectContaining({ task_id: parent.id, status: "done", include_subtasks: true }),
    ]));
  });

  it("rejects internal blockers on an older server", async () => {
    const { updates } = await board([{ ...parent, blocked_by: [grandchild.id] }, child, grandchild], "", {}, 47);
    drop(parent, "Done 0");
    expect(screen.getByRole("alert")).toHaveTextContent("blocked by #22");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(updates()).toEqual([]);
  });

  it("keeps a chat blocker outside a supported cascade", async () => {
    const chat = { ...child, kind: "chat" as const, status: "todo" as const };
    const { updates } = await board([{ ...parent, blocked_by: [chat.id] }, chat, { ...grandchild, parent_task_id: parent.id }]);
    drop(parent, "Done 0");
    expect(screen.getByRole("alert")).toHaveTextContent("blocked by #21");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(updates()).toEqual([]);
  });

  it("checks a descendant's external blockers when completing the whole subtree", async () => {
    const user = userEvent.setup();
    const { updates } = await board([parent, child, { ...grandchild, blocked_by: [NOBODY.id] }, NOBODY]);
    drop(parent, "Done 0");
    await user.click(await screen.findByRole("button", { name: "Complete this task and open subtasks" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Task #22 is blocked by #17");
    expect(updates()).toEqual([]);
  });

  it("keeps the card and enables retry if the server reports a new blocker", async () => {
    const { updates } = await board([parent], "", {
      "tasks.update": () => { throw new RpcFailure("conflict", "Blocked by open task #24."); },
    });
    await moveToDone();
    expect(await screen.findByRole("alert")).toHaveTextContent("Blocked by open task #24.");
    expect(updates()).toHaveLength(1);
    expect(within(column("To do 1")).getByRole("button", { name: /Move/ })).toBeEnabled();
    expect(column("Done 0")).not.toHaveTextContent(parent.title);
  });

  it.each([true, false])("asks about recursive open descendants outside the filter (include_subtasks %s)", async (include) => {
    const user = userEvent.setup();
    const { updates } = await board([parent, child, grandchild], "&project=proj-1");
    if (include) drop(parent, "Done 0");
    else await moveToDone();
    const dialog = await screen.findByRole("dialog", { name: "Mark as done?" });
    expect(updates()).toEqual([]);
    await user.click(within(dialog).getByRole("button", {
      name: include ? "Complete this task and open subtasks" : "Complete this task only",
    }));
    await waitFor(() => expect(updates()[0]).toMatchObject({ task_id: parent.id, status: "done", include_subtasks: include }));
  });

  it("keeps a team card in place while pending and recovers from a failed drop", async () => {
    const assigned = { ...parent, assignee_agent_id: null, assignee_team_id: "design" };
    const { sockets, updates } = await board([assigned], "", {
      "teams.list": () => ({ teams: [{ id: "design", name: "Design", created_at: 1, updated_at: 1 }] }),
      "tasks.update": () => NEVER_ANSWERED,
    });
    expect(column("To do 1")).toHaveTextContent("Design");
    drop(assigned, "In review 0");
    const button = await screen.findByRole("button", { name: /Move Publish/ });
    await waitFor(() => expect(button).toBeDisabled());
    expect(button).toHaveTextContent("Moving");
    expect(button.closest("li")).toHaveAttribute("aria-busy", "true");
    drop(assigned, "Done 0");
    expect(updates()).toHaveLength(1);
    const socket = sockets[0]!;
    const request = socket.sent.find((frame) => frame.method === "tasks.update")!;
    await act(async () => socket.replyError(request.id, "internal", "Could not save changes."));
    expect(await screen.findByRole("alert")).toHaveTextContent("Could not save changes.");
    expect(button).toBeEnabled();
    expect(button.closest("li")).toHaveAttribute("aria-busy", "false");
    expect(column("To do 1")).toContainElement(button);
  });

  it("checks again if a blocker arrives while confirming", async () => {
    const user = userEvent.setup();
    const items = [parent, child, grandchild, NOBODY];
    const { emit, updates } = await board(items);
    drop(parent, "Done 0");
    const dialog = await screen.findByRole("dialog");
    items[0] = { ...parent, title: "Publish later", blocked_by: [NOBODY.id] };
    await emit("task.updated", { task: items[0] });
    await within(dialog).findByText("Publish later");
    await user.click(within(dialog).getByRole("button", { name: "Complete this task and open subtasks" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("blocked by #17");
    expect(updates()).toEqual([]);
  });

  it("leaves cascade controls and fields off an older computer", async () => {
    const user = userEvent.setup();
    const { updates } = await board([parent, child, grandchild], "", {}, 47);
    drop(parent, "Done 0");
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.queryByRole("button", { name: /and open subtasks/ })).toBeNull();
    await user.click(dialog.getByRole("button", { name: "Complete this task only" }));
    await waitFor(() => expect(updates()).toHaveLength(1));
    expect(updates()[0]).not.toHaveProperty("include_subtasks");
  });

  it("cancels completion without writing", async () => {
    const user = userEvent.setup();
    const { updates } = await board([parent, child, grandchild]);
    await moveToDone();
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(updates()).toEqual([]);
    expect(column("To do 1")).toHaveTextContent(parent.title);
  });
});
