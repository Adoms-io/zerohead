//! Parser for `cursor-agent -p --output-format stream-json`: one JSON object per line.
//!
//! Written from Cursor's documentation (`ADAPTER-NOTES.md`), not from a real run. The events it
//! knows are `system` (`init`), `user`, `assistant`, `tool_call` (`started` / `completed`) and
//! `result`. A line it does not know, and a line that is not JSON, becomes text and never fails a
//! run. A run is a success only when a `result` line says so and the exit code is 0.

use std::collections::HashMap;

use serde_json::Value;

use crate::RunEvent;
use crate::process::StreamParser;
use crate::summary::{one_line, tool_input};

/// What is added when a failure reads like a missing sign-in.
const SIGN_IN_HINT: &str = "Sign in to Cursor by running `cursor-agent login` in a terminal as the same user, \
or set CURSOR_API_KEY in this agent's environment settings";

/// Fragments (lower case) of the messages that mean "not signed in".
const SIGN_IN_WORDS: &[&str] = &[
    "not authenticated",
    "not logged in",
    "authentication required",
    "authentication failed",
    "unauthenticated",
    "login required",
    "agent login",
    "invalid api key",
    "missing api key",
    "no api key",
];

#[derive(Debug, Default)]
pub struct Parser {
    saw_session: bool,
    /// A `result` line said `success`.
    succeeded: bool,
    result_text: Option<String>,
    /// The last assistant message, for a result line that carries no text.
    last_text: Option<String>,
    error_message: Option<String>,
    /// Tool name by `call_id`, so a completion is named after its start.
    tools: HashMap<String, String>,
}

impl Parser {
    pub fn line(&mut self, line: &str) -> Vec<RunEvent> {
        if line.trim().is_empty() {
            return Vec::new();
        }
        let Ok(message @ Value::Object(_)) = serde_json::from_str::<Value>(line) else {
            return vec![text(line)];
        };
        let mut events = Vec::new();
        if !self.saw_session
            && let Some(id) = message["session_id"].as_str().filter(|id| !id.is_empty())
        {
            self.saw_session = true;
            events.push(RunEvent::Session { id: id.to_owned() });
        }
        let known = match message["type"].as_str() {
            Some("system") => true,
            // The prompt, sent back.
            Some("user") => true,
            Some("assistant") => self.assistant(&message, &mut events),
            Some("tool_call") => self.tool_call(&message, &mut events),
            Some("result") => self.result(&message, &mut events),
            Some("error") => self.error(&message),
            _ => false,
        };
        if !known {
            events.push(text(line));
        }
        events
    }

    fn assistant(&mut self, message: &Value, events: &mut Vec<RunEvent>) -> bool {
        let Some(parts) = message["message"]["content"].as_array() else {
            return false;
        };
        // Partial output (`--stream-partial-output`) is never asked for, so every `assistant`
        // line is a whole message and none is a duplicate.
        let said: String = parts
            .iter()
            .filter(|part| part["type"].as_str().is_none_or(|kind| kind == "text"))
            .filter_map(|part| part["text"].as_str())
            .collect();
        if !said.trim().is_empty() {
            self.last_text = Some(said.clone());
            events.push(RunEvent::Text { text: said });
        }
        true
    }

    fn tool_call(&mut self, message: &Value, events: &mut Vec<RunEvent>) -> bool {
        let Some((name, body)) = message["tool_call"]
            .as_object()
            .and_then(|call| call.iter().next())
        else {
            return false;
        };
        let (name, input) = describe(name, body);
        let id = message["call_id"].as_str();
        match message["subtype"].as_str() {
            Some("started") => {
                if let Some(id) = id {
                    self.tools.insert(id.to_owned(), name.clone());
                }
                events.push(RunEvent::ToolCall {
                    name,
                    summary: input,
                });
                true
            }
            Some("completed") => {
                let name = id.and_then(|id| self.tools.remove(id)).unwrap_or(name);
                let (ok, summary) = outcome(&body["result"]);
                events.push(RunEvent::ToolResult {
                    name,
                    ok,
                    summary: one_line(&summary),
                });
                true
            }
            _ => false,
        }
    }

    fn result(&mut self, message: &Value, events: &mut Vec<RunEvent>) -> bool {
        let usage = &message["usage"];
        // The documented `result` line carries no usage. With no usage object nothing is
        // reported, so the engine charges its estimate (`plan/05` section 7): a made-up zero
        // report would count every run as $0 against a budget. A usage object, if it ever
        // comes, is tokens only: the CLI reports no price, so the cost stays unknown.
        if usage.is_object() {
            let count = |names: [&str; 2]| {
                names
                    .iter()
                    .find_map(|name| usage[*name].as_u64())
                    .unwrap_or(0)
            };
            events.push(RunEvent::Usage {
                input_tokens: count(["inputTokens", "input_tokens"]),
                output_tokens: count(["outputTokens", "output_tokens"]),
                cost_e7: None,
            });
        }
        let said = message["result"].as_str().filter(|text| !text.is_empty());
        let failed = message["is_error"].as_bool() == Some(true)
            || message["subtype"]
                .as_str()
                .is_some_and(|kind| kind != "success");
        if failed {
            let kind = message["subtype"].as_str().unwrap_or("error");
            self.error_message = Some(match said {
                Some(text) => text.to_owned(),
                None => format!("Cursor ended the run with an error ({kind})"),
            });
        } else {
            self.succeeded = true;
            self.result_text = said.map(str::to_owned).or_else(|| self.last_text.clone());
        }
        true
    }

    fn error(&mut self, message: &Value) -> bool {
        let said = message["error"]["message"]
            .as_str()
            .or_else(|| message["error"].as_str())
            .or_else(|| message["message"].as_str())
            .unwrap_or("Cursor reported an error");
        self.error_message = Some(said.to_owned());
        true
    }
}

impl StreamParser for Parser {
    fn on_line(&mut self, line: &str) -> Vec<RunEvent> {
        self.line(line)
    }

    fn result_text(&self) -> Option<String> {
        self.result_text.clone().or_else(|| self.last_text.clone())
    }

    fn failure_message(&self) -> Option<String> {
        self.error_message.clone()
    }

    fn zero_exit_succeeds(&self) -> bool {
        self.succeeded && self.error_message.is_none()
    }

    fn explain(&self, message: String) -> String {
        explain(&message)
    }
}

/// The message, with what to do about it when it reads like a missing sign-in.
fn explain(message: &str) -> String {
    let lower = message.to_lowercase();
    if SIGN_IN_WORDS.iter().any(|word| lower.contains(word)) {
        format!("{message}. {SIGN_IN_HINT}")
    } else {
        message.to_owned()
    }
}

fn text(line: &str) -> RunEvent {
    RunEvent::Text {
        text: line.to_owned(),
    }
}

/// A short name and the one-line summary of the arguments of the tool that `tool_call` holds.
///
/// Cursor names the call by its key: `readToolCall`, `writeToolCall` and so on. An MCP tool's
/// arguments carry the server and the tool; any other tool may use `function`.
fn describe(key: &str, body: &Value) -> (String, String) {
    if key == "function" {
        let name = body["name"].as_str().unwrap_or("tool").to_owned();
        let input = match &body["arguments"] {
            // Arguments come as JSON text; text that is not JSON stays text.
            Value::String(text) => {
                serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.clone()))
            }
            other => other.clone(),
        };
        let summary = tool_input(&name, &input);
        return (name, summary);
    }
    let args = &body["args"];
    if let (Some(server), Some(tool)) = (
        args["providerIdentifier"].as_str(),
        args["toolName"].as_str(),
    ) {
        let name = format!("mcp__{server}__{tool}");
        let summary = tool_input(&name, &args["args"]);
        return (name, summary);
    }
    let name = key
        .strip_suffix("ToolCall")
        .filter(|name| !name.is_empty())
        .unwrap_or(key);
    (name.to_owned(), tool_input(name, args))
}

/// Whether a completed call worked, and a short account of what came back.
fn outcome(result: &Value) -> (bool, String) {
    if let Some(done) = result.get("success") {
        return (true, account(done));
    }
    for kind in ["error", "rejected", "failure"] {
        if let Some(problem) = result.get(kind) {
            return (false, account(problem));
        }
    }
    (true, account(result))
}

fn account(value: &Value) -> String {
    for field in ["content", "stdout", "output", "message", "text"] {
        match value.get(field) {
            Some(Value::String(text)) if !text.is_empty() => return text.clone(),
            Some(Value::Array(parts)) => {
                let joined: Vec<&str> = parts
                    .iter()
                    .filter_map(|part| {
                        part["text"]["text"]
                            .as_str()
                            .or_else(|| part["text"].as_str())
                    })
                    .collect();
                if !joined.is_empty() {
                    return joined.join(" ");
                }
            }
            _ => {}
        }
    }
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixtures are written from the documentation, not captured from a run.
    fn read(name: &str) -> String {
        std::fs::read_to_string(format!(
            "{}/tests/fixtures/cursor/stream/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    fn run(text: &str) -> (Parser, Vec<RunEvent>) {
        let mut parser = Parser::default();
        let events = text.lines().flat_map(|line| parser.line(line)).collect();
        (parser, events)
    }

    #[test]
    fn a_documented_run_gives_session_text_tools_and_the_end() {
        let (parser, events) = run(&read("docs-example.jsonl"));
        assert_eq!(
            events[0],
            RunEvent::Session {
                id: "c6b62c6f-7ead-4fd6-9922-e952131177ff".into()
            }
        );
        let kinds: Vec<&str> = events
            .iter()
            .map(|event| match event {
                RunEvent::Session { .. } => "session",
                RunEvent::Text { .. } => "text",
                RunEvent::ToolCall { .. } => "call",
                RunEvent::ToolResult { .. } => "result",
                RunEvent::Usage { .. } => "usage",
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "session", "text", "call", "result", "text", "call", "result", "text"
            ]
        );
        assert_eq!(
            events[2],
            RunEvent::ToolCall {
                name: "read".into(),
                summary: "README.md".into()
            }
        );
        let RunEvent::ToolResult { name, ok, summary } = &events[3] else {
            panic!()
        };
        assert_eq!((name.as_str(), *ok), ("read", true));
        assert!(summary.starts_with("# Project"), "{summary}");
        // The documented `result` has no usage: none is reported, so the engine estimates.
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, RunEvent::Usage { .. }))
        );
        assert!(parser.zero_exit_succeeds());
        assert!(parser.failure_message().is_none());
        assert!(parser.result_text().unwrap().ends_with("summary.txt"));
    }

    #[test]
    fn mcp_tools_are_named_after_their_server_and_a_failed_call_is_not_ok() {
        let (_, events) = run(&read("mcp-and-errors.jsonl"));
        assert!(events.contains(&RunEvent::ToolCall {
            name: "mcp__zerohead__task_comment".into(),
            summary: r#"{"body":"Done","task_id":"t1"}"#.into()
        }));
        assert!(events.contains(&RunEvent::ToolResult {
            name: "mcp__zerohead__task_comment".into(),
            ok: true,
            summary: "comment saved".into()
        }));
        let failed: Vec<_> = events
            .iter()
            .filter(|event| matches!(event, RunEvent::ToolResult { ok: false, .. }))
            .collect();
        assert_eq!(failed.len(), 2, "{events:?}");
        // The `function` shape is named by its own name.
        assert!(events.iter().any(|event| matches!(
            event,
            RunEvent::ToolCall { name, summary } if name == "lookup" && summary == "{\"q\":1}"
        )));
    }

    #[test]
    fn unknown_and_malformed_lines_become_text_and_never_fail_the_run() {
        let (parser, events) = run(&read("unknown-and-malformed.jsonl"));
        let texts: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                RunEvent::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 5, "{texts:?}");
        assert!(texts[0].contains("future_v9_event"));
        assert!(texts[1].starts_with("not json at all"));
        assert!(texts[2].contains("\"type\":\"tool_call\""));
        assert!(parser.zero_exit_succeeds(), "a normal end still counts");
        assert!(parser.failure_message().is_none());
    }

    #[test]
    fn no_result_line_is_not_a_success_even_with_exit_zero() {
        let (parser, _) = run(&read("missing-result.jsonl"));
        assert!(!parser.zero_exit_succeeds());
        assert_eq!(parser.failure_message(), None);
        assert_eq!(parser.result_text().as_deref(), Some("Half way there"));
    }

    #[test]
    fn an_error_result_fails_the_run_with_its_text() {
        let (parser, events) = run(&read("error-result.jsonl"));
        assert!(!parser.zero_exit_succeeds());
        assert_eq!(
            parser.failure_message().as_deref(),
            Some("The model is overloaded")
        );
        assert!(
            parser.result_text().is_none() || parser.result_text().as_deref() == Some("Starting")
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, RunEvent::Usage { .. })),
            "no usage object, no usage report"
        );
    }

    #[test]
    fn an_error_result_without_text_still_says_what_happened() {
        let mut parser = Parser::default();
        parser.line(r#"{"type":"result","subtype":"error_during_execution","is_error":true}"#);
        assert_eq!(
            parser.failure_message().as_deref(),
            Some("Cursor ended the run with an error (error_during_execution)")
        );
        let mut parser = Parser::default();
        parser.line(r#"{"type":"error","error":{"message":"boom"}}"#);
        assert_eq!(parser.failure_message().as_deref(), Some("boom"));
    }

    #[test]
    fn a_missing_sign_in_says_what_to_do() {
        let (parser, _) = run(&read("not-signed-in.jsonl"));
        let message = parser.explain(parser.failure_message().unwrap());
        assert!(message.contains("Not authenticated"), "{message}");
        assert!(message.contains("cursor-agent login"), "{message}");
        assert!(message.contains("CURSOR_API_KEY"), "{message}");
        // What the supervisor makes of the exit code and the last stderr lines gets it too.
        let again = parser.explain("exited with code 1: Authentication required".into());
        assert!(again.contains("cursor-agent login"), "{again}");
        assert_eq!(
            parser.explain("exited with code 1: boom".into()),
            "exited with code 1: boom"
        );
        // A key that is named in some other failure is not a sign-in problem.
        for other in [
            "exited with code 1: rate limit reached for your OpenAI API key",
            "the API key budget of the provider is used up",
        ] {
            assert_eq!(parser.explain(other.into()), other);
        }
        let bad = parser.explain("Invalid API key".into());
        assert!(bad.contains("cursor-agent login"), "{bad}");
    }

    #[test]
    fn a_result_with_no_usage_object_reports_no_usage() {
        let mut parser = Parser::default();
        for line in [
            r#"{"type":"result","subtype":"success","is_error":false,"result":"ok"}"#,
            r#"{"type":"result","subtype":"success","usage":null}"#,
            r#"{"type":"result","subtype":"error","is_error":true,"result":"bad"}"#,
        ] {
            assert_eq!(parser.line(line), Vec::<RunEvent>::new(), "{line}");
        }
        // An empty object is still a usage report: tokens unknown (0), price unknown.
        assert_eq!(
            parser.line(r#"{"type":"result","subtype":"success","usage":{}}"#),
            [RunEvent::Usage {
                input_tokens: 0,
                output_tokens: 0,
                cost_e7: None
            }]
        );
    }

    #[test]
    fn usage_is_read_when_the_cli_reports_it_and_never_priced() {
        let mut parser = Parser::default();
        let events = parser.line(
            r#"{"type":"result","subtype":"success","is_error":false,"result":"ok","usage":{"inputTokens":12,"outputTokens":3,"cacheReadTokens":9}}"#,
        );
        assert_eq!(
            events,
            [RunEvent::Usage {
                input_tokens: 12,
                output_tokens: 3,
                cost_e7: None
            }]
        );
        let events = parser.line(
            r#"{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":4,"output_tokens":5}}"#,
        );
        assert_eq!(
            events,
            [RunEvent::Usage {
                input_tokens: 4,
                output_tokens: 5,
                cost_e7: None
            }]
        );
    }

    #[test]
    fn a_call_says_its_path_command_or_function_argument() {
        let (_, events) = run(&read("mcp-and-errors.jsonl"));
        assert!(events.contains(&RunEvent::ToolCall {
            name: "shell".into(),
            summary: "rm -rf /".into()
        }));
        assert!(events.contains(&RunEvent::ToolCall {
            name: "write".into(),
            summary: "/etc/x".into()
        }));
        // A function's arguments come as JSON text; an unknown tool keeps them whole.
        assert!(events.contains(&RunEvent::ToolCall {
            name: "lookup".into(),
            summary: r#"{"q":1}"#.into()
        }));
    }

    #[test]
    fn the_web_app_reads_what_this_parser_says_of_the_fixtures() {
        for (name, file) in [
            ("cursor-docs", "docs-example.jsonl"),
            ("cursor-mcp", "mcp-and-errors.jsonl"),
            ("cursor-unknown", "unknown-and-malformed.jsonl"),
            ("cursor-error", "error-result.jsonl"),
        ] {
            crate::summary::check_events_json(name, &run(&read(file)).1);
        }
    }
}
