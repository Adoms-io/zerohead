import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Approval, Run, RunEvent, RunLogEntry, Task, TaskComment } from "../api/types";
import { ADA, NEVER_ANSWERED, renderInShell, type RpcHandlers } from "../test/harness";
import { TaskDetailPage } from "./TaskDetailPage";

const ROUTES = [
  { path: "tasks/:taskId", element: <TaskDetailPage /> },
  { path: "tasks", element: <div>Tasks list</div> },
  { path: "runs/:runId", element: <div>Run page</div> },
  { path: "approvals/:approvalId", element: <div>Approval page</div> },
  { path: "memory/page/*", element: <div>Memory page</div> },
];

const NOW = Date.now();
const MIN = 60_000;

const TASK: Task = {
  id: "task-14",
  number: 14,
  title: "Fix the login redirect",
  description: "The login redirect loops when the session cookie has expired. Fix it and add a test.",
  status: "in_progress",
  kind: "work",
  priority: "medium",
  project_id: "proj-1",
  assignee_agent_id: ADA.id,
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  blocked_by: [],
  status_version: 1,
  created_at: NOW - 60 * MIN,
  updated_at: NOW - 5 * MIN,
};

function run(id: string, status: Run["status"], extra: Partial<Run> = {}): Run {
  return {
    id,
    agent_id: ADA.id,
    task_id: TASK.id,
    status,
    started_at: NOW - 20 * MIN,
    finished_at: status === "running" || status === "queued" ? null : NOW - 8 * MIN,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: NOW - 20 * MIN,
    updated_at: NOW - 8 * MIN,
    ...extra,
  };
}

function entries(events: RunEvent[], from = NOW - 19 * MIN): RunLogEntry[] {
  return events.map((event, i) => ({ seq: i + 1, at: from + i * MIN, event }));
}

function approval(extra: Partial<Approval> = {}): Approval {
  return {
    id: "ap-1",
    kind: "risky_step",
    title: "Run the database migration",
    details:
      "It adds an expiry time to sessions, which is what stops the loop. It changes the production database, so it needs your approval.\n\n```sh\nsqlx migrate run --source migrations/\n```",
    agent_id: ADA.id,
    run_id: "run-1",
    task_id: TASK.id,
    blocked_task: true,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    created_at: NOW - 12 * MIN,
    updated_at: NOW - 12 * MIN,
    ...extra,
  };
}

const call = (name: string, summary = ""): RunEvent => ({ type: "tool_call", name, summary });
const result = (name: string, ok = true): RunEvent => ({ type: "tool_result", name, ok, summary: "raw output" });

const BASE: RpcHandlers = {
  "agents.list": () => ({ agents: [ADA] }),
  "tasks.get": () => ({ task: TASK }),
  "tasks.list": () => ({ tasks: [TASK] }),
  "tasks.comments": () => ({ comments: [] }),
  "runs.list": () => ({ runs: [] }),
  "projects.list": () => ({
    projects: [{ id: "proj-1", name: "Website", path: "/work/site", environment: "local", created_at: 1, updated_at: 1 }],
  }),
};

afterEach(() => {
  window.localStorage.clear();
});

async function page(handlers: RpcHandlers = {}, serverApiLevel?: number) {
  return renderInShell({
    entry: "/tasks/task-14",
    routes: ROUTES,
    handlers: { ...BASE, ...handlers },
    ...(serverApiLevel !== undefined ? { serverApiLevel } : {}),
  });
}

const happened = () => screen.getByRole("region", { name: "What happened" });
const lines = () => within(happened()).getAllByRole("listitem").map((li) => li.textContent);

describe("One task", () => {
  it("says what is loading", async () => {
    await page({ "tasks.get": () => NEVER_ANSWERED });
    expect(screen.getByText("Loading task…")).toBeInTheDocument();
  });

  it("shows the crumb, the title, who has it, its state, the project, and what the owner wrote", async () => {
    await page();
    expect(await screen.findByRole("heading", { level: 1, name: "Fix the login redirect" })).toBeInTheDocument();
    const main = screen.getByRole("main");
    expect(within(main).getByRole("link", { name: "Tasks" })).toHaveAttribute("href", "/tasks");
    expect(main).toHaveTextContent("Tasks / 14");
    const meta = main.querySelector(".meta-row")!;
    expect(meta).toHaveTextContent("Ada");
    expect(meta).toHaveTextContent("In progress");
    expect(meta).toHaveTextContent("Website");
    // A task has no budget of its own: no "of $2.00", and no cost with nothing reported.
    expect(meta).not.toHaveTextContent("$");
    await waitFor(() => expect(lines()).toHaveLength(1));
    expect(lines()[0]).toContain(
      "You wrote: The login redirect loops when the session cookie has expired. Fix it and add a test.",
    );
    // Nothing has run: it says so, and there is no raw log to show.
    expect(screen.getByText("No run has worked on this task yet.")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Show the raw log" })).toBeNull();
  });

  it("says a run going in sentences, the call going on as it happens, and links the raw log", async () => {
    const live = run("run-1", "running");
    await page({
      "runs.list": () => ({ runs: [live] }),
      "runs.log": () => ({
        entries: entries([
          { type: "started", pid: 4242 },
          { type: "session", id: "ebfa163b-7a3d" },
          call("mcp__zerohead__memory_read", "knowledge/login-flow.md"),
          result("mcp__zerohead__memory_read"),
          { type: "text", text: "Found the cause: an expired session cookie is never cleared." },
          call("Edit", "/work/site/src/auth/session.rs"),
          result("Edit"),
          { type: "usage", input_tokens: 10, output_tokens: 3, cost_e7: 380_000 },
          { type: "stderr", line: "warning: unused variable" },
          call("Bash", "cargo test"),
        ]),
      }),
      "memory.list": () => ({ pages: [{ path: "knowledge/login-flow.md", title: "Login flow" }] }),
    });
    const list = within(await screen.findByRole("region", { name: "What happened" }));
    expect(await list.findByText(/started working\./)).toBeInTheDocument();
    expect(await list.findByText("Found the cause: an expired session cookie is never cleared.")).toBeInTheDocument();
    expect(list.getByRole("link", { name: "Login flow" })).toHaveAttribute("href", "/memory/page/knowledge/login-flow.md");
    expect(list.getByText("src/auth/session.rs")).toBeInTheDocument();
    // The call going on is the live step, last, with "now" for its time.
    const items = list.getAllByRole("listitem");
    const last = items[items.length - 1]!;
    expect(last).toHaveTextContent("now");
    expect(last).toHaveTextContent("Running the tests.");
    expect(last).toHaveAttribute("data-tone", "live");
    // Never raw output, event names, pids, sessions, usage or stderr.
    expect(happened()).not.toHaveTextContent(/4242|ebfa163b|usage|stderr|unused variable|raw output|tool_call/i);
    expect(screen.getByRole("main").querySelector(".meta-row")).toHaveTextContent("Running, 20 min");
    expect(screen.getByRole("link", { name: "Show the raw log" })).toHaveAttribute("href", "/runs/run-1");
    // The files changed and the pages read are a click away.
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "1 file changed" }));
    expect(within(screen.getByRole("main")).getAllByText("src/auth/session.rs").length).toBeGreaterThan(0);
    await user.click(screen.getByRole("button", { name: "1 memory page read" }));
    expect(screen.getAllByRole("link", { name: "Login flow" }).length).toBeGreaterThan(1);
  });

  it("says Working while a live run has nothing it can say", async () => {
    await page({
      "runs.list": () => ({ runs: [run("run-1", "running")] }),
      "runs.log": () => ({ entries: entries([{ type: "started", pid: 1 }]) }),
    });
    const list = within(await screen.findByRole("region", { name: "What happened" }));
    await waitFor(() => expect(list.getAllByRole("listitem").pop()).toHaveTextContent("Working."));
  });

  it("is finished: how it ended, what it cost, the answer it gave, and the comments in time", async () => {
    const comments: TaskComment[] = [
      { id: "c1", task_id: TASK.id, author: "user", body: "Please check the logout too.", created_at: NOW - 15 * MIN },
      { id: "c2", task_id: TASK.id, author: `agent:${ADA.id}`, body: "Logout is fine.", created_at: NOW - 10 * MIN },
    ];
    await page({
      "tasks.comments": () => ({ comments }),
      "runs.list": () => ({ runs: [run("run-1", "succeeded", { cost_e7: 3_800_000 })] }),
      "runs.log": () => ({
        entries: entries([
          call("Bash", "cargo test"),
          result("Bash"),
          { type: "text", text: "All 14 tests pass." },
          { type: "finished", outcome: "succeeded", exit_code: 0, result_text: "All 14 tests pass.", error: null },
        ]),
      }),
      "costs.by_task": () => ({ rows: [{ task_id: TASK.id, cost_e7: 3_800_000, unpriced: false }] }),
    });
    await screen.findByText("Finished. Cost $0.38.");
    const text = within(happened()).getAllByRole("listitem").map((li) => li.textContent ?? "");
    const at = (needle: string) => text.findIndex((t) => t.includes(needle));
    expect(at("Ada started working.")).toBeLessThan(at("Ran the tests."));
    expect(at("Please check the logout too.")).toBeGreaterThan(at("Ada started working."));
    expect(at("Ada commented: Logout is fine.")).toBeGreaterThan(at("Please check the logout too."));
    expect(at("All 14 tests pass.")).toBeGreaterThan(-1);
    // The answer is said once.
    expect(text.filter((t) => t.includes("All 14 tests pass."))).toHaveLength(1);
    expect(screen.getByRole("main").querySelector(".meta-row")).toHaveTextContent("$0.38 so far");
    expect(within(happened()).queryByText("Working.")).toBeNull();
  });

  it("is failed: how it failed, plainly, and opening the task marks the failed run seen", async () => {
    let seen = 0;
    await page({
      "runs.list": () => ({
        runs: [run("run-1", "failed", { error: "exited with code 1: no space left on device" })],
      }),
      "runs.mark_seen": () => {
        seen += 1;
        return { run: run("run-1", "failed", { seen_at: NOW }) };
      },
      "runs.log": () => ({
        entries: entries([
          call("Bash", "make"),
          result("Bash", false),
          { type: "finished", outcome: "failed", exit_code: 1, result_text: null, error: "exited with code 1: no space left on device" },
        ]),
      }),
    });
    await screen.findByText(
      "Failed. Exited with code 1: no space left on device. It will not be retried automatically.",
    );
    expect(happened()).toHaveTextContent("Built the project. It did not work.");
    await waitFor(() => expect(seen).toBe(1));
  });

  it("is waiting on an approval: the reason, the exact command, Approve and Look first", async () => {
    const user = userEvent.setup();
    await page({
      "approvals.list": () => ({ approvals: [approval()] }),
      "runs.list": () => ({ runs: [run("run-1", "succeeded")] }),
      "runs.log": () => ({
        entries: entries([
          call("mcp__zerohead__approval_request", "Run the database migration"),
          result("mcp__zerohead__approval_request"),
          { type: "finished", outcome: "succeeded", exit_code: 0, result_text: null, error: null },
        ]),
      }),
    });
    const card = await screen.findByRole("region", { name: "Waiting on you" });
    expect(card).toHaveTextContent("Ada asks: Run the database migration.");
    expect(card).toHaveTextContent("It adds an expiry time to sessions, which is what stops the loop.");
    expect(card.querySelector("pre")).toHaveTextContent("sqlx migrate run --source migrations/");
    expect(within(card).getByRole("link", { name: "Look first" })).toHaveAttribute("href", "/approvals/ap-1");
    expect(screen.getByRole("main").querySelector(".meta-row")).toHaveTextContent("Waiting on you");
    // The approval is said once in "What happened", with its answer to come.
    await waitFor(() =>
      expect(within(happened()).getAllByText(/Asked you to approve: Run the database migration\./)).toHaveLength(1),
    );
    expect(happened()).toHaveTextContent("Waiting for you.");
    // Approve opens the app's confirmation; nothing is decided by the card.
    await user.click(within(card).getByRole("button", { name: "Approve" }));
    const dialog = await screen.findByRole("dialog", { name: "Approve this request?" });
    expect(within(dialog).getByRole("button", { name: "Confirm approval" })).toBeInTheDocument();
  });

  it("decides nothing by itself", async () => {
    const { calls } = await page({ "approvals.list": () => ({ approvals: [approval()] }) });
    await screen.findByRole("region", { name: "Waiting on you" });
    expect(calls.some((c) => c.method === "approvals.decide")).toBe(false);
    expect(calls.some((c) => c.method === "agents.run_now")).toBe(false);
  });

  it("writes to the agent from the box at the bottom, through the comment method, and nothing more", async () => {
    const user = userEvent.setup();
    const sent: Array<Record<string, unknown>> = [];
    const { calls } = await page({
      "tasks.comment": (p) => {
        sent.push(p);
        return {
          comment: { id: "c-new", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
        };
      },
    });
    const box = await screen.findByLabelText("Write to Ada about this task");
    expect(screen.getByText("Sending this wakes Ada.")).toBeInTheDocument();
    // An empty box sends nothing.
    await user.click(screen.getByRole("button", { name: "Send to Ada" }));
    expect(screen.getByRole("alert")).toHaveTextContent("Write something before sending.");
    await user.type(box, "Please add a test.");
    await user.click(screen.getByRole("button", { name: "Send to Ada" }));
    await waitFor(() => expect(sent).toEqual([expect.objectContaining({ task_id: "task-14", body: "Please add a test." })]));
    await waitFor(() => expect(box).toHaveValue(""));
    expect(calls.filter((c) => c.method === "agents.run_now")).toHaveLength(0);
  });

  it("keeps every other control under Details", async () => {
    await page();
    await screen.findByRole("heading", { level: 1, name: "Fix the login redirect" });
    const details = screen.getByText("Details", { selector: "summary" }).closest("details")!;
    expect(details).not.toHaveAttribute("open");
    expect(within(details).getByLabelText("Title")).toHaveValue("Fix the login redirect");
    expect(within(details).getByLabelText("Description")).toBeInTheDocument();
    expect(within(details).getByLabelText("Status")).toBeInTheDocument();
    expect(within(details).getByLabelText("Assignee")).toBeInTheDocument();
    expect(within(details).getByLabelText("Project")).toBeInTheDocument();
    expect(within(details).getByRole("button", { name: "Run Ada on this task" })).toBeInTheDocument();
  });

  it("leaves the cost out on a computer that cannot say, and does not ask", async () => {
    let asked = 0;
    await page(
      {
        "runs.list": () => ({ runs: [run("run-1", "succeeded", { cost_e7: 3_800_000 })] }),
        "costs.by_task": () => {
          asked += 1;
          return { rows: [] };
        },
      },
      2,
    );
    await screen.findByRole("heading", { level: 1, name: "Fix the login redirect" });
    expect(screen.getByRole("main").querySelector(".meta-row")).not.toHaveTextContent("so far");
    expect(asked).toBe(0);
  });

  it("shows a long message shortened, with the whole text a click away", async () => {
    const user = userEvent.setup();
    const long = `${"The cause is in the session module. ".repeat(8)}That is all.`;
    await page({
      "runs.list": () => ({ runs: [run("run-1", "succeeded")] }),
      "runs.log": () => ({ entries: entries([{ type: "text", text: long }]) }),
    });
    const show = await screen.findByRole("button", { name: "Show all" });
    expect(show).toHaveAttribute("aria-expanded", "false");
    await user.click(show);
    expect(await screen.findByText(long)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Show less" })).toHaveAttribute("aria-expanded", "true");
  });
});
