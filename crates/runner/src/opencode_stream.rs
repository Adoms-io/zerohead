//! Tolerant parser for `opencode run --format json`: newline-delimited JSON whose v2.4.2 event
//! schema is unpublished (see `ADAPTER-NOTES.md`).
//!
//! Recognized fields become structured `RunEvent`s. Any JSON object whose shape is not understood
//! and any non-JSON or malformed line is kept verbatim as `RunEvent::Text` — never dropped and
//! never treated as a parse failure. The outcome is the exit code, except that an explicit
//! `error` event fails the run even when the exit code is 0 (assumed, see `ADAPTER-NOTES.md`).

use std::collections::HashMap;

use serde_json::Value;

use crate::RunEvent;
use crate::claude_stream::{content_text, decimal_to_e7, json_number};
use crate::process::StreamParser;
use crate::summary::{one_line, tool_input};

const UNKNOWN_ERROR: &str = "OpenCode reported an error";

#[derive(Debug, Default)]
pub struct Parser {
    saw_session: bool,
    tools: HashMap<String, String>,
    parsed_result: Option<String>,
    fallback_text: Option<String>,
    error_message: Option<String>,
}

impl Parser {
    pub fn line(&mut self, line: &str) -> Vec<RunEvent> {
        if line.trim().is_empty() {
            return Vec::new();
        }
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line) else {
            self.fallback_text = Some(line.to_owned());
            return vec![RunEvent::Text {
                text: line.to_owned(),
            }];
        };
        let message = Value::Object(map);
        let mut events = Vec::new();

        let emitted_session = self.maybe_session(&message, &mut events);
        let understood = match message["type"].as_str() {
            Some("session") => emitted_session || message["id"].is_string(),
            Some("text" | "message" | "assistant") => self.parse_text(&message, &mut events),
            Some("tool_use" | "tool_call") => self.parse_tool_use(&message, &mut events),
            Some("tool_result") => self.parse_tool_result(&message, &mut events),
            Some("step_finish" | "usage" | "result") => {
                self.parse_usage_or_result(line, &message, &mut events)
            }
            Some("error") => self.parse_error(&message, &mut events),
            _ => false,
        };

        if !understood {
            self.fallback_text = Some(line.to_owned());
            events.push(RunEvent::Text {
                text: line.to_owned(),
            });
        }
        events
    }

    fn maybe_session(&mut self, message: &Value, events: &mut Vec<RunEvent>) -> bool {
        let id = message["sessionID"]
            .as_str()
            .or_else(|| message["session_id"].as_str())
            .or_else(|| {
                (message["type"].as_str() == Some("session"))
                    .then(|| message["id"].as_str())
                    .flatten()
            })
            .filter(|id| !id.is_empty());
        let Some(id) = id else {
            return false;
        };
        if self.saw_session {
            return false;
        }
        self.saw_session = true;
        events.push(RunEvent::Session { id: id.to_owned() });
        true
    }

    fn parse_text(&mut self, message: &Value, events: &mut Vec<RunEvent>) -> bool {
        let text = message["part"]["text"]
            .as_str()
            .or_else(|| message["text"].as_str())
            .or_else(|| message["content"].as_str())
            .or_else(|| message["message"]["text"].as_str());
        let Some(text) = text else {
            return false;
        };
        self.parsed_result = Some(text.to_owned());
        events.push(RunEvent::Text {
            text: text.to_owned(),
        });
        true
    }

    fn parse_tool_use(&mut self, message: &Value, events: &mut Vec<RunEvent>) -> bool {
        let part = if message["part"].is_object() {
            &message["part"]
        } else {
            message
        };
        let name = part["tool"]
            .as_str()
            .or_else(|| part["name"].as_str())
            .or_else(|| message["tool"].as_str())
            .or_else(|| message["name"].as_str());
        let Some(name) = name else {
            return false;
        };
        let name = name.to_owned();
        if let Some(id) = part["callID"]
            .as_str()
            .or_else(|| part["id"].as_str())
            .or_else(|| message["id"].as_str())
        {
            self.tools.insert(id.to_owned(), name.clone());
        }
        let state = &part["state"];
        let input = if !state["input"].is_null() {
            &state["input"]
        } else if !part["input"].is_null() {
            &part["input"]
        } else if !message["input"].is_null() {
            &message["input"]
        } else {
            &message["args"]
        };
        events.push(RunEvent::ToolCall {
            name: name.clone(),
            summary: tool_input(&name, input),
        });

        let status = state["status"]
            .as_str()
            .or_else(|| message["status"].as_str());
        let has_output =
            !state["output"].is_null() || !state["error"].is_null() || !message["output"].is_null();
        if matches!(status, Some("completed" | "error")) || has_output {
            let ok =
                status != Some("error") && state["error"].is_null() && message["is_error"] != true;
            let raw_out = if !state["output"].is_null() {
                &state["output"]
            } else if !state["error"].is_null() {
                &state["error"]
            } else {
                &message["output"]
            };
            events.push(RunEvent::ToolResult {
                name,
                ok,
                summary: one_line(&content_text(raw_out)),
            });
        }
        true
    }

    fn parse_tool_result(&mut self, message: &Value, events: &mut Vec<RunEvent>) -> bool {
        let part = if message["part"].is_object() {
            &message["part"]
        } else {
            message
        };
        let id = part["callID"]
            .as_str()
            .or_else(|| part["tool_use_id"].as_str())
            .or_else(|| message["tool_use_id"].as_str())
            .or_else(|| part["id"].as_str());
        let name = part["tool"]
            .as_str()
            .or_else(|| part["name"].as_str())
            .or_else(|| message["name"].as_str())
            .map(str::to_owned)
            .or_else(|| id.and_then(|id| self.tools.get(id)).cloned());
        let raw_out = if !part["output"].is_null() {
            &part["output"]
        } else if !part["content"].is_null() {
            &part["content"]
        } else if !part["result"].is_null() {
            &part["result"]
        } else {
            &Value::Null
        };
        if name.is_none() && raw_out.is_null() {
            return false;
        }
        let ok = part["is_error"] != true
            && message["is_error"] != true
            && part["status"].as_str() != Some("error");
        events.push(RunEvent::ToolResult {
            name: name.unwrap_or_default(),
            ok,
            summary: one_line(&content_text(raw_out)),
        });
        true
    }

    fn parse_usage_or_result(
        &mut self,
        line: &str,
        message: &Value,
        events: &mut Vec<RunEvent>,
    ) -> bool {
        let mut understood = false;
        if let Some(result) = message["result"]
            .as_str()
            .or_else(|| message["part"]["text"].as_str())
            .or_else(|| message["text"].as_str())
        {
            self.parsed_result = Some(result.to_owned());
            understood = true;
        }
        let tokens = if message["part"]["tokens"].is_object() {
            &message["part"]["tokens"]
        } else if message["usage"].is_object() {
            &message["usage"]
        } else if message["tokens"].is_object() {
            &message["tokens"]
        } else {
            &Value::Null
        };
        let cost = json_number(line, "cost")
            .or_else(|| json_number(line, "total_cost_usd"))
            .and_then(decimal_to_e7);
        if tokens.is_object() || cost.is_some() {
            let input_tokens = tokens["input"]
                .as_u64()
                .or_else(|| tokens["input_tokens"].as_u64())
                .unwrap_or(0);
            let output_tokens = tokens["output"]
                .as_u64()
                .or_else(|| tokens["output_tokens"].as_u64())
                .unwrap_or(0);
            events.push(RunEvent::Usage {
                input_tokens,
                output_tokens,
                cost_e7: crate::pi_stream::unpriced_zero(cost, input_tokens, output_tokens),
            });
            understood = true;
        }
        understood
    }

    fn parse_error(&mut self, message: &Value, events: &mut Vec<RunEvent>) -> bool {
        let text = message["error"]["data"]["message"]
            .as_str()
            .or_else(|| message["error"]["message"].as_str())
            .or_else(|| message["message"].as_str())
            .or_else(|| message["error"].as_str());
        // An error event whose message is not where we look still fails the run.
        let text = text.unwrap_or(UNKNOWN_ERROR);
        self.error_message = Some(text.to_owned());
        events.push(RunEvent::Text {
            text: text.to_owned(),
        });
        true
    }
}

impl StreamParser for Parser {
    fn on_line(&mut self, line: &str) -> Vec<RunEvent> {
        self.line(line)
    }

    fn result_text(&self) -> Option<String> {
        self.parsed_result
            .clone()
            .or_else(|| self.fallback_text.clone())
    }

    fn failure_message(&self) -> Option<String> {
        self.error_message.clone()
    }

    fn zero_exit_succeeds(&self) -> bool {
        self.error_message.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognized_json_lines_emit_structured_events() {
        let mut parser = Parser::default();
        assert_eq!(
            parser.line(r#"{"type":"text","sessionID":"ses_4f2a1c","part":{"text":"Hello"}}"#),
            vec![
                RunEvent::Session {
                    id: "ses_4f2a1c".into()
                },
                RunEvent::Text {
                    text: "Hello".into()
                },
            ]
        );
        // Session is emitted only once.
        assert_eq!(
            parser.line(
                r#"{"type":"tool_use","sessionID":"ses_4f2a1c","part":{"callID":"c1","tool":"mcp__zerohead__task_comment","state":{"status":"completed","input":{"task_id":"t1"},"output":"Comment added."}}}"#
            ),
            vec![
                RunEvent::ToolCall {
                    name: "mcp__zerohead__task_comment".into(),
                    summary: r#"{"task_id":"t1"}"#.into(),
                },
                RunEvent::ToolResult {
                    name: "mcp__zerohead__task_comment".into(),
                    ok: true,
                    summary: "Comment added.".into(),
                },
            ]
        );
        assert_eq!(
            parser.line(
                r#"{"type":"step_finish","sessionID":"ses_4f2a1c","part":{"cost":0.0123,"tokens":{"input":10,"output":5}}}"#
            ),
            vec![RunEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
                cost_e7: Some(123_000),
            }]
        );
        assert_eq!(parser.result_text().as_deref(), Some("Hello"));
        assert!(parser.zero_exit_succeeds());
    }

    #[test]
    fn a_zero_price_with_tokens_is_unpriced() {
        let mut parser = Parser::default();
        assert_eq!(
            parser.line(
                r#"{"type":"step_finish","part":{"cost":0,"tokens":{"input":10,"output":5}}}"#
            ),
            vec![RunEvent::Usage {
                input_tokens: 10,
                output_tokens: 5,
                cost_e7: None,
            }]
        );
        assert_eq!(
            parser.line(
                r#"{"type":"step_finish","part":{"cost":0.0,"tokens":{"input":0,"output":0}}}"#
            ),
            vec![RunEvent::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cost_e7: Some(0),
            }]
        );
    }

    #[test]
    fn unknown_and_malformed_lines_survive_as_text_and_never_fail() {
        let mut parser = Parser::default();
        let unknown_json = r#"{"type":"unseen_v2_event","payload":{"nested":true}}"#;
        let malformed = "{not valid json at all";
        let array = "[1, 2, 3]";
        let no_type = r#"{"foo":"bar"}"#;
        let unknown_with_session = r#"{"sessionID":"ses_1","type":"mystery","x":1}"#;

        assert_eq!(
            parser.line(unknown_json),
            vec![RunEvent::Text {
                text: unknown_json.into()
            }]
        );
        assert_eq!(
            parser.line(malformed),
            vec![RunEvent::Text {
                text: malformed.into()
            }]
        );
        assert_eq!(
            parser.line(array),
            vec![RunEvent::Text { text: array.into() }]
        );
        assert_eq!(
            parser.line(no_type),
            vec![RunEvent::Text {
                text: no_type.into()
            }]
        );
        assert_eq!(
            parser.line(unknown_with_session),
            vec![
                RunEvent::Session { id: "ses_1".into() },
                RunEvent::Text {
                    text: unknown_with_session.into()
                },
            ]
        );
        assert_eq!(parser.result_text().as_deref(), Some(unknown_with_session));
        assert!(parser.zero_exit_succeeds());
    }

    #[test]
    fn an_error_event_fails_the_run_even_when_the_exit_code_is_zero() {
        let mut parser = Parser::default();
        assert_eq!(
            parser.line(r#"{"type":"error","error":{"message":"rate limited"}}"#),
            vec![RunEvent::Text {
                text: "rate limited".into()
            }]
        );
        assert_eq!(parser.failure_message().as_deref(), Some("rate limited"));
        assert!(!parser.zero_exit_succeeds());

        // No message in a place we know: still an error.
        let mut parser = Parser::default();
        parser.line(r#"{"type":"error","code":42}"#);
        assert_eq!(parser.failure_message().as_deref(), Some(UNKNOWN_ERROR));
        assert!(!parser.zero_exit_succeeds());

        // Without an error event the exit code decides.
        let mut parser = Parser::default();
        parser.line(r#"{"type":"future_v2_event"}"#);
        assert!(parser.zero_exit_succeeds());
    }

    #[test]
    fn a_tool_call_says_its_file_or_command() {
        // OpenCode's schema is not published (`ADAPTER-NOTES.md`): the shapes are assumed.
        let mut parser = Parser::default();
        let mut summaries = Vec::new();
        for line in [
            r#"{"type":"tool_use","part":{"tool":"read","callID":"a","state":{"input":{"filePath":"src/a.rs"}}}}"#,
            r#"{"type":"tool_use","part":{"tool":"bash","callID":"b","state":{"input":{"command":"cargo test"}}}}"#,
        ] {
            for event in parser.line(line) {
                if let RunEvent::ToolCall { summary, .. } = event {
                    summaries.push(summary);
                }
            }
        }
        assert_eq!(summaries, ["src/a.rs", "cargo test"]);
    }
}
