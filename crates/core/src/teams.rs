//! Teams (`plan/22`, API level 19): agents grouped under the agent above them. A team sits under
//! an agent, inside another team, or at the top (under the owner). Every member reports to the
//! agent above its team, which the computer works out.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{AgentId, CompanyId, TeamId};

/// A team's name, at most (characters).
pub const TEAM_NAME_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct Team {
    pub id: TeamId,
    pub name: String,
    /// The agent it sits under. Left out when it sits inside a team or at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_agent_id: Option<AgentId>,
    /// The team it sits inside. Left out when it sits under an agent or at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent_team_id: Option<TeamId>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Where a team sits: under an agent, inside a team, or at the top (neither). Never both.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TeamPlace {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team_id: Option<TeamId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TeamsListParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TeamsListResult {
    pub teams: Vec<Team>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TeamsCreateParams {
    pub company_id: CompanyId,
    pub name: String,
    /// Where it sits; left out, at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<TeamPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct TeamsUpdateParams {
    pub company_id: CompanyId,
    pub team_id: TeamId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Moves it; `{}` is the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<TeamPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TeamParams {
    pub company_id: CompanyId,
    pub team_id: TeamId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct TeamResult {
    pub team: Team,
}
