import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { hasTaskModelOverride, TASK_MODEL_OVERRIDE_API_LEVEL } from "../../api/serverInfo";
import type { Agent, Run, Task } from "../../api/types";
import { formatFallbackRunSentence, formatTaskOverrideRunSentence } from "../../lib/fallback";
import { TaskMetadataCard } from "./TaskMetadataCard";

const BASE_AGENT: Agent = {
  id: "agent-1",
  name: "Ada",
  title: "Engineer",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: { model: "claude-sonnet-4-5", effort: "medium" },
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 1000,
  updated_at: 1000,
};

const BASE_TASK: Task = {
  id: "task-1",
  number: 1,
  title: "Review architecture",
  description: "",
  status: "todo",
  kind: "work",
  priority: "medium",
  project_id: null,
  assignee_agent_id: "agent-1",
  parent_task_id: null,
  created_by: "user",
  checkout_run_id: null,
  status_version: 1,
  blocked_by: [],
  created_at: 1000,
  updated_at: 1000,
};

describe("Per-task model & effort overrides (Phase 1B)", () => {
  it("gates task model overrides on API level 49", () => {
    expect(TASK_MODEL_OVERRIDE_API_LEVEL).toBe(49);
    expect(hasTaskModelOverride({ version: "0.20.0", apiLevel: 48, minAppLevel: 1 })).toBe(false);
    expect(hasTaskModelOverride({ version: "0.21.0", apiLevel: 49, minAppLevel: 1 })).toBe(true);
    expect(hasTaskModelOverride(null)).toBe(false);
  });

  it("never labels primary or task_override runs as fallbacks even with effective_adapter set", () => {
    const primaryRun: Pick<
      Run,
      "effective_adapter" | "effective_model" | "effective_effort" | "fallback_reason" | "model_source"
    > = {
      effective_adapter: "claude_code",
      effective_model: "claude-sonnet-4-5",
      effective_effort: "medium",
      model_source: "agent_default",
    };
    expect(formatFallbackRunSentence(primaryRun, "claude_code")).toBeNull();
    expect(formatTaskOverrideRunSentence(primaryRun, "claude_code")).toBeNull();

    const overrideRun: typeof primaryRun = {
      effective_adapter: "claude_code",
      effective_model: "claude-opus-4-6",
      effective_effort: "high",
      model_source: "task_override",
    };
    expect(formatFallbackRunSentence(overrideRun, "claude_code")).toBeNull();
    expect(formatTaskOverrideRunSentence(overrideRun, "claude_code")).toContain("task's override");
  });

  it("shows override controls for harness assignees, hides for http/process, and clears with null", async () => {
    const onPatch = vi.fn().mockResolvedValue(true);
    const { rerender } = render(
      <TaskMetadataCard
        task={{ ...BASE_TASK, model_override: "claude-opus-4-6", effort_override: "high" }}
        agents={[BASE_AGENT]}
        projects={[]}
        parentCandidates={[]}
        assignee={BASE_AGENT}
        runningNow={false}
        canOverrideModel
        onPatch={onPatch}
        onRunAssignee={vi.fn().mockResolvedValue(undefined)}
      />,
    );

    expect(screen.getByLabelText("Model override")).toBeInTheDocument();
    expect(screen.getByLabelText("Effort override")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Clear override" }));
    expect(onPatch).toHaveBeenCalledWith({ model_override: null, effort_override: null });

    rerender(
      <TaskMetadataCard
        task={BASE_TASK}
        agents={[{ ...BASE_AGENT, adapter: "process" }]}
        projects={[]}
        parentCandidates={[]}
        assignee={{ ...BASE_AGENT, adapter: "process" }}
        runningNow={false}
        canOverrideModel
        onPatch={onPatch}
        onRunAssignee={vi.fn().mockResolvedValue(undefined)}
      />,
    );
    expect(screen.queryByLabelText("Model override")).not.toBeInTheDocument();

    rerender(
      <TaskMetadataCard
        task={BASE_TASK}
        agents={[BASE_AGENT]}
        projects={[]}
        parentCandidates={[]}
        assignee={BASE_AGENT}
        runningNow={false}
        canOverrideModel={false}
        onPatch={onPatch}
        onRunAssignee={vi.fn().mockResolvedValue(undefined)}
      />,
    );
    expect(screen.queryByLabelText("Model override")).not.toBeInTheDocument();
  });
});
