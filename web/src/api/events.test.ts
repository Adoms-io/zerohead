import { QueryClient } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";
import { applyEventToQueryCache, mergeRunLogEntries, queryKeys } from "./events";
import type { Run, RunLogEntry, TaskComment } from "./types";

describe("applyEventToQueryCache", () => {
  it("merges streamed run.event frames in seq order without duplicates", () => {
    const qc = new QueryClient();
    const run: Run = {
      id: "run-1",
      agent_id: "agent-1",
      task_id: "task-1",
      status: "running",
      started_at: 1000,
      finished_at: null,
      exit_code: null,
      error: null,
      session_id: null,
      result_text: null,
      input_tokens: null,
      output_tokens: null,
      cost_e7: null,
      created_at: 1000,
      updated_at: 1000,
    };
    qc.setQueryData(queryKeys.run("c1", "run-1"), run);

    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 1,
      event: "run.event",
      data: {
        run_id: "run-1",
        entry: { seq: 2, at: 1020, event: { type: "text", text: "Working…" } },
      },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 2,
      event: "run.event",
      data: {
        run_id: "run-1",
        entry: { seq: 1, at: 1000, event: { type: "started", pid: 42 } },
      },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 3,
      event: "run.event",
      data: {
        run_id: "run-1",
        entry: {
          seq: 3,
          at: 1050,
          event: {
            type: "usage",
            input_tokens: 120,
            output_tokens: 45,
            cost_e7: 50000,
          },
        },
      },
    });

    const entries = qc.getQueryData<RunLogEntry[]>(
      queryKeys.runLog("c1", "run-1"),
    );
    expect(entries?.map((e) => e.seq)).toEqual([1, 2, 3]);

    const updatedRun = qc.getQueryData<Run>(queryKeys.run("c1", "run-1"));
    expect(updatedRun?.input_tokens).toBe(120);
    expect(updatedRun?.output_tokens).toBe(45);
    expect(updatedRun?.cost_e7).toBe(50000);
  });

  it("appends comment.created to task comments without duplicating", () => {
    const qc = new QueryClient();
    const comment: TaskComment = {
      id: "com-1",
      task_id: "task-1",
      author: "agent:a1",
      body: "Done by the fake agent.",
      created_at: 2000,
    };

    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 1,
      event: "comment.created",
      data: { comment },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 2,
      event: "comment.created",
      data: { comment },
    });

    const list = qc.getQueryData<TaskComment[]>(
      queryKeys.taskComments("c1", "task-1"),
    );
    expect(list).toHaveLength(1);
    expect(list?.[0]?.body).toBe("Done by the fake agent.");
  });

  it("deduplicates entries by seq in mergeRunLogEntries", () => {
    const existing: RunLogEntry[] = [
      { seq: 1, at: 1, event: { type: "started", pid: 10 } },
    ];
    const incoming: RunLogEntry[] = [
      { seq: 1, at: 1, event: { type: "started", pid: 10 } },
      { seq: 2, at: 2, event: { type: "text", text: "Hello" } },
    ];
    expect(mergeRunLogEntries(existing, incoming)).toHaveLength(2);
  });
});
