//! Only a connected harness runs agents. The check lives here so that every way a run can start
//! (a wake-up, "Run now", a heartbeat) goes through the same one. It may stop a run; it never
//! starts or retries one.

use zerohead_core::AdapterKind;
use zerohead_runner::harness;

use crate::{Engine, EngineError, Result};

/// What the owner is told when an agent's harness is not connected.
pub fn not_connected_message(kind: AdapterKind) -> String {
    let label = harness::spec(kind).map_or("The agent tool", |spec| spec.label);
    format!("Connect {label} first. Open Settings, then Agent tools, and press Connect.")
}

impl Engine {
    /// The words that say why no run may start for an agent of this kind, or `None` when one
    /// may. HTTP and process agents have no harness. When the connection cannot be read the
    /// answer is an error and no run starts.
    pub fn harness_block(&self, kind: AdapterKind) -> Result<Option<String>> {
        if !self.inner.config.require_connected_harness || !harness::is_harness(kind) {
            return Ok(None);
        }
        match self.inner.store.harness_connection(kind) {
            Ok(Some(_)) => Ok(None),
            Ok(None) => Ok(Some(not_connected_message(kind))),
            Err(error) => Err(EngineError::Store(error)),
        }
    }

    /// The program a connected harness was connected with, for a run whose agent does not name
    /// its own `command`.
    pub(crate) fn connected_program(&self, kind: AdapterKind) -> Option<String> {
        if !harness::is_harness(kind) {
            return None;
        }
        match self.inner.store.harness_connection(kind) {
            Ok(connection) => connection.map(|connection| connection.path),
            Err(_) => None,
        }
    }
}
