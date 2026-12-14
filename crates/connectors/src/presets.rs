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
            disabled_tools: BTreeSet::new(),
        }
    }
}

/// Known MCP server presets. None today: Slack and Google Workspace were retired in favour of
/// Composio toolkits (`plan/11` §4), and GitHub too (2026-12-09, the owner: GitHub comes through
/// Composio). Connectors added from a preset before then keep working: their rules are stored
/// with them. A new preset is one more entry in `presets.json`.
pub fn presets() -> Vec<Preset> {
    // The file is part of the crate and a test parses it, so this cannot fail in a build
    // that passed its tests.
    serde_json::from_str(include_str!("presets.json")).expect("presets.json is valid")
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_presets_parse_and_none_is_left() {
        assert!(
            super::presets().is_empty(),
            "GitHub, the last preset, comes through Composio now"
        );
    }
}
