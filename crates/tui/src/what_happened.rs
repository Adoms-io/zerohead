//! "What happened" (`web/src/lib/whatHappened.ts`). A run's events as the same sentences
//! the app shows. Tool calls are said from their name and one-line summary. Secrets in a
//! command are hidden the same way. Nothing here reads a run's raw output.

use std::collections::HashSet;

use zerohead_core::{
    AdapterKind, Approval, ApprovalStatus, Run, RunEvent, RunLogEntry, RunOutcome, RunStatus, Task,
    TaskComment,
};

use crate::state::{as_sentence, format_money_e7};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Text(String),
    Strong(String),
    Code(String),
    Page { path: String, title: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepTone {
    Plain,
    Live,
    You,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub key: String,
    pub at: Option<i64>,
    pub tone: StepTone,
    pub parts: Vec<Part>,
    pub full: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageRef {
    pub path: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct ConnectorName {
    pub slug: String,
    pub name: String,
}

pub type PageLookup<'a> = &'a dyn Fn(&str) -> Option<String>;

#[derive(Clone, Default)]
pub struct SayContext<'a> {
    pub adapter: Option<AdapterKind>,
    pub connectors: Vec<ConnectorName>,
    pub page_title: Option<PageLookup<'a>>,
    pub project_path: Option<String>,
}

pub fn parts_text(parts: &[Part]) -> String {
    parts
        .iter()
        .map(|part| match part {
            Part::Page { title, .. } => title.as_str(),
            Part::Text(text) | Part::Strong(text) | Part::Code(text) => text.as_str(),
        })
        .collect()
}

pub fn step_text(step: &Step) -> String {
    let joined = parts_text(&step.parts);
    let mut out = String::new();
    let mut space = false;
    for ch in joined.chars() {
        if ch.is_whitespace() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(ch);
        }
    }
    out
}

fn text(value: impl Into<String>) -> Part {
    Part::Text(value.into())
}

fn strong(value: impl Into<String>) -> Part {
    Part::Strong(value.into())
}

fn code(value: impl Into<String>) -> Part {
    Part::Code(value.into())
}

fn ended(mut parts: Vec<Part>) -> Vec<Part> {
    let Some(last) = parts.last() else {
        return parts;
    };
    let shown = match last {
        Part::Page { title, .. } => title.as_str(),
        Part::Text(value) | Part::Strong(value) | Part::Code(value) => value.as_str(),
    };
    let trimmed = shown.trim();
    if trimmed.ends_with(['.', '!', '?', '…']) {
        parts
    } else {
        parts.push(text("."));
        parts
    }
}

pub fn short_path(path: &str, base: Option<&str>) -> String {
    let clean = path.trim().replace('\\', "/");
    let root = base.map(|value| {
        value
            .trim()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_owned()
    });
    if let Some(root) = root.filter(|root| !root.is_empty())
        && let Some(rest) = clean.strip_prefix(&format!("{root}/"))
    {
        return rest.to_owned();
    }
    let absolute = clean.starts_with('/')
        || clean
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphabetic())
            && clean.chars().nth(1) == Some(':')
            && clean.chars().nth(2) == Some('/');
    if absolute {
        let parts: Vec<&str> = clean.split('/').filter(|part| !part.is_empty()).collect();
        if parts.len() <= 3 {
            clean
        } else {
            parts[parts.len() - 3..].join("/")
        }
    } else {
        clean
    }
}

fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max).collect();
    let space = cut.rfind(' ');
    let head = if let Some(space) = space
        && space > max * 6 / 10
    {
        cut[..space].trim_end()
    } else {
        cut.trim_end()
    };
    format!("{head}…")
}

fn title_from_path(path: &str) -> String {
    let stem = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .trim_end_matches(' ');
    let stem = stem
        .strip_suffix(".md")
        .or_else(|| stem.strip_suffix(".MD"))
        .or_else(|| {
            let lower = stem.to_ascii_lowercase();
            if lower.ends_with(".md") {
                Some(&stem[..stem.len() - 3])
            } else {
                None
            }
        })
        .unwrap_or(stem);
    let words = collapse_separators(stem);
    let words = words.trim();
    if words.is_empty() {
        path.to_owned()
    } else {
        let mut chars = words.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            None => path.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    ReadFile,
    ChangeFile,
    SearchCode,
    Command,
    WebFetch,
    WebSearch,
    Subagent,
    MemoryRead,
    MemorySearch,
    MemoryList,
    MemoryWrite,
    TaskGet,
    TaskList,
    TaskComment,
    TaskStatus,
    TaskCreate,
    ApprovalRequest,
    ApprovalRun,
    SetMyInstructions,
    HireAgent,
    DeleteAgent,
    Connector,
    Mcp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Tool {
    kind: Kind,
    server: Option<String>,
    words: Option<String>,
}

fn zerohead_kind(name: &str) -> Option<Kind> {
    Some(match name {
        "task_get" => Kind::TaskGet,
        "task_list_mine" => Kind::TaskList,
        "task_comment" => Kind::TaskComment,
        "task_set_status" => Kind::TaskStatus,
        "task_create" => Kind::TaskCreate,
        "memory_search" => Kind::MemorySearch,
        "memory_list" => Kind::MemoryList,
        "memory_read" => Kind::MemoryRead,
        "memory_write" => Kind::MemoryWrite,
        "approval_request" => Kind::ApprovalRequest,
        "approval_run" => Kind::ApprovalRun,
        "set_my_instructions" => Kind::SetMyInstructions,
        "hire_agent" => Kind::HireAgent,
        "delete_agent" => Kind::DeleteAgent,
        _ => return None,
    })
}

fn builtin_kind(name: &str) -> Option<Kind> {
    Some(match name.to_ascii_lowercase().as_str() {
        "read" | "notebookread" | "view_file" | "read_file" => Kind::ReadFile,
        "edit"
        | "multiedit"
        | "write"
        | "notebookedit"
        | "file_change"
        | "delete"
        | "patch"
        | "apply_patch"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "write_to_file"
        | "write_file"
        | "edit_file" => Kind::ChangeFile,
        "bash" | "command_execution" | "shell" | "run_command" => Kind::Command,
        "grep" | "glob" | "ls" | "find" | "list" | "grep_search" | "find_by_name" | "list_dir" => {
            Kind::SearchCode
        }
        "webfetch" => Kind::WebFetch,
        "websearch" | "web_search" => Kind::WebSearch,
        "task" => Kind::Subagent,
        _ => return None,
    })
}

fn collapse_separators(name: &str) -> String {
    let mut out = String::new();
    let mut spaced = false;
    for ch in name.chars() {
        if ch == '-' || ch == '_' {
            if !spaced {
                out.push(' ');
                spaced = true;
            }
        } else {
            out.push(ch);
            spaced = false;
        }
    }
    out
}

fn words_of(name: &str) -> String {
    collapse_separators(name).trim().to_owned()
}

fn classify(raw_name: &str, context: &SayContext<'_>) -> Option<Tool> {
    let mut name = raw_name.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let mut server: Option<String> = None;
    if let Some(rest) = name.strip_prefix("mcp__")
        && let Some((srv, tool)) = rest.split_once("__")
    {
        server = Some(srv.to_owned());
        name = tool.to_owned();
    } else if let Some(rest) = name
        .strip_prefix("zerohead_")
        .or_else(|| name.strip_prefix("zerohead-"))
        && (zerohead_kind(rest).is_some() || rest.starts_with("x_"))
    {
        server = Some("zerohead".into());
        name = rest.to_owned();
    }
    if let Some(kind) = zerohead_kind(&name)
        && server.as_deref().is_none_or(|server| server == "zerohead")
    {
        return Some(Tool {
            kind,
            server: None,
            words: None,
        });
    }
    if server.as_deref() == Some("zerohead")
        && let Some(rest) = name.strip_prefix("x_")
    {
        let (slug, tool_words) = rest
            .split_once('_')
            .map_or((rest, ""), |(slug, tool)| (slug, tool));
        let display = context
            .connectors
            .iter()
            .find(|connector| connector.slug == slug)
            .map(|connector| connector.name.clone())
            .unwrap_or_else(|| {
                let mut chars = slug.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => slug.to_owned(),
                }
            });
        return Some(Tool {
            kind: Kind::Connector,
            server: Some(display),
            words: Some(if tool_words.is_empty() {
                String::new()
            } else {
                words_of(tool_words)
            }),
        });
    }
    if let Some(server) = server {
        return Some(Tool {
            kind: Kind::Mcp,
            server: Some(words_of(&server)),
            words: Some(words_of(&name)),
        });
    }
    builtin_kind(&name).map(|kind| Tool {
        kind,
        server: None,
        words: None,
    })
}

/// The first word only. A shell later in the text (`echo /bin/sh -c '…'`) stays as written.
/// `sh`/`bash`/`zsh`/`dash`/`ksh` match the app. `pwsh` and `powershell` (`-Command` or `-c`)
/// are unwrapped too, including a Windows path, because that is how those agents run a command.
fn unwrap_shell(command: &str) -> &str {
    let trimmed = command.trim();
    let Some((token, rest)) = split_first_program(trimmed) else {
        return trimmed;
    };
    let stem = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let lower = stem.to_ascii_lowercase();
    let stem = lower.strip_suffix(".exe").unwrap_or(&lower);
    if matches!(stem, "bash" | "zsh" | "dash" | "ksh" | "sh") {
        return unwrap_sh_body(trimmed, rest);
    }
    if matches!(stem, "pwsh" | "powershell") {
        return unwrap_pwsh_body(trimmed, rest);
    }
    trimmed
}

fn split_first_program(trimmed: &str) -> Option<(&str, &str)> {
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        let end = after_quote.find('"')?;
        let token = &after_quote[..end];
        let rest = after_quote[end + 1..].trim_start();
        return (!rest.is_empty()).then_some((token, rest));
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        let lower = trimmed.to_ascii_lowercase();
        if let Some(pos) = lower.find(".exe") {
            let end = pos + 4;
            if trimmed[end..].starts_with(char::is_whitespace) {
                return Some((&trimmed[..end], trimmed[end..].trim_start()));
            }
        }
    }
    let split = trimmed.find(char::is_whitespace)?;
    Some((&trimmed[..split], trimmed[split..].trim_start()))
}

fn unwrap_sh_body<'a>(trimmed: &'a str, rest: &'a str) -> &'a str {
    let Some(rest) = rest.strip_prefix('-') else {
        return trimmed;
    };
    let Some(flag_end) = rest.find(char::is_whitespace) else {
        return trimmed;
    };
    let flags = &rest[..flag_end];
    if !flags.ends_with('c') || !flags.chars().all(|ch| ch.is_ascii_lowercase()) {
        return trimmed;
    }
    unwrap_quoted(trimmed, rest[flag_end..].trim_start())
}

fn unwrap_pwsh_body<'a>(trimmed: &'a str, mut rest: &'a str) -> &'a str {
    loop {
        let Some(flag_end) = rest.find(char::is_whitespace) else {
            return trimmed;
        };
        let flag = &rest[..flag_end];
        let after = rest[flag_end..].trim_start();
        if flag.eq_ignore_ascii_case("-command") || flag.eq_ignore_ascii_case("-c") {
            return unwrap_quoted(trimmed, after);
        }
        let lower = flag.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "-noprofile" | "-noninteractive" | "-nologo" | "-sta" | "-mta"
        ) {
            rest = after;
            continue;
        }
        return trimmed;
    }
}

fn unwrap_quoted<'a>(trimmed: &'a str, rest: &'a str) -> &'a str {
    let mut chars = rest.chars();
    let Some(quote) = chars.next().filter(|ch| *ch == '\'' || *ch == '"') else {
        return trimmed;
    };
    let body = chars.as_str();
    let quote_len = quote.len_utf8();
    if body.len() >= quote_len && body.ends_with(quote) {
        &body[..body.len() - quote_len]
    } else {
        trimmed
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CommandClass {
    Tests,
    Build,
    Other,
}

fn command_segments(command: &str) -> Vec<Vec<String>> {
    let text = unwrap_shell(command);
    let mut segments = vec![Vec::new()];
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    let end_word = |word: &mut String, segments: &mut Vec<Vec<String>>| {
        if !word.is_empty() {
            segments.last_mut().unwrap().push(std::mem::take(word));
        }
    };
    while index < chars.len() {
        let ch = chars[index];
        if let Some(open) = quote {
            if ch == open {
                quote = None;
            } else {
                word.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '&' || ch == '|' {
            if chars.get(index + 1) == Some(&ch) {
                index += 1;
            }
            end_word(&mut word, &mut segments);
            segments.push(Vec::new());
        } else if ch == ';' || ch == '\n' {
            end_word(&mut word, &mut segments);
            segments.push(Vec::new());
        } else if ch.is_whitespace() {
            end_word(&mut word, &mut segments);
        } else {
            word.push(ch);
        }
        index += 1;
    }
    end_word(&mut word, &mut segments);
    segments.retain(|tokens| !tokens.is_empty());
    segments
}

const VALUE_OPTIONS: &[&str] = &[
    "--dir",
    "-C",
    "--filter",
    "-F",
    "--prefix",
    "--cwd",
    "--workspace",
    "-w",
];
const WRAPPERS: &[&str] = &["time", "sudo", "env", "nohup", "command", "exec"];
const TEST_TOOLS: &[&str] = &[
    "pytest", "py.test", "vitest", "jest", "mocha", "rspec", "phpunit", "ava",
];

fn is_assignment(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    let Some(eq) = token.find('=') else {
        return false;
    };
    token[..eq]
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn positional(tokens: &[String]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let tok = &tokens[index];
        if tok.starts_with('-') || tok.starts_with('+') {
            if VALUE_OPTIONS.contains(&tok.as_str()) {
                index += 1;
            }
        } else {
            out.push(tok.as_str());
        }
        index += 1;
    }
    out
}

fn script_class(script: Option<&str>) -> CommandClass {
    let Some(script) = script else {
        return CommandClass::Other;
    };
    if script == "test" || script == "t" || script.starts_with("test:") || script.starts_with("t:")
    {
        CommandClass::Tests
    } else if script == "build" || script.starts_with("build:") {
        CommandClass::Build
    } else {
        CommandClass::Other
    }
}

fn segment_class(tokens: &[String]) -> CommandClass {
    let mut at = 0;
    while at < tokens.len()
        && (is_assignment(&tokens[at]) || WRAPPERS.contains(&tokens[at].as_str()))
    {
        at += 1;
    }
    let Some(word) = tokens.get(at) else {
        return CommandClass::Other;
    };
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let rest = &tokens[at + 1..];
    let pos = positional(rest);
    match name {
        "cargo" => {
            let filtered: Vec<String> = rest
                .iter()
                .filter(|token| !token.starts_with('+'))
                .cloned()
                .collect();
            let sub = positional(&filtered);
            match sub.first().copied() {
                Some("test" | "nextest" | "t") => CommandClass::Tests,
                Some("build" | "b") => CommandClass::Build,
                _ => CommandClass::Other,
            }
        }
        "npm" | "pnpm" | "yarn" | "bun" => match pos.first().copied() {
            Some("run" | "run-script") => script_class(pos.get(1).copied()),
            Some("exec" | "dlx") => {
                if pos.get(1).is_some_and(|tool| TEST_TOOLS.contains(tool)) {
                    CommandClass::Tests
                } else {
                    CommandClass::Other
                }
            }
            other => script_class(other),
        },
        "npx" | "bunx" | "pnpx" => {
            if pos.first().is_some_and(|tool| TEST_TOOLS.contains(tool)) {
                CommandClass::Tests
            } else {
                CommandClass::Other
            }
        }
        "python" | "python3" => {
            let module = rest
                .iter()
                .position(|token| token == "-m")
                .and_then(|index| rest.get(index + 1));
            if module.is_some_and(|name| name == "pytest" || name == "unittest") {
                CommandClass::Tests
            } else {
                CommandClass::Other
            }
        }
        "go" | "dotnet" => match pos.first().copied() {
            Some("test") => CommandClass::Tests,
            Some("build") => CommandClass::Build,
            _ => CommandClass::Other,
        },
        "mvn" => match pos.first().copied() {
            Some("test") => CommandClass::Tests,
            Some("package" | "compile") => CommandClass::Build,
            _ => CommandClass::Other,
        },
        "gradle" | "gradlew" => match pos.first().copied() {
            Some("test") => CommandClass::Tests,
            Some("build" | "assemble") => CommandClass::Build,
            _ => CommandClass::Other,
        },
        "make" => match pos.first().copied() {
            None | Some("build" | "all") => CommandClass::Build,
            Some("test" | "check") => CommandClass::Tests,
            _ => CommandClass::Other,
        },
        "tsc" => {
            if rest.iter().any(|token| token == "--noEmit") {
                CommandClass::Other
            } else {
                CommandClass::Build
            }
        }
        "vite" => {
            if pos.first() == Some(&"build") {
                CommandClass::Build
            } else {
                CommandClass::Other
            }
        }
        "webpack" => CommandClass::Build,
        "cmake" => {
            if rest.iter().any(|token| token == "--build") {
                CommandClass::Build
            } else {
                CommandClass::Other
            }
        }
        _ => {
            if TEST_TOOLS.contains(&name) {
                CommandClass::Tests
            } else {
                CommandClass::Other
            }
        }
    }
}

fn command_class(command: &str) -> CommandClass {
    let classes: Vec<_> = command_segments(command)
        .iter()
        .map(|tokens| segment_class(tokens))
        .collect();
    if classes.contains(&CommandClass::Tests) {
        CommandClass::Tests
    } else if classes.contains(&CommandClass::Build) {
        CommandClass::Build
    } else {
        CommandClass::Other
    }
}

fn is_secret_option(flag: &str) -> bool {
    let Some(name) = flag.strip_prefix("--").or_else(|| flag.strip_prefix('-')) else {
        return false;
    };
    if name.starts_with('-') {
        return false;
    }
    let normalized = name.to_ascii_lowercase().replace('_', "-");
    matches!(
        normalized.as_str(),
        "token"
            | "password"
            | "passwd"
            | "secret"
            | "api-key"
            | "apikey"
            | "auth"
            | "access-token"
            | "accesstoken"
            | "p"
    )
}

fn strip_quotes(word: &str) -> &str {
    word.trim_matches(['\'', '"'])
}

fn assignment_name(word: &str) -> Option<&str> {
    let eq = word.find('=')?;
    let name = &word[..eq];
    let mut chars = name.chars();
    let first = chars.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
        Some(name)
    } else {
        None
    }
}

fn option_with_value(word: &str) -> Option<(&str, &str)> {
    let eq = word.find('=')?;
    let flag = &word[..eq];
    let name = flag.strip_prefix("--").or_else(|| flag.strip_prefix('-'))?;
    if name.starts_with('-') || name.is_empty() {
        return None;
    }
    let mut chars = name.chars();
    if !chars.next().is_some_and(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    if chars.all(|ch| ch.is_ascii_alphabetic() || ch == '-' || ch == '_') {
        Some((flag, &word[eq + 1..]))
    } else {
        None
    }
}

fn is_bearer(word: &str) -> bool {
    word.eq_ignore_ascii_case("bearer")
}

/// The words of a command with secret-looking values cut out. Matches `hideSecrets`.
fn hide_secrets(words: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut index = 0;
    while index < words.len() {
        let word = words[index];
        let bare = strip_quotes(word);
        if let Some(name) = assignment_name(bare) {
            out.push(format!("{name}=…"));
        } else if let Some((flag, _)) = option_with_value(bare)
            && is_secret_option(flag)
        {
            out.push(format!("{flag}=…"));
        } else if is_bearer(bare) || is_secret_option(bare) {
            out.push(word.to_owned());
            if let Some(next) = words.get(index + 1)
                && (is_bearer(bare) || !strip_quotes(next).starts_with('-'))
            {
                out.push("…".into());
                index += 1;
            }
        } else {
            out.push(word.to_owned());
        }
        index += 1;
    }
    out
}

/// One line of a raw log with the same secret redaction as a command sentence.
pub(crate) fn redact_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    hide_secrets(&words).join(" ")
}

fn first_words(command: &str) -> String {
    let split: Vec<&str> = unwrap_shell(command).split_whitespace().collect();
    let parts = hide_secrets(&split);
    let head = parts.iter().take(4).cloned().collect::<Vec<_>>().join(" ");
    let shown = if parts.len() > 4 {
        format!("{head} …")
    } else {
        head
    };
    shorten(&shown, 48)
}

fn host_of(url: &str) -> String {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    let (rest, default_port) = if let Some(rest) = trimmed.strip_prefix("https://") {
        (rest, Some("443"))
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        (rest, Some("80"))
    } else if let Some(rest) = lower.strip_prefix("https://") {
        (&trimmed[trimmed.len() - rest.len()..], Some("443"))
    } else if let Some(rest) = lower.strip_prefix("http://") {
        (&trimmed[trimmed.len() - rest.len()..], Some("80"))
    } else {
        return shorten(trimmed, 40);
    };
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let hostport = hostport
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(hostport);
    if hostport.is_empty() {
        return shorten(trimmed, 40);
    }
    let host = if let Some(inner) = hostport.strip_prefix('[') {
        inner.split(']').next().unwrap_or("").to_owned()
    } else if let Some((name, port)) = hostport.rsplit_once(':') {
        if default_port == Some(port) {
            name.to_owned()
        } else {
            hostport.to_owned()
        }
    } else {
        hostport.to_owned()
    };
    if host.is_empty() {
        shorten(trimmed, 40)
    } else {
        host
    }
}

#[derive(Clone)]
struct Action {
    tool: Tool,
    raw: String,
    summary: String,
    seq: u64,
    at: i64,
    ok: Option<bool>,
}

enum Tense {
    Past,
    Now,
}

fn path_of(action: &Action, context: &SayContext<'_>) -> Option<String> {
    let summary = action.summary.trim();
    if summary.is_empty() {
        None
    } else {
        Some(short_path(summary, context.project_path.as_deref()))
    }
}

fn page_of(action: &Action, context: &SayContext<'_>) -> Part {
    let path = action.summary.trim().to_owned();
    let title = context
        .page_title
        .and_then(|lookup| lookup(&path))
        .unwrap_or_else(|| title_from_path(&path));
    Part::Page { path, title }
}

fn say(action: &Action, tense: Tense, context: &SayContext<'_>) -> Vec<Part> {
    let past = matches!(tense, Tense::Past);
    let verb = |done: &'static str, going: &'static str| -> &'static str {
        if past { done } else { going }
    };
    let detail = action.summary.trim();
    match action.tool.kind {
        Kind::ReadFile => {
            if let Some(path) = path_of(action, context) {
                vec![text(format!("{} ", verb("Read", "Reading"))), code(path)]
            } else {
                vec![text(format!("{} a file", verb("Read", "Reading")))]
            }
        }
        Kind::ChangeFile => {
            if let Some(path) = path_of(action, context) {
                vec![
                    text(format!("{} ", verb("Changed", "Changing"))),
                    code(path),
                ]
            } else {
                vec![text(format!("{} a file", verb("Changed", "Changing")))]
            }
        }
        Kind::SearchCode => {
            if detail.is_empty() {
                vec![text(format!("{} the code", verb("Searched", "Searching")))]
            } else {
                vec![
                    text(format!("{} the code for ", verb("Searched", "Searching"))),
                    code(shorten(detail, 48)),
                ]
            }
        }
        Kind::Command => match command_class(detail) {
            CommandClass::Tests => vec![text(verb("Ran the tests", "Running the tests"))],
            CommandClass::Build => vec![text(verb("Built the project", "Building the project"))],
            CommandClass::Other => {
                if detail.is_empty() {
                    vec![text(verb("Ran a command", "Running a command"))]
                } else {
                    vec![
                        text(format!("{} ", verb("Ran", "Running"))),
                        code(first_words(detail)),
                    ]
                }
            }
        },
        Kind::WebFetch => {
            if detail.is_empty() {
                vec![text(format!("{} a web page", verb("Read", "Reading")))]
            } else {
                vec![
                    text(format!("{} the web page ", verb("Read", "Reading"))),
                    code(host_of(detail)),
                ]
            }
        }
        Kind::WebSearch => {
            if detail.is_empty() {
                vec![text(format!("{} the web", verb("Searched", "Searching")))]
            } else {
                vec![
                    text(format!("{} the web for ", verb("Searched", "Searching"))),
                    code(shorten(detail, 48)),
                ]
            }
        }
        Kind::Subagent => {
            let mut parts = vec![text(verb("Started a helper", "Running a helper"))];
            if !detail.is_empty() {
                parts.push(text(format!(": {}", shorten(detail, 80))));
            }
            parts
        }
        Kind::MemoryRead => {
            if detail.is_empty() {
                vec![text(format!("{} a memory page", verb("Read", "Reading")))]
            } else {
                vec![
                    text(format!("{} the memory page ", verb("Read", "Reading"))),
                    page_of(action, context),
                ]
            }
        }
        Kind::MemorySearch => {
            if detail.is_empty() {
                vec![text(format!(
                    "{} the memory",
                    verb("Searched", "Searching")
                ))]
            } else {
                vec![
                    text(format!("{} the memory for ", verb("Searched", "Searching"))),
                    code(shorten(detail, 48)),
                ]
            }
        }
        Kind::MemoryList => vec![text(format!(
            "{} through the memory pages",
            verb("Looked", "Looking")
        ))],
        Kind::MemoryWrite => {
            if detail.is_empty() {
                vec![text(format!("{} a memory page", verb("Wrote", "Writing")))]
            } else {
                vec![
                    text(format!("{} the memory page ", verb("Wrote", "Writing"))),
                    page_of(action, context),
                ]
            }
        }
        Kind::TaskGet => vec![text(format!("{} the task", verb("Read", "Reading")))],
        Kind::TaskList => vec![text(format!("{} at its tasks", verb("Looked", "Looking")))],
        Kind::TaskComment => vec![text(format!(
            "{} on the task",
            verb("Commented", "Commenting")
        ))],
        Kind::TaskStatus => vec![text(format!(
            "{} the task to {}",
            verb("Set", "Setting"),
            if detail.is_empty() {
                "a new status".into()
            } else {
                detail.replace('_', " ")
            }
        ))],
        Kind::TaskCreate => vec![text(format!(
            "{} the task{}",
            verb("Created", "Creating"),
            if detail.is_empty() {
                String::new()
            } else {
                format!(": {}", shorten(detail, 80))
            }
        ))],
        Kind::ApprovalRequest => {
            let ask = if detail.is_empty() {
                String::new()
            } else {
                format!(
                    ": {}",
                    shorten(detail.trim_end_matches(['.', '!', '?', '…']), 100)
                )
            };
            vec![text(format!(
                "{} you to approve{ask}",
                verb("Asked", "Asking")
            ))]
        }
        Kind::ApprovalRun => vec![text(format!(
            "{} the action you approved",
            verb("Ran", "Running")
        ))],
        Kind::SetMyInstructions => {
            vec![text(format!(
                "{} its instructions",
                verb("Wrote", "Writing")
            ))]
        }
        Kind::HireAgent => vec![text(format!(
            "{} you to hire an agent",
            verb("Asked", "Asking")
        ))],
        Kind::DeleteAgent => vec![text(format!(
            "{} you to delete an agent",
            verb("Asked", "Asking")
        ))],
        Kind::Connector => vec![text(format!(
            "{} {}{}",
            verb("Asked", "Asking"),
            action.tool.server.as_deref().unwrap_or("a connector"),
            action
                .tool
                .words
                .as_deref()
                .filter(|words| !words.is_empty())
                .map(|words| format!(" to {words}"))
                .unwrap_or_default()
        ))],
        Kind::Mcp => vec![text(format!(
            "{} {}{}",
            verb("Used", "Using"),
            action.tool.server.as_deref().unwrap_or("a tool"),
            action
                .tool
                .words
                .as_deref()
                .filter(|words| !words.is_empty())
                .map(|words| format!(": {words}"))
                .unwrap_or_default()
        ))],
    }
}

fn is_list_kind(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::ReadFile | Kind::ChangeFile | Kind::MemoryRead | Kind::MemoryWrite | Kind::TaskCreate
    )
}

fn fold_key(action: &Action) -> String {
    match action.tool.kind {
        Kind::Command => match command_class(&action.summary) {
            CommandClass::Tests => "command:tests".into(),
            CommandClass::Build => "command:build".into(),
            CommandClass::Other => "command:other".into(),
        },
        Kind::Connector | Kind::Mcp => format!(
            "{:?}:{}:{}",
            action.tool.kind as u8,
            action.tool.server.as_deref().unwrap_or(""),
            action.tool.words.as_deref().unwrap_or("")
        ),
        kind if is_list_kind(kind) => format!("{kind:?}"),
        kind => format!("{kind:?}:{}", action.summary.trim()),
    }
}

fn listed(prefix: &str, names: Vec<Part>) -> Vec<Part> {
    let mut out = vec![text(prefix)];
    for (index, name) in names.into_iter().enumerate() {
        if index > 0 {
            out.push(text(", "));
        }
        out.push(name);
    }
    out
}

fn listed_with_rest(prefix: &str, names: Vec<Part>) -> Vec<Part> {
    let extra = names.len().saturating_sub(3);
    let shown: Vec<Part> = names.into_iter().take(3).collect();
    let mut out = listed(prefix, shown);
    if extra > 0 {
        out.push(text(format!(" and {extra} more")));
    }
    out
}

fn say_folded(group: &[Action], context: &SayContext<'_>) -> Vec<Part> {
    let first = &group[0];
    let count = group.len();
    if is_list_kind(first.tool.kind) {
        let mut seen = HashSet::new();
        let unique: Vec<&Action> = group
            .iter()
            .filter(|action| seen.insert(action.summary.trim().to_owned()))
            .collect();
        if unique.len() == 1 {
            return say(first, Tense::Past, context);
        }
        let n = unique.len();
        return match first.tool.kind {
            Kind::ReadFile => listed_with_rest(
                &format!("Read {n} files: "),
                unique
                    .iter()
                    .map(|action| code(path_of(action, context).unwrap_or_else(|| "a file".into())))
                    .collect(),
            ),
            Kind::ChangeFile => listed_with_rest(
                &format!("Changed {n} files: "),
                unique
                    .iter()
                    .map(|action| code(path_of(action, context).unwrap_or_else(|| "a file".into())))
                    .collect(),
            ),
            Kind::MemoryRead => listed_with_rest(
                &format!("Read {n} memory pages: "),
                unique
                    .iter()
                    .map(|action| page_of(action, context))
                    .collect(),
            ),
            Kind::MemoryWrite => listed_with_rest(
                &format!("Wrote {n} memory pages: "),
                unique
                    .iter()
                    .map(|action| page_of(action, context))
                    .collect(),
            ),
            _ => listed_with_rest(
                &format!("Created {n} tasks: "),
                unique
                    .iter()
                    .map(|action| {
                        text(shorten(
                            if action.summary.trim().is_empty() {
                                "a task"
                            } else {
                                action.summary.trim()
                            },
                            40,
                        ))
                    })
                    .collect(),
            ),
        };
    }
    if first.tool.kind == Kind::Command {
        return match command_class(&first.summary) {
            CommandClass::Tests => vec![text(format!("Ran the tests {count} times"))],
            CommandClass::Build => vec![text(format!("Built the project {count} times"))],
            CommandClass::Other => vec![text(format!("Ran {count} commands"))],
        };
    }
    let mut parts = say(first, Tense::Past, context);
    parts.push(text(format!(" {count} times")));
    parts
}

enum Item {
    Text {
        seq: u64,
        at: i64,
        text: String,
        open: bool,
    },
    Action(Action),
    End {
        at: i64,
        event: RunEvent,
    },
}

fn looks_like_json(text: &str) -> bool {
    let trimmed = text.trim();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(trimmed).is_ok()
}

fn merge_joiner(adapter: Option<AdapterKind>) -> Option<&'static str> {
    match adapter {
        Some(AdapterKind::Pi | AdapterKind::Antigravity) => Some(""),
        Some(AdapterKind::Process) => Some("\n"),
        _ => None,
    }
}

fn to_items(
    entries: &[RunLogEntry],
    context: &SayContext<'_>,
    leave_out: &HashSet<Kind>,
) -> Vec<Item> {
    let mut items = Vec::new();
    let mut pending: Vec<(usize, String)> = Vec::new();
    let merge = merge_joiner(context.adapter);
    for entry in entries {
        match &entry.event {
            RunEvent::Text { text: body } => {
                if let Some(joiner) = merge
                    && let Some(Item::Text {
                        text, open: true, ..
                    }) = items.last_mut()
                {
                    text.push_str(joiner);
                    text.push_str(body);
                } else {
                    items.push(Item::Text {
                        seq: entry.seq,
                        at: entry.at,
                        text: body.clone(),
                        open: merge.is_some(),
                    });
                }
            }
            RunEvent::ToolCall { name, summary } => {
                if let Some(Item::Text { open, .. }) = items.last_mut() {
                    *open = false;
                }
                let Some(tool) = classify(name, context) else {
                    continue;
                };
                if leave_out.contains(&tool.kind) {
                    continue;
                }
                let item_index = items.len();
                pending.push((item_index, name.clone()));
                items.push(Item::Action(Action {
                    tool,
                    raw: name.clone(),
                    summary: summary.clone(),
                    seq: entry.seq,
                    at: entry.at,
                    ok: None,
                }));
            }
            RunEvent::ToolResult { name, ok, .. } => {
                if let Some(Item::Text { open, .. }) = items.last_mut() {
                    *open = false;
                }
                if let Some(index) = pending
                    .iter()
                    .position(|(_, raw)| raw == name || name.is_empty())
                {
                    let (item_index, _) = pending.remove(index);
                    if let Some(Item::Action(action)) = items.get_mut(item_index) {
                        action.ok = Some(*ok);
                    }
                    continue;
                }
                if let Some(tool) = classify(name, context)
                    && !leave_out.contains(&tool.kind)
                {
                    items.push(Item::Action(Action {
                        tool,
                        raw: name.clone(),
                        summary: String::new(),
                        seq: entry.seq,
                        at: entry.at,
                        ok: Some(*ok),
                    }));
                }
            }
            RunEvent::Finished { .. } => {
                if let Some(Item::Text { open, .. }) = items.last_mut() {
                    *open = false;
                }
                items.push(Item::End {
                    at: entry.at,
                    event: entry.event.clone(),
                });
            }
            _ => {}
        }
    }
    items
}

fn message_step(at: i64, body: &str, key: String) -> Option<Step> {
    let trimmed = body.trim();
    if trimmed.is_empty() || looks_like_json(trimmed) {
        return None;
    }
    let first = trimmed
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(trimmed);
    let first = first.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = shorten(&first, 180);
    let full = (line != first || trimmed.contains('\n')).then(|| trimmed.to_owned());
    Some(Step {
        key,
        at: Some(at),
        tone: StepTone::Plain,
        parts: vec![text(line)],
        full,
    })
}

pub struct RunSteps {
    pub steps: Vec<Step>,
    pub pending: Option<Step>,
    pub changed: Vec<String>,
    pub pages: Vec<PageRef>,
    pub end: Option<RunEvent>,
    pub end_at: Option<i64>,
    pub said_something: bool,
}

#[derive(Default)]
pub struct DescribeOptions {
    pub live: bool,
    pub key_prefix: String,
    pub(crate) leave_out: Vec<Kind>,
}

pub fn describe_run(
    entries: Option<&[RunLogEntry]>,
    context: &SayContext<'_>,
    options: &DescribeOptions,
) -> RunSteps {
    let empty = Vec::new();
    let entries = entries.unwrap_or(&empty);
    let leave_out: HashSet<Kind> = options.leave_out.iter().copied().collect();
    let items = to_items(entries, context, &leave_out);
    let mut steps = Vec::new();
    let mut changed = Vec::new();
    let mut pages = Vec::<PageRef>::new();
    let mut pending = None;
    let mut end = None;
    let mut end_at = None;
    let mut said_something = false;
    let mut index = 0;
    while index < items.len() {
        match &items[index] {
            Item::Text { seq, at, text, .. } => {
                if let Some(step) = message_step(*at, text, format!("{}{seq}", options.key_prefix))
                {
                    steps.push(step);
                    said_something = true;
                }
                index += 1;
            }
            Item::End { at, event } => {
                end = Some(event.clone());
                end_at = Some(*at);
                index += 1;
            }
            Item::Action(action) => {
                if options.live && action.ok.is_none() && index + 1 == items.len() {
                    pending = Some(Step {
                        key: format!("{}{}", options.key_prefix, action.seq),
                        at: None,
                        tone: StepTone::Live,
                        parts: ended(say(action, Tense::Now, context)),
                        full: None,
                    });
                    index += 1;
                    continue;
                }
                let mut group = vec![action.clone()];
                let settled = |action: &Action| action.ok == Some(true);
                if settled(action) {
                    let mut next = index + 1;
                    while next < items.len() {
                        let Item::Action(candidate) = &items[next] else {
                            break;
                        };
                        if !settled(candidate) || fold_key(candidate) != fold_key(action) {
                            break;
                        }
                        group.push(candidate.clone());
                        next += 1;
                    }
                    index = next;
                } else {
                    index += 1;
                }
                for action in &group {
                    if action.ok != Some(true) {
                        continue;
                    }
                    if action.tool.kind == Kind::ChangeFile {
                        let names = if action.raw == "file_change" && action.summary.contains(", ")
                        {
                            action.summary.split(", ").map(str::to_owned).collect()
                        } else {
                            vec![action.summary.clone()]
                        };
                        for name in names {
                            let short = if name.trim().is_empty() {
                                String::new()
                            } else {
                                short_path(name.trim(), context.project_path.as_deref())
                            };
                            if !short.is_empty() && !changed.contains(&short) {
                                changed.push(short);
                            }
                        }
                    }
                    if action.tool.kind == Kind::MemoryRead && !action.summary.trim().is_empty() {
                        let path = action.summary.trim().to_owned();
                        if !pages.iter().any(|page| page.path == path) {
                            let title = context
                                .page_title
                                .and_then(|lookup| lookup(&path))
                                .unwrap_or_else(|| title_from_path(&path));
                            pages.push(PageRef { path, title });
                        }
                    }
                }
                let only = (group.len() == 1).then(|| group[0].clone());
                let failed = only.as_ref().is_some_and(|action| action.ok == Some(false));
                let unanswered = only.as_ref().is_some_and(|action| action.ok.is_none());
                let abandoned = unanswered && !options.live;
                let parts = if abandoned {
                    let now = say(only.as_ref().unwrap(), Tense::Now, context);
                    let mut now = now;
                    if let Some(Part::Text(head)) = now.first_mut() {
                        let mut chars = head.chars();
                        if let Some(first) = chars.next() {
                            *head = format!("Started {}{}", first.to_lowercase(), chars.as_str());
                        }
                    }
                    let mut parts = ended(now);
                    parts.push(text(" It did not finish."));
                    parts
                } else if unanswered {
                    say(only.as_ref().unwrap(), Tense::Now, context)
                } else if let Some(only) = &only {
                    say(only, Tense::Past, context)
                } else {
                    say_folded(&group, context)
                };
                let parts = if failed {
                    let mut parts = ended(parts);
                    parts.push(text(" It did not work."));
                    parts
                } else {
                    parts
                };
                steps.push(Step {
                    key: format!("{}{}", options.key_prefix, action.seq),
                    at: Some(action.at),
                    tone: if failed {
                        StepTone::Failed
                    } else {
                        StepTone::Plain
                    },
                    parts: ended(parts),
                    full: None,
                });
            }
        }
    }
    RunSteps {
        steps,
        pending,
        changed,
        pages,
        end,
        end_at,
        said_something,
    }
}

pub fn latest_step_sentence(entries: &[RunLogEntry], context: &SayContext<'_>) -> String {
    let run = describe_run(
        Some(entries),
        context,
        &DescribeOptions {
            live: true,
            ..DescribeOptions::default()
        },
    );
    let Some(step) = run.pending.as_ref().or_else(|| run.steps.last()) else {
        return "Working".into();
    };
    let line = if let Some(full) = &step.full {
        full.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        step_text(step)
    };
    if line.is_empty() {
        "Working".into()
    } else {
        line
    }
}

pub struct RunInput<'a> {
    pub run: &'a Run,
    pub agent_name: String,
    pub adapter: Option<AdapterKind>,
    pub entries: Option<&'a [RunLogEntry]>,
}

pub struct WhatHappenedInput<'a> {
    pub task: &'a Task,
    pub comments: &'a [TaskComment],
    pub runs: Vec<RunInput<'a>>,
    pub approvals: &'a [Approval],
    pub name_of: &'a dyn Fn(&str) -> String,
    pub context: SayContext<'a>,
    pub now: i64,
}

pub struct WhatHappened {
    pub steps: Vec<Step>,
    pub changed_files: Vec<String>,
    pub pages_read: Vec<PageRef>,
}

fn minutes(seconds: u64) -> String {
    if seconds.is_multiple_of(60) && seconds >= 60 {
        let minutes = seconds / 60;
        if minutes == 1 {
            "1 minute".into()
        } else {
            format!("{minutes} minutes")
        }
    } else {
        format!("{seconds} seconds")
    }
}

const NOT_RETRIED: &str = "It will not be retried automatically.";

fn cap1(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn end_step(input: &RunInput<'_>, run: &RunSteps, said: bool) -> Option<(Step, Option<Step>)> {
    let record = input.run;
    let outcome = match &run.end {
        Some(RunEvent::Finished { outcome, .. }) => Some(*outcome),
        _ => match record.status {
            RunStatus::Succeeded => Some(RunOutcome::Succeeded),
            RunStatus::Failed => Some(RunOutcome::Failed),
            RunStatus::Cancelled => Some(RunOutcome::Cancelled),
            RunStatus::TimedOut => Some(RunOutcome::TimedOut),
            _ => None,
        },
    }?;
    let at = run
        .end_at
        .or(record.finished_at)
        .unwrap_or(record.updated_at);
    let error = match &run.end {
        Some(RunEvent::Finished { error, .. }) => error.clone().or_else(|| record.error.clone()),
        _ => record.error.clone(),
    };
    let result_text = match &run.end {
        Some(RunEvent::Finished { result_text, .. }) => {
            result_text.clone().or(record.result_text.clone())
        }
        _ => record.result_text.clone(),
    };
    let message = if !said {
        result_text
            .as_deref()
            .and_then(|answer| message_step(at, answer, format!("{}:answer", record.id)))
    } else {
        None
    };
    let cost = record
        .cost_e7
        .map(|value| format!(" Cost {}.", format_money_e7(value)))
        .unwrap_or_default();
    let step = match outcome {
        RunOutcome::Succeeded => Step {
            key: format!("{}:end", record.id),
            at: Some(at),
            tone: StepTone::Plain,
            parts: vec![text(format!("Finished.{cost}"))],
            full: None,
        },
        RunOutcome::Failed => {
            let clean = error.as_deref().map(str::trim).unwrap_or("");
            let (line, whole) = failed_line(clean);
            let shown = shorten(&line, 220);
            Step {
                key: format!("{}:end", record.id),
                at: Some(at),
                tone: StepTone::Failed,
                parts: vec![text(shown.clone())],
                full: whole.or_else(|| (shown != line).then_some(line)),
            }
        }
        RunOutcome::Cancelled => Step {
            key: format!("{}:end", record.id),
            at: Some(at),
            tone: StepTone::Plain,
            parts: vec![text(format!("Stopped before it finished.{cost}"))],
            full: None,
        },
        RunOutcome::TimedOut => {
            let seconds = error.as_deref().and_then(timeout_seconds);
            Step {
                key: format!("{}:end", record.id),
                at: Some(at),
                tone: StepTone::Failed,
                parts: vec![text(format!(
                    "{} {NOT_RETRIED}",
                    seconds
                        .map(|seconds| format!("Timed out after {}.", minutes(seconds)))
                        .unwrap_or_else(|| "Timed out.".into())
                ))],
                full: None,
            }
        }
    };
    Some((step, message))
}

fn timeout_seconds(error: &str) -> Option<u64> {
    const PREFIX: &str = "timed out after ";
    for (start, _) in error.match_indices(PREFIX) {
        let rest = &error[start + PREFIX.len()..];
        let digits: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
        if digits.is_empty() {
            continue;
        }
        if rest[digits.len()..].starts_with(" s")
            && let Ok(seconds) = digits.parse()
        {
            return Some(seconds);
        }
    }
    None
}

fn is_exit_code(code: &str) -> bool {
    let digits = code.strip_prefix('-').unwrap_or(code);
    !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit())
}

fn failed_line(clean: &str) -> (String, Option<String>) {
    if let Some((head, tail)) = clean.split_once(": ")
        && !tail.is_empty()
    {
        if let Some(code) = head.strip_prefix("exited with code ")
            && is_exit_code(code)
        {
            let line = format!("Failed. Exited with code {code}. {NOT_RETRIED}");
            let whole = format!("Failed. {}. {NOT_RETRIED}", cap1(clean.trim_end()));
            return (line, Some(whole));
        }
        if head == "killed by a signal" || head == "the agent exited before it finished" {
            let line = format!("Failed. {}. {NOT_RETRIED}", cap1(head));
            let whole = format!("Failed. {}. {NOT_RETRIED}", cap1(clean.trim_end()));
            return (line, Some(whole));
        }
    }
    if clean.is_empty() {
        (format!("Failed. {NOT_RETRIED}"), None)
    } else {
        let sentence = cap1(&as_sentence(
            &clean.split_whitespace().collect::<Vec<_>>().join(" "),
        ));
        (format!("Failed. {sentence} {NOT_RETRIED}"), None)
    }
}

/// The sentences for one run, in the same order the task page uses for that run.
pub fn run_page_steps(
    run: &Run,
    agent_name: &str,
    adapter: Option<AdapterKind>,
    entries: Option<&[RunLogEntry]>,
    context: &SayContext<'_>,
) -> Vec<Step> {
    let input = RunInput {
        run,
        agent_name: agent_name.to_owned(),
        adapter,
        entries,
    };
    let live = matches!(run.status, RunStatus::Running | RunStatus::Queued);
    let mut context = context.clone();
    context.adapter = adapter.or(context.adapter);
    let context = &context;
    let described = describe_run(
        entries,
        context,
        &DescribeOptions {
            live,
            key_prefix: format!("{}:", run.id),
            leave_out: vec![Kind::TaskComment, Kind::ApprovalRequest],
        },
    );
    let mut steps = Vec::new();
    if run.status == RunStatus::Queued {
        steps.push(Step {
            key: format!("{}:start", run.id),
            at: Some(run.created_at),
            tone: StepTone::Plain,
            parts: vec![text(format!("{agent_name} is waiting to start."))],
            full: None,
        });
    } else {
        steps.push(Step {
            key: format!("{}:start", run.id),
            at: Some(run.started_at.unwrap_or(run.created_at)),
            tone: StepTone::Plain,
            parts: vec![strong(agent_name), text(" started working.")],
            full: None,
        });
    }
    if let Some(sentence) = crate::fallback::format_fallback_run_sentence(run, adapter) {
        steps.push(Step {
            key: format!("{}:fallback", run.id),
            at: Some(run.started_at.unwrap_or(run.created_at)),
            tone: StepTone::Plain,
            parts: vec![text(sentence)],
            full: None,
        });
    }
    if let Some(sentence) = crate::fallback::format_task_override_run_sentence(run, adapter) {
        steps.push(Step {
            key: format!("{}:override", run.id),
            at: Some(run.started_at.unwrap_or(run.created_at)),
            tone: StepTone::Plain,
            parts: vec![text(sentence)],
            full: None,
        });
    }
    let ending = if live {
        None
    } else {
        end_step(&input, &described, described.said_something)
    };
    let pending = described.pending;
    steps.extend(described.steps);
    if let Some((step, message)) = ending {
        if let Some(message) = message {
            steps.push(message);
        }
        steps.push(step);
    }
    if run.status == RunStatus::Running {
        steps.push(pending.unwrap_or(Step {
            key: format!("{}:working", run.id),
            at: None,
            tone: StepTone::Live,
            parts: vec![text("Working.")],
            full: None,
        }));
    }
    steps
}

pub fn what_happened(input: &WhatHappenedInput<'_>) -> WhatHappened {
    let mut rows: Vec<(Step, u32)> = Vec::new();
    let mut order = 0u32;
    let mut add = |step: Step| {
        order += 1;
        rows.push((step, order));
    };
    let request_owned;
    let request = if let Some(inv) = input.task.invocation.as_ref() {
        let (badge, args) = crate::slash::format_invocation_user_text(inv);
        let head = match args.as_deref() {
            Some(a) => format!("{badge} {a}"),
            None => badge,
        };
        let desc = input.task.description.trim();
        // Retain an independently authored task description alongside the invocation badge
        // (never replacing it with raw expanded skill Markdown). Joining on the first line ensures
        // the summary line shows both the badge and description immediately, while longer or
        // multi-line descriptions remain expandable via `step.full`.
        request_owned = if !desc.is_empty() && Some(desc) != args.as_deref() {
            format!("{head} — {desc}")
        } else {
            head
        };
        request_owned.as_str()
    } else if input.task.description.trim().is_empty() {
        input.task.title.trim()
    } else {
        input.task.description.trim()
    };
    if let Some(message) = message_step(input.task.created_at, request, "request".into()) {
        let mut parts = vec![strong("You"), text(" wrote: ")];
        parts.extend(message.parts);
        add(Step { parts, ..message });
    }
    for comment in input.comments {
        if matches!(comment.author, zerohead_core::Actor::System)
            && (comment.body.starts_with("Run failed: ")
                || comment.body.starts_with("Run timed out: "))
        {
            continue;
        }
        let body_owned;
        let display_body = if let Some(inv) = comment.invocation.as_ref() {
            let (badge, args) = crate::slash::format_invocation_user_text(inv);
            body_owned = match args {
                Some(a) => format!("{badge} {a}"),
                None => badge,
            };
            body_owned.as_str()
        } else {
            comment.body.as_str()
        };
        let Some(message) = message_step(
            comment.created_at,
            display_body,
            format!("comment:{}", comment.id),
        ) else {
            continue;
        };
        let who = match &comment.author {
            zerohead_core::Actor::User => Some("You".to_owned()),
            zerohead_core::Actor::System => None,
            zerohead_core::Actor::Agent(_) => Some((input.name_of)(&comment.author.to_string())),
        };
        let parts = if let Some(who) = who {
            let verb = if matches!(comment.author, zerohead_core::Actor::User) {
                " wrote: "
            } else {
                " commented: "
            };
            let mut parts = vec![strong(who), text(verb)];
            parts.extend(message.parts);
            parts
        } else {
            message.parts
        };
        add(Step { parts, ..message });
    }
    for approval in input.approvals {
        let title = shorten(
            approval.title.trim().trim_end_matches(['.', '!', '?', '…']),
            100,
        );
        let mut parts = vec![text(format!("Asked you to approve: {title}."))];
        if approval.status == ApprovalStatus::Pending {
            parts.push(text(" Waiting for you."));
        }
        add(Step {
            key: format!("approval:{}", approval.id),
            at: Some(approval.created_at),
            tone: if approval.status == ApprovalStatus::Pending {
                StepTone::You
            } else {
                StepTone::Plain
            },
            parts,
            full: None,
        });
        if approval.status != ApprovalStatus::Pending
            && let Some(decided_at) = approval.decided_at
        {
            let sentence: String = match approval.status {
                ApprovalStatus::Approved => "You approved it.".into(),
                ApprovalStatus::Rejected => "You declined it.".into(),
                ApprovalStatus::Pending => "You decided it.".into(),
            };
            add(Step {
                key: format!("approval:{}:decided", approval.id),
                at: Some(decided_at),
                tone: StepTone::Plain,
                parts: vec![text(sentence)],
                full: None,
            });
        }
    }
    let mut changed = Vec::new();
    let mut pages: Vec<PageRef> = Vec::new();
    let mut runs = input.runs.iter().collect::<Vec<_>>();
    runs.sort_by_key(|run| run.run.created_at);
    for run_input in runs {
        let run = run_input.run;
        let live = matches!(run.status, RunStatus::Running | RunStatus::Queued);
        let mut context = input.context.clone();
        context.adapter = run_input.adapter;
        let described = describe_run(
            run_input.entries,
            &context,
            &DescribeOptions {
                live,
                key_prefix: format!("{}:", run.id),
                leave_out: vec![Kind::TaskComment, Kind::ApprovalRequest],
            },
        );
        if run.status == RunStatus::Queued {
            add(Step {
                key: format!("{}:start", run.id),
                at: Some(run.created_at),
                tone: StepTone::Plain,
                parts: vec![text(format!(
                    "{} is waiting to start.",
                    run_input.agent_name
                ))],
                full: None,
            });
        } else {
            add(Step {
                key: format!("{}:start", run.id),
                at: Some(run.started_at.unwrap_or(run.created_at)),
                tone: StepTone::Plain,
                parts: vec![
                    strong(run_input.agent_name.clone()),
                    text(" started working."),
                ],
                full: None,
            });
        }
        let ending = if live {
            None
        } else {
            end_step(run_input, &described, described.said_something)
        };
        let pending = described.pending;
        for step in described.steps {
            add(step);
        }
        if let Some((step, message)) = ending {
            if let Some(message) = message {
                add(message);
            }
            add(step);
        }
        if run.status == RunStatus::Running {
            add(pending.unwrap_or(Step {
                key: format!("{}:working", run.id),
                at: None,
                tone: StepTone::Live,
                parts: vec![text("Working.")],
                full: None,
            }));
        }
        for file in described.changed {
            if !changed.contains(&file) {
                changed.push(file);
            }
        }
        for page in described.pages {
            if !pages.iter().any(|known| known.path == page.path) {
                pages.push(page);
            }
        }
    }
    rows.sort_by(|left, right| {
        let left_at = left.0.at.unwrap_or(i64::MAX);
        let right_at = right.0.at.unwrap_or(i64::MAX);
        left_at.cmp(&right_at).then(left.1.cmp(&right.1))
    });
    WhatHappened {
        steps: rows.into_iter().map(|(step, _)| step).collect(),
        changed_files: changed,
        pages_read: pages,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::{Actor, AgentId, CommentId, RunId, RunOutcome, TaskId};

    const BASE: i64 = 1_764_496_800_000; // placeholder; relative offsets matter
    const MIN: i64 = 60_000;

    fn entry(seq: u64, event: RunEvent) -> RunLogEntry {
        RunLogEntry {
            seq,
            at: BASE + i64::try_from(seq).unwrap() * MIN,
            event,
        }
    }

    fn call(name: &str, summary: &str) -> RunEvent {
        RunEvent::ToolCall {
            name: name.into(),
            summary: summary.into(),
        }
    }

    fn result(name: &str) -> RunEvent {
        RunEvent::ToolResult {
            name: name.into(),
            ok: true,
            summary: String::new(),
        }
    }

    fn answered(events: Vec<RunEvent>) -> Vec<RunLogEntry> {
        let mut out = Vec::new();
        for (index, event) in events.iter().enumerate() {
            out.push(event.clone());
            if let RunEvent::ToolCall { name, .. } = event {
                let next_is_result = events.get(index + 1).is_some_and(|next| {
                    matches!(next, RunEvent::ToolResult { name: result_name, .. } if result_name == name)
                });
                if !next_is_result {
                    out.push(result(name));
                }
            }
        }
        out.into_iter()
            .enumerate()
            .map(|(index, event)| entry(u64::try_from(index).unwrap() + 1, event))
            .collect()
    }

    fn said(events: Vec<RunEvent>) -> Vec<String> {
        describe_run(
            Some(&answered(events)),
            &SayContext::default(),
            &DescribeOptions::default(),
        )
        .steps
        .iter()
        .map(step_text)
        .collect()
    }

    #[test]
    fn says_each_kind_of_call_and_hides_secrets() {
        let lines = said(vec![
            call("Read", "/work/site/src/auth/session.rs"),
            call("Grep", "session"),
            call("mcp__zerohead__memory_read", "knowledge/login-flow.md"),
            call("Bash", "cargo test -p zerohead-server"),
            call("Bash", "pnpm --dir web build"),
            call("Bash", "git status --short"),
            call("WebFetch", "https://example.com/docs/page"),
            call("mcp__zerohead__x_github_list_pull_requests", "{}"),
        ]);
        assert_eq!(
            lines,
            vec![
                "Read src/auth/session.rs.",
                "Searched the code for session.",
                "Read the memory page Login flow.",
                "Ran the tests.",
                "Built the project.",
                "Ran git status --short.",
                "Read the web page example.com.",
                "Asked Github to list pull requests.",
            ]
        );

        let value = ["made", "up", "123"].join("");
        let hidden = said(vec![call(
            "Bash",
            &format!("API_TOKEN={value} ./deploy.sh"),
        )]);
        assert_eq!(hidden, vec!["Ran API_TOKEN=… ./deploy.sh."]);
        assert!(!hidden[0].contains(&value));
        let bearer = said(vec![call("Bash", &format!("echo Bearer {value} ok"))]);
        assert!(!bearer[0].contains(&value));
    }

    #[test]
    fn folds_files_and_says_a_failed_run_once() {
        let task = sample_task();
        let run = sample_run(RunStatus::Succeeded, Some(3_800_000), None);
        let entries = answered(vec![
            RunEvent::Text {
                text: "Reading the task.".into(),
            },
            call("Edit", "src/auth/session.rs"),
            call("Edit", "src/auth/redirect.rs"),
            call("Bash", "cargo test"),
            RunEvent::Text {
                text: "All 14 tests pass.".into(),
            },
            RunEvent::Finished {
                outcome: RunOutcome::Succeeded,
                exit_code: Some(0),
                result_text: None,
                error: None,
            },
        ]);
        let history = what_happened(&WhatHappenedInput {
            task: &task,
            comments: &[],
            runs: vec![RunInput {
                run: &run,
                agent_name: "Ada".into(),
                adapter: Some(AdapterKind::ClaudeCode),
                entries: Some(&entries),
            }],
            approvals: &[],
            name_of: &|_| "Ada".into(),
            context: SayContext::default(),
            now: BASE,
        });
        let lines: Vec<_> = history.steps.iter().map(step_text).collect();
        assert_eq!(
            lines[0],
            "You wrote: The login redirect loops when the session cookie has expired. Fix it and add a test."
        );
        assert!(
            lines
                .iter()
                .any(|line| line == "Changed 2 files: src/auth/session.rs, src/auth/redirect.rs.")
        );
        assert!(lines.iter().any(|line| line == "Ran the tests."));
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Finished. Cost $0.38.")
        );
        assert_eq!(
            history.changed_files,
            vec![
                "src/auth/session.rs".to_owned(),
                "src/auth/redirect.rs".into()
            ]
        );
    }

    #[test]
    fn failed_ending_hides_output_and_skips_the_engine_note() {
        let task = sample_task();
        let run = sample_run(
            RunStatus::Failed,
            None,
            Some("exited with code 1: no space left".into()),
        );
        let comment = TaskComment {
            id: CommentId::from("s1"),
            task_id: task.id.clone(),
            author: Actor::System,
            body: "Run failed: exited with code 1. It will not be retried automatically.".into(),
            invocation: None,
            created_at: BASE,
        };
        let history = what_happened(&WhatHappenedInput {
            task: &task,
            comments: std::slice::from_ref(&comment),
            runs: vec![RunInput {
                run: &run,
                agent_name: "Ada".into(),
                adapter: Some(AdapterKind::ClaudeCode),
                entries: None,
            }],
            approvals: &[],
            name_of: &|_| "Ada".into(),
            context: SayContext::default(),
            now: BASE,
        });
        let lines: Vec<_> = history.steps.iter().map(step_text).collect();
        assert_eq!(
            lines
                .iter()
                .filter(|line| line.to_lowercase().contains("exited with code 1"))
                .count(),
            1
        );
        assert!(lines.iter().any(|line| {
            line == "Failed. Exited with code 1. It will not be retried automatically."
        }));
    }

    #[test]
    fn the_engine_note_on_a_task_it_marked_done_is_said_after_the_run() {
        let task = sample_task();
        let run = sample_run(RunStatus::Succeeded, None, None);
        let comment = TaskComment {
            id: CommentId::from("s1"),
            task_id: task.id.clone(),
            author: Actor::System,
            body: "Marked done: the run finished and nothing was left to do.".into(),
            invocation: None,
            // What the engine writes: one millisecond after the run's end. A note in the same
            // millisecond would be said above "Finished.".
            created_at: run.finished_at.unwrap_or(BASE) + 1,
        };
        let history = what_happened(&WhatHappenedInput {
            task: &task,
            comments: std::slice::from_ref(&comment),
            runs: vec![RunInput {
                run: &run,
                agent_name: "Ada".into(),
                adapter: Some(AdapterKind::ClaudeCode),
                entries: None,
            }],
            approvals: &[],
            name_of: &|_| "Ada".into(),
            context: SayContext::default(),
            now: BASE,
        });
        let lines: Vec<_> = history.steps.iter().map(step_text).collect();
        assert_eq!(
            lines.last().map(String::as_str),
            Some("Marked done: the run finished and nothing was left to do.")
        );
    }

    fn sample_task() -> Task {
        Task {
            id: TaskId::from("task-1"),
            number: 1,
            title: "Fix the login redirect".into(),
            description: "The login redirect loops when the session cookie has expired. Fix it and add a test.".into(),
            status: zerohead_core::TaskStatus::InProgress,
            kind: zerohead_core::TaskKind::Work,
            priority: zerohead_core::TaskPriority::Medium,
            project_id: None,
            assignee_agent_id: Some(AgentId::from("agent-1")),
            assignee_team_id: None,
            asked_agent_id: None,
            parent_task_id: None,
            created_by: Actor::User,
            checkout_run_id: None,
            status_version: 1,
            blocked_by: vec![],
            last_message_at: None,
            promoted_from_task_id: None,
            workspace_mode: None,
            worktree: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            created_at: BASE,
            updated_at: BASE,
            invoked_skill_path: None,
            invocation: None,
        }
    }

    fn sample_run(status: RunStatus, cost: Option<i64>, error: Option<String>) -> Run {
        Run {
            id: RunId::from("run-1"),
            agent_id: AgentId::from("agent-1"),
            task_id: Some(TaskId::from("task-1")),
            status,
            started_at: Some(BASE),
            finished_at: Some(BASE + MIN),
            exit_code: Some(0),
            error,
            session_id: None,
            result_text: None,
            input_tokens: None,
            output_tokens: None,
            cost_e7: cost,
            estimated_cost_e7: None,
            seen_at: None,
            effective_adapter: None,
            effective_model: None,
            effective_effort: None,
            model_source: None,
            fallback_reason: None,
            fallback_index: None,
            worktree_branch: None,
            created_at: BASE,
            updated_at: BASE + MIN,
        }
    }

    #[test]
    fn run_page_says_working_while_it_runs_and_failed_when_it_stops() {
        let running = sample_run(RunStatus::Running, None, None);
        let text = run_page_steps(&running, "Ada", None, None, &SayContext::default())
            .iter()
            .map(step_text)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Ada started working."), "{text}");
        assert!(text.contains("Working."), "{text}");

        let failed = sample_run(RunStatus::Failed, None, None);
        let text = run_page_steps(&failed, "Ada", None, None, &SayContext::default())
            .iter()
            .map(step_text)
            .collect::<Vec<_>>()
            .join(" ");
        assert!(text.contains("Failed."), "{text}");
        assert!(
            text.contains("It will not be retried automatically."),
            "{text}"
        );
    }

    fn log_of(events: Vec<RunEvent>) -> Vec<RunLogEntry> {
        events
            .into_iter()
            .enumerate()
            .map(|(index, event)| entry(u64::try_from(index).unwrap() + 1, event))
            .collect()
    }

    fn described(events: Vec<RunEvent>, live: bool) -> RunSteps {
        let entries = log_of(events);
        describe_run(
            Some(&entries),
            &SayContext::default(),
            &DescribeOptions {
                live,
                ..DescribeOptions::default()
            },
        )
    }

    fn step_lines(steps: &RunSteps) -> Vec<String> {
        steps.steps.iter().map(step_text).collect()
    }

    /// A made-up value, joined at run time so no source line looks like a real secret.
    fn made_up() -> String {
        ["made", "up", "123"].join("")
    }

    #[test]
    fn shell_wrappers_unwrap_before_the_secret_is_hidden() {
        let value = made_up();
        let zsh = format!("/usr/bin/zsh -lc 'API_TOKEN={value} ./deploy.sh'");
        let bash = format!("/bin/bash -c \"API_TOKEN={value} ./deploy.sh\"");
        let pwsh =
            format!("C:\\Windows\\System32\\pwsh.exe -Command 'API_TOKEN={value} ./deploy.sh'");
        for command in [zsh, bash, pwsh] {
            let lines = said(vec![call("Bash", &command)]);
            let line = lines.first().map(String::as_str).unwrap_or("");
            assert!(
                !line.contains(&value),
                "secret leaked from {command:?} as {line:?}"
            );
            assert!(
                line.contains("API_TOKEN=…"),
                "assignment name missing from {line:?}"
            );
        }
        let echo = format!("echo /bin/sh -c 'API_TOKEN={value}'");
        let lines = said(vec![call("Bash", &echo)]);
        let line = &lines[0];
        assert!(!line.contains(&value), "{line}");
        assert!(
            line.starts_with("Ran echo "),
            "a shell that is not the first word must stay a command, got {line}"
        );
    }

    #[test]
    fn a_shell_wrapped_test_command_is_the_tests() {
        let line = said(vec![call(
            "Bash",
            "/usr/bin/zsh -lc 'cd app && npm run test:unit'",
        )]);
        assert_eq!(line, vec!["Ran the tests."]);
    }

    #[test]
    fn an_empty_tool_result_answers_the_oldest_pending_call() {
        let steps = described(
            vec![
                call("Read", "a.rs"),
                RunEvent::ToolResult {
                    name: String::new(),
                    ok: true,
                    summary: String::new(),
                },
            ],
            false,
        );
        assert_eq!(step_lines(&steps), vec!["Read a.rs."]);
    }

    #[test]
    fn parallel_results_pair_with_the_oldest_unanswered_call() {
        let steps = described(
            vec![
                call("Read", "a.rs"),
                result("Read"),
                call("Read", "b.rs"),
                call("Read", "c.rs"),
                result("Read"),
            ],
            false,
        );
        assert_eq!(
            step_lines(&steps),
            vec![
                "Read 2 files: a.rs, b.rs.".to_owned(),
                "Started reading c.rs. It did not finish.".to_owned(),
            ]
        );
    }

    #[test]
    fn a_live_run_does_not_say_started_for_a_call_still_going() {
        let steps = described(
            vec![
                call("Edit", "src/a.rs"),
                call("Read", "src/b.rs"),
                result("Read"),
                call("Bash", "cargo test"),
            ],
            true,
        );
        assert_eq!(
            step_lines(&steps),
            vec!["Changing src/a.rs.".to_owned(), "Read src/b.rs.".to_owned()]
        );
        assert_eq!(
            steps.pending.as_ref().map(step_text).as_deref(),
            Some("Running the tests.")
        );
        assert!(
            step_lines(&steps)
                .iter()
                .all(|line| !line.contains("Started")),
            "{:?}",
            step_lines(&steps)
        );
    }

    #[test]
    fn repeated_separators_in_a_page_title_collapse() {
        let entries = log_of(vec![
            call("mcp__zerohead__memory_read", "decisions/b--c.md"),
            result("mcp__zerohead__memory_read"),
        ]);
        let described = describe_run(
            Some(&entries),
            &SayContext::default(),
            &DescribeOptions::default(),
        );
        assert_eq!(
            described
                .pages
                .iter()
                .map(|page| page.title.clone())
                .collect::<Vec<_>>(),
            vec!["B c".to_owned()]
        );
    }

    #[test]
    fn a_timeout_is_found_anywhere_in_the_error() {
        let task = sample_task();
        let run = sample_run(
            RunStatus::TimedOut,
            None,
            Some("worker timed out after 600 s while writing".into()),
        );
        let history = what_happened(&WhatHappenedInput {
            task: &task,
            comments: &[],
            runs: vec![RunInput {
                run: &run,
                agent_name: "Ada".into(),
                adapter: None,
                entries: None,
            }],
            approvals: &[],
            name_of: &|_| "Ada".into(),
            context: SayContext::default(),
            now: BASE,
        });
        let lines: Vec<_> = history.steps.iter().map(step_text).collect();
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("Timed out after 10 minutes.")),
            "{lines:?}"
        );
    }

    #[test]
    fn a_bare_exit_code_is_said_whole_and_a_colon_needs_a_tail() {
        let task = sample_task();
        let bare = sample_run(RunStatus::Failed, None, Some("exited with code 1".into()));
        let history = what_happened(&WhatHappenedInput {
            task: &task,
            comments: &[],
            runs: vec![RunInput {
                run: &bare,
                agent_name: "Ada".into(),
                adapter: None,
                entries: None,
            }],
            approvals: &[],
            name_of: &|_| "Ada".into(),
            context: SayContext::default(),
            now: BASE,
        });
        let end_step = history.steps.last().expect("an ending");
        let end = step_text(end_step);
        assert!(
            end.contains("Exited with code 1."),
            "a bare exit code is its own sentence, got {end}"
        );
        assert!(
            end_step.full.is_none(),
            "a bare exit code has no extra text"
        );

        let signal = sample_run(
            RunStatus::Failed,
            None,
            Some("killed by a signal: Segmentation fault".into()),
        );
        let history = what_happened(&WhatHappenedInput {
            task: &task,
            comments: &[],
            runs: vec![RunInput {
                run: &signal,
                agent_name: "Ada".into(),
                adapter: None,
                entries: None,
            }],
            approvals: &[],
            name_of: &|_| "Ada".into(),
            context: SayContext::default(),
            now: BASE,
        });
        let end = history.steps.last().unwrap();
        assert_eq!(
            step_text(end),
            "Failed. Killed by a signal. It will not be retried automatically."
        );
        assert!(
            end.full
                .as_deref()
                .is_some_and(|full| full.contains("Segmentation"))
        );
    }

    fn fixture_events(name: &str) -> Vec<RunEvent> {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../web/src/lib/fixtures/events")
            .join(name);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("{path:?}: {err}"));
        serde_json::from_str(&text).unwrap_or_else(|err| panic!("{name}: {err}"))
    }

    #[test]
    fn fixture_files_are_said_the_same_way_as_the_app() {
        let codex = said_fixture("codex-tool.json", None);
        assert_eq!(codex, vec!["Ran echo hi.".to_owned(), "done".to_owned()]);
        assert_eq!(
            said_fixture("claude-tool.json", None),
            vec!["Ran echo hi.".to_owned(), "done".to_owned()]
        );
        assert_eq!(
            said_fixture("claude-text.json", None),
            vec!["ok".to_owned()]
        );
        assert_eq!(
            said_fixture("cursor-docs.json", None),
            vec![
                "I'll read the README.md file".to_owned(),
                "Read README.md.".to_owned(),
                "Based on the README, I'll create a summary".to_owned(),
                "Changed summary.txt.".to_owned(),
                "Done! I've created the summary in summary.txt".to_owned(),
            ]
        );
        assert_eq!(
            said_fixture("cursor-mcp.json", None),
            vec![
                "Commented on the task.".to_owned(),
                "Ran rm -rf /. It did not work.".to_owned(),
                "Changed /etc/x. It did not work.".to_owned(),
            ]
        );
        assert_eq!(
            said_fixture("cursor-unknown.json", None),
            vec!["not json at all {".to_owned()]
        );
        assert_eq!(
            said_fixture("cursor-error.json", None),
            vec!["Starting".to_owned()]
        );
        assert_eq!(
            said_fixture("pi-tool.json", Some(AdapterKind::Pi)),
            vec!["Ran ls -la.".to_owned()]
        );
        assert_eq!(
            said_fixture("pi-pieces.json", Some(AdapterKind::Pi)),
            vec!["Hello".to_owned()]
        );
    }

    #[test]
    fn raw_log_and_quoted_commands_never_leak_secrets_and_pwsh_checks_flag_boundary() {
        let value = made_up();

        // Raw log redaction must hide secrets even inside shell-wrapped single quotes
        // where the opening quote is attached to the assignment token.
        let raw_zsh = format!("/usr/bin/zsh -lc 'API_TOKEN={value} ./deploy.sh'");
        let redacted_raw = redact_line(&raw_zsh);
        assert!(
            !redacted_raw.contains(&value),
            "raw log leaked secret: {redacted_raw:?}"
        );
        assert!(redacted_raw.contains("API_TOKEN=…"), "{redacted_raw:?}");

        // Shell not in first word: not unwrapped, yet secret inside quotes must still be hidden.
        let echo_multi = format!("echo /bin/sh -c 'API_TOKEN={value} ./deploy.sh'");
        let line = &said(vec![call("Bash", &echo_multi)])[0];
        assert!(
            !line.contains(&value),
            "quoted command leaked secret: {line:?}"
        );
        assert!(line.starts_with("Ran echo "), "{line:?}");

        // Quoted Bearer and secret flags with underscores.
        let quoted_bearer = format!("echo 'Bearer {value}'");
        assert!(!said(vec![call("Bash", &quoted_bearer)])[0].contains(&value));
        let underscore_flags = format!("tool --api_key={value} --access_token={value}");
        let line = &said(vec![call("Bash", &underscore_flags)])[0];
        assert!(!line.contains(&value), "{line:?}");
        assert!(line.contains("--api_key=…"), "{line:?}");

        // Mixed-case Pwsh.Exe with leading -NoProfile before -Command.
        let pwsh_noprofile = format!(
            "C:\\Program Files\\PowerShell\\7\\Pwsh.Exe -NoProfile -Command 'API_TOKEN={value} ./deploy.sh'"
        );
        let line = &said(vec![call("Bash", &pwsh_noprofile)])[0];
        assert!(!line.contains(&value), "{line:?}");
        assert!(line.contains("API_TOKEN=…"), "{line:?}");

        // `-configuration` must not be mistaken for `-c`.
        let pwsh_other_flag = "pwsh -configuration 'echo hi'";
        let line = &said(vec![call("Bash", pwsh_other_flag)])[0];
        assert!(
            line.starts_with("Ran pwsh -configuration"),
            "pwsh -configuration should not unwrap, got {line:?}"
        );
    }

    #[test]
    fn empty_tool_result_records_failure_and_changed_files() {
        let failed = described(
            vec![
                call("Read", "missing.rs"),
                RunEvent::ToolResult {
                    name: String::new(),
                    ok: false,
                    summary: "ENOENT".into(),
                },
            ],
            false,
        );
        assert_eq!(
            step_lines(&failed),
            vec!["Read missing.rs. It did not work.".to_owned()]
        );
        assert_eq!(failed.steps[0].tone, StepTone::Failed);

        let edited = described(
            vec![
                call("Edit", "src/a.rs"),
                RunEvent::ToolResult {
                    name: String::new(),
                    ok: true,
                    summary: String::new(),
                },
                call("Edit", "src/b.rs"),
                RunEvent::ToolResult {
                    name: String::new(),
                    ok: true,
                    summary: String::new(),
                },
            ],
            false,
        );
        assert_eq!(
            step_lines(&edited),
            vec!["Changed 2 files: src/a.rs, src/b.rs.".to_owned()]
        );
        assert_eq!(edited.changed, vec!["src/a.rs", "src/b.rs"]);
    }

    #[test]
    fn timeout_finds_matching_clause_after_earlier_phrase() {
        let task = sample_task();
        let run = sample_run(
            RunStatus::TimedOut,
            None,
            Some("timed out after a while; timed out after 600 s".into()),
        );
        let history = what_happened(&WhatHappenedInput {
            task: &task,
            comments: &[],
            runs: vec![RunInput {
                run: &run,
                agent_name: "Ada".into(),
                adapter: None,
                entries: None,
            }],
            approvals: &[],
            name_of: &|_| "Ada".into(),
            context: SayContext::default(),
            now: BASE,
        });
        let lines: Vec<_> = history.steps.iter().map(step_text).collect();
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("Timed out after 10 minutes.")),
            "{lines:?}"
        );
    }

    #[test]
    fn web_parity_covers_adapters_commands_folding_and_history() {
        // Pi merges pieces across usage events; Claude Code keeps them separate.
        let pieces = log_of(vec![
            RunEvent::Text {
                text: "Found ".into(),
            },
            RunEvent::Usage {
                input_tokens: 1,
                output_tokens: 1,
                cost_e7: None,
            },
            RunEvent::Text {
                text: "the cause".into(),
            },
            RunEvent::Text {
                text: " of it.".into(),
            },
        ]);
        let pi_steps: Vec<_> = describe_run(
            Some(&pieces),
            &SayContext {
                adapter: Some(AdapterKind::Pi),
                ..SayContext::default()
            },
            &DescribeOptions::default(),
        )
        .steps
        .iter()
        .map(step_text)
        .collect();
        assert_eq!(pi_steps, vec!["Found the cause of it."]);
        let claude_steps: Vec<_> = describe_run(
            Some(&pieces),
            &SayContext {
                adapter: Some(AdapterKind::ClaudeCode),
                ..SayContext::default()
            },
            &DescribeOptions::default(),
        )
        .steps
        .iter()
        .map(step_text)
        .collect();
        assert_eq!(claude_steps, vec!["Found", "the cause", "of it."]);

        // Process adapter joins lines into one message and keeps full text.
        let proc_log = log_of(vec![
            RunEvent::Text {
                text: "Checking the server".into(),
            },
            RunEvent::Text {
                text: String::new(),
            },
            RunEvent::Text {
                text: "All fine".into(),
            },
        ]);
        let proc_steps = describe_run(
            Some(&proc_log),
            &SayContext {
                adapter: Some(AdapterKind::Process),
                ..SayContext::default()
            },
            &DescribeOptions::default(),
        )
        .steps;
        assert_eq!(proc_steps.len(), 1);
        assert_eq!(step_text(&proc_steps[0]), "Checking the server");
        assert_eq!(
            proc_steps[0].full.as_deref(),
            Some("Checking the server\n\nAll fine")
        );

        // Windows and Unix short_path parity.
        assert_eq!(
            short_path("C:\\work\\site\\src\\a.rs", Some("C:\\work\\site")),
            "src/a.rs"
        );
        assert_eq!(
            short_path("/home/ada/code/site/src/a.rs", None),
            "site/src/a.rs"
        );

        // Codex file_change splits paths; orphan ToolResult says "Changed a file."
        let fc = describe_run(
            Some(&log_of(vec![
                call("file_change", "src/a.rs, src/b.rs"),
                result("file_change"),
            ])),
            &SayContext {
                adapter: Some(AdapterKind::Codex),
                ..SayContext::default()
            },
            &DescribeOptions::default(),
        );
        assert_eq!(fc.changed, vec!["src/a.rs", "src/b.rs"]);
        assert_eq!(
            step_lines(&described(vec![result("file_change")], false)),
            vec!["Changed a file."]
        );

        // Task creation folds and counts the rest.
        let five_tasks: Vec<_> = ["a", "b", "c", "d", "e"]
            .into_iter()
            .flat_map(|t| {
                [
                    call("mcp__zerohead__task_create", t),
                    result("mcp__zerohead__task_create"),
                ]
            })
            .collect();
        assert_eq!(
            step_lines(&described(five_tasks, false)),
            vec!["Created 5 tasks: a, b, c and 2 more."]
        );

        // latest_step_sentence matches web latestStep.
        assert_eq!(
            latest_step_sentence(
                &log_of(vec![call(
                    "mcp__zerohead__memory_read",
                    "knowledge/refund-policy.md"
                )]),
                &SayContext::default()
            ),
            "Reading the memory page Refund policy."
        );
        assert_eq!(
            latest_step_sentence(
                &log_of(vec![call("TodoWrite", "{}")]),
                &SayContext::default()
            ),
            "Working"
        );
    }

    fn said_fixture(name: &str, adapter: Option<AdapterKind>) -> Vec<String> {
        let entries = log_of(fixture_events(name));
        describe_run(
            Some(&entries),
            &SayContext {
                adapter,
                ..SayContext::default()
            },
            &DescribeOptions::default(),
        )
        .steps
        .iter()
        .map(step_text)
        .collect()
    }

    #[test]
    fn task_with_invocation_retains_independent_description_alongside_badge() {
        let mut task = sample_task();
        task.title = "/triage bug-42".into();
        task.description = "Check staging logs and reproduce with clean seed data.".into();
        task.invocation = Some(zerohead_core::SlashInvocation {
            kind: zerohead_core::SlashKind::Skill,
            execution_mode: zerohead_core::SlashExecutionMode::SkillExpansion,
            command: "/triage".into(),
            label: "triage".into(),
            surface: Some(zerohead_core::SlashSurface::Tasks),
            args: Some("bug-42".into()),
            skill_path: Some("skills/triage.md".into()),
            skill_scope: Some(zerohead_core::SkillScope::Company),
            scope_agent_id: None,
            harness: None,
        });
        let history = what_happened(&WhatHappenedInput {
            task: &task,
            comments: &[],
            runs: Vec::new(),
            approvals: &[],
            name_of: &|_| "Ada".into(),
            context: SayContext::default(),
            now: BASE,
        });
        let owner_entry = history
            .steps
            .iter()
            .map(step_text)
            .find(|line| line.contains("/triage"))
            .expect("expected owner step with invocation badge");
        assert!(owner_entry.contains("bug-42"), "{owner_entry}");
        assert!(
            owner_entry.contains("Check staging logs and reproduce with clean seed data."),
            "{owner_entry}"
        );
    }
}
