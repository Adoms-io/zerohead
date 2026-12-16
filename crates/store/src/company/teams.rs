//! Teams (`plan/22`). A team sits under an agent, inside another team, or at the top. Every
//! member reports to the agent above its team: [`settle`] works that out and checks the result
//! in the transaction of each change, so `reports_to` is always right and never loops.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde_json::json;
use zerohead_core::{
    Actor, Agent, AgentId, TEAM_NAME_CHARS, Task, TaskId, Team, TeamId, TeamPlace, now_ms,
};

use super::tasks::insert_activity;
use super::{CompanyDb, agent_from_row, read_agent_with_projects, write_agent};
use crate::db::{get_id, get_opt_id};
use crate::{Result, StoreError};

/// What a change did, so each part can be announced.
#[derive(Debug, Clone, Default)]
pub struct TeamsChanged {
    /// The team the call was about, as it is now (`None` after it was deleted).
    pub team: Option<Team>,
    /// Other teams that moved: the sub-teams of a deleted team, the teams under an archived
    /// agent.
    pub teams: Vec<Team>,
    /// Every agent whose team or manager changed.
    pub agents: Vec<Agent>,
    /// Every task that changed with it: a deleted team's tasks, and a team's task whose asked
    /// agent can no longer pick (`plan/22` milestone 3).
    pub tasks: Vec<Task>,
    /// After a delete: the team as it was, and the id of the budget that went with it.
    pub deleted: Option<(Team, Option<zerohead_core::ids::BudgetId>)>,
}

/// What [`settle`] changed besides the change itself.
pub(super) struct Settled {
    pub agents: Vec<Agent>,
    pub tasks: Vec<Task>,
}

pub(super) fn team_from_row(row: &Row<'_>) -> rusqlite::Result<Team> {
    Ok(Team {
        id: get_id(row, "id")?,
        name: row.get("name")?,
        parent_agent_id: get_opt_id(row, "parent_agent_id")?,
        parent_team_id: get_opt_id(row, "parent_team_id")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn load_teams(conn: &Connection) -> Result<Vec<Team>> {
    let mut statement = conn.prepare("SELECT * FROM teams ORDER BY created_at, id")?;
    let teams = statement.query_map([], team_from_row)?;
    Ok(teams.collect::<rusqlite::Result<_>>()?)
}

fn read_team(conn: &Connection, id: &TeamId) -> Result<Team> {
    conn.query_row(
        "SELECT * FROM teams WHERE id = ?1",
        [id.as_str()],
        team_from_row,
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound(format!("team {id}")))
}

pub(super) fn read_agent(conn: &Connection, id: &AgentId) -> Result<Agent> {
    read_agent_opt(conn, id)?.ok_or_else(|| StoreError::NotFound(format!("agent {id}")))
}

pub(super) fn read_agent_opt(conn: &Connection, id: &AgentId) -> Result<Option<Agent>> {
    read_agent_with_projects(conn, id)
}

/// Agents that are neither archived nor deleted.
fn live_agents(conn: &Connection) -> Result<Vec<Agent>> {
    let mut statement = conn.prepare(
        "SELECT * FROM agents WHERE archived_at IS NULL AND deleted_at IS NULL ORDER BY id",
    )?;
    let mut agents = statement
        .query_map([], agent_from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    super::hydrate_agents_projects(conn, &mut agents)?;
    Ok(agents)
}

fn invalid(message: impl Into<String>) -> StoreError {
    StoreError::Invalid(message.into())
}

/// The agent above a team: the `parent_agent_id` of the nearest team, going up from it, that
/// has one. `None` is the owner. `Err` names a team that sits inside itself.
fn agent_above(
    teams: &HashMap<&TeamId, &Team>,
    id: &TeamId,
) -> std::result::Result<Option<AgentId>, TeamId> {
    let mut seen = HashSet::new();
    let mut current = id;
    loop {
        if !seen.insert(current) {
            return Err(current.clone());
        }
        let Some(team) = teams.get(current) else {
            return Ok(None);
        };
        if let Some(agent) = &team.parent_agent_id {
            return Ok(Some(agent.clone()));
        }
        match &team.parent_team_id {
            Some(parent) => current = parent,
            None => return Ok(None),
        }
    }
}

/// The team and every team inside it, at any depth.
fn team_and_inside(teams: &[Team], root: &TeamId) -> HashSet<TeamId> {
    let mut found = HashSet::from([root.clone()]);
    loop {
        let before = found.len();
        for team in teams {
            if team
                .parent_team_id
                .as_ref()
                .is_some_and(|p| found.contains(p))
            {
                found.insert(team.id.clone());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

fn check_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(invalid("A team needs a name."));
    }
    if name.chars().count() > TEAM_NAME_CHARS {
        return Err(invalid(format!(
            "A team's name is at most {TEAM_NAME_CHARS} characters."
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(invalid("A team's name is one line."));
    }
    Ok(name.to_owned())
}

/// The place as stored, checked: an agent that can lead a team, or a team that exists.
fn resolve_place(
    conn: &Connection,
    place: &TeamPlace,
) -> Result<(Option<AgentId>, Option<TeamId>)> {
    match (&place.agent_id, &place.team_id) {
        (Some(_), Some(_)) => Err(invalid(
            "A team sits under an agent or inside a team, not both.",
        )),
        (Some(agent_id), None) => {
            let agent = read_agent(conn, agent_id)?;
            if agent.deleted_at.is_some() {
                return Err(StoreError::NotFound(format!("agent {agent_id}")));
            }
            if agent.archived_at.is_some() {
                return Err(StoreError::Conflict(format!(
                    "{} is archived, so no team can sit under it.",
                    agent.name
                )));
            }
            if agent.independent {
                return Err(invalid(format!(
                    "{} works on its own, so no team can sit under it.",
                    agent.name
                )));
            }
            Ok((Some(agent.id), None))
        }
        (None, Some(team_id)) => Ok((None, Some(read_team(conn, team_id)?.id))),
        (None, None) => Ok((None, None)),
    }
}

/// Refuses a name another team in the same place already has, ignoring letter case.
fn check_sibling(
    teams: &[Team],
    agent: Option<&AgentId>,
    team: Option<&TeamId>,
    name: &str,
    except: Option<&TeamId>,
) -> Result<()> {
    let lower = name.to_lowercase();
    let clash = teams.iter().any(|other| {
        Some(&other.id) != except
            && other.parent_agent_id.as_ref() == agent
            && other.parent_team_id.as_ref() == team
            && other.name.to_lowercase() == lower
    });
    if clash {
        return Err(invalid(format!(
            "There is already a team called {name} there."
        )));
    }
    Ok(())
}

/// Works out the manager of every agent in a team, checks that teams and managers still form a
/// tree, and reads every agent in `touched` or whose manager changed. Called at the end of
/// every transaction that changes a team or a member.
pub(super) fn settle(tx: &Transaction<'_>, now: i64, touched: &[AgentId]) -> Result<Settled> {
    let teams = load_teams(tx)?;
    let by_id: HashMap<&TeamId, &Team> = teams.iter().map(|t| (&t.id, t)).collect();
    for team in &teams {
        if let Err(looped) = agent_above(&by_id, &team.id) {
            let name = by_id.get(&looped).map_or("A team", |t| t.name.as_str());
            return Err(invalid(format!(
                "{name} cannot sit inside itself or inside a team within it."
            )));
        }
        if let Some(agent_id) = &team.parent_agent_id {
            let agent = read_agent(tx, agent_id)?;
            if agent.archived_at.is_some() || agent.deleted_at.is_some() {
                return Err(StoreError::Conflict(format!(
                    "{} is archived, so no team can sit under it.",
                    agent.name
                )));
            }
            if agent.independent {
                return Err(invalid(format!(
                    "{} works on its own, so no team can sit under it.",
                    agent.name
                )));
            }
        }
    }

    let mut changed: Vec<AgentId> = Vec::new();
    let members: Vec<Agent> = {
        let mut statement = tx.prepare("SELECT * FROM agents WHERE team_id IS NOT NULL")?;
        let mut members: Vec<Agent> = statement
            .query_map([], agent_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for member in &mut members {
            super::hydrate_agent_projects(tx, member)?;
        }
        members
    };
    for member in &members {
        let team_id = member.team_id.as_ref().expect("selected with a team");
        if member.archived_at.is_some() || member.deleted_at.is_some() {
            return Err(StoreError::Conflict(format!(
                "{} is archived.",
                member.name
            )));
        }
        if member.independent {
            return Err(invalid(format!(
                "{} works on its own, so it is in no team.",
                member.name
            )));
        }
        let above = agent_above(&by_id, team_id).unwrap_or(None);
        if above.as_ref() == Some(&member.id) {
            let team = by_id.get(team_id).map_or("that team", |t| t.name.as_str());
            return Err(invalid(format!(
                "{} cannot be in {team}: {team} sits under {}.",
                member.name, member.name
            )));
        }
        if above != member.reports_to {
            tx.execute(
                "UPDATE agents SET reports_to = ?2, updated_at = ?3 WHERE id = ?1",
                params![member.id.as_str(), above.as_ref().map(AgentId::as_str), now],
            )?;
            changed.push(member.id.clone());
        }
    }

    // The reporting tree, through plain managers and teams alike, must not loop.
    let agents = live_agents(tx)?;
    let boss: HashMap<&AgentId, Option<&AgentId>> = agents
        .iter()
        .map(|a| (&a.id, a.reports_to.as_ref()))
        .collect();
    for agent in &agents {
        let mut seen = HashSet::from([&agent.id]);
        let mut current = boss.get(&agent.id).copied().flatten();
        while let Some(next) = current {
            if !seen.insert(next) {
                return Err(invalid(format!(
                    "That would make {} report, through its teams, to someone who reports to {}.",
                    agent.name, agent.name
                )));
            }
            current = boss.get(next).copied().flatten();
        }
    }

    let mut ids: Vec<&AgentId> = Vec::new();
    for id in touched.iter().chain(changed.iter()) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let agents = ids
        .into_iter()
        .map(|id| read_agent(tx, id))
        .collect::<Result<_>>()?;
    let tasks = settle_asks(tx, now)?
        .iter()
        .map(|id| super::tasks::get_task(tx, id))
        .collect::<Result<_>>()?;
    Ok(Settled { agents, tasks })
}

/// A team's task is asked of one agent, the agent above its team when it was given
/// (`plan/22` milestone 3). Once that agent is no longer the agent above (the team moved, the
/// agent was archived), the ask is spent: it is cleared, so the owner is asked, and nobody else
/// is asked in its place. Moving the team back does not ask again. Returns the tasks it cleared.
fn settle_asks(tx: &Transaction<'_>, now: i64) -> Result<Vec<TaskId>> {
    let teams = load_teams(tx)?;
    let by_id: HashMap<&TeamId, &Team> = teams.iter().map(|t| (&t.id, t)).collect();
    let asked: Vec<(TaskId, Option<TeamId>, AgentId)> = {
        let mut statement = tx.prepare(
            "SELECT id, assignee_team_id, asked_agent_id FROM tasks
             WHERE asked_agent_id IS NOT NULL ORDER BY id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                get_id(row, "id")?,
                get_opt_id(row, "assignee_team_id")?,
                get_id(row, "asked_agent_id")?,
            ))
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut cleared = Vec::new();
    for (task, team, agent) in asked {
        let keeps = match &team {
            Some(team) => {
                agent_above(&by_id, team).unwrap_or(None).as_ref() == Some(&agent) && {
                    let agent = read_agent(tx, &agent)?;
                    agent.archived_at.is_none() && agent.deleted_at.is_none()
                }
            }
            None => false,
        };
        if !keeps {
            tx.execute(
                "UPDATE tasks SET asked_agent_id = NULL, updated_at = ?2 WHERE id = ?1",
                params![task.as_str(), now],
            )?;
            super::inbox::sync_team_task_inbox_by_id(tx, &task, now)?;
            cleared.push(task);
        }
    }
    Ok(cleared)
}

/// Moves the teams under `agent` to its own place, for archiving it: inside its team, else under
/// its manager, else the top. Takes it out of its team. Returns the teams that moved.
pub(super) fn move_teams_up_from(
    tx: &Transaction<'_>,
    agent: &Agent,
    now: i64,
) -> Result<Vec<Team>> {
    let (to_agent, to_team) = match (&agent.team_id, &agent.reports_to) {
        (Some(team), _) => (None, Some(team.clone())),
        (None, Some(boss)) => (Some(boss.clone()), None),
        (None, None) => (None, None),
    };
    let under: Vec<String> = {
        let mut statement =
            tx.prepare("SELECT id FROM teams WHERE parent_agent_id = ?1 ORDER BY created_at, id")?;
        let rows = statement.query_map([agent.id.as_str()], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    tx.execute(
        "UPDATE agents SET team_id = NULL WHERE id = ?1",
        [agent.id.as_str()],
    )?;
    let mut moved = Vec::with_capacity(under.len());
    for id in under {
        tx.execute(
            "UPDATE teams SET parent_agent_id = ?2, parent_team_id = ?3, updated_at = ?4
             WHERE id = ?1",
            params![
                id,
                to_agent.as_ref().map(AgentId::as_str),
                to_team.as_ref().map(TeamId::as_str),
                now
            ],
        )?;
        moved.push(read_team(tx, &TeamId::from(id))?);
    }
    Ok(moved)
}

/// The agent to ask about a task given to `team` (`plan/22` milestone 3): the agent above it,
/// when it is active. `None` (a team at the top, or an agent above that is paused) means the
/// task waits for the owner.
pub(super) fn agent_to_ask(conn: &Connection, team: &TeamId) -> Result<Option<AgentId>> {
    read_team(conn, team)?;
    let teams = load_teams(conn)?;
    let by_id: HashMap<&TeamId, &Team> = teams.iter().map(|t| (&t.id, t)).collect();
    let Some(above) = agent_above(&by_id, team).unwrap_or(None) else {
        return Ok(None);
    };
    let agent = read_agent(conn, &above)?;
    let active = agent.status == zerohead_core::AgentStatus::Active
        && agent.archived_at.is_none()
        && agent.deleted_at.is_none();
    Ok(active.then_some(agent.id))
}

/// The agent above `team` as the teams are now (`None`: the owner).
pub(super) fn agent_above_now(conn: &Connection, team: &TeamId) -> Result<Option<AgentId>> {
    let teams = load_teams(conn)?;
    let by_id: HashMap<&TeamId, &Team> = teams.iter().map(|t| (&t.id, t)).collect();
    Ok(agent_above(&by_id, team).unwrap_or(None))
}

/// The teams whose agent above is `agent`: the ones an agent may move its people between.
fn teams_led_by(teams: &[Team], agent: &AgentId) -> Vec<Team> {
    let by_id: HashMap<&TeamId, &Team> = teams.iter().map(|t| (&t.id, t)).collect();
    teams
        .iter()
        .filter(|team| agent_above(&by_id, &team.id).ok().flatten().as_ref() == Some(agent))
        .cloned()
        .collect()
}

/// What a managing agent reaches (`plan/23` §2): `below(A)`, the live agents whose chain of
/// `reports_to` reaches A (never A), and `teams_below(A)`, every team whose agent above is A or
/// one of them (the teams inside such a team have the same agent above).
pub(super) struct Reach {
    pub caller: Agent,
    pub agents: Vec<Agent>,
    pub teams: Vec<Team>,
}

impl Reach {
    pub fn has_agent(&self, id: &AgentId) -> bool {
        self.agents.iter().any(|a| &a.id == id)
    }

    pub fn has_team(&self, id: &TeamId) -> bool {
        self.teams.iter().any(|t| &t.id == id)
    }

    /// "The agents below you: Bo (…), Dee (…)." or "Nobody is below you."
    pub fn agent_words(&self) -> String {
        if self.agents.is_empty() {
            return "Nobody is below you.".to_owned();
        }
        let list: Vec<String> = self
            .agents
            .iter()
            .map(|a| format!("{} ({})", a.name, a.id))
            .collect();
        format!("The agents below you: {}.", list.join(", "))
    }

    /// "The teams below you: Design (…)." or "No team is below you."
    pub fn team_words(&self) -> String {
        if self.teams.is_empty() {
            return "No team is below you.".to_owned();
        }
        let list: Vec<String> = self
            .teams
            .iter()
            .map(|t| format!("{} ({})", t.name, t.id))
            .collect();
        format!("The teams below you: {}.", list.join(", "))
    }

    /// Whether `agent`, live or archived, is the caller's to act on: a live one must be below
    /// it, an archived one must have kept a manager that is the caller or below it. A deleted
    /// one never is.
    pub fn covers(&self, agent: &Agent) -> bool {
        if agent.deleted_at.is_some() || agent.id == self.caller.id {
            return false;
        }
        if agent.archived_at.is_none() {
            return self.has_agent(&agent.id);
        }
        agent
            .reports_to
            .as_ref()
            .is_some_and(|boss| boss == &self.caller.id || self.has_agent(boss))
    }

    /// Refuses a place outside the reach. `None` is the caller itself.
    pub fn check_place(&self, place: &TeamPlace) -> Result<()> {
        match (&place.agent_id, &place.team_id) {
            (None, None) => Err(invalid(
                "A team you make sits under you, under an agent below you, or inside a team \
                 below you, never at the top.",
            )),
            (Some(agent), None) if agent != &self.caller.id && !self.has_agent(agent) => Err(
                invalid(format!("{agent} is not below you. {}", self.agent_words())),
            ),
            (None, Some(team)) if !self.has_team(team) => Err(invalid(format!(
                "{team} is not a team below you. {}",
                self.team_words()
            ))),
            _ => Ok(()),
        }
    }
}

/// The caller's reach, read in the caller's transaction. An archived or deleted caller acts on
/// nothing.
pub(super) fn reach(conn: &Connection, caller: &AgentId) -> Result<Reach> {
    let me = read_agent(conn, caller)?;
    if me.archived_at.is_some() || me.deleted_at.is_some() {
        let state = if me.deleted_at.is_some() {
            "deleted"
        } else {
            "archived"
        };
        return Err(StoreError::Conflict(format!(
            "{} is {state}, so it acts on nobody.",
            me.name
        )));
    }
    let live = live_agents(conn)?;
    let mut found: HashSet<AgentId> = HashSet::from([caller.clone()]);
    // ponytail: rescans every agent per layer; index by manager if companies get big.
    loop {
        let before = found.len();
        for agent in &live {
            if agent.reports_to.as_ref().is_some_and(|b| found.contains(b)) {
                found.insert(agent.id.clone());
            }
        }
        if found.len() == before {
            break;
        }
    }
    let teams = load_teams(conn)?;
    let by_id: HashMap<&TeamId, &Team> = teams.iter().map(|t| (&t.id, t)).collect();
    let teams_below = teams
        .iter()
        .filter(|t| {
            agent_above(&by_id, &t.id)
                .ok()
                .flatten()
                .is_some_and(|a| found.contains(&a))
        })
        .cloned()
        .collect();
    found.remove(caller);
    Ok(Reach {
        agents: live.into_iter().filter(|a| found.contains(&a.id)).collect(),
        teams: teams_below,
        caller: me,
    })
}

pub(super) fn require_full_control(conn: &Connection, caller: &Agent) -> Result<()> {
    let enabled = caller.archived_at.is_none()
        && caller.deleted_at.is_none()
        && !caller.independent
        && caller.trust != zerohead_core::AgentTrust::Low
        && caller
            .full_subagent_control
            .unwrap_or(super::company_settings(conn)?.agents_full_subagent_control);
    if !enabled {
        return Err(StoreError::Conflict(
            "Full sub-agent control is turned off for you.".into(),
        ));
    }
    Ok(())
}

pub(super) fn full_control_reach(conn: &Connection, caller: &AgentId) -> Result<Reach> {
    let scope = reach(conn, caller)?;
    require_full_control(conn, &scope.caller)?;
    Ok(scope)
}

pub(super) fn require_subordinate(scope: &Reach, target: &AgentId) -> Result<()> {
    if !scope.has_agent(target) {
        return Err(StoreError::Invalid(format!(
            "agent {target} is not you or a live agent below you"
        )));
    }
    Ok(())
}

impl CompanyDb {
    /// Opens a reader for the agent-update callback, which runs under an IMMEDIATE write
    /// transaction. SQLite prevents other writers from changing the committed policy while
    /// the callback reads it. A separate connection avoids re-locking the writer's mutex.
    pub fn delegated_control_reader(&self) -> Result<impl FnOnce(&AgentId) -> Result<()>> {
        let writer = self.conn();
        let path = writer
            .path()
            .ok_or_else(|| StoreError::Conflict("company database path unavailable".into()))?;
        let reader = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Ok(move |caller: &AgentId| require_full_control(&reader, &read_agent(&reader, caller)?))
    }

    pub fn list_teams(&self) -> Result<Vec<Team>> {
        load_teams(&self.conn())
    }

    pub fn get_team(&self, id: &TeamId) -> Result<Team> {
        read_team(&self.conn(), id)
    }

    /// The live agents in `team` and in the teams inside it, as they are now: whose spend a team
    /// budget counts and whom it holds.
    pub fn team_people(&self, team: &TeamId) -> Result<Vec<AgentId>> {
        let conn = self.conn();
        let inside = team_and_inside(&load_teams(&conn)?, team);
        Ok(live_agents(&conn)?
            .into_iter()
            .filter(|a| a.team_id.as_ref().is_some_and(|t| inside.contains(t)))
            .map(|a| a.id)
            .collect())
    }

    /// The teams an agent is in: its own team, then each team that team sits inside, going up.
    pub fn teams_of(&self, agent: &Agent) -> Result<Vec<TeamId>> {
        let Some(first) = &agent.team_id else {
            return Ok(Vec::new());
        };
        let teams = load_teams(&self.conn())?;
        let mut chain = vec![first.clone()];
        while let Some(parent) = teams
            .iter()
            .find(|t| Some(&t.id) == chain.last())
            .and_then(|t| t.parent_team_id.clone())
        {
            if chain.contains(&parent) {
                break;
            }
            chain.push(parent);
        }
        Ok(chain)
    }

    /// The agent above `team` now (`None`: the owner).
    pub fn agent_above_team(&self, team: &TeamId) -> Result<Option<AgentId>> {
        agent_above_now(&self.conn(), team)
    }

    /// The teams `agent` is the agent above of, oldest first (`plan/22` §3).
    pub fn teams_led_by(&self, agent: &AgentId) -> Result<Vec<Team>> {
        Ok(teams_led_by(&load_teams(&self.conn())?, agent))
    }

    /// `below(A)` (`plan/23` §2), oldest id first.
    pub fn agents_below(&self, agent: &AgentId) -> Result<Vec<Agent>> {
        Ok(reach(&self.conn(), agent)?.agents)
    }

    /// `teams_below(A)` (`plan/23` §2), oldest first.
    pub fn teams_below(&self, agent: &AgentId) -> Result<Vec<Team>> {
        Ok(reach(&self.conn(), agent)?.teams)
    }

    pub fn create_team(&self, name: &str, place: &TeamPlace) -> Result<Team> {
        self.create_team_as(None, name, place)
    }

    /// `team_create` (`plan/23` §3): a team under the caller (when `place` is `None`), under an
    /// agent below it, or inside a team below it.
    pub fn create_team_by(
        &self,
        caller: &AgentId,
        name: &str,
        place: Option<&TeamPlace>,
    ) -> Result<Team> {
        let mine = TeamPlace {
            agent_id: Some(caller.clone()),
            team_id: None,
        };
        self.create_team_as(Some(caller), name, place.unwrap_or(&mine))
    }

    fn create_team_as(&self, by: Option<&AgentId>, name: &str, place: &TeamPlace) -> Result<Team> {
        let name = check_name(name)?;
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(caller) = by {
            reach(&tx, caller)?.check_place(place)?;
        }
        let actor = actor_of(by);
        let (agent, team) = resolve_place(&tx, place)?;
        check_sibling(
            &load_teams(&tx)?,
            agent.as_ref(),
            team.as_ref(),
            &name,
            None,
        )?;
        let id = TeamId::new();
        tx.execute(
            "INSERT INTO teams (id, name, parent_agent_id, parent_team_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![
                id.as_str(),
                name,
                agent.as_ref().map(AgentId::as_str),
                team.as_ref().map(TeamId::as_str),
                now
            ],
        )?;
        insert_activity(
            &tx,
            &actor,
            "team.created",
            "team",
            id.as_str(),
            json!({"name": name, "parent_agent_id": agent, "parent_team_id": team}),
            now,
        )?;
        settle(&tx, now, &[])?;
        let team = read_team(&tx, &id)?;
        tx.commit()?;
        Ok(team)
    }

    /// Renames and or moves a team, and works out its members' managers again.
    pub fn update_team(
        &self,
        id: &TeamId,
        name: Option<&str>,
        place: Option<&TeamPlace>,
    ) -> Result<TeamsChanged> {
        self.update_team_as(None, id, name, place)
    }

    /// `team_update` (`plan/23` §3): a team below the caller, renamed or moved to a place in
    /// its reach.
    pub fn update_team_by(
        &self,
        caller: &AgentId,
        id: &TeamId,
        name: Option<&str>,
        place: Option<&TeamPlace>,
    ) -> Result<TeamsChanged> {
        self.update_team_as(Some(caller), id, name, place)
    }

    fn update_team_as(
        &self,
        by: Option<&AgentId>,
        id: &TeamId,
        name: Option<&str>,
        place: Option<&TeamPlace>,
    ) -> Result<TeamsChanged> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(caller) = by {
            let reach = reach(&tx, caller)?;
            if !reach.has_team(id) {
                return Err(invalid(format!(
                    "{id} is not a team below you. {}",
                    reach.team_words()
                )));
            }
            if let Some(place) = place {
                reach.check_place(place)?;
            }
        }
        let before = read_team(&tx, id)?;
        let teams = load_teams(&tx)?;
        let name = match name {
            Some(raw) => check_name(raw)?,
            None => before.name.clone(),
        };
        let (agent, team) = match place {
            Some(place) => resolve_place(&tx, place)?,
            None => (
                before.parent_agent_id.clone(),
                before.parent_team_id.clone(),
            ),
        };
        let inside = team_and_inside(&teams, id);
        if team.as_ref().is_some_and(|t| inside.contains(t)) {
            return Err(invalid(format!(
                "{name} cannot sit inside itself or inside a team within it."
            )));
        }
        if let Some(agent_id) = &agent {
            let leader = read_agent(&tx, agent_id)?;
            if let Some(its_team) = leader.team_id.as_ref().filter(|t| inside.contains(*t)) {
                let its = teams
                    .iter()
                    .find(|t| &t.id == its_team)
                    .map_or("it", |t| t.name.as_str());
                let message = if its_team == id {
                    format!(
                        "{name} cannot sit under {}: {} is in {name}.",
                        leader.name, leader.name
                    )
                } else {
                    format!(
                        "{name} cannot sit under {}: {} is in {its}, inside {name}.",
                        leader.name, leader.name
                    )
                };
                return Err(invalid(message));
            }
        }
        check_sibling(&teams, agent.as_ref(), team.as_ref(), &name, Some(id))?;
        tx.execute(
            "UPDATE teams SET name = ?2, parent_agent_id = ?3, parent_team_id = ?4, updated_at = ?5
             WHERE id = ?1",
            params![
                id.as_str(),
                name,
                agent.as_ref().map(AgentId::as_str),
                team.as_ref().map(TeamId::as_str),
                now
            ],
        )?;
        insert_activity(
            &tx,
            &actor_of(by),
            "team.updated",
            "team",
            id.as_str(),
            json!({"name": name, "parent_agent_id": agent, "parent_team_id": team}),
            now,
        )?;
        let Settled { agents, tasks } = settle(&tx, now, &[])?;
        let team = read_team(&tx, id)?;
        tx.commit()?;
        Ok(TeamsChanged {
            team: Some(team),
            teams: Vec::new(),
            agents,
            tasks,
            deleted: None,
        })
    }

    /// Deletes a team: its members leave it and keep their managers, its sub-teams move to its
    /// place.
    pub fn delete_team(&self, id: &TeamId) -> Result<TeamsChanged> {
        self.delete_team_as(None, id)
    }

    /// `team_delete` (`plan/23` §3): a team below the caller, by the owner's rules.
    pub fn delete_team_by(&self, caller: &AgentId, id: &TeamId) -> Result<TeamsChanged> {
        self.delete_team_as(Some(caller), id)
    }

    fn delete_team_as(&self, by: Option<&AgentId>, id: &TeamId) -> Result<TeamsChanged> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(caller) = by {
            let reach = reach(&tx, caller)?;
            if !reach.has_team(id) {
                return Err(invalid(format!(
                    "{id} is not a team below you. {}",
                    reach.team_words()
                )));
            }
        }
        let team = read_team(&tx, id)?;
        let members: Vec<AgentId> = {
            let mut statement =
                tx.prepare("SELECT id FROM agents WHERE team_id = ?1 ORDER BY id")?;
            let rows = statement.query_map([id.as_str()], |row| row.get::<_, String>(0))?;
            rows.map(|r| r.map(AgentId::from))
                .collect::<rusqlite::Result<_>>()?
        };
        tx.execute(
            "UPDATE agents SET team_id = NULL, updated_at = ?2 WHERE team_id = ?1",
            params![id.as_str(), now],
        )?;
        let inner: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT id FROM teams WHERE parent_team_id = ?1 ORDER BY created_at, id",
            )?;
            let rows = statement.query_map([id.as_str()], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        tx.execute(
            "UPDATE teams SET parent_agent_id = ?2, parent_team_id = ?3, updated_at = ?4
             WHERE parent_team_id = ?1",
            params![
                id.as_str(),
                team.parent_agent_id.as_ref().map(AgentId::as_str),
                team.parent_team_id.as_ref().map(TeamId::as_str),
                now
            ],
        )?;
        // Its tasks are left with nobody (`plan/22` milestone 3); a wakeup of the agent that was
        // asked about one is dropped by the scheduler, since the task is no longer the team's.
        let left: Vec<TaskId> = {
            let mut statement =
                tx.prepare("SELECT id FROM tasks WHERE assignee_team_id = ?1 ORDER BY id")?;
            let rows = statement.query_map([id.as_str()], |row| get_id(row, "id"))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        tx.execute(
            "UPDATE tasks SET assignee_team_id = NULL, asked_agent_id = NULL, updated_at = ?2
             WHERE assignee_team_id = ?1",
            params![id.as_str(), now],
        )?;
        // Its budget goes with it (`plan/22` §6), and the budget's incidents with that.
        let budget = tx
            .query_row(
                "SELECT id FROM budgets WHERE scope = 'team' AND team_id = ?1",
                [id.as_str()],
                |row| get_id(row, "id"),
            )
            .optional()?;
        tx.execute(
            "DELETE FROM budgets WHERE scope = 'team' AND team_id = ?1",
            [id.as_str()],
        )?;
        tx.execute("DELETE FROM teams WHERE id = ?1", [id.as_str()])?;
        insert_activity(
            &tx,
            &actor_of(by),
            "team.deleted",
            "team",
            id.as_str(),
            json!({"name": team.name, "members": members, "teams": inner}),
            now,
        )?;
        let Settled { agents, mut tasks } = settle(&tx, now, &members)?;
        for task in &left {
            tasks.push(super::tasks::get_task(&tx, task)?);
        }
        let teams = inner
            .into_iter()
            .map(|t| read_team(&tx, &TeamId::from(t)))
            .collect::<Result<_>>()?;
        tx.commit()?;
        Ok(TeamsChanged {
            team: None,
            teams,
            agents,
            tasks,
            deleted: Some((team, budget)),
        })
    }

    /// Saves the agent's fields as [`CompanyDb::save_agent`] does and, when `team` is given,
    /// puts it in that team or takes it out, in one transaction. Returns the saved agent and
    /// what else changed: every other agent whose manager changed, and every task whose ask was
    /// spent.
    pub fn save_agent_and_team(
        &self,
        agent: &Agent,
        team: Option<Option<&TeamId>>,
    ) -> Result<(Agent, TeamsChanged)> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(team) = team {
            set_team(&tx, &Actor::User, &agent.id, team, now)?;
        }
        write_agent(&tx, agent)?;
        let Settled { mut agents, tasks } = settle(&tx, now, std::slice::from_ref(&agent.id))?;
        tx.commit()?;
        let saved = agents.remove(0);
        Ok((
            saved,
            TeamsChanged {
                agents,
                tasks,
                ..TeamsChanged::default()
            },
        ))
    }

    /// `move_to_team` (`plan/23` §3): `caller` moves an agent below it into a team below it, or
    /// out of its team (`None`). Returns every agent that changed (the moved one first) and every
    /// task whose ask was spent. Wakes nobody.
    pub fn move_agent_by(
        &self,
        caller: &AgentId,
        agent_id: &AgentId,
        team: Option<&TeamId>,
    ) -> Result<TeamsChanged> {
        let now = now_ms();
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if agent_id == caller {
            return Err(invalid("You cannot move yourself."));
        }
        let reach = reach(&tx, caller)?;
        if !reach.has_agent(agent_id) {
            let name = read_agent(&tx, agent_id)
                .ok()
                .filter(|a| a.deleted_at.is_none())
                .map_or_else(|| agent_id.to_string(), |a| a.name);
            return Err(invalid(format!(
                "{name} is not below you. {}",
                reach.agent_words()
            )));
        }
        if let Some(team) = team
            && !reach.has_team(team)
        {
            return Err(invalid(format!(
                "{team} is not a team below you. {}",
                reach.team_words()
            )));
        }
        set_team(&tx, &Actor::Agent(caller.clone()), agent_id, team, now)?;
        let Settled { agents, tasks } = settle(&tx, now, std::slice::from_ref(agent_id))?;
        tx.commit()?;
        Ok(TeamsChanged {
            agents,
            tasks,
            ..TeamsChanged::default()
        })
    }
}

fn actor_of(by: Option<&AgentId>) -> Actor {
    by.map_or(Actor::User, |id| Actor::Agent(id.clone()))
}

/// Puts the agent in `team` (or out of any) and records it. Checked by [`settle`] afterwards.
pub(super) fn set_team(
    tx: &Transaction<'_>,
    actor: &Actor,
    agent_id: &AgentId,
    team: Option<&TeamId>,
    now: i64,
) -> Result<()> {
    let agent = read_agent(tx, agent_id)?;
    if agent.team_id.as_ref() == team {
        return Ok(());
    }
    if let Some(team) = team {
        let found = read_team(tx, team)?;
        if agent.independent {
            return Err(invalid(format!(
                "{} works on its own, so it is in no team.",
                agent.name
            )));
        }
        let _ = found;
    }
    tx.execute(
        "UPDATE agents SET team_id = ?2, updated_at = ?3 WHERE id = ?1",
        params![agent_id.as_str(), team.map(TeamId::as_str), now],
    )?;
    insert_activity(
        tx,
        actor,
        "agent.team_changed",
        "agent",
        agent_id.as_str(),
        json!({"name": agent.name, "from": agent.team_id, "to": team}),
        now,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{company_db, new_agent};
    use super::*;

    fn place_agent(id: &AgentId) -> TeamPlace {
        TeamPlace {
            agent_id: Some(id.clone()),
            team_id: None,
        }
    }

    fn place_team(id: &TeamId) -> TeamPlace {
        TeamPlace {
            agent_id: None,
            team_id: Some(id.clone()),
        }
    }

    fn join(
        db: &CompanyDb,
        agent: &AgentId,
        team: Option<&TeamId>,
    ) -> Result<(Agent, TeamsChanged)> {
        let current = db.get_agent(agent).unwrap();
        db.save_agent_and_team(&current, Some(team))
    }

    fn boss_of(db: &CompanyDb, agent: &AgentId) -> Option<AgentId> {
        db.get_agent(agent).unwrap().reports_to
    }

    fn invalid_words(result: Result<impl std::fmt::Debug>) -> String {
        match result {
            Err(StoreError::Invalid(words)) => words,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    /// CTO Cora at the top; Design and Developers under Cora; Frontend and Backend inside
    /// Developers.
    struct Org {
        cora: AgentId,
        design: TeamId,
        developers: TeamId,
        frontend: TeamId,
        backend: TeamId,
    }

    fn org(db: &CompanyDb) -> Org {
        let cora = db.create_agent(new_agent("Cora", None)).unwrap().id;
        let design = db.create_team("Design", &place_agent(&cora)).unwrap().id;
        let developers = db
            .create_team("Developers", &place_agent(&cora))
            .unwrap()
            .id;
        let frontend = db
            .create_team("Frontend", &place_team(&developers))
            .unwrap()
            .id;
        let backend = db
            .create_team("Backend", &place_team(&developers))
            .unwrap()
            .id;
        Org {
            cora,
            design,
            developers,
            frontend,
            backend,
        }
    }

    #[test]
    fn members_of_nested_teams_report_to_the_agent_above() {
        let (_dir, db) = company_db();
        let o = org(&db);
        let dee = db.create_agent(new_agent("Dee", None)).unwrap().id;
        let fay = db.create_agent(new_agent("Fay", None)).unwrap().id;
        join(&db, &dee, Some(&o.design)).unwrap();
        let (saved, others) = join(&db, &fay, Some(&o.frontend)).unwrap();
        assert_eq!(saved.team_id.as_ref(), Some(&o.frontend));
        assert!(others.agents.is_empty());
        assert_eq!(boss_of(&db, &dee).as_ref(), Some(&o.cora));
        assert_eq!(
            boss_of(&db, &fay).as_ref(),
            Some(&o.cora),
            "through Developers"
        );
        assert_eq!(db.list_teams().unwrap().len(), 4);
    }

    #[test]
    fn a_team_at_the_top_reports_to_the_owner() {
        let (_dir, db) = company_db();
        let cora = db.create_agent(new_agent("Cora", None)).unwrap().id;
        let bo = db.create_agent(new_agent("Bo", Some(&cora))).unwrap().id;
        let ops = db.create_team("Ops", &TeamPlace::default()).unwrap().id;
        join(&db, &bo, Some(&ops)).unwrap();
        assert_eq!(boss_of(&db, &bo), None);
        // Out of the team: the manager stays what it was.
        join(&db, &bo, None).unwrap();
        assert_eq!(boss_of(&db, &bo), None);
        assert_eq!(db.get_agent(&bo).unwrap().team_id, None);
    }

    #[test]
    fn moving_a_team_works_out_everyone_again() {
        let (_dir, db) = company_db();
        let o = org(&db);
        let ada = db.create_agent(new_agent("Ada", None)).unwrap().id;
        let fay = db.create_agent(new_agent("Fay", None)).unwrap().id;
        let ben = db.create_agent(new_agent("Ben", None)).unwrap().id;
        join(&db, &fay, Some(&o.frontend)).unwrap();
        join(&db, &ben, Some(&o.backend)).unwrap();
        let moved = db
            .update_team(&o.developers, None, Some(&place_agent(&ada)))
            .unwrap();
        let mut ids: Vec<_> = moved.agents.iter().map(|a| a.id.clone()).collect();
        ids.sort();
        let mut want = vec![fay.clone(), ben.clone()];
        want.sort();
        assert_eq!(ids, want);
        assert_eq!(boss_of(&db, &fay).as_ref(), Some(&ada));
        assert_eq!(boss_of(&db, &ben).as_ref(), Some(&ada));
        // To the top: the owner.
        db.update_team(&o.developers, None, Some(&TeamPlace::default()))
            .unwrap();
        assert_eq!(boss_of(&db, &fay), None);
    }

    #[test]
    fn cycles_are_refused_and_change_nothing() {
        let (_dir, db) = company_db();
        let o = org(&db);
        let fay = db.create_agent(new_agent("Fay", None)).unwrap().id;
        join(&db, &fay, Some(&o.frontend)).unwrap();

        // A team inside itself or inside a team within it.
        let words =
            invalid_words(db.update_team(&o.developers, None, Some(&place_team(&o.frontend))));
        assert_eq!(
            words,
            "Developers cannot sit inside itself or inside a team within it."
        );
        invalid_words(db.update_team(&o.developers, None, Some(&place_team(&o.developers))));
        // Under an agent who is in it, or in a team within it.
        let words = invalid_words(db.update_team(&o.developers, None, Some(&place_agent(&fay))));
        assert_eq!(
            words,
            "Developers cannot sit under Fay: Fay is in Frontend, inside Developers."
        );
        // The agent above joining its own team.
        let words = invalid_words(join(&db, &o.cora, Some(&o.backend)));
        assert_eq!(words, "Cora cannot be in Backend: Backend sits under Cora.");
        // A loop through plain managers: Cora reports to Max, then Max joins Design.
        let max = db.create_agent(new_agent("Max", None)).unwrap().id;
        let mut cora = db.get_agent(&o.cora).unwrap();
        cora.reports_to = Some(max.clone());
        db.save_agent(&cora).unwrap();
        let words = invalid_words(join(&db, &max, Some(&o.design)));
        assert!(words.starts_with("That would make "), "{words}");

        assert_eq!(db.get_agent(&max).unwrap().team_id, None);
        assert_eq!(db.get_agent(&o.cora).unwrap().team_id, None);
        let developers = db.get_team(&o.developers).unwrap();
        assert_eq!(developers.parent_agent_id.as_ref(), Some(&o.cora));
    }

    #[test]
    fn names_are_one_line_and_unique_in_their_place() {
        let (_dir, db) = company_db();
        let o = org(&db);
        let words = invalid_words(db.create_team("design", &place_agent(&o.cora)));
        assert_eq!(words, "There is already a team called design there.");
        invalid_words(db.create_team("  ", &TeamPlace::default()));
        invalid_words(db.create_team("a\nb", &TeamPlace::default()));
        invalid_words(db.create_team(&"x".repeat(81), &TeamPlace::default()));
        // Another place is fine.
        db.create_team("Design", &place_team(&o.developers))
            .unwrap();
        invalid_words(db.update_team(&o.design, Some("developers"), None));
        invalid_words(db.create_team(
            "Both",
            &TeamPlace {
                agent_id: Some(o.cora.clone()),
                team_id: Some(o.design.clone()),
            },
        ));
    }

    #[test]
    fn an_agent_on_its_own_joins_no_team_and_leads_none() {
        let (_dir, db) = company_db();
        let o = org(&db);
        let mut sol = new_agent("Sol", None);
        sol.independent = true;
        let sol = db.create_agent(sol).unwrap().id;
        let words = invalid_words(join(&db, &sol, Some(&o.design)));
        assert_eq!(words, "Sol works on its own, so it is in no team.");
        let words = invalid_words(db.create_team("Mine", &place_agent(&sol)));
        assert_eq!(words, "Sol works on its own, so no team can sit under it.");
        // Turning it on while it leads an empty team, or while in a team, is refused.
        let mut cora = db.get_agent(&o.cora).unwrap();
        cora.independent = true;
        invalid_words(db.save_agent_and_team(&cora, None));
        let dee = db.create_agent(new_agent("Dee", None)).unwrap().id;
        join(&db, &dee, Some(&o.design)).unwrap();
        let mut dee_agent = db.get_agent(&dee).unwrap();
        dee_agent.independent = true;
        invalid_words(db.save_agent_and_team(&dee_agent, None));
    }

    #[test]
    fn a_stale_save_cannot_undo_a_worked_out_manager() {
        let (_dir, db) = company_db();
        let o = org(&db);
        let dee = db.create_agent(new_agent("Dee", None)).unwrap();
        let stale = dee.clone();
        join(&db, &dee.id, Some(&o.design)).unwrap();
        db.save_agent(&stale).unwrap();
        assert_eq!(boss_of(&db, &dee.id).as_ref(), Some(&o.cora));
        // Out of the team and a manager in one save.
        let max = db.create_agent(new_agent("Max", None)).unwrap().id;
        let mut out = db.get_agent(&dee.id).unwrap();
        out.reports_to = Some(max.clone());
        db.save_agent_and_team(&out, Some(None)).unwrap();
        assert_eq!(boss_of(&db, &dee.id).as_ref(), Some(&max));
    }

    #[test]
    fn deleting_a_team_keeps_its_people_and_moves_its_teams_up() {
        let (_dir, db) = company_db();
        let o = org(&db);
        let dan = db.create_agent(new_agent("Dan", None)).unwrap().id;
        let fay = db.create_agent(new_agent("Fay", None)).unwrap().id;
        join(&db, &dan, Some(&o.developers)).unwrap();
        join(&db, &fay, Some(&o.frontend)).unwrap();
        let deleted = db.delete_team(&o.developers).unwrap();
        assert_eq!(
            deleted.agents.iter().map(|a| &a.id).collect::<Vec<_>>(),
            [&dan]
        );
        assert_eq!(deleted.teams.len(), 2);
        assert!(
            deleted
                .teams
                .iter()
                .all(|t| t.parent_agent_id.as_ref() == Some(&o.cora))
        );
        let dan_now = db.get_agent(&dan).unwrap();
        assert_eq!(dan_now.team_id, None);
        assert_eq!(dan_now.reports_to.as_ref(), Some(&o.cora), "kept");
        assert_eq!(boss_of(&db, &fay).as_ref(), Some(&o.cora));
        assert!(matches!(
            db.get_team(&o.developers),
            Err(StoreError::NotFound(_))
        ));
    }

    #[test]
    fn archiving_the_agent_above_moves_its_teams_to_its_place() {
        let (_dir, db) = company_db();
        // Ada at the top; Cora reports to Ada and sits in Leads (under Ada).
        let ada = db.create_agent(new_agent("Ada", None)).unwrap().id;
        let leads = db.create_team("Leads", &place_agent(&ada)).unwrap().id;
        let o = org(&db);
        join(&db, &o.cora, Some(&leads)).unwrap();
        let fay = db.create_agent(new_agent("Fay", None)).unwrap().id;
        let dee = db.create_agent(new_agent("Dee", None)).unwrap().id;
        join(&db, &fay, Some(&o.frontend)).unwrap();
        join(&db, &dee, Some(&o.design)).unwrap();

        let archived = db.archive_agent(&o.cora).unwrap();
        assert_eq!(
            archived.agent.team_id, None,
            "an archived agent keeps no team"
        );
        // Its teams are now inside its own team, Leads.
        let mut moved: Vec<_> = archived.teams.iter().map(|t| t.id.clone()).collect();
        moved.sort();
        let mut want = vec![o.design.clone(), o.developers.clone()];
        want.sort();
        assert_eq!(moved, want);
        assert!(
            archived
                .teams
                .iter()
                .all(|t| t.parent_team_id.as_ref() == Some(&leads))
        );
        assert_eq!(boss_of(&db, &fay).as_ref(), Some(&ada));
        assert_eq!(boss_of(&db, &dee).as_ref(), Some(&ada));
        assert!(archived.moved.iter().any(|a| a.id == fay));

        // Restoring never puts it back in a team; deleting changes no team.
        let restored = db.restore_agent(&o.cora).unwrap();
        assert_eq!(restored.team_id, None);
        db.archive_agent(&o.cora).unwrap();
        db.delete_agent(&o.cora).unwrap();
        assert_eq!(
            db.get_team(&o.design).unwrap().parent_team_id.as_ref(),
            Some(&leads)
        );
    }

    #[test]
    fn archiving_moves_teams_under_its_manager_or_to_the_top() {
        let (_dir, db) = company_db();
        let ada = db.create_agent(new_agent("Ada", None)).unwrap().id;
        let cora = db.create_agent(new_agent("Cora", Some(&ada))).unwrap().id;
        let design = db.create_team("Design", &place_agent(&cora)).unwrap().id;
        let top = db.create_team("Top", &place_agent(&ada)).unwrap().id;
        let dee = db.create_agent(new_agent("Dee", None)).unwrap().id;
        join(&db, &dee, Some(&design)).unwrap();
        db.archive_agent(&cora).unwrap();
        assert_eq!(
            db.get_team(&design).unwrap().parent_agent_id.as_ref(),
            Some(&ada)
        );
        assert_eq!(boss_of(&db, &dee).as_ref(), Some(&ada));
        db.archive_agent(&ada).unwrap();
        let design = db.get_team(&design).unwrap();
        assert_eq!(
            (design.parent_agent_id, design.parent_team_id),
            (None, None)
        );
        assert_eq!(db.get_team(&top).unwrap().parent_agent_id, None);
        assert_eq!(boss_of(&db, &dee), None);
    }

    /// Three layers: Cora above Developers (Frontend inside), Fay in Frontend above Tools, Tim
    /// in Tools above Lab. Dee reports to Tim with no team.
    struct Deep {
        o: Org,
        fay: AgentId,
        tim: AgentId,
        dee: AgentId,
        tools: TeamId,
        lab: TeamId,
    }

    fn deep(db: &CompanyDb) -> Deep {
        let o = org(db);
        let fay = db.create_agent(new_agent("Fay", None)).unwrap().id;
        join(db, &fay, Some(&o.frontend)).unwrap();
        let tools = db.create_team("Tools", &place_agent(&fay)).unwrap().id;
        let tim = db.create_agent(new_agent("Tim", None)).unwrap().id;
        join(db, &tim, Some(&tools)).unwrap();
        let lab = db.create_team("Lab", &place_agent(&tim)).unwrap().id;
        let dee = db.create_agent(new_agent("Dee", Some(&tim))).unwrap().id;
        Deep {
            o,
            fay,
            tim,
            dee,
            tools,
            lab,
        }
    }

    fn names(agents: Vec<Agent>) -> Vec<String> {
        let mut names: Vec<_> = agents.into_iter().map(|a| a.name).collect();
        names.sort();
        names
    }

    #[test]
    fn delegated_update_checks_control_inside_its_write_transaction() {
        let (_dir, db) = company_db();
        let mut manager = new_agent("Manager", None);
        manager.full_subagent_control = Some(true);
        let manager = db.create_agent(manager).unwrap();
        let child = db
            .create_agent(new_agent("Child", Some(&manager.id)))
            .unwrap();

        let check = db.delegated_control_reader().unwrap();
        db.conn()
            .execute(
                "UPDATE agents SET full_subagent_control = 0 WHERE id = ?1",
                [manager.id.as_str()],
            )
            .unwrap();
        let error = db
            .update_agent_by(
                &manager.id,
                &child.id,
                &zerohead_core::RunId::new(),
                None,
                None,
                |caller, child| {
                    check(&caller.id)?;
                    child.name = "Changed".into();
                    Ok::<_, StoreError>(())
                },
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Full sub-agent control is turned off")
        );
        assert_eq!(db.get_agent(&child.id).unwrap().name, "Child");
    }

    #[test]
    fn below_reaches_every_layer_and_never_the_agent_itself() {
        let (_dir, db) = company_db();
        let d = deep(&db);
        assert_eq!(
            names(db.agents_below(&d.o.cora).unwrap()),
            ["Dee", "Fay", "Tim"]
        );
        assert_eq!(names(db.agents_below(&d.fay).unwrap()), ["Dee", "Tim"]);
        assert_eq!(
            names(db.agents_below(&d.dee).unwrap()),
            Vec::<String>::new()
        );
        let teams: Vec<_> = db
            .teams_below(&d.o.cora)
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(
            teams,
            [
                "Design",
                "Developers",
                "Frontend",
                "Backend",
                "Tools",
                "Lab"
            ]
        );
        let teams: Vec<_> = db
            .teams_below(&d.fay)
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(teams, ["Tools", "Lab"]);

        // An archived agent is below nobody, and what was below it moves up to its place.
        db.archive_agent(&d.dee).unwrap();
        assert_eq!(names(db.agents_below(&d.o.cora).unwrap()), ["Fay", "Tim"]);

        // A loop through teams is refused and changes nothing: Tools cannot sit under Tim.
        invalid_words(db.update_team(&d.tools, None, Some(&place_agent(&d.tim))));
        assert_eq!(names(db.agents_below(&d.fay).unwrap()), ["Tim"]);
    }

    #[test]
    fn a_manager_moves_anyone_below_it_into_any_team_below_it() {
        let (_dir, db) = company_db();
        let d = deep(&db);
        let o = &d.o;
        // Three layers down: Tim, in Fay's Tools, into Cora's Backend.
        let moved = db.move_agent_by(&o.cora, &d.tim, Some(&o.backend)).unwrap();
        assert_eq!(moved.agents[0].team_id.as_ref(), Some(&o.backend));
        assert_eq!(boss_of(&db, &d.tim).as_ref(), Some(&o.cora));
        // Dee (no team, reports to Tim) into Fay's Tools.
        db.move_agent_by(&o.cora, &d.dee, Some(&d.tools)).unwrap();
        assert_eq!(boss_of(&db, &d.dee).as_ref(), Some(&d.fay));
        // Out of a team: keeps the agent above it as its manager.
        db.move_agent_by(&o.cora, &d.dee, None).unwrap();
        assert_eq!(boss_of(&db, &d.dee).as_ref(), Some(&d.fay));

        assert_eq!(
            invalid_words(db.move_agent_by(&o.cora, &o.cora, None)),
            "You cannot move yourself."
        );
        // One step outside: Fay cannot move Cora, nor into Cora's Design.
        let words = invalid_words(db.move_agent_by(&d.fay, &o.cora, Some(&d.tools)));
        assert!(words.starts_with("Cora is not below you."), "{words}");
        assert!(words.contains("The agents below you: Dee ("), "{words}");
        let words = invalid_words(db.move_agent_by(&d.fay, &d.dee, Some(&o.design)));
        assert!(words.contains("The teams below you: Tools ("), "{words}");

        let logged = db.list_activity(100).unwrap();
        assert!(
            logged.iter().any(
                |a| a.action == "agent.team_changed" && a.actor == Actor::Agent(o.cora.clone())
            )
        );
    }

    #[test]
    fn a_manager_makes_renames_moves_and_deletes_the_teams_below_it() {
        let (_dir, db) = company_db();
        let d = deep(&db);
        let o = &d.o;
        // Under itself by default, under an agent below it, inside a team below it.
        let ops = db.create_team_by(&d.fay, "Ops", None).unwrap();
        assert_eq!(ops.parent_agent_id.as_ref(), Some(&d.fay));
        let qa = db
            .create_team_by(&o.cora, "QA", Some(&place_agent(&d.tim)))
            .unwrap();
        assert_eq!(qa.parent_agent_id.as_ref(), Some(&d.tim));
        let inner = db
            .create_team_by(&o.cora, "Inner", Some(&place_team(&d.lab)))
            .unwrap();
        // Never at the top, never outside its reach, and sibling names are checked.
        let words = invalid_words(db.create_team_by(&d.fay, "Top", Some(&TeamPlace::default())));
        assert!(words.contains("never at the top"), "{words}");
        let words = invalid_words(db.create_team_by(&d.fay, "X", Some(&place_team(&o.design))));
        assert!(words.contains("The teams below you: Tools ("), "{words}");
        invalid_words(db.create_team_by(&d.fay, "X", Some(&place_agent(&o.cora))));
        invalid_words(db.create_team_by(&d.fay, "ops", None));

        // Rename and move, inside the reach only.
        let changed = db
            .update_team_by(
                &o.cora,
                &qa.id,
                Some("Quality"),
                Some(&place_team(&o.design)),
            )
            .unwrap();
        assert_eq!(changed.team.unwrap().name, "Quality");
        invalid_words(db.update_team_by(&d.fay, &qa.id, Some("Q"), None));
        invalid_words(db.update_team_by(&d.fay, &ops.id, None, Some(&place_team(&o.design))));
        db.update_team_by(&d.fay, &ops.id, Some("Operations"), None)
            .unwrap();

        // Delete: its teams move up, as for the owner.
        invalid_words(db.delete_team_by(&d.fay, &o.design));
        db.delete_team_by(&d.fay, &d.lab).unwrap();
        assert_eq!(
            db.get_team(&inner.id).unwrap().parent_agent_id.as_ref(),
            Some(&d.tim)
        );
        let logged = db.list_activity(200).unwrap();
        for action in ["team.created", "team.updated", "team.deleted"] {
            assert!(
                logged
                    .iter()
                    .any(|a| a.action == action && a.actor == Actor::Agent(d.fay.clone())),
                "{action}"
            );
        }
    }
}
