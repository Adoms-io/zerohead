//! Spend-anomaly detection. One agent's spend on a UTC day that jumps far above its own recent
//! daily average is a system Inbox item, at most one per agent per day, read like every other
//! Inbox item. The scheduler's pass calls [`Engine::detect_spend_anomalies`].

use zerohead_core::{CompanyId, Event};

use crate::budgets::civil_from_days;
use crate::{Engine, lock};

/// One dollar in `cost_e7` (`$0.0000001` units).
const E7_PER_DOLLAR: i64 = 10_000_000;
/// How many complete UTC days of history an anomaly is compared against.
const HISTORY_DAYS: u32 = 7;
/// The multiple of the average a day must pass to be an anomaly.
const SPIKE_MULTIPLIER: i64 = 4;
/// The absolute floor below which a spike is not worth saying anything (in cost e7 units): $1.00.
const MIN_SPIKE_E7: i64 = E7_PER_DOLLAR;
/// How long a detection pass waits before reading every company's costs again.
const CHECK_INTERVAL_MS: i64 = 10 * 60 * 1000;

impl Engine {
    /// Records the `spend_anomaly:<agent>:<UTC day>` Inbox items the current costs say. Called
    /// from the scheduler's pass, at most once every [`CHECK_INTERVAL_MS`]: the per-agent
    /// in-memory dedupe keeps a second pass over the same day from re-reading their costs.
    pub(crate) fn detect_spend_anomalies(&self, now: i64) {
        {
            let mut last = lock(&self.inner.last_anomaly_check_ms);
            if let Some(prev) = *last
                && now.saturating_sub(prev) < CHECK_INTERVAL_MS
            {
                return;
            }
            *last = Some(now);
        }
        let day = anomaly_day(now);
        lock(&self.inner.announced_anomalies).retain(|(_, _, d)| d == &day);
        let companies = match self.inner.store.list_companies() {
            Ok(companies) => companies,
            Err(error) => {
                tracing::warn!(%error, "could not list companies for spend anomaly detection");
                return;
            }
        };
        for company in companies {
            let db = match self.inner.store.company(&company.id) {
                Ok(db) => db,
                Err(error) => {
                    tracing::warn!(company = %company.id, %error, "could not open a company for spend anomaly detection");
                    continue;
                }
            };
            self.detect_anomalies_in(&db, &company.id, &day, now);
        }
    }

    fn detect_anomalies_in(
        &self,
        db: &zerohead_store::CompanyDb,
        company_id: &CompanyId,
        day: &str,
        now: i64,
    ) {
        let agents = match db.list_agents() {
            Ok(agents) => agents,
            Err(error) => {
                tracing::warn!(%error, "could not list agents for spend anomaly detection");
                return;
            }
        };
        for agent in agents {
            let key = (company_id.clone(), agent.id.clone(), day.to_owned());
            if lock(&self.inner.announced_anomalies).contains(&key) {
                continue;
            }
            let today_e7 = match db.today_priced_spend(&agent.id, now) {
                Ok(spend) => spend,
                Err(error) => {
                    tracing::warn!(%error, agent = %agent.id, "could not read today's spend for anomaly detection");
                    continue;
                }
            };
            if today_e7 < MIN_SPIKE_E7 {
                continue;
            }
            let history = match db.daily_cost_history(&agent.id, HISTORY_DAYS, now) {
                Ok(history) => history,
                Err(error) => {
                    tracing::warn!(%error, agent = %agent.id, "could not read cost history for anomaly detection");
                    continue;
                }
            };
            let (avg, today) = match anomaly_in(
                &history.iter().map(|(_, spend)| *spend).collect::<Vec<_>>(),
                today_e7,
            ) {
                Some(found) => found,
                None => continue,
            };
            let (title, body) = anomaly_words(&agent.name, avg, today);
            match db.upsert_spend_anomaly_inbox(&agent.id, day, &title, &body, now) {
                Ok(Some(item)) => {
                    self.publish(
                        company_id,
                        Event::InboxUpdated {
                            item: Box::new(item),
                        },
                    );
                    lock(&self.inner.announced_anomalies).insert(key);
                }
                Ok(None) => {
                    lock(&self.inner.announced_anomalies).insert(key);
                }
                Err(error) => {
                    tracing::warn!(%error, agent = %agent.id, "could not record the spend anomaly");
                }
            }
        }
    }
}

/// The day of an anomaly's `cause_key`, `YYYY-MM-DD` in UTC.
pub fn anomaly_day(now: i64) -> String {
    let days = now.div_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Decides whether `history` (the last `HISTORY_DAYS` complete days, oldest first, priced cost
/// per day in e7) says today is an anomaly. Today's spend is `today_e7`. Returns the average and
/// today's spend the Inbox item is written from, or `None` when the day is not an anomaly.
///
/// A day is an anomaly when its spend is strictly more than `SPIKE_MULTIPLIER` times the average
/// of the history days and passes the floor, or when the history days were all quiet (average
/// zero) and today passes the floor.
pub fn anomaly_in(history: &[i64], today_e7: i64) -> Option<(f64, i64)> {
    if history.is_empty() || today_e7 < MIN_SPIKE_E7 {
        return None;
    }
    let total: i128 = history.iter().map(|&v| i128::from(v)).sum();
    if total <= 0 {
        return Some((0.0, today_e7));
    }
    let days = history.len() as i128;
    let threshold_scaled = total * i128::from(SPIKE_MULTIPLIER);
    let today_scaled = i128::from(today_e7) * days;
    if today_scaled > threshold_scaled {
        Some((total as f64 / history.len() as f64, today_e7))
    } else {
        None
    }
}

/// The words of the anomaly Inbox item.
pub fn anomaly_words(agent_name: &str, avg_e7: f64, today_e7: i64) -> (String, String) {
    let today = money(today_e7);
    let title = format!("{agent_name} spent {today} today");
    let body = if avg_e7 <= 0.0 {
        format!(
            "{agent_name} has no spend recorded in the last {HISTORY_DAYS} days and has spent {today} today."
        )
    } else {
        let avg = money(avg_e7.ceil() as i64);
        let mult = (today_e7 as f64 / avg_e7).round().max(1.0) as u64;
        format!(
            "{agent_name} usually spends about {avg} a day and has spent {today} today ({mult}× its usual)."
        )
    };
    (title, body)
}

/// `$0.0000001` units as dollars with two decimals, rounded up to the next cent so a cost is
/// never shown as less than it was (matching `web/src/lib/money.ts` and `crates/tui/src/state.rs`).
fn money(e7: i64) -> String {
    let negative = e7 < 0;
    let abs = i128::from(e7).abs();
    let cent = i128::from(E7_PER_DOLLAR) / 100;
    let cents = (abs + cent - 1) / cent;
    let sign = if negative { "-" } else { "" };
    format!(
        "{sign}${}.{:02}",
        group_thousands(&(cents / 100).to_string()),
        cents % 100
    )
}

fn group_thousands(digits: &str) -> String {
    let bytes = digits.as_bytes();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, &b) in bytes.iter().enumerate() {
        if idx > 0 && (bytes.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spike_over_the_average_is_an_anomaly() {
        let history = [1_000_000; 7]; // $0.10 a day
        assert!(anomaly_in(&history, 50_000_000).is_some()); // $5.00
        // Floor is $1.00 (10_000_000 e7); threshold is 4 × $0.10 = $0.40 (4_000_000 e7).
        // $0.50 passes the threshold but not the floor; $2.00 passes both.
        assert!(anomaly_in(&history, 5_000_000).is_none());
        assert!(anomaly_in(&history, 20_000_000).is_some());

        // Strictly more than 4×: at $0.50/day avg, $2.00 exact is not an anomaly, $2.0000001 is.
        let higher = [5_000_000; 7];
        assert!(anomaly_in(&higher, 20_000_000).is_none());
        assert!(anomaly_in(&higher, 20_000_001).is_some());
    }

    #[test]
    fn a_quiet_history_with_a_real_day_is_an_anomaly() {
        let history = [0; 7];
        assert!(anomaly_in(&history, 10_000_000).is_some()); // $1.00
        assert!(anomaly_in(&history, 0).is_none());
    }

    #[test]
    fn a_small_day_never_fires() {
        let history = [0; 7];
        assert!(anomaly_in(&history, 9_999_999).is_none());
        let noisy = [1_000_000; 7];
        assert!(anomaly_in(&noisy, 5_000_000).is_none());
    }

    #[test]
    fn the_day_label_is_utc_across_year_and_leap_boundaries() {
        assert_eq!(anomaly_day(1_767_225_599_999), "2025-12-31");
        assert_eq!(anomaly_day(1_767_225_600_000), "2026-01-01");
        assert_eq!(anomaly_day(1_709_164_800_000), "2024-02-29");
        assert_eq!(anomaly_day(1_709_251_200_000), "2024-03-01");
    }

    #[test]
    fn the_words_carry_the_numbers() {
        let (title, body) = anomaly_words("Ada", 10_000_000.0, 50_000_000);
        assert_eq!(title, "Ada spent $5.00 today");
        assert!(body.contains("$1.00"), "body was: {body}");
        assert!(body.contains("$5.00"), "body was: {body}");
        assert!(body.contains("5×"), "body was: {body}");

        let (quiet_title, quiet) = anomaly_words("Bo", 0.0, 20_000_000);
        assert_eq!(quiet_title, "Bo spent $2.00 today");
        assert!(quiet.contains("no spend recorded"));

        // Sub-cent non-zero average rounds up to $0.01 rather than $0.00, and large amounts group.
        let (_, tiny_avg) = anomaly_words("Cy", 10_000.0, 12_500_000_000);
        assert!(tiny_avg.contains("$0.01"), "body was: {tiny_avg}");
        assert!(tiny_avg.contains("$1,250.00"), "body was: {tiny_avg}");
    }
}
