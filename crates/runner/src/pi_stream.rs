//! Parser for `pi --mode json`: one JSON object per line (split on LF with optional CR).
//!
//! Written against the documented v1.7.0 events in `tests/fixtures/pi/stream/`.
//! Pi's JSON mode can exit 0 after a failed or aborted answer, so the outcome comes from the
//! stream events (`agent_settled`, `stopReason`, `auto_retry_end`, `assistantMessageEvent.error`)
//! and a stream that ends without `agent_settled` is a failure.

use std::collections::HashMap;

use serde_json::Value;

use crate::RunEvent;
use crate::claude_stream::{content_text, decimal_to_e7, json_number};
use crate::process::StreamParser;
use crate::summary::{one_line, tool_input};

#[derive(Debug, Default)]
pub struct Parser {
    saw_session: bool,
    saw_settled: bool,
    aborted: bool,
    saw_deltas: bool,
    delta_buf: String,
    result_text: Option<String>,
    last_stop_reason: Option<String>,
    error_message: Option<String>,
    /// Tool names by `toolCallId`, in case an end event omits `toolName`.
    tools: HashMap<String, String>,
}

impl Parser {
    pub fn line(&mut self, line: &str) -> Vec<RunEvent> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match message["type"].as_str() {
            Some("session") => self.session(&message),
            Some("message_start") => {
                if message["message"]["role"].as_str() == Some("assistant") {
                    self.delta_buf.clear();
                    self.saw_deltas = false;
                }
                Vec::new()
            }
            Some("message_update") => self.message_update(&message),
            Some("message_end") => self.message_end(line, &message),
            Some("tool_execution_start") => self.tool_start(&message),
            Some("tool_execution_end") => self.tool_end(&message),
            Some("turn_end") => {
                self.inspect_assistant_status(&message["message"]);
                Vec::new()
            }
            Some("auto_retry_end") => {
                if message["success"] == false {
                    let msg = message["finalError"]
                        .as_str()
                        .unwrap_or("provider retry failed")
                        .to_owned();
                    self.error_message = Some(msg);
                } else if message["success"] == true {
                    self.error_message = None;
                }
                Vec::new()
            }
            Some("agent_end") => {
                self.agent_end(&message);
                Vec::new()
            }
            Some("agent_settled") => {
                self.saw_settled = true;
                if message["aborted"] == true {
                    self.aborted = true;
                    if self.error_message.is_none() {
                        self.error_message = Some("agent run aborted".to_owned());
                    }
                }
                Vec::new()
            }
            Some("extension_error") => self.extension_error(&message),
            _ => Vec::new(),
        }
    }

    fn session(&mut self, message: &Value) -> Vec<RunEvent> {
        if self.saw_session {
            return Vec::new();
        }
        let Some(id) = message["id"].as_str().filter(|id| !id.is_empty()) else {
            return Vec::new();
        };
        self.saw_session = true;
        vec![RunEvent::Session { id: id.to_owned() }]
    }

    fn message_update(&mut self, message: &Value) -> Vec<RunEvent> {
        let mut events = Vec::new();
        let ev = &message["assistantMessageEvent"];
        match ev["type"].as_str() {
            Some("text_delta") => {
                if let Some(delta) = ev["delta"].as_str()
                    && !delta.is_empty()
                {
                    self.delta_buf.push_str(delta);
                    self.saw_deltas = true;
                    self.result_text = Some(self.delta_buf.clone());
                    events.push(RunEvent::Text {
                        text: delta.to_owned(),
                    });
                }
            }
            Some("error") => {
                let reason = ev["reason"].as_str();
                if reason == Some("aborted") {
                    self.aborted = true;
                }
                let text = ev["error"]["errorMessage"]
                    .as_str()
                    .or_else(|| ev["error"]["message"].as_str())
                    .or_else(|| ev["error"].as_str())
                    .or(reason)
                    .unwrap_or("assistant error")
                    .to_owned();
                self.error_message = Some(text);
            }
            _ => {}
        }
        // A streaming update's usage is partial: only `message_end` is counted, once.
        events
    }

    fn message_end(&mut self, line: &str, message: &Value) -> Vec<RunEvent> {
        let msg = &message["message"];
        if msg["role"].as_str() != Some("assistant") {
            return Vec::new();
        }
        let mut events = Vec::new();
        if let Some(text) = assistant_text(msg) {
            self.result_text = Some(text.clone());
            if !self.saw_deltas {
                events.push(RunEvent::Text { text });
            }
        }
        self.delta_buf.clear();
        self.saw_deltas = false;

        if let Some(usage) = parse_usage(line, &msg["usage"]) {
            events.push(usage);
        }
        self.inspect_assistant_status(msg);
        events
    }

    fn tool_start(&mut self, message: &Value) -> Vec<RunEvent> {
        let name = message["toolName"].as_str().unwrap_or("tool").to_owned();
        if let Some(id) = message["toolCallId"].as_str() {
            self.tools.insert(id.to_owned(), name.clone());
        }
        let summary = tool_input(&name, &message["args"]);
        vec![RunEvent::ToolCall { name, summary }]
    }

    fn tool_end(&mut self, message: &Value) -> Vec<RunEvent> {
        let name = message["toolName"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| {
                message["toolCallId"]
                    .as_str()
                    .and_then(|id| self.tools.get(id))
                    .cloned()
            })
            .unwrap_or_else(|| "tool".to_owned());
        let ok = message["isError"] != true;
        let result = &message["result"];
        let raw = if !result["content"].is_null() {
            content_text(&result["content"])
        } else {
            content_text(result)
        };
        vec![RunEvent::ToolResult {
            name,
            ok,
            summary: one_line(&raw),
        }]
    }

    fn agent_end(&mut self, message: &Value) {
        let Some(messages) = message["messages"].as_array() else {
            return;
        };
        if let Some(last_assistant) = messages
            .iter()
            .rev()
            .find(|msg| msg["role"].as_str() == Some("assistant"))
        {
            if self.result_text.is_none()
                && let Some(text) = assistant_text(last_assistant)
            {
                self.result_text = Some(text);
            }
            self.inspect_assistant_status(last_assistant);
        }
    }

    fn inspect_assistant_status(&mut self, msg: &Value) {
        let Some(reason) = msg["stopReason"].as_str() else {
            return;
        };
        self.last_stop_reason = Some(reason.to_owned());
        match reason {
            "error" => {
                let text = msg["errorMessage"]
                    .as_str()
                    .unwrap_or("assistant returned an error")
                    .to_owned();
                self.error_message = Some(text);
            }
            "aborted" => {
                self.aborted = true;
                let text = msg["errorMessage"]
                    .as_str()
                    .unwrap_or("agent run aborted")
                    .to_owned();
                self.error_message = Some(text);
            }
            "length" => {
                let text = msg["errorMessage"]
                    .as_str()
                    .unwrap_or("response truncated (stop reason: length)")
                    .to_owned();
                self.error_message = Some(text);
            }
            "stop" | "toolUse" => {
                self.error_message = None;
            }
            _ => {}
        }
    }

    fn extension_error(&self, message: &Value) -> Vec<RunEvent> {
        let Some(error) = message["error"].as_str() else {
            return Vec::new();
        };
        let line = match message["extensionPath"].as_str() {
            Some(path) => format!("extension error ({path}): {error}"),
            None => format!("extension error: {error}"),
        };
        vec![RunEvent::Stderr { line }]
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
        if let Some(msg) = &self.error_message {
            return Some(msg.clone());
        }
        if self.aborted {
            return Some("agent run aborted".to_owned());
        }
        if let Some(reason @ ("error" | "aborted" | "length")) = self.last_stop_reason.as_deref() {
            return Some(format!("assistant stopped with reason {reason}"));
        }
        None
    }

    fn zero_exit_succeeds(&self) -> bool {
        self.saw_settled
            && !self.aborted
            && self.error_message.is_none()
            && !matches!(
                self.last_stop_reason.as_deref(),
                Some("error" | "aborted" | "length")
            )
    }
}

fn assistant_text(msg: &Value) -> Option<String> {
    match &msg["content"] {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Array(blocks) => {
            let mut out = String::new();
            for block in blocks {
                if block["type"].as_str() == Some("text")
                    && let Some(text) = block["text"].as_str()
                {
                    out.push_str(text);
                }
            }
            (!out.is_empty()).then_some(out)
        }
        _ => None,
    }
}

fn parse_usage(line: &str, usage: &Value) -> Option<RunEvent> {
    if !usage.is_object() {
        return None;
    }
    let has_counts = usage["input"].is_u64() || usage["output"].is_u64();
    let cost_e7 = extract_cost_total_e7(line, usage);
    if !has_counts && cost_e7.is_none() {
        return None;
    }
    let input_tokens = usage["input"].as_u64().unwrap_or(0);
    let output_tokens = usage["output"].as_u64().unwrap_or(0);
    Some(RunEvent::Usage {
        input_tokens,
        output_tokens,
        cost_e7: unpriced_zero(cost_e7, input_tokens, output_tokens),
    })
}

/// A price of 0 with tokens is not known to be free (an uncatalogued model, or a key whose
/// charge is billed elsewhere): it is unpriced, never `$0.00` (plan/15 §3). Pi and OpenCode only.
pub(crate) fn unpriced_zero(cost_e7: Option<i64>, input: u64, output: u64) -> Option<i64> {
    match cost_e7 {
        Some(0) if input > 0 || output > 0 => None,
        other => other,
    }
}

fn extract_cost_total_e7(line: &str, usage: &Value) -> Option<i64> {
    if !usage["cost"]["total"].is_number() {
        return None;
    }
    // Parse from the raw JSON decimal text under `"cost"` when present, avoiding float drift.
    if let Some(cost_pos) = line.find("\"cost\"")
        && let Some(raw) = json_number(&line[cost_pos..], "total")
        && let Some(e7) = decimal_to_e7(raw)
    {
        return Some(e7);
    }
    decimal_to_e7(&usage["cost"]["total"].to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn parse_fixture(name: &str) -> (Vec<RunEvent>, Parser) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/pi/stream")
            .join(name);
        let file = std::fs::read_to_string(path).unwrap();
        let mut parser = Parser::default();
        let mut events = Vec::new();
        for line in file.lines() {
            events.extend(parser.line(line));
        }
        (events, parser)
    }

    #[test]
    fn every_pi_stream_fixture_parses_to_expected_events() {
        let (events, parser) = parse_fixture("docs-example-session.jsonl");
        assert_eq!(events, [RunEvent::Session { id: "uuid".into() }]);
        assert!(!parser.zero_exit_succeeds(), "no agent_settled yet");

        let (events, parser) = parse_fixture("docs-example-sequence.jsonl");
        assert_eq!(
            events,
            [RunEvent::Text {
                text: "Hello".into()
            }]
        );
        assert_eq!(parser.result_text().as_deref(), Some("Hello"));
        assert!(parser.zero_exit_succeeds());
        assert!(parser.failure_message().is_none());

        // A streaming update's usage is not counted: only `message_end` is (plan/15 §3).
        let (events, _) = parse_fixture("docs-example-message-update.jsonl");
        assert_eq!(
            events,
            [RunEvent::Text {
                text: "Hello ".into()
            }]
        );

        let (events, _) = parse_fixture("docs-example-tool.jsonl");
        assert_eq!(
            events,
            [
                RunEvent::ToolCall {
                    name: "bash".into(),
                    summary: "ls -la".into(),
                },
                RunEvent::ToolResult {
                    name: "bash".into(),
                    ok: true,
                    summary: "complete output".into(),
                },
            ]
        );

        let (events, parser) = parse_fixture("docs-example-retry.jsonl");
        assert!(events.is_empty());
        assert!(parser.failure_message().is_none());

        let (events, parser) = parse_fixture("docs-example-compaction.jsonl");
        assert!(events.is_empty());
        assert!(parser.failure_message().is_none());

        let (events, _) = parse_fixture("docs-example-rpc.jsonl");
        assert!(events.is_empty());

        let (events, _) = parse_fixture("docs-example-rpc-commands.jsonl");
        assert!(events.is_empty());

        let (events, _) = parse_fixture("docs-example-rpc-events.jsonl");
        assert_eq!(
            events,
            [RunEvent::Stderr {
                line: "extension error (/path/to/extension.ts): Error message".into(),
            }]
        );
    }

    #[test]
    fn failed_or_aborted_final_event_fails_even_on_zero_exit() {
        let mut aborted = Parser::default();
        aborted.line(r#"{"type":"session","version":3,"id":"s1","timestamp":"2026-01-01T00:00:00Z","cwd":"/"}"#);
        aborted.line(r#"{"type":"agent_end","messages":[],"willRetry":false}"#);
        aborted.line(r#"{"type":"agent_settled","aborted":true}"#);
        assert!(!aborted.zero_exit_succeeds());
        assert_eq!(
            aborted.failure_message().as_deref(),
            Some("agent run aborted")
        );

        let mut errored = Parser::default();
        errored.line(r#"{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"provider overloaded"}}"#);
        errored.line(r#"{"type":"agent_settled","aborted":false}"#);
        assert!(!errored.zero_exit_succeeds());
        assert_eq!(
            errored.failure_message().as_deref(),
            Some("provider overloaded")
        );

        let mut retry_failed = Parser::default();
        retry_failed
            .line(r#"{"type":"auto_retry_end","success":false,"finalError":"529 overloaded"}"#);
        retry_failed.line(r#"{"type":"agent_settled","aborted":false}"#);
        assert!(!retry_failed.zero_exit_succeeds());
        assert_eq!(
            retry_failed.failure_message().as_deref(),
            Some("529 overloaded")
        );

        let mut truncated = Parser::default();
        truncated.line(r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"half"}],"stopReason":"length"}}"#);
        truncated.line(r#"{"type":"agent_settled","aborted":false}"#);
        assert!(!truncated.zero_exit_succeeds());
        assert!(
            truncated
                .failure_message()
                .as_deref()
                .is_some_and(|m| m.contains("length"))
        );
    }

    #[test]
    fn stream_without_agent_settled_fails_zero_exit() {
        let mut parser = Parser::default();
        parser.line(r#"{"type":"session","version":3,"id":"s1","timestamp":"2026-01-01T00:00:00Z","cwd":"/"}"#);
        parser.line(r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"hi"}}"#);
        parser.line(r#"{"type":"agent_end","messages":[],"willRetry":false}"#);
        assert!(!parser.zero_exit_succeeds());
        assert!(parser.failure_message().is_none());
    }

    #[test]
    fn authoritative_message_end_replaces_deltas_without_duplicating_text() {
        let mut parser = Parser::default();
        assert_eq!(
            parser.line(r#"{"type":"message_start","message":{"role":"assistant","content":[]}}"#),
            vec![]
        );
        assert_eq!(
            parser.line(r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Hel"}}"#),
            vec![RunEvent::Text { text: "Hel".into() }]
        );
        assert_eq!(
            parser.line(r#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"lo"}}"#),
            vec![RunEvent::Text { text: "lo".into() }]
        );
        let end = parser.line(r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Hello!"}],"stopReason":"stop","usage":{"input":12,"output":4,"cost":{"total":0.0123}}}}"#);
        assert_eq!(
            end,
            vec![RunEvent::Usage {
                input_tokens: 12,
                output_tokens: 4,
                cost_e7: Some(123_000),
            }]
        );
        assert_eq!(parser.result_text().as_deref(), Some("Hello!"));
    }

    #[test]
    fn usage_is_counted_once_per_message_and_a_zero_price_with_tokens_is_unpriced() {
        let mut parser = Parser::default();
        parser.line(r#"{"type":"message_start","message":{"role":"assistant","content":[]}}"#);
        let update = parser.line(r#"{"type":"message_update","usage":{"input":7,"output":1,"cost":{"total":0.001}},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Hi"}}"#);
        assert_eq!(update, vec![RunEvent::Text { text: "Hi".into() }]);
        let end = parser.line(r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Hi"}],"stopReason":"stop","usage":{"input":7,"output":2,"cost":{"total":0}}}}"#);
        assert_eq!(
            end,
            vec![RunEvent::Usage {
                input_tokens: 7,
                output_tokens: 2,
                cost_e7: None,
            }],
            "a price of 0 with tokens is unknown, never $0.00"
        );

        // A zero price with no tokens is a real zero.
        let mut parser = Parser::default();
        let end = parser.line(r#"{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"stop","usage":{"input":0,"output":0,"cost":{"total":0}}}}"#);
        assert_eq!(
            end,
            vec![RunEvent::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cost_e7: Some(0),
            }]
        );
    }

    #[test]
    fn a_tool_call_says_its_file_or_command() {
        let mut parser = Parser::default();
        let mut summaries = Vec::new();
        for line in [
            r#"{"type":"tool_execution_start","toolCallId":"1","toolName":"read","args":{"path":"src/a.rs"}}"#,
            r#"{"type":"tool_execution_start","toolCallId":"2","toolName":"write","args":{"path":"src/b.rs","content":"x"}}"#,
            r#"{"type":"tool_execution_start","toolCallId":"3","toolName":"bash","args":{"command":"cargo test"}}"#,
        ] {
            for event in parser.line(line) {
                if let RunEvent::ToolCall { summary, .. } = event {
                    summaries.push(summary);
                }
            }
        }
        assert_eq!(summaries, ["src/a.rs", "src/b.rs", "cargo test"]);
    }

    #[test]
    fn the_web_app_reads_what_this_parser_says_of_the_fixtures() {
        for (name, file) in [
            ("pi-tool", "docs-example-tool.jsonl"),
            ("pi-pieces", "docs-example-message-update.jsonl"),
        ] {
            crate::summary::check_events_json(name, &parse_fixture(file).0);
        }
    }
}
