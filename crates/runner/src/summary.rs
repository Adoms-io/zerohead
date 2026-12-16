//! Short, single-line summaries of tool inputs and outputs for `RunEvent`s.

/// Tool inputs and results are cut to this many characters in events.
pub(crate) const LIMIT: usize = 300;

/// Collapses whitespace and cuts the text so an event stays one line.
pub(crate) fn one_line(text: &str) -> String {
    shorten(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub(crate) fn shorten(text: &str) -> String {
    match text.char_indices().nth(LIMIT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// The argument of a tool call that says what the call does: the file, the command, the pattern,
/// the address. This is what "What happened" in the app turns into a sentence (`plan/07` §3), so
/// it must hold what the sentence needs and nothing else. A tool this does not know keeps the
/// whole input as one line, as before.
///
/// `name` may carry an `mcp__<server>__` prefix (Claude Code, Codex, Cursor); only the tool's own
/// name decides. Upper and lower case are the same: Claude Code says `Read`, Pi `read`.
pub(crate) fn tool_input(name: &str, input: &serde_json::Value) -> String {
    let tool = name
        .rsplit("__")
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let fields: &[&str] = match tool.as_str() {
        "bash" | "shell" | "command_execution" | "exec" | "execute" | "run_command" => {
            &["command", "cmd", "CommandLine"]
        }
        "read"
        | "write"
        | "edit"
        | "multiedit"
        | "patch"
        | "apply_patch"
        | "delete"
        | "notebookedit"
        | "notebookread"
        | "create"
        | "view_file"
        | "read_file"
        | "write_file"
        | "write_to_file"
        | "edit_file"
        | "replace_file_content"
        | "multi_replace_file_content" => &[
            "file_path",
            "filePath",
            "path",
            "Path",
            "AbsolutePath",
            "TargetFile",
            "notebook_path",
            "filename",
        ],
        "glob" | "grep" | "find" | "ls" | "list" | "search" | "grep_search" | "find_by_name"
        | "list_dir" => &[
            "pattern",
            "Pattern",
            "globPattern",
            "glob",
            "regex",
            "query",
            "Query",
            "path",
            "DirectoryPath",
            "SearchPath",
        ],
        "webfetch" | "fetch" => &["url"],
        "websearch" | "web_search" => &["query"],
        "task" | "agent" => &["description", "prompt"],
        "memory_read" | "memory_write" => &["path"],
        "memory_search" => &["query"],
        "memory_list" => &["folder"],
        "task_set_status" => &["status"],
        "task_create" | "approval_request" => &["title"],
        "task_update" => &[
            "title",
            "status",
            "assignee_agent_id",
            "assignee_team_id",
            "task_id",
        ],
        "task_list_below" => &[
            "status",
            "assignee_agent_id",
            "assignee_team_id",
            "parent_task_id",
            "project_id",
        ],
        "run_list_recent" => &["agent_id", "status", "task_id"],
        "agent_list" => &["team_id", "status"],
        "agent_get" | "agent_update" | "agent_run_now" | "agent_connector_grants" => &["agent_id"],
        "agent_connector_grant" => &["agent_id", "connector_id"],
        "budget_delete" => &["budget_id"],
        "agent_connector_revoke" | "run_cancel" => &["run_id", "budget_id"],
        "budget_set" => &["agent_id", "team_id"],
        "run_get" => &["run_id"],
        "routine_create" => &["title", "agent_id"],
        "routine_update" => &["title", "routine_id", "agent_id"],
        "routine_pause" | "routine_resume" | "routine_delete" | "routine_run_now" => {
            &["routine_id"]
        }
        "routine_list" => &["agent_id"],
        "trigger_types" | "trigger_list" => &["connector_id"],
        "trigger_create" => &["slug", "connector_id"],
        "trigger_update" => &["trigger_id", "rule", "agent_id"],
        "trigger_delete" | "trigger_events" => &["trigger_id"],
        _ => &[],
    };
    if let Some(text) = input.as_str() {
        return one_line(text);
    }
    for field in fields {
        if let Some(value) = input[*field].as_str().filter(|value| !value.is_empty()) {
            return one_line(value);
        }
    }
    if input.is_null() {
        return String::new();
    }
    one_line(&input.to_string())
}

/// What the parsers say about each captured fixture, as JSON the web app's "What happened" tests
/// read (`web/src/lib/fixtures/events/<name>.json`). The file is checked against the parser here,
/// so the app's tests always run on what the parsers really emit. Run the tests with
/// `ZEROHEAD_UPDATE_FIXTURES=1` to rewrite the files after a parser or fixture changes.
#[cfg(test)]
pub(crate) fn check_events_json(name: &str, events: &[crate::RunEvent]) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../web/src/lib/fixtures/events")
        .join(format!("{name}.json"));
    let mut text = serde_json::to_string_pretty(events).unwrap();
    text.push('\n');
    if std::env::var_os("ZEROHEAD_UPDATE_FIXTURES").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "{} is missing: run with ZEROHEAD_UPDATE_FIXTURES=1",
            path.display()
        )
    });
    assert_eq!(
        on_disk, text,
        "{name}.json is out of date: run with ZEROHEAD_UPDATE_FIXTURES=1"
    );
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_known_tool_says_its_key_argument() {
        let cases = [
            (
                "Read",
                json!({"file_path": "src/a.rs", "limit": 10}),
                "src/a.rs",
            ),
            (
                "Edit",
                json!({"file_path": "src/b.rs", "old_string": "x", "new_string": "y"}),
                "src/b.rs",
            ),
            ("read", json!({"filePath": "src/c.rs"}), "src/c.rs"),
            (
                "Bash",
                json!({"command": "cargo  test\n-p x", "description": "Test"}),
                "cargo test -p x",
            ),
            (
                "Grep",
                json!({"pattern": "fn main", "path": "src"}),
                "fn main",
            ),
            ("Glob", json!({"pattern": "**/*.rs"}), "**/*.rs"),
            (
                "WebFetch",
                json!({"url": "https://example.com", "prompt": "x"}),
                "https://example.com",
            ),
            ("WebSearch", json!({"query": "rust sqlite"}), "rust sqlite"),
            (
                "Task",
                json!({"description": "Find the bug", "prompt": "long"}),
                "Find the bug",
            ),
            (
                "mcp__zerohead__memory_read",
                json!({"path": "knowledge/login-flow.md"}),
                "knowledge/login-flow.md",
            ),
            (
                "mcp__zerohead__memory_search",
                json!({"query": "refund"}),
                "refund",
            ),
            (
                "mcp__zerohead__task_set_status",
                json!({"task_id": "t1", "status": "done"}),
                "done",
            ),
            (
                "mcp__zerohead__approval_request",
                json!({"title": "Run the migration", "details": "d"}),
                "Run the migration",
            ),
            (
                "mcp__zerohead__task_update",
                json!({"task_id": "t1", "title": "Refine spec", "priority": "high"}),
                "Refine spec",
            ),
            (
                "mcp__zerohead__task_update",
                json!({"task_id": "t1", "status": "in_review"}),
                "in_review",
            ),
            (
                "mcp__zerohead__task_list_below",
                json!({"status": "blocked", "limit": 10}),
                "blocked",
            ),
            (
                "mcp__zerohead__run_list_recent",
                json!({"agent_id": "a1", "limit": 5}),
                "a1",
            ),
            (
                "mcp__zerohead__agent_list",
                json!({"status": "active"}),
                "active",
            ),
            (
                "mcp__zerohead__agent_update",
                json!({"agent_id": "a1", "title": "Senior Engineer"}),
                "a1",
            ),
            (
                "mcp__zerohead__agent_run_now",
                json!({"agent_id": "a1"}),
                "a1",
            ),
            (
                "mcp__zerohead__agent_connector_grant",
                json!({"agent_id": "a1", "connector_id": "c1"}),
                "a1",
            ),
            (
                "mcp__zerohead__budget_delete",
                json!({"budget_id": "b1"}),
                "b1",
            ),
            ("mcp__zerohead__run_cancel", json!({"run_id": "r1"}), "r1"),
            (
                "mcp__zerohead__routine_create",
                json!({"title": "Daily triage", "time_zone": "UTC"}),
                "Daily triage",
            ),
            (
                "mcp__zerohead__routine_update",
                json!({"routine_id": "r1", "title": "Weekly triage"}),
                "Weekly triage",
            ),
            (
                "mcp__zerohead__routine_pause",
                json!({"routine_id": "r1"}),
                "r1",
            ),
            (
                "mcp__zerohead__routine_resume",
                json!({"routine_id": "r1"}),
                "r1",
            ),
            (
                "mcp__zerohead__routine_delete",
                json!({"routine_id": "r1"}),
                "r1",
            ),
            (
                "mcp__zerohead__routine_run_now",
                json!({"routine_id": "r1"}),
                "r1",
            ),
            (
                "mcp__zerohead__routine_list",
                json!({"agent_id": "a1"}),
                "a1",
            ),
            (
                "mcp__zerohead__trigger_types",
                json!({"connector_id": "c1"}),
                "c1",
            ),
            (
                "mcp__zerohead__trigger_list",
                json!({"connector_id": "c1"}),
                "c1",
            ),
            (
                "mcp__zerohead__trigger_create",
                json!({"connector_id": "c1", "slug": "GMAIL_NEW_GMAIL_MESSAGE"}),
                "GMAIL_NEW_GMAIL_MESSAGE",
            ),
            (
                "mcp__zerohead__trigger_update",
                json!({"trigger_id": "tr1", "paused": true}),
                "tr1",
            ),
            (
                "mcp__zerohead__trigger_delete",
                json!({"trigger_id": "tr1"}),
                "tr1",
            ),
            (
                "mcp__zerohead__trigger_events",
                json!({"trigger_id": "tr1", "limit": 20}),
                "tr1",
            ),
        ];
        for (name, input, expected) in cases {
            assert_eq!(tool_input(name, &input), expected, "{name}");
        }
    }

    #[test]
    fn an_unknown_tool_or_a_missing_field_keeps_the_whole_input() {
        assert_eq!(
            tool_input(
                "mcp__zerohead__x_github_create_issue",
                &json!({"title": "t"})
            ),
            r#"{"title":"t"}"#
        );
        assert_eq!(tool_input("Read", &json!({"offset": 3})), r#"{"offset":3}"#);
        assert_eq!(tool_input("Bash", &serde_json::Value::Null), "");
        assert_eq!(tool_input("bash", &json!("ls -la")), "ls -la");
    }
}
