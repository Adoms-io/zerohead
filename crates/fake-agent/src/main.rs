//! A stand-in for the Claude Code CLI, for tests only. It takes the arguments the `claude_code`
//! adapter passes and prints Claude Code's stream-json lines. `ZEROHEAD_FAKE_SCENARIO` picks
//! what it does:
//!
//! - `text_only`: print a reply and succeed (the default).
//! - `complete_task`: through the tool endpoint in `--mcp-config`, comment on the task named in
//!   the prompt (`Task ID: <id>`) and set it to `done`, then succeed.
//! - `fail`: exit with code 1.
//! - `hang`: start a child process and run until killed. The child holds a TCP port open, so a
//!   test can see whether the whole process tree died.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

const SCENARIO: &str = "ZEROHEAD_FAKE_SCENARIO";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = std::env::var(SCENARIO).unwrap_or_else(|_| "text_only".to_owned());
    match scenario.as_str() {
        "text_only" => text_only(),
        "complete_task" => complete_task(&args),
        "fail" => fail(),
        "hang" => hang(),
        "hang_leaf" => hang_leaf(),
        other => {
            eprintln!("zerohead-fake-agent: unknown scenario `{other}`");
            ExitCode::from(2)
        }
    }
}

fn text_only() -> ExitCode {
    init();
    say("Hello from the fake agent.");
    result(false, "Hello from the fake agent.");
    ExitCode::SUCCESS
}

fn complete_task(args: &[String]) -> ExitCode {
    init();
    match try_complete_task(args) {
        Ok(()) => {
            result(false, "Task completed.");
            ExitCode::SUCCESS
        }
        Err(error) => {
            result(true, &error);
            ExitCode::FAILURE
        }
    }
}

fn try_complete_task(args: &[String]) -> Result<(), String> {
    let prompt = value_of(args, "-p").ok_or("no -p <prompt> argument")?;
    let task_id = prompt
        .lines()
        .find_map(|line| line.trim().strip_prefix("Task ID: "))
        .ok_or("the prompt names no task (`Task ID: <id>`)")?
        .trim();
    let mcp = Mcp::from_config(value_of(args, "--mcp-config").ok_or("no --mcp-config argument")?)?;

    mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "zerohead-fake-agent", "version": env!("CARGO_PKG_VERSION")}
        }),
    )?;
    mcp.notify("notifications/initialized")?;
    say("I will comment on the task and mark it done.");
    mcp.tool(
        "task_comment",
        json!({"task_id": task_id, "body": "Done by the fake agent."}),
    )?;
    mcp.tool(
        "task_set_status",
        json!({"task_id": task_id, "status": "done"}),
    )?;
    Ok(())
}

fn fail() -> ExitCode {
    init();
    eprintln!("zerohead-fake-agent: failing on purpose");
    ExitCode::FAILURE
}

fn hang() -> ExitCode {
    init();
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
        Some(port) => say(&format!("leaf port {port}")),
        None => say("no leaf"),
    }
    sleep_forever()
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

/// The value after a flag such as `-p`.
fn value_of<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    let position = args.iter().position(|arg| arg == flag)?;
    args.get(position + 1).map(String::as_str)
}

// Output, in Claude Code's stream-json shapes.

fn emit(line: Value) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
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

    /// Calls a tool, printing the `tool_use` and `tool_result` lines around it.
    fn tool(&self, name: &str, arguments: Value) -> Result<(), String> {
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
            Ok(text) => (false, text),
            Err(text) => (true, text),
        };
        emit(json!({
            "type": "user",
            "message": {"content": [{
                "type": "tool_result",
                "tool_use_id": id,
                "is_error": is_error,
                "content": text
            }]}
        }));
        outcome
            .map(drop)
            .map_err(|error| format!("{name} failed: {error}"))
    }
}
