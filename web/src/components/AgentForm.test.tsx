import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Agent } from "../api/types";
import { AgentForm } from "./AgentForm";

const BOSS: Agent = {
  id: "a-boss",
  name: "Grace",
  title: "VP Engineering",
  reports_to: null,
  adapter: "claude_code",
  adapter_config: { model: "opus", env: { KEEP: "1" } },
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: 300,
  instructions: "Lead the team.",
  created_at: 1,
  updated_at: 1,
};

const WORKER: Agent = {
  id: "a-worker",
  name: "Ada",
  title: "Engineer",
  reports_to: "a-boss",
  adapter: "claude_code",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 2,
  updated_at: 2,
};

const JUNIOR: Agent = {
  id: "a-junior",
  name: "Linus",
  title: "Junior Engineer",
  reports_to: "a-worker",
  adapter: "codex",
  adapter_config: {},
  status: "active",
  trust: "trusted",
  heartbeat_interval_s: null,
  instructions: "",
  created_at: 3,
  updated_at: 3,
};

describe("AgentForm", () => {
  it("creates an agent with adapter config model and command override", async () => {
    const user = userEvent.setup();
    const onCreate = vi.fn().mockResolvedValue(undefined);

    render(
      <AgentForm
        companyId="comp-1"
        agents={[BOSS]}
        onCreate={onCreate}
      />,
    );

    await user.type(screen.getByLabelText("Name"), "Ada");
    await user.type(screen.getByLabelText("Title"), "Staff Engineer");
    await user.selectOptions(screen.getByLabelText("Reports to"), "a-boss");
    await user.selectOptions(screen.getByLabelText("Adapter"), "codex");
    await user.type(screen.getByLabelText("Model"), "gpt-5");
    await user.type(screen.getByLabelText("Command override"), "/usr/local/bin/codex");
    await user.selectOptions(screen.getByLabelText("Memory trust"), "low");
    await user.type(screen.getByLabelText("Heartbeat interval (seconds)"), "600");
    await user.type(screen.getByLabelText("Instructions"), "Write tests first.");

    await user.click(screen.getByRole("button", { name: "Create agent" }));

    expect(onCreate).toHaveBeenCalledWith({
      company_id: "comp-1",
      name: "Ada",
      title: "Staff Engineer",
      reports_to: "a-boss",
      adapter: "codex",
      adapter_config: {
        model: "gpt-5",
        command: "/usr/local/bin/codex",
      },
      trust: "low",
      heartbeat_interval_s: 600,
      instructions: "Write tests first.",
    });
  });

  it("prevents selecting self or descendants as manager and preserves extra adapter_config keys", async () => {
    const user = userEvent.setup();
    const onUpdate = vi.fn().mockResolvedValue(undefined);

    render(
      <AgentForm
        companyId="comp-1"
        agents={[BOSS, WORKER, JUNIOR]}
        agent={BOSS}
        onUpdate={onUpdate}
      />,
    );

    // Boss cannot report to itself, worker, or junior
    const reportsToSelect = screen.getByLabelText("Reports to");
    const optionValues = Array.from(reportsToSelect.querySelectorAll("option")).map(
      (opt) => opt.value,
    );
    expect(optionValues).toEqual([""]);

    // Clear heartbeat and pause
    await user.clear(screen.getByLabelText("Heartbeat interval (seconds)"));
    await user.selectOptions(screen.getByLabelText("Status"), "paused");
    await user.click(screen.getByRole("button", { name: "Save changes" }));

    expect(onUpdate).toHaveBeenCalledWith({
      company_id: "comp-1",
      agent_id: "a-boss",
      name: "Grace",
      title: "VP Engineering",
      reports_to: null,
      adapter: "claude_code",
      adapter_config: { model: "opus", env: { KEEP: "1" } },
      status: "paused",
      trust: "trusted",
      heartbeat_interval_s: null,
      instructions: "Lead the team.",
    });
  });
});
