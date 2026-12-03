//! `remotes.*`: the computers this install remembers.
//!
//! Listing is local file IO. Adding, renaming and removing are filled in with the handlers that
//! talk to the configured Connect service. A pairing code is never parsed into an error here.

use zerohead_core::RpcError;
use zerohead_core::rpc::RemotesListResult;

use super::remotes_store::{self, StoredRemote};
use crate::AppState;
use crate::rpc::Outcome;

/// `remotes.list`.
pub(crate) fn list(state: &AppState) -> Outcome<RemotesListResult> {
    let stored = load(state)?;
    Ok(RemotesListResult {
        remotes: stored.iter().map(StoredRemote::projected).collect(),
        local_name: local_name(),
    })
}

pub(crate) fn load(state: &AppState) -> Outcome<Vec<StoredRemote>> {
    remotes_store::load(&state.connect.home).map_err(|error| {
        tracing::error!(%error, "could not read remembered computers");
        RpcError::internal("internal error").into()
    })
}

/// This computer's own name, for the switcher: `ZEROHEAD_COMPUTER_NAME`, then `COMPUTERNAME`,
/// then `HOSTNAME`, then "This computer". Trimmed, at most 100 characters.
pub(crate) fn local_name() -> String {
    let name = ["ZEROHEAD_COMPUTER_NAME", "COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|key| {
            std::env::var(key)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "This computer".to_owned());
    let trimmed: String = name.trim().chars().take(100).collect();
    if trimmed.is_empty() {
        "This computer".to_owned()
    } else {
        trimmed
    }
}
