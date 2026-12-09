import { fireEvent, screen, waitFor, within } from "@testing-library/react";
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

async function page(handlers: RpcHandlers = {}, serverApiLevel?: number) {
  return renderInShell({
    entry: "/tasks/task-14",
    routes: ROUTES,
    handlers: { ...BASE, ...handlers },
    ...(serverApiLevel !== undefined ? { serverApiLevel } : {}),
  });
}

const happened = () => screen.getByRole("region", { name: "What happened" });
/** The passages of the list, each with what is under it (a closed fold's lines are in the page too). */
const lines = () => Array.from(happened().querySelectorAll(":scope > ol.story > li")).map((li) => li.textContent ?? "");
/** The one thing that matters now, under the title. */
const lead = () => screen.getByRole("region", { name: "Now" });
const meta = () => screen.getByRole("main").querySelector<HTMLElement>(".meta-row")!;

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
    // The call going on is the lead, with the water dot; it is not a line of the list any more.
    expect(lead()).toHaveTextContent("Running the tests.");
    expect(lead().querySelector('.dot[data-tone="alive"]')).not.toBeNull();
    expect(happened()).not.toHaveTextContent("Running the tests.");
    expect(happened()).not.toHaveTextContent("now");
    // Never raw output, event names, pids, sessions, usage or stderr.
    expect(happened()).not.toHaveTextContent(/4242|ebfa163b|usage|stderr|unused variable|raw output|tool_call/i);
    // The line of facts says how long; the lead says it runs. Stop is at its end.
    expect(meta()).toHaveTextContent("20 min");
    expect(meta()).not.toHaveTextContent("Running");
    expect(within(meta()).getByRole("button", { name: "Stop" })).toBeInTheDocument();
    // The raw log is one link away, and opens the run on its raw view.
    expect(screen.getByRole("link", { name: "Show the raw log" })).toHaveAttribute("href", "/runs/run-1?view=raw");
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
    expect(await screen.findByRole("region", { name: "Now" })).toHaveTextContent("Working.");
    expect(happened()).not.toHaveTextContent("Working.");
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
    const list = within(await screen.findByRole("region", { name: "What happened" }));
    await list.findByText("One test fails.");
    expect(lines()).toHaveLength(4);
    // What it did before its first word sits under "started working"; one step is said whole.
    expect(lines()[1]).toMatch(/Ada started working\.Read the task\.$/);
    // The fold: one line, closed, that opens to a sentence per step with its time to the second.
    const fold = happened().querySelector<HTMLElement>("details.did")!;
    expect(fold.querySelector("summary")).toHaveTextContent("Read 2 files and searched the code.");
    expect(fold).not.toHaveAttribute("open");
    const inside = within(fold).getAllByRole("listitem", { hidden: true });
    expect(inside.map((li) => li.textContent)).toEqual([
      expect.stringMatching(/^\d\d:\d\d:\d\dRead src\/auth\/redirect\.rs\.$/),
      expect.stringMatching(/^\d\d:\d\d:\d\dRead src\/auth\/session\.rs\.$/),
      expect.stringMatching(/^\d\d:\d\d:\d\dSearched the code for clear_session\.$/),
    ]);
    // The failed step is outside the fold, with the alert icon.
    const failed = happened().querySelector('p.did[data-tone="failed"]')!;
    expect(failed).toHaveTextContent("Ran the tests. It did not work.");
    expect(failed.querySelector("svg")).not.toBeNull();
    expect(fold).not.toHaveTextContent("Ran the tests");
  });

  it("names a memory page on a fold's line in plain words: the link is on the step inside, never in the line that opens", async () => {
    await page({
      "runs.list": () => ({ runs: [run("run-1", "running")] }),
      "runs.log": () => ({
        entries: entries([
          call("mcp__zerohead__task_get"),
          result("mcp__zerohead__task_get"),
          call("mcp__zerohead__memory_read", "knowledge/login-flow.md"),
          result("mcp__zerohead__memory_read"),
          { type: "text", text: "I will start with the redirect handler." },
        ]),
      }),
      "memory.list": () => ({ pages: [{ path: "knowledge/login-flow.md", title: "Login flow" }] }),
    });
    const list = within(await screen.findByRole("region", { name: "What happened" }));
    await list.findByText("I will start with the redirect handler.");
    const fold = happened().querySelector<HTMLElement>("details.did")!;
    const line = fold.querySelector("summary")!;
    expect(line).toHaveTextContent("Read the task and the memory page Login flow.");
    // Nothing that can be pressed sits inside the line that opens the fold.
    expect(happened().querySelectorAll("summary a, summary button")).toHaveLength(0);
    // The step inside the fold is where the page is a link.
    const inside = within(fold).getAllByRole("listitem", { hidden: true });
    expect(within(inside[1]!).getByRole("link", { name: "Login flow", hidden: true })).toHaveAttribute(
      "href",
      "/memory/page/knowledge/login-flow.md",
    );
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
    // Pressing Stop sends nothing: it asks.
    const dialog = await screen.findByRole("dialog", { name: "Stop Ada's run?" });
    expect(dialog).toHaveTextContent("It ends now. What it changed so far stays.");
    expect(cancels()).toHaveLength(0);
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "Go back" })).toHaveFocus());
    // Enter on the button it starts on goes back, and still sends nothing.
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Stop Ada's run?" })).toBeNull());
    expect(cancels()).toHaveLength(0);
    // Stop the run sends one cancel for that run.
    await user.click(screen.getByRole("button", { name: "Stop" }));
    await user.click(within(await screen.findByRole("dialog", { name: "Stop Ada's run?" })).getByRole("button", { name: "Stop the run" }));
    await waitFor(() => expect(cancels()).toHaveLength(1));
    expect(cancels()[0]!.params).toMatchObject({ run_id: "run-1" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Stop Ada's run?" })).toBeNull());
    expect(calls.some((c) => c.method === "agents.run_now")).toBe(false);
  });

  it("shows an earlier run as one line that opens, and the newest in passages", async () => {
    const earlier = run("run-0", "succeeded", {
      started_at: NOW - 50 * MIN,
      created_at: NOW - 50 * MIN,
      finished_at: NOW - 44 * MIN,
      cost_e7: 2_100_000,
    });
    const newest = run("run-1", "cancelled");
    await page({
      "runs.list": () => ({ runs: [newest, earlier] }),
      "runs.log": (p) => ({
        entries:
          p.run_id === "run-0"
            ? entries([{ type: "text", text: "First go." }, call("Edit", "a.rs"), result("Edit")], NOW - 49 * MIN)
            : entries([{ type: "text", text: "Second go." }]),
      }),
    });
    const list = within(await screen.findByRole("region", { name: "What happened" }));
    const line = (await list.findByText(/worked for 6 min and finished\. Cost \$0\.21\./)).closest("details")!;
    expect(line).not.toHaveAttribute("open");
    expect(line).toHaveTextContent("First go.");
    expect(line).toHaveTextContent("Finished after 6 min. Cost $0.21.");
    expect(lines().map((l) => l.replace(/^(\d+ \w+ )?\d\d:\d\d/, ""))).toEqual([
      expect.stringContaining("You wrote:"),
      expect.stringContaining("Ada worked for 6 min and finished."),
      "Ada started working.",
      "Second go.",
      "Stopped before it finished.",
    ]);
    expect(lead()).toHaveTextContent("The run was stopped before it finished.");
  });

  it("reads the logs of the newest 20 runs only, and still says each older run in one line with nothing to open", async () => {
    // 22 runs, newest first as the computer sends them: run-21 is the newest, run-0 the oldest.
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
    // The newest run's last words are the lead; the 19 before it each open; the two oldest are said too.
    await waitFor(() => expect(lead()).toHaveTextContent("Words of run-21."));
    await waitFor(() => expect(happened().querySelectorAll("details.earlier")).toHaveLength(19));
    const earlier = Array.from(happened().querySelectorAll(":scope > ol.story > li")).filter((li) =>
      /Ada worked for .* and finished\./.test(li.textContent ?? ""),
    );
    expect(earlier).toHaveLength(21);
    expect(earlier.filter((li) => li.querySelector("details") === null)).toHaveLength(2);
    // Oldest first: the two with nothing to open are the first two runs of the task.
    expect(earlier[0]!.querySelector("details")).toBeNull();
    expect(earlier[1]!.querySelector("details")).toBeNull();
    expect(earlier[2]!.querySelector("details")).not.toBeNull();
    // No log of an older run was asked for.
    expect(asked.size).toBe(20);
    expect(asked.has("run-0")).toBe(false);
    expect(asked.has("run-1")).toBe(false);
    expect(happened()).not.toHaveTextContent("Words of run-0.");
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
    await screen.findByText("Finished after 12 min. Cost $0.38.");
    const text = lines();
    const at = (needle: string) => text.findIndex((t) => t.includes(needle));
    expect(at("Ada started working.")).toBeLessThan(at("Please check the logout too."));
    expect(text[at("Ada started working.")]).toContain("Ran the tests.");
    expect(at("Ada commented: Logout is fine.")).toBeGreaterThan(at("Please check the logout too."));
    // The answer is the lead, in full, and is not said a second time in the list.
    expect(lead()).toHaveTextContent("All 14 tests pass.");
    expect(happened()).not.toHaveTextContent("All 14 tests pass.");
    // The list ends with how the run ended.
    expect(text[text.length - 1]).toContain("Finished after 12 min. Cost $0.38.");
    // The task is still open: its cost is so far.
    expect(meta()).toHaveTextContent("$0.38 so far");
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("lists the links the agent wrote, a pull request first, and none of the owner's", async () => {
    const comments: TaskComment[] = [
      { id: "c1", task_id: TASK.id, author: "user", body: "Like https://example.com/mine", created_at: NOW - 15 * MIN },
      { id: "c2", task_id: TASK.id, author: `agent:${ADA.id}`, body: "Notes: https://zerohead.app/docs.", created_at: NOW - 10 * MIN },
    ];
    await page({
      "tasks.comments": () => ({ comments }),
      "runs.list": () => ({ runs: [run("run-1", "succeeded", { result_text: "Opened https://github.com/Adoms-io/zerohead/pull/93" })] }),
      "runs.log": () => ({ entries: entries([{ type: "text", text: "Working on it." }]) }),
    });
    const side = await screen.findByRole("complementary", { name: "Links" });
    const found = within(side).getAllByRole("link");
    expect(found.map((a) => a.textContent)).toEqual(["Pull request Adoms-io/zerohead #93", "zerohead.app/docs"]);
    expect(found[0]).toHaveAttribute("href", "https://github.com/Adoms-io/zerohead/pull/93");
    expect(found[0]).toHaveAttribute("target", "_blank");
    expect(found[0]).toHaveAttribute("rel", "noopener noreferrer");
  });

  it("has no Links when the agent wrote none", async () => {
    await page({ "runs.list": () => ({ runs: [run("run-1", "succeeded", { result_text: "Done." })] }) });
    await screen.findByText(/Finished/);
    expect(screen.queryByRole("complementary", { name: "Links" })).toBeNull();
  });

  it("is done: when it finished and after how long, what it cost, and under the answer what it left", async () => {
    const user = userEvent.setup();
    const done = run("run-1", "succeeded", { cost_e7: 3_800_000, result_text: "Fixed.\n\nAll 14 tests pass." });
    await page({
      "tasks.get": () => ({ task: { ...TASK, status: "done" } }),
      "runs.list": () => ({ runs: [done] }),
      "runs.log": () => ({
        entries: entries([
          call("Edit", "/work/site/src/auth/session.rs"),
          result("Edit"),
          call("mcp__zerohead__memory_write", "knowledge/login-flow.md"),
          result("mcp__zerohead__memory_write"),
          { type: "finished", outcome: "succeeded", exit_code: 0, result_text: "Fixed.\n\nAll 14 tests pass.", error: null },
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
    await screen.findByText("Finished after 12 min. Cost $0.38.");
    expect(meta().textContent).toMatch(/Finished \d\d:\d\d, after 12 min/);
    expect(meta()).toHaveTextContent("$0.38");
    expect(meta()).not.toHaveTextContent("so far");
    // The answer keeps its own lines.
    expect(lead().querySelector(".lead-now")!.textContent).toBe("Fixed.\n\nAll 14 tests pass.");
    // What it left is under the answer, each a click away.
    const links = within(lead());
    await user.click(links.getByRole("button", { name: "1 file changed" }));
    expect(lead()).toHaveTextContent("src/auth/session.rs");
    await user.click(links.getByRole("button", { name: "1 memory page written" }));
    expect(links.getByRole("link", { name: "Login flow" })).toHaveAttribute("href", "/memory/page/knowledge/login-flow.md");
    expect(links.getByRole("link", { name: "Handoff" })).toHaveAttribute("href", "/memory/page/handoffs/task-14.md");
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
    await screen.findByText("Failed after 12 min. Exited with code 1.");
    // The lead says why, with the error's own lines in the code font, and what to do next.
    expect(lead()).toHaveTextContent("The run failed after 12 min. Exited with code 1.");
    expect(lead().querySelector("pre")).toHaveTextContent("no space left on device");
    expect(lead()).toHaveTextContent(
      "It will not be retried automatically. Write to Ada below to have it try again.",
    );
    // The list says how it ended in one line, without the output and without the note.
    expect(happened()).not.toHaveTextContent("no space left");
    expect(happened()).not.toHaveTextContent("retried");
    expect(happened()).toHaveTextContent("Built the project. It did not work.");
    // A failure is plain text with an icon: no amber in the lead.
    expect(lead().querySelector(".you-text")).toBeNull();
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
    expect(card).not.toHaveTextContent("more in the details");
    expect(meta()).toHaveTextContent("Waiting on you");
    // The approval is said once in "What happened", with its answer to come.
    await waitFor(() =>
      expect(within(happened()).getAllByText(/Asked you to approve: Run the database migration\./)).toHaveLength(1),
    );
    expect(happened()).toHaveTextContent("Waiting for you.");
    // The request is the last line, and no "Finished" follows it. The slip is the lead.
    expect(lines()[lines().length - 1]).toContain("Waiting for you.");
    expect(happened()).not.toHaveTextContent("Finished");
    expect(screen.queryByRole("region", { name: "Now" })).toBeNull();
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
      // `all` is the newest 200; the pending list is every pending one.
      "approvals.list": (p) => ({ approvals: p.status === "pending" ? [approval({ created_at: 5 })] : newer }),
    });
    const card = await screen.findByRole("region", { name: "Waiting on you" });
    expect(card).toHaveTextContent("Ada asks: Run the database migration.");
    expect(meta()).toHaveTextContent("Waiting on you");
    await waitFor(() => expect(happened()).toHaveTextContent("Waiting for you."));
    expect(calls.some((c) => c.method === "approvals.list" && c.params.status === "pending")).toBe(true);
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

  it("says when the details hold more code blocks than the card shows", async () => {
    await page({
      "approvals.list": () => ({
        approvals: [approval({ details: "Two steps.\n\n```\nfirst\n```\n\n```\nsecond\n```\n\n```\nthird\n```" })],
      }),
    });
    const card = await screen.findByRole("region", { name: "Waiting on you" });
    expect(card.querySelector("pre")).toHaveTextContent("first");
    expect(card).toHaveTextContent("and 2 more in the details");
  });

  it("describes the history again only when what it reads changes, not on every render", async () => {
    const user = userEvent.setup();
    await page({
      "runs.list": () => ({ runs: [run("run-1", "succeeded")] }),
      "runs.log": () => ({ entries: entries([{ type: "text", text: "Found it." }]) }),
    });
    await within(await screen.findByRole("region", { name: "Now" })).findByText("Found it.");
    await new Promise((r) => setTimeout(r, 50));
    const calls = () => vi.mocked(whatHappened).mock.calls.length;
    const before = calls();
    await user.type(screen.getByLabelText("Write to Ada about this task"), "typing here");
    expect(calls()).toBe(before);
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

  it("shows a long message shortened, with the whole text a click away", async () => {
    const user = userEvent.setup();
    const long = `${"The cause is in the session module. ".repeat(8)}That is all.`;
    await page({
      "runs.list": () => ({ runs: [run("run-1", "running")] }),
      "runs.log": () => ({ entries: entries([{ type: "text", text: long }]) }),
    });
    const show = await screen.findByRole("button", { name: "Show all" });
    expect(show).toHaveAttribute("aria-expanded", "false");
    await user.click(show);
    expect(await screen.findByText(long)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Show less" })).toHaveAttribute("aria-expanded", "true");
  });
});
