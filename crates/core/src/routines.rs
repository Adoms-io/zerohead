//! Routines (`plan/20`, API level 17): work an agent is given at set clock times. When a routine
//! is due, zerohead makes one task from it for its agent; the task's normal `assignment` wakeup
//! is the only way a routine leads to a run.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{AgentId, CompanyId, RoutineId, TaskId};

/// Most tasks one routine makes in 24 hours, whatever its schedule.
pub const ROUTINE_MAX_PER_DAY: u32 = 24;
/// The least time between the due times of two tasks of one routine (ms).
pub const ROUTINE_MIN_GAP_MS: i64 = 60 * 60 * 1000;
/// A routine's title, at most (characters).
pub const ROUTINE_TITLE_CHARS: usize = 200;
/// What it asks for, at most (characters).
pub const ROUTINE_INSTRUCTIONS_CHARS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl Weekday {
    pub const ALL: [Weekday; 7] = [
        Self::Mon,
        Self::Tue,
        Self::Wed,
        Self::Thu,
        Self::Fri,
        Self::Sat,
        Self::Sun,
    ];

    /// Monday is 0.
    pub fn index(self) -> u32 {
        self as u32
    }
}

/// When a routine is due. Clock times are `HH:MM` in the routine's time zone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export)]
pub enum RoutineSchedule {
    /// Every day at `at`.
    Daily { at: String },
    /// On the chosen days at `at`.
    Weekdays { days: Vec<Weekday>, at: String },
    /// Every `hours` hours (1–24), counted from when the schedule was saved.
    EveryHours { hours: u32 },
}

/// `HH:MM` as minutes after midnight; `None` when it is not a clock time.
pub fn parse_clock(text: &str) -> Option<u32> {
    let (hours, minutes) = text.split_once(':')?;
    let digits = |part: &str| part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit());
    if !digits(hours) || !digits(minutes) {
        return None;
    }
    let hours: u32 = hours.parse().ok()?;
    let minutes: u32 = minutes.parse().ok()?;
    (hours < 24 && minutes < 60).then_some(hours * 60 + minutes)
}

/// Minutes after midnight as `HH:MM`.
pub fn format_clock(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// When zerohead sends a notification for a routine (`plan/29` §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RoutineNotify {
    /// Default: push when its task finishes, plus an Inbox item.
    #[default]
    EachTime,
    /// Push only when its task is blocked with a question, fails, or the routine pauses itself.
    OnlyWhenNeeded,
    /// Inbox item only; no push on completion.
    Never,
}

/// What the routine did the last time it was due or run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RoutineOutcome {
    /// It made a task.
    Created,
    /// It made nothing; `last_note` says why.
    Skipped,
    /// zerohead paused it (its agent was archived or deleted); `last_note` says why.
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct Routine {
    pub id: RoutineId,
    pub title: String,
    /// What to do: the description of each task it makes.
    pub instructions: String,
    pub agent_id: AgentId,
    pub schedule: RoutineSchedule,
    /// An IANA name, such as `Asia/Kuala_Lumpur`.
    pub time_zone: String,
    pub paused: bool,
    /// When to notify the owner about this routine (`plan/29` §5). Default: `each_time`.
    #[serde(default)]
    pub notify: RoutineNotify,
    /// When it is next due (Unix ms); unset while paused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_due_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_outcome: Option<RoutineOutcome>,
    /// In words, such as "Skipped: the last one is still open."
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_at: Option<i64>,
    /// The task it made that is still open; while there is one it makes no other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_task_id: Option<TaskId>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct RoutinesListParams {
    pub company_id: CompanyId,
    /// Only this agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoutinesListResult {
    pub routines: Vec<Routine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct RoutinesCreateParams {
    pub company_id: CompanyId,
    pub title: String,
    #[serde(default)]
    pub instructions: String,
    pub agent_id: AgentId,
    pub schedule: RoutineSchedule,
    pub time_zone: String,
    /// Made paused: it is not due until resumed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    /// Notification mode (`plan/29` §5). Default: `each_time`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<RoutineNotify>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct RoutinesUpdateParams {
    pub company_id: CompanyId,
    pub routine_id: RoutineId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<RoutineSchedule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notify: Option<RoutineNotify>,
}

/// `routines.pause`, `resume`, `delete` and `run_now`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoutineParams {
    pub company_id: CompanyId,
    pub routine_id: RoutineId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoutineResult {
    pub routine: Routine,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RoutineRunNowResult {
    pub routine: Routine,
    pub task: crate::model::Task,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_times_are_two_digit_hours_and_minutes() {
        assert_eq!(parse_clock("09:00"), Some(540));
        assert_eq!(parse_clock("00:00"), Some(0));
        assert_eq!(parse_clock("23:59"), Some(1439));
        for bad in [
            "24:00", "9:00", "09:60", "0900", "09:0a", "", "-1:00", "+9:+0", "+9:00", "09:+0",
        ] {
            assert_eq!(parse_clock(bad), None, "{bad}");
        }
        assert_eq!(format_clock(540), "09:00");
    }

    #[test]
    fn schedules_are_tagged_by_kind() {
        let schedule = RoutineSchedule::Weekdays {
            days: vec![Weekday::Mon, Weekday::Fri],
            at: "09:00".into(),
        };
        assert_eq!(
            serde_json::to_value(&schedule).unwrap(),
            serde_json::json!({"kind": "weekdays", "days": ["mon", "fri"], "at": "09:00"})
        );
        assert_eq!(
            serde_json::to_value(RoutineSchedule::EveryHours { hours: 4 }).unwrap(),
            serde_json::json!({"kind": "every_hours", "hours": 4})
        );
    }
}
