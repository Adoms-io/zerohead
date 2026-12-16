//! Teams in the terminal (plan/22 milestone 1): the Team tree with its teams, and moving an agent
//! into a team or out of one (`m` on an agent's page), confirmed through `confirm.rs`. Making,
//! renaming and deleting teams is the app's; the terminal shows them and moves people.

use std::collections::{HashMap, HashSet};

use crossterm::event::{KeyCode, KeyEvent};
use zerohead_core::rpc::AgentsUpdateParams;
use zerohead_core::{Agent, AgentStatus, CompanyId, Task, TaskStatus, Team, TeamId};

use crate::browse::Call;
use crate::confirm::{Confirm, ConfirmKey};
use crate::team::OrgRow;

/// The computer has teams (`teams.*`, `Agent.team_id`).
pub const TEAMS_API_LEVEL: u32 = 19;

/// Company memory has a folder per team, `teams/<team id>/` (plan/22 milestone 4).
pub const TEAM_MEMORY_API_LEVEL: u32 = 22;

/// A page's path with its team's folder named by its team, as the app's `teamMemoryPath`:
/// `teams/<id>/brand.md` is `teams/Design/brand.md`. A team not known keeps its id.
pub fn team_memory_path(path: &str, teams: &[Team]) -> String {
    let mut parts = path.splitn(3, '/');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("teams"), Some(id), Some(rest)) => teams
            .iter()
            .find(|team| team.id.as_str() == id)
            .map_or_else(
                || path.to_owned(),
                |team| format!("teams/{}/{rest}", team.name),
            ),
        _ => path.to_owned(),
    }
}

/// A task can be given to a team (`assignee_team_id`, `asked_agent_id`; plan/22 milestone 3).
pub const TEAM_TASKS_API_LEVEL: u32 = 21;

/// The tasks given to a team that wait on the owner, as the app's `teamTasksWaiting`: open,
/// given to a known team, and no agent to pick for it (the team at the top, or the agent asked
/// is no longer the agent above, is paused, archived or deleted, or let it go). `agents` is
/// the live list.
pub fn team_tasks_waiting<'a>(
    tasks: &'a [Task],
    agents: &[Agent],
    teams: &'a [Team],
) -> Vec<(&'a Task, &'a Team)> {
    tasks
        .iter()
        .filter(|task| !matches!(task.status, TaskStatus::Done | TaskStatus::Cancelled))
        .filter_map(|task| {
            let team = teams
                .iter()
                .find(|t| Some(&t.id) == task.assignee_team_id.as_ref())?;
            let above = agent_above(team, teams, agents);
            let picks = above.is_some_and(|agent| {
                agent.status == AgentStatus::Active
                    && task.asked_agent_id.as_ref() == Some(&agent.id)
            });
            (!picks).then_some((task, team))
        })
        .collect()
}

#[derive(Debug, Clone)]
pub enum TreeRow<'a> {
    Agent(OrgRow<'a>),
    Team {
        team: &'a Team,
        depth: usize,
        members: usize,
    },
}

/// The org tree with its teams, in the app's order (`teamOutline`): under an agent, its reports
/// in no team, then the teams under it; inside a team, its members, then its teams; at the top,
/// agents with no manager and no team, then the teams at the top. With no teams it is the plain
/// org tree. Nobody is lost: an agent a loop or a missing place leaves out is drawn at the top.
pub fn team_tree<'a>(agents: &'a [Agent], teams: &'a [Team]) -> Vec<TreeRow<'a>> {
    if teams.is_empty() {
        return crate::team::org_tree_rows(agents)
            .into_iter()
            .map(TreeRow::Agent)
            .collect();
    }
    let agent_ids: HashSet<&str> = agents.iter().map(|a| a.id.as_str()).collect();
    let team_ids: HashSet<&str> = teams.iter().map(|t| t.id.as_str()).collect();
    let mut sorted: Vec<&Team> = teams.iter().collect();
    sorted.sort_by_key(|t| (t.created_at, t.name.clone()));

    let in_team = |a: &'a Agent| a.team_id.as_ref().filter(|t| team_ids.contains(t.as_str()));
    let mut plain: HashMap<&str, Vec<&Agent>> = HashMap::new();
    let mut members: HashMap<&str, Vec<&Agent>> = HashMap::new();
    let mut top_agents = Vec::new();
    for agent in agents {
        if let Some(team) = in_team(agent) {
            members.entry(team.as_str()).or_default().push(agent);
        } else if let Some(boss) = agent
            .reports_to
            .as_ref()
            .filter(|b| agent_ids.contains(b.as_str()) && **b != agent.id)
        {
            plain.entry(boss.as_str()).or_default().push(agent);
        } else {
            top_agents.push(agent);
        }
    }
    let mut under_agent: HashMap<&str, Vec<&Team>> = HashMap::new();
    let mut inside_team: HashMap<&str, Vec<&Team>> = HashMap::new();
    let mut top_teams = Vec::new();
    for team in sorted {
        match (&team.parent_agent_id, &team.parent_team_id) {
            (Some(a), _) if agent_ids.contains(a.as_str()) => {
                under_agent.entry(a.as_str()).or_default().push(team)
            }
            (_, Some(t)) if team_ids.contains(t.as_str()) && *t != team.id => {
                inside_team.entry(t.as_str()).or_default().push(team)
            }
            _ => top_teams.push(team),
        }
    }

    struct Walk<'a, 'm> {
        plain: &'m HashMap<&'a str, Vec<&'a Agent>>,
        members: &'m HashMap<&'a str, Vec<&'a Agent>>,
        under_agent: &'m HashMap<&'a str, Vec<&'a Team>>,
        inside_team: &'m HashMap<&'a str, Vec<&'a Team>>,
        seen_agents: HashSet<&'a str>,
        seen_teams: HashSet<&'a str>,
        out: Vec<TreeRow<'a>>,
    }
    impl<'a> Walk<'a, '_> {
        fn agent(&mut self, agent: &'a Agent, depth: usize) {
            if !self.seen_agents.insert(agent.id.as_str()) {
                return;
            }
            let reports = self
                .plain
                .get(agent.id.as_str())
                .cloned()
                .unwrap_or_default();
            let teams = self
                .under_agent
                .get(agent.id.as_str())
                .cloned()
                .unwrap_or_default();
            let direct = reports.len()
                + teams
                    .iter()
                    .map(|t| self.members.get(t.id.as_str()).map_or(0, Vec::len))
                    .sum::<usize>();
            self.out.push(TreeRow::Agent(OrgRow {
                agent,
                depth,
                direct_reports: direct,
            }));
            for report in reports {
                self.agent(report, depth + 1);
            }
            for team in teams {
                self.team(team, depth + 1);
            }
        }
        fn team(&mut self, team: &'a Team, depth: usize) {
            if !self.seen_teams.insert(team.id.as_str()) {
                return;
            }
            let people = self
                .members
                .get(team.id.as_str())
                .cloned()
                .unwrap_or_default();
            self.out.push(TreeRow::Team {
                team,
                depth,
                members: people.len(),
            });
            for agent in people {
                self.agent(agent, depth + 1);
            }
            for inner in self
                .inside_team
                .get(team.id.as_str())
                .cloned()
                .unwrap_or_default()
            {
                self.team(inner, depth + 1);
            }
        }
    }
    let mut walk = Walk {
        plain: &plain,
        members: &members,
        under_agent: &under_agent,
        inside_team: &inside_team,
        seen_agents: HashSet::new(),
        seen_teams: HashSet::new(),
        out: Vec::new(),
    };
    for agent in top_agents {
        walk.agent(agent, 0);
    }
    for team in top_teams {
        walk.team(team, 0);
    }
    for agent in agents {
        walk.agent(agent, 0);
    }
    walk.out
}

/// The agents of the tree, in its order: what j/k move over and Enter opens.
pub fn tree_agents<'a>(rows: &[TreeRow<'a>]) -> Vec<OrgRow<'a>> {
    rows.iter()
        .filter_map(|r| match r {
            TreeRow::Agent(row) => Some(row.clone()),
            TreeRow::Team { .. } => None,
        })
        .collect()
}

/// "Developers › Frontend".
pub fn team_path(team: &Team, teams: &[Team]) -> String {
    let mut names = vec![team.name.clone()];
    let mut at = team.parent_team_id.clone();
    let mut seen = HashSet::from([team.id.clone()]);
    while let Some(id) = at {
        let Some(parent) = teams.iter().find(|t| t.id == id) else {
            break;
        };
        if !seen.insert(parent.id.clone()) {
            break;
        }
        names.push(parent.name.clone());
        at = parent.parent_team_id.clone();
    }
    names.reverse();
    names.join(" › ")
}

/// The agent a team's people report to: the nearest agent above it. `None` is the owner.
pub fn agent_above<'a>(team: &Team, teams: &[Team], agents: &'a [Agent]) -> Option<&'a Agent> {
    let mut at = team;
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(at.id.clone()) {
            return None;
        }
        if let Some(id) = &at.parent_agent_id {
            return agents.iter().find(|a| &a.id == id);
        }
        at = teams
            .iter()
            .find(|t| Some(&t.id) == at.parent_team_id.as_ref())?;
    }
}

/// "Two agents, under Cora." as the tree says it.
pub fn team_line(team: &Team, members: usize, teams: &[Team], agents: &[Agent]) -> String {
    let people = match members {
        0 => "Nobody yet".to_owned(),
        1 => "One agent".to_owned(),
        n => format!("{n} agents"),
    };
    let place = if let Some(inside) = team
        .parent_team_id
        .as_ref()
        .and_then(|id| teams.iter().find(|t| &t.id == id))
    {
        format!("inside {}", inside.name)
    } else {
        match agent_above(team, teams, agents) {
            Some(a) => format!("under {}", a.name),
            None => "reporting to you".to_owned(),
        }
    };
    format!("{people}, {place}.")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveAsk {
    pub agent_id: zerohead_core::AgentId,
    pub agent_name: String,
    pub to: Option<TeamId>,
    pub to_name: Option<String>,
}

/// `m` on an agent's page: pick a team (or No team), then confirm.
#[derive(Debug, Clone)]
pub struct MoveDialog {
    pub agent_id: zerohead_core::AgentId,
    pub agent_name: String,
    pub from: Option<TeamId>,
    /// `None` first ("No team"), then every team by its path.
    pub choices: Vec<(Option<TeamId>, String, String)>,
    pub index: usize,
    pub confirm: Option<Confirm<MoveAsk>>,
}

impl MoveDialog {
    pub fn new(agent: &Agent, teams: &[Team], agents: &[Agent]) -> Self {
        let mut choices = vec![(None, "No team".to_owned(), String::new())];
        let mut sorted: Vec<&Team> = teams.iter().collect();
        sorted.sort_by_key(|t| team_path(t, teams));
        for team in sorted {
            let above = agent_above(team, teams, agents)
                .map_or_else(|| "you".to_owned(), |a| a.name.clone());
            choices.push((Some(team.id.clone()), team_path(team, teams), above));
        }
        let index = choices
            .iter()
            .position(|(id, ..)| id.as_ref() == agent.team_id.as_ref())
            .unwrap_or(0);
        Self {
            agent_id: agent.id.clone(),
            agent_name: agent.name.clone(),
            from: agent.team_id.clone(),
            choices,
            index,
            confirm: None,
        }
    }
}

pub enum MoveKey {
    Stay,
    Close,
    Send(Box<Call>),
}

/// The picker's keys, then the confirmation's. Choosing the team it is in already closes it.
pub fn move_key(d: &mut MoveDialog, key: KeyEvent, company_id: &CompanyId) -> MoveKey {
    if let Some(confirm) = d.confirm.as_mut() {
        return match confirm.key(key) {
            ConfirmKey::Stay => MoveKey::Stay,
            ConfirmKey::Close => {
                d.confirm = None;
                MoveKey::Stay
            }
            ConfirmKey::Send => MoveKey::Send(Box::new(Call::UpdateAgent(AgentsUpdateParams {
                company_id: company_id.clone(),
                agent_id: confirm.kind.agent_id.clone(),
                name: None,
                title: None,
                reports_to: None,
                adapter: None,
                adapter_config: None,
                status: None,
                trust: None,
                heartbeat_interval_s: None,
                instructions: None,
                independent: None,
                can_edit_own_instructions: None,
                use_all_connectors: None,
                team_id: Some(confirm.kind.to.clone()),
                fallback_chain: None,
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
                project_ids: None,
                default_project_id: None,
            }))),
        };
    }
    match key.code {
        KeyCode::Esc => MoveKey::Close,
        KeyCode::Char('j') | KeyCode::Down => {
            if d.index + 1 < d.choices.len() {
                d.index += 1;
            }
            MoveKey::Stay
        }
        KeyCode::Char('k') | KeyCode::Up => {
            d.index = d.index.saturating_sub(1);
            MoveKey::Stay
        }
        KeyCode::Enter => {
            let (to, path, above) = d.choices[d.index].clone();
            if to == d.from {
                return MoveKey::Close;
            }
            let name = &d.agent_name;
            let (title, body) = match &to {
                Some(_) => (
                    format!("Move {name} to {path}?"),
                    format!("{name} will report to {above}, the agent above {path}. Nothing runs."),
                ),
                None => (
                    format!("Take {name} out of its team?"),
                    format!("{name} keeps its manager and is in no team. Nothing runs."),
                ),
            };
            d.confirm = Some(Confirm::new(
                MoveAsk {
                    agent_id: d.agent_id.clone(),
                    agent_name: name.clone(),
                    to: to.clone(),
                    to_name: to.as_ref().map(|_| path),
                },
                title,
                body,
                "Move",
                "Moving…",
            ));
            MoveKey::Stay
        }
        _ => MoveKey::Stay,
    }
}

/// What the status line says once the move is saved.
pub fn moved_words(ask: &MoveAsk) -> String {
    match &ask.to_name {
        Some(path) => format!("Moved {} to {path}.", ask.agent_name),
        None => format!("{} is in no team now.", ask.agent_name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use zerohead_core::AgentId;

    fn agent(id: &str, name: &str, boss: Option<&str>, team: Option<&str>) -> Agent {
        let mut a: Agent = serde_json::from_value(serde_json::json!({
            "id": id, "company_id": "c", "name": name, "title": "", "reports_to": boss,
            "adapter": "process", "adapter_config": {}, "status": "active", "trust": "trusted",
            "heartbeat_interval_s": 0, "instructions": "", "budget_blocked": false,
            "created_at": 1, "updated_at": 1
        }))
        .unwrap_or_else(|e| panic!("agent json: {e}"));
        a.team_id = team.map(TeamId::from);
        a
    }

    #[test]
    fn a_teams_memory_folder_is_named_by_its_team() {
        let teams = vec![team("design", "Design", Some("cora"), None, 1)];
        assert_eq!(
            team_memory_path("teams/design/brand.md", &teams),
            "teams/Design/brand.md"
        );
        assert_eq!(
            team_memory_path("teams/other/brand.md", &teams),
            "teams/other/brand.md"
        );
        assert_eq!(team_memory_path("knowledge/x.md", &teams), "knowledge/x.md");
    }

    #[test]
    fn a_team_task_waits_on_the_owner_when_nobody_above_can_pick() {
        let mut cora = agent("cora", "Cora", None, None);
        let agents = vec![
            cora.clone(),
            agent("dee", "Dee", Some("cora"), Some("design")),
        ];
        let teams = vec![
            team("design", "Design", Some("cora"), None, 1),
            team("ops", "Ops", None, None, 2),
        ];
        let task = |id: &str, team: &str, asked: Option<&str>, status: &str| -> Task {
            serde_json::from_value(serde_json::json!({
                "id": id, "number": 1, "title": id, "description": "", "kind": "work",
                "status": status, "priority": "medium", "assignee_agent_id": null,
                "assignee_team_id": team, "asked_agent_id": asked, "project_id": null,
                "parent_task_id": null, "checkout_run_id": null, "created_by": "user",
                "status_version": 0, "blocked_by": [], "created_at": 1, "updated_at": 1
            }))
            .unwrap_or_else(|e| panic!("{e}"))
        };
        let tasks = vec![
            task("asked", "design", Some("cora"), "todo"),
            task("let go", "design", None, "todo"),
            task("top", "ops", None, "todo"),
            task("done", "design", None, "done"),
        ];
        let ids = |agents: &[Agent]| -> Vec<String> {
            team_tasks_waiting(&tasks, agents, &teams)
                .iter()
                .map(|(t, team)| format!("{} {}", t.id, team.name))
                .collect()
        };
        assert_eq!(ids(&agents), ["let go Design", "top Ops"]);
        cora.status = AgentStatus::Paused;
        assert_eq!(ids(&[cora]), ["asked Design", "let go Design", "top Ops"]);
        // Cora archived: not among the live agents.
        assert_eq!(
            ids(&agents[1..]),
            ["asked Design", "let go Design", "top Ops"]
        );
    }

    fn team(id: &str, name: &str, agent: Option<&str>, inside: Option<&str>, at: i64) -> Team {
        Team {
            id: TeamId::from(id),
            name: name.into(),
            parent_agent_id: agent.map(AgentId::from),
            parent_team_id: inside.map(TeamId::from),
            created_at: at,
            updated_at: at,
        }
    }

    fn names(rows: &[TreeRow<'_>]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                TreeRow::Agent(a) => format!("{}{}", "  ".repeat(a.depth), a.agent.name),
                TreeRow::Team { team, depth, .. } => {
                    format!("{}[{}]", "  ".repeat(*depth), team.name)
                }
            })
            .collect()
    }

    #[test]
    fn the_tree_puts_teams_under_their_agent_with_their_people_inside() {
        let agents = vec![
            agent("cora", "Cora", None, None),
            agent("dee", "Dee", Some("cora"), Some("design")),
            agent("fay", "Fay", Some("cora"), Some("front")),
            agent("pat", "Pat", Some("cora"), None),
        ];
        let teams = vec![
            team("design", "Design", Some("cora"), None, 1),
            team("dev", "Developers", Some("cora"), None, 2),
            team("front", "Frontend", None, Some("dev"), 3),
            team("back", "Backend", None, Some("dev"), 4),
        ];
        let rows = team_tree(&agents, &teams);
        assert_eq!(
            names(&rows),
            [
                "Cora",
                "  Pat",
                "  [Design]",
                "    Dee",
                "  [Developers]",
                "    [Frontend]",
                "      Fay",
                "    [Backend]",
            ]
        );
        let people = tree_agents(&rows);
        assert_eq!(people.len(), 4);
        assert_eq!(people[0].direct_reports, 2, "Pat and Dee; Fay is deeper");
        assert_eq!(team_path(&teams[2], &teams), "Developers › Frontend");
        assert_eq!(
            team_line(&teams[2], 1, &teams, &agents),
            "One agent, inside Developers."
        );
        assert_eq!(
            team_line(&teams[0], 1, &teams, &agents),
            "One agent, under Cora."
        );
    }

    #[test]
    fn with_no_teams_it_is_the_plain_org_tree() {
        let agents = vec![
            agent("a", "Ada", None, None),
            agent("b", "Bo", Some("a"), None),
        ];
        assert_eq!(names(&team_tree(&agents, &[])), ["Ada", "  Bo"]);
    }

    #[test]
    fn a_team_whose_place_is_gone_is_drawn_at_the_top_and_nobody_is_lost() {
        let agents = vec![agent("dee", "Dee", Some("gone"), Some("design"))];
        let teams = vec![team("design", "Design", Some("gone"), None, 1)];
        assert_eq!(names(&team_tree(&agents, &teams)), ["[Design]", "  Dee"]);
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn moving_asks_first_starts_on_go_back_and_sends_one_update_with_the_team() {
        let agents = vec![
            agent("cora", "Cora", None, None),
            agent("fay", "Fay", Some("cora"), None),
        ];
        let teams = vec![team("back", "Backend", Some("cora"), None, 1)];
        let company = CompanyId::from("c");
        let mut d = MoveDialog::new(&agents[1], &teams, &agents);
        assert_eq!(d.index, 0, "starts on the team it is in: none");
        assert!(matches!(
            move_key(&mut d, press(KeyCode::Enter), &company),
            MoveKey::Close
        ));

        let mut d = MoveDialog::new(&agents[1], &teams, &agents);
        move_key(&mut d, press(KeyCode::Down), &company);
        move_key(&mut d, press(KeyCode::Enter), &company);
        let confirm = d.confirm.as_ref().unwrap_or_else(|| panic!("asks first"));
        assert_eq!(confirm.title, "Move Fay to Backend?");
        assert!(confirm.body.contains("report to Cora"));
        // Enter on Go back sends nothing and goes back to the picker.
        assert!(matches!(
            move_key(&mut d, press(KeyCode::Enter), &company),
            MoveKey::Stay
        ));
        assert!(d.confirm.is_none());
        move_key(&mut d, press(KeyCode::Enter), &company);
        move_key(&mut d, press(KeyCode::Tab), &company);
        let MoveKey::Send(call) = move_key(&mut d, press(KeyCode::Enter), &company) else {
            panic!("Move sends one agents.update");
        };
        let Call::UpdateAgent(params) = *call else {
            panic!("an agents.update");
        };
        assert_eq!(params.team_id, Some(Some(TeamId::from("back"))));
        assert!(params.reports_to.is_none() && params.status.is_none());
        // A held Enter sends nothing more.
        assert!(matches!(
            move_key(&mut d, press(KeyCode::Enter), &company),
            MoveKey::Stay
        ));
        let ask = &d.confirm.as_ref().unwrap_or_else(|| panic!("kept")).kind;
        assert_eq!(moved_words(ask), "Moved Fay to Backend.");
    }

    #[test]
    fn taking_an_agent_out_of_its_team_sends_null() {
        let agents = vec![
            agent("cora", "Cora", None, None),
            agent("fay", "Fay", Some("cora"), Some("back")),
        ];
        let teams = vec![team("back", "Backend", Some("cora"), None, 1)];
        let company = CompanyId::from("c");
        let mut d = MoveDialog::new(&agents[1], &teams, &agents);
        assert_eq!(d.index, 1);
        move_key(&mut d, press(KeyCode::Up), &company);
        move_key(&mut d, press(KeyCode::Enter), &company);
        move_key(&mut d, press(KeyCode::Right), &company);
        let MoveKey::Send(call) = move_key(&mut d, press(KeyCode::Enter), &company) else {
            panic!("sends");
        };
        let Call::UpdateAgent(params) = *call else {
            panic!("an agents.update");
        };
        assert_eq!(params.team_id, Some(None));
        let ask = &d.confirm.as_ref().unwrap_or_else(|| panic!("kept")).kind;
        assert_eq!(moved_words(ask), "Fay is in no team now.");
    }

    #[test]
    fn m_on_an_agent_page_moves_it_only_at_level_19_and_never_an_agent_on_its_own() {
        use crate::team::{Team as TeamState, TeamEffect, TeamOverlay, TeamView, on_team_key};
        let mut sol = agent("sol", "Sol", None, None);
        sol.independent = true;
        let agents = vec![
            agent("cora", "Cora", None, None),
            agent("fay", "Fay", Some("cora"), None),
            sol,
        ];
        let teams = vec![team("back", "Backend", Some("cora"), None, 1)];
        let company = CompanyId::from("c");
        let view = |level, teams| TeamView {
            company_id: &company,
            api_level: level,
            agents: &agents,
            projects: &[],
            harnesses: None,
            archived: &[],
            teams,
            tasks: &[],
            zone: None,
            model_catalogs: None,
            full_subagent_control_company: None,
            is_remote: false,
        };
        let open = |id: &str| TeamState {
            open_agent: Some(id.into()),
            ..TeamState::default()
        };

        let mut state = open("fay");
        assert!(
            on_team_key(
                &mut state,
                press(KeyCode::Char('m')),
                &view(TEAMS_API_LEVEL - 1, &teams)
            )
            .is_none()
        );
        assert!(state.overlay.is_none());

        let mut state = open("fay");
        on_team_key(
            &mut state,
            press(KeyCode::Char('m')),
            &view(TEAMS_API_LEVEL, &teams),
        );
        assert!(matches!(state.overlay, Some(TeamOverlay::Move(_))));

        let mut state = open("sol");
        let said = on_team_key(
            &mut state,
            press(KeyCode::Char('m')),
            &view(TEAMS_API_LEVEL, &teams),
        );
        assert!(
            matches!(said, Some(TeamEffect::Notice(n)) if n == "Sol works on its own, so it is in no team.")
        );
        assert!(state.overlay.is_none());
    }
}
