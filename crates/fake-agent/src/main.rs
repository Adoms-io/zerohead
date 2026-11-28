//! A stand-in for the Claude Code and Codex CLIs, for tests only.
//!
//! Which stream it speaks comes from the arguments, the same ones the adapters pass: `exec` as the
//! first argument is Codex, anything else is Claude Code. `ZEROHEAD_FAKE_SCENARIO` picks what it
//! does:
//!
//! - `text_only`: print a reply and succeed (the default).
//! - `complete_task`: through the run's MCP server, comment on the task named in the prompt
//!   (`Task ID: <id>`) and set it to `done`, then succeed. Claude reads the server from
//!   `--mcp-config`. Codex reads the URL from `-c mcp_servers.zerohead.url=…` and the bearer
//!   token from the environment variable named by
//!   `-c mcp_servers.zerohead.bearer_token_env_var=…`.
//! - `fail`: exit with code 1.
//! - `hang`: start a child process and run until killed. The child holds a TCP port open, so a
//!   test can see whether the whole process tree died.
//! - `no_turn`: exit 0 without a Claude `result` line or a Codex `turn.completed`.
//!
//! The prompt is read from stdin until EOF. `ZEROHEAD_FAKE_ECHO_PROMPT=1` makes `text_only` reply
//! with that prompt.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

const SCENARIO: &str = "ZEROHEAD_FAKE_SCENARIO";
const ECHO_PROMPT: &str = "ZEROHEAD_FAKE_ECHO_PROMPT";

#[derive(Clone, Copy)]
enum Format {
    Claude,
    Codex,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = std::env::var(SCENARIO).unwrap_or_else(|_| "text_only".to_owned());
    if scenario == "hang_leaf" {
        return hang_leaf();
    }
    let prompt = read_prompt();
    let format = if args.first().map(String::as_str) == Some("exec") {
        Format::Codex
    } else {
        Format::Claude
    };
    if matches!(format, Format::Codex) {
        // The real CLI prints this whenever stdin is closed. It is not a failure.
        eprintln!("Reading additional input from stdin...");
    }
    match scenario.as_str() {
        "text_only" => text_only(format, &prompt),
        "complete_task" => complete_task(format, &args, &prompt),
        "fail" => fail(format),
        "hang" => hang(format),
        "no_turn" => no_turn(format),
        other => {
            eprintln!("zerohead-fake-agent: unknown scenario `{other}`");
            ExitCode::from(2)
        }
    }
}

fn read_prompt() -> String {
    let mut prompt = String::new();
    let _ = std::io::stdin().read_to_string(&mut prompt);
    prompt
}

fn text_only(format: Format, prompt: &str) -> ExitCode {
    let reply = if std::env::var(ECHO_PROMPT).ok().as_deref() == Some("1") {
        prompt.to_owned()
    } else {
        "Hello from the fake agent.".to_owned()
    };
    match format {
        Format::Claude => {
            claude_noise();
            init();
            say(&reply);
            rate_limit();
            result(false, &reply);
        }
        Format::Codex => {
            thread_started();
            turn_started();
            agent_message(&reply);
            turn_completed();
        }
    }
    ExitCode::SUCCESS
}

fn complete_task(format: Format, args: &[String], prompt: &str) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => {
            thread_started();
            turn_started();
        }
    }
    match try_complete_task(format, args, prompt) {
        Ok(()) => {
            match format {
                Format::Claude => result(false, "Task completed."),
                Format::Codex => {
                    agent_message("Task completed.");
                    turn_completed();
                }
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            match format {
                Format::Claude => result(true, &error),
                Format::Codex => emit(json!({"type": "error", "message": error})),
            }
            ExitCode::FAILURE
        }
    }
}

fn try_complete_task(format: Format, args: &[String], prompt: &str) -> Result<(), String> {
    let task_id = prompt
        .lines()
        .find_map(|line| line.trim().strip_prefix("Task ID: "))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or("the prompt names no task (`Task ID: <id>`)")?;
    let mcp = match format {
        Format::Claude => {
            Mcp::from_config(value_of(args, "--mcp-config").ok_or("no --mcp-config argument")?)?
        }
        Format::Codex => Mcp::from_codex_args(args)?,
    };

    mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "zerohead-fake-agent", "version": env!("CARGO_PKG_VERSION")}
        }),
    )?;
    mcp.notify("notifications/initialized")?;
    speak(format, "I will comment on the task and mark it done.");
    mcp.tool(
        format,
        "task_comment",
        json!({"task_id": task_id, "body": "Done by the fake agent."}),
    )?;
    mcp.tool(
        format,
        "task_set_status",
        json!({"task_id": task_id, "status": "done"}),
    )?;
    Ok(())
}

fn fail(format: Format) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => {
            thread_started();
            emit(json!({"type": "error", "message": "zerohead-fake-agent: failing on purpose"}));
        }
    }
    eprintln!("zerohead-fake-agent: failing on purpose");
    ExitCode::FAILURE
}

fn hang(format: Format) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => thread_started(),
    }
    let leaf = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .env(SCENARIO, "hang_leaf")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
    });
    let port = leaf.ok().and_then(|mut leaf| {
        let mut line = String::new();
        BufReader::new(leaf.stdout.take()?)
            .read_line(&mut line)
            .ok()?;
        // The leaf is left running on purpose: only killing the process tree stops it.
        Some(line.trim().to_owned())
    });
    match port {
        Some(port) => speak(format, &format!("leaf port {port}")),
        None => speak(format, "no leaf"),
    }
    sleep_forever()
}

fn no_turn(format: Format) -> ExitCode {
    match format {
        Format::Claude => init(),
        Format::Codex => thread_started(),
    }
    ExitCode::SUCCESS
}

/// Reports its port once, then never touches its standard streams again, so nothing but a kill
/// ends it.
fn hang_leaf() -> ExitCode {
    let Ok(listener) = TcpListener::bind(("127.0.0.1", 0)) else {
        return ExitCode::FAILURE;
    };
    let Ok(address) = listener.local_addr() else {
        return ExitCode::FAILURE;
    };
    println!("{}", address.port());
    for connection in listener.incoming() {
        drop(connection);
    }
    sleep_forever()
}

fn sleep_forever() -> ! {
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

/// The value after a flag such as `--mcp-config`.
fn value_of<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let position = args.iter().position(|arg| arg == flag)?;
    args.get(position + 1).map(String::as_str)
}

fn speak(format: Format, text: &str) {
    match format {
        Format::Claude => say(text),
        Format::Codex => agent_message(text),
    }
}

// Output.

fn emit(line: Value) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

fn raw_line(line: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

fn claude_noise() {
    raw_line("not json");
    emit(json!({
        "type": "system",
        "subtype": "hook_started",
        "hook_name": "SessionStart:startup",
        "session_id": "fake-session"
    }));
    emit(json!({"type": "stream_event", "event": {}}));
}

fn init() {
    emit(json!({"type": "system", "subtype": "init", "session_id": "fake-session"}));
}

fn say(text: &str) {
    emit(json!({
        "type": "assistant",
        "message": {"content": [{"type": "text", "text": text}]}
    }));
}

fn rate_limit() {
    emit(json!({
        "type": "rate_limit_event",
        "rate_limit_info": {
            "unifiedWindows": {
                "five_hour": {"utilization": 0.5, "resetsAt": 1_700_000_000},
                "seven_day": {"utilization": 0.25, "resetsAt": 1_700_003_600}
            }
        }
    }));
}

fn result(is_error: bool, text: &str) {
    emit(json!({
        "type": "result",
        "subtype": if is_error { "error_during_execution" } else { "success" },
        "is_error": is_error,
        "result": text,
        "total_cost_usd": 0.0123,
        "usage": {"input_tokens": 10, "output_tokens": 5}
    }));
}

fn thread_started() {
    emit(json!({"type": "thread.started", "thread_id": "fake-session"}));
}

fn turn_started() {
    emit(json!({"type": "turn.started"}));
}

fn agent_message(text: &str) {
    emit(json!({
        "type": "item.completed",
        "item": {"id": "item_msg", "type": "agent_message", "text": text}
    }));
}

fn turn_completed() {
    emit(json!({
        "type": "turn.completed",
        "usage": {"input_tokens": 10, "output_tokens": 5}
    }));
}

/// A minimal MCP client: JSON-RPC 2.0 over HTTP POST.
struct Mcp {
    url: String,
    authorization: String,
}

impl Mcp {
    /// Reads the zerohead server out of the `--mcp-config` JSON.
    fn from_config(config: &str) -> Result<Self, String> {
        let config: Value =
            serde_json::from_str(config).map_err(|error| format!("bad --mcp-config: {error}"))?;
        let server = &config["mcpServers"]["zerohead"];
        let field = |value: &Value, name: &str| {
            let text = value
                .as_str()
                .ok_or(format!("--mcp-config has no {name}"))?;
            Ok::<_, String>(text.to_owned())
        };
        Ok(Self {
            url: field(&server["url"], "url")?,
            authorization: field(&server["headers"]["Authorization"], "Authorization header")?,
        })
    }

    /// Reads the URL from `-c` and the token from the environment variable that `-c` names.
    fn from_codex_args(args: &[String]) -> Result<Self, String> {
        let mut url = None;
        let mut env_name = None;
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if arg != "-c" {
                continue;
            }
            let Some(pair) = args.next() else { continue };
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            let value = unquote_toml(value);
            if key == "mcp_servers.zerohead.url" {
                url = Some(value);
            } else if key == "mcp_servers.zerohead.bearer_token_env_var" {
                env_name = Some(value);
            }
        }
        let url = url.ok_or("no -c mcp_servers.zerohead.url")?;
        let env_name = env_name.ok_or("no -c mcp_servers.zerohead.bearer_token_env_var")?;
        let token = std::env::var(&env_name).map_err(|_| format!("{env_name} is not set"))?;
        Ok(Self {
            url,
            authorization: format!("Bearer {token}"),
        })
    }

    fn post(&self, body: Value) -> Result<String, String> {
        let mut response = ureq::post(&self.url)
            .header("Authorization", &self.authorization)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream")
            .send(body.to_string())
            .map_err(|error| format!("{} failed: {error}", body["method"]))?;
        response
            .body_mut()
            .read_to_string()
            .map_err(|error| format!("{} failed: {error}", body["method"]))
    }

    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let text = self.post(body)?;
        let response: Value = serde_json::from_str(&text)
            .map_err(|error| format!("{method}: bad response ({error}): {text}"))?;
        if !response["error"].is_null() {
            return Err(format!("{method}: {}", response["error"]));
        }
        Ok(response["result"].clone())
    }

    fn notify(&self, method: &str) -> Result<(), String> {
        self.post(json!({"jsonrpc": "2.0", "method": method}))
            .map(drop)
    }

    /// Calls a tool and prints the call and its result in the active CLI's shape.
    fn tool(&self, format: Format, name: &str, arguments: Value) -> Result<(), String> {
        let outcome = self
            .request("tools/call", json!({"name": name, "arguments": arguments}))
            .and_then(|result| {
                let text = result["content"][0]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                if result["isError"] == true {
                    Err(text)
                } else {
                    Ok(text)
                }
            });
        let (is_error, text) = match &outcome {
            Ok(text) => (false, text.clone()),
            Err(text) => (true, text.clone()),
        };
        match format {
            Format::Claude => {
                let id = format!("toolu_{name}");
                emit(json!({
                    "type": "assistant",
                    "message": {"content": [{
                        "type": "tool_use",
                        "id": id,
                        "name": format!("mcp__zerohead__{name}"),
                        "input": arguments
                    }]}
                }));
                emit(json!({
                    "type": "user",
                    "message": {"content": [{
                        "type": "tool_result",
                        "tool_use_id": id,
                        "is_error": is_error,
                        "content": text
                    }]}
                }));
            }
            Format::Codex => {
                let id = format!("item_{name}");
                emit(json!({
                    "type": "item.started",
                    "item": {
                        "id": id,
                        "type": "mcp_tool_call",
                        "server": "zerohead",
                        "tool": name,
                        "arguments": arguments,
                        "status": "in_progress"
                    }
                }));
                emit(json!({
                    "type": "item.completed",
                    "item": {
                        "id": id,
                        "type": "mcp_tool_call",
                        "server": "zerohead",
                        "tool": name,
                        "result": text,
                        "status": if is_error { "failed" } else { "completed" }
                    }
                }));
            }
        }
        outcome
            .map(drop)
            .map_err(|error| format!("{name} failed: {error}"))
    }
}

/// The value half of a `-c key="value"` override.
fn unquote_toml(value: &str) -> String {
    let value = value.trim();
    let Some(inner) = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
    else {
        return value.to_owned();
    };
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(next) = chars.next() {
                out.push(next);
            }
        } else {
            out.push(ch);
        }
    }
    out
}
