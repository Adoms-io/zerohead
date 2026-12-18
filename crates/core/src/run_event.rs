//! What a running agent reports (design section 5). Adapters in `zerohead-runner` produce these;
//! the engine writes them to the run's NDJSON log and sends them to subscribers.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::model::RunStatus;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
#[ts(export)]
pub enum RunEvent {
    Started {
        pid: u32,
    },
    /// Consumed by the install before logging or publishing a run.
    HarnessMeta {
        slash_commands: Vec<String>,
    },
    Session {
        id: String,
    },
    Text {
        text: String,
    },
    ToolCall {
        name: String,
        summary: String,
    },
    ToolResult {
        name: String,
        ok: bool,
        summary: String,
    },
    Usage {
        input_tokens: u64,
        output_tokens: u64,
        cost_e7: Option<i64>,
    },
    UsageWindow {
        label: String,
        used_pct: f32,
        resets_at: Option<i64>,
    },
    Stderr {
        line: String,
    },
    Finished {
        outcome: RunOutcome,
        exit_code: Option<i32>,
        result_text: Option<String>,
        error: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum RunOutcome {
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
}

impl From<RunOutcome> for RunStatus {
    fn from(outcome: RunOutcome) -> Self {
        match outcome {
            RunOutcome::Succeeded => Self::Succeeded,
            RunOutcome::Failed => Self::Failed,
            RunOutcome::Cancelled => Self::Cancelled,
            RunOutcome::TimedOut => Self::TimedOut,
        }
    }
}

/// One line of a run's NDJSON log, and the payload of a `run.event`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct RunLogEntry {
    /// 1, 2, 3 … within the run.
    pub seq: u64,
    pub at: i64,
    pub event: RunEvent,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_carry_a_snake_case_type_tag() {
        let event = RunEvent::ToolCall {
            name: "task_get".into(),
            summary: "{}".into(),
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "tool_call");
        assert_eq!(serde_json::from_value::<RunEvent>(json).unwrap(), event);

        let finished = RunEvent::Finished {
            outcome: RunOutcome::TimedOut,
            exit_code: None,
            result_text: None,
            error: Some("timed out".into()),
        };
        let json = serde_json::to_value(&finished).unwrap();
        assert_eq!(json["type"], "finished");
        assert_eq!(json["outcome"], "timed_out");
    }
}
