//! A stand-in for the Claude Code, Codex, OpenCode, Pi and Cursor CLIs, for tests only.
//!
//! Which stream it speaks comes from the arguments, the same ones the adapters pass: `exec` as the
//! first argument is Codex, `run` OpenCode, `--mode json` Pi, `--trust` Cursor (whose agent reads
//! zerohead's server from the `zerohead` entry of `<home>/.cursor/mcp.json`, expands `${env:NAME}`
//! in it, and only loads it once `mcp enable zerohead` has approved it for the working folder),
//! anything else is Claude Code. `mcp enable <name>` as the arguments is Cursor's approval
//! command: it records the approval under `<home>/.cursor/projects/fake-approvals.json`, appends
//! the call to the file named by `ZEROHEAD_FAKE_ENABLE_LOG` if that is set, and with
//! `ZEROHEAD_FAKE_ENABLE_FAIL=1` (or `leak`, which also prints the run's token) fails, and `hang` starts a leaf process and never ends. `ZEROHEAD_FAKE_SCENARIO` picks what it
//! does:
//!
//! - `text_only`: print a reply and succeed (the default).
//! - `complete_task`: through the run's MCP server, comment on the task named in the prompt
//!   (`Task ID: <id>`) and set it to `done`, then succeed. Claude reads the server from
//!   `--mcp-config`. Codex reads the URL from `-c mcp_servers.zerohead.url=…` and the bearer
//!   token from the environment variable named by
//!   `-c mcp_servers.zerohead.bearer_token_env_var=…`.
//! - `spend`: succeed and report a priced `Usage`. The Claude result line includes
//!   `total_cost_usd` taken from `ZEROHEAD_FAKE_COST_USD` (default `1.00`) as raw decimal text.
//!   Codex streams have no price field, so that path reports unpriced usage.
//! - `ask_approval`: call `approval_request` for the task named in the prompt (`Task ID: <id>`),
//!   kind `plan`, title from `ZEROHEAD_FAKE_APPROVAL_TITLE` (default `Approve this task`), details
//!   from `ZEROHEAD_FAKE_APPROVAL_DETAILS` (default: a sentence naming the task), then end.
//! - `hire`: call `hire_agent` once, for an agent named by `ZEROHEAD_FAKE_HIRE_NAME` (default
//!   `Bo`), titled `ZEROHEAD_FAKE_HIRE_TITLE` (default `Tester`), on the tool
//!   `ZEROHEAD_FAKE_HIRE_ADAPTER` (default `claude_code`), with fixed instructions and reason,
//!   then end with the tool's answer as its result. When the prompt carries the owner's
//!   decision on a request (`a request you made`) it asks for nothing and ends.
//! - `move_team`: call `move_to_team` once with `agent_id` from `ZEROHEAD_FAKE_MOVE_AGENT` and
//!   `team_id` from `ZEROHEAD_FAKE_MOVE_TEAM` (left out when empty), then end with the tool's
//!   answer as its result (a refusal fails the run).
//! - `use_connector`: through the run's MCP server, list the tools, call one connector tool (the
//!   first whose name starts with `x_`, or the one named by `ZEROHEAD_FAKE_CONNECTOR_TOOL`) with
//!   fixed arguments (`{"text": "hello from the fake agent"}`, or the JSON in
//!   `ZEROHEAD_FAKE_CONNECTOR_ARGS`), comment what came back on the task named in the prompt, and
//!   end. When the answer says the call is waiting for the owner's approval, end without a
//!   comment; run again after the owner decides, and the prompt carries `Approval ID: <id>`, it
//!   runs the approved call with the tool `approval_run`. With no connector tool
//!   listed it says so on the task and ends.
//! - `use_cli`: run `"$ZEROHEAD_BIN" agent task comment <id> <text>` as a child process for the
//!   task named in the prompt (`Task ID: <id>`), the way an agent uses the zerohead CLI, print
//!   what it said and end: a failure when the command failed. Claude Code's stream only.
//! - `busy_log`: print a busy log: `ZEROHEAD_FAKE_LINES` lines of text (default 2,500), quickly
//!   (a pause of 1 ms every 10 lines, so hundreds of lines a second, as a chatty agent), then
//!   succeed. With `ZEROHEAD_FAKE_LINES_PER_SECOND` set, a steady stream at that rate instead.
//!   Claude Code's stream only.
//! - `fail`: exit with code 1.
//! - `hang`: start a child process and run until killed. The child holds a TCP port open, so a
//!   test can see whether the whole process tree died.
//! - `no_turn`: exit 0 without a Claude `result` line or a Codex `turn.completed`.
//! - `leak`: print the MCP token and `ZEROHEAD_FAKE_EXTRA` on stdout, stderr, in a tool summary
//!   and in the final result.
//! - `leak_fail`: the same, and the run fails with those secrets in the error.
//! - `leak_long_line_fail`: exit 1 after one stderr line, longer than the 4 KiB failure tail, that
//!   holds the token so that it starts 8 bytes before the front cut of that tail.
//! - `flood`: write 10 MiB with no newline on stdout and on stderr.
//! - `flood_fail`: write many stderr lines and exit 1, with no result line.
//! - `reap_leaves`: start two `hang_leaf` children and reap them as they exit.
//! - `partial`: a valid final line with no trailing newline.
//! - `invalid_utf8`: a stderr line containing a byte that is not UTF-8.
//! - `opencode_zero_exit_error`: an OpenCode `error` event, then exit 0.
//! - `pi_no_key`: what Pi does with no provider API key: a message on stderr (naming
//!   `ZEROHEAD_FAKE_EXTRA` when it is set), no stream, exit 1.
//! - `pi_no_key_exit_zero`: the same, but the exit code is 0.
//! - `no_usage`: succeed with a result line that carries no usage at all (Claude Code, Codex and
//!   Cursor; Cursor never reports any).
//! - `cursor_not_signed_in`: what Cursor's CLI says with no sign-in (assumed text): a message on
//!   stderr, no stream, exit 1.
//! - `cursor_unknown`: unknown and malformed lines among the known ones, then a normal end.
//! - `cursor_zero_exit_error`: a `result` line with `is_error: true`, then exit 0.
//! - `openrouter_key`: says where `OPENROUTER_API_KEY` is (`openrouter env=<bool> args=<bool>
//!   files=<bool> fingerprint=<FNV-1a of the key, hex>`), looking in its own command line
//!   (`/proc/self/cmdline` on Linux, the arguments elsewhere) and every file under the private
//!   folders it was given (`--agent-dir`, `XDG_CONFIG_HOME`) and under `$HOME/.pi`,
//!   `$HOME/.config/opencode` and `$HOME/.local/share/opencode`; then prints the key on stdout and
//!   stderr, so a test sees it redacted, and succeeds.
//! - `openrouter_key_fail`: what Pi or OpenCode does when OpenRouter refuses the key: the key in
//!   an error on stderr and in the stream's error, then exit 1.
//!
//! `--version` and the sign-in status commands (`auth status`, `login status`, `status`) answer at
//! once, as a harness that is signed in, whatever the scenario.
//!
//! `ZEROHEAD_FAKE_REPORT`, when set, is a path. At startup the process writes a JSON object
//! there describing its arguments and the MCP config file. The token itself is never written.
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
    Opencode,
    Pi,
    Cursor,
    Antigravity,
    Plain,
}

/// What Connect asks of a harness without sending a prompt: `--version`, and the sign-in status
/// commands of the real CLIs (`auth status`, `login status`, `status`). Always signed in.
fn probe(args: &[String]) -> Option<ExitCode> {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["--version"] => {
            println!("fake-agent 1.0.0 (stand-in)");
            Some(ExitCode::SUCCESS)
        }
        ["auth" | "login", "status" | "--status"] | ["status"] => {
            println!("Logged in as stand-in");
            Some(ExitCode::SUCCESS)
        }
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = std::env::var(SCENARIO).unwrap_or_else(|_| "text_only".to_owned());
    if scenario == "hang_leaf" {
        return hang_leaf();
    }
    if let Some(code) = probe(&args) {
        return code;
    }
    if args.first().map(String::as_str) == Some("mcp") {
        return mcp_command(&args);
    }
    let format = if args.is_empty() {
        Format::Plain
    } else if args.first().map(String::as_str) == Some("exec") {
        Format::Codex
    } else if args.first().map(String::as_str) == Some("run") {
        Format::Opencode
    } else if args.windows(2).any(|pair| pair == ["--mode", "json"]) {
        Format::Pi
    } else if args.iter().any(|arg| arg == "--trust") {
        Format::Cursor
    } else if args
        .windows(2)
        .any(|pair| pair == ["--input-format", "stream-json"])
    {
        Format::Antigravity
    } else {
        Format::Claude
    };
    write_report(&args, format);
    let prompt = match format {
        Format::Opencode | Format::Pi => args.last().cloned().unwrap_or_default(),
        _ => read_prompt(),
    };
    if matches!(format, Format::Codex) {
        // The real CLI prints this whenever stdin is closed. It is not a failure.
        eprintln!("Reading additional input from stdin...");
    }
    match scenario.as_str() {
        "text_only" => text_only(format, &prompt),
        "claude_commands" => {
            emit(
                json!({"type":"system","subtype":"init","session_id":"fake-session",
                "slash_commands":["remote-review","local","login","../outside"]}),
            );
            result(false, "Done");
            ExitCode::SUCCESS
        }
        "complete_task" => complete_task(format, &args, &prompt),
        "introduce" => introduce(format, &args, &prompt),
        "write_memory" => write_memory(format, &args, &prompt),
        "spend" => spend(format),
        "ask_approval" => ask_approval(format, &args, &prompt),
        "hire" => hire(format, &args, &prompt),
        "move_team" => move_team(format, &args),
        "use_connector" => use_connector(format, &args, &prompt),
        "use_cli" => use_cli(&prompt),
        "busy_log" => busy_log(),
        "fail" => fail(format),
        "hang" => hang(format),
        "no_turn" => no_turn(format),
        "leak" => leak(format, &args, false),
        "leak_fail" => leak(format, &args, true),
        "leak_long_line_fail" => leak_long_line_fail(format, &args),
        "flood" => flood(),
        "flood_fail" => flood_fail(),
        "reap_leaves" => reap_leaves(),
        "partial" => partial(format),
        "invalid_utf8" => invalid_utf8(format, &prompt),
        "opencode_unknown" => opencode_unknown(),
        "opencode_zero_exit_error" => opencode_zero_exit_error(),
        "pi_no_key" => pi_no_key(ExitCode::FAILURE),
        "pi_no_key_exit_zero" => pi_no_key(ExitCode::SUCCESS),
        "pi_zero_exit_error" => pi_zero_exit_error(),
        "pi_zero_exit_aborted" => pi_zero_exit_aborted(),
        "no_usage" => no_usage(format, &prompt),
        "cursor_not_signed_in" => cursor_not_signed_in(),
        "cursor_unknown" => cursor_unknown(),
        "cursor_zero_exit_error" => cursor_zero_exit_error(),
        "openrouter_key" => openrouter_key(format, &args),
        "openrouter_key_fail" => openrouter_key_fail(format),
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
        Format::Opencode => {
            opencode_text(&reply);
            opencode_step_finish();
        }
        Format::Pi => {
            pi_start();
            pi_text(&reply, true);
            pi_settle(false);
        }
        Format::Cursor => {
            cursor_init();
            cursor_say(&reply);
            cursor_result(false, &reply);
        }
        Format::Antigravity => {
            agy_init();
            agy_say(&reply);
            agy_result(false, &reply);
        }
        Format::Plain => {
            for line in reply.lines() {
                raw_line(line);
            }
        }
    }
    ExitCode::SUCCESS
}

fn use_cli(prompt: &str) -> ExitCode {
    claude_noise();
    init();
    let outcome = (|| {
        let task_id = prompt
            .lines()
            .find_map(|line| line.trim().strip_prefix("Task ID: "))
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .ok_or("the prompt names no task (`Task ID: <id>`)")?;
        let bin = std::env::var_os("ZEROHEAD_BIN").ok_or("ZEROHEAD_BIN is not set")?;
        let output = Command::new(bin)
            .args(["agent", "task", "comment", task_id])
            .arg("Commented through the zerohead CLI.")
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("could not run zerohead: {error}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        if output.status.success() {
            Ok(stdout)
        } else {
            Err(format!("zerohead agent failed: {stderr}"))
        }
    })();
    match outcome {
        Ok(text) => {
            result(false, &text);
            ExitCode::SUCCESS
        }
        Err(error) => {
            result(true, &error);
            ExitCode::FAILURE
        }
    }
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
        Format::Pi => pi_start(),
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Plain => {}
    }
    match try_complete_task(format, args, prompt) {
        Ok(()) => {
            match format {
                Format::Claude => result(false, "Task completed."),
                Format::Codex => {
                    agent_message("Task completed.");
                    turn_completed();
                }
                Format::Opencode => {
                    opencode_text("Task completed.");
                    opencode_step_finish();
                }
                Format::Pi => {
                    pi_text("Task completed.", true);
                    pi_settle(false);
                }
                Format::Cursor => cursor_result(false, "Task completed."),
                Format::Antigravity => agy_result(false, "Task completed."),
                Format::Plain => raw_line("Task completed."),
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            match format {
                Format::Claude => result(true, &error),
                Format::Codex => emit(json!({"type": "error", "message": error})),
                Format::Opencode => {
                    emit(json!({"type": "error", "error": {"message": error}}));
                }
                Format::Pi => {
                    pi_error_end(&error);
                    pi_settle(false);
                }
                Format::Cursor => cursor_result(true, &error),
                Format::Antigravity => agy_result(true, &error),
                Format::Plain => eprintln!("{error}"),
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
        Format::Opencode => Mcp::from_opencode_env()?,
        Format::Pi => Mcp::from_pi_args(args)?,
        Format::Cursor => Mcp::from_cursor(args)?,
        Format::Antigravity => Mcp::from_session()?,
        Format::Plain => Mcp::from_process_env()?,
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

fn introduce(format: Format, args: &[String], prompt: &str) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => {
            thread_started();
            turn_started();
        }
        Format::Pi => pi_start(),
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Plain => {}
    }
    match try_introduce(format, args, prompt) {
        Ok(()) => {
            match format {
                Format::Claude => result(false, "Instructions written and task completed."),
                Format::Codex => {
                    agent_message("Instructions written and task completed.");
                    turn_completed();
                }
                Format::Opencode => {
                    opencode_text("Instructions written and task completed.");
                    opencode_step_finish();
                }
                Format::Pi => {
                    pi_text("Instructions written and task completed.", true);
                    pi_settle(false);
                }
                Format::Cursor => cursor_result(false, "Instructions written and task completed."),
                Format::Antigravity => {
                    agy_result(false, "Instructions written and task completed.")
                }
                Format::Plain => raw_line("Instructions written and task completed."),
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            match format {
                Format::Claude => result(true, &error),
                Format::Codex => emit(json!({"type": "error", "message": error})),
                Format::Opencode => {
                    emit(json!({"type": "error", "error": {"message": error}}));
                }
                Format::Pi => {
                    pi_error_end(&error);
                    pi_settle(false);
                }
                Format::Cursor => cursor_result(true, &error),
                Format::Antigravity => agy_result(true, &error),
                Format::Plain => eprintln!("{error}"),
            }
            ExitCode::FAILURE
        }
    }
}

fn try_introduce(format: Format, args: &[String], prompt: &str) -> Result<(), String> {
    let task_id = task_id_from_prompt(prompt)?;
    let mcp = match format {
        Format::Claude => {
            Mcp::from_config(value_of(args, "--mcp-config").ok_or("no --mcp-config argument")?)?
        }
        Format::Codex => Mcp::from_codex_args(args)?,
        Format::Opencode => Mcp::from_opencode_env()?,
        Format::Pi => Mcp::from_pi_args(args)?,
        Format::Cursor => Mcp::from_cursor(args)?,
        Format::Antigravity => Mcp::from_session()?,
        Format::Plain => Mcp::from_process_env()?,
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
    speak(
        format,
        "I will read company memory, write my instructions, and mark this task done.",
    );
    mcp.tool(format, "memory_list", json!({}))?;
    let instructions = std::env::var("ZEROHEAD_FAKE_INSTRUCTIONS")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            "Read company memory first, write small tested changes, and report clearly on each task."
                .to_owned()
        });
    let mut set_args = json!({"instructions": instructions});
    if let Ok(title) = std::env::var("ZEROHEAD_FAKE_TITLE")
        && !title.trim().is_empty()
    {
        set_args["title"] = json!(title);
    }
    mcp.tool(format, "set_my_instructions", set_args)?;
    mcp.tool(
        format,
        "task_comment",
        json!({"task_id": task_id, "body": "Read company memory and wrote my instructions."}),
    )?;
    if !prompt.contains("ongoing 1-on-1 conversation") {
        mcp.tool(
            format,
            "task_set_status",
            json!({"task_id": task_id, "status": "done"}),
        )?;
    }
    Ok(())
}

fn write_memory(format: Format, args: &[String], prompt: &str) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => {
            thread_started();
            turn_started();
        }
        Format::Pi => pi_start(),
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Plain => {}
    }
    match try_write_memory(format, args, prompt) {
        Ok(()) => {
            match format {
                Format::Claude => result(false, "Memory updated and task completed."),
                Format::Codex => {
                    agent_message("Memory updated and task completed.");
                    turn_completed();
                }
                Format::Opencode => {
                    opencode_text("Memory updated and task completed.");
                    opencode_step_finish();
                }
                Format::Pi => {
                    pi_text("Memory updated and task completed.", true);
                    pi_settle(false);
                }
                Format::Cursor => cursor_result(false, "Memory updated and task completed."),
                Format::Antigravity => agy_result(false, "Memory updated and task completed."),
                Format::Plain => raw_line("Memory updated and task completed."),
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            match format {
                Format::Claude => result(true, &error),
                Format::Codex => emit(json!({"type": "error", "message": error})),
                Format::Opencode => {
                    emit(json!({"type": "error", "error": {"message": error}}));
                }
                Format::Pi => {
                    pi_error_end(&error);
                    pi_settle(false);
                }
                Format::Cursor => cursor_result(true, &error),
                Format::Antigravity => agy_result(true, &error),
                Format::Plain => eprintln!("{error}"),
            }
            ExitCode::FAILURE
        }
    }
}

fn try_write_memory(format: Format, args: &[String], prompt: &str) -> Result<(), String> {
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
        Format::Opencode => Mcp::from_opencode_env()?,
        Format::Pi => Mcp::from_pi_args(args)?,
        Format::Cursor => Mcp::from_cursor(args)?,
        Format::Antigravity => Mcp::from_session()?,
        Format::Plain => Mcp::from_process_env()?,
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
    speak(
        format,
        "I will search memory, record a note, comment on the task and mark it done.",
    );
    mcp.tool(format, "memory_search", json!({"query": "decision"}))?;
    mcp.tool(
        format,
        "memory_write",
        json!({
            "path": "knowledge/fake-agent-note.md",
            "content": "# Fake Agent Note\n\nRecorded during the task run.\n",
            "message": "Record note from fake agent",
        }),
    )?;
    mcp.tool(
        format,
        "task_comment",
        json!({"task_id": task_id, "body": "Saved memory note and completed the task."}),
    )?;
    mcp.tool(
        format,
        "task_set_status",
        json!({"task_id": task_id, "status": "done"}),
    )?;
    Ok(())
}

fn spend(format: Format) -> ExitCode {
    let cost = std::env::var("ZEROHEAD_FAKE_COST_USD").unwrap_or_else(|_| "1.00".into());
    let cost = if cost.trim().is_empty() {
        "1.00".to_owned()
    } else {
        cost
    };
    match format {
        Format::Claude => {
            claude_noise();
            init();
            say("Reporting spend.");
            // Decimal text, not a float: the runner converts this exact spelling to e7.
            raw_line(&format!(
                r#"{{"type":"result","subtype":"success","is_error":false,"result":"spent","total_cost_usd":{cost},"usage":{{"input_tokens":10,"output_tokens":5}}}}"#
            ));
        }
        Format::Codex => {
            thread_started();
            turn_started();
            agent_message("Reporting spend.");
            turn_completed();
        }
        Format::Cursor => {
            cursor_init();
            cursor_say("Reporting spend.");
            // Cursor's stream carries no price: tokens only, if that.
            emit(json!({
                "type": "result", "subtype": "success", "is_error": false, "result": "spent",
                "usage": {"inputTokens": 10, "outputTokens": 5}
            }));
        }
        Format::Opencode | Format::Pi | Format::Antigravity | Format::Plain => {}
    }
    ExitCode::SUCCESS
}

fn ask_approval(format: Format, args: &[String], prompt: &str) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => {
            thread_started();
            turn_started();
        }
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Pi | Format::Plain => {}
    }
    match try_ask_approval(format, args, prompt) {
        Ok(()) => {
            match format {
                Format::Claude => result(false, "Approval requested."),
                Format::Codex => {
                    agent_message("Approval requested.");
                    turn_completed();
                }
                Format::Cursor => cursor_result(false, "Approval requested."),
                Format::Antigravity => agy_result(false, "Approval requested."),
                Format::Opencode | Format::Pi | Format::Plain => {}
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            match format {
                Format::Claude => result(true, &error),
                Format::Codex => emit(json!({"type": "error", "message": error})),
                Format::Cursor => cursor_result(true, &error),
                Format::Antigravity => agy_result(true, &error),
                Format::Opencode | Format::Pi | Format::Plain => {}
            }
            ExitCode::FAILURE
        }
    }
}

fn try_ask_approval(format: Format, args: &[String], prompt: &str) -> Result<(), String> {
    let task_id = task_id_from_prompt(prompt)?;
    let title = std::env::var("ZEROHEAD_FAKE_APPROVAL_TITLE")
        .ok()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| "Approve this task".to_owned());
    let mcp = mcp_from(format, args)?;
    mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "zerohead-fake-agent", "version": env!("CARGO_PKG_VERSION")}
        }),
    )?;
    mcp.notify("notifications/initialized")?;
    speak(format, "I will ask the owner to approve this task.");
    mcp.tool(
        format,
        "approval_request",
        json!({
            "title": title,
            "details": std::env::var("ZEROHEAD_FAKE_APPROVAL_DETAILS")
                .ok()
                .filter(|details| !details.trim().is_empty())
                .unwrap_or_else(|| {
                    format!("The fake agent is asking the owner to approve task {task_id}.")
                }),
            "kind": "plan",
            "task_id": task_id,
        }),
    )?;
    Ok(())
}

fn hire(format: Format, args: &[String], prompt: &str) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => {
            thread_started();
            turn_started();
        }
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Pi | Format::Plain => {}
    }
    let outcome = if prompt.contains("a request you made") {
        Ok("The owner decided; nothing more to ask.".to_owned())
    } else {
        try_hire(format, args)
    };
    let (failed, text) = match &outcome {
        Ok(text) => (false, text.as_str()),
        Err(text) => (true, text.as_str()),
    };
    match format {
        Format::Claude => result(failed, text),
        Format::Codex if failed => emit(json!({"type": "error", "message": text})),
        Format::Codex => {
            agent_message(text);
            turn_completed();
        }
        Format::Cursor => cursor_result(failed, text),
        Format::Antigravity => agy_result(failed, text),
        Format::Opencode | Format::Pi | Format::Plain => {}
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn try_hire(format: Format, args: &[String]) -> Result<String, String> {
    let env = |name: &str, default: &str| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| default.to_owned())
    };
    let mcp = mcp_from(format, args)?;
    mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "zerohead-fake-agent", "version": env!("CARGO_PKG_VERSION")}
        }),
    )?;
    mcp.notify("notifications/initialized")?;
    speak(format, "I will ask the owner to hire a tester.");
    mcp.tool_text(
        format,
        "hire_agent",
        json!({
            "name": env("ZEROHEAD_FAKE_HIRE_NAME", "Bo"),
            "title": env("ZEROHEAD_FAKE_HIRE_TITLE", "Tester"),
            "adapter": env("ZEROHEAD_FAKE_HIRE_ADAPTER", "claude_code"),
            "instructions": "Test every change before it ships, and say what failed.",
            "reason": "Nobody tests our changes before they ship.",
        }),
    )
}

fn move_team(format: Format, args: &[String]) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => {
            thread_started();
            turn_started();
        }
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Pi | Format::Plain => {}
    }
    let outcome = try_move_team(format, args);
    let (failed, text) = match &outcome {
        Ok(text) => (false, text.as_str()),
        Err(text) => (true, text.as_str()),
    };
    match format {
        Format::Claude => result(failed, text),
        Format::Codex if failed => emit(json!({"type": "error", "message": text})),
        Format::Codex => {
            agent_message(text);
            turn_completed();
        }
        Format::Cursor => cursor_result(failed, text),
        Format::Antigravity => agy_result(failed, text),
        Format::Opencode | Format::Pi | Format::Plain => {}
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn try_move_team(format: Format, args: &[String]) -> Result<String, String> {
    let mcp = mcp_from(format, args)?;
    mcp.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "zerohead-fake-agent", "version": env!("CARGO_PKG_VERSION")}
        }),
    )?;
    mcp.notify("notifications/initialized")?;
    let mut arguments =
        json!({"agent_id": std::env::var("ZEROHEAD_FAKE_MOVE_AGENT").unwrap_or_default()});
    if let Ok(team) = std::env::var("ZEROHEAD_FAKE_MOVE_TEAM")
        && !team.trim().is_empty()
    {
        arguments["team_id"] = json!(team);
    }
    mcp.tool_text(format, "move_to_team", arguments)
}

/// What a connector call says when it waits for the owner. Matches zerohead's own wording.
const WAITING_FOR_APPROVAL: &str = "needs the owner's approval, so it has not been made";

fn use_connector(format: Format, args: &[String], prompt: &str) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => {
            thread_started();
            turn_started();
        }
        Format::Pi => pi_start(),
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Plain => {}
    }
    let said = match try_use_connector(format, args, prompt) {
        Ok(said) => said,
        Err(error) => {
            match format {
                Format::Claude => result(true, &error),
                Format::Codex => emit(json!({"type": "error", "message": error})),
                Format::Opencode => emit(json!({"type": "error", "error": {"message": error}})),
                Format::Pi => {
                    pi_error_end(&error);
                    pi_settle(false);
                }
                Format::Cursor => cursor_result(true, &error),
                Format::Antigravity => agy_result(true, &error),
                Format::Plain => eprintln!("{error}"),
            }
            return ExitCode::FAILURE;
        }
    };
    match format {
        Format::Claude => result(false, &said),
        Format::Codex => {
            agent_message(&said);
            turn_completed();
        }
        Format::Opencode => {
            opencode_text(&said);
            opencode_step_finish();
        }
        Format::Pi => {
            pi_text(&said, true);
            pi_settle(false);
        }
        Format::Cursor => cursor_result(false, &said),
        Format::Antigravity => agy_result(false, &said),
        Format::Plain => raw_line(&said),
    }
    ExitCode::SUCCESS
}

fn try_use_connector(format: Format, args: &[String], prompt: &str) -> Result<String, String> {
    let task_id = task_id_from_prompt(prompt)?;
    let mcp = match format {
        Format::Claude => {
            Mcp::from_config(value_of(args, "--mcp-config").ok_or("no --mcp-config argument")?)?
        }
        Format::Codex => Mcp::from_codex_args(args)?,
        Format::Opencode => Mcp::from_opencode_env()?,
        Format::Pi => Mcp::from_pi_args(args)?,
        Format::Cursor => Mcp::from_cursor(args)?,
        Format::Antigravity => Mcp::from_session()?,
        Format::Plain => Mcp::from_process_env()?,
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
    let listed = mcp.request("tools/list", json!({}))?;
    let names: Vec<&str> = listed["tools"]
        .as_array()
        .map(|tools| {
            tools
                .iter()
                .filter_map(|tool| tool["name"].as_str())
                .collect()
        })
        .unwrap_or_default();
    // An approved call is run by its approval's ID, as the prompt says: the arguments are the
    // server's, stored when the first run asked.
    if let Some(approval_id) = prompt
        .lines()
        .find_map(|line| line.trim().strip_prefix("Approval ID: "))
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        speak(format, "I will run the approved call.");
        let outcome = mcp.tool_text(format, "approval_run", json!({"approval_id": approval_id}));
        let body = match outcome {
            Ok(text) => format!("Connector result: {text}"),
            Err(text) => format!("Connector error: {text}"),
        };
        mcp.tool(
            format,
            "task_comment",
            json!({"task_id": task_id, "body": body}),
        )?;
        return Ok("Approved call finished.".into());
    }
    let wanted = std::env::var("ZEROHEAD_FAKE_CONNECTOR_TOOL").ok();
    let chosen = match &wanted {
        // A named tool is called whether or not it is listed: that is how a test makes an
        // agent guess a name.
        Some(name) => Some(name.as_str()),
        None => names.iter().copied().find(|name| name.starts_with("x_")),
    };
    let Some(tool) = chosen else {
        speak(format, "No connector tool is available to me.");
        mcp.tool(
            format,
            "task_comment",
            json!({"task_id": task_id, "body": "No connector tool is available to me."}),
        )?;
        return Ok("No connector tool is available.".into());
    };
    let arguments = match std::env::var("ZEROHEAD_FAKE_CONNECTOR_ARGS") {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|error| format!("bad ZEROHEAD_FAKE_CONNECTOR_ARGS: {error}"))?,
        Err(_) => json!({"text": "hello from the fake agent"}),
    };
    speak(format, &format!("I will call {tool}."));
    let outcome = mcp.tool_text(format, tool, arguments);
    let text = match &outcome {
        Ok(text) | Err(text) => text.clone(),
    };
    if outcome.is_ok() && text.contains(WAITING_FOR_APPROVAL) {
        return Ok("Waiting for the owner's approval.".into());
    }
    let body = match outcome {
        Ok(_) => format!("Connector result: {text}"),
        Err(_) => format!("Connector error: {text}"),
    };
    mcp.tool(
        format,
        "task_comment",
        json!({"task_id": task_id, "body": body}),
    )?;
    Ok("Connector call finished.".into())
}

fn task_id_from_prompt(prompt: &str) -> Result<&str, String> {
    prompt
        .lines()
        .find_map(|line| line.trim().strip_prefix("Task ID: "))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "the prompt names no task (`Task ID: <id>`)".into())
}

fn mcp_from(format: Format, args: &[String]) -> Result<Mcp, String> {
    match format {
        Format::Claude => {
            Mcp::from_config(value_of(args, "--mcp-config").ok_or("no --mcp-config argument")?)
        }
        Format::Codex => Mcp::from_codex_args(args),
        Format::Cursor => Mcp::from_cursor(args),
        Format::Antigravity => Mcp::from_session(),
        Format::Opencode | Format::Pi | Format::Plain => {
            Err("this scenario supports only the Claude, Codex and Cursor formats".into())
        }
    }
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
        Format::Pi => {
            pi_start();
            pi_error_end("zerohead-fake-agent: failing on purpose");
            pi_settle(false);
        }
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Plain => {}
    }
    eprintln!("zerohead-fake-agent: failing on purpose");
    ExitCode::FAILURE
}

fn busy_log() -> ExitCode {
    let lines = std::env::var("ZEROHEAD_FAKE_LINES")
        .ok()
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(2_500);
    let per_second = std::env::var("ZEROHEAD_FAKE_LINES_PER_SECOND")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|rate| *rate > 0);
    init();
    let started = std::time::Instant::now();
    for n in 0..lines {
        say(&format!("busy line {n}"));
        match per_second {
            // Line n+1 is due at (n+1)/rate seconds after the start: a steady rate, whatever
            // the clock's granularity.
            Some(rate) => {
                let due =
                    started + std::time::Duration::from_micros((n as u64 + 1) * 1_000_000 / rate);
                if let Some(wait) = due.checked_duration_since(std::time::Instant::now()) {
                    std::thread::sleep(wait);
                }
            }
            None if n % 10 == 9 => std::thread::sleep(std::time::Duration::from_millis(1)),
            None => {}
        }
    }
    result(false, "done");
    ExitCode::SUCCESS
}

fn hang(format: Format) -> ExitCode {
    match format {
        Format::Claude => {
            claude_noise();
            init();
        }
        Format::Codex => thread_started(),
        Format::Pi => pi_start(),
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Plain => {}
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
        Format::Pi => pi_start(),
        Format::Cursor => cursor_init(),
        Format::Antigravity => agy_init(),
        Format::Opencode | Format::Plain => {}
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

const EXTRA: &str = "ZEROHEAD_FAKE_EXTRA";
const REPORT: &str = "ZEROHEAD_FAKE_REPORT";

fn leak(format: Format, args: &[String], fail: bool) -> ExitCode {
    let token = discover_token(format, args);
    let extra = std::env::var(EXTRA).unwrap_or_default();
    let blob = format!("token={token} extra={extra}");
    eprintln!("stderr {blob}");
    match format {
        Format::Claude => {
            init();
            say(&blob);
            claude_tool(&blob);
            result(fail, &blob);
        }
        Format::Codex => {
            thread_started();
            turn_started();
            agent_message(&blob);
            codex_tool(&blob);
            if fail {
                emit(json!({"type": "error", "message": blob}));
            } else {
                turn_completed();
            }
        }
        Format::Opencode => {
            opencode_text(&blob);
            if fail {
                emit(json!({"type": "error", "error": {"message": blob}}));
            } else {
                opencode_step_finish();
            }
        }
        Format::Pi => {
            pi_start();
            pi_text(&blob, false);
            if fail {
                pi_error_end(&blob);
            }
            pi_settle(false);
        }
        Format::Cursor => {
            cursor_init();
            cursor_say(&blob);
            cursor_tool(&blob);
            cursor_result(fail, &blob);
        }
        Format::Antigravity => {
            agy_init();
            agy_say(&blob);
            agy_result(fail, &blob);
        }
        Format::Plain => {
            raw_line(&blob);
        }
    }
    if fail {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn openrouter_key(format: Format, args: &[String]) -> ExitCode {
    let key = std::env::var("OPENROUTER_API_KEY").unwrap_or_default();
    let found = |text: &str| !key.is_empty() && text.contains(&key);
    let cmdline = std::fs::read("/proc/self/cmdline")
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_else(|_| args.join(" "));
    let mut folders: Vec<std::path::PathBuf> = Vec::new();
    folders.extend(value_of(args, "--agent-dir").map(std::path::PathBuf::from));
    folders.extend(std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from));
    if let Some(home) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        for sub in [".pi", ".config/opencode", ".local/share/opencode"] {
            folders.push(home.join(sub));
        }
    }
    let in_files = folders.iter().any(|folder| folder_holds(folder, &key));
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    }
    let line = format!(
        "openrouter env={} args={} files={in_files} fingerprint={hash:016x}",
        !key.is_empty(),
        found(&cmdline)
    );
    eprintln!("stderr key {key}");
    let reply = format!("{line}\nkey {key}");
    match format {
        Format::Opencode => {
            opencode_text(&reply);
            opencode_step_finish();
        }
        Format::Pi => {
            pi_start();
            pi_text(&reply, true);
            pi_settle(false);
        }
        _ => raw_line(&reply),
    }
    ExitCode::SUCCESS
}

fn openrouter_key_fail(format: Format) -> ExitCode {
    let key = std::env::var("OPENROUTER_API_KEY").unwrap_or_default();
    let error = format!("401 from OpenRouter: key {key} was refused");
    eprintln!("{error}");
    match format {
        Format::Opencode => emit(json!({"type": "error", "error": {"message": error}})),
        Format::Pi => {
            pi_start();
            pi_error_end(&error);
            pi_settle(false);
        }
        _ => raw_line(&error),
    }
    ExitCode::FAILURE
}

/// Whether any file under `folder` holds `text`.
fn folder_holds(folder: &std::path::Path, text: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            folder_holds(&path, text)
        } else {
            std::fs::read(&path).is_ok_and(|bytes| {
                !text.is_empty() && String::from_utf8_lossy(&bytes).contains(text)
            })
        }
    })
}

fn leak_long_line_fail(format: Format, args: &[String]) -> ExitCode {
    let token = discover_token(format, args);
    // The runner keeps the last 4096 bytes of stderr: the token starts 8 bytes before that cut.
    let tail_after = (4096 + 8usize).saturating_sub(token.len());
    eprintln!("{}{token}{}", "q".repeat(500), "z".repeat(tail_after));
    ExitCode::FAILURE
}

fn flood() -> ExitCode {
    let chunk = vec![b'x'; 1024 * 1024];
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    for _ in 0..10 {
        let _ = stdout.write_all(&chunk);
        let _ = stderr.write_all(&chunk);
    }
    let _ = stdout.flush();
    let _ = stderr.flush();
    ExitCode::SUCCESS
}

/// Enough stderr to overflow the 4 KiB failure tail, then a non-zero exit and no result line.
fn flood_fail() -> ExitCode {
    let mut stderr = std::io::stderr();
    for index in 0..200 {
        let _ = writeln!(stderr, "head-{index}-{}", "h".repeat(40));
    }
    for index in 0..80 {
        let _ = writeln!(stderr, "tail-{index}-{}", "t".repeat(80));
    }
    let _ = stderr.flush();
    ExitCode::FAILURE
}

/// Two children that hold ports open. Their parent reaps them, so a kill that lands after
/// the child has exited is a race the runner must treat as success.
fn reap_leaves() -> ExitCode {
    let Ok(exe) = std::env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let mut children = Vec::new();
    for _ in 0..2 {
        let Ok(mut child) = Command::new(&exe)
            .env(SCENARIO, "hang_leaf")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return ExitCode::FAILURE;
        };
        let port = child.stdout.take().and_then(|stdout| {
            let mut line = String::new();
            BufReader::new(stdout).read_line(&mut line).ok()?;
            Some(line.trim().to_owned())
        });
        let Some(port) = port else {
            return ExitCode::FAILURE;
        };
        println!("leaf port {port}");
        children.push(child);
    }
    let _ = std::io::stdout().flush();
    loop {
        for child in &mut children {
            let _ = child.try_wait();
        }
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn partial(format: Format) -> ExitCode {
    let line = match format {
        Format::Claude => {
            r#"{"type":"result","subtype":"success","is_error":false,"result":"partial-ok","usage":{"input_tokens":1,"output_tokens":2}}"#
        }
        Format::Codex => {
            r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":2}}"#
        }
        Format::Opencode => {
            r#"{"type":"text","sessionID":"fake-session","part":{"text":"partial-ok"}}"#
        }
        Format::Pi => r#"{"type":"agent_settled","aborted":false}"#,
        Format::Cursor => {
            r#"{"type":"result","subtype":"success","is_error":false,"result":"partial-ok","session_id":"fake-session"}"#
        }
        Format::Antigravity => {
            r#"{"event":"result","result":{"conversation_id":"agy-fake-1","status":"SUCCESS","response":"partial-ok"}}"#
        }
        Format::Plain => "partial-ok",
    };
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(line.as_bytes());
    let _ = stdout.flush();
    ExitCode::SUCCESS
}

fn invalid_utf8(format: Format, prompt: &str) -> ExitCode {
    let mut stderr = std::io::stderr();
    let _ = stderr.write_all(b"pre\xffpost\n");
    let _ = stderr.flush();
    text_only(format, prompt)
}

fn claude_tool(summary: &str) {
    emit(json!({
        "type": "assistant",
        "message": {"content": [{
            "type": "tool_use",
            "id": "toolu_leak",
            "name": "mcp__zerohead__task_comment",
            "input": {"note": summary}
        }]}
    }));
    emit(json!({
        "type": "user",
        "message": {"content": [{
            "type": "tool_result",
            "tool_use_id": "toolu_leak",
            "is_error": false,
            "content": summary
        }]}
    }));
}

fn codex_tool(summary: &str) {
    emit(json!({
        "type": "item.started",
        "item": {
            "id": "item_tool",
            "type": "mcp_tool_call",
            "server": "zerohead",
            "tool": "task_comment",
            "arguments": {"note": summary},
            "status": "in_progress"
        }
    }));
    emit(json!({
        "type": "item.completed",
        "item": {
            "id": "item_tool",
            "type": "mcp_tool_call",
            "server": "zerohead",
            "tool": "task_comment",
            "arguments": {"note": summary},
            "result": summary,
            "status": "completed"
        }
    }));
}

fn discover_token(format: Format, args: &[String]) -> String {
    match format {
        Format::Codex | Format::Opencode | Format::Pi | Format::Cursor => {
            std::env::var("ZEROHEAD_MCP_TOKEN").unwrap_or_default()
        }
        Format::Antigravity => Mcp::from_session()
            .ok()
            .map(|mcp| mcp.token())
            .unwrap_or_default(),
        Format::Claude => {
            let Some(config) = value_of(args, "--mcp-config") else {
                return String::new();
            };
            Mcp::from_config(config)
                .ok()
                .map(|mcp| mcp.token())
                .unwrap_or_default()
        }
        Format::Plain => std::env::var("ZEROHEAD_MCP_TOKEN_FILE")
            .ok()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| text.trim().to_owned())
            .unwrap_or_default(),
    }
}

/// Writes what a test can check without ever copying the token into the file.
fn write_report(args: &[String], format: Format) {
    let Ok(path) = std::env::var(REPORT) else {
        return;
    };
    let token = discover_token(format, args);
    let argv_has_token = !token.is_empty() && args.iter().any(|arg| arg.contains(&token));
    let (mcp_path, dir) = match format {
        Format::Plain => {
            let p = std::env::var("ZEROHEAD_MCP_TOKEN_FILE")
                .ok()
                .map(std::path::PathBuf::from);
            let d = p
                .as_ref()
                .and_then(|path| path.parent().map(std::path::Path::to_path_buf));
            (p, d)
        }
        Format::Opencode => {
            let d = std::env::var("XDG_CONFIG_HOME")
                .ok()
                .map(std::path::PathBuf::from);
            let p = d
                .as_ref()
                .map(|root| root.join("opencode").join("opencode.json"));
            (p, d)
        }
        Format::Pi => {
            let d = value_of(args, "--agent-dir").map(std::path::PathBuf::from);
            let p = d.as_ref().map(|root| root.join("mcp.json"));
            (p, d)
        }
        Format::Cursor => {
            let d = cursor_dir();
            let p = d.as_ref().map(|root| root.join("mcp.json"));
            (p, d)
        }
        _ => {
            let p = value_of(args, "--mcp-config")
                .filter(|value| !value.trim_start().starts_with('{'))
                .map(std::path::PathBuf::from);
            let d = p
                .as_ref()
                .and_then(|path| path.parent().map(std::path::Path::to_path_buf));
            (p, d)
        }
    };
    let token_in_file = mcp_path.as_ref().is_some_and(|path| {
        std::fs::read_to_string(path)
            .ok()
            .is_some_and(|text| !token.is_empty() && text.contains(&token))
    });
    let dir_entries: Option<Vec<String>> = dir.as_deref().and_then(|dir| {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|entry| Some(entry.ok()?.file_name().to_string_lossy().into_owned()))
            .collect();
        names.sort();
        Some(names)
    });
    // The zerohead CLI's session file and program (`ZEROHEAD_AGENT_SESSION`, `ZEROHEAD_BIN`).
    let session = std::env::var_os("ZEROHEAD_AGENT_SESSION").map(std::path::PathBuf::from);
    let session_has_token = session.as_ref().is_some_and(|path| {
        std::fs::read_to_string(path)
            .ok()
            .is_some_and(|text| !token.is_empty() && text.contains(&token))
    });
    let mut env_with_token: Vec<String> = std::env::vars_os()
        .filter(|(_, value)| !token.is_empty() && value.to_string_lossy().contains(&token))
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect();
    env_with_token.sort();
    let body = json!({
        "session_path": session,
        "session_mode": session.as_deref().and_then(file_mode),
        "session_dir_mode": session.as_deref().and_then(std::path::Path::parent).and_then(file_mode),
        "session_has_token": session_has_token,
        "bin": std::env::var("ZEROHEAD_BIN").ok(),
        "env_with_token": env_with_token,
        "argv_has_token": argv_has_token,
        "dir_entries": dir_entries,
        "mcp_config_path": mcp_path,
        "dir": dir,
        "mode": mcp_path.as_deref().and_then(file_mode),
        "dir_mode": dir.as_deref().and_then(file_mode),
        "token_in_file": token_in_file,
        "token_in_env": !token.is_empty() && std::env::var("ZEROHEAD_MCP_TOKEN").ok().as_deref() == Some(token.as_str()),
        "args": args,
        "approve_mcps_flag": args.iter().any(|arg| arg == "--approve-mcps"),
        "cwd": std::env::current_dir().ok(),
        "cursor_api_key": std::env::var("CURSOR_API_KEY").ok(),
        "run_id": std::env::var("ZEROHEAD_RUN_ID").ok(),
        "agent_id": std::env::var("ZEROHEAD_AGENT_ID").ok(),
        "task_id": std::env::var("ZEROHEAD_TASK_ID").ok(),
        "mcp_url": std::env::var("ZEROHEAD_MCP_URL").ok(),
        "http_proxy": std::env::var("HTTP_PROXY").ok(),
        "no_proxy": std::env::var("NO_PROXY").ok(),
        "no_proxy_lower": std::env::var("no_proxy").ok(),
    });
    let _ = std::fs::write(path, body.to_string());
}

fn file_mode(path: &std::path::Path) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .ok()
            .map(|meta| meta.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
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
        Format::Opencode => opencode_text(text),
        Format::Pi => pi_text(text, false),
        Format::Cursor => cursor_say(text),
        Format::Antigravity => agy_say(text),
        Format::Plain => raw_line(text),
    }
}

fn agy_init() {
    emit(json!({"event": "init", "conversation_id": "agy-fake-1"}));
}

fn agy_say(text: &str) {
    emit(json!({
        "event": "step_update",
        "step_update": {
            "step_index": 1,
            "step_type": "agent_response",
            "status": "ACTIVE",
            "text_delta": text
        }
    }));
}

fn agy_result(is_error: bool, text: &str) {
    emit(json!({
        "event": "result",
        "result": {
            "conversation_id": "agy-fake-1",
            "status": if is_error { "ERROR" } else { "SUCCESS" },
            "response": text,
            "usage": {"input_tokens": 10, "output_tokens": 5}
        }
    }));
}

fn pi_start() {
    emit(json!({
        "type": "session",
        "version": 3,
        "id": "fake-session",
        "timestamp": "2026-11-29T00:00:00.000Z",
        "cwd": "."
    }));
    emit(json!({"type": "agent_start"}));
    emit(json!({"type": "turn_start"}));
}

fn pi_text(text: &str, with_usage: bool) {
    emit(json!({
        "type": "message_start",
        "message": {"role": "assistant", "content": [], "stopReason": "pending"}
    }));
    if with_usage {
        emit(json!({
            "type": "message_update",
            "usage": {
                "input": 10,
                "output": 5,
                "cacheRead": 0,
                "cacheWrite": 0,
                "totalTokens": 15,
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0.0123}
            },
            "assistantMessageEvent": {
                "type": "text_delta",
                "contentIndex": 0,
                "delta": text
            }
        }));
    } else {
        emit(json!({
            "type": "message_update",
            "assistantMessageEvent": {
                "type": "text_delta",
                "contentIndex": 0,
                "delta": text
            }
        }));
    }
    // Pi repeats the usage on every update and on `message_end`; only the end is counted.
    let mut end = json!({
        "role": "assistant",
        "content": [{"type": "text", "text": text}],
        "stopReason": "stop"
    });
    if with_usage {
        end["usage"] = json!({
            "input": 10,
            "output": 5,
            "cacheRead": 0,
            "cacheWrite": 0,
            "totalTokens": 15,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0.0123}
        });
    }
    emit(json!({"type": "message_end", "message": end}));
    emit(json!({
        "type": "turn_end",
        "message": {"role": "assistant", "stopReason": "stop"},
        "toolResults": []
    }));
}

fn pi_error_end(error: &str) {
    emit(json!({
        "type": "message_end",
        "message": {
            "role": "assistant",
            "content": [],
            "stopReason": "error",
            "errorMessage": error
        }
    }));
    emit(json!({
        "type": "turn_end",
        "message": {"role": "assistant", "stopReason": "error", "errorMessage": error},
        "toolResults": []
    }));
}

fn pi_settle(aborted: bool) {
    emit(json!({"type": "agent_end", "messages": [], "willRetry": false}));
    emit(json!({"type": "agent_settled", "aborted": aborted}));
}

fn pi_zero_exit_error() -> ExitCode {
    pi_start();
    pi_error_end("pi reported an error despite exit 0");
    pi_settle(false);
    ExitCode::SUCCESS
}

fn pi_zero_exit_aborted() -> ExitCode {
    pi_start();
    pi_settle(true);
    ExitCode::SUCCESS
}

fn opencode_text(text: &str) {
    emit(json!({
        "type": "text",
        "sessionID": "fake-session",
        "part": {"text": text}
    }));
}

fn opencode_step_finish() {
    emit(json!({
        "type": "step_finish",
        "sessionID": "fake-session",
        "part": {
            "cost": 0.0123,
            "tokens": {"input": 10, "output": 5}
        }
    }));
}

fn opencode_unknown() -> ExitCode {
    emit(json!({"type": "future_v2_event", "payload": {"count": 3}}));
    raw_line("not-json malformed {line");
    opencode_text("Recognized line.");
    ExitCode::SUCCESS
}

fn opencode_zero_exit_error() -> ExitCode {
    opencode_text("Started.");
    emit(
        json!({"type": "error", "error": {"message": "opencode reported an error despite exit 0"}}),
    );
    ExitCode::SUCCESS
}

fn pi_no_key(exit: ExitCode) -> ExitCode {
    let extra = std::env::var("ZEROHEAD_FAKE_EXTRA").unwrap_or_default();
    eprintln!("No API key found for provider \"openai\". Set OPENAI_API_KEY. {extra}");
    exit
}

/// A successful run whose last line reports no usage at all.
fn no_usage(format: Format, prompt: &str) -> ExitCode {
    match format {
        Format::Claude => {
            init();
            say("Done without a usage report.");
            raw_line(
                r#"{"type":"result","subtype":"success","is_error":false,"result":"Done without a usage report."}"#,
            );
        }
        Format::Codex => {
            thread_started();
            turn_started();
            agent_message("Done without a usage report.");
            raw_line(r#"{"type":"turn.completed"}"#);
        }
        _ => return text_only(format, prompt),
    }
    ExitCode::SUCCESS
}

/// Cursor's `mcp ...` commands: only `mcp enable <name>` is known.
fn mcp_command(args: &[String]) -> ExitCode {
    let name = args.get(2).cloned().unwrap_or_default();
    let cwd = std::env::current_dir().unwrap_or_default();
    if let Ok(path) = std::env::var("ZEROHEAD_FAKE_ENABLE_LOG") {
        let line = json!({
            "args": args,
            "cwd": cwd,
            "token_env_set": std::env::var("ZEROHEAD_MCP_TOKEN").is_ok(),
            "url_env_set": std::env::var("ZEROHEAD_MCP_URL").is_ok(),
        });
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = writeln!(file, "{line}");
        }
    }
    if args.get(1).map(String::as_str) != Some("enable") || name.is_empty() {
        eprintln!("unknown mcp command");
        return ExitCode::from(2);
    }
    match std::env::var("ZEROHEAD_FAKE_ENABLE_FAIL").as_deref() {
        Ok("1") => {
            eprintln!("Error: could not record the approval of {name}");
            return ExitCode::FAILURE;
        }
        Ok("hang") => {
            // Start a process of its own that holds a port, tell the log, and never end.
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
                Some(line.trim().to_owned())
            });
            if let (Ok(path), Some(port)) = (std::env::var("ZEROHEAD_FAKE_ENABLE_LOG"), port)
                && let Ok(mut file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
            {
                let _ = writeln!(file, "{}", json!({"leaf_port": port}));
            }
            sleep_forever()
        }
        Ok("leak") => {
            let token = std::env::var("ZEROHEAD_MCP_TOKEN").unwrap_or_default();
            eprintln!("Error: could not record the approval of {name} (token {token})");
            return ExitCode::FAILURE;
        }
        _ => {}
    }
    let Some(dir) = cursor_dir().map(|dir| dir.join("projects")) else {
        eprintln!("no home folder");
        return ExitCode::FAILURE;
    };
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("fake-approvals.json");
    let mut approved: Vec<Value> = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    approved.push(json!({"server": name, "cwd": cwd}));
    let _ = std::fs::write(&file, Value::Array(approved).to_string());
    ExitCode::SUCCESS
}

fn cursor_not_signed_in() -> ExitCode {
    eprintln!("Authentication required. Please run 'agent login' first, or set CURSOR_API_KEY.");
    ExitCode::FAILURE
}

fn cursor_unknown() -> ExitCode {
    cursor_init();
    emit(json!({"type": "future_v9_event", "payload": {"count": 3}}));
    raw_line("not-json malformed {line");
    cursor_say("Recognized line.");
    cursor_result(false, "Recognized line.");
    ExitCode::SUCCESS
}

fn cursor_zero_exit_error() -> ExitCode {
    cursor_init();
    cursor_say("Started.");
    cursor_result(true, "cursor reported an error despite exit 0");
    ExitCode::SUCCESS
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

fn cursor_init() {
    emit(json!({
        "type": "system", "subtype": "init", "apiKeySource": "env", "cwd": ".",
        "session_id": "fake-session", "model": "Fake", "permissionMode": "default"
    }));
}

fn cursor_say(text: &str) {
    emit(json!({
        "type": "assistant",
        "message": {"role": "assistant", "content": [{"type": "text", "text": text}]},
        "session_id": "fake-session"
    }));
}

fn cursor_result(is_error: bool, text: &str) {
    emit(json!({
        "type": "result",
        "subtype": if is_error { "error" } else { "success" },
        "is_error": is_error,
        "duration_ms": 1,
        "duration_api_ms": 1,
        "result": text,
        "session_id": "fake-session"
    }));
}

/// A tool call whose text holds `summary`, as Cursor shows a shell tool.
fn cursor_tool(summary: &str) {
    let call = json!({"args": {"command": summary}});
    emit(json!({
        "type": "tool_call", "subtype": "started", "call_id": "call_leak",
        "tool_call": {"shellToolCall": call}, "session_id": "fake-session"
    }));
    emit(json!({
        "type": "tool_call", "subtype": "completed", "call_id": "call_leak",
        "tool_call": {"shellToolCall": {
            "args": {"command": summary},
            "result": {"success": {"stdout": summary}}
        }},
        "session_id": "fake-session"
    }));
}

/// The folder the Cursor CLI reads its settings from: `<home>/.cursor`.
fn cursor_dir() -> Option<std::path::PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name).map(|home| std::path::PathBuf::from(home).join(".cursor"))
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
    fn token(&self) -> String {
        self.authorization
            .strip_prefix("Bearer ")
            .unwrap_or(&self.authorization)
            .to_owned()
    }

    /// Reads the zerohead server out of the `--mcp-config` JSON, or out of a file when the
    /// argument is a path.
    fn from_config(config: &str) -> Result<Self, String> {
        let text = if config.trim_start().starts_with('{') {
            config.to_owned()
        } else {
            std::fs::read_to_string(config).map_err(|error| format!("bad --mcp-config: {error}"))?
        };
        let config: Value =
            serde_json::from_str(&text).map_err(|error| format!("bad --mcp-config: {error}"))?;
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

    /// Reads the URL and token from `ZEROHEAD_AGENT_SESSION`.
    fn from_session() -> Result<Self, String> {
        let path = std::env::var("ZEROHEAD_AGENT_SESSION")
            .map_err(|_| "ZEROHEAD_AGENT_SESSION is not set".to_owned())?;
        let text =
            std::fs::read_to_string(&path).map_err(|error| format!("bad session file: {error}"))?;
        let val: Value =
            serde_json::from_str(&text).map_err(|error| format!("bad session file: {error}"))?;
        let url = val["url"]
            .as_str()
            .ok_or("session file has no url")?
            .to_owned();
        let token = val["token"].as_str().ok_or("session file has no token")?;
        Ok(Self {
            url,
            authorization: format!("Bearer {token}"),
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

    /// Reads the OpenCode v2 config from `$XDG_CONFIG_HOME/opencode/opencode.json` and expands
    /// `{env:VAR}` in the Authorization header.
    fn from_opencode_env() -> Result<Self, String> {
        let root = std::env::var("XDG_CONFIG_HOME").map_err(|_| "XDG_CONFIG_HOME is not set")?;
        let path = std::path::PathBuf::from(root)
            .join("opencode")
            .join("opencode.json");
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("bad opencode.json: {error}"))?;
        let config: Value =
            serde_json::from_str(&text).map_err(|error| format!("bad opencode.json: {error}"))?;
        let server = &config["mcp"]["servers"]["zerohead"];
        let url = server["url"]
            .as_str()
            .ok_or("opencode.json has no mcp.servers.zerohead.url")?
            .to_owned();
        let raw_auth = server["headers"]["Authorization"]
            .as_str()
            .ok_or("opencode.json has no Authorization header")?;
        let authorization = expand_opencode_env(raw_auth)?;
        Ok(Self { url, authorization })
    }

    /// Reads the Pi MCP config from `<--agent-dir>/mcp.json` and expands `${VAR}` in the
    /// Authorization header.
    fn from_pi_args(args: &[String]) -> Result<Self, String> {
        let dir = value_of(args, "--agent-dir").ok_or("no --agent-dir argument")?;
        let path = std::path::PathBuf::from(dir).join("mcp.json");
        let text =
            std::fs::read_to_string(&path).map_err(|error| format!("bad pi mcp.json: {error}"))?;
        let config: Value =
            serde_json::from_str(&text).map_err(|error| format!("bad pi mcp.json: {error}"))?;
        let server = &config["mcpServers"]["zerohead"];
        let url = server["url"]
            .as_str()
            .ok_or("pi mcp.json has no mcpServers.zerohead.url")?
            .to_owned();
        let raw_auth = server["headers"]["Authorization"]
            .as_str()
            .ok_or("pi mcp.json has no Authorization header")?;
        let authorization = expand_pi_env(raw_auth)?;
        Ok(Self { url, authorization })
    }

    /// Reads the `zerohead` server the way Cursor's CLI does: from `<home>/.cursor/mcp.json`,
    /// with `${env:NAME}` expanded, and only when `mcp enable zerohead` approved it for this
    /// working folder. `--approve-mcps` would approve everything; the adapter never passes it.
    fn from_cursor(args: &[String]) -> Result<Self, String> {
        let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
        let approvals = cursor_dir()
            .map(|dir| dir.join("projects").join("fake-approvals.json"))
            .and_then(|file| std::fs::read_to_string(file).ok())
            .and_then(|text| serde_json::from_str::<Vec<Value>>(&text).ok())
            .unwrap_or_default();
        let approved = args.iter().any(|arg| arg == "--approve-mcps")
            || approvals
                .iter()
                .any(|entry| entry["server"] == "zerohead" && entry["cwd"] == json!(cwd));
        if !approved {
            return Err("the MCP server `zerohead` is not approved (`mcp enable zerohead` was not run here)".into());
        }
        let path = cursor_dir().ok_or("no home folder")?.join("mcp.json");
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("bad cursor mcp.json: {error}"))?;
        let config: Value =
            serde_json::from_str(&text).map_err(|error| format!("bad cursor mcp.json: {error}"))?;
        let server = &config["mcpServers"]["zerohead"];
        let url = expand_cursor_env(
            server["url"]
                .as_str()
                .ok_or("cursor mcp.json has no mcpServers.zerohead.url")?,
        )?;
        let authorization = expand_cursor_env(
            server["headers"]["Authorization"]
                .as_str()
                .ok_or("cursor mcp.json has no Authorization header")?,
        )?;
        Ok(Self { url, authorization })
    }

    /// Reads the URL and private token file path from the `process` adapter's environment.
    fn from_process_env() -> Result<Self, String> {
        let url = std::env::var("ZEROHEAD_MCP_URL").map_err(|_| "ZEROHEAD_MCP_URL is not set")?;
        let path = std::env::var("ZEROHEAD_MCP_TOKEN_FILE")
            .map_err(|_| "ZEROHEAD_MCP_TOKEN_FILE is not set")?;
        let token = std::fs::read_to_string(&path)
            .map_err(|error| format!("bad ZEROHEAD_MCP_TOKEN_FILE: {error}"))?;
        Ok(Self {
            url,
            authorization: format!("Bearer {}", token.trim()),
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
        self.tool_text(format, name, arguments)
            .map(drop)
            .map_err(|error| format!("{name} failed: {error}"))
    }

    /// Like [`Mcp::tool`], and returns the tool's text: `Ok` for a result, `Err` for a tool
    /// error (or a failed request).
    fn tool_text(&self, format: Format, name: &str, arguments: Value) -> Result<String, String> {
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
            Format::Opencode => {
                emit(json!({
                    "type": "tool_use",
                    "sessionID": "fake-session",
                    "part": {
                        "callID": format!("call_{name}"),
                        "tool": format!("mcp__zerohead__{name}"),
                        "state": {
                            "status": if is_error { "error" } else { "completed" },
                            "input": arguments,
                            "output": text,
                        }
                    }
                }));
            }
            Format::Pi => {
                let id = format!("call_{name}");
                emit(json!({
                    "type": "tool_execution_start",
                    "toolCallId": id,
                    "toolName": format!("mcp__zerohead__{name}"),
                    "args": arguments
                }));
                emit(json!({
                    "type": "tool_execution_end",
                    "toolCallId": id,
                    "toolName": format!("mcp__zerohead__{name}"),
                    "result": {"content": [{"type": "text", "text": text}], "details": {}},
                    "isError": is_error
                }));
            }
            Format::Cursor => {
                let id = format!("call_{name}");
                let call = json!({
                    "args": {
                        "name": format!("zerohead-{name}"),
                        "args": arguments,
                        "toolCallId": id,
                        "providerIdentifier": "zerohead",
                        "toolName": name
                    }
                });
                emit(json!({
                    "type": "tool_call", "subtype": "started", "call_id": id,
                    "tool_call": {"mcpToolCall": call}, "session_id": "fake-session"
                }));
                let mut done = call;
                done["result"] = if is_error {
                    json!({"error": {"message": text}})
                } else {
                    json!({"success": {"content": [{"text": {"text": text}}], "isError": false}})
                };
                emit(json!({
                    "type": "tool_call", "subtype": "completed", "call_id": id,
                    "tool_call": {"mcpToolCall": done}, "session_id": "fake-session"
                }));
            }
            Format::Antigravity => {
                emit(json!({
                    "event": "step_update",
                    "step_update": {
                        "step_index": 1,
                        "step_type": "tool",
                        "status": if is_error { "ERROR" } else { "DONE" },
                        "tool_info": {
                            "name": format!("mcp__zerohead__{name}"),
                            "parameters": arguments,
                            "output": if is_error { Value::Null } else { Value::String(text.clone()) },
                            "error": if is_error { Value::String(text.clone()) } else { Value::Null },
                        }
                    }
                }));
            }
            Format::Plain => {
                raw_line(&format!("tool {name}: {text}"));
            }
        }
        outcome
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

/// Expands `{env:NAME}` placeholders in OpenCode config strings.
fn expand_opencode_env(input: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find("{env:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 5..];
        let Some(end) = after.find('}') else {
            return Err("unterminated {env:...} placeholder".to_owned());
        };
        let var = &after[..end];
        let value = std::env::var(var).map_err(|_| format!("{var} is not set"))?;
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Expands `${NAME}` placeholders in Pi `mcp.json` header values.
fn expand_pi_env(input: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            return Err("unterminated ${...} placeholder".to_owned());
        };
        let var = &after[..end];
        let value = std::env::var(var).map_err(|_| format!("{var} is not set"))?;
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Expands `${env:NAME}` placeholders in Cursor `mcp.json` strings.
fn expand_cursor_env(input: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = input;
    while let Some(start) = rest.find("${env:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        let Some(end) = after.find('}') else {
            return Err("unterminated ${env:...} placeholder".to_owned());
        };
        let var = &after[..end];
        let value = std::env::var(var).map_err(|_| format!("{var} is not set"))?;
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}
