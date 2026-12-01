//! Parser for `codex exec --json`: one JSON object per line.
//!
//! Written against `tests/fixtures/codex/stream`. Unknown lines are ignored. A run is a success
//! only after `turn.completed` and an exit code of 0.

use std::collections::HashMap;

use serde_json::Value;

use crate::RunEvent;
use crate::process::StreamParser;
use crate::summary::{one_line, tool_input};

/// Item types that are commentary, not tool calls.
const QUIET: &[&str] = &["agent_message", "reasoning"];

#[derive(Debug, Default)]
pub struct Parser {
    result_text: Option<String>,
    error_message: Option<String>,
    saw_turn_completed: bool,
    saw_session: bool,
    /// Tool name by item id, so a completion can be named after its start.
    tools: HashMap<String, String>,
}

impl Parser {
    pub fn line(&mut self, line: &str) -> Vec<RunEvent> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Vec::new();
        };
        match message["type"].as_str() {
            Some("thread.started") => self.session(&message),
            Some("turn.started") | Some("item.updated") => Vec::new(),
            Some("turn.completed") => self.turn_completed(&message),
            Some("item.started") => self.item_started(&message),
            Some("item.completed") => self.item_completed(&message),
            Some("error") => self.fail(&message),
            Some(other) if other.ends_with(".failed") => self.fail(&message),
            _ => Vec::new(),
        }
    }

    fn session(&mut self, message: &Value) -> Vec<RunEvent> {
        if self.saw_session {
            return Vec::new();
        }
        let Some(id) = message["thread_id"].as_str() else {
            return Vec::new();
        };
        self.saw_session = true;
        vec![RunEvent::Session { id: id.to_owned() }]
    }

    fn turn_completed(&mut self, message: &Value) -> Vec<RunEvent> {
        self.saw_turn_completed = true;
        let usage = &message["usage"];
        // No usage object, no usage report: a made-up zero report would stop the engine charging
        // its estimate for a run that reported nothing.
        if !usage.is_object() {
            return Vec::new();
        }
        vec![RunEvent::Usage {
            input_tokens: usage["input_tokens"].as_u64().unwrap_or(0),
            output_tokens: usage["output_tokens"].as_u64().unwrap_or(0),
            // Codex does not report a price.
            cost_e7: None,
        }]
    }

    fn item_started(&mut self, message: &Value) -> Vec<RunEvent> {
        let item = &message["item"];
        let kind = item["type"].as_str().unwrap_or("");
        if QUIET.contains(&kind) || kind.is_empty() {
            return Vec::new();
        }
        let name = tool_name(item);
        if let Some(id) = item["id"].as_str() {
            self.tools.insert(id.to_owned(), name.clone());
        }
        vec![RunEvent::ToolCall {
            name,
            summary: item_summary(item),
        }]
    }

    fn item_completed(&mut self, message: &Value) -> Vec<RunEvent> {
        let item = &message["item"];
        match item["type"].as_str().unwrap_or("") {
            "agent_message" => {
                let Some(text) = item["text"].as_str() else {
                    return Vec::new();
                };
                self.result_text = Some(text.to_owned());
                vec![RunEvent::Text {
                    text: text.to_owned(),
                }]
            }
            "reasoning" | "" => Vec::new(),
            _ => {
                let name = item["id"]
                    .as_str()
                    .and_then(|id| self.tools.get(id))
                    .cloned()
                    .unwrap_or_else(|| tool_name(item));
                vec![RunEvent::ToolResult {
                    name,
                    ok: item_ok(item),
                    summary: result_summary(item),
                }]
            }
        }
    }

    fn fail(&mut self, message: &Value) -> Vec<RunEvent> {
        self.error_message = Some(error_text(message));
        Vec::new()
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
        self.error_message.clone()
    }

    fn zero_exit_succeeds(&self) -> bool {
        self.saw_turn_completed && self.error_message.is_none()
    }
}

fn tool_name(item: &Value) -> String {
    if item["type"] == "mcp_tool_call" {
        let tool = item["tool"].as_str().unwrap_or("tool");
        return match item["server"].as_str() {
            Some(server) => format!("mcp__{server}__{tool}"),
            None => tool.to_owned(),
        };
    }
    item["type"].as_str().unwrap_or("tool").to_owned()
}

fn item_summary(item: &Value) -> String {
    if let Some(command) = item["command"].as_str() {
        return one_line(command);
    }
    if let Some(query) = item["query"].as_str() {
        return one_line(query);
    }
    if item["type"] == "mcp_tool_call" {
        return tool_input(item["tool"].as_str().unwrap_or("tool"), &item["arguments"]);
    }
    // The files a `file_change` item touched, in the order it lists them. The item's shape is
    // from Codex's documentation; no captured run has one (`ADAPTER-NOTES.md`).
    if let Some(changes) = item["changes"].as_array() {
        let paths: Vec<&str> = changes
            .iter()
            .filter_map(|change| change["path"].as_str())
            .collect();
        if !paths.is_empty() {
            return one_line(&paths.join(", "));
        }
    }
    one_line(&item.to_string())
}

fn result_summary(item: &Value) -> String {
    if let Some(output) = item["aggregated_output"].as_str() {
        return one_line(output);
    }
    if let Some(result) = item["result"].as_str() {
        return one_line(result);
    }
    if !item["result"].is_null() {
        return one_line(&item["result"].to_string());
    }
    String::new()
}

fn item_ok(item: &Value) -> bool {
    if item["type"] == "command_execution" {
        return item["exit_code"].as_i64() == Some(0);
    }
    if item["is_error"] == true || !item["error"].is_null() {
        return false;
    }
    !matches!(item["status"].as_str(), Some("failed" | "error"))
}

fn error_text(message: &Value) -> String {
    message["message"]
        .as_str()
        .or_else(|| message["error"].as_str())
        .or_else(|| message["error"]["message"].as_str())
        .unwrap_or("the agent reported an error")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::RunEvent;
    use crate::process::StreamParser;

    fn text(text: &str) -> RunEvent {
        RunEvent::Text { text: text.into() }
    }

    fn parse_fixture(name: &str) -> (Vec<RunEvent>, Parser) {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/codex/stream")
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
    fn a_turn_without_usage_reports_no_usage() {
        let mut parser = Parser::default();
        assert_eq!(
            parser.line(r#"{"type":"turn.completed"}"#),
            Vec::<RunEvent>::new()
        );
        assert!(parser.zero_exit_succeeds(), "the turn still ended normally");
        // Usage with no price stays unpriced.
        assert_eq!(
            parser.line(r#"{"type":"turn.completed","usage":{}}"#),
            vec![RunEvent::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cost_e7: None,
            }]
        );
    }

    #[test]
    fn the_text_fixture() {
        let (events, parser) = parse_fixture("text.jsonl");
        assert_eq!(
            events,
            [
                RunEvent::Session {
                    id: "01a22387-9cae-7472-86d2-42f40765f76d".into()
                },
                text("ok"),
                RunEvent::Usage {
                    input_tokens: 18181,
                    output_tokens: 5,
                    cost_e7: None,
                },
            ]
        );
        assert_eq!(parser.result_text(), Some("ok".into()));
        assert!(parser.zero_exit_succeeds());
    }

    #[test]
    fn the_tool_fixture() {
        let (events, parser) = parse_fixture("tool.jsonl");
        assert_eq!(
            events,
            [
                RunEvent::Session {
                    id: "01a22388-ad47-7be3-b45c-63312d538479".into()
                },
                RunEvent::ToolCall {
                    name: "command_execution".into(),
                    summary: "/usr/bin/zsh -lc 'echo hi'".into(),
                },
                RunEvent::ToolResult {
                    name: "command_execution".into(),
                    ok: true,
                    summary: "hi".into(),
                },
                text("done"),
                RunEvent::Usage {
                    input_tokens: 36435,
                    output_tokens: 47,
                    cost_e7: None,
                },
            ]
        );
        assert_eq!(parser.result_text(), Some("done".into()));
        assert!(parser.zero_exit_succeeds());
    }

    #[test]
    fn other_lines() {
        let cases: Vec<(&str, &str, Vec<RunEvent>)> = vec![
            ("not json", "Reading additional input from stdin...", vec![]),
            ("empty", "", vec![]),
            ("turn started", r#"{"type":"turn.started"}"#, vec![]),
            (
                "unknown type",
                r#"{"type":"something_new","payload":{"huge":true}}"#,
                vec![],
            ),
            (
                "reasoning is ignored",
                r#"{"type":"item.completed","item":{"id":"item_0","type":"reasoning","text":"hmm"}}"#,
                vec![],
            ),
            (
                "web search",
                r#"{"type":"item.started","item":{"id":"item_9","type":"web_search","query":"zerohead"}}"#,
                vec![RunEvent::ToolCall {
                    name: "web_search".into(),
                    summary: "zerohead".into(),
                }],
            ),
            (
                "mcp tool",
                r#"{"type":"item.started","item":{"id":"item_2","type":"mcp_tool_call","server":"zerohead","tool":"task_get","arguments":{"task_id":"t1"}}}"#,
                vec![RunEvent::ToolCall {
                    name: "mcp__zerohead__task_get".into(),
                    summary: r#"{"task_id":"t1"}"#.into(),
                }],
            ),
            (
                "failed command",
                r#"{"type":"item.completed","item":{"id":"item_3","type":"command_execution","command":"false","aggregated_output":"no","exit_code":1,"status":"failed"}}"#,
                vec![RunEvent::ToolResult {
                    name: "command_execution".into(),
                    ok: false,
                    summary: "no".into(),
                }],
            ),
        ];
        for (name, line, expected) in cases {
            assert_eq!(Parser::default().line(line), expected, "{name}");
        }
    }

    #[test]
    fn an_error_event_fails_the_run_and_a_turn_is_required() {
        let mut parser = Parser::default();
        assert!(
            parser
                .line(r#"{"type":"error","message":"boom"}"#)
                .is_empty()
        );
        assert_eq!(parser.failure_message().as_deref(), Some("boom"));
        assert!(!parser.zero_exit_succeeds());

        let mut parser = Parser::default();
        parser.line(r#"{"type":"thread.started","thread_id":"t"}"#);
        assert!(
            !parser.zero_exit_succeeds(),
            "exit 0 without a turn is not success"
        );
        parser.line(r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":2}}"#);
        assert!(parser.zero_exit_succeeds());
        assert!(parser.failure_message().is_none());
    }

    #[test]
    fn the_session_id_is_reported_once_and_the_last_message_is_kept() {
        let mut parser = Parser::default();
        let first = parser.line(r#"{"type":"thread.started","thread_id":"t-1"}"#);
        let second = parser.line(r#"{"type":"thread.started","thread_id":"t-1"}"#);
        assert_eq!(first, vec![RunEvent::Session { id: "t-1".into() }]);
        assert!(second.is_empty());
        parser.line(
            r#"{"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":"one"}}"#,
        );
        parser.line(
            r#"{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"two"}}"#,
        );
        assert_eq!(parser.result_text(), Some("two".into()));
    }

    #[test]
    fn a_failed_turn_uses_its_message() {
        let mut parser = Parser::default();
        parser.line(r#"{"type":"turn.failed","error":{"message":"overloaded"}}"#);
        assert_eq!(parser.failure_message().as_deref(), Some("overloaded"));
        assert!(!parser.zero_exit_succeeds());
    }

    #[test]
    fn a_file_change_says_its_files_and_an_mcp_call_its_key_argument() {
        // The `file_change` shape is from Codex's documentation; no captured run has one.
        let mut parser = Parser::default();
        let events = parser.line(
            r#"{"type":"item.completed","item":{"id":"item_4","type":"file_change","changes":[{"path":"src/a.rs","kind":"update"},{"path":"src/b.rs","kind":"add"}],"status":"completed"}}"#,
        );
        assert_eq!(
            events,
            [RunEvent::ToolResult {
                name: "file_change".into(),
                ok: true,
                summary: String::new(),
            }]
        );
        let started = parser.line(
            r#"{"type":"item.started","item":{"id":"item_5","type":"file_change","changes":[{"path":"src/a.rs","kind":"update"},{"path":"src/b.rs","kind":"add"}],"status":"in_progress"}}"#,
        );
        assert_eq!(
            started,
            [RunEvent::ToolCall {
                name: "file_change".into(),
                summary: "src/a.rs, src/b.rs".into(),
            }]
        );
        let memory = parser.line(
            r#"{"type":"item.started","item":{"id":"item_6","type":"mcp_tool_call","server":"zerohead","tool":"memory_read","arguments":{"path":"knowledge/login-flow.md"}}}"#,
        );
        assert_eq!(
            memory,
            [RunEvent::ToolCall {
                name: "mcp__zerohead__memory_read".into(),
                summary: "knowledge/login-flow.md".into(),
            }]
        );
    }

    #[test]
    fn the_web_app_reads_what_this_parser_says_of_the_fixtures() {
        crate::summary::check_events_json("codex-tool", &parse_fixture("tool.jsonl").0);
    }
}
