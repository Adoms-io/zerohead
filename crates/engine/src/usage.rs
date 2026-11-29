//! Install-level subscription usage windows.
//!
//! A window at or above 100% holds every agent on that adapter until its reset time. A window
//! that reports no reset time holds for [`UNKNOWN_RESET_MS`] after it was observed, and no hold
//! lasts longer than [`MAX_HOLD_MS`] after the observation, whatever reset time was reported.

use std::collections::{HashMap, HashSet};

use zerohead_core::{Actor, AdapterKind, AgentId, Event, UsageWindow};
use zerohead_store::CompanyDb;

use crate::{Engine, EngineError, Result, lock};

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

/// The longest a hold lasts: more than the longest window any adapter has (a week), so a wrong
/// reset time, such as one a year away, cannot hold agents indefinitely.
const MAX_HOLD_MS: i64 = 8 * 24 * 3_600_000;

fn reset_at(window: &UsageWindow) -> i64 {
    let reported = window
        .resets_at
        .unwrap_or_else(|| window.observed_at.saturating_add(UNKNOWN_RESET_MS));
    reported.min(window.observed_at.saturating_add(MAX_HOLD_MS))
}

/// The label under which the store keeps the window.
fn stored_label(label: &str) -> &str {
    if label.is_empty() { "window" } else { label }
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
    /// The latest observation of each window, including a full one that could not be stored,
    /// so the owner can see it and clear it.
    pub fn list_usage_windows(&self) -> Result<Vec<UsageWindow>> {
        let mut windows = self.windows_with_unsaved()?;
        windows.sort_by_cached_key(|window| {
            (
                zerohead_core::enum_str(&window.adapter),
                window.label.clone(),
            )
        });
        Ok(windows)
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

    /// A `UsageWindow` event from a run of `agent_id`. A window that cannot be stored but is full
    /// still holds its adapter, in memory, until its reset time, a newer stored observation or
    /// `usage.clear`. A restart forgets it.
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
                return;
            }
        };
        let label = stored_label(label);
        let observed_at = zerohead_core::now_ms();
        match self.observe_usage(adapter, label, used_pct, resets_at) {
            Ok(()) => {
                lock(&self.inner.unsaved_windows).remove(&(adapter, label.to_owned()));
            }
            Err(error) => {
                tracing::error!(%error, "could not store a usage window");
                if used_pct >= 100.0 {
                    lock(&self.inner.unsaved_windows).insert(
                        (adapter, label.to_owned()),
                        UsageWindow {
                            adapter,
                            label: label.to_owned(),
                            used_pct,
                            resets_at,
                            observed_at,
                        },
                    );
                }
            }
        }
    }

    /// The stored windows, with those that could not be stored. A stored observation that is
    /// strictly newer than an unsaved one replaces it; a successful `record_usage_window` in the
    /// same millisecond already removes the unsaved entry.
    fn windows_with_unsaved(&self) -> Result<Vec<UsageWindow>> {
        let mut windows = self.inner.store.list_usage_windows()?;
        let mut unsaved = lock(&self.inner.unsaved_windows);
        unsaved.retain(|(adapter, label), held| {
            !windows.iter().any(|stored| {
                stored.adapter == *adapter
                    && stored.label == *label
                    && stored.observed_at > held.observed_at
            })
        });
        for held in unsaved.values() {
            windows
                .retain(|stored| !(stored.adapter == held.adapter && stored.label == held.label));
            windows.push(held.clone());
        }
        Ok(windows)
    }

    /// The owner clears one adapter's window, so the hold it caused ends now. The window is
    /// forgotten until a run observes it again. Recorded in every company's activity log, since
    /// agents of any company were held. Returns the windows that remain.
    pub fn clear_usage_window(
        &self,
        adapter: AdapterKind,
        label: &str,
    ) -> Result<Vec<UsageWindow>> {
        let label = stored_label(label);
        // Delete from the store first so a store failure never drops the in-memory hold.
        let forgot_stored = self.inner.store.delete_usage_window(adapter, label)?;
        let forgot_unsaved = lock(&self.inner.unsaved_windows)
            .remove(&(adapter, label.to_owned()))
            .is_some();
        if !forgot_unsaved && !forgot_stored {
            return Err(EngineError::Store(zerohead_store::StoreError::NotFound(
                format!("usage window {label}"),
            )));
        }
        let now = zerohead_core::now_ms();
        let transitions = self.sync_usage_limits(now)?;
        self.publish_usage_transitions(&transitions)?;
        for company in self.inner.store.list_companies()? {
            let db = self.inner.store.company(&company.id)?;
            if let Err(error) = db.add_activity(
                &Actor::User,
                "usage.window_cleared",
                "usage",
                &zerohead_core::enum_str(&adapter),
                serde_json::json!({"adapter": adapter, "label": label}),
            ) {
                tracing::error!(%error, "could not log a cleared usage window");
            }
            if let Err(error) = self.refresh_holds(&company.id, &db, now) {
                tracing::error!(%error, "could not release agents after clearing a usage window");
            }
        }
        self.list_usage_windows()
    }

    /// Recomputes each adapter's latch from the latest windows. Returns one entry per transition,
    /// including a clear whose reset time has passed.
    pub(super) fn sync_usage_limits(&self, now: i64) -> Result<Vec<UsageTransition>> {
        let windows = self.windows_with_unsaved()?;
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

    /// When the adapter is full: the limiting window's label and the time its limit ends.
    pub(super) fn usage_hold(
        &self,
        adapter: AdapterKind,
        now: i64,
    ) -> Result<Option<(String, i64)>> {
        let state = self.inner.store.usage_limit(adapter)?;
        Ok(state.filter(|state| state.limited).and_then(|state| {
            let resets_at = state.resets_at?;
            (resets_at > now).then(|| (state.label.unwrap_or_else(|| "window".into()), resets_at))
        }))
    }
}
