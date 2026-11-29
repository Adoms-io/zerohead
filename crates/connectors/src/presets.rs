//! The named services, as data on top of the gateway: which server, which credential, and
//! which rules to start from. A preset adds no code path. Its status says honestly whether
//! it can work in this version.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::config::{ApprovalRule, AuthScheme, ConnectorConfig};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetStatus {
    /// Usable now with a credential the owner can paste.
    Ready,
    /// Defined, but the service only accepts tokens from an OAuth sign-in, which this
    /// version does not have.
    WaitingOnOauth,
}

/// One outside server of a preset. Google Workspace has one per product.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetServer {
    /// The suggested short name inside tool names.
    pub slug: String,
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub status: PresetStatus,
    /// Why it has that status, for the owner.
    pub status_note: String,
    pub servers: Vec<PresetServer>,
    pub auth: AuthScheme,
    /// What the owner has to provide.
    pub credential: String,
    /// Extra headers to start with.
    pub headers: BTreeMap<String, String>,
    /// Tools that only read. The recommended grant, and the only tools that need no approval.
    pub read_tools: Vec<String>,
    /// Tools that change something and are worth granting. Each call needs approval.
    pub write_tools: Vec<String>,
    /// Where the facts above were read.
    pub docs: Vec<String>,
    /// What could not be confirmed from that documentation.
    pub unconfirmed: Vec<String>,
}

impl Preset {
    /// Every tool needs approval except the ones known to only read. With no such tools
    /// known, that is every call.
    pub fn approval(&self) -> ApprovalRule {
        if self.read_tools.is_empty() {
            ApprovalRule::Always
        } else {
            ApprovalRule::AllExcept(BTreeSet::from_iter(self.read_tools.iter().cloned()))
        }
    }

    /// The connector to create for one of this preset's servers, under the ID the server
    /// gives it.
    pub fn connector(&self, server: &PresetServer, id: impl Into<String>) -> ConnectorConfig {
        ConnectorConfig {
            id: id.into(),
            slug: server.slug.clone(),
            name: server.name.clone(),
            url: server.url.clone(),
            auth: self.auth.clone(),
            headers: self.headers.clone(),
            enabled: true,
            approval: self.approval(),
        }
    }
}

/// GitHub, Slack and Google Workspace.
pub fn presets() -> Vec<Preset> {
    // The file is part of the crate and a test parses it, so this cannot fail in a build
    // that passed its tests.
    serde_json::from_str(include_str!("presets.json")).expect("presets.json is valid")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Connector;
    use crate::secret::Secret;

    #[test]
    fn the_presets_parse_and_every_server_is_a_valid_connector() {
        let presets = presets();
        let ids: Vec<&str> = presets.iter().map(|preset| preset.id.as_str()).collect();
        assert_eq!(ids, ["github", "slack", "google_workspace"]);
        let mut slugs = BTreeSet::new();
        for preset in &presets {
            assert!(!preset.name.is_empty() && !preset.status_note.is_empty());
            assert!(!preset.credential.is_empty() && !preset.docs.is_empty());
            assert!(!preset.servers.is_empty());
            for server in &preset.servers {
                assert!(server.url.starts_with("https://"), "{}", server.url);
                assert!(slugs.insert(server.slug.clone()), "{} twice", server.slug);
                let config = preset.connector(server, format!("id-{}", server.slug));
                assert_eq!(config.approval, preset.approval());
                Connector::new(config, Some(Secret::new("tok_ABCDEFGHIJKLMNOP")))
                    .unwrap_or_else(|error| panic!("{}: {error}", server.slug));
            }
            // No tool is both read-only and a write, and every name can be exposed.
            for tool in preset.read_tools.iter().chain(&preset.write_tools) {
                let slug = &preset.servers[0].slug;
                assert!(crate::config::exposed_name(slug, tool).is_some(), "{tool}");
            }
            assert!(
                preset
                    .read_tools
                    .iter()
                    .all(|tool| !preset.write_tools.contains(tool))
            );
        }
    }

    #[test]
    fn each_preset_says_honestly_whether_it_works() {
        let presets = presets();
        let github = &presets[0];
        assert_eq!(github.status, PresetStatus::Ready);
        assert_eq!(github.servers[0].url, "https://api.githubcopilot.com/mcp/");
        assert_eq!(github.auth, AuthScheme::Bearer);
        // Reading needs no approval; anything else does, including tools not named here.
        let rule = github.approval();
        assert!(!rule.needs_approval("get_file_contents"));
        assert!(rule.needs_approval("create_pull_request"));
        assert!(rule.needs_approval("delete_repository"));
        assert!(rule.needs_approval("a_tool_added_next_year"));

        for waiting in &presets[1..] {
            assert_eq!(
                waiting.status,
                PresetStatus::WaitingOnOauth,
                "{}",
                waiting.id
            );
            assert!(waiting.status_note.contains("OAuth"));
            // With no confirmed tool names, every call needs approval.
            assert_eq!(waiting.approval(), ApprovalRule::Always);
            assert!(!waiting.unconfirmed.is_empty());
        }
        assert_eq!(presets[1].servers[0].url, "https://mcp.slack.com/mcp");
        assert_eq!(presets[2].servers.len(), 8);
    }
}
