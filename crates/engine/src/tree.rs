//! The org tree: agents report to other agents through `reports_to`.

use std::collections::HashSet;

use zerohead_core::{Agent, AgentId};

/// The agent and everyone below it in the tree.
pub fn subtree(agents: &[Agent], root: &AgentId) -> HashSet<AgentId> {
    let mut found = HashSet::from([root.clone()]);
    // ponytail: rescans every agent per level of the tree; index by boss if companies get big.
    loop {
        let before = found.len();
        for agent in agents {
            if agent
                .reports_to
                .as_ref()
                .is_some_and(|boss| found.contains(boss))
            {
                found.insert(agent.id.clone());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::{AdapterKind, AgentStatus, AgentTrust};

    fn agent(id: &str, reports_to: Option<&str>) -> Agent {
        Agent {
            id: AgentId::from(id),
            name: id.to_owned(),
            title: String::new(),
            reports_to: reports_to.map(AgentId::from),
            adapter: AdapterKind::ClaudeCode,
            adapter_config: serde_json::json!({}),
            status: AgentStatus::Active,
            trust: AgentTrust::Trusted,
            heartbeat_interval_s: None,
            limited_until: None,
            budget_blocked: false,
            usage_limited_until: None,
            hold_reason: None,
            holds: Vec::new(),
            instructions: String::new(),
            instructions_author: None,
            instructions_updated_at: None,
            independent: false,
            can_edit_own_instructions: None,
            use_all_connectors: None,
            team_id: None,
            archived_at: None,
            deleted_at: None,
            fallback_chain: Vec::new(),
            fallback_mode: None,
            workspace_mode: None,
            full_subagent_control: None,
            project_ids: vec![],
            default_project_id: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn subtree_is_the_agent_and_everyone_below() {
        // ceo -> cto -> dev, ceo -> cmo; loner is on its own. Listed leaf first on purpose.
        let agents = [
            agent("dev", Some("cto")),
            agent("cto", Some("ceo")),
            agent("cmo", Some("ceo")),
            agent("ceo", None),
            agent("loner", None),
        ];
        let ids = |names: &[&str]| -> HashSet<AgentId> {
            names.iter().copied().map(AgentId::from).collect()
        };
        assert_eq!(
            subtree(&agents, &"ceo".into()),
            ids(&["ceo", "cto", "cmo", "dev"])
        );
        assert_eq!(subtree(&agents, &"cto".into()), ids(&["cto", "dev"]));
        assert_eq!(subtree(&agents, &"dev".into()), ids(&["dev"]));
        assert_eq!(subtree(&agents, &"loner".into()), ids(&["loner"]));
    }
}
