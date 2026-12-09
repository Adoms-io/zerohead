import type { Agent, Task, Team } from "../api/types";
import { countWord } from "./agentsState";

/**
 * Teams (plan/22): where a team sits, what its rows say, and the orders the Team page, the
 * sidebar and the Tasks list draw them in. Pure, so every rule has a test.
 */

const byAge = (a: Agent, b: Agent) =>
  a.created_at - b.created_at || a.name.localeCompare(b.name) || a.id.localeCompare(b.id);
const teamByAge = (a: Team, b: Team) =>
  a.created_at - b.created_at || a.name.localeCompare(b.name) || a.id.localeCompare(b.id);

/** The team an agent is in, when that team is known (a team still loading counts as none). */
function teamOf(agent: Agent, teams: ReadonlyMap<string, Team>): Team | null {
  return agent.team_id ? (teams.get(agent.team_id) ?? null) : null;
}

export type OutlineRow =
  | {
      kind: "agent";
      agent: Agent;
      /** 0 for the top of the org, then one more for each agent or team it sits under. */
      depth: number;
      manager: Agent | null;
      /** The agents that report to it outside a team, in outline order. */
      reports: Agent[];
      team: Team | null;
    }
  | {
      kind: "team";
      team: Team;
      depth: number;
      members: Agent[];
      /** The agent it sits under, or the team it sits inside; neither at the top. */
      underAgent: Agent | null;
      insideTeam: Team | null;
    };

/**
 * The org tree with its teams, flattened in outline order. Under an agent: its reports that are
 * in no team, then the teams that sit under it. Inside a team: its members (each with what is
 * under it), then its teams. At the top: agents with no manager and no team, then the teams at
 * the top. Older first at each level. Agents on their own are not in it; an agent or team whose
 * place is missing or loops is shown at the top rather than lost.
 */
export function teamOutline(all: readonly Agent[], allTeams: readonly Team[]): OutlineRow[] {
  const agents = all.filter((a) => !a.independent).sort(byAge);
  const teams = [...allTeams].sort(teamByAge);
  const agentById = new Map(agents.map((a) => [a.id, a]));
  const teamById = new Map(teams.map((t) => [t.id, t]));

  const plainReports = new Map<string, Agent[]>();
  const members = new Map<string, Agent[]>();
  const topAgents: Agent[] = [];
  for (const agent of agents) {
    const team = teamOf(agent, teamById);
    if (team) {
      members.set(team.id, [...(members.get(team.id) ?? []), agent]);
      continue;
    }
    const manager = agent.reports_to && agent.reports_to !== agent.id ? agentById.get(agent.reports_to) : undefined;
    if (manager) plainReports.set(manager.id, [...(plainReports.get(manager.id) ?? []), agent]);
    else topAgents.push(agent);
  }
  const teamsUnderAgent = new Map<string, Team[]>();
  const teamsInside = new Map<string, Team[]>();
  const topTeams: Team[] = [];
  for (const team of teams) {
    if (team.parent_agent_id && agentById.has(team.parent_agent_id)) {
      teamsUnderAgent.set(team.parent_agent_id, [...(teamsUnderAgent.get(team.parent_agent_id) ?? []), team]);
    } else if (team.parent_team_id && teamById.has(team.parent_team_id)) {
      teamsInside.set(team.parent_team_id, [...(teamsInside.get(team.parent_team_id) ?? []), team]);
    } else {
      topTeams.push(team);
    }
  }

  const rows: OutlineRow[] = [];
  const seenAgents = new Set<string>();
  const seenTeams = new Set<string>();
  const visitAgent = (agent: Agent, depth: number) => {
    if (seenAgents.has(agent.id)) return;
    seenAgents.add(agent.id);
    const reports = plainReports.get(agent.id) ?? [];
    rows.push({
      kind: "agent",
      agent,
      depth,
      manager: agent.reports_to ? (agentById.get(agent.reports_to) ?? null) : null,
      reports,
      team: teamOf(agent, teamById),
    });
    for (const report of reports) visitAgent(report, depth + 1);
    for (const team of teamsUnderAgent.get(agent.id) ?? []) visitTeam(team, depth + 1);
  };
  const visitTeam = (team: Team, depth: number) => {
    if (seenTeams.has(team.id)) return;
    seenTeams.add(team.id);
    rows.push({
      kind: "team",
      team,
      depth,
      members: members.get(team.id) ?? [],
      underAgent: team.parent_agent_id ? (agentById.get(team.parent_agent_id) ?? null) : null,
      insideTeam: team.parent_team_id ? (teamById.get(team.parent_team_id) ?? null) : null,
    });
    for (const member of members.get(team.id) ?? []) visitAgent(member, depth + 1);
    for (const inner of teamsInside.get(team.id) ?? []) visitTeam(inner, depth + 1);
  };
  for (const agent of topAgents) visitAgent(agent, 0);
  for (const team of topTeams) visitTeam(team, 0);
  // What a loop left unreached, at the top.
  for (const agent of agents) visitAgent(agent, 0);
  for (const team of teams) visitTeam(team, 0);
  return rows;
}

/** A team row's second line: "Two agents, under Cora.", "Nobody yet, inside Developers.". */
export function teamRowWords(
  members: readonly Agent[],
  underAgent: Pick<Agent, "name"> | null,
  insideTeam: Pick<Team, "name"> | null,
): string {
  const who =
    members.length === 0
      ? "Nobody yet"
      : `${capital(countWord(members.length))} ${members.length === 1 ? "agent" : "agents"}`;
  const where = insideTeam ? `inside ${insideTeam.name}` : underAgent ? `under ${underAgent.name}` : "under you";
  return `${who}, ${where}.`;
}

function capital(text: string): string {
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/**
 * The read-only Reports to line of an agent in a team: "Reports to Cora, through Design", or
 * "Reports to you, through Ops" for a team at the top. `null` for an agent in no known team.
 */
export function reportsThroughWords(
  agent: Pick<Agent, "team_id" | "reports_to">,
  teams: readonly Team[],
  agents: readonly Pick<Agent, "id" | "name">[],
): string | null {
  const team = agent.team_id ? teams.find((t) => t.id === agent.team_id) : undefined;
  if (!team) return null;
  const boss = agent.reports_to ? agents.find((a) => a.id === agent.reports_to) : undefined;
  return `Reports to ${boss ? boss.name : "you"}, through ${team.name}`;
}

/** Where a team sits, said for a menu: "Under Cora", "Inside Developers", "At the top, under you". */
export function teamPlaceWords(
  team: Pick<Team, "parent_agent_id" | "parent_team_id">,
  teams: readonly Pick<Team, "id" | "name">[],
  agents: readonly Pick<Agent, "id" | "name">[],
): string {
  if (team.parent_team_id) {
    const inside = teams.find((t) => t.id === team.parent_team_id);
    return `Inside ${inside?.name ?? "a team"}`;
  }
  if (team.parent_agent_id) {
    const under = agents.find((a) => a.id === team.parent_agent_id);
    return `Under ${under?.name ?? "an agent"}`;
  }
  return "At the top, under you";
}

/** Teams in outline order, each with its depth among teams, for menus and headings. */
export function teamsInOrder(agents: readonly Agent[], teams: readonly Team[]): { team: Team; depth: number }[] {
  const rows = teamOutline(agents, teams).filter((r) => r.kind === "team");
  const depthOf = new Map<string, number>();
  return rows.map((row) => {
    const parent = row.team.parent_team_id ? depthOf.get(row.team.parent_team_id) : undefined;
    const depth = parent === undefined ? 0 : parent + 1;
    depthOf.set(row.team.id, depth);
    return { team: row.team, depth };
  });
}

/** A team's name with the teams it sits inside: "Developers › Frontend". */
export function teamPath(team: Team, teams: readonly Team[]): string {
  const names = [team.name];
  const seen = new Set([team.id]);
  let current = team;
  while (current.parent_team_id && !seen.has(current.parent_team_id)) {
    const parent = teams.find((t) => t.id === current.parent_team_id);
    if (!parent) break;
    names.unshift(parent.name);
    seen.add(parent.id);
    current = parent;
  }
  return names.join(" › ");
}

/**
 * The places a team may move to (its "Sits under" menu): You, every agent that can lead a team
 * (not on its own, and not one in this team or a team within it), and every team that is not
 * this one or within it. The computer still checks the rest.
 */
export function teamPlaces(
  team: Team | null,
  agents: readonly Agent[],
  teams: readonly Team[],
): { agents: Agent[]; teams: Team[] } {
  const inside = new Set<string>();
  if (team) {
    inside.add(team.id);
    let grew = true;
    while (grew) {
      grew = false;
      for (const t of teams) {
        if (t.parent_team_id && inside.has(t.parent_team_id) && !inside.has(t.id)) {
          inside.add(t.id);
          grew = true;
        }
      }
    }
  }
  return {
    agents: agents
      .filter((a) => !a.independent && !(a.team_id && inside.has(a.team_id)))
      .sort(byAge),
    teams: teams.filter((t) => !inside.has(t.id)).sort(teamByAge),
  };
}

/**
 * The agents in sections by team, for the sidebar and the Tasks list: agents in no team first,
 * then each team with members, in outline order. Within a section, the outline's order.
 */
export function agentsByTeam(
  agents: readonly Agent[],
  teams: readonly Team[],
): { team: Team | null; agents: Agent[] }[] {
  const rows = teamOutline(agents, teams).filter((r) => r.kind === "agent");
  const order = new Map<string, number>(rows.map((r, i) => [r.agent.id, i]));
  const sorted = [...agents].sort(
    (a, b) => (order.get(a.id) ?? Infinity) - (order.get(b.id) ?? Infinity) || byAge(a, b),
  );
  const teamById = new Map(teams.map((t) => [t.id, t]));
  const loose = sorted.filter((a) => !teamOf(a, teamById));
  const sections: { team: Team | null; agents: Agent[] }[] = [];
  if (loose.length > 0) sections.push({ team: null, agents: loose });
  for (const { team } of teamsInOrder(agents, teams)) {
    const inTeam = sorted.filter((a) => a.team_id === team.id);
    if (inTeam.length > 0) sections.push({ team, agents: inTeam });
  }
  return sections;
}

/** The agent above a team: the nearest agent it sits under, going up; `null` is the owner. */
export function agentAboveTeam(teamId: string, teams: readonly Team[]): string | null {
  const seen = new Set<string>();
  let current = teams.find((t) => t.id === teamId);
  while (current && !seen.has(current.id)) {
    seen.add(current.id);
    if (current.parent_agent_id) return current.parent_agent_id;
    const parentId = current.parent_team_id;
    current = parentId ? teams.find((t) => t.id === parentId) : undefined;
  }
  return null;
}

/** The teams an agent's Team line offers: every team but those it is the agent above of. */
export function teamsToJoin(
  agent: Pick<Agent, "id">,
  agents: readonly Agent[],
  teams: readonly Team[],
): { team: Team; path: string }[] {
  return teamsInOrder([...agents], [...teams])
    .filter(({ team }) => agentAboveTeam(team.id, teams) !== agent.id)
    .map(({ team }) => ({ team, path: teamPath(team, [...teams]) }));
}

/** The ids of a team and of every team inside it, at any depth. */
export function teamAndInside(teamId: string, teams: readonly Team[]): Set<string> {
  const inside = new Set([teamId]);
  let grew = true;
  while (grew) {
    grew = false;
    for (const t of teams) {
      if (t.parent_team_id && inside.has(t.parent_team_id) && !inside.has(t.id)) {
        inside.add(t.id);
        grew = true;
      }
    }
  }
  return inside;
}

/** The agents a team's budget counts: those in it and in the teams inside it, as they are now. */
export function teamPeople<A extends Pick<Agent, "team_id">>(teamId: string, agents: readonly A[], teams: readonly Team[]): A[] {
  const inside = teamAndInside(teamId, teams);
  return agents.filter((a) => a.team_id != null && inside.has(a.team_id));
}

/**
 * The tasks given to a team that wait on the owner (plan/22 milestone 3): open, given to a team,
 * and no agent to pick for it: the team is at the top, or the agent asked is no longer the agent
 * above, is paused, archived or deleted (not among `agents`, the live list), or let it go without
 * picking (`asked_agent_id` cleared). Each comes with its team, for "Pick an agent in Design".
 * A team still loading counts as none: its tasks are not said until it is known.
 */
export function teamTasksWaiting(
  tasks: readonly Task[],
  agents: readonly Pick<Agent, "id" | "status">[],
  teams: readonly Team[],
): { task: Task; team: Team }[] {
  const waiting: { task: Task; team: Team }[] = [];
  for (const task of tasks) {
    if (!task.assignee_team_id || task.status === "done" || task.status === "cancelled") continue;
    const team = teams.find((t) => t.id === task.assignee_team_id);
    if (!team) continue;
    const above = agentAboveTeam(team.id, teams);
    const asked = task.asked_agent_id ?? null;
    const agent = asked ? agents.find((a) => a.id === asked) : undefined;
    if (!above || asked !== above || !agent || agent.status !== "active") waiting.push({ task, team });
  }
  return waiting;
}

/** A team's value in a task's assignee menu: agents are their id, teams `team:<id>`. */
export const TEAM_ASSIGNEE = "team:";

/** The assignee menu's value for a task: its agent, else its team, else nobody (""). */
export function assigneeValue(task: Pick<Task, "assignee_agent_id" | "assignee_team_id">): string {
  if (task.assignee_agent_id) return task.assignee_agent_id;
  return task.assignee_team_id ? `${TEAM_ASSIGNEE}${task.assignee_team_id}` : "";
}

/**
 * What a choice in the assignee menu sends: an agent or a team (the computer clears the other),
 * or nobody. `withTeams` is off on a computer below level 21, which knows no `assignee_team_id`.
 */
export function assigneeFields(
  value: string,
  withTeams: boolean,
): { assignee_agent_id?: string | null; assignee_team_id?: string | null } {
  if (value.startsWith(TEAM_ASSIGNEE)) return { assignee_team_id: value.slice(TEAM_ASSIGNEE.length) };
  if (value) return { assignee_agent_id: value };
  return withTeams ? { assignee_agent_id: null, assignee_team_id: null } : { assignee_agent_id: null };
}
