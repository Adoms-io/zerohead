//! `zerohead agent …`: the zerohead CLI inside an agent's run (`plan/05` §5).
//!
//! It reads the run's session file (`ZEROHEAD_AGENT_SESSION`, written by the runner) and calls
//! the server's tool endpoint (`/mcp`) with the run's token, by JSON-RPC `tools/list` and
//! `tools/call`, exactly as the agent's own MCP client does. It never calls `/ws` or opens a
//! database, so it can do what the run's tools allow and nothing more, and every rule stays in
//! the server. The token is never printed.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::Subcommand;
use serde_json::{Value, json};

const SESSION_VAR: &str = "ZEROHEAD_AGENT_SESSION";

/// As long as a tool may take: a connector call reaches an outside service.
const TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[derive(Subcommand)]
pub(crate) enum AgentAction {
    /// List the tools this run may use, with what each does.
    Tools,
    /// Call any tool by name with JSON arguments (`--json`, `--json-file`, or `-` for stdin).
    Call {
        tool: String,
        /// The arguments as JSON text.
        #[arg(long, conflicts_with_all = ["json_file", "stdin"])]
        json: Option<String>,
        /// A file holding the arguments as JSON (`-` reads stdin).
        #[arg(long, value_name = "PATH", conflicts_with = "stdin")]
        json_file: Option<PathBuf>,
        /// `-`: read the arguments from stdin.
        #[arg(value_name = "-")]
        stdin: Option<String>,
    },
    /// List the tasks assigned to you (`task_list_mine`).
    Tasks {
        /// Only tasks with this status.
        #[arg(long)]
        status: Option<String>,
    },
    /// Read, comment on, move or create tasks.
    Task {
        #[command(subcommand)]
        action: TaskAction,
    },
    /// Search, list, read and write memory pages.
    Memory {
        #[command(subcommand)]
        action: MemoryAction,
    },
    /// Ask the owner for approval, or run a call the owner approved.
    Approval {
        #[command(subcommand)]
        action: ApprovalAction,
    },
    /// Write your own instructions (only during your introduction task).
    Instructions {
        #[command(subcommand)]
        action: InstructionsAction,
    },
}

#[derive(Subcommand)]
pub(crate) enum TaskAction {
    /// Read a task with its comments and blockers (`task_get`).
    Show { task_id: String },
    /// Comment on a task (`task_comment`).
    Comment { task_id: String, text: String },
    /// Change a task's status (`task_set_status`).
    Status { task_id: String, status: String },
    /// Create a task (`task_create`).
    Create {
        #[arg(long)]
        title: String,
        #[arg(long)]
        description: Option<String>,
        /// The agent to assign it to: yourself (the default) or one who reports to you.
        #[arg(long)]
        assignee: Option<String>,
        /// The task this one belongs under.
        #[arg(long)]
        parent: Option<String>,
        #[arg(long)]
        priority: Option<String>,
    },
}

#[derive(Subcommand)]
pub(crate) enum MemoryAction {
    /// Search memory pages (`memory_search`).
    Search {
        query: String,
        #[arg(long)]
        limit: Option<u32>,
    },
    /// List memory pages, optionally in one folder (`memory_list`).
    List { folder: Option<String> },
    /// Read a memory page (`memory_read`).
    Read { path: String },
    /// Create or update a memory page from a file, or `-` for stdin (`memory_write`).
    Write {
        path: String,
        #[arg(long, value_name = "PATH")]
        file: PathBuf,
        /// What changed, for the page's history.
        #[arg(long, default_value = "Written with the zerohead CLI")]
        message: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ApprovalAction {
    /// Ask the owner to approve something, then stop and wait (`approval_request`).
    Request {
        #[arg(long)]
        title: String,
        #[arg(long)]
        details: String,
        #[arg(long)]
        kind: Option<String>,
        /// The task it is for; your own, or none.
        #[arg(long)]
        task: Option<String>,
    },
    /// Run a call the owner approved, once (`approval_run`).
    Run { approval_id: String },
}

#[derive(Subcommand)]
pub(crate) enum InstructionsAction {
    /// Set your instructions from a file, or `-` for stdin (`set_my_instructions`).
    Set {
        #[arg(long, value_name = "PATH")]
        file: PathBuf,
        /// A new title too.
        #[arg(long)]
        title: Option<String>,
    },
}

/// Runs one command and returns the process's exit code: 0 when it worked, 1 with the reason on
/// stderr otherwise (the tool's own words when it refused).
pub(crate) fn run(action: AgentAction) -> i32 {
    match outcome(action) {
        Ok(text) => {
            if !text.is_empty() {
                println!("{text}");
            }
            0
        }
        Err(words) => {
            eprintln!("{words}");
            1
        }
    }
}

fn outcome(action: AgentAction) -> Result<String, String> {
    let session = Session::from_env()?;
    let (tool, arguments) = match action {
        AgentAction::Tools => return session.tools(),
        AgentAction::Call {
            tool,
            json,
            json_file,
            stdin,
        } => {
            let text = match (json, json_file, stdin) {
                (Some(text), _, _) => text,
                (None, Some(path), _) => read_input(&path)?,
                (None, None, Some(dash)) if dash == "-" => read_input(Path::new("-"))?,
                (None, None, Some(other)) => {
                    return Err(format!(
                        "`{other}` is not an option here: pass the arguments with --json, \
                         --json-file, or - for stdin"
                    ));
                }
                (None, None, None) => "{}".to_owned(),
            };
            let arguments: Value = serde_json::from_str(&text)
                .map_err(|error| format!("The arguments are not JSON: {error}"))?;
            if !arguments.is_object() {
                return Err("The arguments must be a JSON object.".to_owned());
            }
            (tool, arguments)
        }
        AgentAction::Tasks { status } => ("task_list_mine".into(), object([("status", status)])),
        AgentAction::Task { action } => match action {
            TaskAction::Show { task_id } => ("task_get".into(), json!({"task_id": task_id})),
            TaskAction::Comment { task_id, text } => (
                "task_comment".into(),
                json!({"task_id": task_id, "body": text}),
            ),
            TaskAction::Status { task_id, status } => (
                "task_set_status".into(),
                json!({"task_id": task_id, "status": status}),
            ),
            TaskAction::Create {
                title,
                description,
                assignee,
                parent,
                priority,
            } => (
                "task_create".into(),
                object([
                    ("title", Some(title)),
                    ("description", description),
                    ("assignee_agent_id", assignee),
                    ("parent_task_id", parent),
                    ("priority", priority),
                ]),
            ),
        },
        AgentAction::Memory { action } => match action {
            MemoryAction::Search { query, limit } => {
                let mut arguments = json!({"query": query});
                if let Some(limit) = limit {
                    arguments["limit"] = json!(limit);
                }
                ("memory_search".into(), arguments)
            }
            MemoryAction::List { folder } => ("memory_list".into(), object([("folder", folder)])),
            MemoryAction::Read { path } => ("memory_read".into(), json!({"path": path})),
            MemoryAction::Write {
                path,
                file,
                message,
            } => (
                "memory_write".into(),
                json!({"path": path, "content": read_input(&file)?, "message": message}),
            ),
        },
        AgentAction::Approval { action } => match action {
            ApprovalAction::Request {
                title,
                details,
                kind,
                task,
            } => (
                "approval_request".into(),
                object([
                    ("title", Some(title)),
                    ("details", Some(details)),
                    ("kind", kind),
                    ("task_id", task),
                ]),
            ),
            ApprovalAction::Run { approval_id } => {
                ("approval_run".into(), json!({"approval_id": approval_id}))
            }
        },
        AgentAction::Instructions {
            action: InstructionsAction::Set { file, title },
        } => (
            "set_my_instructions".into(),
            object([("instructions", Some(read_input(&file)?)), ("title", title)]),
        ),
    };
    session.call(&tool, arguments)
}

/// A JSON object of the fields that are given.
fn object<const N: usize>(fields: [(&str, Option<String>); N]) -> Value {
    Value::Object(
        fields
            .into_iter()
            .filter_map(|(name, value)| Some((name.to_owned(), Value::String(value?))))
            .collect(),
    )
}

/// A file's text, or stdin's for `-`.
fn read_input(path: &Path) -> Result<String, String> {
    if path == Path::new("-") {
        let mut text = String::new();
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|error| format!("Could not read stdin: {error}"))?;
        return Ok(text);
    }
    std::fs::read_to_string(path)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))
}

/// The run's tool endpoint and token.
struct Session {
    url: String,
    authorization: String,
}

impl Session {
    fn from_env() -> Result<Self, String> {
        let Some(path) = std::env::var_os(SESSION_VAR) else {
            return Err(
                "zerohead agent works only inside a zerohead run: ZEROHEAD_AGENT_SESSION is not \
                 set."
                    .to_owned(),
            );
        };
        let path = PathBuf::from(path);
        let text = std::fs::read_to_string(&path).map_err(|error| {
            format!(
                "Could not read the run's session file {} ({error}). It is removed when the run \
                 ends.",
                path.display()
            )
        })?;
        let session: Value = serde_json::from_str(&text)
            .map_err(|_| "The run's session file is not one zerohead wrote.".to_owned())?;
        match (session["url"].as_str(), session["token"].as_str()) {
            (Some(url), Some(token)) if !url.is_empty() && !token.is_empty() => Ok(Self {
                url: url.to_owned(),
                authorization: format!("Bearer {token}"),
            }),
            _ => Err("The run's session file is not one zerohead wrote.".to_owned()),
        }
    }

    /// One JSON-RPC request; the answer's `result`, or the reason it failed in words.
    fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(TIMEOUT))
            // The endpoint is this computer's server: never through a proxy.
            .proxy(None)
            .build()
            .into();
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let mut response = agent
            .post(&self.url)
            .header("Authorization", &self.authorization)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .send(body.to_string())
            .map_err(|error| format!("Could not reach zerohead: {error}"))?;
        let status = response.status().as_u16();
        if status == 401 {
            return Err(
                "zerohead refused this session: the run it belongs to has ended.".to_owned(),
            );
        }
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|error| format!("Could not read zerohead's answer: {error}"))?;
        let answer: Value = serde_json::from_str(&text)
            .map_err(|_| format!("zerohead answered {status} with something that is not JSON."))?;
        if let Some(message) = answer["error"]["message"].as_str() {
            return Err(message.to_owned());
        }
        if !(200..300).contains(&status) {
            return Err(format!("zerohead answered {status}."));
        }
        Ok(answer["result"].clone())
    }

    fn tools(&self) -> Result<String, String> {
        let result = self.request("tools/list", json!({}))?;
        let lines: Vec<String> = result["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|tool| {
                let name = tool["name"].as_str().unwrap_or_default();
                let description = tool["description"]
                    .as_str()
                    .unwrap_or_default()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("{name}  {description}")
            })
            .collect();
        Ok(lines.join("\n"))
    }

    /// The tool's text, or its error words when it refused.
    fn call(&self, tool: &str, arguments: Value) -> Result<String, String> {
        let result = self.request("tools/call", json!({"name": tool, "arguments": arguments}))?;
        let text = result["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_given_fields_are_sent() {
        let sent = object([
            ("title", Some("Ship".to_owned())),
            ("priority", None),
            ("parent_task_id", Some("t1".to_owned())),
        ]);
        assert_eq!(sent, json!({"title": "Ship", "parent_task_id": "t1"}));
    }
}
