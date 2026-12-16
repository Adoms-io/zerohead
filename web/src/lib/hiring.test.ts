import { describe, expect, it } from "vitest";
import type { Approval, HireRequest, Project } from "../api/types";
import { decidedWords, deleteSummary, hireFacts, hireSummary, ownInstructionsChoice, ownInstructionsWords } from "./hiring";

const hire: HireRequest = {
  name: "Bo",
  title: "Tester",
  adapter: "claude_code",
  model: "sonnet",
  instructions: "Test every change.",
  reason: "Nobody tests.",
};

function approval(over: Partial<Approval>): Approval {
  return {
    id: "ap1",
    kind: "hire_agent",
    title: "Hire Bo",
    details: "",
    agent_id: "ada",
    run_id: "r1",
    task_id: null,
    blocked_task: false,
    status: "pending",
    decided_by: null,
    decided_at: null,
    reason: null,
    hire,
    created_at: 1,
    updated_at: 1,
    ...over,
  };
}

describe("a hire in words", () => {
  it("says who, what, which tool and why", () => {
    expect(hireFacts(hire)).toEqual([
      { label: "Name", value: "Bo" },
      { label: "Role", value: "Tester" },
      { label: "Tool", value: "Claude Code, model sonnet" },
      { label: "Why", value: "Nobody tests." },
    ]);
    expect(hireFacts({ ...hire, model: undefined })[2]).toEqual({ label: "Tool", value: "Claude Code" });
    expect(hireSummary(hire)).toBe("Wants to hire Bo, Tester, on Claude Code.");
  });

  it("names the attached projects and which one is default", () => {
    const website: Project = { id: "p1", name: "Website", path: "/repo/website", environment: "local", created_at: 1, updated_at: 1 };
    const docs: Project = { id: "p2", name: "Docs", path: "/repo/docs", environment: "local", created_at: 1, updated_at: 1 };
    const projects = [website, docs];
    const hireWithProjects: HireRequest = {
      ...hire,
      project_ids: ["p1", "p2"],
      default_project_id: "p2",
    };
    expect(hireFacts(hireWithProjects, projects)).toEqual([
      { label: "Name", value: "Bo" },
      { label: "Role", value: "Tester" },
      { label: "Tool", value: "Claude Code, model sonnet" },
      { label: "Projects", value: "Website, Docs (default)" },
      { label: "Why", value: "Nobody tests." },
    ]);
    expect(hireFacts(hire, projects)).toEqual([
      { label: "Name", value: "Bo" },
      { label: "Role", value: "Tester" },
      { label: "Tool", value: "Claude Code, model sonnet" },
      { label: "Why", value: "Nobody tests." },
    ]);
  });

  it("names the fallback, the workspace and the start state of a full-control hire", () => {
    expect(
      hireFacts({ ...hire, fallback_mode: "off", workspace_mode: "in_place", paused: true }),
    ).toEqual([
      { label: "Name", value: "Bo" },
      { label: "Role", value: "Tester" },
      { label: "Tool", value: "Claude Code, model sonnet" },
      { label: "Fallback", value: "Off" },
      { label: "Workspace", value: "In place" },
      { label: "Starts paused", value: "Yes" },
      { label: "Why", value: "Nobody tests." },
    ]);
    expect(
      hireFacts({
        ...hire,
        fallback_mode: "custom",
        fallback_chain: [{ adapter: "codex", model: "o3" }],
      }),
    ).toEqual([
      { label: "Name", value: "Bo" },
      { label: "Role", value: "Tester" },
      { label: "Tool", value: "Claude Code, model sonnet" },
      { label: "Fallback", value: "Codex (o3)" },
      { label: "Why", value: "Nobody tests." },
    ]);
    expect(hireFacts({ ...hire, fallback_mode: "inherit" })).toEqual([
      { label: "Name", value: "Bo" },
      { label: "Role", value: "Tester" },
      { label: "Tool", value: "Claude Code, model sonnet" },
      { label: "Fallback", value: "Follows company default" },
      { label: "Why", value: "Nobody tests." },
    ]);
    expect(hireFacts({ ...hire, fallback_mode: "custom" })).toEqual([
      { label: "Name", value: "Bo" },
      { label: "Role", value: "Tester" },
      { label: "Tool", value: "Claude Code, model sonnet" },
      { label: "Fallback", value: "None" },
      { label: "Why", value: "Nobody tests." },
    ]);
  });

  it("says what the decision did", () => {
    const hired = approval({ status: "approved", hire: { ...hire, agent_id: "bo" } });
    expect(decidedWords("approved", hired, "Ada", false)).toBe(
      "Approved. Bo is in the team, paused: resume it to start its introduction. Ada will run again once.",
    );
    const refused = approval({
      status: "rejected",
      reason: "Not hired: Codex is not a connected agent tool, so no agent can run on it.",
    });
    expect(decidedWords("approved", refused, "Ada", false)).toBe(
      "Not hired: Codex is not a connected agent tool, so no agent can run on it. Nothing was made. Ada will run again once.",
    );
    expect(decidedWords("rejected", approval({ status: "rejected" }), "Ada", true)).toBe(
      "Rejected. Ada will run again once, and is shown your reason.",
    );
    expect(decidedWords("approved", approval({ status: "approved", hire: undefined }), "Ada", false)).toBe(
      "Approved. Ada will run again once.",
    );
    const tim = { agent_id: "tim", name: "Tim", title: "Toolsmith" };
    expect(deleteSummary(tim)).toBe("Wants Tim, Toolsmith, deleted for good.");
    expect(decidedWords("approved", approval({ status: "approved", hire: undefined, delete: tim }), "Ada", false)).toBe(
      "Approved. Tim is deleted for good. Ada will run again once.",
    );
    expect(
      decidedWords(
        "approved",
        approval({ status: "rejected", hire: undefined, delete: tim, reason: "Not deleted: Tim is no longer below Ada." }),
        "Ada",
        false,
      ),
    ).toBe("Not deleted: Tim is no longer below Ada. Nothing was deleted. Ada will run again once.");
  });
});

describe("own instructions", () => {
  it("names the effective value and where it comes from", () => {
    expect(ownInstructionsWords(undefined, false)).toBe("Company setting (Off)");
    expect(ownInstructionsWords(null, true)).toBe("Company setting (On)");
    expect(ownInstructionsWords(true, false)).toBe("On");
    expect(ownInstructionsWords(false, true)).toBe("Off");
  });

  it("turns a choice into what agents.update sends", () => {
    expect(ownInstructionsChoice("company")).toBeNull();
    expect(ownInstructionsChoice("on")).toBe(true);
    expect(ownInstructionsChoice("off")).toBe(false);
  });
});
