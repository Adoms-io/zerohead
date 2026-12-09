import { describe, expect, it } from "vitest";
import type { Agent, Task, Team } from "../api/types";
import {
  agentsByTeam,
  reportsThroughWords,
  teamOutline,
  teamPath,
  teamPlaces,
  teamPlaceWords,
  teamRowWords,
  teamsInOrder,
  teamsToJoin,
  teamTasksWaiting,
  assigneeFields,
  assigneeValue,
} from "./teams";

let clock = 0;
function agent(id: string, extra: Partial<Agent> = {}): Agent {
  clock += 1;
  return {
    id,
    name: id,
    title: "Engineer",
    reports_to: null,
    adapter: "claude_code",
    adapter_config: {},
    status: "active",
    trust: "trusted",
    heartbeat_interval_s: null,
    instructions: "",
    created_at: clock,
    updated_at: clock,
    ...extra,
  };
}

function team(id: string, extra: Partial<Team> = {}): Team {
  clock += 1;
  return { id, name: id, created_at: clock, updated_at: clock, ...extra };
}

/** Cora at the top; Design and Developers under her; Frontend and Backend inside Developers. */
function org() {
  const cora = agent("Cora");
  const teams = [
    team("Design", { parent_agent_id: "Cora" }),
    team("Developers", { parent_agent_id: "Cora" }),
    team("Frontend", { parent_team_id: "Developers" }),
    team("Backend", { parent_team_id: "Developers" }),
  ];
  const agents = [
    cora,
    agent("Dee", { team_id: "Design", reports_to: "Cora" }),
    agent("Fay", { team_id: "Frontend", reports_to: "Cora" }),
    agent("Ben", { team_id: "Backend", reports_to: "Cora" }),
    agent("Max", { reports_to: "Cora" }),
    agent("Sol", { independent: true }),
  ];
  return { agents, teams };
}

const label = (row: ReturnType<typeof teamOutline>[number]) =>
  `${"  ".repeat(row.depth)}${row.kind === "team" ? `[${row.team.name}]` : row.agent.name}`;

describe("teamOutline", () => {
  it("draws teams as groups under their agent, nested, members inside", () => {
    const { agents, teams } = org();
    expect(teamOutline(agents, teams).map(label)).toEqual([
      "Cora",
      "  Max",
      "  [Design]",
      "    Dee",
      "  [Developers]",
      "    [Frontend]",
      "      Fay",
      "    [Backend]",
      "      Ben",
    ]);
  });

  it("puts teams at the top after the agents at the top, and is the old tree with no teams", () => {
    const ada = agent("Ada");
    const bo = agent("Bo", { reports_to: "Ada" });
    expect(teamOutline([ada, bo], []).map(label)).toEqual(["Ada", "  Bo"]);
    const ops = team("Ops");
    const cy = agent("Cy", { team_id: "Ops" });
    expect(teamOutline([ada, bo, cy], [ops]).map(label)).toEqual(["Ada", "  Bo", "[Ops]", "  Cy"]);
  });

  it("treats a team it does not know yet as none, and loses nothing to a loop", () => {
    const cy = agent("Cy", { team_id: "gone", reports_to: "Ada" });
    const ada = agent("Ada");
    expect(teamOutline([ada, cy], []).map(label)).toEqual(["Ada", "  Cy"]);
    const looped = [team("A", { parent_team_id: "B" }), team("B", { parent_team_id: "A" })];
    expect(teamOutline([], looped).map(label)).toEqual(["[A]", "  [B]"]);
  });
});

describe("words", () => {
  it("says a team's people and place", () => {
    expect(teamRowWords([agent("a"), agent("b")], { name: "Cora" }, null)).toBe("Two agents, under Cora.");
    expect(teamRowWords([agent("a")], null, { name: "Developers" })).toBe("One agent, inside Developers.");
    expect(teamRowWords([], null, null)).toBe("Nobody yet, under you.");
  });

  it("says why an agent in a team reports where it does", () => {
    const { agents, teams } = org();
    const fay = agents.find((a) => a.id === "Fay")!;
    expect(reportsThroughWords(fay, teams, agents)).toBe("Reports to Cora, through Frontend");
    expect(reportsThroughWords({ team_id: "Ops", reports_to: null }, [team("Ops")], agents)).toBe(
      "Reports to you, through Ops",
    );
    expect(reportsThroughWords({ reports_to: "Cora" }, teams, agents)).toBeNull();
  });

  it("names a team's place and path", () => {
    const { agents, teams } = org();
    const frontend = teams.find((t) => t.id === "Frontend")!;
    expect(teamPlaceWords(frontend, teams, agents)).toBe("Inside Developers");
    expect(teamPlaceWords(teams[0]!, teams, agents)).toBe("Under Cora");
    expect(teamPlaceWords(team("Ops"), teams, agents)).toBe("At the top, under you");
    expect(teamPath(frontend, teams)).toBe("Developers › Frontend");
  });
});

describe("orders and menus", () => {
  it("lists teams in outline order with their depth", () => {
    const { agents, teams } = org();
    expect(teamsInOrder(agents, teams).map(({ team, depth }) => `${depth}:${team.name}`)).toEqual([
      "0:Design",
      "0:Developers",
      "1:Frontend",
      "1:Backend",
    ]);
  });

  it("groups agents by team, agents in no team first", () => {
    const { agents, teams } = org();
    expect(
      agentsByTeam(agents, teams).map((s) => `${s.team?.name ?? "-"}: ${s.agents.map((a) => a.name).join(" ")}`),
    ).toEqual(["-: Cora Max Sol", "Design: Dee", "Frontend: Fay", "Backend: Ben"]);
    expect(agentsByTeam(agents, [])).toHaveLength(1);
  });

  it("offers no place inside the team itself or under its own people", () => {
    const { agents, teams } = org();
    const developers = teams.find((t) => t.id === "Developers")!;
    const places = teamPlaces(developers, agents, teams);
    expect(places.teams.map((t) => t.name)).toEqual(["Design"]);
    expect(places.agents.map((a) => a.name)).toEqual(["Cora", "Dee", "Max"]);
    expect(teamPlaces(null, agents, teams).teams).toHaveLength(4);
  });
});

describe("teamsToJoin", () => {
  it("never offers a team the agent is the agent above of", () => {
    const { agents, teams } = org();
    const cora = agents.find((a) => a.id === "Cora")!;
    const max = agents.find((a) => a.id === "Max")!;
    expect(teamsToJoin(cora, agents, teams)).toEqual([]);
    expect(teamsToJoin(max, agents, teams).map((t) => t.path)).toEqual([
      "Design",
      "Developers",
      "Developers › Frontend",
      "Developers › Backend",
    ]);
  });
});

describe("teamTasksWaiting (plan/22 milestone 3)", () => {
  function task(id: string, extra: Partial<Task> = {}): Task {
    return {
      id,
      number: 1,
      title: id,
      description: "",
      kind: "work",
      status: "todo",
      priority: "medium",
      assignee_agent_id: null,
      project_id: null,
      parent_task_id: null,
      checkout_run_id: null,
      created_by: "user",
      status_version: 0,
      blocked_by: [],
      created_at: 1,
      updated_at: 1,
      ...extra,
    } as Task;
  }

  it("is a team task whose agent above is gone, paused, changed or let it go, and nothing else", () => {
    const { agents, teams } = org();
    const top = [...teams, team("Ops")];
    const paused = agents.map((a) => (a.id === "Cora" ? { ...a, status: "paused" as const } : a));
    const asked = { assignee_team_id: "Design", asked_agent_id: "Cora" };
    const tasks = [
      task("asked", asked),
      task("inside", { assignee_team_id: "Frontend", asked_agent_id: "Cora" }),
      task("let go", { assignee_team_id: "Design" }),
      task("someone else asked", { assignee_team_id: "Design", asked_agent_id: "Max" }),
      task("at the top", { assignee_team_id: "Ops" }),
      task("done", { assignee_team_id: "Design", status: "done" }),
      task("an agent's", { assignee_agent_id: "Dee" }),
    ];
    const ids = (list: { task: Task }[]) => list.map((w) => w.task.id);
    expect(ids(teamTasksWaiting(tasks, agents, top))).toEqual(["let go", "someone else asked", "at the top"]);
    // Cora paused: every open team task under her waits on the owner too.
    expect(ids(teamTasksWaiting(tasks, paused, top))).toEqual([
      "asked",
      "inside",
      "let go",
      "someone else asked",
      "at the top",
    ]);
    // Cora archived or deleted: not in the live list.
    const gone = agents.filter((a) => a.id !== "Cora");
    expect(ids(teamTasksWaiting(tasks, gone, top))).toContain("asked");
    expect(teamTasksWaiting([tasks[2]!], agents, top)[0]!.team.name).toBe("Design");
  });
});

describe("the assignee menu (plan/22 milestone 3)", () => {
  it("names an agent by id and a team by team:<id>, and sends one of them", () => {
    expect(assigneeValue({ assignee_agent_id: "Dee" })).toBe("Dee");
    expect(assigneeValue({ assignee_agent_id: null, assignee_team_id: "Design" })).toBe("team:Design");
    expect(assigneeValue({ assignee_agent_id: null })).toBe("");
    expect(assigneeFields("team:Design", true)).toEqual({ assignee_team_id: "Design" });
    expect(assigneeFields("Dee", true)).toEqual({ assignee_agent_id: "Dee" });
    expect(assigneeFields("", true)).toEqual({ assignee_agent_id: null, assignee_team_id: null });
    // A computer below level 21 is never sent a team field.
    expect(assigneeFields("", false)).toEqual({ assignee_agent_id: null });
  });
});
