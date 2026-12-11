//! Parser for Antigravity (`agy -p --output-format stream-json`) NDJSON output.
//!
//! Written against `tests/fixtures/antigravity/stream`. Anything unrecognised is ignored.

use std::collections::HashMap;

use serde_json::Value;

use crate::RunEvent;
use crate::process::StreamParser;
use crate::summary::{one_line, tool_input};

/// Turns `agy --output-format stream-json` lines into zerohead [`RunEvent`]s.
#[derive(Debug, Default)]
pub struct Parser {
    /// Names of tools called so far, by tool call id, to label their results.
    tools: HashMap<String, String>,
    /// Terminal result text, if any.
    result_text: Option<String>,
    /// Failure message from an error event or non-success result.
    error_text: Option<String>,
    /// Whether an error event or error result was seen.
    is_error: bool,
    /// Whether a terminal `result` event was seen.
    saw_result: bool,
    /// Session ID is emitted at most once.
    saw_session: bool,
}

impl Parser {
    /// Parses one NDJSON line of `agy` output into zerohead events.
    pub fn line(&mut self, line: &str) -> Vec<RunEvent> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        let kind = message["event"]
            .as_str()
            .or_else(|| message["type"].as_str());
        match kind {
            Some("init" | "session" | "system") => self.session(&message),
            Some("text" | "text_delta" | "agent_response") => self.text(&message),
            Some("assistant" | "message") => self.assistant(&message),
            Some("tool_call" | "tool_use") => self.tool_call(&message),
            Some("tool_result") => self.tool_result(&message),
            Some("user") => self.user(&message),
            Some("command_result" | "usage_window" | "rate_limit" | "rate_limit_event") => {
                usage_windows(&message)
            }
            Some("error") => {
                self.is_error = true;
                if let Some(msg) = error_message(&message) {
                    self.error_text = Some(msg);
                }
                Vec::new()
            }
            Some("result") => self.result(&message),
            _ => Vec::new(),
        }
    }

    fn session(&mut self, message: &Value) -> Vec<RunEvent> {
        if self.saw_session {
            return Vec::new();
        }
        let Some(id) = message["conversation_id"]
            .as_str()
            .or_else(|| message["session_id"].as_str())
            .filter(|id| !id.is_empty())
        else {
            return Vec::new();
        };
        self.saw_session = true;
        vec![RunEvent::Session { id: id.to_owned() }]
    }

    fn text(&mut self, message: &Value) -> Vec<RunEvent> {
        let text = message["text"]
            .as_str()
            .or_else(|| message["delta"].as_str())
            .or_else(|| message["content"].as_str());
        match text {
            Some(t) if !t.is_empty() => vec![RunEvent::Text { text: t.to_owned() }],
            _ => Vec::new(),
        }
    }

    fn assistant(&mut self, message: &Value) -> Vec<RunEvent> {
        let mut events = Vec::new();
        if let Some(text) = message["text"].as_str().filter(|t| !t.is_empty()) {
            events.push(RunEvent::Text {
                text: text.to_owned(),
            });
            return events;
        }
        let content = message["message"]["content"]
            .as_array()
            .or_else(|| message["content"].as_array());
        if let Some(blocks) = content {
            for block in blocks {
                match block["type"].as_str() {
                    Some("text") => {
                        if let Some(t) = block["text"].as_str().filter(|t| !t.is_empty()) {
                            events.push(RunEvent::Text { text: t.to_owned() });
                        }
                    }
                    Some("tool_use" | "tool_call") => {
                        events.extend(self.tool_call(block));
                    }
                    _ => {}
                }
            }
        } else if let Some(t) = message["content"].as_str().filter(|t| !t.is_empty()) {
            events.push(RunEvent::Text { text: t.to_owned() });
        }
        events
    }

    fn tool_call(&mut self, message: &Value) -> Vec<RunEvent> {
        let name = message["name"]
            .as_str()
            .or_else(|| message["tool"].as_str())
            .unwrap_or_default()
            .to_owned();
        if name.is_empty() {
            return Vec::new();
        }
        if let Some(id) = message["id"]
            .as_str()
            .or_else(|| message["tool_use_id"].as_str())
        {
            self.tools.insert(id.to_owned(), name.clone());
        }
        let input = if !message["input"].is_null() {
            &message["input"]
        } else if !message["args"].is_null() {
            &message["args"]
        } else {
            &message["arguments"]
        };
        let summary = tool_input(&name, input);
        vec![RunEvent::ToolCall { name, summary }]
    }

    fn tool_result(&mut self, message: &Value) -> Vec<RunEvent> {
        let name = message["name"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| {
                message["tool_use_id"]
                    .as_str()
                    .or_else(|| message["id"].as_str())
                    .and_then(|id| self.tools.get(id).cloned())
            })
            .unwrap_or_default();
        let ok = if let Some(ok) = message["ok"].as_bool() {
            ok
        } else {
            message["is_error"] != true
        };
        let body = if !message["output"].is_null() {
            content_text(&message["output"])
        } else if !message["content"].is_null() {
            content_text(&message["content"])
        } else {
            content_text(&message["result"])
        };
        vec![RunEvent::ToolResult {
            name,
            ok,
            summary: one_line(&body),
        }]
    }

    fn user(&mut self, message: &Value) -> Vec<RunEvent> {
        let mut events = Vec::new();
        let content = message["message"]["content"]
            .as_array()
            .or_else(|| message["content"].as_array());
        let Some(blocks) = content else {
            return events;
        };
        for block in blocks {
            if block["type"] == "tool_result" {
                events.extend(self.tool_result(block));
            }
        }
        events
    }

    fn result(&mut self, message: &Value) -> Vec<RunEvent> {
        self.saw_result = true;
        let payload = if message["result"].is_object() {
            &message["result"]
        } else {
            message
        };

        let mut events = Vec::new();
        if !self.saw_session
            && let Some(id) = payload["conversation_id"]
                .as_str()
                .or_else(|| payload["session_id"].as_str())
                .filter(|id| !id.is_empty())
        {
            self.saw_session = true;
            events.push(RunEvent::Session { id: id.to_owned() });
        }

        let status_failed = payload["status"]
            .as_str()
            .is_some_and(|s| !s.eq_ignore_ascii_case("success") && !s.eq_ignore_ascii_case("ok"));
        let is_err = payload["is_error"] == true || message["is_error"] == true || status_failed;
        if is_err {
            self.is_error = true;
        }

        let text = payload["response"]
            .as_str()
            .or_else(|| payload["text"].as_str())
            .or_else(|| message["result"].as_str())
            .map(str::to_owned);
        if is_err && self.error_text.is_none() {
            self.error_text = error_message(payload).or_else(|| text.clone());
        }
        if let Some(t) = text {
            self.result_text = Some(t);
        }

        events.extend(usage_windows(payload));

        let usage = &payload["usage"];
        let cost_e7 = explicit_cost_e7(payload).or_else(|| explicit_cost_e7(message));
        if usage.is_object() {
            let input_tokens = usage["input_tokens"].as_u64().unwrap_or(0);
            let output_tokens = usage["output_tokens"].as_u64().unwrap_or(0);
            // Never fabricate zero usage on command-only or failed turns with 0 tokens and no cost.
            if input_tokens > 0 || output_tokens > 0 || cost_e7.is_some() {
                events.push(RunEvent::Usage {
                    input_tokens,
                    output_tokens,
                    cost_e7,
                });
            }
        } else if cost_e7.is_some() {
            events.push(RunEvent::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cost_e7,
            });
        }

        events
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
            self.error_text.clone().or_else(|| self.result_text.clone())
        } else {
            None
        }
    }

    fn zero_exit_succeeds(&self) -> bool {
        self.saw_result && !self.is_error
    }
}

fn error_message(value: &Value) -> Option<String> {
    value["message"]
        .as_str()
        .or_else(|| value["error"].as_str())
        .or_else(|| value["error"]["message"].as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
}

fn content_text(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    if let Some(items) = value.as_array() {
        let mut parts = Vec::new();
        for item in items {
            if let Some(t) = item.as_str() {
                parts.push(t.to_owned());
            } else if let Some(t) = item["text"].as_str() {
                parts.push(t.to_owned());
            }
        }
        return parts.join("\n");
    }
    if value.is_null() {
        String::new()
    } else {
        value.to_string()
    }
}

/// Explicit USD cost only (`unpriced != $0`). Returns `None` when absent or non-positive/invalid.
fn explicit_cost_e7(value: &Value) -> Option<i64> {
    let usd = value["total_cost_usd"]
        .as_f64()
        .or_else(|| value["cost_usd"].as_f64())?;
    if !usd.is_finite() || usd <= 0.0 {
        return None;
    }
    Some((usd * 10_000_000.0).round() as i64)
}

/// Extracts [`RunEvent::UsageWindow`] entries from `agy usage --output-format stream-json` or
/// `command.name == "usage"` payloads.
fn usage_windows(message: &Value) -> Vec<RunEvent> {
    let mut events = Vec::new();
    let groups = message["command"]["data"]["groups"]
        .as_array()
        .or_else(|| message["data"]["groups"].as_array())
        .or_else(|| message["groups"].as_array());
    if let Some(groups) = groups {
        for group in groups {
            let group_name = group["name"].as_str().unwrap_or("Antigravity");
            let Some(buckets) = group["buckets"].as_array() else {
                continue;
            };
            for bucket in buckets {
                let Some(remaining) = bucket["remaining_fraction"].as_f64() else {
                    continue;
                };
                let window = bucket["window"].as_str().unwrap_or("quota");
                let label = format!("{group_name} ({window})");
                let used = (1.0 - remaining).clamp(0.0, 1.0);
                let used_pct = ((used * 1000.0).round() / 10.0) as f32;
                let resets_at = bucket["reset_time"].as_str().and_then(parse_rfc3339_ms);
                events.push(RunEvent::UsageWindow {
                    label,
                    used_pct,
                    resets_at,
                });
            }
        }
    }
    events
}

fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    // Minimal RFC3339 UTC timestamp parser (`YYYY-MM-DDTHH:MM:SSZ`) without extra deps.
    let s = s.trim();
    let date_time = s.strip_suffix('Z')?;
    let (date, time) = date_time.split_once('T')?;
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    let time_main = time.split('.').next()?;
    let mut t = time_main.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let min: i64 = t.next()?.parse().ok()?;
    let sec: i64 = t.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3_600 + min * 60 + sec;
    Some(secs * 1_000)
}

/// Howard Hinnant's civil-from-days inverse: days since 1970-01-01.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(month);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::summary::check_events_json;

    fn parse_fixture(name: &str) -> (Parser, Vec<RunEvent>) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/antigravity/stream")
            .join(name);
        let raw = std::fs::read_to_string(&path).unwrap();
        let mut parser = Parser::default();
        let mut events = Vec::new();
        for line in raw.lines() {
            events.extend(parser.on_line(line));
        }
        (parser, events)
    }

    #[test]
    fn parses_text_stream_and_keeps_unpriced_cost_none() {
        let (parser, events) = parse_fixture("text.jsonl");
        assert!(parser.zero_exit_succeeds());
        assert_eq!(
            parser.result_text().as_deref(),
            Some("I checked the repository and everything is clean.")
        );
        assert_eq!(
            events,
            vec![
                RunEvent::Session {
                    id: "agy-conv-1".to_owned(),
                },
                RunEvent::Text {
                    text: "I checked the repository and everything is clean.".to_owned(),
                },
                RunEvent::Usage {
                    input_tokens: 120,
                    output_tokens: 45,
                    cost_e7: None,
                },
            ]
        );
        check_events_json("antigravity-text", &events);
    }

    #[test]
    fn parses_tool_calls_and_results() {
        let (parser, events) = parse_fixture("tool.jsonl");
        assert!(parser.zero_exit_succeeds());
        assert_eq!(
            events,
            vec![
                RunEvent::Session {
                    id: "agy-conv-2".to_owned(),
                },
                RunEvent::ToolCall {
                    name: "view_file".to_owned(),
                    summary: "src/lib.rs".to_owned(),
                },
                RunEvent::ToolResult {
                    name: "view_file".to_owned(),
                    ok: true,
                    summary: "pub fn hello() {}".to_owned(),
                },
                RunEvent::ToolCall {
                    name: "run_command".to_owned(),
                    summary: "cargo test".to_owned(),
                },
                RunEvent::ToolResult {
                    name: "run_command".to_owned(),
                    ok: true,
                    summary: "test result: ok. 3 passed".to_owned(),
                },
                RunEvent::Text {
                    text: "All tests pass.".to_owned(),
                },
                RunEvent::Usage {
                    input_tokens: 540,
                    output_tokens: 88,
                    cost_e7: None,
                },
            ]
        );
        check_events_json("antigravity-tool", &events);
    }

    #[test]
    fn error_result_fails_even_on_zero_exit() {
        let (parser, events) = parse_fixture("error.jsonl");
        assert!(!parser.zero_exit_succeeds());
        assert_eq!(
            parser.failure_message().as_deref(),
            Some("RESOURCE_EXHAUSTED: Five hour quota limit reached")
        );
        // Zero-token error turn must not fabricate a Usage event.
        assert!(!events.iter().any(|e| matches!(e, RunEvent::Usage { .. })));
    }

    #[test]
    fn missing_result_fails_zero_exit() {
        let mut parser = Parser::default();
        parser.on_line(r#"{"event":"text","text":"halfway"}"#);
        assert!(!parser.zero_exit_succeeds());
    }

    #[test]
    fn parses_usage_windows_from_usage_stream() {
        let (parser, events) = parse_fixture("usage.jsonl");
        assert!(parser.zero_exit_succeeds());
        let windows: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                RunEvent::UsageWindow {
                    label,
                    used_pct,
                    resets_at,
                } => Some((label.as_str(), *used_pct, *resets_at)),
                _ => None,
            })
            .collect();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0].0, "Gemini Models (weekly)");
        assert!((windows[0].1 - 20.0).abs() < 0.01);
        assert!(windows[0].2.is_some());
        assert_eq!(windows[1].0, "Gemini Models (5h)");
        assert!((windows[1].1 - 82.0).abs() < 0.01);
    }
}
