//! Install-level subscription usage windows.
//!
//! A window at or above 100% holds every agent on that adapter until its reset time. A window
//! that reports no reset time holds for [`UNKNOWN_RESET_MS`] after it was observed.

use std::collections::{HashMap, HashSet};

use zerohead_core::{AdapterKind, AgentId, Event, UsageWindow};
use zerohead_store::CompanyDb;

use crate::{Engine, Result, lock};

/// A limit or a clear, published once per transition.
pub(super) struct UsageTransition {
    pub adapter: AdapterKind,
    pub became_limited: bool,
    pub label: String,
    pub used_pct: f32,
    pub resets_at: Option<i64>,
}

/// How long a full window with no reset time holds its adapter. Nothing else would ever clear
/// it, because a held adapter starts no runs to observe a lower figure.
const UNKNOWN_RESET_MS: i64 = 3_600_000;

fn reset_at(window: &UsageWindow) -> i64 {
    window
        .resets_at
        .unwrap_or_else(|| window.observed_at.saturating_add(UNKNOWN_RESET_MS))
}

fn holds(window: &UsageWindow, now: i64) -> bool {
    window.used_pct >= 100.0 && reset_at(window) > now
}

/// The full window whose reset is furthest away.
fn fullest(windows: &[UsageWindow], now: i64) -> Option<&UsageWindow> {
    windows
        .iter()
        .filter(|window| holds(window, now))
        .max_by_key(|window| reset_at(window))
}

impl Engine {
    pub fn list_usage_windows(&self) -> Result<Vec<UsageWindow>> {
        Ok(self.inner.store.list_usage_windows()?)
    }

    pub(super) fn observe_usage(
        &self,
        adapter: AdapterKind,
        label: &str,
        used_pct: f32,
        resets_at: Option<i64>,
    ) -> Result<()> {
        self.inner.store.upsert_usage_window(
            adapter,
            label,
            used_pct,
            resets_at,
            zerohead_core::now_ms(),
        )?;
        Ok(())
    }

    /// A `UsageWindow` event from a run of `agent_id`. When it cannot be stored, the adapter is
    /// treated as full for an hour, and when even that fails nothing starts.
    pub(super) fn record_usage_window(
        &self,
        db: &CompanyDb,
        agent_id: &AgentId,
        label: &str,
        used_pct: f32,
        resets_at: Option<i64>,
    ) {
        let adapter = match db.get_agent(agent_id) {
            Ok(agent) => agent.adapter,
            Err(error) => {
                tracing::error!(%error, "could not load the agent for a usage window");
                self.set_usage_fault();
                return;
            }
        };
        if let Err(error) = self.observe_usage(adapter, label, used_pct, resets_at) {
            tracing::error!(%error, "could not store a usage window");
            if let Err(error) = self.observe_usage(adapter, "unreadable", 100.0, None) {
                tracing::error!(%error, "could not record an unreadable usage window");
                self.set_usage_fault();
            }
        }
    }

    /// Recomputes each adapter's latch from the latest windows. Returns one entry per transition,
    /// including a clear whose reset time has passed.
    pub(super) fn sync_usage_limits(&self, now: i64) -> Result<Vec<UsageTransition>> {
        let windows = self.inner.store.list_usage_windows()?;
        let states = self.inner.store.list_usage_limits()?;
        let mut by_adapter: HashMap<AdapterKind, Vec<UsageWindow>> = HashMap::new();
        for window in windows {
            by_adapter.entry(window.adapter).or_default().push(window);
        }
        let mut adapters: HashSet<AdapterKind> = by_adapter.keys().copied().collect();
        for (adapter, _) in &states {
            adapters.insert(*adapter);
        }
        let previous: HashMap<_, _> = states.into_iter().collect();
        let mut transitions = Vec::new();
        for adapter in adapters {
            let was_limited = previous.get(&adapter).is_some_and(|state| state.limited);
            let windows = by_adapter.get(&adapter).map(Vec::as_slice).unwrap_or(&[]);
            if let Some(window) = fullest(windows, now) {
                self.inner.store.set_usage_limit(
                    adapter,
                    true,
                    Some(window.label.as_str()),
                    Some(window.used_pct),
                    Some(reset_at(window)),
                )?;
                if !was_limited {
                    transitions.push(UsageTransition {
                        adapter,
                        became_limited: true,
                        label: window.label.clone(),
                        used_pct: window.used_pct,
                        resets_at: Some(reset_at(window)),
                    });
                }
            } else if was_limited {
                self.inner
                    .store
                    .set_usage_limit(adapter, false, None, None, None)?;
                transitions.push(UsageTransition {
                    adapter,
                    became_limited: false,
                    label: String::new(),
                    used_pct: 0.0,
                    resets_at: None,
                });
            }
        }
        Ok(transitions)
    }

    pub(super) fn publish_usage_transitions(&self, transitions: &[UsageTransition]) -> Result<()> {
        if transitions.is_empty() {
            return Ok(());
        }
        let companies = self.inner.store.list_companies()?;
        for transition in transitions {
            let event = if transition.became_limited {
                Event::UsageLimited {
                    adapter: transition.adapter,
                    label: transition.label.clone(),
                    used_pct: transition.used_pct,
                    resets_at: transition.resets_at,
                }
            } else {
                Event::UsageCleared {
                    adapter: transition.adapter,
                }
            };
            for company in &companies {
                self.publish(&company.id, event.clone());
            }
        }
        Ok(())
    }

    /// When the adapter is full: the time its limit ends.
    pub(super) fn usage_hold_until(&self, adapter: AdapterKind, now: i64) -> Result<Option<i64>> {
        let state = self.inner.store.usage_limit(adapter)?;
        Ok(state
            .filter(|state| state.limited)
            .and_then(|state| state.resets_at)
            .filter(|resets| *resets > now))
    }

    pub(super) fn set_usage_fault(&self) {
        *lock(&self.inner.usage_fault) = true;
    }

    pub(super) fn clear_usage_fault(&self) {
        *lock(&self.inner.usage_fault) = false;
    }

    pub(super) fn usage_faulted(&self) -> bool {
        *lock(&self.inner.usage_fault)
    }
}
