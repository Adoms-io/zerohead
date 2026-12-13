import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Approval, Run, RunEvent, RunLogEntry, Task, TaskComment } from "../api/types";
import { ADA, NEVER_ANSWERED, renderInShell, type RpcHandlers } from "../test/harness";
import { whatHappened } from "../lib/whatHappened";
import { TaskDetailPage } from "./TaskDetailPage";

// Counts how often the history is described (a streamed event may, typing in the box may not).
vi.mock("../lib/whatHappened", async (original) => {
  const real = await original<typeof import("../lib/whatHappened")>();
  return { ...real, whatHappened: vi.fn(real.whatHappened) };
});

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

async function page(handlers: RpcHandlers = {}, serverApiLevel?: number, entry = "/tasks/task-14") {
  return renderInShell({
    entry,
    routes: ROUTES,
    handlers: { ...BASE, ...handlers },
    ...(serverApiLevel !== undefined ? { serverApiLevel } : {}),
  });
}

/** The map of rounds (the right rail from 1100 px, the History row below it). */
const rail = () => screen.getByRole("complementary", { name: "What happened" });
const roundButtons = () => within(rail()).getAllByRole("button").filter((b) => b.classList.contains("round"));
/** The shown round's fold: what its runs did and said. */
const fold = () => screen.getByRole("main").querySelector<HTMLDetailsElement>("details.round-fold")!;
/** The passages of the fold, each with what is under it (a closed fold's lines are in the page too). */
const lines = () => Array.from(fold().querySelectorAll(":scope > ol.story > li")).map((li) => li.textContent ?? "");
/** The one thing that matters now, under the state line (the live step, a failure, a run waiting to start). */
const lead = () => screen.getByRole("region", { name: "Now" });
const answer = () => screen.getByRole("region", { name: "Answer" });
const meta = () => screen.getByRole("main").querySelector<HTMLElement>(".state-line")!;

describe("One task", () => {
  it("says what is loading", async () => {
    await page({ "tasks.get": () => NEVER_ANSWERED });
    expect(screen.getByText("Loading task…")).toBeInTheDocument();
  });

  it("shows the crumb, the title, the state line, and with nothing run what the owner asked", async () => {
    await page();
    expect(await screen.findByRole("heading", { level: 1, name: "Fix the login redirect" })).toBeInTheDocument();
    const main = screen.getByRole("main");
    expect(within(main).getByRole("link", { name: "Tasks" })).toHaveAttribute("href", "/tasks");
    expect(main).toHaveTextContent("Tasks / 14");
    expect(meta()).toHaveTextContent("In progress");
    expect(meta()).toHaveTextContent("Ada");
    expect(meta()).toHaveTextContent("Website");
    // A task has no budget of its own: no "of $2.00", and no cost with nothing reported.
    expect(meta()).not.toHaveTextContent("$");
    // The only round is what the owner wrote; it is shown whole in the middle.
    await waitFor(() => expect(roundButtons()).toHaveLength(1));
    expect(roundButtons()[0]).toHaveTextContent("You: The login redirect loops");
    expect(roundButtons()[0]).toHaveTextContent("No run");
    expect(roundButtons()[0]).toHaveAttribute("aria-current", "true");
    expect(answer()).toHaveTextContent(/You asked at \d\d:\d\d/);
    expect(answer()).toHaveTextContent("The login redirect loops when the session cookie has expired. Fix it and add a test.");
    // Nothing has run: it says so, and there is no raw log to show.
    expect(screen.getByText("No run has worked on this task yet.")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Show the raw log" })).toBeNull();
    expect(screen.getByRole("button", { name: "History · 1 round" })).toHaveAttribute("aria-expanded", "false");
  });

  it("says a run going: who is working, the call going on with the water dot, the fold, and the raw log", async () => {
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
    expect(await screen.findByRole("region", { name: "Now" })).toHaveTextContent("Running the tests.");
    expect(lead().querySelector('.dot[data-tone="alive"]')).not.toBeNull();
    expect(meta()).toHaveTextContent("Ada is working");
    expect(meta().querySelector('.dot[data-tone="alive"]')).not.toBeNull();
    expect(within(meta()).getByRole("button", { name: "Stop" })).toBeInTheDocument();
    // The round is running in the map, its dot water.
    expect(roundButtons()[0]).toHaveTextContent("Ada · working");
    expect(roundButtons()[0]!.querySelector('.dot[data-tone="alive"]')).not.toBeNull();
    // The fold tells what the run did so far, the live step is not a line of it.
    await waitFor(() => expect(fold()).toHaveTextContent("Found the cause: an expired session cookie is never cleared."));
    expect(fold().querySelector("summary")).toHaveTextContent("What Ada did");
    expect(within(fold()).getByRole("link", { name: "Login flow", hidden: true })).toHaveAttribute(
      "href",
      "/memory/page/knowledge/login-flow.md",
    );
    expect(fold()).not.toHaveTextContent("Running the tests.");
    // Never raw output, event names, pids, sessions, usage or stderr.
    expect(screen.getByRole("main")).not.toHaveTextContent(/4242|ebfa163b|stderr|unused variable|raw output|tool_call/i);
    expect(screen.getByRole("link", { name: "Show the raw log" })).toHaveAttribute("href", "/runs/run-1?view=raw");
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "1 file changed" }));
    expect(within(screen.getByRole("main")).getAllByText("src/auth/session.rs").length).toBeGreaterThan(0);
    await user.click(screen.getByRole("button", { name: "1 memory page read" }));
    expect(screen.getAllByRole("link", { name: "Login flow" }).length).toBeGreaterThan(0);
  });

  it("says Working while a live run has nothing it can say", async () => {
    await page({
      "runs.list": () => ({ runs: [run("run-1", "running")] }),
      "runs.log": () => ({ entries: entries([{ type: "started", pid: 1 }]) }),
    });
    expect(await screen.findByRole("region", { name: "Now" })).toHaveTextContent("Working.");
  });

  it("says a run that waits to start, and offers no Stop", async () => {
    await page({ "runs.list": () => ({ runs: [run("run-1", "queued", { started_at: null })] }) });
    expect(await screen.findByRole("region", { name: "Now" })).toHaveTextContent("Ada is waiting to start.");
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("folds what the agent did under what it said; a step that failed has its own line", async () => {
    await page({
      "runs.list": () => ({ runs: [run("run-1", "running")] }),
      "runs.log": () => ({
        entries: entries([
          call("mcp__zerohead__task_get"),
          result("mcp__zerohead__task_get"),
          { type: "text", text: "I will start with the redirect handler." },
          call("Read", "/work/site/src/auth/redirect.rs"),
          result("Read"),
          call("Read", "/work/site/src/auth/session.rs"),
          result("Read"),
          call("Grep", "clear_session"),
          result("Grep"),
          call("Bash", "cargo test"),
          result("Bash", false),
          { type: "text", text: "One test fails." },
        ]),
      }),
    });
    await waitFor(() => expect(fold()).toHaveTextContent("One test fails."));
    expect(fold()).not.toHaveAttribute("open");
    expect(lines()).toHaveLength(3);
    expect(lines()[0]).toMatch(/Ada started working\.Read the task\.$/);
    const did = fold().querySelector<HTMLElement>("details.did")!;
    expect(did.querySelector("summary")).toHaveTextContent("Read 2 files and searched the code.");
    const failed = fold().querySelector('p.did[data-tone="failed"]')!;
    expect(failed).toHaveTextContent("Ran the tests. It did not work.");
    expect(failed.querySelector("svg")).not.toBeNull();
    // Nothing that can be pressed sits inside a line that opens a fold.
    expect(fold().querySelectorAll("details summary a, details summary button")).toHaveLength(0);
  });

  it("asks before it stops a run: the question starts on Go back, and one press sends one cancel", async () => {
    const user = userEvent.setup();
    const { calls } = await page({
      "runs.list": () => ({ runs: [run("run-1", "running")] }),
      "runs.log": () => ({ entries: [] }),
      "runs.cancel": () => ({}),
    });
    const cancels = () => calls.filter((c) => c.method === "runs.cancel");
    await user.click(await screen.findByRole("button", { name: "Stop" }));
    const dialog = await screen.findByRole("dialog", { name: "Stop Ada's run?" });
    expect(dialog).toHaveTextContent("It ends now. What it changed so far stays.");
    expect(cancels()).toHaveLength(0);
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "Go back" })).toHaveFocus());
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Stop Ada's run?" })).toBeNull());
    expect(cancels()).toHaveLength(0);
    await user.click(screen.getByRole("button", { name: "Stop" }));
    await user.click(within(await screen.findByRole("dialog", { name: "Stop Ada's run?" })).getByRole("button", { name: "Stop the run" }));
    await waitFor(() => expect(cancels()).toHaveLength(1));
    expect(cancels()[0]!.params).toMatchObject({ run_id: "run-1" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Stop Ada's run?" })).toBeNull());
    expect(calls.some((c) => c.method === "agents.run_now")).toBe(false);
  });

  describe("rounds", () => {
    // Round 1: the description and run-0. Round 2: the owner's comment and run-1.
    const first = run("run-0", "succeeded", {
      started_at: NOW - 50 * MIN,
      created_at: NOW - 50 * MIN,
      finished_at: NOW - 44 * MIN,
      cost_e7: 2_100_000,
      result_text: "The redirect is fixed.",
    });
    const second = run("run-1", "succeeded", { cost_e7: 3_800_000, result_text: "Logout is fixed too." });
    const comments: TaskComment[] = [
      { id: "c1", task_id: TASK.id, author: "user", body: "Please check the logout too.", created_at: NOW - 30 * MIN },
    ];
    const handlers: RpcHandlers = {
      "tasks.comments": () => ({ comments }),
      "runs.list": () => ({ runs: [second, first] }),
      "runs.log": (p) => ({
        entries: entries(
          p.run_id === "run-0" ? [{ type: "text", text: "First go." }] : [{ type: "text", text: "Second go." }],
          p.run_id === "run-0" ? NOW - 49 * MIN : NOW - 19 * MIN,
        ),
      }),
      "costs.by_task": () => ({ rows: [{ task_id: TASK.id, cost_e7: 5_900_000, unpriced: false }] }),
    };

    it("lists every round in the map, oldest first, with its time, words, agent, time taken and cost", async () => {
      await page(handlers);
      await waitFor(() => expect(roundButtons()).toHaveLength(2));
      expect(roundButtons()[0]).toHaveTextContent(/\d\d:\d\dYou: The login redirect loops/);
      expect(roundButtons()[0]).toHaveTextContent("Ada · 6 min · $0.21");
      expect(roundButtons()[1]).toHaveTextContent("You: Please check the logout too.");
      expect(roundButtons()[1]).toHaveTextContent("Ada · 12 min · $0.38");
      expect(roundButtons()[1]).toHaveAttribute("aria-current", "true");
      // The total sits at the top of the map and on the state line.
      expect(rail().querySelector(".rail-total")).toHaveTextContent("$0.59 · 2 runs · 18 min");
      expect(meta()).toHaveTextContent("Ada · 2 runs · $0.59 · 18 min");
      // The middle shows the newest answer only, and its fold.
      expect(answer()).toHaveTextContent("Logout is fixed too.");
      expect(answer()).not.toHaveTextContent("The redirect is fixed.");
      expect(fold().querySelector("summary")).toHaveTextContent("What Ada did · 12 min · $0.38");
      expect(screen.getByRole("button", { name: "History · 2 rounds" })).toBeInTheDocument();
    });

    it("shows an older round when it is pressed, with Back to the newest, and keeps it in the address", async () => {
      const user = userEvent.setup();
      await page(handlers);
      await waitFor(() => expect(roundButtons()).toHaveLength(2));
      await user.click(roundButtons()[0]!);
      expect(await screen.findByText("Round 1 of 2")).toBeInTheDocument();
      expect(roundButtons()[0]).toHaveAttribute("aria-current", "true");
      expect(roundButtons()[1]).not.toHaveAttribute("aria-current");
      expect(answer()).toHaveTextContent(/You asked at \d\d:\d\d/);
      expect(answer()).toHaveTextContent("The login redirect loops when the session cookie has expired.");
      expect(answer()).toHaveTextContent("The redirect is fixed.");
      expect(answer()).not.toHaveTextContent("Logout is fixed too.");
      expect(fold()).toHaveTextContent("First go.");
      expect(screen.getByRole("link", { name: "Show the raw log" })).toHaveAttribute("href", "/runs/run-0?view=raw");
      await user.click(screen.getByRole("link", { name: "Back to the newest" }));
      await waitFor(() => expect(screen.queryByText("Round 1 of 2")).toBeNull());
      expect(answer()).toHaveTextContent("Logout is fixed too.");
    });

    it("opens on the round its address names, and on the newest when the address names none that exists", async () => {
      await page(handlers, undefined, "/tasks/task-14?round=1");
      expect(await screen.findByText("Round 1 of 2")).toBeInTheDocument();
      expect(answer()).toHaveTextContent("The redirect is fixed.");
      cleanup();
      await page(handlers, undefined, "/tasks/task-14?round=9");
      await waitFor(() => expect(roundButtons()).toHaveLength(2));
      expect(screen.queryByText(/Round \d of 2/)).toBeNull();
      expect(answer()).toHaveTextContent("Logout is fixed too.");
    });

    it("opens the history in place below 1100 px from its row", async () => {
      const user = userEvent.setup();
      await page(handlers);
      const row = await screen.findByRole("button", { name: "History · 2 rounds" });
      expect(rail().closest(".task-side")).not.toHaveAttribute("data-open");
      await user.click(row);
      expect(row).toHaveAttribute("aria-expanded", "true");
      expect(rail().closest(".task-side")).toHaveAttribute("data-open", "true");
    });

    it("describes the history again only when what it reads changes, not when a round is pressed", async () => {
      const user = userEvent.setup();
      await page(handlers);
      await waitFor(() => expect(roundButtons()).toHaveLength(2));
      await new Promise((r) => setTimeout(r, 50));
      const before = vi.mocked(whatHappened).mock.calls.length;
      await user.click(roundButtons()[0]!);
      await screen.findByText("Round 1 of 2");
      await user.type(screen.getByLabelText("Write to Ada about this task"), "typing here");
      expect(vi.mocked(whatHappened).mock.calls.length).toBe(before);
    });
  });

  it("reads the logs of the newest 20 runs only", async () => {
    const many = Array.from({ length: 22 }, (_, i) => {
      const n = 21 - i;
      const start = NOW - (50 - n) * MIN;
      return run(`run-${n}`, "succeeded", { started_at: start, created_at: start, finished_at: start + 30_000 });
    });
    const asked = new Set<string>();
    await page({
      "runs.list": () => ({ runs: many }),
      "runs.log": (p) => {
        asked.add(p.run_id as string);
        return { entries: entries([{ type: "text", text: `Words of ${p.run_id as string}.` }], NOW - 55 * MIN) };
      },
    });
    await waitFor(() => expect(answer()).toHaveTextContent("Words of run-21."));
    await new Promise((r) => setTimeout(r, 30));
    expect(asked.size).toBe(20);
    expect(asked.has("run-0")).toBe(false);
    expect(asked.has("run-1")).toBe(false);
    // Every run is still in its round, a run with no log said by how it went.
    expect(fold().querySelectorAll(":scope > ol.story > li").length).toBeGreaterThan(40);
  });

  it("lists the links the agent wrote under the map, collapsed by default, a pull request first, and none of the owner's", async () => {
    const user = userEvent.setup();
    const comments: TaskComment[] = [
      { id: "c1", task_id: TASK.id, author: "user", body: "Like https://example.com/mine", created_at: NOW - 25 * MIN },
      { id: "c2", task_id: TASK.id, author: `agent:${ADA.id}`, body: "Notes: https://zerohead.app/docs.", created_at: NOW - 10 * MIN },
    ];
    await page({
      "tasks.comments": () => ({ comments }),
      "runs.list": () => ({ runs: [run("run-1", "succeeded", { result_text: "Opened https://github.com/Adoms-io/zerohead/pull/93" })] }),
      "runs.log": () => ({ entries: entries([{ type: "text", text: "Working on it." }]) }),
    });
    const side = await screen.findByRole("complementary", { name: "Links" });
    const toggle = within(side).getByRole("button", { name: "Links · 2" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(toggle).not.toHaveAttribute("aria-controls");
    expect(side).not.toHaveAttribute("data-open");
    expect(within(side).queryAllByRole("link")).toEqual([]);
    expect(side.closest(".task-side")).not.toBeNull();

    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(toggle).toHaveAttribute("aria-controls", "task-links-list");
    expect(side).toHaveAttribute("data-open", "true");
    expect(side.querySelector("#task-links-list")).not.toBeNull();
    const found = within(side).getAllByRole("link");
    expect(found.map((a) => a.textContent)).toEqual(["Pull request Adoms-io/zerohead #93", "zerohead.app/docs"]);
    expect(found[0]).toHaveAttribute("href", "https://github.com/Adoms-io/zerohead/pull/93");
    expect(found[0]).toHaveAttribute("target", "_blank");
    expect(found[0]).toHaveAttribute("rel", "noopener noreferrer");

    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(toggle).not.toHaveAttribute("aria-controls");
    expect(side).not.toHaveAttribute("data-open");
    expect(within(side).queryAllByRole("link")).toEqual([]);
  });

  it("keeps header, side rail, and centre in DOM order and resets History and Links when switching tasks", async () => {
    const user = userEvent.setup();
    const subtask: Task = { ...TASK, id: "task-15", number: 15, title: "Follow-up task", parent_task_id: TASK.id };
    await page({
      "tasks.get": (p) => ({ task: p.task_id === "task-15" ? subtask : TASK }),
      "tasks.list": () => ({ tasks: [TASK, subtask] }),
      "runs.list": (p) => ({
        runs: [
          run(p.task_id === "task-15" ? "run-15" : "run-14", "succeeded", {
            task_id: p.task_id as string,
            result_text: "See https://zerohead.app/docs",
          }),
        ],
      }),
      "runs.log": () => ({ entries: entries([{ type: "text", text: "Done." }]) }),
    });

    const mainEl = screen.getByRole("main");
    await screen.findByRole("heading", { level: 1, name: TASK.title });
    const gridChildren = Array.from(mainEl.querySelectorAll(".task-grid > *")).map((el) => el.className);
    expect(gridChildren).toEqual(["task-head", "task-side", "task-centre"]);

    const histBtn = await screen.findByRole("button", { name: "History · 1 round" });
    await user.click(histBtn);
    expect(histBtn).toHaveAttribute("aria-expanded", "true");

    const side = await screen.findByRole("complementary", { name: "Links" });
    await user.click(within(side).getByRole("button", { name: "Links · 1" }));
    expect(within(side).getByRole("button", { name: "Links · 1" })).toHaveAttribute("aria-expanded", "true");

    const detailsEl = mainEl.querySelector<HTMLElement>("details.task-details")!;
    await user.click(detailsEl.querySelector("summary")!);
    await user.click(within(detailsEl).getByRole("link", { name: /#15 Follow-up task/ }));

    await screen.findByRole("heading", { level: 1, name: "Follow-up task" });
    expect(await screen.findByRole("button", { name: "History · 1 round" })).toHaveAttribute("aria-expanded", "false");
    const nextSide = await screen.findByRole("complementary", { name: "Links" });
    expect(within(nextSide).getByRole("button", { name: "Links · 1" })).toHaveAttribute("aria-expanded", "false");
    expect(within(nextSide).queryAllByRole("link")).toEqual([]);
  });

  it("has no Links when the agent wrote none", async () => {
    await page({ "runs.list": () => ({ runs: [run("run-1", "succeeded", { result_text: "Done." })] }) });
    await screen.findByRole("region", { name: "Answer" });
    expect(screen.queryByRole("complementary", { name: "Links" })).toBeNull();
  });

  it("is done: the state line says Done, the answer is drawn as Markdown, and under it what it left", async () => {
    const user = userEvent.setup();
    const text = "Fixed.\n\n## Tests\n\n- All 14 tests pass.\n- `cargo test` is green.";
    const done = run("run-1", "succeeded", { cost_e7: 3_800_000, result_text: text });
    await page({
      "tasks.get": () => ({ task: { ...TASK, status: "done" } }),
      "runs.list": () => ({ runs: [done] }),
      "runs.log": () => ({
        entries: entries([
          call("Edit", "/work/site/src/auth/session.rs"),
          result("Edit"),
          call("mcp__zerohead__memory_write", "knowledge/login-flow.md"),
          result("mcp__zerohead__memory_write"),
          { type: "finished", outcome: "succeeded", exit_code: 0, result_text: text, error: null },
        ]),
      }),
      "memory.list": () => ({
        pages: [
          { path: "knowledge/login-flow.md", title: "Login flow" },
          { path: "handoffs/task-14.md", title: "Handoff: task 14" },
        ],
      }),
      "costs.by_task": () => ({ rows: [{ task_id: TASK.id, cost_e7: 3_800_000, unpriced: false }] }),
    });
    await waitFor(() => expect(answer()).toHaveTextContent("Fixed."));
    expect(meta()).toHaveTextContent("Done");
    expect(meta().querySelector('.dot[data-tone="done"]')).not.toBeNull();
    expect(meta()).toHaveTextContent("$0.38");
    expect(meta()).not.toHaveTextContent("so far");
    expect(answer()).toHaveTextContent(/Ada answered at \d\d:\d\d/);
    expect(within(answer()).getByRole("heading", { name: "Tests" })).toBeInTheDocument();
    expect(within(answer()).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
      "All 14 tests pass.",
      "cargo test is green.",
    ]);
    // The answer is not said a second time in the fold.
    expect(fold()).not.toHaveTextContent("Fixed.");
    expect(lines().at(-1)).toContain("Finished after 12 min. Cost $0.38.");
    // Nothing amber on a task that is done.
    expect(screen.queryByRole("region", { name: "What Ada needs from you" })).toBeNull();
    const main = within(screen.getByRole("main"));
    await user.click(main.getByRole("button", { name: "1 file changed" }));
    expect(screen.getByRole("main")).toHaveTextContent("src/auth/session.rs");
    await user.click(main.getByRole("button", { name: "1 memory page written" }));
    expect(within(document.getElementById("task-written")!).getByRole("link", { name: "Login flow" })).toHaveAttribute(
      "href",
      "/memory/page/knowledge/login-flow.md",
    );
    expect(main.getByRole("link", { name: "Handoff" })).toHaveAttribute("href", "/memory/page/handoffs/task-14.md");
  });

  it("after the owner writes on a task that is done, shows what they wrote, the last answer and its run's log", async () => {
    const comments: TaskComment[] = [
      { id: "c1", task_id: TASK.id, author: "user", body: "Looks great.", created_at: NOW - 2 * MIN },
    ];
    await page({
      "tasks.get": () => ({ task: { ...TASK, status: "done" } }),
      "tasks.comments": () => ({ comments }),
      "runs.list": () => ({ runs: [run("run-1", "succeeded", { result_text: "Fixed." })] }),
    });
    await waitFor(() => expect(answer()).toHaveTextContent("Looks great."));
    expect(answer()).toHaveTextContent("Ada's last answer");
    expect(answer()).toHaveTextContent("Fixed.");
    expect(roundButtons()[1]).toHaveTextContent("No run");
    expect(screen.getByRole("link", { name: "Show the raw log" })).toHaveAttribute("href", "/runs/run-1?view=raw");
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
    expect(await screen.findByRole("region", { name: "Now" })).toHaveTextContent(
      "The run failed after 12 min. Exited with code 1.",
    );
    expect(lead().querySelector("pre")).toHaveTextContent("no space left on device");
    expect(lead()).toHaveTextContent("It will not be retried automatically. Write to Ada below to have it try again.");
    await waitFor(() => expect(fold()).toHaveTextContent("Built the project. It did not work."));
    expect(fold()).not.toHaveTextContent("no space left");
    // A failure is plain text with an icon: no amber, and the round's mark is the failure's.
    expect(lead().querySelector(".you-text")).toBeNull();
    expect(roundButtons()[0]!.querySelector(".alert-icon")).not.toBeNull();
    await waitFor(() => expect(seen).toBe(1));
  });

  it("is waiting on an approval: the card has the reason, the command, Approve, Look first, and the reply box", async () => {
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
    const card = await screen.findByRole("region", { name: "What Ada needs from you" });
    expect(card).toHaveTextContent("Ada asks: Run the database migration.");
    expect(card).toHaveTextContent("It adds an expiry time to sessions, which is what stops the loop.");
    expect(card.querySelector("pre")).toHaveTextContent("sqlx migrate run --source migrations/");
    expect(within(card).getByRole("link", { name: "Look first" })).toHaveAttribute("href", "/approvals/ap-1");
    expect(card).not.toHaveTextContent("more in the details");
    expect(meta()).toHaveTextContent("Waiting on you");
    expect(roundButtons()[0]!.querySelector('.dot[data-tone="you"]')).not.toBeNull();
    // The reply box is in the card; there is no other.
    expect(within(card).getByLabelText("Reply to Ada")).toBeInTheDocument();
    expect(screen.queryByLabelText("Write to Ada about this task")).toBeNull();
    // The fold ends with the request, said once.
    await waitFor(() => expect(lines().at(-1)).toContain("Asked you to approve: Run the database migration. Waiting for you."));
    expect(fold()).not.toHaveTextContent("Finished");
    // Approve opens the app's confirmation; nothing is decided by the card.
    await user.click(within(card).getByRole("button", { name: "Approve" }));
    const dialog = await screen.findByRole("dialog", { name: "Approve this request?" });
    expect(within(dialog).getByRole("button", { name: "Confirm approval" })).toBeInTheDocument();
  });

  it("shows the card of a pending approval that is older than the newest 200 approvals", async () => {
    const newer = Array.from({ length: 200 }, (_, i) =>
      approval({ id: `ap-new-${i}`, task_id: "task-99", status: "approved", decided_at: NOW, created_at: NOW - i }),
    );
    const { calls } = await page({
      "approvals.list": (p) => ({ approvals: p.status === "pending" ? [approval({ created_at: 5 })] : newer }),
    });
    const card = await screen.findByRole("region", { name: "What Ada needs from you" });
    expect(card).toHaveTextContent("Ada asks: Run the database migration.");
    expect(meta()).toHaveTextContent("Waiting on you");
    expect(calls.some((c) => c.method === "approvals.list" && c.params.status === "pending")).toBe(true);
  });

  it("says when the details hold more code blocks than the card shows", async () => {
    await page({
      "approvals.list": () => ({
        approvals: [approval({ details: "Two steps.\n\n```\nfirst\n```\n\n```\nsecond\n```\n\n```\nthird\n```" })],
      }),
    });
    const card = await screen.findByRole("region", { name: "What Ada needs from you" });
    expect(card.querySelector("pre")).toHaveTextContent("first");
    expect(card).toHaveTextContent("and 2 more in the details");
  });

  describe("in review", () => {
    const review = (resultText: string, handlers: RpcHandlers = {}) =>
      page({
        "tasks.get": () => ({ task: { ...TASK, status: "in_review" } }),
        "runs.list": () => ({ runs: [run("run-1", "succeeded", { result_text: resultText })] }),
        ...handlers,
      });

    it("puts the asks under its heading in the amber card, with the reply box, and leaves them out of the answer", async () => {
      const user = userEvent.setup();
      const sent: string[] = [];
      const { calls } = await review(
        "No team exists yet.\n\n**What I need from you**\n\n1. Create a team.\n2. Resume the head.\n\nThat is all.",
        {
          "tasks.comment": (p) => {
            sent.push(String(p.body));
            return { comment: { id: "c-new", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW } };
          },
        },
      );
      const card = await screen.findByRole("region", { name: "What Ada needs from you" });
      expect(within(card).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
        "Create a team.",
        "Resume the head.",
      ]);
      expect(card.querySelector('.dot[data-tone="you"]')).not.toBeNull();
      expect(meta()).toHaveTextContent("In review, waiting on you");
      // The words are plain; the dot is the amber.
      expect(meta().querySelector(".you-text")).toBeNull();
      expect(meta().querySelector('.dot[data-tone="you"]')).not.toBeNull();
      expect(answer()).toHaveTextContent("No team exists yet.");
      expect(answer()).toHaveTextContent("That is all.");
      expect(answer()).not.toHaveTextContent("Create a team.");
      expect(answer()).not.toHaveTextContent("What I need from you");
      // Reply sends one comment, through the comment method, and nothing more.
      await user.type(within(card).getByLabelText("Reply to Ada"), "Done, both.");
      expect(within(card).getByText("Sending this wakes Ada.")).toBeInTheDocument();
      await user.click(within(card).getByRole("button", { name: "Send to Ada" }));
      await waitFor(() => expect(sent).toEqual(["Done, both."]));
      expect(calls.some((c) => c.method === "agents.run_now")).toBe(false);
    });

    it("keeps the asks in the card beside a request that waits, and an answer that is only the asks leaves no empty answer", async () => {
      await review("**What I need from you**\n\n1. Create a team.", {
        "approvals.list": () => ({ approvals: [approval()] }),
      });
      const card = await screen.findByRole("region", { name: "What Ada needs from you" });
      expect(card).toHaveTextContent("Ada asks: Run the database migration.");
      await waitFor(() => expect(card).toHaveTextContent("Create a team."));
      expect(screen.queryByRole("region", { name: "Answer" })).toBeNull();
    });

    it("has no card without such a heading: the answer is whole, and the state line still waits on you", async () => {
      await review("Fixed.\n\n- One\n- Two");
      await waitFor(() => expect(answer()).toHaveTextContent("Two"));
      expect(screen.queryByRole("region", { name: "What Ada needs from you" })).toBeNull();
      expect(meta()).toHaveTextContent("In review, waiting on you");
      expect(screen.getByLabelText("Write to Ada about this task")).toBeInTheDocument();
    });
  });

  describe("blocked by its agent", () => {
    const blocked = (resultText: string, task: Record<string, unknown> = {}) =>
      page({
        "tasks.get": () => ({ task: { ...TASK, status: "blocked", ...task } }),
        "runs.list": () => ({ runs: [run("run-1", "succeeded", { result_text: resultText })] }),
      });

    it("waits on the owner, with the question and its options in the amber card", async () => {
      await blocked(
        "I could not check this.\n\n**Question:** how do you want me to reach Composio? Options:\n\n1. Add it to this agent.\n2. Check it yourself.\n\nTask set to blocked until you answer.",
      );
      const card = await screen.findByRole("region", { name: "What Ada needs from you" });
      expect(card).toHaveTextContent("how do you want me to reach Composio?");
      expect(within(card).getAllByRole("listitem").map((li) => li.textContent)).toEqual([
        "Add it to this agent.",
        "Check it yourself.",
      ]);
      expect(within(card).getByLabelText("Reply to Ada")).toBeInTheDocument();
      expect(meta()).toHaveTextContent("Blocked, waiting on you");
      expect(answer()).toHaveTextContent("I could not check this.");
      expect(answer()).not.toHaveTextContent("Add it to this agent.");
    });

    it("has the card with the reply box even when the answer names no asks", async () => {
      await blocked("I need the database password before I go on.");
      const card = await screen.findByRole("region", { name: "What Ada needs from you" });
      expect(within(card).getByLabelText("Reply to Ada")).toBeInTheDocument();
      expect(meta()).toHaveTextContent("Blocked, waiting on you");
    });

    it("does not say waiting on you when the blocked parent has open subtasks", async () => {
      const childTask = {
        ...TASK,
        id: "t-child",
        number: 2,
        title: "Build binary",
        status: "in_progress" as const,
        parent_task_id: TASK.id,
      };
      await page({
        "tasks.get": () => ({ task: { ...TASK, status: "blocked" } }),
        "tasks.list": () => ({ tasks: [{ ...TASK, status: "blocked" }, childTask] }),
        "runs.list": () => ({
          runs: [run("run-1", "succeeded", { result_text: "Delegated to Bo; waiting on child task." })],
        }),
      });
      await screen.findByRole("heading", { level: 1, name: "Fix the login redirect" });
      await waitFor(() => expect(answer()).toHaveTextContent("Delegated to Bo"));
      expect(meta()).not.toHaveTextContent("Blocked, waiting on you");
      expect(screen.queryByRole("region", { name: "What Ada needs from you" })).toBeNull();
    });
  });

  it("does not call a failed run not yet opened when the computer has no seen mark", async () => {
    const failed = run("run-1", "failed", { error: "exited with code 1" });
    const { calls } = await page(
      { "runs.list": () => ({ runs: [failed] }), "runs.log": () => ({ entries: [] }) },
      1,
    );
    await screen.findByRole("heading", { level: 1, name: "Fix the login redirect" });
    await waitFor(() => expect(meta()).toHaveTextContent("Last run failed"));
    expect(meta().querySelector(".you-text")).toBeNull();
    expect(calls.some((c) => c.method === "runs.mark_seen")).toBe(false);
  });

  it("decides nothing by itself", async () => {
    const { calls } = await page({ "approvals.list": () => ({ approvals: [approval()] }) });
    await screen.findByRole("region", { name: "What Ada needs from you" });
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
    expect(screen.getByRole("status")).toHaveTextContent("Sent to Ada.");
    expect(calls.filter((c) => c.method === "agents.run_now")).toHaveLength(0);
    expect(calls.filter((c) => c.method === "tasks.update")).toHaveLength(0);
  });

  it("reopens a Done task after saving the comment when continuing with a live assignee", async () => {
    const user = userEvent.setup();
    const order: string[] = [];
    const { calls } = await page({
      "tasks.get": () => ({ task: { ...TASK, status: "done" } }),
      "runs.list": () => ({ runs: [run("run-1", "succeeded", { result_text: "Fixed." })] }),
      "tasks.comment": (p) => {
        order.push(`comment:${String(p.body)}`);
        return {
          comment: { id: "c-follow", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
        };
      },
      "tasks.update": (p) => {
        order.push(`update:${String(p.status)}`);
        return { task: { ...TASK, status: String(p.status) as Task["status"] } };
      },
    });
    const box = await screen.findByLabelText("Write to Ada about this task");
    expect(screen.getByText("Sending this reopens the task and wakes Ada.")).toBeInTheDocument();

    await user.type(box, "Please also wire up the second account.");
    await user.click(screen.getByRole("button", { name: "Send to Ada" }));

    await waitFor(() => expect(order).toEqual(["comment:Please also wire up the second account.", "update:todo"]));
    await waitFor(() => expect(box).toHaveValue(""));
    expect(screen.getByRole("status")).toHaveTextContent("Reopened and sent to Ada.");
    expect(calls.filter((c) => c.method === "tasks.update")).toHaveLength(1);
  });

  it("clears the draft and shows a clear error when comment succeeds but reopening a Done task fails", async () => {
    const user = userEvent.setup();
    await page({
      "tasks.get": () => ({ task: { ...TASK, status: "done" } }),
      "tasks.comment": (p) => ({
        comment: { id: "c-follow", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
      }),
      "tasks.update": () => {
        throw new Error("Reopen denied");
      },
    });
    const box = await screen.findByLabelText("Write to Ada about this task");
    await user.type(box, "Continue please.");
    await user.click(screen.getByRole("button", { name: "Send to Ada" }));

    await waitFor(() => expect(box).toHaveValue(""));
    expect(screen.getByRole("alert")).toHaveTextContent(
      "Comment saved, but could not reopen the task: Reopen denied Open Details to reopen it.",
    );
  });

  it("does not silently reopen a Cancelled task and states clearly that sending will not wake the agent", async () => {
    const user = userEvent.setup();
    const { calls } = await page({
      "tasks.get": () => ({ task: { ...TASK, status: "cancelled" } }),
      "tasks.comment": (p) => ({
        comment: { id: "c-note", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
      }),
    });
    const box = await screen.findByLabelText("Write a comment on this task");
    expect(screen.getByText("This task is cancelled. Sending adds a note without waking Ada.")).toBeInTheDocument();

    await user.type(box, "For the record.");
    await user.click(screen.getByRole("button", { name: "Send the comment" }));

    await waitFor(() => expect(box).toHaveValue(""));
    expect(screen.getByRole("status")).toHaveTextContent("Comment added.");
    expect(calls.filter((c) => c.method === "tasks.update")).toHaveLength(0);
  });

  it("shows honest dock hints for paused, archived, deleted, and unassigned Done tasks", async () => {
    const user = userEvent.setup();
    // Paused assignee on Done task: still reopens, says paused
    const pausedAda = { ...ADA, status: "paused" as const };
    const { calls: pausedCalls } = await page({
      "agents.list": () => ({ agents: [pausedAda] }),
      "tasks.get": () => ({ task: { ...TASK, status: "done" } }),
      "tasks.comment": (p) => ({
        comment: { id: "c-p", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
      }),
      "tasks.update": () => ({ task: { ...TASK, status: "todo" } }),
    });
    expect(
      await screen.findByText("Sending this reopens the task. Ada is paused and will run when resumed."),
    ).toBeInTheDocument();
    await user.type(screen.getByLabelText("Write to Ada about this task"), "Queue this.");
    await user.click(screen.getByRole("button", { name: "Send to Ada" }));
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Reopened for Ada (paused)."));
    expect(pausedCalls.filter((c) => c.method === "tasks.update")).toHaveLength(1);
    cleanup();

    // Archived assignee on Done task: honest hint, does not reopen
    const archivedAda = { ...ADA, id: "agent-arch", name: "Ada", archived_at: NOW - MIN };
    const { calls: archCalls } = await page(
      {
        "agents.list": (p) => ({ agents: p.archived ? [archivedAda] : [] }),
        "tasks.get": () => ({ task: { ...TASK, status: "done", assignee_agent_id: archivedAda.id } }),
        "tasks.comment": (p) => ({
          comment: { id: "c-a", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
        }),
      },
      9,
    );
    expect(
      await screen.findByText("Ada is archived. Sending adds a note without waking it."),
    ).toBeInTheDocument();
    await user.type(screen.getByLabelText("Write a comment on this task"), "Archived note.");
    await user.click(screen.getByRole("button", { name: "Send the comment" }));
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Comment added."));
    expect(archCalls.filter((c) => c.method === "tasks.update")).toHaveLength(0);
    cleanup();

    // Deleted assignee on Done task: no duplicate "deleted", does not reopen
    const deletedBo = { ...ADA, id: "agent-bo", name: "Bo", deleted_at: NOW - MIN };
    const { calls: delCalls } = await page(
      {
        "agents.list": (p) => ({ agents: p.deleted ? [deletedBo] : [] }),
        "tasks.get": () => ({ task: { ...TASK, status: "done", assignee_agent_id: deletedBo.id } }),
        "tasks.comment": (p) => ({
          comment: { id: "c-d", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
        }),
      },
      9,
    );
    expect(
      await screen.findByText("Bo was deleted. Sending adds a note without waking it."),
    ).toBeInTheDocument();
    await user.type(screen.getByLabelText("Write a comment on this task"), "Archival note.");
    await user.click(screen.getByRole("button", { name: "Send the comment" }));
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Comment added."));
    expect(delCalls.filter((c) => c.method === "tasks.update")).toHaveLength(0);
    cleanup();

    // Team-assigned Done task (no assignee_agent_id): does not silently reopen
    const { calls: teamCalls } = await page({
      "tasks.get": () => ({
        task: { ...TASK, status: "done", assignee_agent_id: null, assignee_team_id: "team-1" },
      }),
      "tasks.comment": (p) => ({
        comment: { id: "c-t", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
      }),
    });
    await user.type(await screen.findByLabelText("Write a comment on this task"), "Note for team.");
    await user.click(screen.getByRole("button", { name: "Send the comment" }));
    await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("Comment added."));
    expect(teamCalls.filter((c) => c.method === "tasks.update")).toHaveLength(0);
  });

  it("still completes reopening a Done task on the server if the user switches tasks mid-flight", async () => {
    const user = userEvent.setup();
    const subtask: Task = { ...TASK, id: "task-15", number: 15, title: "Other task", parent_task_id: TASK.id };
    const reopenedIds: string[] = [];
    const { sockets } = await page({
      "tasks.get": (p) => ({
        task: p.task_id === "task-15" ? subtask : { ...TASK, status: "done" },
      }),
      "tasks.list": () => ({ tasks: [{ ...TASK, status: "done" }, subtask] }),
      "tasks.comment": () => NEVER_ANSWERED,
      "tasks.update": (p) => {
        reopenedIds.push(`${String(p.task_id)}:${String(p.status)}`);
        return { task: { ...TASK, status: "todo" } };
      },
    });

    const box = await screen.findByLabelText("Write to Ada about this task");
    await user.type(box, "Continue on task 14.");
    await user.click(screen.getByRole("button", { name: "Send to Ada" }));

    let commentReqId: string | undefined;
    await waitFor(() => {
      const sent = sockets[0]!.sent.find((m) => m.method === "tasks.comment");
      expect(sent?.id).toBeTruthy();
      commentReqId = sent!.id;
    });

    // Switch to task 15 while task 14's comment RPC is still in flight.
    const mainEl = screen.getByRole("main");
    const detailsEl = mainEl.querySelector<HTMLElement>("details.task-details")!;
    await user.click(detailsEl.querySelector("summary")!);
    await user.click(within(detailsEl).getByRole("link", { name: /#15 Other task/ }));
    await screen.findByRole("heading", { level: 1, name: "Other task" });

    // Resolve task 14's comment: task 14 must still reopen on the server without clobbering task 15's box.
    sockets[0]!.replyOk(commentReqId!, {
      comment: { id: "c-14", task_id: TASK.id, author: "user", body: "Continue on task 14.", created_at: NOW },
    });
    await waitFor(() => expect(reopenedIds).toEqual(["task-14:todo"]));
    expect(screen.queryByText("Reopened and sent to Ada.")).toBeNull();
  });

  it("jumps back to the newest round when sending a comment while viewing an older round", async () => {
    const user = userEvent.setup();
    const t1 = NOW - 40 * MIN;
    const t2 = NOW - 15 * MIN;
    await page(
      {
        "tasks.comments": () => ({
          comments: [{ id: "c1", task_id: TASK.id, author: "user", body: "Second round request.", created_at: t2 }],
        }),
        "runs.list": () => ({
          runs: [
            run("run-2", "succeeded", { created_at: t2 + 10_000, started_at: t2 + 10_000, finished_at: t2 + 60_000, result_text: "Second answer." }),
            run("run-1", "succeeded", { created_at: t1, started_at: t1, finished_at: t1 + 60_000, result_text: "First answer." }),
          ],
        }),
        "tasks.comment": (p) => ({
          comment: { id: "c2", task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW },
        }),
      },
      undefined,
      "/tasks/task-14?round=1",
    );
    expect(await screen.findByText("Round 1 of 2")).toBeInTheDocument();
    const box = screen.getByLabelText("Write to Ada about this task");
    await user.type(box, "Keep going.");
    await user.click(screen.getByRole("button", { name: "Send to Ada" }));
    await waitFor(() => expect(screen.queryByText("Round 1 of 2")).toBeNull());
  });

  describe("the box that writes to the agent", () => {
    const sends = () => {
      const sent: string[] = [];
      const handler = (p: Record<string, unknown>) => {
        sent.push(String(p.body));
        return { comment: { id: `c-${sent.length}`, task_id: TASK.id, author: "user", body: String(p.body), created_at: NOW } };
      };
      return { sent, handler };
    };
    const box = () => screen.getByLabelText("Write to Ada about this task");
    const withPointer = (coarse: boolean) =>
      vi.stubGlobal("matchMedia", (query: string) => ({
        matches: coarse && query.includes("pointer: coarse"),
        media: query,
        addEventListener: () => undefined,
        removeEventListener: () => undefined,
        addListener: () => undefined,
        removeListener: () => undefined,
        onchange: null,
        dispatchEvent: () => false,
      }));
    afterEach(() => vi.unstubAllGlobals());

    it("is a box that grows with its text, one row to begin with", async () => {
      await page();
      const el = await screen.findByLabelText("Write to Ada about this task");
      expect(el.tagName).toBe("TEXTAREA");
      expect(el).toHaveAttribute("rows", "1");
      expect(el).not.toHaveAttribute("style");
    });

    it("with a keyboard, Enter sends and Shift+Enter starts a new line", async () => {
      const user = userEvent.setup();
      withPointer(false);
      const { sent, handler } = sends();
      await page({ "tasks.comment": handler });
      await screen.findByLabelText("Write to Ada about this task");
      await user.type(box(), "First line{Shift>}{Enter}{/Shift}second line");
      expect(sent).toEqual([]);
      expect(box()).toHaveValue("First line\nsecond line");
      await user.type(box(), "{Enter}");
      await waitFor(() => expect(sent).toEqual(["First line\nsecond line"]));
      await waitFor(() => expect(box()).toHaveValue(""));
    });

    it("sends nothing while a text composition is going", async () => {
      withPointer(false);
      const { sent, handler } = sends();
      await page({ "tasks.comment": handler });
      const el = await screen.findByLabelText("Write to Ada about this task");
      fireEvent.change(el, { target: { value: "こんにちは" } });
      fireEvent.keyDown(el, { key: "Enter", isComposing: true });
      fireEvent.keyDown(el, { key: "Enter", keyCode: 229 });
      await new Promise((r) => setTimeout(r, 30));
      expect(sent).toEqual([]);
      expect(el).toHaveValue("こんにちは");
    });

    it("on a touch screen Enter starts a new line and only the button sends", async () => {
      const user = userEvent.setup();
      withPointer(true);
      const { sent, handler } = sends();
      await page({ "tasks.comment": handler });
      await screen.findByLabelText("Write to Ada about this task");
      await user.type(box(), "one{Enter}two");
      expect(sent).toEqual([]);
      expect(box()).toHaveValue("one\ntwo");
      await user.click(screen.getByRole("button", { name: "Send to Ada" }));
      await waitFor(() => expect(sent).toEqual(["one\ntwo"]));
    });

    it("never sends an empty or whitespace-only text", async () => {
      const user = userEvent.setup();
      withPointer(false);
      const { sent, handler } = sends();
      await page({ "tasks.comment": handler });
      await screen.findByLabelText("Write to Ada about this task");
      await user.type(box(), "   ");
      await user.click(screen.getByRole("button", { name: "Send to Ada" }));
      expect(screen.getByRole("alert")).toHaveTextContent("Write something before sending.");
      await user.type(box(), "{Enter}");
      await user.type(box(), "{Shift>}{Enter}{/Shift}");
      await user.type(box(), "{Enter}");
      expect(sent).toEqual([]);
    });

    it("refuses a second send while one is going, and keeps what was written", async () => {
      const user = userEvent.setup();
      withPointer(false);
      const bodies: string[] = [];
      await page({
        "tasks.comment": (p) => {
          bodies.push(String(p.body));
          return NEVER_ANSWERED;
        },
      });
      await screen.findByLabelText("Write to Ada about this task");
      await user.type(box(), "Please add a test.");
      await user.click(screen.getByRole("button", { name: "Send to Ada" }));
      await user.click(screen.getByRole("button", { name: "Send to Ada" }));
      await user.type(box(), "{Enter}");
      await new Promise((r) => setTimeout(r, 30));
      expect(bodies).toEqual(["Please add a test."]);
      expect(box()).toHaveValue("Please add a test.");
      expect(screen.getByText("Sending this wakes Ada.")).toBeInTheDocument();
    });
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
    expect(meta()).not.toHaveTextContent("so far");
    expect(asked).toBe(0);
  });

  it("shows a long message shortened in the fold, with the whole text a click away", async () => {
    const user = userEvent.setup();
    const long = `${"The cause is in the session module. ".repeat(8)}That is all.`;
    await page({
      "runs.list": () => ({ runs: [run("run-1", "running")] }),
      "runs.log": () => ({ entries: entries([{ type: "text", text: long }]) }),
    });
    await waitFor(() => expect(fold()).toHaveTextContent("The cause is in the session module."));
    await user.click(fold().querySelector("summary")!);
    const show = await within(fold()).findByRole("button", { name: "Show all" });
    expect(show).toHaveAttribute("aria-expanded", "false");
    await user.click(show);
    expect(await screen.findByText(long)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Show less" })).toHaveAttribute("aria-expanded", "true");
  });
});
