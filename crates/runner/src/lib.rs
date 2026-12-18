//! Starts one agent process for one prompt and reports what happens (design section 5).
//!
//! The runner knows nothing about tasks or companies.

mod agent_session;
mod antigravity;
mod antigravity_config;
pub mod antigravity_stream;
mod claude_code;
pub mod claude_stream;
mod codex;
mod codex_stream;
pub mod commands;
mod cursor;
mod cursor_config;
pub mod cursor_stream;
pub mod env;
pub mod harness;
pub mod http;
mod mcp_file;
pub mod models;
mod opencode;
pub mod opencode_stream;
mod pi;
pub mod pi_stream;
pub mod platform;
mod process;
mod process_adapter;
mod redact;
mod summary;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

pub use agent_session::{BIN_VAR, SESSION_VAR};
pub use antigravity::Antigravity;
pub use claude_code::ClaudeCode;
pub use codex::Codex;
pub use cursor::{Cursor, model_problem as cursor_model_problem};
pub use cursor_config::TEST_GUARD;
pub use http::Http;
pub use opencode::Opencode;
pub use pi::Pi;
pub use process_adapter::Process;
pub use redact::redact as redact_text;
pub use zerohead_core::{AdapterKind, RunEvent, RunOutcome};

/// Everything needed to start one run.
#[derive(Debug, Clone)]
pub struct RunSpec {
    pub run_id: String,
    /// The agent this run belongs to.
    pub agent_id: String,
    /// The task this run works on. Some runs (an idle check-in, say) have none.
    pub task_id: Option<String>,
    pub adapter: AdapterKind,
    /// Adapter-specific: command override, model, env, and the other keys that adapter accepts.
    pub config: serde_json::Value,
    pub cwd: PathBuf,
    pub prompt: String,
    pub system_append: Option<String>,
    /// URL and bearer token of the tool endpoint for this run.
    pub mcp: Option<McpEndpoint>,
    pub env: Vec<(String, String)>,
    pub resume_session: Option<String>,
    pub timeout: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpEndpoint {
    pub url: String,
    pub token: String,
}

#[derive(Debug, thiserror::Error)]
pub enum RunnerError {
    #[error("the {} adapter is not supported yet", zerohead_core::enum_str(.0))]
    Unsupported(AdapterKind),
    #[error("invalid adapter config: {0}")]
    InvalidConfig(String),
    /// The run was not started, for a reason the message says in full (what the adapter found in
    /// the owner's settings or in the project, or what the program said).
    #[error("{0}")]
    Refused(String),
    /// The adapter cannot pass this prompt to its program safely.
    #[error("the prompt cannot be sent: {0}")]
    InvalidPrompt(String),
    /// The program is not on `PATH` (or the configured path does not exist).
    #[error("could not find `{command}`. {hint}")]
    MissingCommand { command: String, hint: String },
    #[error("could not start `{command}`: {source}")]
    Spawn {
        command: String,
        source: std::io::Error,
    },
}

#[async_trait]
pub trait AgentAdapter: Send + Sync {
    fn kind(&self) -> AdapterKind;
    async fn start(&self, spec: RunSpec) -> Result<RunHandle, RunnerError>;
    /// Starts a run inside an optional execution environment (`DockerDriver` / `SshDriver`).
    /// Adapters that spawn a CLI process override this to delegate execution to the driver;
    /// test/HTTP adapters default to [`Self::start`].
    async fn start_in_environment(
        &self,
        spec: RunSpec,
        env: Option<env::RunEnvironment>,
    ) -> Result<RunHandle, RunnerError> {
        let _ = env;
        self.start(spec).await
    }
}

/// A started run.
pub struct RunHandle {
    /// Always ends with `Finished`.
    pub events: tokio::sync::mpsc::Receiver<RunEvent>,
    /// Kills the whole process tree.
    pub cancel: CancelHandle,
}

/// Stops a run. Clones stop the same run.
#[derive(Debug, Clone, Default)]
pub struct CancelHandle(CancellationToken);

impl CancelHandle {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    /// Completes once `cancel` has been called. For adapters.
    pub async fn cancelled(&self) {
        self.0.cancelled().await;
    }
}

/// The adapter for a kind of agent, or `Unsupported` for a kind that exists before its adapter.
pub fn adapter(kind: AdapterKind) -> Result<Arc<dyn AgentAdapter>, RunnerError> {
    built(kind).ok_or(RunnerError::Unsupported(kind))
}

/// `None` for a kind that has no adapter yet. Every kind is listed, so a new `AdapterKind` does
/// not compile until it is decided here, and the refusal of a kind with no adapter (here, in
/// the engine and in the app) is what keeps it from being saved in the meantime.
fn built(kind: AdapterKind) -> Option<Arc<dyn AgentAdapter>> {
    Some(match kind {
        AdapterKind::ClaudeCode => Arc::new(ClaudeCode),
        AdapterKind::Codex => Arc::new(Codex),
        AdapterKind::Opencode => Arc::new(Opencode),
        AdapterKind::Cursor => Arc::new(Cursor),
        AdapterKind::Pi => Arc::new(Pi),
        AdapterKind::Antigravity => Arc::new(Antigravity),
        AdapterKind::Http => Arc::new(Http),
        AdapterKind::Process => Arc::new(Process),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_has_an_adapter_of_its_own_kind() {
        for kind in [
            AdapterKind::ClaudeCode,
            AdapterKind::Codex,
            AdapterKind::Opencode,
            AdapterKind::Cursor,
            AdapterKind::Pi,
            AdapterKind::Antigravity,
            AdapterKind::Http,
            AdapterKind::Process,
        ] {
            assert_eq!(adapter(kind).unwrap().kind(), kind);
        }
    }

    #[test]
    fn a_kind_with_no_adapter_is_refused_by_name() {
        // No kind lacks an adapter today; this is the error the next one gets.
        let error = RunnerError::Unsupported(AdapterKind::Cursor).to_string();
        assert!(error.contains("not supported yet"), "{error}");
        assert!(error.contains("cursor"), "{error}");
    }
}
