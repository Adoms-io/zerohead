//! Install-level subscription usage windows.
//!
//! A window at or above 100% holds every agent on that adapter until its reset time. A reset
//! time of none holds until a later observation is under 100%.

use std::collections::{HashMap, HashSet};

use zerohead_core::{AdapterKind, Event, UsageWindow};

use crate::{Engine, Result, lock};

/// A limit or a clear, published once per transition.
pub(super) struct UsageTransition {
    pub adapter: AdapterKind,
    pub became_limited: bool,
    pub label: String,
    pub used_pct: f32,
    pub resets_at: Option<i64>,
}

fn holds(window: &UsageWindow, now: i64) -> bool {
    window.used_pct >= 100.0 && window.resets_at.is_none_or(|resets| resets > now)
}

/// The full window whose reset is furthest away. No reset means it does not end.
fn fullest(windows: &[UsageWindow], now: i64) -> Option<&UsageWindow> {
    windows
        .iter()
        .filter(|window| holds(window, now))
        .max_by(|left, right| match (left.resets_at, right.resets_at) {
            (None, None) => std::cmp::Ordering::Equal,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (Some(_), None) => std::cmp::Ordering::Less,
            (Some(left), Some(right)) => left.cmp(&right),
        })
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
                    window.resets_at,
                )?;
                if !was_limited {
                    transitions.push(UsageTransition {
                        adapter,
                        became_limited: true,
                        label: window.label.clone(),
                        used_pct: window.used_pct,
                        resets_at: window.resets_at,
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

    /// When the adapter is full: the reset time, or [`i64::MAX`] when the reset time is unknown.
    pub(super) fn usage_hold_until(&self, adapter: AdapterKind, now: i64) -> Result<Option<i64>> {
        let Some(state) = self.inner.store.usage_limit(adapter)? else {
            return Ok(None);
        };
        if !state.limited {
            return Ok(None);
        }
        match state.resets_at {
            Some(resets) if resets > now => Ok(Some(resets)),
            Some(_) => Ok(None),
            None => Ok(Some(i64::MAX)),
        }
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
