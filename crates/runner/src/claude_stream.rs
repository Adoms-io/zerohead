//! Parser for Claude Code's `--output-format stream-json` output: one JSON object per line.
//!
//! Written against the line shapes in the foundation brief. Anything it does not recognise is
//! ignored.

use std::collections::HashMap;

use serde_json::Value;

use crate::RunEvent;

/// Tool inputs and results are cut to this many characters in events.
const SUMMARY_CHARS: usize = 300;

/// Turns output lines into events and remembers how the run ended.
#[derive(Debug, Default)]
pub struct Parser {
    /// Names of the tools called so far, by `tool_use` id, to name their results.
    tools: HashMap<String, String>,
    /// The `result` line's text.
    pub result_text: Option<String>,
    /// The `result` line reported an error.
    pub is_error: bool,
}

impl Parser {
    /// The events in one line of output.
    pub fn line(&mut self, line: &str) -> Vec<RunEvent> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match message["type"].as_str() {
            Some("system") if message["subtype"] == "init" => session(&message),
            Some("assistant") => self.assistant(&message),
            Some("user") => self.user(&message),
            Some("result") => self.result(&message),
            _ => Vec::new(),
        }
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
                    let summary = shorten(&block["input"].to_string());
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
                summary: shorten(&content_text(&block["content"])),
            });
        }
        events
    }

    fn result(&mut self, message: &Value) -> Vec<RunEvent> {
        self.is_error = message["is_error"] == true
            || message["subtype"]
                .as_str()
                .is_some_and(|subtype| subtype != "success");
        self.result_text = message["result"].as_str().map(str::to_owned);

        let usage = &message["usage"];
        let cost = message["total_cost_usd"].as_f64();
        if usage.is_null() && cost.is_none() {
            return Vec::new();
        }
        vec![RunEvent::Usage {
            input_tokens: usage["input_tokens"].as_u64().unwrap_or(0),
            output_tokens: usage["output_tokens"].as_u64().unwrap_or(0),
            // dollars to units of $0.0000001; an absent price stays unknown
            cost_e7: cost.map(|dollars| (dollars * 1e7).round() as i64),
        }]
    }
}

fn session(message: &Value) -> Vec<RunEvent> {
    match message["session_id"].as_str() {
        Some(id) => vec![RunEvent::Session { id: id.to_owned() }],
        None => Vec::new(),
    }
}

/// The content blocks of an `assistant` or `user` line.
fn blocks(message: &Value) -> &[Value] {
    message["message"]["content"]
        .as_array()
        .map_or(&[], Vec::as_slice)
}

/// A tool result's content is a string or a list of text blocks.
fn content_text(content: &Value) -> String {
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

fn shorten(text: &str) -> String {
    match text.char_indices().nth(SUMMARY_CHARS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> RunEvent {
        RunEvent::Text { text: text.into() }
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
                r#"{"type":"system","subtype":"compact_boundary","session_id":"s-1"}"#,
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
                    summary: "no\nway".into(),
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
    fn the_result_line_decides_how_the_run_ended() {
        let cases = [
            (
                r#"{"type":"result","subtype":"success","is_error":false,"result":"Done."}"#,
                false,
                Some("Done."),
            ),
            (
                r#"{"type":"result","subtype":"success","is_error":true,"result":"Credit balance is too low"}"#,
                true,
                Some("Credit balance is too low"),
            ),
            (
                r#"{"type":"result","subtype":"error_max_turns","is_error":false}"#,
                true,
                None,
            ),
        ];
        for (line, is_error, result_text) in cases {
            let mut parser = Parser::default();
            parser.line(line);
            assert_eq!(parser.is_error, is_error, "{line}");
            assert_eq!(parser.result_text.as_deref(), result_text, "{line}");
        }
    }

    #[test]
    fn long_summaries_are_cut_on_a_character_boundary() {
        let long = "é".repeat(SUMMARY_CHARS + 50);
        let line = serde_json::json!({
            "type": "user",
            "message": {"content": [{"type": "tool_result", "content": long}]}
        });
        let events = Parser::default().line(&line.to_string());
        let RunEvent::ToolResult { summary, .. } = &events[0] else {
            panic!("expected a tool result");
        };
        assert_eq!(summary.chars().count(), SUMMARY_CHARS + 1);
        assert!(summary.ends_with('…'));
    }
}
