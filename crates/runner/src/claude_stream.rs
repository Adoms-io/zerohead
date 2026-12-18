//! Parser for Claude Code's `--output-format stream-json` output: one JSON object per line.
//!
//! Written against `tests/fixtures/claude/stream`. Anything it does not recognise is ignored,
//! including every `system` subtype other than `init`.

use std::collections::HashMap;

use serde_json::Value;

use crate::RunEvent;
use crate::process::StreamParser;
use crate::summary::{one_line, tool_input};

/// Turns output lines into events and remembers how the run ended.
#[derive(Debug, Default)]
pub struct Parser {
    /// Names of the tools called so far, by `tool_use` id, to name their results.
    tools: HashMap<String, String>,
    /// The `result` line's text.
    result_text: Option<String>,
    /// The `result` line reported an error.
    is_error: bool,
    /// Repeated init lines can supply these fields independently.
    saw_session: bool,
    saw_commands: bool,
}

impl Parser {
    /// The events in one line of output.
    pub fn line(&mut self, line: &str) -> Vec<RunEvent> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match message["type"].as_str() {
            Some("system") if message["subtype"] == "init" => self.session(&message),
            Some("assistant") => self.assistant(&message),
            Some("user") => self.user(&message),
            Some("rate_limit_event") => windows(&message),
            Some("result") => self.result(line, &message),
            _ => Vec::new(),
        }
    }

    fn session(&mut self, message: &Value) -> Vec<RunEvent> {
        let mut events = Vec::new();
        if !self.saw_session
            && let Some(id) = message["session_id"].as_str()
        {
            self.saw_session = true;
            events.push(RunEvent::Session { id: id.to_owned() });
        }
        if !self.saw_commands
            && let Some(names) = message["slash_commands"].as_array()
        {
            self.saw_commands = true;
            let slash_commands =
                crate::commands::passive_names(names.iter().filter_map(Value::as_str));
            events.push(RunEvent::HarnessMeta { slash_commands });
        }
        events
    }

    fn assistant(&mut self, message: &Value) -> Vec<RunEvent> {
        let mut events = Vec::new();
        for block in blocks(message) {
            match block["type"].as_str() {
                Some("text") => {
                    if let Some(text) = block["text"].as_str() {
                        events.push(RunEvent::Text {
                            text: text.to_owned(),
                        });
                    }
                }
                Some("tool_use") => {
                    let name = block["name"].as_str().unwrap_or_default().to_owned();
                    if let Some(id) = block["id"].as_str() {
                        self.tools.insert(id.to_owned(), name.clone());
                    }
                    let summary = tool_input(&name, &block["input"]);
                    events.push(RunEvent::ToolCall { name, summary });
                }
                _ => {}
            }
        }
        events
    }

    fn user(&mut self, message: &Value) -> Vec<RunEvent> {
        let mut events = Vec::new();
        for block in blocks(message) {
            if block["type"] != "tool_result" {
                continue;
            }
            let name = block["tool_use_id"]
                .as_str()
                .and_then(|id| self.tools.get(id))
                .cloned()
                .unwrap_or_default();
            events.push(RunEvent::ToolResult {
                name,
                ok: block["is_error"] != true,
                summary: one_line(&content_text(&block["content"])),
            });
        }
        events
    }

    fn result(&mut self, line: &str, message: &Value) -> Vec<RunEvent> {
        // `is_error` is the field the CLI sets. A non-success subtype (for example
        // `error_max_turns`) is a failure even when that field is false.
        self.is_error = message["is_error"] == true
            || message["subtype"]
                .as_str()
                .is_some_and(|subtype| subtype != "success");
        self.result_text = message["result"].as_str().map(str::to_owned);

        let usage = &message["usage"];
        let cost = cost_e7(line);
        // A line with neither a usage object nor a price reports nothing: a made-up zero report
        // would stop the engine charging its estimate for a run that reported no usage.
        if !usage.is_object() && cost.is_none() {
            return Vec::new();
        }
        vec![RunEvent::Usage {
            input_tokens: usage["input_tokens"].as_u64().unwrap_or(0),
            output_tokens: usage["output_tokens"].as_u64().unwrap_or(0),
            cost_e7: cost,
        }]
    }
}

impl StreamParser for Parser {
    fn on_line(&mut self, line: &str) -> Vec<RunEvent> {
        self.line(line)
    }

    fn result_text(&self) -> Option<String> {
        self.result_text.clone()
    }

    fn failure_message(&self) -> Option<String> {
        if self.is_error {
            self.result_text.clone()
        } else {
            None
        }
    }

    fn zero_exit_succeeds(&self) -> bool {
        !self.is_error
    }
}

/// `unifiedWindows.five_hour` and `seven_day`. `utilization` is a fraction of the window;
/// `used_pct` is that fraction in percent. `resetsAt` is unix seconds.
fn windows(message: &Value) -> Vec<RunEvent> {
    let unified = &message["rate_limit_info"]["unifiedWindows"];
    let mut events = Vec::new();
    for label in ["five_hour", "seven_day"] {
        let window = &unified[label];
        if !window.is_object() {
            continue;
        }
        let utilization = window["utilization"].as_f64().unwrap_or(0.0);
        events.push(RunEvent::UsageWindow {
            label: label.to_owned(),
            used_pct: ((utilization * 1000.0).round() / 10.0) as f32,
            resets_at: window["resetsAt"]
                .as_i64()
                .map(|seconds| seconds.saturating_mul(1000)),
        });
    }
    events
}

/// `total_cost_usd` converted to e7 units from the decimal text, so the value does not depend on
/// whether the fraction survives a binary float.
fn cost_e7(line: &str) -> Option<i64> {
    decimal_to_e7(json_number(line, "total_cost_usd")?)
}

pub(crate) fn json_number<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pattern = format!("\"{key}\"");
    let mut search = line;
    while let Some(index) = search.find(&pattern) {
        let after_key = search[index + pattern.len()..].trim_start();
        if let Some(after_colon) = after_key.strip_prefix(':') {
            let value = after_colon.trim_start();
            if let Some(rest) = value.strip_prefix("null") {
                let boundary = rest
                    .chars()
                    .next()
                    .is_none_or(|ch| !ch.is_ascii_alphanumeric());
                if boundary {
                    return None;
                }
            }
            let end = value
                .find(|ch: char| !matches!(ch, '0'..='9' | '.' | '+' | '-' | 'e' | 'E'))
                .unwrap_or(value.len());
            if end > 0 {
                return Some(&value[..end]);
            }
        }
        search = &search[index + pattern.len()..];
    }
    None
}

pub(crate) fn decimal_to_e7(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (negative, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
        None => (text, 0_i32),
    };
    if mantissa.is_empty() {
        return None;
    }
    let (whole, frac) = match mantissa.split_once('.') {
        Some((whole, frac)) => (whole, frac),
        None => (mantissa, ""),
    };
    if !whole.chars().all(|ch| ch.is_ascii_digit()) || !frac.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    let digits = format!("{whole}{frac}");
    let digits = digits.trim_start_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let scale = exponent
        .checked_sub(i32::try_from(frac.len()).ok()?)?
        .checked_add(7)?;
    let mut value: i128 = digits.parse().ok()?;
    value = scale_units(value, scale)?;
    if negative {
        value = value.checked_neg()?;
    }
    i64::try_from(value).ok()
}

fn scale_units(mut value: i128, scale: i32) -> Option<i128> {
    if scale >= 0 {
        for _ in 0..scale {
            value = value.checked_mul(10)?;
        }
        return Some(value);
    }
    let mut denom: i128 = 1;
    for _ in 0..scale.checked_neg()? {
        denom = denom.checked_mul(10)?;
    }
    let half = denom / 2;
    let rounded = if value >= 0 {
        value.checked_add(half)? / denom
    } else {
        value.checked_sub(half)? / denom
    };
    Some(rounded)
}

/// The content blocks of an `assistant` or `user` line.
fn blocks(message: &Value) -> &[Value] {
    message["message"]["content"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

/// A tool result's content is a string or a list of text blocks.
pub(crate) fn content_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::RunEvent;
    use crate::process::StreamParser;
    use crate::summary;

    fn text(text: &str) -> RunEvent {
        RunEvent::Text { text: text.into() }
    }

    fn parse_fixture(name: &str) -> Vec<RunEvent> {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude/stream")
            .join(name);
        let file = std::fs::read_to_string(path).unwrap();
        let mut parser = Parser::default();
        let mut events = Vec::new();
        for line in file.lines() {
            events.extend(parser.line(line));
        }
        events
    }

    #[test]
    fn the_text_fixture() {
        assert_eq!(
            parse_fixture("text.jsonl"),
            [
                RunEvent::Session {
                    id: "ebfa163b-7a3d-4cc4-a767-ed15ab0febda".into()
                },
                RunEvent::HarnessMeta {
                    slash_commands: vec!["example-command".into()]
                },
                text("ok"),
                RunEvent::UsageWindow {
                    label: "five_hour".into(),
                    used_pct: 19.0,
                    resets_at: Some(1_795_892_400_000),
                },
                RunEvent::UsageWindow {
                    label: "seven_day".into(),
                    used_pct: 2.0,
                    resets_at: Some(1_796_490_000_000),
                },
                RunEvent::Usage {
                    input_tokens: 2,
                    output_tokens: 4,
                    cost_e7: Some(299_439),
                },
            ]
        );
    }

    #[test]
    fn the_tool_fixture() {
        assert_eq!(
            parse_fixture("tool.jsonl"),
            [
                RunEvent::Session {
                    id: "dcfe83bf-d011-42c1-9ce1-97d203e2f2d5".into()
                },
                RunEvent::HarnessMeta {
                    slash_commands: vec!["example-command".into()]
                },
                RunEvent::ToolCall {
                    name: "Bash".into(),
                    summary: "echo hi".into(),
                },
                RunEvent::UsageWindow {
                    label: "five_hour".into(),
                    used_pct: 0.0,
                    resets_at: Some(1_795_910_400_000),
                },
                RunEvent::UsageWindow {
                    label: "seven_day".into(),
                    used_pct: 2.0,
                    resets_at: Some(1_796_490_000_000),
                },
                RunEvent::ToolResult {
                    name: "Bash".into(),
                    ok: true,
                    summary: "hi".into(),
                },
                text("done"),
                RunEvent::UsageWindow {
                    label: "five_hour".into(),
                    used_pct: 1.0,
                    resets_at: Some(1_795_910_400_000),
                },
                RunEvent::UsageWindow {
                    label: "seven_day".into(),
                    used_pct: 2.0,
                    resets_at: Some(1_796_490_000_000),
                },
                RunEvent::Usage {
                    input_tokens: 4,
                    output_tokens: 77,
                    cost_e7: Some(1_393_071),
                },
            ]
        );
    }

    #[test]
    fn lines_become_events() {
        let cases: Vec<(&str, &str, Vec<RunEvent>)> = vec![
            (
                "init",
                r#"{"type":"system","subtype":"init","session_id":"s-1"}"#,
                vec![RunEvent::Session { id: "s-1".into() }],
            ),
            (
                "other system lines are ignored",
                r#"{"type":"system","subtype":"commands_changed","commands":[{"name":"x","description":"a very large catalog"}]}"#,
                vec![],
            ),
            (
                "assistant text and tool use, in order",
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Looking."},{"type":"tool_use","name":"task_get","input":{"task_id":"t1"}}]}}"#,
                vec![
                    text("Looking."),
                    RunEvent::ToolCall {
                        name: "task_get".into(),
                        summary: r#"{"task_id":"t1"}"#.into(),
                    },
                ],
            ),
            (
                "tool result",
                r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":false,"content":"ok then"}]}}"#,
                vec![RunEvent::ToolResult {
                    name: String::new(),
                    ok: true,
                    summary: "ok then".into(),
                }],
            ),
            (
                "failed tool result with block content",
                r#"{"type":"user","message":{"content":[{"type":"tool_result","is_error":true,"content":[{"type":"text","text":"no"},{"type":"text","text":"way"}]}]}}"#,
                vec![RunEvent::ToolResult {
                    name: String::new(),
                    ok: false,
                    summary: "no way".into(),
                }],
            ),
            (
                "result with usage and cost",
                r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","total_cost_usd":0.0123,"usage":{"input_tokens":10,"output_tokens":5}}"#,
                vec![RunEvent::Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                    cost_e7: Some(123_000),
                }],
            ),
            (
                "result without a price leaves the cost unknown",
                r#"{"type":"result","subtype":"success","is_error":false,"result":"Done.","usage":{"input_tokens":1,"output_tokens":2}}"#,
                vec![RunEvent::Usage {
                    input_tokens: 1,
                    output_tokens: 2,
                    cost_e7: None,
                }],
            ),
            (
                "both rate-limit windows",
                r#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":0.5,"resetsAt":1700000000},"seven_day":{"utilization":0.25,"resetsAt":1700003600}}}}"#,
                vec![
                    RunEvent::UsageWindow {
                        label: "five_hour".into(),
                        used_pct: 50.0,
                        resets_at: Some(1_700_000_000_000),
                    },
                    RunEvent::UsageWindow {
                        label: "seven_day".into(),
                        used_pct: 25.0,
                        resets_at: Some(1_700_003_600_000),
                    },
                ],
            ),
            (
                "a window that is absent is skipped",
                r#"{"type":"rate_limit_event","rate_limit_info":{"unifiedWindows":{"five_hour":{"utilization":1,"resetsAt":10}}}}"#,
                vec![RunEvent::UsageWindow {
                    label: "five_hour".into(),
                    used_pct: 100.0,
                    resets_at: Some(10_000),
                }],
            ),
            (
                "unknown type",
                r#"{"type":"stream_event","event":{}}"#,
                vec![],
            ),
            (
                "unknown block",
                r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hm"}]}}"#,
                vec![],
            ),
            ("no content", r#"{"type":"assistant","message":{}}"#, vec![]),
            ("not an object", "[1,2,3]", vec![]),
            ("not json", "Warning: something happened", vec![]),
            ("empty", "", vec![]),
        ];
        for (name, line, expected) in cases {
            assert_eq!(Parser::default().line(line), expected, "{name}");
        }
    }

    #[test]
    fn init_filters_commands_without_reading_terminal_metadata() {
        let message = serde_json::json!({
            "type":"system","subtype":"init","slash_commands":[
                "/check","check","plugin:format","--flag","../../path","x\nsecret","x".repeat(97),
                "mcp","permissions","login","config","vim","terminal-setup",null],
            "terminal_slash_commands":["interactive"]
        });
        assert_eq!(
            Parser::default().line(&message.to_string()),
            [RunEvent::HarnessMeta {
                slash_commands: vec!["check".into(), "plugin:format".into()]
            }]
        );
    }

    #[test]
    fn split_init_reports_commands_and_session_once_in_either_order() {
        let session = r#"{"type":"system","subtype":"init","session_id":"s-1"}"#;
        let commands = r#"{"type":"system","subtype":"init","slash_commands":["check"]}"#;
        for lines in [[session, commands], [commands, session]] {
            let mut parser = Parser::default();
            for line in lines {
                let expected = if line == session {
                    RunEvent::Session { id: "s-1".into() }
                } else {
                    RunEvent::HarnessMeta {
                        slash_commands: vec!["check".into()],
                    }
                };
                assert_eq!(parser.line(line), [expected]);
                assert!(parser.line(line).is_empty());
            }
        }
    }

    #[test]
    fn the_session_id_is_reported_once() {
        let mut parser = Parser::default();
        let first = parser.line(r#"{"type":"system","subtype":"init","session_id":"s-1"}"#);
        let second = parser.line(r#"{"type":"system","subtype":"init","session_id":"s-1"}"#);
        assert_eq!(first, vec![RunEvent::Session { id: "s-1".into() }]);
        assert!(second.is_empty());
    }

    #[test]
    fn tool_results_are_named_after_the_call_they_answer() {
        let mut parser = Parser::default();
        parser.line(
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_1","name":"task_comment","input":{}}]}}"#,
        );
        let events = parser.line(
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"saved"}]}}"#,
        );
        assert_eq!(
            events,
            vec![RunEvent::ToolResult {
                name: "task_comment".into(),
                ok: true,
                summary: "saved".into(),
            }]
        );
    }

    #[test]
    fn a_result_without_usage_or_cost_reports_no_usage() {
        // A made-up zero report would switch off the estimate the engine charges.
        let line = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done."}"#;
        assert_eq!(Parser::default().line(line), Vec::<RunEvent>::new());
    }

    #[test]
    fn a_result_with_usage_and_no_price_stays_unpriced_and_a_price_alone_is_reported() {
        let mut parser = Parser::default();
        assert_eq!(
            parser.line(r#"{"type":"result","subtype":"success","usage":{}}"#),
            vec![RunEvent::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cost_e7: None,
            }]
        );
        assert_eq!(
            parser.line(r#"{"type":"result","subtype":"success","total_cost_usd":0.5}"#),
            vec![RunEvent::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cost_e7: Some(5_000_000),
            }]
        );
    }

    #[test]
    fn the_result_line_decides_how_the_run_ended() {
        let cases = [
            (
                r#"{"type":"result","subtype":"success","is_error":false,"result":"Done."}"#,
                false,
                Some("Done."),
                true,
            ),
            (
                r#"{"type":"result","subtype":"success","is_error":true,"result":"Credit balance is too low"}"#,
                true,
                Some("Credit balance is too low"),
                false,
            ),
            (
                r#"{"type":"result","subtype":"error_max_turns","is_error":false}"#,
                true,
                None,
                false,
            ),
        ];
        for (line, is_error, result_text, succeeds) in cases {
            let mut parser = Parser::default();
            parser.line(line);
            assert_eq!(parser.is_error, is_error, "{line}");
            assert_eq!(parser.result_text.as_deref(), result_text, "{line}");
            assert_eq!(parser.failure_message().as_deref(), {
                if is_error { result_text } else { None }
            });
            assert_eq!(parser.zero_exit_succeeds(), succeeds, "{line}");
        }
    }

    #[test]
    fn a_missing_result_line_does_not_fail_a_zero_exit() {
        let mut parser = Parser::default();
        parser.line("not json");
        parser.line(r#"{"type":"system","subtype":"hook_started"}"#);
        assert!(parser.result_text.is_none());
        assert!(!parser.is_error);
        assert!(parser.zero_exit_succeeds());
        assert!(parser.failure_message().is_none());
    }

    #[test]
    fn cost_conversion_uses_the_decimal_text() {
        let cases = [
            ("0.0123", Some(123_000)),
            ("0.0299439", Some(299_439)),
            ("0.1393071", Some(1_393_071)),
            ("1", Some(10_000_000)),
            ("0", Some(0)),
            ("1.23456789", Some(12_345_679)),
            ("0.123456789012345", Some(1_234_568)),
            ("1.5e-7", Some(2)),
            ("-0.5", Some(-5_000_000)),
        ];
        for (raw, expected) in cases {
            assert_eq!(decimal_to_e7(raw), expected, "{raw}");
        }
        let line = r#"{"type":"result","total_cost_usd":0.0299439,"usage":{"input_tokens":2,"output_tokens":4}}"#;
        let events = Parser::default().line(line);
        assert_eq!(
            events,
            vec![RunEvent::Usage {
                input_tokens: 2,
                output_tokens: 4,
                cost_e7: Some(299_439),
            }]
        );
        assert!(cost_e7(r#"{"total_cost_usd":null}"#).is_none());
        assert!(cost_e7("{}").is_none());
    }

    #[test]
    fn long_summaries_are_cut_on_a_character_boundary() {
        let long = "é".repeat(summary::LIMIT + 50);
        let line = serde_json::json!({
            "type": "user",
            "message": {"content": [{"type": "tool_result", "content": long}]}
        });
        let events = Parser::default().line(&line.to_string());
        let RunEvent::ToolResult { summary, .. } = &events[0] else {
            panic!("expected a tool result");
        };
        assert_eq!(summary.chars().count(), summary::LIMIT + 1);
        assert!(summary.ends_with('…'));
    }

    #[test]
    fn a_tool_call_says_the_file_the_command_or_the_pattern() {
        let mut parser = Parser::default();
        let call = |name: &str, input: &str| {
            format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"x","name":"{name}","input":{input}}}]}}}}"#
            )
        };
        let summaries: Vec<String> = [
            call("Read", r#"{"file_path":"src/auth/session.rs","limit":50}"#),
            call(
                "Edit",
                r#"{"file_path":"src/auth/redirect.rs","old_string":"a","new_string":"b"}"#,
            ),
            call("Grep", r#"{"pattern":"session","path":"src"}"#),
            call(
                "mcp__zerohead__memory_read",
                r#"{"path":"knowledge/login-flow.md"}"#,
            ),
        ]
        .iter()
        .flat_map(|line| parser.line(line))
        .map(|event| match event {
            RunEvent::ToolCall { summary, .. } => summary,
            other => panic!("unexpected {other:?}"),
        })
        .collect();
        assert_eq!(
            summaries,
            [
                "src/auth/session.rs",
                "src/auth/redirect.rs",
                "session",
                "knowledge/login-flow.md"
            ]
        );
    }

    #[test]
    fn the_web_app_reads_what_this_parser_says_of_the_fixtures() {
        for name in ["tool", "text"] {
            let mut events = parse_fixture(&format!("{name}.jsonl"));
            // The engine consumes discovery metadata before publishing the log.
            events.retain(|event| !matches!(event, RunEvent::HarnessMeta { .. }));
            summary::check_events_json(&format!("claude-{name}"), &events);
        }
    }
}
