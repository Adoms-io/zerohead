import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Agent, Approval, Run, Task } from "../api/types";
import { renderHook } from "@testing-library/react";
import { useAgentsStateAttribute } from "../lib/useAgentsState";
import { ADA, renderInShell } from "../test/harness";

const ROUTES = [
  { index: true, element: <div>Home page</div> },
  { path: "tasks", element: <div>Tasks page</div> },
  { path: "agents", element: <div>Team page</div> },
  { path: "approvals", element: <div>Approvals page</div> },
  { path: "runs", element: <div>Runs page</div> },
];

const BO: Agent = { ...ADA, id: "agent-2", name: "Bo", title: "Designer" };
const CY: Agent = {
  ...ADA,
  id: "agent-3",
  name: "Cy",
  title: "Researcher",
  budget_blocked: true,
  holds: [{ type: "budget_reached", budget_id: "b-cy", scope: "agent" }],
};

function task(id: string, status: Task["status"], title = `Task ${id}`): Task {
  return {
    id,
    number: Number(id.replace(/\D/g, "")) || 1,
    title,
    description: "",
    status,
    kind: "work",
    priority: "medium",
    project_id: null,
    assignee_agent_id: null,
    parent_task_id: null,
    created_by: "user",
    checkout_run_id: null,
    blocked_by: [],
    status_version: 1,
    created_at: 1,
    updated_at: 1,
  };
}

const RUNNING: Run = {
  id: "run-1",
  agent_id: BO.id,
  task_id: "t1",
  status: "running",
  started_at: Date.now() - 120_000,
  finished_at: null,
  exit_code: null,
  error: null,
  session_id: null,
  result_text: null,
  input_tokens: null,
  output_tokens: null,
  cost_e7: null,
  created_at: Date.now() - 120_000,
  updated_at: Date.now(),
};

const APPROVAL: Approval = {
  id: "ap-1",
  kind: "risky_step",
  title: "Run the migration",
  details: "",
  agent_id: ADA.id,
  run_id: "run-0",
  task_id: null,
  blocked_task: false,
  status: "pending",
  decided_by: null,
  decided_at: null,
  reason: null,
  created_at: 1,
  updated_at: 1,
};

afterEach(() => {
  window.localStorage.clear();
  document.documentElement.removeAttribute("data-agents-state");
});

describe("the app shell", () => {
  it("marks the current item and shows each section's count", async () => {
    await renderInShell({
      entry: "/tasks",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO, CY] }),
        "tasks.list": () => ({ tasks: [task("t1", "todo"), task("t2", "in_progress"), task("t3", "done")] }),
        "memory.list": () => ({
          pages: [{ path: "a.md", title: "A", size: 1, updated_at: 1 }],
        }),
        "approvals.list": () => ({ approvals: [APPROVAL] }),
        "runs.list": (p) => ({ runs: p.unseen_failed ? [] : [RUNNING] }),
      },
    });
    const nav = screen.getByRole("navigation", { name: "Main navigation" });
    const tasks = await within(nav).findByRole("link", { name: "Tasks 2 open tasks" });
    expect(tasks).toHaveAttribute("aria-current", "page");
    expect(within(nav).getByRole("link", { name: /^Home/ })).not.toHaveAttribute("aria-current");
    // Home counts what needs the owner: Ada's approval and Cy's budget. Amber, and said in words.
    const home = await within(nav).findByRole("link", { name: "Home 2 things need you" });
    const digit = within(home).getByTestId("needs-count-desktop");
    expect(digit).toHaveAttribute("data-you", "true");
    // The digit is for the eye; the words are visually hidden text that is part of the name.
    expect(digit).toHaveAttribute("aria-hidden", "true");
    expect(digit).not.toHaveAttribute("aria-label");
    expect(within(nav).getByRole("link", { name: "Team 3 agents" })).toBeInTheDocument();
    expect(within(nav).getByRole("link", { name: "Memory 1 page" })).toBeInTheDocument();
    expect(document.documentElement).toHaveAttribute("data-agents-state", "needs");
  });

  it("says what each agent does now, with its face, and draws the running line", async () => {
    await renderInShell({
      entry: "/tasks",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA, BO, CY] }),
        "tasks.list": () => ({ tasks: [task("t1", "in_progress", "Redesign the invoice email")] }),
        "approvals.list": () => ({ approvals: [APPROVAL] }),
        "runs.list": (p) => ({ runs: p.unseen_failed ? [] : [RUNNING] }),
      },
    });
    const [list] = await screen.findAllByRole("list", { name: "Agents" });
    const ada = await within(list!).findByRole("link", { name: /Ada/ });
    expect(ada).toHaveTextContent("Waiting on you");
    expect(ada.querySelector(".face")).toHaveAttribute("data-ring", "you");
    const bo = within(list!).getByRole("link", { name: /Bo/ });
    await waitFor(() => expect(bo).toHaveTextContent("Redesign the invoice email"));
    expect(bo.querySelector(".face")).toHaveAttribute("data-ring", "working");
    const cy = within(list!).getByRole("link", { name: /Cy/ });
    expect(cy).toHaveTextContent("Held, budget used up");

    const line = document.querySelector(".runline")!;
    expect(line).toHaveAttribute("data-tone", "amber");
    expect(line).toHaveAttribute("data-running", "true");
    expect(document.querySelector(".mark")).toHaveAttribute("data-running", "true");
  });

  it("is quiet and still when nothing applies", async () => {
    await renderInShell({
      entry: "/tasks",
      routes: ROUTES,
      handlers: { "agents.list": () => ({ agents: [ADA] }) },
    });
    const [list] = await screen.findAllByRole("list", { name: "Agents" });
    expect(await within(list!).findByRole("link", { name: /Ada/ })).toHaveTextContent("Staff Engineer, idle");
    await waitFor(() => expect(document.documentElement).toHaveAttribute("data-agents-state", "quiet"));
    const line = document.querySelector(".runline")!;
    expect(line).toHaveAttribute("data-tone", "still");
    expect(line).not.toHaveAttribute("data-running");
    expect(screen.queryByTestId("needs-count-desktop")).toBeNull();
  });

  it("finds current work and navigates by keyboard without exposing unavailable screens", async () => {
    const user = userEvent.setup();
    await renderInShell({
      entry: "/tasks",
      routes: ROUTES,
      serverApiLevel: 3,
      handlers: {
        "tasks.list": () => ({ tasks: [task("t1", "in_progress", "Review invoices")] }),
      },
    });
    const nav = screen.getByRole("navigation", { name: "Main navigation" });
    await within(nav).findByRole("link", { name: "Tasks 1 open task" });
    expect(within(nav).getByRole("link", { name: "Runs" })).toHaveAttribute("href", "/runs");
    await user.keyboard("{Control>}k{/Control}");
    const dialog = await screen.findByRole("dialog", { name: "Search workspace" });
    const search = within(dialog).getByRole("searchbox");
    expect(search).toHaveFocus();
    expect(within(dialog).queryByText("Skills")).toBeNull();
    expect(within(dialog).queryByText("Chat")).toBeNull();
    await user.type(search, "INVOICE");
    expect(within(dialog).getByRole("link")).toHaveAttribute("href", "/tasks/t1");
    await user.clear(search);
    await user.type(search, "runs");
    await user.keyboard("{Tab}{Enter}");
    expect(await screen.findByText("Runs page")).toBeVisible();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("opens the real task form from the workspace bar", async () => {
    const user = userEvent.setup();
    await renderInShell({ entry: "/agents", routes: ROUTES, handlers: {} });
    const trigger = screen.getByRole("button", { name: "New task" });
    await user.click(trigger);
    const dialog = await screen.findByRole("dialog", { name: "New task" });
    expect(within(dialog).getByLabelText("Title")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(trigger).toHaveFocus();
    await user.keyboard("{Control>}k{/Control}");
    expect(await screen.findByRole("searchbox")).toHaveFocus();
    await user.keyboard("{Escape}");
    expect(trigger).toHaveFocus();
  });

  it("opens More by keyboard, in order, and goes where an item points", async () => {
    const user = userEvent.setup();
    const { router } = await renderInShell({ entry: "/tasks", routes: ROUTES, handlers: {} });
    const more = screen.getAllByRole("button", { name: "More" })[0]!;
    more.focus();
    await user.keyboard("{Enter}");
    const menu = await screen.findByRole("menu");
    // Runs has its own shortcut in the sidebar and the directory.
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual([
      "Projects",
      "Spending",
      "Connectors",
      "Activity",
      "Approvals",
      "Settings",
    ]);
    await waitFor(() => expect(within(menu).getByRole("menuitem", { name: "Projects" })).toHaveFocus());
    await user.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}");
    expect(within(menu).getByRole("menuitem", { name: "Approvals" })).toHaveFocus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(router.state.location.pathname).toBe("/approvals"));
    expect(await screen.findByText("Approvals page")).toBeInTheDocument();
  });

  it("closes More with Escape and gives focus back to its button", async () => {
    const user = userEvent.setup();
    await renderInShell({ entry: "/tasks", routes: ROUTES, handlers: {} });
    const more = screen.getAllByRole("button", { name: "More" })[0]!;
    more.focus();
    await user.keyboard("{Enter}");
    expect(await screen.findByRole("menu")).toBeInTheDocument();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(more).toHaveFocus();
    expect(more).toHaveAttribute("aria-expanded", "false");
  });

  it("starts with a skip link to the content", async () => {
    await renderInShell({ entry: "/tasks", routes: ROUTES, handlers: {} });
    const skip = screen.getByRole("link", { name: "Skip to content" });
    expect(skip).toHaveAttribute("href", "#content");
    expect(document.getElementById("content")?.tagName).toBe("MAIN");
  });

  it("counts the setup steps left and lists them with a link each", async () => {
    const user = userEvent.setup();
    await renderInShell({ entry: "/tasks", routes: ROUTES, handlers: {} });
    const left = await screen.findByRole("button", { name: "4 setup steps left" });
    await user.click(left);
    const dialog = await screen.findByRole("dialog", { name: "Setup" });
    expect(within(dialog).getByText("Add an agent")).toBeInTheDocument();
    expect(within(dialog).getAllByRole("link").map((a) => a.getAttribute("href"))).toEqual([
      "/agents",
      "/tasks",
      "/memory/new",
      "/settings/notifications",
    ]);
    await user.click(within(dialog).getByRole("button", { name: "Not now" }));
    expect(within(dialog).getByText("Turn on notifications in this browser").closest("li")).toHaveTextContent("Done");
    await user.keyboard("{Escape}");
    expect(await screen.findByRole("button", { name: "3 setup steps left" })).toBeInTheDocument();
    expect(window.localStorage.getItem("zerohead.setup.notifications_dismissed")).toBe("1");
  });

  it("shows no setup steps once each is done", async () => {
    window.localStorage.setItem("zerohead.setup.notifications_dismissed", "1");
    await renderInShell({
      entry: "/tasks",
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "tasks.list": () => ({ tasks: [task("t1", "todo")] }),
        "memory.list": () => ({ pages: [{ path: "a.md", title: "A", size: 1, updated_at: 1 }] }),
      },
    });
    await screen.findByRole("link", { name: "Team 1 agent" });
    expect(screen.queryByRole("button", { name: /setup steps? left/ })).toBeNull();
  });
});

describe("data-agents-state", () => {
  it("is set from the state, removed without one, and removed on unmount", () => {
    const root = document.documentElement;
    const { rerender, unmount } = renderHook(
      ({ state }: { state: "needs" | "quiet" | null }) => useAgentsStateAttribute(state),
      { initialProps: { state: "needs" as "needs" | "quiet" | null } },
    );
    expect(root).toHaveAttribute("data-agents-state", "needs");
    rerender({ state: "quiet" });
    expect(root).toHaveAttribute("data-agents-state", "quiet");
    rerender({ state: null });
    expect(root).not.toHaveAttribute("data-agents-state");
    rerender({ state: "needs" });
    unmount();
    expect(root).not.toHaveAttribute("data-agents-state");
  });
});
