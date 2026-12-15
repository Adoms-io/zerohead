//! Zero-token model discovery for each agent harness, curated fallback catalogs, and Cursor
//! effort-variant resolution (`plan/30`).
//!
//! Every CLI probe runs with an 8-second hard timeout, a 512 KiB per-stream cap, and
//! `platform::kill_tree` on exit or timeout. No prompt is ever sent and no tokens are spent.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use zerohead_core::harness::ModelSource;
use zerohead_core::{AdapterKind, EffortLevel, HarnessModels, ModelOption, now_ms};

use crate::platform;

/// Hard timeout for every CLI model discovery probe.
pub const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(8);

/// Maximum bytes read from stdout or stderr during discovery.
pub const MAX_OUTPUT_BYTES: usize = 512 * 1024;

/// Output of a successful discovery parse before wrapping into [`HarnessModels`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredModels {
    pub account_note: Option<String>,
    pub cli_version: Option<String>,
    pub models: Vec<ModelOption>,
}

/// Discovers the models available to `kind` at `program`. Never sends a prompt or spends tokens.
/// Returns `Ok(DiscoveredModels)` when the CLI returned at least one model, or `Err(problem)`
/// with secrets scrubbed.
pub async fn discover(kind: AdapterKind, program: &Path) -> Result<DiscoveredModels, String> {
    let result = match kind {
        AdapterKind::ClaudeCode => discover_claude(program).await,
        AdapterKind::Codex => discover_codex(program).await,
        AdapterKind::Cursor => discover_cursor(program).await,
        AdapterKind::Opencode => discover_opencode(program).await,
        AdapterKind::Pi => discover_pi(program).await,
        AdapterKind::Antigravity => discover_antigravity(program).await,
        AdapterKind::Http | AdapterKind::Process => {
            Err("this adapter has no model catalog".to_owned())
        }
    };
    result.map_err(|err| scrub_secrets(&err))
}

/// Scrubs credential-like substrings (`sk-...`, `uak_...`, `ak_...`, bearer tokens, JWTs) from
/// error/diagnostic text before it is persisted or sent to clients.
pub fn scrub_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        let rest = &text[idx..];
        if let Some(skip) = match_bearer_token(rest) {
            out.push_str("Bearer [redacted]");
            advance_bytes(&mut chars, idx + skip);
            continue;
        }
        if is_token_boundary(text, idx)
            && let Some(skip) = match_secret_prefix(rest)
        {
            out.push_str("[redacted]");
            advance_bytes(&mut chars, idx + skip);
            continue;
        }
        out.push(ch);
    }
    out
}

fn is_token_boundary(text: &str, idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    text[..idx]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
}

fn match_bearer_token(rest: &str) -> Option<usize> {
    let prefix = rest.get(..7)?;
    if !prefix.eq_ignore_ascii_case("bearer ") {
        return None;
    }
    let after = &rest[7..];
    let token_len = after
        .bytes()
        .take_while(|b| !b.is_ascii_whitespace() && *b != b'"' && *b != b'\'' && *b != b',')
        .count();
    if token_len >= 8 {
        Some(7 + token_len)
    } else {
        None
    }
}

fn match_secret_prefix(rest: &str) -> Option<usize> {
    const PREFIXES: [&str; 5] = ["sk-", "uak_", "ak_", "ghp_", "eyJ"];
    let matched = PREFIXES.iter().find(|p| rest.starts_with(**p))?;
    let token_len = rest
        .bytes()
        .take_while(|b| {
            b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
        })
        .count();
    if token_len >= matched.len() + 6 {
        Some(token_len)
    } else {
        None
    }
}

fn advance_bytes(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>, target_idx: usize) {
    while let Some(&(next_idx, _)) = chars.peek() {
        if next_idx < target_idx {
            chars.next();
        } else {
            break;
        }
    }
}

/// Keeps only plain-English subscription/tier labels; never returns an email, token, or UUID.
pub fn sanitize_account_note(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.contains('@')
        || lower.contains("sk-")
        || lower.contains("uak_")
        || lower.contains("ak_")
        || lower.contains("bearer ")
        || trimmed.contains('\n')
        || trimmed.contains('\r')
    {
        return None;
    }
    Some(trimmed.to_owned())
}

// ---------------------------------------------------------------------------
// Subprocess helpers (8s timeout, 512 KiB cap, kill_tree)
// ---------------------------------------------------------------------------

struct Captured {
    status: std::process::ExitStatus,
    stdout: String,
    stderr: String,
}

async fn read_capped(pipe: Option<impl AsyncRead + Unpin>) -> String {
    let Some(mut pipe) = pipe else {
        return String::new();
    };
    let mut bytes = Vec::new();
    let mut buf = [0u8; 8192];
    while let Ok(n) = pipe.read(&mut buf).await {
        if n == 0 {
            break;
        }
        if bytes.len() < MAX_OUTPUT_BYTES {
            let take = (MAX_OUTPUT_BYTES - bytes.len()).min(n);
            bytes.extend_from_slice(&buf[..take]);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

async fn run_capture(
    program: &Path,
    args: &[&str],
    env_set: &[(&str, &str)],
    env_remove: &[&str],
    limit: Duration,
) -> Result<Captured, String> {
    const HINT: &str = "the program can no longer be found";
    let probe_dir = tempfile::Builder::new()
        .prefix("zerohead-probe-")
        .tempdir()
        .map_err(|e| format!("could not create temporary probe directory: {e}"))?;
    let shown = program.to_string_lossy().into_owned();
    let mut command = platform::command(&shown, HINT).map_err(|e| e.to_string())?;
    command
        .args(args)
        .current_dir(probe_dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in env_remove {
        command.env_remove(key);
    }
    for (k, v) in env_set {
        command.env(k, v);
    }
    let mut child = platform::spawn(command).map_err(|e| format!("it did not start: {e}"))?;
    let out = child.stdout().take();
    let err = child.stderr().take();
    let readers = tokio::spawn(async move { (read_capped(out).await, read_capped(err).await) });
    let status = match tokio::time::timeout(limit, platform::wait(&mut child)).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            platform::kill_tree(&mut child);
            readers.abort();
            return Err(format!("it did not finish: {error}"));
        }
        Err(_) => {
            platform::kill_tree(&mut child);
            let _ = crate::process::reap_or_give_up(&mut child, Duration::from_secs(2)).await;
            readers.abort();
            return Err(format!(
                "model discovery took longer than {} seconds",
                limit.as_secs()
            ));
        }
    };
    platform::kill_tree(&mut child);
    let (stdout, stderr) = match tokio::time::timeout(Duration::from_secs(2), readers).await {
        Ok(Ok(said)) => said,
        _ => (String::new(), String::new()),
    };
    Ok(Captured {
        status,
        stdout,
        stderr,
    })
}

async fn run_stdio_exchange<F>(
    program: &Path,
    args: &[&str],
    stdin_lines: &[&str],
    mut is_done: F,
    limit: Duration,
) -> Result<(String, String), String>
where
    F: FnMut(&str) -> bool,
{
    const HINT: &str = "the program can no longer be found";
    let probe_dir = tempfile::Builder::new()
        .prefix("zerohead-probe-")
        .tempdir()
        .map_err(|e| format!("could not create temporary probe directory: {e}"))?;
    let shown = program.to_string_lossy().into_owned();
    let mut command = platform::command(&shown, HINT).map_err(|e| e.to_string())?;
    command
        .args(args)
        .current_dir(probe_dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = platform::spawn(command).map_err(|e| format!("it did not start: {e}"))?;
    let mut stdin = child
        .stdin()
        .take()
        .ok_or_else(|| "could not open stdin".to_owned())?;
    let stdout = child
        .stdout()
        .take()
        .ok_or_else(|| "could not open stdout".to_owned())?;
    let stderr = child.stderr().take();

    let err_task = tokio::spawn(async move { read_capped(stderr).await });

    let exchange = async {
        for line in stdin_lines {
            if stdin.write_all(line.as_bytes()).await.is_err()
                || stdin.write_all(b"\n").await.is_err()
            {
                break;
            }
        }
        let _ = stdin.flush().await;
        let mut reader = BufReader::new(stdout);
        let mut collected = String::new();
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => break,
                Ok(_) => {
                    if collected.len() + line.len() > MAX_OUTPUT_BYTES {
                        break;
                    }
                    collected.push_str(&line);
                    if is_done(&collected) {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        collected
    };

    let outcome = tokio::time::timeout(limit, exchange).await;
    platform::kill_tree(&mut child);
    let _ = crate::process::reap_or_give_up(&mut child, Duration::from_secs(2)).await;
    let stderr_text = match tokio::time::timeout(Duration::from_secs(1), err_task).await {
        Ok(Ok(s)) => s,
        _ => String::new(),
    };
    match outcome {
        Ok(stdout_text) => Ok((stdout_text, stderr_text)),
        Err(_) => Err(format!(
            "model discovery took longer than {} seconds",
            limit.as_secs()
        )),
    }
}

// ---------------------------------------------------------------------------
// 1. Claude Code
// ---------------------------------------------------------------------------

const CLAUDE_INIT_REQUEST: &str =
    r#"{"type":"control_request","request_id":"init-1","request":{"subtype":"initialize"}}"#;

async fn discover_claude(program: &Path) -> Result<DiscoveredModels, String> {
    let args = [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--no-session-persistence",
        "--permission-mode",
        "plan",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--setting-sources",
        "",
    ];
    let (stdout, stderr) = run_stdio_exchange(
        program,
        &args,
        &[CLAUDE_INIT_REQUEST],
        |buf| {
            buf.lines().any(|l| {
                serde_json::from_str::<Value>(l.trim())
                    .ok()
                    .and_then(|v| v.get("type")?.as_str().map(|t| t == "control_response"))
                    .unwrap_or(false)
            })
        },
        DISCOVERY_TIMEOUT,
    )
    .await?;
    parse_claude_initialize(&stdout).map_err(|why| append_stderr(why, &stderr))
}

/// Parses Claude Code's `initialize` `control_response` JSON (or JSONL stream containing it).
pub fn parse_claude_initialize(stdout: &str) -> Result<DiscoveredModels, String> {
    let control = find_claude_control_response(stdout)
        .ok_or_else(|| "Claude Code did not return an initialize response".to_owned())?;
    let resp = control
        .get("response")
        .and_then(|r| r.get("response"))
        .or_else(|| control.get("response"))
        .ok_or_else(|| "Claude Code initialize response was missing payload".to_owned())?;

    let cli_version = resp
        .get("claude_code_version")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let account_note = resp
        .get("account")
        .and_then(|a| a.get("subscriptionType"))
        .and_then(Value::as_str)
        .and_then(sanitize_account_note);

    let raw_models = resp
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| "Claude Code initialize response listed no models".to_owned())?;

    let default_resolved = raw_models
        .iter()
        .find(|m| m.get("value").and_then(Value::as_str) == Some("default"))
        .and_then(|m| m.get("resolvedModel").and_then(Value::as_str))
        .map(str::to_owned);

    let mut models = Vec::new();
    let mut marked_default = false;
    for raw in raw_models {
        let Some(value) = raw.get("value").and_then(Value::as_str) else {
            continue;
        };
        if value == "default" {
            continue;
        }
        let resolved_model = raw
            .get("resolvedModel")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let display = raw
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(value);
        let label = normalize_claude_label(display);
        let description = raw
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let secondary = raw
            .get("overflow")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let supports_effort = raw.get("supportsEffort").and_then(Value::as_bool);
        let effort_levels = if supports_effort == Some(false) {
            Vec::new()
        } else {
            parse_effort_array(raw.get("supportedEffortLevels"))
        };

        let is_default = !marked_default
            && !secondary
            && default_resolved
                .as_deref()
                .is_some_and(|def| resolved_model.as_deref() == Some(def) || value == def);
        if is_default {
            marked_default = true;
        }

        models.push(ModelOption {
            id: value.to_owned(),
            label,
            resolved_id: resolved_model.filter(|r| r != value),
            description,
            context_window: None,
            effort_levels,
            default_effort: None,
            effort_model_ids: BTreeMap::new(),
            is_default,
            secondary,
            subscription_note: None,
            source: ModelSource::Discovered,
        });
    }

    if models.is_empty() {
        return Err("Claude Code returned an empty model list".to_owned());
    }
    if !marked_default && let Some(first) = models.iter_mut().find(|m| !m.secondary) {
        first.is_default = true;
    }

    Ok(DiscoveredModels {
        account_note,
        cli_version,
        models,
    })
}

fn find_claude_control_response(stdout: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(stdout.trim())
        && v.get("type").and_then(Value::as_str) == Some("control_response")
    {
        return Some(v);
    }
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed)
            && v.get("type").and_then(Value::as_str) == Some("control_response")
        {
            return Some(v);
        }
    }
    None
}

fn normalize_claude_label(display: &str) -> String {
    let trimmed = display.trim();
    if trimmed.to_ascii_lowercase().starts_with("claude") {
        return trimmed.to_owned();
    }
    let first_word = trimmed.split_whitespace().next().unwrap_or("");
    if matches!(
        first_word.to_ascii_lowercase().as_str(),
        "opus" | "sonnet" | "haiku" | "fable"
    ) {
        format!("Claude {trimmed}")
    } else {
        trimmed.to_owned()
    }
}

fn parse_effort_array(value: Option<&Value>) -> Vec<EffortLevel> {
    let Some(arr) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut set = BTreeSet::new();
    for item in arr {
        if let Some(name) = item.as_str()
            && let Some(level) = EffortLevel::from_name(name)
        {
            set.insert(level);
        }
    }
    set.into_iter().collect()
}

// ---------------------------------------------------------------------------
// 2. Codex (`codex app-server`)
// ---------------------------------------------------------------------------

const CODEX_INIT_LINES: [&str; 4] = [
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"zerohead","version":"0.1.0"}}}"#,
    r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
    r#"{"jsonrpc":"2.0","id":2,"method":"account/read","params":{}}"#,
    r#"{"jsonrpc":"2.0","id":3,"method":"model/list","params":{"includeHidden":false}}"#,
];

async fn discover_codex(program: &Path) -> Result<DiscoveredModels, String> {
    let (stdout, stderr) = run_stdio_exchange(
        program,
        &["app-server"],
        &CODEX_INIT_LINES,
        |buf| {
            let mut has_account = false;
            let mut has_models = false;
            for line in buf.lines() {
                if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                    match v.get("id").and_then(Value::as_i64) {
                        Some(2) => has_account = true,
                        Some(3) => has_models = true,
                        _ => {}
                    }
                }
            }
            has_account && has_models
        },
        DISCOVERY_TIMEOUT,
    )
    .await?;
    parse_codex_app_server(&stdout).map_err(|why| append_stderr(why, &stderr))
}

/// Parses `codex app-server` JSON-RPC responses for `account/read` (id 2) and `model/list` (id 3).
pub fn parse_codex_app_server(stdout: &str) -> Result<DiscoveredModels, String> {
    let mut account_note = None;
    let mut models_payload: Option<Value> = None;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match v.get("id").and_then(Value::as_i64) {
            Some(2) => {
                if let Some(acc) = v.get("result").and_then(|r| r.get("account")) {
                    account_note = format_codex_account_note(acc);
                }
            }
            Some(3) => {
                models_payload = v.get("result").cloned();
            }
            _ => {}
        }
    }

    let result = models_payload
        .ok_or_else(|| "Codex app-server did not return a model/list response".to_owned())?;
    let data = result
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "Codex model/list response had no data array".to_owned())?;

    let mut models = Vec::new();
    for raw in data {
        let Some(id) = raw
            .get("model")
            .and_then(Value::as_str)
            .or_else(|| raw.get("id").and_then(Value::as_str))
        else {
            continue;
        };
        let label = raw
            .get("displayName")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| id.to_owned());
        let description = raw
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let is_default = raw
            .get("isDefault")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let secondary = raw.get("hidden").and_then(Value::as_bool).unwrap_or(false);
        let mut effort_set = BTreeSet::new();
        if let Some(arr) = raw
            .get("supportedReasoningEfforts")
            .and_then(Value::as_array)
        {
            for item in arr {
                let name = item
                    .get("reasoningEffort")
                    .and_then(Value::as_str)
                    .or_else(|| item.as_str());
                if let Some(level) = name.and_then(EffortLevel::from_name) {
                    effort_set.insert(level);
                }
            }
        }
        let default_effort = raw
            .get("defaultReasoningEffort")
            .and_then(Value::as_str)
            .and_then(EffortLevel::from_name);

        models.push(ModelOption {
            id: id.to_owned(),
            label,
            resolved_id: None,
            description,
            context_window: None,
            effort_levels: effort_set.into_iter().collect(),
            default_effort,
            effort_model_ids: BTreeMap::new(),
            is_default,
            secondary,
            subscription_note: None,
            source: ModelSource::Discovered,
        });
    }

    if models.is_empty() {
        return Err("Codex returned an empty model list".to_owned());
    }

    Ok(DiscoveredModels {
        account_note,
        cli_version: None,
        models,
    })
}

fn format_codex_account_note(account: &Value) -> Option<String> {
    let kind = account.get("type").and_then(Value::as_str).unwrap_or("");
    let plan = account.get("planType").and_then(Value::as_str);
    let label = match (kind.to_ascii_lowercase().as_str(), plan) {
        ("chatgpt", Some(plan)) if !plan.trim().is_empty() => {
            format!("ChatGPT {}", title_case_word(plan.trim()))
        }
        ("chatgpt", _) => "ChatGPT".to_owned(),
        ("apikey" | "api_key", _) => "OpenAI API key".to_owned(),
        (_, Some(plan)) if !plan.trim().is_empty() => title_case_word(plan.trim()),
        _ => return None,
    };
    sanitize_account_note(&label)
}

fn title_case_word(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase(),
    }
}

// ---------------------------------------------------------------------------
// 3. Cursor (`cursor-agent models` + `cursor-agent about` + effort folding)
// ---------------------------------------------------------------------------

async fn discover_cursor(program: &Path) -> Result<DiscoveredModels, String> {
    let models_cap = run_capture(program, &["models"], &[], &[], DISCOVERY_TIMEOUT).await?;
    if !models_cap.status.success() && models_cap.stdout.trim().is_empty() {
        return Err(append_stderr(
            "cursor-agent models failed".to_owned(),
            &models_cap.stderr,
        ));
    }
    let about_stdout = run_capture(program, &["about"], &[], &[], Duration::from_secs(4))
        .await
        .ok()
        .map(|c| c.stdout);
    parse_cursor_models(&models_cap.stdout, about_stdout.as_deref())
        .map_err(|why| append_stderr(why, &models_cap.stderr))
}

/// Parses `cursor-agent models` and optional `cursor-agent about`, folding sibling effort-suffixed
/// IDs into one [`ModelOption`] with `effort_model_ids` while keeping `-fast` and `-thinking`
/// families separate.
pub fn parse_cursor_models(
    models_stdout: &str,
    about_stdout: Option<&str>,
) -> Result<DiscoveredModels, String> {
    let account_note = about_stdout.and_then(parse_cursor_about_tier);

    struct RawEntry {
        id: String,
        label: String,
        is_default: bool,
    }

    let mut entries = Vec::new();
    for raw_line in models_stdout.lines() {
        let cleaned = strip_ansi_and_zwsp(raw_line);
        let line = cleaned.trim();
        if line.is_empty()
            || line.eq_ignore_ascii_case("available models")
            || line.starts_with("Tip:")
        {
            continue;
        }
        let Some((id_part, label_part)) = line.split_once(" - ") else {
            continue;
        };
        let id = id_part.trim();
        if id.is_empty() || id.contains(char::is_whitespace) {
            continue;
        }
        let (label, is_default) = strip_cursor_default_markers(label_part.trim());
        entries.push(RawEntry {
            id: id.to_owned(),
            label,
            is_default,
        });
    }

    if entries.is_empty() {
        return Err("Cursor returned no models".to_owned());
    }

    // Group entries by folded base ID, preserving first-seen order.
    struct Group {
        base_id: String,
        bare: Option<RawEntry>,
        variants: Vec<(EffortLevel, RawEntry)>,
        is_default: bool,
    }

    let mut order: Vec<String> = Vec::new();
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();

    for entry in entries {
        let (base_id, effort) = split_cursor_effort(&entry.id);
        let group = groups.entry(base_id.clone()).or_insert_with(|| {
            order.push(base_id.clone());
            Group {
                base_id: base_id.clone(),
                bare: None,
                variants: Vec::new(),
                is_default: false,
            }
        });
        if entry.is_default {
            group.is_default = true;
        }
        match effort {
            Some(level) => group.variants.push((level, entry)),
            None => {
                if group.bare.is_none() {
                    group.bare = Some(entry);
                }
            }
        }
    }

    let mut models = Vec::new();
    for base_id in order {
        let Some(group) = groups.remove(&base_id) else {
            continue;
        };
        let total = usize::from(group.bare.is_some()) + group.variants.len();
        if total == 1 && group.bare.is_none() {
            // Single effort-suffixed entry with no siblings: keep its concrete ID as-is.
            let (_, only) = group.variants.into_iter().next().unwrap();
            models.push(ModelOption {
                id: only.id,
                label: only.label,
                resolved_id: None,
                description: None,
                context_window: None,
                effort_levels: Vec::new(),
                default_effort: None,
                effort_model_ids: BTreeMap::new(),
                is_default: group.is_default,
                secondary: false,
                subscription_note: None,
                source: ModelSource::Discovered,
            });
            continue;
        }

        let mut effort_model_ids = BTreeMap::new();
        for (level, entry) in &group.variants {
            effort_model_ids
                .entry(*level)
                .or_insert_with(|| entry.id.clone());
        }
        // If there is a bare entry alongside effort variants and Medium isn't explicitly mapped,
        // the bare ID represents the model's Medium/default effort.
        if let Some(bare) = &group.bare
            && !effort_model_ids.is_empty()
            && !effort_model_ids.contains_key(&EffortLevel::Medium)
        {
            effort_model_ids.insert(EffortLevel::Medium, bare.id.clone());
        }

        let effort_levels: Vec<EffortLevel> = effort_model_ids.keys().copied().collect();
        let default_effort = if effort_levels.is_empty() {
            None
        } else if effort_levels.contains(&EffortLevel::Medium) {
            Some(EffortLevel::Medium)
        } else if effort_levels.contains(&EffortLevel::High) {
            Some(EffortLevel::High)
        } else {
            effort_levels.first().copied()
        };

        let label = if let Some(bare) = &group.bare {
            bare.label.clone()
        } else if let Some((_, first)) = group.variants.first() {
            strip_effort_word_from_label(&first.label)
        } else {
            group.base_id.clone()
        };

        // When no bare ID exists in Cursor's list, store the concrete default variant ID in
        // `resolved_id` so Default effort always resolves to a valid Cursor CLI ID.
        let resolved_id = if group.bare.is_none() {
            default_effort.and_then(|lvl| effort_model_ids.get(&lvl).cloned())
        } else {
            None
        };

        models.push(ModelOption {
            id: group.base_id,
            label,
            resolved_id,
            description: None,
            context_window: None,
            effort_levels,
            default_effort,
            effort_model_ids,
            is_default: group.is_default,
            secondary: false,
            subscription_note: None,
            source: ModelSource::Discovered,
        });
    }

    Ok(DiscoveredModels {
        account_note,
        cli_version: None,
        models,
    })
}

fn parse_cursor_about_tier(about: &str) -> Option<String> {
    for raw_line in about.lines() {
        let cleaned = strip_ansi_and_zwsp(raw_line);
        let line = cleaned.trim();
        if let Some(rest) = line.strip_prefix("Subscription Tier") {
            let tier = rest.trim().trim_start_matches(':').trim();
            if !tier.is_empty() {
                let note = if tier.to_ascii_lowercase().starts_with("cursor") {
                    tier.to_owned()
                } else {
                    format!("Cursor {tier}")
                };
                return sanitize_account_note(&note);
            }
        }
    }
    None
}

fn strip_ansi_and_zwsp(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        if matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}') {
            continue;
        }
        out.push(c);
    }
    out
}

fn strip_cursor_default_markers(label: &str) -> (String, bool) {
    let mut out = label.trim().to_owned();
    let mut is_default = false;
    for suffix in ["(current, default)", "(default, current)", "(default)"] {
        if let Some(stripped) = out.strip_suffix(suffix) {
            out = stripped.trim().to_owned();
            is_default = true;
        }
    }
    if let Some(stripped) = out.strip_suffix("(current)") {
        out = stripped.trim().to_owned();
    }
    (out, is_default)
}

/// Splits a Cursor model ID into `(base_id, Option<EffortLevel>)`, keeping `-fast` and `-thinking`
/// families distinct.
fn split_cursor_effort(id: &str) -> (String, Option<EffortLevel>) {
    const SUFFIXES: [(&str, EffortLevel); 8] = [
        ("-xhigh", EffortLevel::Xhigh),
        ("-minimal", EffortLevel::Minimal),
        ("-medium", EffortLevel::Medium),
        ("-ultra", EffortLevel::Ultra),
        ("-none", EffortLevel::Off),
        ("-high", EffortLevel::High),
        ("-low", EffortLevel::Low),
        ("-max", EffortLevel::Max),
    ];

    if let Some(before_fast) = id.strip_suffix("-fast") {
        for (suffix, level) in SUFFIXES {
            if let Some(stem) = before_fast.strip_suffix(suffix)
                && !stem.is_empty()
            {
                return (format!("{stem}-fast"), Some(level));
            }
        }
        return (id.to_owned(), None);
    }

    for (suffix, level) in SUFFIXES {
        if let Some(stem) = id.strip_suffix(suffix)
            && !stem.is_empty()
        {
            return (stem.to_owned(), Some(level));
        }
    }
    (id.to_owned(), None)
}

fn strip_effort_word_from_label(label: &str) -> String {
    let mut out = label.to_owned();
    for word in [
        " Extra High",
        " Minimal",
        " Medium",
        " Ultra",
        " High",
        " Low",
        " Max",
        " None",
    ] {
        if let Some(pos) = out.find(word) {
            let after = pos + word.len();
            let boundary = after == out.len()
                || out[after..].starts_with(' ')
                || out[after..].starts_with('(');
            if boundary {
                out.replace_range(pos..after, "");
                break;
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Resolves `(model, effort)` for a Cursor run using the cached catalog.
///
/// - If `effort` is set and the catalog maps `(model, effort)` to a concrete Cursor ID, returns it.
/// - If `effort` is unset and `model` is a folded base ID whose `resolved_id` is set, returns
///   `resolved_id` so Cursor always receives a valid CLI ID.
/// - Otherwise returns `model` unchanged (never emitting unsupported bracket syntax).
pub fn resolve_cursor_model(
    catalog: &[ModelOption],
    model: &str,
    effort: Option<EffortLevel>,
) -> String {
    let found = catalog
        .iter()
        .find(|opt| opt.id == model || opt.effort_model_ids.values().any(|mapped| mapped == model));
    let Some(opt) = found else {
        return model.to_owned();
    };
    if let Some(level) = effort {
        if let Some(mapped) = opt.effort_model_ids.get(&level) {
            return mapped.clone();
        }
        // Effort not supported for this model: fall back to concrete ID or raw model.
        if opt.id == model
            && let Some(resolved) = &opt.resolved_id
        {
            return resolved.clone();
        }
        return model.to_owned();
    }
    if opt.id == model
        && let Some(resolved) = &opt.resolved_id
    {
        return resolved.clone();
    }
    model.to_owned()
}

// ---------------------------------------------------------------------------
// 4. OpenCode (`opencode models --verbose`)
// ---------------------------------------------------------------------------

async fn discover_opencode(program: &Path) -> Result<DiscoveredModels, String> {
    let cap = run_capture(
        program,
        &["models", "--verbose"],
        &[],
        &[],
        DISCOVERY_TIMEOUT,
    )
    .await?;
    if cap.status.success()
        && let Ok(parsed) = parse_opencode_models(&cap.stdout)
    {
        return Ok(parsed);
    }
    let fallback = run_capture(program, &["models"], &[], &[], DISCOVERY_TIMEOUT).await?;
    if !fallback.status.success() && fallback.stdout.trim().is_empty() {
        return Err(append_stderr(
            "opencode models failed".to_owned(),
            &fallback.stderr,
        ));
    }
    parse_opencode_models(&fallback.stdout).map_err(|why| append_stderr(why, &fallback.stderr))
}

/// Parses `opencode models --verbose` (interleaved `<provider>/<model>` headers and JSON blocks)
/// or plain `opencode models` lines.
pub fn parse_opencode_models(stdout: &str) -> Result<DiscoveredModels, String> {
    let mut models = Vec::new();
    let mut seen = BTreeSet::new();
    let lines: Vec<&str> = stdout.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let cleaned = strip_ansi_and_zwsp(lines[i]);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // Check if this line is a `provider/model` header (no spaces, contains `/`).
        if !trimmed.starts_with('{')
            && !trimmed.contains(char::is_whitespace)
            && trimmed.contains('/')
        {
            let id = trimmed.to_owned();
            i += 1;
            // Consume an optional JSON object immediately following the ID.
            let mut json_buf = String::new();
            if i < lines.len() && lines[i].trim_start().starts_with('{') {
                let mut depth = 0i32;
                while i < lines.len() {
                    let l = lines[i];
                    json_buf.push_str(l);
                    json_buf.push('\n');
                    for ch in l.chars() {
                        match ch {
                            '{' => depth += 1,
                            '}' => depth -= 1,
                            _ => {}
                        }
                    }
                    i += 1;
                    if depth <= 0 {
                        break;
                    }
                }
            }
            if !seen.insert(id.clone()) {
                continue;
            }
            let meta = serde_json::from_str::<Value>(&json_buf).ok();
            let label = meta
                .as_ref()
                .and_then(|m| m.get("name").and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| humanize_provider_model(&id));
            let context_window = meta
                .as_ref()
                .and_then(|m| m.get("limit").and_then(|l| l.get("context")))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            let mut effort_set = BTreeSet::new();
            if let Some(variants) = meta
                .as_ref()
                .and_then(|m| m.get("variants").and_then(Value::as_object))
            {
                for key in variants.keys() {
                    if let Some(level) = EffortLevel::from_name(key) {
                        effort_set.insert(level);
                    }
                }
            }

            models.push(ModelOption {
                id,
                label,
                resolved_id: None,
                description: None,
                context_window,
                effort_levels: effort_set.into_iter().collect(),
                default_effort: None,
                effort_model_ids: BTreeMap::new(),
                is_default: false,
                secondary: false,
                subscription_note: None,
                source: ModelSource::Discovered,
            });
            continue;
        }
        i += 1;
    }

    if models.is_empty() {
        return Err("OpenCode returned no models".to_owned());
    }

    Ok(DiscoveredModels {
        account_note: None,
        cli_version: None,
        models,
    })
}

// ---------------------------------------------------------------------------
// 5. Pi (`pi --list-models` with isolated `--agent-dir`)
// ---------------------------------------------------------------------------

async fn discover_pi(program: &Path) -> Result<DiscoveredModels, String> {
    let dir = tempfile::Builder::new()
        .prefix("zerohead-pi-models-")
        .tempdir()
        .map_err(|e| format!("could not create isolated Pi directory: {e}"))?;
    let dir_str = dir.path().to_string_lossy().into_owned();
    let cap = run_capture(
        program,
        &["--list-models", "--agent-dir", &dir_str],
        &[],
        &["PI_CODING_AGENT_DIR"],
        DISCOVERY_TIMEOUT,
    )
    .await?;
    if !cap.status.success() && cap.stdout.trim().is_empty() {
        return Err(append_stderr(
            "pi --list-models failed".to_owned(),
            &cap.stderr,
        ));
    }
    parse_pi_models(&cap.stdout).map_err(|why| append_stderr(why, &cap.stderr))
}

/// Parses `pi --list-models` table output (`provider  model  context  max-out  thinking  images`).
pub fn parse_pi_models(stdout: &str) -> Result<DiscoveredModels, String> {
    let mut models = Vec::new();
    let mut seen = BTreeSet::new();
    let pi_efforts = vec![
        EffortLevel::Off,
        EffortLevel::Minimal,
        EffortLevel::Low,
        EffortLevel::Medium,
        EffortLevel::High,
        EffortLevel::Xhigh,
        EffortLevel::Max,
    ];

    for raw_line in stdout.lines() {
        let cleaned = strip_ansi_and_zwsp(raw_line);
        let line = cleaned.trim();
        if line.is_empty()
            || line.starts_with("provider ")
            || line.starts_with("PROVIDER ")
            || line.starts_with("---")
            || line.starts_with("===")
        {
            continue;
        }
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.is_empty() {
            continue;
        }
        let (id, thinking_col, context_col) = if cols.len() >= 2 && !cols[0].contains('/') {
            let id = format!("{}/{}", cols[0], cols[1]);
            let context = cols.get(2).copied();
            let thinking = cols.get(4).copied();
            (id, thinking, context)
        } else if cols[0].contains('/') {
            (
                cols[0].to_owned(),
                cols.get(3).copied(),
                cols.get(1).copied(),
            )
        } else {
            continue;
        };
        if !seen.insert(id.clone()) {
            continue;
        }
        let context_window = context_col.and_then(parse_human_context);
        let supports_thinking = thinking_col
            .map(|t| matches!(t.to_ascii_lowercase().as_str(), "yes" | "true" | "1"))
            .unwrap_or(true);
        let label = legacy_model_label(AdapterKind::Pi, &id)
            .map(str::to_owned)
            .unwrap_or_else(|| humanize_provider_model(&id));

        models.push(ModelOption {
            id,
            label,
            resolved_id: None,
            description: None,
            context_window,
            effort_levels: if supports_thinking {
                pi_efforts.clone()
            } else {
                Vec::new()
            },
            default_effort: None,
            effort_model_ids: BTreeMap::new(),
            is_default: false,
            secondary: false,
            subscription_note: None,
            source: ModelSource::Discovered,
        });
    }

    if models.is_empty() {
        return Err("Pi returned no models".to_owned());
    }

    Ok(DiscoveredModels {
        account_note: None,
        cli_version: None,
        models,
    })
}

// ---------------------------------------------------------------------------
// 6. Antigravity (`agy models`)
// ---------------------------------------------------------------------------

async fn discover_antigravity(program: &Path) -> Result<DiscoveredModels, String> {
    let cap = run_capture(program, &["models"], &[], &[], DISCOVERY_TIMEOUT).await?;
    if !cap.status.success() && cap.stdout.trim().is_empty() {
        return Err(append_stderr("agy models failed".to_owned(), &cap.stderr));
    }
    parse_antigravity_models(&cap.stdout).map_err(|why| append_stderr(why, &cap.stderr))
}

/// Parses `agy models` output (`<id>\t<label>` or `<id>  <label>`), folding effort-suffixed
/// variants (`-low`, `-medium`, `-high`, `-xhigh`, `-max`, `-none`) into base model options.
pub fn parse_antigravity_models(stdout: &str) -> Result<DiscoveredModels, String> {
    struct Entry {
        id: String,
        label: String,
        resolved_id: Option<String>,
        effort_levels: BTreeSet<EffortLevel>,
        effort_model_ids: BTreeMap<EffortLevel, String>,
    }

    let mut entries: Vec<Entry> = Vec::new();
    let mut index: BTreeMap<String, usize> = BTreeMap::new();

    for raw_line in stdout.lines() {
        // Strip any carriage-return spinner prefix if stdout was merged with stderr.
        let line_after_cr = raw_line.rsplit('\r').next().unwrap_or(raw_line);
        let cleaned = strip_ansi_and_zwsp(line_after_cr);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() || trimmed.starts_with("Fetching ") {
            continue;
        }
        let (raw_id, raw_label) = if let Some((id, label)) = trimmed.split_once('\t') {
            (id.trim(), label.trim())
        } else if let Some((id, label)) = trimmed.split_once("  ") {
            (id.trim(), label.trim())
        } else {
            continue;
        };
        if raw_id.is_empty() || raw_id.contains(char::is_whitespace) {
            continue;
        }

        let (base_id, effort) = split_antigravity_effort(raw_id);
        let base_label = if effort.is_some() {
            strip_parenthesized_effort(raw_label)
        } else {
            raw_label.to_owned()
        };

        if let Some(&idx) = index.get(&base_id) {
            let entry = &mut entries[idx];
            if let Some(level) = effort {
                entry.effort_levels.insert(level);
                entry.effort_model_ids.insert(level, raw_id.to_owned());
                if level == EffortLevel::Medium {
                    entry.resolved_id = Some(raw_id.to_owned());
                }
            }
        } else {
            let mut effort_levels = BTreeSet::new();
            let mut effort_model_ids = BTreeMap::new();
            let resolved_id = if let Some(level) = effort {
                effort_levels.insert(level);
                effort_model_ids.insert(level, raw_id.to_owned());
                Some(raw_id.to_owned())
            } else {
                None
            };
            index.insert(base_id.clone(), entries.len());
            entries.push(Entry {
                id: base_id,
                label: if base_label.is_empty() {
                    raw_id.to_owned()
                } else {
                    base_label
                },
                resolved_id,
                effort_levels,
                effort_model_ids,
            });
        }
    }

    if entries.is_empty() {
        return Err("Antigravity returned no models".to_owned());
    }

    let models = entries
        .into_iter()
        .enumerate()
        .map(|(i, e)| {
            let default_effort = if e.effort_levels.contains(&EffortLevel::Medium) {
                Some(EffortLevel::Medium)
            } else {
                e.effort_levels.iter().next().copied()
            };
            ModelOption {
                id: e.id,
                label: e.label,
                resolved_id: e.resolved_id,
                description: None,
                context_window: None,
                effort_levels: e.effort_levels.into_iter().collect(),
                default_effort,
                effort_model_ids: e.effort_model_ids,
                is_default: i == 0,
                secondary: false,
                subscription_note: None,
                source: ModelSource::Discovered,
            }
        })
        .collect();

    Ok(DiscoveredModels {
        account_note: None,
        cli_version: None,
        models,
    })
}

fn split_antigravity_effort(id: &str) -> (String, Option<EffortLevel>) {
    const SUFFIXES: &[(&str, EffortLevel)] = &[
        ("-xhigh", EffortLevel::Xhigh),
        ("-medium", EffortLevel::Medium),
        ("-high", EffortLevel::High),
        ("-low", EffortLevel::Low),
        ("-max", EffortLevel::Max),
        ("-none", EffortLevel::Off),
    ];
    for (suffix, level) in SUFFIXES {
        if let Some(stem) = id.strip_suffix(suffix)
            && !stem.is_empty()
        {
            return (stem.to_owned(), Some(*level));
        }
    }
    (id.to_owned(), None)
}

fn strip_parenthesized_effort(label: &str) -> String {
    for suffix in [
        " (XHigh)",
        " (Medium)",
        " (High)",
        " (Low)",
        " (Max)",
        " (None)",
    ] {
        if let Some(stripped) = label.strip_suffix(suffix) {
            return stripped.trim().to_owned();
        }
    }
    label.trim().to_owned()
}

fn parse_human_context(s: &str) -> Option<u32> {
    let lower = s.trim().to_ascii_lowercase();
    if let Some(num) = lower.strip_suffix('k') {
        let v: f64 = num.parse().ok()?;
        return Some((v * 1000.0) as u32);
    }
    if let Some(num) = lower.strip_suffix('m') {
        let v: f64 = num.parse().ok()?;
        return Some((v * 1_000_000.0) as u32);
    }
    lower.parse().ok()
}

fn humanize_provider_model(id: &str) -> String {
    let Some((provider, model)) = id.split_once('/') else {
        return id.to_owned();
    };
    let provider_label = match provider.to_ascii_lowercase().as_str() {
        "anthropic" => "Anthropic",
        "openai" => "OpenAI",
        "google" => "Google",
        "openrouter" => "OpenRouter",
        "xai" => "xAI",
        "deepseek" => "DeepSeek",
        "mistral" => "Mistral",
        _ => provider,
    };
    format!("{provider_label}: {model}")
}

fn append_stderr(why: String, stderr: &str) -> String {
    let first = stderr.lines().map(str::trim).find(|l| !l.is_empty());
    match first {
        Some(line) => format!("{why}: {}", crate::summary::shorten(line)),
        None => why,
    }
}

// ---------------------------------------------------------------------------
// Curated proper-name fallback catalog & legacy alias labels
// ---------------------------------------------------------------------------

/// Built-in curated proper-name catalog used when a harness has not been discovered yet or when
/// discovery fails and no cached discovered catalog exists.
pub fn fallback_catalog(harness: AdapterKind) -> HarnessModels {
    let models = match harness {
        AdapterKind::ClaudeCode => vec![
            fallback_model(
                "opus",
                "Claude Opus",
                &[
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                    EffortLevel::Max,
                ],
                None,
                true,
                false,
            ),
            fallback_model(
                "sonnet",
                "Claude Sonnet",
                &[
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                    EffortLevel::Max,
                ],
                None,
                false,
                false,
            ),
            fallback_model(
                "fable",
                "Claude Fable",
                &[
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                    EffortLevel::Max,
                ],
                None,
                false,
                false,
            ),
            fallback_model("haiku", "Claude Haiku", &[], None, false, false),
        ],
        AdapterKind::Codex => vec![
            fallback_model(
                "gpt-6-luna",
                "GPT-6 Luna",
                &[
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                    EffortLevel::Max,
                ],
                Some(EffortLevel::Medium),
                true,
                false,
            ),
            fallback_model(
                "gpt-5.6-luna",
                "GPT-5.6 Luna",
                &[
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                    EffortLevel::Max,
                ],
                Some(EffortLevel::Medium),
                false,
                false,
            ),
        ],
        AdapterKind::Cursor => vec![
            fallback_model("auto", "Auto", &[], None, true, false),
            fallback_model("gpt-5", "GPT-5", &[], None, false, false),
            fallback_model(
                "sonnet-4-thinking",
                "Claude Sonnet 4 Thinking",
                &[],
                None,
                false,
                false,
            ),
        ],
        AdapterKind::Opencode => vec![
            fallback_model(
                "anthropic/claude-sonnet-4-5",
                "Anthropic: Claude Sonnet 4.5",
                &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                None,
                true,
                false,
            ),
            fallback_model(
                "openai/gpt-5",
                "OpenAI: GPT-5",
                &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                None,
                false,
                false,
            ),
        ],
        AdapterKind::Pi => vec![
            fallback_model(
                "anthropic/claude-sonnet-4-5",
                "Anthropic: Claude Sonnet 4.5",
                &[
                    EffortLevel::Off,
                    EffortLevel::Minimal,
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                    EffortLevel::Max,
                ],
                None,
                true,
                false,
            ),
            fallback_model(
                "openai/gpt-5",
                "OpenAI: GPT-5",
                &[
                    EffortLevel::Off,
                    EffortLevel::Minimal,
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                    EffortLevel::Max,
                ],
                None,
                false,
                false,
            ),
        ],
        AdapterKind::Antigravity => vec![
            fallback_model(
                "gemini-4-neon",
                "Gemini 4 Neon",
                &[
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                ],
                Some(EffortLevel::Medium),
                true,
                false,
            ),
            fallback_model(
                "gemini-4-carbon",
                "Gemini 4 Carbon",
                &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                Some(EffortLevel::Medium),
                false,
                false,
            ),
            fallback_model(
                "gemini-4-hydrogen",
                "Gemini 4 Hydrogen",
                &[
                    EffortLevel::Low,
                    EffortLevel::Medium,
                    EffortLevel::High,
                    EffortLevel::Xhigh,
                ],
                Some(EffortLevel::Medium),
                false,
                false,
            ),
            fallback_model(
                "gemini-pro-orchestrator-neon",
                "Orchestrator (Neon)",
                &[],
                None,
                false,
                false,
            ),
            fallback_model(
                "claude-opus-5-5",
                "Claude Opus 5.5",
                &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                Some(EffortLevel::Medium),
                false,
                false,
            ),
            fallback_model(
                "claude-sonnet-5-5",
                "Claude Sonnet 5.5",
                &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High],
                Some(EffortLevel::Medium),
                false,
                false,
            ),
        ],
        AdapterKind::Http | AdapterKind::Process => Vec::new(),
    };
    HarnessModels {
        harness,
        source: ModelSource::Fallback,
        account_note: None,
        fetched_at: None,
        models,
        problem: None,
    }
}

/// Curated fallback list for OpenRouter when the live API has not been fetched yet.
pub fn fallback_openrouter_models() -> Vec<ModelOption> {
    let reasoning = &[EffortLevel::Low, EffortLevel::Medium, EffortLevel::High];
    vec![
        fallback_model(
            "anthropic/claude-sonnet-4-5",
            "Anthropic: Claude Sonnet 4.5",
            reasoning,
            None,
            true,
            false,
        ),
        fallback_model(
            "anthropic/claude-opus-4-5",
            "Anthropic: Claude Opus 4.5",
            reasoning,
            None,
            false,
            false,
        ),
        fallback_model(
            "openai/gpt-5",
            "OpenAI: GPT-5",
            reasoning,
            None,
            false,
            false,
        ),
        fallback_model(
            "google/gemini-2.5-pro",
            "Google: Gemini 2.5 Pro",
            reasoning,
            None,
            false,
            false,
        ),
    ]
}

fn fallback_model(
    id: &str,
    label: &str,
    effort_levels: &[EffortLevel],
    default_effort: Option<EffortLevel>,
    is_default: bool,
    secondary: bool,
) -> ModelOption {
    ModelOption {
        id: id.to_owned(),
        label: label.to_owned(),
        resolved_id: None,
        description: None,
        context_window: None,
        effort_levels: effort_levels.to_vec(),
        default_effort,
        effort_model_ids: BTreeMap::new(),
        is_default,
        secondary,
        subscription_note: None,
        source: ModelSource::Fallback,
    }
}

/// Human-readable label for legacy model aliases saved before discovery existed.
pub fn legacy_model_label(harness: AdapterKind, id: &str) -> Option<&'static str> {
    match (harness, id) {
        (AdapterKind::ClaudeCode, "opus") => Some("Claude Opus"),
        (AdapterKind::ClaudeCode, "sonnet") => Some("Claude Sonnet"),
        (AdapterKind::ClaudeCode, "haiku") => Some("Claude Haiku"),
        (AdapterKind::ClaudeCode, "fable") => Some("Claude Fable"),
        (AdapterKind::ClaudeCode, "sonnet[1m]") => Some("Claude Sonnet (1M context)"),
        (AdapterKind::ClaudeCode, "opus[1m]") => Some("Claude Opus (1M context)"),
        (AdapterKind::ClaudeCode, "opusplan") => Some("Claude Opus (Plan) + Sonnet"),
        (AdapterKind::Codex, "gpt-6.2-sol") => Some("GPT-6.2 Sol"),
        (AdapterKind::Codex, "gpt-6.2-astra") => Some("GPT-6.2 Astra"),
        (AdapterKind::Codex, "gpt-6-luna") => Some("GPT-6 Luna"),
        (AdapterKind::Codex, "gpt-5.6-luna") => Some("GPT-5.6 Luna"),
        (AdapterKind::Cursor, "auto") => Some("Auto"),
        (AdapterKind::Cursor, "gpt-5") => Some("GPT-5"),
        (AdapterKind::Cursor, "sonnet-4-thinking") => Some("Claude Sonnet 4 Thinking"),
        (AdapterKind::Antigravity, "gemini-4-neon") => Some("Gemini 4 Neon"),
        (AdapterKind::Antigravity, "gemini-4-carbon") => Some("Gemini 4 Carbon"),
        (AdapterKind::Antigravity, "gemini-4-hydrogen") => Some("Gemini 4 Hydrogen"),
        (AdapterKind::Antigravity, "gemini-pro-orchestrator-neon") => Some("Orchestrator (Neon)"),
        (AdapterKind::Antigravity, "gemini-pro-orchestrator") => Some("Orchestrator (Carbon)"),
        (AdapterKind::Antigravity, "gemini-pro-orchestrator-argon") => Some("Orchestrator (Argon)"),
        (AdapterKind::Antigravity, "claude-opus-5-5") => Some("Claude Opus 5.5"),
        (AdapterKind::Antigravity, "claude-sonnet-5-5") => Some("Claude Sonnet 5.5"),
        _ => None,
    }
}

/// Wraps a [`DiscoveredModels`] result into a [`HarnessModels`] ready for caching and RPCs.
pub fn into_harness_models(harness: AdapterKind, discovered: DiscoveredModels) -> HarnessModels {
    HarnessModels {
        harness,
        source: ModelSource::Discovered,
        account_note: discovered.account_note,
        fetched_at: Some(now_ms()),
        models: discovered.models,
        problem: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_claude_initialize_fixture() {
        let fixture = include_str!("../tests/fixtures/claude/models/initialize.json");
        let parsed = parse_claude_initialize(fixture).expect("should parse claude fixture");
        assert_eq!(parsed.account_note.as_deref(), Some("Claude Max"));
        assert!(parsed.models.len() >= 10);

        let opus = parsed.models.iter().find(|m| m.id == "opus").unwrap();
        assert_eq!(opus.label, "Claude Opus 5.5");
        assert_eq!(opus.resolved_id.as_deref(), Some("claude-opus-5-5"));
        assert!(opus.is_default);
        assert!(!opus.secondary);
        assert_eq!(
            opus.effort_levels,
            vec![
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High,
                EffortLevel::Xhigh,
                EffortLevel::Max,
            ]
        );

        let haiku_45 = parsed
            .models
            .iter()
            .find(|m| m.id == "claude-haiku-4-5-20251001")
            .unwrap();
        assert!(haiku_45.secondary);
        assert!(haiku_45.effort_levels.is_empty());

        let opus_46 = parsed
            .models
            .iter()
            .find(|m| m.id == "claude-opus-4-6")
            .unwrap();
        assert_eq!(
            opus_46.effort_levels,
            vec![
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High,
                EffortLevel::Max,
            ]
        );
    }

    #[test]
    fn parses_real_codex_app_server_fixture() {
        let fixture = include_str!("../tests/fixtures/codex/models/app-server.jsonl");
        let parsed = parse_codex_app_server(fixture).expect("should parse codex fixture");
        assert_eq!(parsed.account_note.as_deref(), Some("ChatGPT Free"));
        assert_eq!(parsed.models.len(), 2);

        let luna = &parsed.models[0];
        assert_eq!(luna.id, "gpt-6-luna");
        assert_eq!(luna.label, "GPT-6-Luna");
        assert!(luna.is_default);
        assert_eq!(luna.default_effort, Some(EffortLevel::Medium));
        assert!(luna.effort_levels.contains(&EffortLevel::Xhigh));
    }

    #[test]
    fn parses_real_cursor_models_fixture_and_folds_efforts() {
        let models = include_str!("../tests/fixtures/cursor-agent/models/models.txt");
        let about = include_str!("../tests/fixtures/cursor-agent/models/about.txt");
        let parsed = parse_cursor_models(models, Some(about)).expect("should parse cursor fixture");
        assert_eq!(parsed.account_note.as_deref(), Some("Cursor Premium"));
        // Folding ~360 lines into clean base models.
        assert!(
            parsed.models.len() < 160,
            "expected folded list, got {}",
            parsed.models.len()
        );

        let auto = parsed.models.iter().find(|m| m.id == "auto").unwrap();
        assert!(auto.is_default);
        assert_eq!(auto.label, "Auto");

        // `-fast` stays separate from non-fast.
        let codex = parsed
            .models
            .iter()
            .find(|m| m.id == "gpt-5.3-codex")
            .unwrap();
        let codex_fast = parsed
            .models
            .iter()
            .find(|m| m.id == "gpt-5.3-codex-fast")
            .unwrap();
        assert_eq!(
            codex
                .effort_model_ids
                .get(&EffortLevel::High)
                .map(String::as_str),
            Some("gpt-5.3-codex-high")
        );
        assert_eq!(
            codex_fast
                .effort_model_ids
                .get(&EffortLevel::High)
                .map(String::as_str),
            Some("gpt-5.3-codex-high-fast")
        );

        // Resolution back to exact Cursor CLI ID.
        assert_eq!(
            resolve_cursor_model(&parsed.models, "gpt-5.3-codex", Some(EffortLevel::Xhigh)),
            "gpt-5.3-codex-xhigh"
        );
        assert_eq!(
            resolve_cursor_model(&parsed.models, "gpt-5.3-codex-fast", Some(EffortLevel::Low)),
            "gpt-5.3-codex-low-fast"
        );
        // Folded-only model without bare ID resolves Default to a concrete variant ID.
        let fable = parsed
            .models
            .iter()
            .find(|m| m.id == "claude-fable-5-thinking")
            .unwrap();
        assert!(fable.resolved_id.is_some());
        assert_eq!(
            resolve_cursor_model(&parsed.models, "claude-fable-5-thinking", None),
            fable.resolved_id.clone().unwrap()
        );
        assert_eq!(
            resolve_cursor_model(
                &parsed.models,
                "claude-fable-5-thinking",
                Some(EffortLevel::Xhigh)
            ),
            "claude-fable-5-thinking-xhigh"
        );
        // Unknown custom model passes through unchanged (no bracket syntax).
        assert_eq!(
            resolve_cursor_model(&parsed.models, "my-custom-model", Some(EffortLevel::High)),
            "my-custom-model"
        );
    }

    #[test]
    fn parses_opencode_verbose_and_plain_formats() {
        let verbose = r#"
anthropic/claude-sonnet-5-5
{
  "name": "Claude Sonnet 5.5",
  "limit": { "context": 200000 },
  "variants": {
    "low": {},
    "medium": {},
    "high": {}
  }
}
openai/gpt-5
{
  "name": "GPT-5",
  "capabilities": { "reasoning": true }
}
"#;
        let parsed = parse_opencode_models(verbose).unwrap();
        assert_eq!(parsed.models.len(), 2);
        assert_eq!(parsed.models[0].id, "anthropic/claude-sonnet-5-5");
        assert_eq!(parsed.models[0].label, "Claude Sonnet 5.5");
        assert_eq!(parsed.models[0].context_window, Some(200_000));
        assert_eq!(
            parsed.models[0].effort_levels,
            vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High]
        );
        assert_eq!(parsed.models[1].label, "GPT-5");
        assert!(parsed.models[1].effort_levels.is_empty());
    }

    #[test]
    fn parses_pi_list_models_table() {
        let table = r#"
provider    model                  context  max-out  thinking  images
anthropic   claude-sonnet-4-5      200K     64K      yes       yes
openai      gpt-4o-mini            128K     16K      no        yes
"#;
        let parsed = parse_pi_models(table).unwrap();
        assert_eq!(parsed.models.len(), 2);
        assert_eq!(parsed.models[0].id, "anthropic/claude-sonnet-4-5");
        assert_eq!(parsed.models[0].context_window, Some(200_000));
        assert!(!parsed.models[0].effort_levels.is_empty());
        assert_eq!(parsed.models[1].id, "openai/gpt-4o-mini");
        assert!(parsed.models[1].effort_levels.is_empty());
    }

    #[test]
    fn malformed_outputs_return_errors() {
        assert!(parse_claude_initialize("not json").is_err());
        assert!(parse_codex_app_server("{}").is_err());
        assert!(parse_cursor_models("Available models\n", None).is_err());
        assert!(parse_opencode_models("").is_err());
        assert!(parse_pi_models("provider model\n").is_err());
        assert!(parse_antigravity_models("").is_err());
    }

    #[test]
    fn parses_antigravity_models_fixture() {
        let raw = include_str!("../tests/fixtures/antigravity/models/models.txt");
        let parsed = parse_antigravity_models(raw).unwrap();
        let neon = parsed
            .models
            .iter()
            .find(|m| m.id == "gemini-4-neon")
            .expect("gemini-4-neon");
        assert_eq!(neon.label, "Gemini 4 Neon");
        assert!(neon.is_default);
        assert_eq!(
            neon.effort_levels,
            vec![
                EffortLevel::Low,
                EffortLevel::Medium,
                EffortLevel::High,
                EffortLevel::Xhigh,
            ]
        );
        assert_eq!(neon.default_effort, Some(EffortLevel::Medium));
        assert_eq!(
            neon.effort_model_ids
                .get(&EffortLevel::Xhigh)
                .map(String::as_str),
            Some("gemini-4-neon-xhigh")
        );

        let orch = parsed
            .models
            .iter()
            .find(|m| m.id == "gemini-pro-orchestrator-neon")
            .expect("orchestrator");
        assert_eq!(orch.label, "Orchestrator (Neon)");
        assert!(orch.effort_levels.is_empty());

        let opus = parsed
            .models
            .iter()
            .find(|m| m.id == "claude-opus-5-5")
            .expect("claude-opus-5-5");
        assert_eq!(opus.label, "Claude Opus 5.5");
        assert_eq!(
            opus.effort_levels,
            vec![EffortLevel::Low, EffortLevel::Medium, EffortLevel::High]
        );
    }

    #[test]
    fn scrubs_secrets_and_rejects_pii_account_notes() {
        let scrubbed = scrub_secrets(
            "failed with Bearer eyJhbGciOiJIUzI1NiJ9.abc.def and key sk-ant-api03-secretvalue12345 plus uak_1234567890",
        );
        assert!(!scrubbed.contains("sk-ant-api03"));
        assert!(!scrubbed.contains("uak_1234567890"));
        assert!(!scrubbed.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(scrubbed.contains("[redacted]"));

        assert_eq!(
            sanitize_account_note("Claude Max").as_deref(),
            Some("Claude Max")
        );
        assert_eq!(sanitize_account_note("user@example.com"), None);
        assert_eq!(sanitize_account_note("sk-1234567890"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_hung_discovery_probe() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("hung-cli");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let err = run_capture(&script, &[], &[], &[], Duration::from_millis(200))
            .await
            .err()
            .expect("should time out");
        assert!(err.contains("took longer"), "{err}");
    }
}
