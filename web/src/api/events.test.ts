import { QueryClient, QueryObserver } from "@tanstack/react-query";
import type { InfiniteData } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import {
  applyEventToQueryCache,
  MAX_RETAINED_RUN_LOG_ENTRIES,
  mergeRunLogEntries,
  queryKeys,
} from "./events";
import type {
  Agent,
  Company,
  MemoryChange,
  MemoryChangesResult,
  MemoryPageInfo,
  MemoryProposal,
  Project,
  Run,
  RunLogEntry,
  Task,
  TaskComment,
} from "./types";

const SAMPLE_RUN: Run = {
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

const SAMPLE_COMMENT: TaskComment = {
  id: "com-2",
  task_id: "task-1",
  author: "agent:a1",
  body: "Done by the fake agent.",
  created_at: 2000,
};

describe("applyEventToQueryCache", () => {
  it("never creates a partial cache for unloaded comment or run-log lists (I1 regression)", async () => {
    const qc = new QueryClient({
      defaultOptions: { queries: { staleTime: 30_000, retry: false } },
    });

    // Live events arrive BEFORE the user opens the task or run screen
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 1,
      event: "comment.created",
      data: { comment: SAMPLE_COMMENT },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 2,
      event: "run.event",
      data: {
        run_id: "run-1",
        entry: { seq: 5, at: 1050, event: { type: "text", text: "Late event" } },
      },
    });

    expect(qc.getQueryData(queryKeys.taskComments("c1", "task-1"))).toBeUndefined();
    expect(qc.getQueryData(queryKeys.runLog("c1", "run-1"))).toBeUndefined();

    // Mounting an observer with staleTime: 30_000 MUST still trigger the full fetch
    const fetchComments = vi.fn().mockResolvedValue([
      { ...SAMPLE_COMMENT, id: "com-1", body: "Earlier comment" },
      SAMPLE_COMMENT,
    ]);
    const commentsObserver = new QueryObserver(qc, {
      queryKey: queryKeys.taskComments("c1", "task-1"),
      queryFn: fetchComments,
      staleTime: 30_000,
    });
    const unsub1 = commentsObserver.subscribe(() => {});

    const fetchLog = vi.fn().mockResolvedValue([
      { seq: 1, at: 1000, event: { type: "started", pid: 10 } },
      { seq: 5, at: 1050, event: { type: "text", text: "Late event" } },
    ]);
    const logObserver = new QueryObserver(qc, {
      queryKey: queryKeys.runLog("c1", "run-1"),
      queryFn: fetchLog,
      staleTime: 30_000,
    });
    const unsub2 = logObserver.subscribe(() => {});

    await vi.waitFor(() => {
      expect(fetchComments).toHaveBeenCalledTimes(1);
      expect(fetchLog).toHaveBeenCalledTimes(1);
      expect(
        qc.getQueryData<TaskComment[]>(queryKeys.taskComments("c1", "task-1")),
      ).toHaveLength(2);
      expect(
        qc.getQueryData<RunLogEntry[]>(queryKeys.runLog("c1", "run-1")),
      ).toHaveLength(2);
    });

    unsub1();
    unsub2();
  });

  it("merges streamed run.event frames into an already-loaded log in seq order without duplicates", () => {
    const qc = new QueryClient();
    qc.setQueryData(queryKeys.run("c1", "run-1"), SAMPLE_RUN);
    qc.setQueryData<RunLogEntry[]>(queryKeys.runLog("c1", "run-1"), []);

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

  it("appends comment.created to an already-loaded task comment list without duplicating", () => {
    const qc = new QueryClient();
    qc.setQueryData<TaskComment[]>(queryKeys.taskComments("c1", "task-1"), []);

    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 1,
      event: "comment.created",
      data: { comment: SAMPLE_COMMENT },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 2,
      event: "comment.created",
      data: { comment: SAMPLE_COMMENT },
    });

    const list = qc.getQueryData<TaskComment[]>(
      queryKeys.taskComments("c1", "task-1"),
    );
    expect(list).toHaveLength(1);
    expect(list?.[0]?.body).toBe("Done by the fake agent.");
  });

  it("handles company, project, agent, task and run events without creating unloaded list caches", () => {
    const qc = new QueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    const company: Company = { id: "c1", name: "Acme", created_at: 1, updated_at: 1 };
    const project: Project = {
      id: "p1",
      name: "Core",
      path: "/tmp/core",
      environment: "local",
      created_at: 1,
      updated_at: 1,
    };
    const agent: Agent = {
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
    };
    const task: Task = {
      id: "task-1",
      number: 1,
      title: "Build",
      description: "",
      status: "in_progress",
      kind: "work",
      priority: "high",
      project_id: "p1",
      assignee_agent_id: "agent-1",
      parent_task_id: null,
      created_by: "user",
      checkout_run_id: "run-1",
      status_version: 1,
      blocked_by: [],
      created_at: 1,
      updated_at: 2,
    };

    // Unloaded lists stay undefined
    applyEventToQueryCache(qc, { company_id: "c1", seq: 1, event: "company.created", data: { company } });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 2, event: "project.created", data: { project } });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 3, event: "agent.created", data: { agent } });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 4, event: "task.created", data: { task } });

    expect(qc.getQueryData(queryKeys.companies())).toBeUndefined();
    expect(qc.getQueryData(queryKeys.projects("c1"))).toBeUndefined();
    expect(qc.getQueryData(queryKeys.agents("c1"))).toBeUndefined();
    expect(qc.getQueryData(queryKeys.tasks("c1", {}))).toBeUndefined();
    // Single-entity detail caches are populated
    expect(qc.getQueryData(queryKeys.company("c1"))).toEqual(company);
    expect(qc.getQueryData(queryKeys.agent("c1", "agent-1"))).toEqual(agent);
    expect(qc.getQueryData(queryKeys.task("c1", "task-1"))).toEqual(task);

    // Loaded lists get updated in place (including matching filtered runs lists)
    qc.setQueryData<Company[]>(queryKeys.companies(), []);
    qc.setQueryData<Project[]>(queryKeys.projects("c1"), []);
    qc.setQueryData<Agent[]>(queryKeys.agents("c1"), []);
    qc.setQueryData<Task[]>(queryKeys.tasks("c1", {}), []);
    qc.setQueryData<Run[]>(queryKeys.runs("c1", { limit: 100 }), []);
    qc.setQueryData<Run[]>(queryKeys.runs("c1", { agent_id: "agent-1" }), []);
    qc.setQueryData<Run[]>(queryKeys.runs("c1", { agent_id: "other-agent" }), []);

    applyEventToQueryCache(qc, { company_id: "c1", seq: 5, event: "company.updated", data: { company: { ...company, name: "Acme 2" } } });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 6, event: "project.updated", data: { project } });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 7, event: "agent.updated", data: { agent } });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 8, event: "task.updated", data: { task } });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 9, event: "run.started", data: { run: SAMPLE_RUN } });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 10,
      event: "run.finished",
      data: { run: { ...SAMPLE_RUN, status: "succeeded", finished_at: 2000 } },
    });

    expect(qc.getQueryData<Company[]>(queryKeys.companies())?.[0]?.name).toBe("Acme 2");
    expect(qc.getQueryData<Project[]>(queryKeys.projects("c1"))).toHaveLength(1);
    expect(qc.getQueryData<Agent[]>(queryKeys.agents("c1"))).toHaveLength(1);
    expect(qc.getQueryData<Task[]>(queryKeys.tasks("c1", {}))).toHaveLength(1);
    expect(qc.getQueryData<Run[]>(queryKeys.runs("c1", { limit: 100 }))?.[0]?.status).toBe("succeeded");
    expect(qc.getQueryData<Run[]>(queryKeys.runs("c1", { agent_id: "agent-1" }))?.[0]?.status).toBe("succeeded");
    expect(qc.getQueryData<Run[]>(queryKeys.runs("c1", { agent_id: "other-agent" }))).toEqual([]);
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: queryKeys.runsAll("c1") });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: queryKeys.tasksAll("c1") });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: queryKeys.activityAll("c1") });
  });

  it("run.updated changes a run where a list holds it and never adds it to a list", () => {
    const qc = new QueryClient();
    const run = (id: string, at: number): Run => ({
      ...SAMPLE_RUN,
      id,
      status: "failed",
      created_at: at,
      updated_at: at,
    });
    const newest = queryKeys.runs("c1", { limit: 2 });
    const all = queryKeys.runs("c1", {});
    qc.setQueryData<Run[]>(newest, [run("r9", 9), run("r8", 8)]);
    qc.setQueryData<Run[]>(all, [run("r9", 9), run("r8", 8), run("r1", 1)]);

    const seen: Run = { ...run("r1", 1), seen_at: 50 };
    applyEventToQueryCache(qc, { company_id: "c1", seq: 1, event: "run.updated", data: { run: seen } });

    // The old run is not pushed to the top of the list of the newest two.
    expect(qc.getQueryData<Run[]>(newest)?.map((r) => r.id)).toEqual(["r9", "r8"]);
    // Where it is listed it is replaced, in place.
    expect(qc.getQueryData<Run[]>(all)?.map((r) => r.id)).toEqual(["r9", "r8", "r1"]);
    expect(qc.getQueryData<Run[]>(all)?.[2]?.seen_at).toBe(50);
    expect(qc.getQueryData<Run>(queryKeys.run("c1", "r1"))?.seen_at).toBe(50);
  });

  it("keeps the list of failed runs not yet seen to the runs that fit it", () => {
    const qc = new QueryClient();
    const unseen = queryKeys.runs("c1", { unseen_failed: true, limit: 500 });
    const old: Run = { ...SAMPLE_RUN, id: "r-old", status: "failed", finished_at: 900 };
    qc.setQueryData<Run[]>(unseen, [old]);

    // A run that starts does not join it, so Home does not flash "needs you".
    applyEventToQueryCache(qc, { company_id: "c1", seq: 1, event: "run.started", data: { run: SAMPLE_RUN } });
    expect(qc.getQueryData<Run[]>(unseen)?.map((r) => r.id)).toEqual(["r-old"]);

    // One that fails does.
    const failed: Run = { ...SAMPLE_RUN, status: "failed", finished_at: 2000 };
    applyEventToQueryCache(qc, { company_id: "c1", seq: 2, event: "run.finished", data: { run: failed } });
    expect(qc.getQueryData<Run[]>(unseen)?.map((r) => r.id)).toEqual(["run-1", "r-old"]);

    // Seen on another device: it leaves the list.
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 3,
      event: "run.updated",
      data: { run: { ...old, seen_at: 3000 } },
    });
    expect(qc.getQueryData<Run[]>(unseen)?.map((r) => r.id)).toEqual(["run-1"]);

    // A run that succeeds never joins it.
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 4,
      event: "run.finished",
      data: { run: { ...SAMPLE_RUN, id: "r-ok", status: "succeeded", finished_at: 4000 } },
    });
    expect(qc.getQueryData<Run[]>(unseen)?.map((r) => r.id)).toEqual(["run-1"]);
  });

  it("a late run.finished does not undo a seen mark", () => {
    const qc = new QueryClient();
    const failed: Run = { ...SAMPLE_RUN, status: "failed", finished_at: 2000 };
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 1,
      event: "run.updated",
      data: { run: { ...failed, seen_at: 2500 } },
    });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 2, event: "run.finished", data: { run: failed } });
    expect(qc.getQueryData<Run>(queryKeys.run("c1", "run-1"))?.seen_at).toBe(2500);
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

  it("caps retained run log entries to MAX_RETAINED_RUN_LOG_ENTRIES keeping the latest seqs (M7)", () => {
    const total = MAX_RETAINED_RUN_LOG_ENTRIES + 125;
    const incoming: RunLogEntry[] = Array.from({ length: total }, (_, idx) => ({
      seq: idx + 1,
      at: 1000 + idx,
      event: { type: "text", text: `Line ${idx + 1}` },
    }));
    const merged = mergeRunLogEntries(undefined, incoming);
    expect(merged).toHaveLength(MAX_RETAINED_RUN_LOG_ENTRIES);
    expect(merged[0]?.seq).toBe(126);
    expect(merged[merged.length - 1]?.seq).toBe(total);
  });

  it("handles memory.changed and memory.proposal_created for unloaded vs loaded lists", () => {
    const qc = new QueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    const change1: MemoryChange = {
      id: "abc1111111111111111111111111111111111111",
      author_name: "Ada",
      author_id: "agent:agent-1",
      message: "Record architecture decision",
      changed_at: 2000,
      paths: [{ path: "decisions/arch.md", action: "added" }],
      changed: true,
    };
    const deleteChange: MemoryChange = {
      id: "def2222222222222222222222222222222222222",
      author_name: "user",
      author_id: "user",
      message: "Delete old note",
      changed_at: 3000,
      paths: [{ path: "knowledge/old.md", action: "deleted" }],
      changed: true,
    };
    const proposal1: MemoryProposal = {
      id: "proposal-1000-1",
      path: "knowledge/draft.md",
      content: "# Draft\n",
      author: { name: "Junior", id: "agent:agent-2" },
      message: "Propose draft",
      created_at: 2500,
    };

    // Unloaded lists stay undefined and invalidate so the next visit fetches them
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 1,
      event: "memory.changed",
      data: { change: change1 },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 2,
      event: "memory.proposal_created",
      data: { proposal: proposal1 },
    });

    expect(qc.getQueryData(queryKeys.memoryChanges("c1", 50))).toBeUndefined();
    expect(qc.getQueryData(queryKeys.memoryPages("c1"))).toBeUndefined();
    expect(qc.getQueryData(queryKeys.memoryProposals("c1"))).toBeUndefined();
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: queryKeys.memoryChangesAll("c1"),
    });
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: queryKeys.memoryProposals("c1"),
    });

    // Loaded lists get updated in place without duplicates
    qc.setQueryData<InfiniteData<MemoryChangesResult, string | undefined>>(
      queryKeys.memoryChanges("c1", 50),
      {
        pages: [{ changes: [change1], next_before: null }],
        pageParams: [undefined],
      },
    );
    qc.setQueryData<MemoryPageInfo[]>(queryKeys.memoryPages("c1"), [
      { path: "decisions/arch.md", title: "Arch" },
      { path: "knowledge/old.md", title: "Old" },
    ]);
    qc.setQueryData<MemoryProposal[]>(queryKeys.memoryProposals("c1"), []);

    // Duplicate change1 is ignored; deleteChange is prepended and removes page
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 3,
      event: "memory.changed",
      data: { change: change1 },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 4,
      event: "memory.changed",
      data: { change: deleteChange },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 5,
      event: "memory.proposal_created",
      data: { proposal: proposal1 },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 6,
      event: "memory.proposal_created",
      data: { proposal: proposal1 },
    });

    const loadedFeed = qc.getQueryData<
      InfiniteData<MemoryChangesResult, string | undefined>
    >(queryKeys.memoryChanges("c1", 50));
    expect(loadedFeed?.pages[0]?.changes.map((c) => c.id)).toEqual([
      deleteChange.id,
      change1.id,
    ]);

    const loadedPages = qc.getQueryData<MemoryPageInfo[]>(
      queryKeys.memoryPages("c1"),
    );
    expect(loadedPages?.map((p) => p.path)).toEqual(["decisions/arch.md"]);

    const loadedProposals = qc.getQueryData<MemoryProposal[]>(
      queryKeys.memoryProposals("c1"),
    );
    expect(loadedProposals).toHaveLength(1);
    expect(loadedProposals?.[0]?.id).toBe(proposal1.id);

    // memory.proposal_resolved removes the settled proposal from loaded cache
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 7,
      event: "memory.proposal_resolved",
      data: { proposal_id: proposal1.id, resolution: "rejected" },
    });
    expect(qc.getQueryData<MemoryProposal[]>(queryKeys.memoryProposals("c1"))).toEqual(
      [],
    );
  });

  it("an event about an agent's own memory changes only that memory's lists (plan/14)", () => {
    const qc = new QueryClient();
    const change: MemoryChange = {
      id: "own1111111111111111111111111111111111111",
      author_name: "Sol",
      author_id: "agent:agent-sol",
      message: "Note the owner",
      changed_at: 2000,
      paths: [{ path: "knowledge/owner.md", action: "deleted" }],
      changed: true,
    };
    const proposal: MemoryProposal = {
      id: "proposal-own",
      path: "knowledge/trip.md",
      content: "# Trip\n",
      author: { name: "Sol", id: "agent:agent-sol" },
      message: "Add trip",
      created_at: 2500,
    };
    const page = { path: "knowledge/owner.md", title: "Owner" };
    qc.setQueryData<MemoryPageInfo[]>(queryKeys.memoryPages("c1"), [page]);
    qc.setQueryData<MemoryPageInfo[]>(queryKeys.memoryPages("c1", undefined, "agent-sol"), [page]);
    qc.setQueryData<MemoryProposal[]>(queryKeys.memoryProposals("c1"), []);
    qc.setQueryData<MemoryProposal[]>(queryKeys.memoryProposals("c1", "agent-sol"), []);

    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 1,
      event: "memory.changed",
      data: { change, agent_id: "agent-sol" },
    });
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 2,
      event: "memory.proposal_created",
      data: { proposal, agent_id: "agent-sol" },
    });

    expect(qc.getQueryData(queryKeys.memoryPages("c1"))).toEqual([page]);
    expect(qc.getQueryData(queryKeys.memoryPages("c1", undefined, "agent-sol"))).toEqual([]);
    expect(qc.getQueryData(queryKeys.memoryProposals("c1"))).toEqual([]);
    expect(qc.getQueryData<MemoryProposal[]>(queryKeys.memoryProposals("c1", "agent-sol"))?.map((p) => p.id)).toEqual([
      proposal.id,
    ]);
  });

  it("handles memory.proposal_resolved on unloaded cache and respects path filters on memory.changed", () => {
    const qc = new QueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    // Unloaded proposals cache is invalidated, not seeded
    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 1,
      event: "memory.proposal_resolved",
      data: { proposal_id: "proposal-1-1", resolution: "approved" },
    });
    expect(qc.getQueryData(queryKeys.memoryProposals("c1"))).toBeUndefined();
    expect(invalidateSpy).toHaveBeenCalledWith({
      queryKey: queryKeys.memoryProposals("c1"),
    });

    // Path-filtered feed only accepts changes touching its path
    const filteredKey = queryKeys.memoryChanges("c1", 50, "decisions/arch.md");
    qc.setQueryData<InfiniteData<MemoryChangesResult, string | undefined>>(
      filteredKey,
      { pages: [{ changes: [], next_before: null }], pageParams: [undefined] },
    );

    const unrelated: MemoryChange = {
      id: "aaa1111111111111111111111111111111111111",
      author_name: "Ada",
      author_id: "agent:agent-1",
      message: "Unrelated change",
      changed_at: 1000,
      paths: [{ path: "knowledge/other.md", action: "added" }],
      changed: true,
    };
    const matching: MemoryChange = {
      id: "bbb2222222222222222222222222222222222222",
      author_name: "user",
      author_id: "user",
      message: "Matching change",
      changed_at: 2000,
      paths: [{ path: "decisions/arch.md", action: "modified" }],
      changed: true,
    };

    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 2,
      event: "memory.changed",
      data: { change: unrelated },
    });
    expect(
      qc.getQueryData<InfiniteData<MemoryChangesResult, string | undefined>>(
        filteredKey,
      )?.pages[0]?.changes,
    ).toEqual([]);

    applyEventToQueryCache(qc, {
      company_id: "c1",
      seq: 3,
      event: "memory.changed",
      data: { change: matching },
    });
    expect(
      qc
        .getQueryData<InfiniteData<MemoryChangesResult, string | undefined>>(
          filteredKey,
        )
        ?.pages[0]?.changes.map((c) => c.id),
    ).toEqual([matching.id]);
  });
});

describe("the archive in the cache (plan/12)", () => {
  const BO: Agent = {
    id: "bo",
    name: "Bo",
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
  };

  it("moves an archived agent out of the team, back on restore, and out of both when deleted", () => {
    const qc = new QueryClient();
    qc.setQueryData<Agent[]>(queryKeys.agents("c1"), [BO]);
    qc.setQueryData<Agent[]>(queryKeys.archivedAgents("c1"), []);

    const archived = { ...BO, archived_at: 5 };
    applyEventToQueryCache(qc, { company_id: "c1", seq: 1, event: "agent.updated", data: { agent: archived } });
    expect(qc.getQueryData<Agent[]>(queryKeys.agents("c1"))).toEqual([]);
    expect(qc.getQueryData<Agent[]>(queryKeys.archivedAgents("c1"))).toEqual([archived]);

    const restored = { ...BO, status: "paused" as const };
    applyEventToQueryCache(qc, { company_id: "c1", seq: 2, event: "agent.updated", data: { agent: restored } });
    expect(qc.getQueryData<Agent[]>(queryKeys.agents("c1"))).toEqual([restored]);
    expect(qc.getQueryData<Agent[]>(queryKeys.archivedAgents("c1"))).toEqual([]);

    applyEventToQueryCache(qc, { company_id: "c1", seq: 3, event: "agent.updated", data: { agent: archived } });
    applyEventToQueryCache(qc, { company_id: "c1", seq: 4, event: "agent.deleted", data: { agent_id: "bo" } });
    expect(qc.getQueryData<Agent[]>(queryKeys.agents("c1"))).toEqual([]);
    expect(qc.getQueryData<Agent[]>(queryKeys.archivedAgents("c1"))).toEqual([]);
  });

  it("never puts a deleted agent back in the team or the archive, even on agent.updated", () => {
    const qc = new QueryClient();
    const archived = { ...BO, archived_at: 5 };
    qc.setQueryData<Agent[]>(queryKeys.agents("c1"), []);
    qc.setQueryData<Agent[]>(queryKeys.archivedAgents("c1"), [archived]);
    const gone = { ...archived, deleted_at: 9 };
    applyEventToQueryCache(qc, { company_id: "c1", seq: 1, event: "agent.updated", data: { agent: gone } });
    expect(qc.getQueryData<Agent[]>(queryKeys.agents("c1"))).toEqual([]);
    expect(qc.getQueryData<Agent[]>(queryKeys.archivedAgents("c1"))).toEqual([]);
  });
});

it.each([
  { event: "agent.deleted", data: { agent_id: "a" } },
  { event: "team.deleted", data: { team_id: "t" } },
  { event: "connector.deleted", data: { connector_id: "c" } },
] as const)("invalidates scoped slash catalogs on $event", (frame) => {
  const cache = new QueryClient();
  const key = [...queryKeys.slashCatalog, { surface: "tasks", company_id: "co" }];
  cache.setQueryData(key, []);
  applyEventToQueryCache(cache, { company_id: "co", seq: 1, ...frame });
  expect(cache.getQueryState(key)?.isInvalidated).toBe(true);
});
