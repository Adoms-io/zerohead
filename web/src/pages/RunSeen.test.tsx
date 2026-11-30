import { act, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { Run, RunLogEntry } from "../api/types";
import { latestStep } from "../components/RunLogView";
import { ADA, RpcFailure, renderInShell } from "../test/harness";
import { RunDetailPage } from "./RunDetailPage";
import { TaskDetailPage } from "./TaskDetailPage";

function run(id: string, status: Run["status"], extra: Partial<Run> = {}): Run {
  return {
    id,
    agent_id: ADA.id,
    task_id: "task-1",
    status,
    started_at: 1,
    finished_at: status === "running" ? null : 2,
    exit_code: null,
    error: null,
    session_id: null,
    result_text: null,
    input_tokens: null,
    output_tokens: null,
    cost_e7: null,
    created_at: 1,
    updated_at: 2,
    ...extra,
  };
}

const TASK = {
  id: "task-1",
  number: 1,
  title: "Fix it",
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
  created_at: 1,
  updated_at: 1,
};

afterEach(() => window.localStorage.clear());

describe("the seen mark", () => {
  it("is set when the owner opens a failed run, once", async () => {
    const failed = run("run-f", "failed");
    const { calls } = await renderInShell({
      entry: "/runs/run-f",
      routes: [{ path: "runs/:runId", element: <RunDetailPage /> }],
      handlers: {
        "runs.get": () => ({ run: failed }),
        "runs.log": () => ({ entries: [] }),
        "runs.mark_seen": () => ({ run: { ...failed, seen_at: 3 } }),
      },
    });
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "runs.mark_seen")).toEqual([
        { method: "runs.mark_seen", params: { company_id: "comp-1", run_id: "run-f" } },
      ]),
    );
    await screen.findAllByText("Failed");
    expect(calls.filter((c) => c.method === "runs.mark_seen")).toHaveLength(1);
  });

  it("is not asked for a run that succeeded, is still running, or was already seen", async () => {
    for (const shown of [run("a", "succeeded"), run("b", "running"), run("c", "failed", { seen_at: 9 })]) {
      const { calls } = await renderInShell({
        entry: `/runs/${shown.id}`,
        routes: [{ path: "runs/:runId", element: <RunDetailPage /> }],
        handlers: { "runs.get": () => ({ run: shown }), "runs.log": () => ({ entries: [] }) },
      });
      await waitFor(() => expect(calls.some((c) => c.method === "runs.get")).toBe(true));
      await new Promise((r) => setTimeout(r, 50));
      expect(calls.some((c) => c.method === "runs.mark_seen")).toBe(false);
      document.body.innerHTML = "";
    }
  });

  it("is tried again when the page is looked at again after a failure, then never again", async () => {
    const failed = run("run-f", "failed");
    let fail = true;
    const { calls } = await renderInShell({
      entry: "/runs/run-f",
      routes: [{ path: "runs/:runId", element: <RunDetailPage /> }],
      handlers: {
        "runs.get": () => ({ run: failed }),
        "runs.log": () => ({ entries: [] }),
        "runs.mark_seen": () => {
          if (fail) throw new RpcFailure("internal", "not now");
          return { run: { ...failed, seen_at: 3 } };
        },
      },
    });
    const marks = () => calls.filter((c) => c.method === "runs.mark_seen").length;
    await waitFor(() => expect(marks()).toBe(1));
    // No loop: nothing more happens by itself.
    await new Promise((r) => setTimeout(r, 100));
    expect(marks()).toBe(1);
    fail = false;
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() => expect(marks()).toBe(2));
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await new Promise((r) => setTimeout(r, 100));
    expect(marks()).toBe(2);
  });

  it("is never asked of a computer older than the seen mark", async () => {
    const failed = run("run-f", "failed");
    const { calls } = await renderInShell({
      entry: "/runs/run-f",
      routes: [{ path: "runs/:runId", element: <RunDetailPage /> }],
      handlers: { "runs.get": () => ({ run: failed }), "runs.log": () => ({ entries: [] }) },
      serverApiLevel: 1,
    });
    await screen.findAllByText("Failed");
    await new Promise((r) => setTimeout(r, 50));
    expect(calls.some((c) => c.method === "runs.mark_seen")).toBe(false);
  });

  it("is set for each failed run of a task the owner opens", async () => {
    const { calls } = await renderInShell({
      entry: "/tasks/task-1",
      routes: [{ path: "tasks/:taskId", element: <TaskDetailPage /> }],
      handlers: {
        "tasks.get": () => ({ task: TASK }),
        "tasks.comments": () => ({ comments: [] }),
        "agents.list": () => ({ agents: [ADA] }),
        "runs.list": (p) =>
          p.task_id ? { runs: [run("r2", "failed"), run("r1", "succeeded")] } : { runs: [] },
        "runs.mark_seen": (p) => ({ run: { ...run(p.run_id as string, "failed"), seen_at: 3 } }),
      },
    });
    await waitFor(() =>
      expect(calls.filter((c) => c.method === "runs.mark_seen").map((c) => c.params.run_id)).toEqual(["r2"]),
    );
  });

  it("is tried again for every failed run of a task, not only the one asked last", async () => {
    let fail = true;
    const seen = new Set<string>();
    const { calls } = await renderInShell({
      entry: "/tasks/task-1",
      routes: [{ path: "tasks/:taskId", element: <TaskDetailPage /> }],
      handlers: {
        "tasks.get": () => ({ task: TASK }),
        "tasks.comments": () => ({ comments: [] }),
        "agents.list": () => ({ agents: [ADA] }),
        "runs.list": (p) =>
          p.task_id
            ? { runs: ["r3", "r2"].map((id) => run(id, "failed", seen.has(id) ? { seen_at: 3 } : {})) }
            : { runs: [] },
        "runs.mark_seen": (p) => {
          if (fail) throw new RpcFailure("internal", "not now");
          seen.add(p.run_id as string);
          return { run: run(p.run_id as string, "failed", { seen_at: 3 }) };
        },
      },
    });
    const asked = () => calls.filter((c) => c.method === "runs.mark_seen").map((c) => c.params.run_id);
    await waitFor(() => expect(asked()).toEqual(["r3", "r2"]));
    await new Promise((r) => setTimeout(r, 100));
    expect(asked()).toHaveLength(2);
    fail = false;
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() => expect(asked()).toEqual(["r3", "r2", "r3", "r2"]));
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await new Promise((r) => setTimeout(r, 100));
    expect(asked()).toHaveLength(4);
  });

  it("is not asked again once the computer has said no", async () => {
    const failed = run("run-f", "failed");
    const { calls } = await renderInShell({
      entry: "/runs/run-f",
      routes: [{ path: "runs/:runId", element: <RunDetailPage /> }],
      handlers: {
        "runs.get": () => ({ run: failed }),
        "runs.log": () => ({ entries: [] }),
        "runs.mark_seen": () => {
          throw new RpcFailure("not_found", "no such run");
        },
      },
    });
    const marks = () => calls.filter((c) => c.method === "runs.mark_seen").length;
    await waitFor(() => expect(marks()).toBe(1));
    await new Promise((r) => setTimeout(r, 50));
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await new Promise((r) => setTimeout(r, 100));
    expect(marks()).toBe(1);
  });
});

describe("the latest step of a run", () => {
  const entry = (seq: number, event: RunLogEntry["event"]): RunLogEntry => ({ seq, at: seq, event });

  it("is the last thing the agent did, in one line, never raw process data", () => {
    expect(latestStep(undefined)).toBe("Working");
    expect(latestStep([entry(1, { type: "started", pid: 7 })])).toBe("Working");
    expect(
      latestStep([
        entry(1, { type: "text", text: "Looking at\n  the tests" }),
        entry(2, { type: "usage", input_tokens: 1, output_tokens: 1, cost_e7: null }),
        entry(3, { type: "stderr", line: "noise" }),
      ]),
    ).toBe("Looking at the tests");
    expect(
      latestStep([
        entry(1, { type: "text", text: "First" }),
        entry(2, { type: "tool_call", name: "mcp__zerohead__memory_read", summary: "" }),
      ]),
    ).toBe("Tool call: memory_read");
  });
});
