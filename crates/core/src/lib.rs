//! Domain types shared by every zerohead crate: IDs, enums, records, the client protocol and
//! the run event stream. No IO.
//!
//! TypeScript types for the web app are generated from this crate by `cargo test -p
//! zerohead-core` into `web/src/api/generated/`.

pub mod assistants;
pub mod attachments;
pub mod capture;
pub mod chat;
pub mod composio;
pub mod connect;
pub mod connectors;
pub mod event;
pub mod fallback;
pub mod fs;
pub mod governance;
pub mod harness;
pub mod ids;
pub mod inbox;
pub mod model;
pub mod openrouter;
pub mod routines;
pub mod rpc;
pub mod run_event;
pub mod skills;
pub mod slash;
pub mod standalone_chat;
pub mod teams;
pub mod templates;
pub mod triggers;
pub mod update;
pub mod worktrees;

pub use assistants::*;
pub use attachments::*;
pub use capture::*;
pub use chat::*;
pub use composio::*;
pub use connect::*;
pub use connectors::*;
pub use event::{Event, EventFrame};
pub use fallback::*;
pub use fs::*;
pub use governance::*;
// The catalog's model source (`harness::ModelSource`) is re-exported above under the name
// `CatalogModelSource`, so the run-level `model::ModelSource` does not clash with it (`plan/49`).
pub use harness::{
    EffortLevel, HarnessCheck, HarnessConnection, HarnessInfo, HarnessInstall, HarnessInstallRun,
    HarnessModels, HarnessModelsParams, HarnessModelsResult, HarnessState, InstallState,
    ModelOption, ModelSource as CatalogModelSource, OpenRouterModelsParams, OpenRouterModelsResult,
    SignIn,
};
pub use ids::*;
pub use inbox::*;
pub use model::*;
pub use openrouter::*;
pub use routines::*;
pub use rpc::{ErrorCode, Request, Response, RpcError};
pub use run_event::{RunEvent, RunLogEntry, RunOutcome};
pub use skills::*;
pub use slash::*;
pub use standalone_chat::*;
pub use teams::*;
pub use templates::*;
pub use triggers::*;
pub use update::*;
pub use worktrees::*;

use serde::{Serialize, de::DeserializeOwned};

/// Now, as Unix milliseconds (UTC).
pub fn now_ms() -> i64 {
    let since_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    since_epoch.as_millis() as i64
}

/// The wire name of a string enum such as `TaskStatus::InProgress` (`"in_progress"`).
pub fn enum_str<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        other => panic!("enum_str needs a string enum, got {other:?}"),
    }
}

/// The reverse of [`enum_str`]. `None` if the name is not a value of the enum.
pub fn parse_enum<T: DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(name.to_owned())).ok()
}
