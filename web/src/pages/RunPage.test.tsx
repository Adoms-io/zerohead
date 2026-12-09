import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import type { Approval, Run, RunLogEntry } from "../api/types";
import { ADA, RpcFailure, type RpcHandlers, renderInShell } from "../test/harness";
import { RunDetailPage } from "./RunDetailPage";

const MIN = 60_000;
const NOW = Date.now();
const START = NOW - 5 * MIN;

function run(status: Run["status"], extra: Partial<Run> = {}): Run {
  const going = status === "running" || status === "queued";
  return {
    id: "run-12345678-abcd",
    agent_id: ADA.id,
    task_id: "task-1",
    status,
    started_at: status === "queued" ? null : START,
    finished_at: going ? null : NOW - MIN,
    exit_code: going ? null : status === "succeeded" ? 0 : 1,
    error: null,
    session_id: "sess-9",
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: START,
    updated_at: NOW - MIN,
    ...extra,
  };
}

const TASK = {
  id: "task-1",
  number: 4,
  title: "Fix the login redirect",
  description: "",
  status: "in_progress",
  kind: "work",
  priority: "medium",
  project_id: null,
  assignee_agent_id: ADA.id,
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  blocked_by: [],
  created_at: 1,
  updated_at: 1,
};

const at = (seconds: number) => START + seconds * 1000;

/** What the agent said and did, with a test run that failed after 62 seconds. */
const LOG: RunLogEntry[] = [
  { seq: 1, at: at(0), event: { type: "started", pid: 849 } },
  { seq: 2, at: at(1), event: { type: "session", id: "sess-9" } },
  { seq: 3, at: at(5), event: { type: "text", text: "I will start with the redirect handler." } },
  { seq: 4, at: at(10), event: { type: "tool_call", name: "Read", summary: "src/auth/redirect.rs" } },
  { seq: 5, at: at(11), event: { type: "tool_result", name: "Read", ok: true, summary: "ok" } },
  { seq: 6, at: at(12), event: { type: "tool_call", name: "Read", summary: "src/auth/session.rs" } },
  { seq: 7, at: at(13), event: { type: "tool_result", name: "Read", ok: true, summary: "ok" } },
  { seq: 8, at: at(20), event: { type: "tool_call", name: "Bash", summary: "cargo test -p web auth" } },
  {
    seq: 9,
    at: at(82),
    event: { type: "tool_result", name: "Bash", ok: false, summary: "test result: FAILED. 13 passed; 1 failed" },
  },
  { seq: 10, at: at(90), event: { type: "usage_window", label: "five_hour", used_pct: 31, resets_at: null } },
];

const ROUTES = [
  { path: "runs/:runId", element: <RunDetailPage /> },
  { path: "tasks/:taskId", element: <div>Task page</div> },
  { path: "runs", element: <div>Runs list</div> },
];

async function open(the: Run, handlers: RpcHandlers = {}, entry = `/runs/${the.id}`) {
  const view = await renderInShell({
    entry,
    routes: ROUTES,
    handlers: {
      "agents.list": () => ({ agents: [ADA] }),
      "agents.get": () => ({ agent: ADA }),
      "tasks.get": () => ({ task: TASK }),
      "runs.get": () => ({ run: the }),
      "runs.log": () => ({ entries: LOG }),
      "runs.mark_seen": () => ({ run: { ...the, seen_at: NOW } }),
      ...handlers,
    },
  });
  await screen.findByRole("heading", { level: 1, name: "Ada on Fix the login redirect" });
  return view;
}

const main = () => screen.getByRole("main");
const lead = () => within(main()).getByRole("region", { name: "Now" });
const facts = () => main().querySelector<HTMLElement>(".meta-row")!;

afterEach(() => window.localStorage.clear());

describe("one run", () => {
  it("is running: the live step leads, the run is told in words, and Stop asks first", async () => {
    const user = userEvent.setup();
    // The tests are the call going on: it has no answer yet.
    const { calls } = await open(run("running"), { "runs.log": () => ({ entries: LOG.slice(0, 8) }) });

    // Where it lives: Tasks, its task's number, then the day and time it started.
    const crumb = main().querySelector<HTMLElement>(".crumb")!;
    expect(within(crumb).getByRole("link", { name: "Tasks" })).toHaveAttribute("href", "/tasks");
    await waitFor(() => expect(within(crumb).getByRole("link", { name: "4" })).toHaveAttribute("href", "/tasks/task-1"));
    expect(crumb.textContent).toMatch(/^Tasks \/ 4 \/ \d+ \w+, \d\d:\d\d$/);

    // The lead is the step going on now, with the water dot; the facts say for how long.
    await waitFor(() => expect(lead()).toHaveTextContent("Running the tests."));
    expect(lead().querySelector('.dot[data-tone="alive"]')).not.toBeNull();
    expect(facts()).toHaveTextContent("Ada");
    expect(facts()).toHaveTextContent("5 min");
    expect(within(facts()).getByRole("link", { name: "Open the task" })).toHaveAttribute("href", "/tasks/task-1");

    // In words by default: the same passages as the task's page, for this run alone.
    const words = within(main()).getByRole("region", { name: "What happened" });
    expect(words).toHaveTextContent("Ada started working.");
    expect(words).toHaveTextContent("I will start with the redirect handler.");
    expect(words.querySelector("details.did summary")).toHaveTextContent("Read 2 files.");
    expect(within(main()).queryByRole("log")).toBeNull();
    const views = within(main()).getByRole("navigation", { name: "Show the run" });
    expect(within(views).getByRole("link", { name: "In words" })).toHaveAttribute("aria-current", "true");
    expect(within(views).getByRole("link", { name: "Raw log" })).toHaveAttribute(
      "href",
      "/runs/run-12345678-abcd?view=raw",
    );

    // Stop is a quiet button that asks first, and the question starts on Go back.
    await user.click(within(facts()).getByRole("button", { name: "Stop" }));
    const dialog = await screen.findByRole("dialog", { name: "Stop Ada's run?" });
    expect(within(dialog).getByRole("button", { name: "Go back" })).toHaveFocus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(calls.some((c) => c.method === "runs.cancel")).toBe(false);

    await user.click(within(facts()).getByRole("button", { name: "Stop" }));
    await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Stop the run" }));
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "runs.cancel")).toEqual([
        { method: "runs.cancel", params: { company_id: "comp-1", run_id: "run-12345678-abcd" } },
      ]),
    );
    // A run that goes is never marked seen.
    expect(calls.some((c) => c.method === "runs.mark_seen")).toBe(false);
  });

  it("shows the raw log from the address: a call and its result on one line, the rest under Technical details", async () => {
    const the = run("running");
    await open(the, {}, `/runs/${the.id}?view=raw`);
    const log = await within(main()).findByRole("log", { name: "Raw log" });
    await waitFor(() => expect(log.querySelectorAll(".ev")).toHaveLength(4));
    const lines = Array.from(log.querySelectorAll<HTMLElement>(".ev"));
    // What the agent said, under its name.
    expect(lines[0]).toHaveAttribute("data-kind", "says");
    expect(lines[0]!.querySelector(".n")).toHaveTextContent("Ada");
    expect(lines[0]!.querySelector(".s")).toHaveTextContent("I will start with the redirect handler.");
    // A quick call that worked says nothing more.
    expect(lines[1]!.querySelector(".n")).toHaveTextContent("Read");
    expect(lines[1]!.querySelector(".s")).toHaveTextContent("src/auth/redirect.rs");
    expect(lines[1]!.querySelector(".o")).toHaveTextContent("");
    expect(lines[1]!.querySelector(".res")).toBeNull();
    // A failed one says so, how long it took, and what its result said.
    expect(lines[3]!.querySelector(".s")).toHaveTextContent("cargo test -p web auth");
    expect(lines[3]!.querySelector(".o")).toHaveTextContent("failed, 1 min");
    expect(lines[3]!.querySelector(".res")).toHaveTextContent("test result: FAILED. 13 passed; 1 failed");
    // The process, the session and the usage window are not lines: they are under a fold.
    expect(log).not.toHaveTextContent("849");
    const tech = main().querySelector("details.tech")!;
    expect(tech).not.toHaveAttribute("open");
    expect(tech.querySelector("summary")).toHaveTextContent("Technical details");
    expect(tech).toHaveTextContent("Run" + "run-1234");
    expect(tech).toHaveTextContent("Session" + "sess-9");
    expect(tech).toHaveTextContent("Process" + "pid 849");
    expect(tech).toHaveTextContent("five_hour 31% used");
    // The words are not on the screen with it.
    expect(within(main()).queryByRole("region", { name: "What happened" })).toBeNull();
    const views = within(main()).getByRole("navigation", { name: "Show the run" });
    expect(within(views).getByRole("link", { name: "Raw log" })).toHaveAttribute("aria-current", "true");
    expect(within(views).getByRole("link", { name: "In words" })).toHaveAttribute("href", `/runs/${the.id}`);
  });

  it("starts the raw log of another run at its newest lines, whatever was opened on the one before", async () => {
    const user = userEvent.setup();
    // 350 calls, each answered: 350 lines, 50 more than the log draws at first.
    const long: RunLogEntry[] = Array.from({ length: 350 }, (_, i) => [
      { seq: 2 * i + 1, at: at(i), event: { type: "tool_call" as const, name: "Read", summary: `src/file-${i}.rs` } },
      { seq: 2 * i + 2, at: at(i), event: { type: "tool_result" as const, name: "Read", ok: true, summary: "ok" } },
    ]).flat();
    const first = run("succeeded", { id: "run-a" });
    const { router } = await open(
      first,
      {
        "runs.get": (p) => ({ run: { ...first, id: p.run_id as string } }),
        "runs.log": () => ({ entries: long }),
      },
      "/runs/run-a?view=raw",
    );
    expect(await within(main()).findByText("Showing the latest 300 of 350 lines.")).toBeInTheDocument();
    // Another run, opened wide; then back to the first, which the app still holds (nothing loads,
    // so the page is not drawn anew in between).
    const shownRun = () => main().querySelector("details.tech dd")?.textContent;
    await router.navigate("/runs/run-b?view=raw");
    await waitFor(() => expect(shownRun()).toBe("run-b"));
    await user.click(await within(main()).findByRole("button", { name: "Show 50 earlier" }));
    expect(within(main()).getByRole("log").querySelectorAll(".ev")).toHaveLength(350);

    await router.navigate("/runs/run-a?view=raw");
    await waitFor(() => expect(shownRun()).toBe("run-a"));
    expect(within(main()).getByRole("log").querySelectorAll(".ev")).toHaveLength(300);
    expect(within(main()).getByRole("button", { name: "Show 50 earlier" })).toBeInTheDocument();
  });

  it("is finished: the answer leads, with when it ended, the tokens and the cost", async () => {
    await open(
      run("succeeded", {
        result_text: "Fixed. The cookie is cleared now.",
        input_tokens: 48_200,
        output_tokens: 3_100,
        cost_e7: 3_812_000,
      }),
    );
    expect(lead()).toHaveTextContent("Fixed. The cookie is cleared now.");
    expect(facts().textContent).toMatch(/Finished \d\d:\d\d, after 4 min/);
    expect(facts()).toHaveTextContent("48.2k tokens in, 3.1k out");
    expect(facts()).toHaveTextContent("$0.3812");
    expect(within(facts()).queryByRole("button", { name: "Stop" })).toBeNull();
    // The answer is said once: the lead, not again in the list, which ends on how it ended.
    const words = within(main()).getByRole("region", { name: "What happened" });
    expect(words).not.toHaveTextContent("Fixed. The cookie is cleared now.");
    expect(words).toHaveTextContent("Finished after 4 min. Cost $0.3812.");
    expect(main().querySelector("details.tech")).toHaveTextContent("pid 849, exit 0");
  });

  it("says an estimate as an estimate, and never a price it does not know", async () => {
    await open(run("succeeded", { input_tokens: 900, output_tokens: 20, estimated_cost_e7: 1_000_000 }));
    expect(facts()).toHaveTextContent("Estimated $0.10");
    // Why it is an estimate is said with the technical details.
    expect(main().querySelector("details.tech")).toHaveTextContent(
      "An estimate: the run ended without reporting its usage.",
    );
  });

  it("is failed: the error is said once, in the lead, with the way to try again", async () => {
    const { calls } = await open(
      run("failed", { error: "exited with code 1: error: could not connect to the database\nerror: gave up" }),
    );
    expect(lead()).toHaveTextContent("The run failed. Exited with code 1.");
    expect(lead().querySelector("pre.cmd")!.textContent).toBe("error: could not connect to the database\nerror: gave up");
    expect(lead()).toHaveTextContent("It will not be retried automatically. Write to Ada on the task to have it try again.");
    expect(within(lead()).getByRole("link", { name: "Write to Ada on the task" })).toHaveAttribute("href", "/tasks/task-1");
    expect(main().querySelectorAll("pre.cmd")).toHaveLength(1);
    expect(facts().textContent).toMatch(/Failed \d\d:\d\d, after 4 min/);
    // A failure is plain text with the icon: nothing in amber once it is open.
    expect(main().querySelector(".you-text")).toBeNull();
    // Opening it is what marks it seen, once.
    await waitFor(() => expect(calls.filter((c) => c.method === "runs.mark_seen")).toHaveLength(1));
  });

  it("ended by asking: the question leads in amber, and it is answered on the task", async () => {
    const the = run("succeeded", { result_text: "All tests pass. I am asking before I run the migration." });
    const asked = {
      id: "ap-1",
      agent_id: ADA.id,
      run_id: the.id,
      task_id: "task-1",
      kind: "action",
      title: "Run the database migration",
      details: "",
      status: "pending",
      created_at: NOW - 2 * MIN,
      updated_at: NOW - 2 * MIN,
    } as unknown as Approval;
    const { calls } = await open(the, { "approvals.list": () => ({ approvals: [asked] }) });
    await waitFor(() => expect(lead()).toHaveTextContent("It ended by asking you to approve: Run the database migration."));
    expect(lead().querySelector(".lead-now")).toHaveClass("you-text");
    expect(within(lead()).getByRole("link", { name: "Answer on the task" })).toHaveAttribute("href", "/tasks/task-1");
    expect(facts().textContent).toMatch(/Ended \d\d:\d\d, after 4 min/);
    // Nothing here decides it: there is no Approve on a run.
    expect(within(main()).queryByRole("button", { name: /Approve/ })).toBeNull();
    expect(calls.some((c) => c.method === "approvals.decide")).toBe(false);
  });

  it("has not started: it says so, and there is nothing to stop", async () => {
    await open(run("queued"), { "runs.log": () => ({ entries: [] }) });
    expect(lead()).toHaveTextContent("Ada is waiting to start.");
    expect(facts()).toHaveTextContent("Waiting to start");
    expect(within(facts()).queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("names a run with no task after its agent alone, and links to no task", async () => {
    const the = run("succeeded", { task_id: null, result_text: "Nothing to do." });
    await renderInShell({
      entry: `/runs/${the.id}`,
      routes: ROUTES,
      handlers: {
        "agents.list": () => ({ agents: [ADA] }),
        "agents.get": () => ({ agent: ADA }),
        "runs.get": () => ({ run: the }),
        "runs.log": () => ({ entries: [] }),
      },
    });
    await screen.findByRole("heading", { level: 1, name: "Ada's run" });
    expect(within(facts()).queryByRole("link", { name: "Open the task" })).toBeNull();
    // A run with no task lives under its agent: Team, the agent, then when.
    const crumb = main().querySelector<HTMLElement>(".crumb")!;
    expect(within(crumb).getByRole("link", { name: "Team" })).toHaveAttribute("href", "/agents");
    expect(within(crumb).getByRole("link", { name: "Ada" })).toHaveAttribute("href", `/agents/${ADA.id}`);
    expect(crumb.textContent).toMatch(/^Team \/ Ada \/ \d+ \w+, \d\d:\d\d$/);
  });

  it("goes back to Tasks when the run cannot be loaded", async () => {
    await renderInShell({
      entry: "/runs/run-x",
      routes: ROUTES,
      handlers: {
        "runs.get": () => {
          throw new RpcFailure("not_found", "no such run");
        },
      },
    });
    expect(await within(main()).findByRole("link", { name: "Back to tasks" })).toHaveAttribute("href", "/tasks");
  });
});
