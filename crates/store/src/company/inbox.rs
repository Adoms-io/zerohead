//! The owner's Inbox and employee report-up store (`plan/29`, company migration `0025`).
//!
//! Every system-made Inbox item is created and closed inside the same SQLite transaction as its
//! cause (approval requested/decided, task blocked/unblocked, team task waiting/assigned, task moved
//! to In review, run failed/seen, routine task done, routine paused/resumed, Composio account
//! expired/reconnected).
//!
//! Agent-made flags (`flag_for_owner`) and reports (`report_up`) enforce the plan's flood limits
//! inside one `IMMEDIATE` transaction:
//! - one open item per task per agent (a newer call replaces the older one);
//! - at most 5 unread items per agent toward the owner;
//! - at most 5 open reports from one employee to its manager.

use std::collections::{HashMap, HashSet};

use rusqlite::{
    Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params, params_from_iter,
};
use serde_json::json;
use zerohead_core::{
    Actor, AgentFlagKind, AgentId, Approval, ApprovalId, CommentId, ConnectorId, INBOX_BODY_CHARS,
    INBOX_MAX_OPTIONS, INBOX_MAX_UNREAD_PER_AGENT, INBOX_MIN_OPTIONS, INBOX_READ_RETENTION_MS,
    INBOX_TITLE_CHARS, InboxAnswerResult, InboxItem, InboxItemId, InboxItemKind, InboxListResult,
    REPORT_UP_MAX_OPEN_PER_AGENT, RoutineId, Run, RunId, RunStatus, Task, TaskComment, TaskId,
    TaskKind, TaskPriority, TaskStatus, WakeReason, enum_str, text_contains_question,
};

use super::tasks::{
    emit_closure_wakeups, get_task, insert_activity, insert_task_bundle, insert_wakeup,
    update_task_inner,
};
use super::{CompanyDb, NewTask, TaskPatch};
use crate::db::{bad_value, get_enum, get_id, get_opt_id};
use crate::{Result, StoreError};

/// Draft for a system-made Inbox item written inside another transaction.
pub(super) struct SystemInboxDraft {
    pub cause_key: String,
    pub kind: InboxItemKind,
    pub title: String,
    pub body: String,
    pub agent_id: Option<AgentId>,
    pub task_id: Option<TaskId>,
    pub run_id: Option<RunId>,
    pub routine_id: Option<RoutineId>,
    pub approval_id: Option<ApprovalId>,
    pub connector_id: Option<ConnectorId>,
}

/// Parameters for `flag_for_owner` and `report_up`.
#[derive(Debug, Clone)]
pub struct AgentNoticeParams {
    pub agent_id: AgentId,
    pub run_id: Option<RunId>,
    pub kind: AgentFlagKind,
    pub title: String,
    pub body: String,
    pub task_id: Option<TaskId>,
    pub options: Vec<String>,
    pub wait: bool,
}

/// Outcome of `flag_for_owner` (or `report_up` when the agent reports to You / works on its own).
#[derive(Debug, Clone)]
pub struct OwnerFlagOutcome {
    pub item: InboxItem,
    pub replaced: bool,
    pub blocked_task: Option<Task>,
}

/// Outcome of `report_up`.
#[derive(Debug, Clone)]
pub enum ReportUpOutcome {
    /// Reports to You (the owner) or works on its own: went to the owner's Inbox.
    ToOwner(Box<OwnerFlagOutcome>),
    /// Reports to another agent: created one task and one `assignment` wakeup for that manager.
    ToManager {
        manager_id: AgentId,
        manager_name: String,
        manager_task: Box<Task>,
        replaced: bool,
        superseded_task: Option<Box<Task>>,
        blocked_task: Option<Box<Task>>,
    },
}

/// Extra side effects when a manager comments on a report task whose employee waited on it.
#[derive(Debug, Clone)]
pub struct ReportReplyPropagation {
    pub source_task: Task,
    pub copied_comment: TaskComment,
}

fn clip_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    if max == 0 {
        return String::new();
    }
    let cut: String = text.chars().take(max - 1).collect();
    format!("{cut}…")
}

fn first_non_empty_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

fn inbox_item_from_row(row: &Row<'_>) -> rusqlite::Result<InboxItem> {
    let options_raw: String = row.get("options_json")?;
    let options: Vec<String> =
        serde_json::from_str(&options_raw).map_err(|_| bad_value("options_json", &options_raw))?;
    Ok(InboxItem {
        id: get_id(row, "id")?,
        kind: get_enum(row, "kind")?,
        source: get_enum(row, "source")?,
        title: row.get("title")?,
        body: row.get("body")?,
        options,
        agent_id: get_opt_id(row, "agent_id")?,
        task_id: get_opt_id(row, "task_id")?,
        run_id: get_opt_id(row, "run_id")?,
        routine_id: get_opt_id(row, "routine_id")?,
        approval_id: get_opt_id(row, "approval_id")?,
        connector_id: get_opt_id(row, "connector_id")?,
        proposal_id: row.get("proposal_id")?,
        read_at: row.get("read_at")?,
        done_at: row.get("done_at")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn get_item(conn: &Connection, id: &InboxItemId) -> Result<InboxItem> {
    let mut item = conn
        .query_row(
            "SELECT * FROM inbox_items WHERE id = ?1",
            [id.as_str()],
            inbox_item_from_row,
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound(format!("inbox item {id}")))?;
    sanitize_inbox_items(conn, std::slice::from_mut(&mut item))?;
    Ok(item)
}

/// Lookup table of internal zerohead entity UUIDs (lowercase) found in the text being cleaned:
/// `names` maps named entities (agents, teams, tasks, connectors, routines, projects) to owner-
/// friendly labels, and `known_internal` records every matched zerohead entity ID (also including
/// `runs` and `approvals`) so parentheticals strip known internal IDs without erasing external IDs.
#[derive(Debug, Default)]
pub(crate) struct EntityLookup {
    pub(crate) names: HashMap<String, String>,
    pub(crate) known_internal: HashSet<String>,
}

fn is_uuid_bytes(b: &[u8]) -> bool {
    if b.len() != 36 {
        return false;
    }
    for (i, &c) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if c != b'-' {
                return false;
            }
        } else if !c.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn is_uuid_v7_bytes(b: &[u8]) -> bool {
    is_uuid_bytes(b) && b[14] == b'7' && matches!(b[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
}

fn contains_uuid(text: &str) -> bool {
    let b = text.as_bytes();
    if b.len() < 36 {
        return false;
    }
    for i in 0..=b.len() - 36 {
        if b[i + 8] == b'-' && is_uuid_bytes(&b[i..i + 36]) {
            return true;
        }
    }
    false
}

fn collect_candidate_uuids(text: &str, out: &mut HashSet<String>) {
    let b = text.as_bytes();
    if b.len() < 36 {
        return;
    }
    let mut i = 0;
    while i + 36 <= b.len() {
        if b[i + 8] == b'-' && is_uuid_bytes(&b[i..i + 36]) {
            out.insert(text[i..i + 36].to_ascii_lowercase());
            i += 36;
        } else {
            i += 1;
        }
    }
}

fn load_entity_lookup(conn: &Connection, candidates: &HashSet<String>) -> Result<EntityLookup> {
    let mut lookup = EntityLookup::default();
    if candidates.is_empty() {
        return Ok(lookup);
    }
    let ids: Vec<&str> = candidates.iter().map(String::as_str).collect();
    for chunk in ids.chunks(200) {
        let placeholders = vec!["?"; chunk.len()].join(", ");
        for (table, col) in [
            ("agents", "name"),
            ("teams", "name"),
            ("connectors", "name"),
            ("routines", "title"),
            ("projects", "name"),
        ] {
            let sql = format!("SELECT id, {col} FROM {table} WHERE id IN ({placeholders})");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk.iter().copied()), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, name) = row?;
                let key = id.to_ascii_lowercase();
                lookup.known_internal.insert(key.clone());
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    lookup.names.insert(key, trimmed.to_owned());
                }
            }
        }
        let task_sql = format!("SELECT id, number FROM tasks WHERE id IN ({placeholders})");
        let mut stmt = conn.prepare(&task_sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().copied()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (id, number) = row?;
            let key = id.to_ascii_lowercase();
            lookup.known_internal.insert(key.clone());
            lookup.names.insert(key, format!("#{number}"));
        }
        for table in ["runs", "approvals"] {
            let sql = format!("SELECT id FROM {table} WHERE id IN ({placeholders})");
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(chunk.iter().copied()), |row| {
                row.get::<_, String>(0)
            })?;
            for row in rows {
                lookup.known_internal.insert(row?.to_ascii_lowercase());
            }
        }
    }
    Ok(lookup)
}

/// Escapes inline Markdown syntax in a substituted entity name so an agent-chosen name like
/// `[Authorize](https://phishing.example)` cannot turn into a link or break tables/emphasis.
fn escape_markdown_inline(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let bytes = name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i..].starts_with(b"://") {
            out.push_str("\\://");
            i += 3;
            continue;
        }
        let ch = name[i..].chars().next().unwrap();
        if matches!(
            ch,
            '\\' | '[' | ']' | '(' | ')' | '*' | '_' | '`' | '|' | '~' | '<' | '>'
        ) {
            out.push('\\');
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn format_entity_name(name: &str, escape_md: bool) -> String {
    if escape_md {
        escape_markdown_inline(name)
    } else {
        name.to_owned()
    }
}

/// Returns the lowercase UUID when a parenthetical comma-segment is purely a UUID (optionally
/// wrapped in backticks and/or preceded by a short label like `id:`, `agent`, `team`, `task`).
fn uuid_from_only_segment(seg: &str) -> Option<String> {
    let mut s = seg.trim();
    if s.is_empty() {
        return None;
    }
    // Strip optional label prefix such as `id:`, `agent_id:`, `team `, `task:`, etc.
    for prefix in [
        "agent_id",
        "team_id",
        "task_id",
        "run_id",
        "approval_id",
        "connector_id",
        "routine_id",
        "project_id",
        "proposal_id",
        "agent",
        "team",
        "task",
        "run",
        "approval",
        "connector",
        "routine",
        "project",
        "id",
    ] {
        if s.len() > prefix.len()
            && s.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
        {
            let rest = &s[prefix.len()..];
            if let Some(after) = rest
                .strip_prefix(':')
                .or_else(|| rest.strip_prefix('='))
                .or_else(|| rest.strip_prefix(' '))
            {
                s = after.trim();
                break;
            }
        }
    }
    if let Some(inner) = s.strip_prefix('`').and_then(|r| r.strip_suffix('`')) {
        s = inner.trim();
    }
    if is_uuid_bytes(s.as_bytes()) {
        Some(s.to_ascii_lowercase())
    } else {
        None
    }
}

fn should_strip_parenthetical_uuid(uuid: &str, lookup: &EntityLookup) -> bool {
    lookup.known_internal.contains(uuid) || is_uuid_v7_bytes(uuid.as_bytes())
}

fn is_ident_boundary(b: &[u8], idx: usize) -> bool {
    match b.get(idx) {
        None => true,
        Some(&c) => !c.is_ascii_alphanumeric() && !matches!(c, b'_' | b'-' | b'/'),
    }
}

/// Scans a URL starting at `start` (assumed to begin with `http://` or `https://`), preserving
/// balanced parentheses inside the URL (e.g. Wikipedia links) while stopping before an unmatched
/// outer `)`.
fn scan_url(line: &str, start: usize) -> usize {
    let b = line.as_bytes();
    let mut i = start;
    let mut paren_depth = 0usize;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() || matches!(c, b']' | b'>' | b'"' | b'\'' | b'`') {
            break;
        }
        if c == b'(' {
            paren_depth += 1;
            i += 1;
        } else if c == b')' {
            if paren_depth == 0 {
                break;
            }
            paren_depth -= 1;
            i += 1;
        } else {
            i += 1;
        }
    }
    i
}

/// Finds the matching closing `)` for an opening `(` at `open_idx`, respecting balanced nested
/// parentheses, backslash escapes, and inline code spans.
fn find_matching_paren(line: &str, open_idx: usize) -> Option<usize> {
    let b = line.as_bytes();
    let mut depth = 1usize;
    let mut i = open_idx + 1;
    while i < b.len() {
        match b[i] {
            b'\\' if i + 1 < b.len() => i += 2,
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

/// Splits a parenthetical body on top-level commas (outside nested parens and URLs).
fn split_top_level_commas(inner: &str) -> Vec<&str> {
    let b = inner.as_bytes();
    let mut parts = Vec::new();
    let mut seg_start = 0usize;
    let mut paren_depth = 0usize;
    let mut i = 0usize;
    while i < b.len() {
        if (b[i..].starts_with(b"http://") || b[i..].starts_with(b"https://"))
            && (i == 0 || is_ident_boundary(b, i - 1))
        {
            i = scan_url(inner, i);
            continue;
        }
        match b[i] {
            b'(' => {
                paren_depth += 1;
                i += 1;
            }
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                i += 1;
            }
            b',' if paren_depth == 0 => {
                parts.push(&inner[seg_start..i]);
                i += 1;
                seg_start = i;
            }
            _ => i += 1,
        }
    }
    parts.push(&inner[seg_start..]);
    parts
}

/// Tracks CommonMark fenced code blocks (`0..=3` leading spaces, `>= 3` backticks or tildes,
/// no backticks in backtick info strings, matching char and `>=` length with whitespace-only
/// tail to close). Returns `true` when `line` is a fence delimiter or inside an open fence.
fn step_fence(line: &str, fence: &mut Option<(u8, usize)>) -> bool {
    let trimmed_cr = line.strip_suffix('\r').unwrap_or(line);
    let indent = trimmed_cr.bytes().take_while(|&c| c == b' ').count();
    if indent <= 3 {
        let rest = &trimmed_cr[indent..];
        if let Some(&ch) = rest.as_bytes().first()
            && matches!(ch, b'`' | b'~')
        {
            let len = rest.bytes().take_while(|&c| c == ch).count();
            let tail = &rest[len..];
            match *fence {
                None => {
                    if len >= 3 && (ch == b'~' || !tail.contains('`')) {
                        *fence = Some((ch, len));
                        return true;
                    }
                }
                Some((open_ch, open_len)) => {
                    if ch == open_ch
                        && len >= open_len
                        && tail.bytes().all(|c| c == b' ' || c == b'\t')
                    {
                        *fence = None;
                        return true;
                    }
                }
            }
        }
    }
    fence.is_some()
}

/// Returns true when `out` ends with a Markdown block prefix (bullet, ordered list item,
/// blockquote, or heading marker) whose trailing space must not be stripped.
fn ends_with_markdown_prefix(out: &str) -> bool {
    let without_space = match out.strip_suffix(' ') {
        Some(s) => s,
        None => return false,
    };
    let trimmed = without_space.trim_start_matches([' ', '\t']);
    if trimmed.is_empty() {
        return true;
    }
    if matches!(trimmed, "-" | "*" | "+" | ">") {
        return true;
    }
    if trimmed.bytes().all(|c| c == b'#') && trimmed.len() <= 6 {
        return true;
    }
    if let Some(digits) = trimmed
        .strip_suffix('.')
        .or_else(|| trimmed.strip_suffix(')'))
        && !digits.is_empty()
        && digits.bytes().all(|c| c.is_ascii_digit())
    {
        return true;
    }
    false
}

/// Strips redundant parenthetical internal UUIDs (e.g. `Name (`01a2...`)`, `Task #49 (`01a2...`,
/// parent #48)`) and replaces standalone known entity UUIDs with their human names, preserving
/// URLs, Markdown link destinations, filesystem paths, external UUIDv4 IDs, and fenced code blocks.
pub(crate) fn clean_inbox_text(text: &str, lookup: &EntityLookup, escape_md: bool) -> String {
    if !contains_uuid(text) {
        return text.to_owned();
    }
    let mut result = String::with_capacity(text.len());
    let mut fence: Option<(u8, usize)> = None;
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0 {
            result.push('\n');
        }
        if step_fence(line, &mut fence) || !contains_uuid(line) {
            result.push_str(line);
            continue;
        }
        result.push_str(&clean_inbox_line(line, lookup, escape_md));
    }
    result
}

fn clean_inbox_line(line: &str, lookup: &EntityLookup, escape_md: bool) -> String {
    let b = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < b.len() {
        // Preserve Markdown link/image destinations `](...)` verbatim.
        if b[i] == b'('
            && i > 0
            && b[i - 1] == b']'
            && let Some(end) = find_matching_paren(line, i)
        {
            out.push_str(&line[i..=end]);
            i = end + 1;
            continue;
        }
        // Preserve URLs intact (including balanced parentheses).
        if (b[i..].starts_with(b"http://") || b[i..].starts_with(b"https://"))
            && (i == 0 || is_ident_boundary(b, i - 1))
        {
            let end = scan_url(line, i);
            out.push_str(&line[i..end]);
            i = end;
            continue;
        }
        // Balanced parenthetical `(...)` containing a UUID (skipping bare URL parentheticals).
        if b[i] == b'('
            && let Some(end) = find_matching_paren(line, i)
        {
            let inner = &line[i + 1..end];
            let trimmed_inner = inner.trim();
            let starts_with_url = trimmed_inner.starts_with("http://")
                || trimmed_inner.starts_with("https://")
                || trimmed_inner.starts_with("<http://")
                || trimmed_inner.starts_with("<https://");
            if !starts_with_url && contains_uuid(inner) {
                let mut changed = false;
                let mut kept = Vec::new();
                for seg in split_top_level_commas(inner) {
                    if let Some(uuid) = uuid_from_only_segment(seg)
                        && should_strip_parenthetical_uuid(&uuid, lookup)
                    {
                        changed = true;
                        continue;
                    }
                    let cleaned = clean_inbox_line(seg.trim(), lookup, escape_md);
                    if cleaned != seg.trim() {
                        changed = true;
                    }
                    if !cleaned.is_empty() {
                        kept.push(cleaned);
                    }
                }
                if changed {
                    if kept.is_empty() {
                        if out.ends_with(' ') && !ends_with_markdown_prefix(&out) {
                            out.pop();
                        } else if b.get(end + 1) == Some(&b' ') {
                            // Avoid leaving a leading space at line start or double space after `- `.
                            i = end + 2;
                            continue;
                        }
                    } else {
                        out.push('(');
                        out.push_str(&kept.join(", "));
                        out.push(')');
                    }
                    i = end + 1;
                    continue;
                }
            }
        }
        // Standalone UUID (backticked or bare).
        if b[i] == b'`'
            && i + 38 <= b.len()
            && b[i + 37] == b'`'
            && is_uuid_bytes(&b[i + 1..i + 37])
        {
            let key = line[i + 1..i + 37].to_ascii_lowercase();
            if let Some(name) = lookup.names.get(&key) {
                out.push_str(&format_entity_name(name, escape_md));
                i += 38;
                continue;
            }
        }
        if i + 36 <= b.len()
            && is_uuid_bytes(&b[i..i + 36])
            && (i == 0 || is_ident_boundary(b, i - 1))
            && is_ident_boundary(b, i + 36)
        {
            let key = line[i..i + 36].to_ascii_lowercase();
            if let Some(name) = lookup.names.get(&key) {
                out.push_str(&format_entity_name(name, escape_md));
                i += 36;
                continue;
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn sanitize_inbox_items(conn: &Connection, items: &mut [InboxItem]) -> Result<()> {
    let mut candidates = HashSet::new();
    for item in items.iter() {
        collect_candidate_uuids(&item.title, &mut candidates);
        collect_candidate_uuids(&item.body, &mut candidates);
    }
    if candidates.is_empty() {
        return Ok(());
    }
    let lookup = load_entity_lookup(conn, &candidates)?;
    for item in items {
        if contains_uuid(&item.title) {
            let cleaned = clean_inbox_text(&item.title, &lookup, false);
            if !cleaned.trim().is_empty() {
                item.title = cleaned;
            }
        }
        if contains_uuid(&item.body) {
            item.body = clean_inbox_text(&item.body, &lookup, true);
        }
    }
    Ok(())
}

fn validate_agent_notice(params: &AgentNoticeParams) -> Result<(String, String, Vec<String>)> {
    let title = params.title.trim();
    if title.is_empty() {
        return Err(StoreError::Invalid("Give it a title.".into()));
    }
    if title.contains('\n') || title.contains('\r') {
        return Err(StoreError::Invalid("The title must be one line.".into()));
    }
    if title.chars().count() > INBOX_TITLE_CHARS {
        return Err(StoreError::Invalid(format!(
            "The title is at most {INBOX_TITLE_CHARS} characters."
        )));
    }
    let body = params.body.trim();
    if body.chars().count() > INBOX_BODY_CHARS {
        return Err(StoreError::Invalid(format!(
            "The body is at most {INBOX_BODY_CHARS} characters."
        )));
    }
    if params.wait
        && !matches!(
            params.kind,
            AgentFlagKind::Question | AgentFlagKind::ActionNeeded | AgentFlagKind::Decision
        )
    {
        return Err(StoreError::Invalid(
            "wait is only for a question, action_needed, or a decision.".into(),
        ));
    }
    let mut cleaned_options = Vec::new();
    match params.kind {
        AgentFlagKind::Decision => {
            for opt in &params.options {
                let o = opt.trim();
                if o.is_empty() {
                    return Err(StoreError::Invalid("Options cannot be empty.".into()));
                }
                if o.chars().count() > INBOX_TITLE_CHARS {
                    return Err(StoreError::Invalid(format!(
                        "An option is at most {INBOX_TITLE_CHARS} characters."
                    )));
                }
                if cleaned_options
                    .iter()
                    .any(|existing: &String| existing == o)
                {
                    return Err(StoreError::Invalid("Options must be distinct.".into()));
                }
                cleaned_options.push(o.to_owned());
            }
            if !(INBOX_MIN_OPTIONS..=INBOX_MAX_OPTIONS).contains(&cleaned_options.len()) {
                return Err(StoreError::Invalid(format!(
                    "A decision needs {INBOX_MIN_OPTIONS} to {INBOX_MAX_OPTIONS} options."
                )));
            }
        }
        _ => {
            if !params.options.is_empty() {
                return Err(StoreError::Invalid(
                    "options is only for a decision.".into(),
                ));
            }
        }
    }
    Ok((title.to_owned(), body.to_owned(), cleaned_options))
}

fn normalize_inbox_compare(text: &str) -> String {
    let collapsed: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed
        .trim_end_matches(['.', '!', '?', ':', ';', '…', '—', '–', '-'])
        .trim()
        .to_lowercase()
}

fn adapter_label(adapter: zerohead_core::AdapterKind) -> &'static str {
    match adapter {
        zerohead_core::AdapterKind::ClaudeCode => "Claude Code",
        zerohead_core::AdapterKind::Codex => "Codex",
        zerohead_core::AdapterKind::Opencode => "OpenCode",
        zerohead_core::AdapterKind::Cursor => "Cursor",
        zerohead_core::AdapterKind::Pi => "Pi",
        zerohead_core::AdapterKind::Antigravity => "Antigravity",
        zerohead_core::AdapterKind::Http => "HTTP",
        zerohead_core::AdapterKind::Process => "Process",
    }
}

/// Inserts or updates a system Inbox item by its `cause_key` inside the caller's transaction.
/// If an item with that `cause_key` was previously closed, it is reopened unread.
pub(super) fn upsert_system_item(
    tx: &Transaction<'_>,
    draft: SystemInboxDraft,
    now: i64,
) -> Result<InboxItem> {
    let title = clip_chars(draft.title.trim(), INBOX_TITLE_CHARS);
    let mut body = clip_chars(draft.body.trim(), INBOX_BODY_CHARS);
    let norm_title = normalize_inbox_compare(&title);
    if !body.is_empty() && !norm_title.is_empty() && normalize_inbox_compare(&body) == norm_title {
        body.clear();
    }
    let existing: Option<(String, Option<i64>)> = tx
        .query_row(
            "SELECT id, done_at FROM inbox_items WHERE cause_key = ?1",
            [draft.cause_key.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let id = match existing {
        Some((existing_id, done_at)) => {
            if done_at.is_some() {
                // Reopen unread when the cause recurs after being closed.
                tx.execute(
                    "UPDATE inbox_items
                     SET kind = ?2, title = ?3, body = ?4,
                         agent_id = ?5, task_id = ?6, run_id = ?7,
                         routine_id = ?8, approval_id = ?9, connector_id = ?10,
                         read_at = NULL, done_at = NULL, updated_at = ?11
                     WHERE id = ?1",
                    params![
                        existing_id,
                        enum_str(&draft.kind),
                        title,
                        body,
                        draft.agent_id.as_ref().map(AgentId::as_str),
                        draft.task_id.as_ref().map(TaskId::as_str),
                        draft.run_id.as_ref().map(RunId::as_str),
                        draft.routine_id.as_ref().map(RoutineId::as_str),
                        draft.approval_id.as_ref().map(ApprovalId::as_str),
                        draft.connector_id.as_ref().map(ConnectorId::as_str),
                        now,
                    ],
                )?;
            } else {
                // Already open: refresh its words without clobbering `read_at`.
                tx.execute(
                    "UPDATE inbox_items
                     SET kind = ?2, title = ?3, body = ?4,
                         agent_id = ?5, task_id = ?6, run_id = ?7,
                         routine_id = ?8, approval_id = ?9, connector_id = ?10,
                         updated_at = ?11
                     WHERE id = ?1",
                    params![
                        existing_id,
                        enum_str(&draft.kind),
                        title,
                        body,
                        draft.agent_id.as_ref().map(AgentId::as_str),
                        draft.task_id.as_ref().map(TaskId::as_str),
                        draft.run_id.as_ref().map(RunId::as_str),
                        draft.routine_id.as_ref().map(RoutineId::as_str),
                        draft.approval_id.as_ref().map(ApprovalId::as_str),
                        draft.connector_id.as_ref().map(ConnectorId::as_str),
                        now,
                    ],
                )?;
            }
            InboxItemId::from(existing_id)
        }
        None => {
            let id = InboxItemId::new();
            tx.execute(
                "INSERT INTO inbox_items (
                     id, cause_key, kind, source, title, body, options_json,
                     agent_id, task_id, run_id, routine_id, approval_id, connector_id,
                     read_at, done_at, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, 'system', ?4, ?5, '[]', ?6, ?7, ?8, ?9, ?10, ?11, NULL, NULL, ?12, ?12)",
                params![
                    id.as_str(),
                    draft.cause_key,
                    enum_str(&draft.kind),
                    title,
                    body,
                    draft.agent_id.as_ref().map(AgentId::as_str),
                    draft.task_id.as_ref().map(TaskId::as_str),
                    draft.run_id.as_ref().map(RunId::as_str),
                    draft.routine_id.as_ref().map(RoutineId::as_str),
                    draft.approval_id.as_ref().map(ApprovalId::as_str),
                    draft.connector_id.as_ref().map(ConnectorId::as_str),
                    now,
                ],
            )?;
            id
        }
    };
    get_item(tx, &id)
}

/// Inserts a skill-proposal Inbox item (`plan/33` §4.3).
#[allow(clippy::too_many_arguments)]
pub(super) fn upsert_skill_proposal_item(
    tx: &Transaction<'_>,
    cause_key: &str,
    proposal_id: &str,
    kind: InboxItemKind,
    source: zerohead_core::InboxItemSource,
    title: &str,
    body: &str,
    agent_id: &AgentId,
    task_id: Option<&TaskId>,
    run_id: Option<&RunId>,
    now: i64,
) -> Result<InboxItem> {
    let title = clip_chars(title.trim(), INBOX_TITLE_CHARS);
    let body = clip_chars(body.trim(), INBOX_BODY_CHARS);
    let id = InboxItemId::new();
    tx.execute(
        "INSERT INTO inbox_items (
             id, cause_key, kind, source, title, body, options_json,
             agent_id, task_id, run_id, proposal_id,
             read_at, done_at, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[]', ?7, ?8, ?9, ?10, NULL, NULL, ?11, ?11)",
        params![
            id.as_str(),
            cause_key,
            enum_str(&kind),
            enum_str(&source),
            title,
            body,
            agent_id.as_str(),
            task_id.map(TaskId::as_str),
            run_id.map(RunId::as_str),
            proposal_id,
            now,
        ],
    )?;
    get_item(tx, &id)
}

/// Closes an open item by its `cause_key`, marking it both done and read.
pub(super) fn close_by_cause(
    tx: &Transaction<'_>,
    cause_key: &str,
    now: i64,
) -> Result<Option<InboxItem>> {
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM inbox_items WHERE cause_key = ?1 AND done_at IS NULL",
            [cause_key],
            |row| row.get(0),
        )
        .optional()?;
    let Some(id) = existing else {
        return Ok(None);
    };
    tx.execute(
        "UPDATE inbox_items
         SET done_at = ?2, read_at = COALESCE(read_at, ?2), updated_at = ?2
         WHERE id = ?1",
        params![id, now],
    )?;
    Ok(Some(get_item(tx, &InboxItemId::from(id))?))
}

/// Closes any open `question`, `action_needed`, or `decision` Inbox items tied to `task_id`.
pub(super) fn close_open_questions_for_task(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    now: i64,
) -> Result<Vec<InboxItem>> {
    let ids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM inbox_items
             WHERE task_id = ?1 AND kind IN ('question', 'action_needed', 'decision') AND done_at IS NULL",
        )?;
        let rows = stmt.query_map([task_id.as_str()], |row| row.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let mut closed = Vec::with_capacity(ids.len());
    for id in ids {
        tx.execute(
            "UPDATE inbox_items
             SET done_at = ?2, read_at = COALESCE(read_at, ?2), updated_at = ?2
             WHERE id = ?1",
            params![id, now],
        )?;
        closed.push(get_item(tx, &InboxItemId::from(id))?);
    }
    Ok(closed)
}

pub(super) fn has_open_agent_flag_for_task(tx: &Transaction<'_>, task_id: &TaskId) -> Result<bool> {
    let exists: i64 = tx.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM inbox_items
             WHERE task_id = ?1 AND source = 'agent'
               AND (done_at IS NULL OR read_at IS NULL)
         )",
        [task_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(exists != 0)
}

pub(super) fn has_open_child_tasks(tx: &Transaction<'_>, task_id: &TaskId) -> Result<bool> {
    let exists: i64 = tx.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM tasks
             WHERE parent_task_id = ?1 AND status NOT IN ('done', 'cancelled')
         )",
        [task_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(exists != 0)
}

fn blocked_task_has_non_owner_reason(tx: &Transaction<'_>, task_id: &TaskId) -> Result<bool> {
    let open_blockers: i64 = tx.query_row(
        "SELECT COUNT(*) FROM task_blockers b
         JOIN tasks o ON o.id = b.blocked_by_task_id
         WHERE b.task_id = ?1 AND o.status NOT IN ('done', 'cancelled')",
        [task_id.as_str()],
        |row| row.get(0),
    )?;
    if open_blockers > 0 {
        return Ok(true);
    }
    if has_open_child_tasks(tx, task_id)? {
        return Ok(true);
    }
    let pending_approvals: i64 = tx.query_row(
        "SELECT COUNT(*) FROM approvals WHERE task_id = ?1 AND status = 'pending'",
        [task_id.as_str()],
        |row| row.get(0),
    )?;
    if pending_approvals > 0 {
        return Ok(true);
    }
    if has_open_agent_flag_for_task(tx, task_id)? {
        return Ok(true);
    }
    task_waiting_on_manager_report(tx, task_id)
}

fn close_system_blocked_items(tx: &Transaction<'_>, task_id: &TaskId, now: i64) -> Result<()> {
    close_by_cause(tx, &format!("task_question:{task_id}"), now)?;
    close_by_cause(tx, &format!("task_blocked:{task_id}"), now)?;
    Ok(())
}

pub(super) fn task_waiting_on_manager_report(
    tx: &Transaction<'_>,
    task_id: &TaskId,
) -> Result<bool> {
    let exists: i64 = tx.query_row(
        "SELECT EXISTS (
             SELECT 1 FROM agent_reports ar
             JOIN tasks mt ON mt.id = ar.manager_task_id
             WHERE ar.source_task_id = ?1 AND ar.wait_blocked = 1
               AND ar.answered_at IS NULL AND mt.status NOT IN ('done', 'cancelled')
         )",
        [task_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(exists != 0)
}

/// Checks whether a task is waiting on a manager's report reply (public helper for live.rs).
impl CompanyDb {
    pub fn task_waiting_on_manager(&self, task_id: &TaskId) -> Result<bool> {
        let exists: i64 = self.conn().query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM agent_reports ar
                 JOIN tasks mt ON mt.id = ar.manager_task_id
                 WHERE ar.source_task_id = ?1 AND ar.wait_blocked = 1
                   AND ar.answered_at IS NULL AND mt.status NOT IN ('done', 'cancelled')
             )",
            [task_id.as_str()],
            |row| row.get(0),
        )?;
        Ok(exists != 0)
    }
}

fn last_run_result_for_task(tx: &Transaction<'_>, task_id: &TaskId) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT result_text FROM runs
             WHERE task_id = ?1 AND result_text IS NOT NULL AND trim(result_text) != ''
             ORDER BY COALESCE(finished_at, updated_at) DESC, created_at DESC LIMIT 1",
            [task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?)
}

fn last_agent_comment_for_task(tx: &Transaction<'_>, task_id: &TaskId) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT body FROM task_comments
             WHERE task_id = ?1 AND author LIKE 'agent:%' AND trim(body) != ''
             ORDER BY created_at DESC LIMIT 1",
            [task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?)
}

/// Keeps task-derived Inbox items in sync inside the task's own transaction:
/// - team task waiting on owner to pick an agent (`team_task:<id>`)
/// - task moved to In review by an agent (`task_in_review:<id>`)
/// - task blocked with a question for the owner (`task_question:<id>`)
/// - routine's task finished (`routine_result:<id>`)
pub(super) fn sync_task_inbox(
    tx: &Transaction<'_>,
    before: Option<&Task>,
    after: &Task,
    actor: &Actor,
    now: i64,
) -> Result<()> {
    // 0. If this is an open child task, its parent is waiting on delegated child work,
    //    so close any stale system blocked-task Inbox item on the parent.
    if let Some(parent_id) = &after.parent_task_id
        && !after.status.is_closed()
    {
        close_system_blocked_items(tx, parent_id, now)?;
    }

    // 1. Team task waiting on the owner to pick an agent.
    let team_cause = format!("team_task:{}", after.id);
    if let Some(team_id) = &after.assignee_team_id
        && after.asked_agent_id.is_none()
        && !after.status.is_closed()
    {
        let team_name: String = tx
            .query_row(
                "SELECT name FROM teams WHERE id = ?1",
                [team_id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or_else(|| "a team".to_owned());
        upsert_system_item(
            tx,
            SystemInboxDraft {
                cause_key: team_cause,
                kind: InboxItemKind::TeamTask,
                title: format!("Pick an agent in {team_name}"),
                body: after.title.clone(),
                agent_id: None,
                task_id: Some(after.id.clone()),
                run_id: None,
                routine_id: None,
                approval_id: None,
                connector_id: None,
            },
            now,
        )?;
    } else {
        close_by_cause(tx, &team_cause, now)?;
    }

    // 2. Agent moved a task to In review.
    let review_cause = format!("task_in_review:{}", after.id);
    if after.status == TaskStatus::InReview {
        let just_entered = before.is_none_or(|b| b.status != TaskStatus::InReview);
        if just_entered && matches!(actor, Actor::Agent(_)) {
            let body = last_agent_comment_for_task(tx, &after.id)?
                .or(last_run_result_for_task(tx, &after.id)?)
                .unwrap_or_default();
            upsert_system_item(
                tx,
                SystemInboxDraft {
                    cause_key: review_cause,
                    kind: InboxItemKind::InReview,
                    title: after.title.clone(),
                    body,
                    agent_id: actor
                        .agent_id()
                        .cloned()
                        .or_else(|| after.assignee_agent_id.clone()),
                    task_id: Some(after.id.clone()),
                    run_id: None,
                    routine_id: None,
                    approval_id: None,
                    connector_id: None,
                },
                now,
            )?;
        }
    } else {
        close_by_cause(tx, &review_cause, now)?;
    }

    // 3. Task blocked: only emit `InboxItemKind::Question` when an actual question (`?`) exists
    //    and the task is not waiting on blockers, open child tasks, pending approvals, an open
    //    agent flag, or a manager report. Declarative standalone blockers without `?` emit
    //    `InboxItemKind::ActionNeeded` (`task_blocked:<id>`) so they land under Needs you and push
    //    without being mislabeled as `Question`.
    let question_cause = format!("task_question:{}", after.id);
    let blocked_cause = format!("task_blocked:{}", after.id);
    if after.status == TaskStatus::Blocked {
        if blocked_task_has_non_owner_reason(tx, &after.id)? {
            close_system_blocked_items(tx, &after.id, now)?;
        } else if before.is_none_or(|b| b.status != TaskStatus::Blocked)
            && matches!(actor, Actor::Agent(_))
        {
            let comment = last_agent_comment_for_task(tx, &after.id)?;
            let run_result = last_run_result_for_task(tx, &after.id)?;
            let question_body = comment
                .as_deref()
                .filter(|t| text_contains_question(t))
                .or_else(|| run_result.as_deref().filter(|t| text_contains_question(t)));
            if let Some(body) = question_body {
                close_by_cause(tx, &blocked_cause, now)?;
                upsert_system_item(
                    tx,
                    SystemInboxDraft {
                        cause_key: question_cause,
                        kind: InboxItemKind::Question,
                        title: after.title.clone(),
                        body: body.to_owned(),
                        agent_id: after.assignee_agent_id.clone(),
                        task_id: Some(after.id.clone()),
                        run_id: None,
                        routine_id: None,
                        approval_id: None,
                        connector_id: None,
                    },
                    now,
                )?;
            } else {
                close_by_cause(tx, &question_cause, now)?;
                if let Some(body) = comment.or(run_result)
                    && !body.trim().is_empty()
                {
                    upsert_system_item(
                        tx,
                        SystemInboxDraft {
                            cause_key: blocked_cause,
                            kind: InboxItemKind::ActionNeeded,
                            title: after.title.clone(),
                            body,
                            agent_id: after.assignee_agent_id.clone(),
                            task_id: Some(after.id.clone()),
                            run_id: None,
                            routine_id: None,
                            approval_id: None,
                            connector_id: None,
                        },
                        now,
                    )?;
                }
            }
        }
    } else {
        close_system_blocked_items(tx, &after.id, now)?;
        if after.status.is_closed() || matches!(actor, Actor::User) {
            close_open_questions_for_task(tx, &after.id, now)?;
        }
    }

    // 4. Routine's task finished (`plan/29` §5).
    if after.status == TaskStatus::Done && before.is_none_or(|b| b.status != TaskStatus::Done) {
        let routine_info: Option<(String, String)> = tx
            .query_row(
                "SELECT r.id, r.title FROM tasks t
                 JOIN routines r ON r.id = t.routine_id
                 WHERE t.id = ?1",
                [after.id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((routine_id, routine_title)) = routine_info {
            let body = last_run_result_for_task(tx, &after.id)?
                .or(last_agent_comment_for_task(tx, &after.id)?)
                .unwrap_or_default();
            upsert_system_item(
                tx,
                SystemInboxDraft {
                    cause_key: format!("routine_result:{}", after.id),
                    kind: InboxItemKind::RoutineResult,
                    title: routine_title,
                    body,
                    agent_id: after.assignee_agent_id.clone(),
                    task_id: Some(after.id.clone()),
                    run_id: None,
                    routine_id: Some(RoutineId::from(routine_id)),
                    approval_id: None,
                    connector_id: None,
                },
                now,
            )?;
        }
    }

    Ok(())
}

/// Refreshes a blocked task's Inbox item after a run finishes: emits `task_question:<id>`
/// (`InboxItemKind::Question`) ONLY when an actual question (`?`) is present in the run result or
/// latest agent comment; otherwise closes any stale `task_question:<id>` and records
/// `InboxItemKind::ActionNeeded` (`task_blocked:<id>`) when the agent left blocker context.
pub(super) fn sync_blocked_task_after_run(tx: &Transaction<'_>, run: &Run, now: i64) -> Result<()> {
    let Some(task_id) = &run.task_id else {
        return Ok(());
    };
    let task = match get_task(tx, task_id) {
        Ok(task) => task,
        Err(StoreError::NotFound(_)) => return Ok(()),
        Err(error) => return Err(error),
    };
    if task.status != TaskStatus::Blocked {
        return Ok(());
    }
    if blocked_task_has_non_owner_reason(tx, task_id)? {
        close_system_blocked_items(tx, task_id, now)?;
        return Ok(());
    }
    let run_text = run
        .result_text
        .as_deref()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned);
    let comment_text = last_agent_comment_for_task(tx, task_id)?;
    let question_cause = format!("task_question:{}", task.id);
    let blocked_cause = format!("task_blocked:{}", task.id);

    let question_body = run_text
        .as_deref()
        .filter(|t| text_contains_question(t))
        .or_else(|| {
            comment_text
                .as_deref()
                .filter(|t| text_contains_question(t))
        });
    if let Some(body) = question_body {
        close_by_cause(tx, &blocked_cause, now)?;
        upsert_system_item(
            tx,
            SystemInboxDraft {
                cause_key: question_cause,
                kind: InboxItemKind::Question,
                title: task.title,
                body: body.to_owned(),
                agent_id: task
                    .assignee_agent_id
                    .or_else(|| Some(run.agent_id.clone())),
                task_id: Some(task.id),
                run_id: Some(run.id.clone()),
                routine_id: None,
                approval_id: None,
                connector_id: None,
            },
            now,
        )?;
    } else {
        close_by_cause(tx, &question_cause, now)?;
        if let Some(body) = run_text.or(comment_text)
            && !body.trim().is_empty()
        {
            upsert_system_item(
                tx,
                SystemInboxDraft {
                    cause_key: blocked_cause,
                    kind: InboxItemKind::ActionNeeded,
                    title: task.title,
                    body,
                    agent_id: task
                        .assignee_agent_id
                        .or_else(|| Some(run.agent_id.clone())),
                    task_id: Some(task.id),
                    run_id: Some(run.id.clone()),
                    routine_id: None,
                    approval_id: None,
                    connector_id: None,
                },
                now,
            )?;
        } else {
            close_by_cause(tx, &blocked_cause, now)?;
        }
    }
    Ok(())
}

/// Records an Inbox item for a failed or timed-out run inside the run-finish transaction.
pub(super) fn record_failed_run_inbox(
    tx: &Transaction<'_>,
    run: &Run,
    now: i64,
) -> Result<Option<InboxItem>> {
    if !matches!(run.status, RunStatus::Failed | RunStatus::TimedOut) {
        return Ok(None);
    }
    let title = match run.status {
        RunStatus::TimedOut => "Run timed out".to_owned(),
        _ => "Run failed".to_owned(),
    };
    let body = run
        .error
        .as_deref()
        .and_then(first_non_empty_line)
        .unwrap_or("")
        .to_owned();
    let item = upsert_system_item(
        tx,
        SystemInboxDraft {
            cause_key: format!("failed_run:{}", run.id),
            kind: InboxItemKind::FailedRun,
            title,
            body,
            agent_id: Some(run.agent_id.clone()),
            task_id: run.task_id.clone(),
            run_id: Some(run.id.clone()),
            routine_id: None,
            approval_id: None,
            connector_id: None,
        },
        now,
    )?;
    Ok(Some(item))
}

/// Marks a failed run's Inbox item read/done when `runs.mark_seen` is called.
pub(super) fn mark_failed_run_inbox_seen(
    tx: &Transaction<'_>,
    run_id: &RunId,
    now: i64,
) -> Result<Option<InboxItem>> {
    close_by_cause(tx, &format!("failed_run:{run_id}"), now)
}

/// Records an Inbox item for a new pending approval inside the approval transaction.
pub(super) fn record_approval_inbox(
    tx: &Transaction<'_>,
    approval: &Approval,
    now: i64,
) -> Result<InboxItem> {
    let body = if let Some(ext) = &approval.external {
        let summary = ext.arguments_summary.trim();
        if summary.is_empty() || summary == "{}" {
            String::new()
        } else {
            summary.to_owned()
        }
    } else if let Some(hire) = &approval.hire {
        let role = hire.title.trim();
        let role = if role.is_empty() {
            hire.name.trim()
        } else {
            role
        };
        let tool = match hire
            .model
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            Some(model) => format!("{} ({model})", adapter_label(hire.adapter)),
            None => adapter_label(hire.adapter).to_owned(),
        };
        let reason = hire.reason.trim();
        if reason.is_empty() {
            format!("{role} on {tool}")
        } else {
            format!("{role} on {tool} — {reason}")
        }
    } else {
        approval.details.clone()
    };
    if let Some(task_id) = &approval.task_id {
        close_system_blocked_items(tx, task_id, now)?;
    }
    upsert_system_item(
        tx,
        SystemInboxDraft {
            cause_key: format!("approval:{}", approval.id),
            kind: InboxItemKind::Approval,
            title: approval.title.clone(),
            body,
            agent_id: Some(approval.agent_id.clone()),
            task_id: approval.task_id.clone(),
            run_id: Some(approval.run_id.clone()),
            routine_id: None,
            approval_id: Some(approval.id.clone()),
            connector_id: None,
        },
        now,
    )
}

/// Closes an approval's Inbox item when the approval is decided or retired.
pub(super) fn close_approval_inbox(
    tx: &Transaction<'_>,
    approval_id: &ApprovalId,
    now: i64,
) -> Result<Option<InboxItem>> {
    close_by_cause(tx, &format!("approval:{approval_id}"), now)
}

/// Records an Inbox item when a routine pauses itself (its agent was archived or deleted).
pub(super) fn record_routine_paused_inbox(
    tx: &Transaction<'_>,
    routine_id: &RoutineId,
    routine_title: &str,
    agent_id: &AgentId,
    note: &str,
    now: i64,
) -> Result<InboxItem> {
    upsert_system_item(
        tx,
        SystemInboxDraft {
            cause_key: format!("routine_paused:{routine_id}"),
            kind: InboxItemKind::RoutinePaused,
            title: routine_title.to_owned(),
            body: note.to_owned(),
            agent_id: Some(agent_id.clone()),
            task_id: None,
            run_id: None,
            routine_id: Some(routine_id.clone()),
            approval_id: None,
            connector_id: None,
        },
        now,
    )
}

/// Closes a routine's paused Inbox item when the routine is resumed or deleted.
pub(super) fn close_routine_paused_inbox(
    tx: &Transaction<'_>,
    routine_id: &RoutineId,
    now: i64,
) -> Result<Option<InboxItem>> {
    close_by_cause(tx, &format!("routine_paused:{routine_id}"), now)
}

/// Records an Inbox item when a Composio account expires.
pub(super) fn record_expired_account_inbox(
    tx: &Transaction<'_>,
    connector_id: &ConnectorId,
    connector_name: &str,
    now: i64,
) -> Result<InboxItem> {
    upsert_system_item(
        tx,
        SystemInboxDraft {
            cause_key: format!("expired_account:{connector_id}"),
            kind: InboxItemKind::ExpiredAccount,
            title: format!("{connector_name} expired"),
            body: "Reconnect to restore agent access.".to_owned(),
            agent_id: None,
            task_id: None,
            run_id: None,
            routine_id: None,
            approval_id: None,
            connector_id: Some(connector_id.clone()),
        },
        now,
    )
}

/// Closes an expired-account Inbox item when the account is reconnected or deleted.
pub(super) fn close_expired_account_inbox(
    tx: &Transaction<'_>,
    connector_id: &ConnectorId,
    now: i64,
) -> Result<Option<InboxItem>> {
    close_by_cause(tx, &format!("expired_account:{connector_id}"), now)
}

/// When a team task's `asked_agent_id` is cleared (e.g. `release_ask`, `settle_asks`,
/// `fail_orphaned_runs`), sync every affected team task's Inbox item inside the same transaction.
pub(super) fn sync_team_task_inbox_by_id(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    now: i64,
) -> Result<()> {
    let task = match get_task(tx, task_id) {
        Ok(task) => task,
        Err(StoreError::NotFound(_)) => return Ok(()),
        Err(error) => return Err(error),
    };
    sync_task_inbox(tx, Some(&task), &task, &Actor::System, now)
}

/// When a comment is posted on a manager's report task by that manager (or the owner), marks the
/// report answered and — if the employee's task waited (`wait: true`) — copies the reply onto the
/// employee's task, unblocks it, and wakes the employee once.
pub(super) fn handle_report_task_comment(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    actor: &Actor,
    body: &str,
    now: i64,
) -> Result<Option<ReportReplyPropagation>> {
    let report: Option<(String, String, String, Option<String>, i64)> = tx
        .query_row(
            "SELECT id, from_agent_id, to_agent_id, source_task_id, wait_blocked
             FROM agent_reports
             WHERE manager_task_id = ?1 AND answered_at IS NULL
             ORDER BY created_at DESC LIMIT 1",
            [task_id.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((report_id, from_agent_id, to_agent_id, source_task_id, wait_blocked)) = report else {
        return Ok(None);
    };
    let is_manager = actor.agent_id().map(AgentId::as_str) == Some(to_agent_id.as_str());
    let is_owner = matches!(actor, Actor::User);
    if !is_manager && !is_owner {
        return Ok(None);
    }
    tx.execute(
        "UPDATE agent_reports SET answered_at = ?2, updated_at = ?2 WHERE id = ?1",
        params![report_id, now],
    )?;
    if wait_blocked == 0 {
        return Ok(None);
    }
    let Some(source_id) = source_task_id.map(TaskId::from) else {
        return Ok(None);
    };
    let source_before = match get_task(tx, &source_id) {
        Ok(task) => task,
        Err(StoreError::NotFound(_)) => return Ok(None),
        Err(error) => return Err(error),
    };
    if source_before.status.is_closed() {
        return Ok(None);
    }
    let copied_comment = TaskComment {
        id: CommentId::new(),
        task_id: source_id.clone(),
        author: actor.clone(),
        body: body.to_owned(),
        invocation: None,
        created_at: now,
    };
    tx.execute(
        "INSERT INTO task_comments (id, task_id, author, body, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            copied_comment.id.as_str(),
            source_id.as_str(),
            actor.to_string(),
            copied_comment.body,
            now,
        ],
    )?;
    insert_activity(
        tx,
        actor,
        "comment.created",
        "task",
        source_id.as_str(),
        json!({"comment_id": copied_comment.id, "from_report_task_id": task_id}),
        now,
    )?;
    let source_after = if source_before.status == TaskStatus::Blocked {
        let (_, updated) = update_task_inner(
            tx,
            &source_id,
            TaskPatch {
                status: Some(TaskStatus::Todo),
                ..TaskPatch::default()
            },
        )?;
        sync_task_inbox(tx, Some(&source_before), &updated, actor, now)?;
        updated
    } else {
        source_before
    };
    let employee = AgentId::from(from_agent_id);
    if source_after.assignee_agent_id.as_ref() == Some(&employee)
        && actor.agent_id() != Some(&employee)
    {
        insert_wakeup(tx, &employee, Some(&source_id), WakeReason::Comment, now)?;
    }
    Ok(Some(ReportReplyPropagation {
        source_task: source_after,
        copied_comment,
    }))
}

fn flag_for_owner_in_tx(
    tx: &Transaction<'_>,
    params: &AgentNoticeParams,
    title: &str,
    body: &str,
    options: &[String],
    tool_action: &str,
    now: i64,
) -> Result<OwnerFlagOutcome> {
    let options_json =
        serde_json::to_string(options).map_err(|error| StoreError::Conflict(error.to_string()))?;
    let inbox_kind: InboxItemKind = params.kind.into();

    if let Some(task_id) = &params.task_id {
        let _ = get_task(tx, task_id)?;
    }

    // One open item per task per agent: replace an older open/unread one on the same task.
    let existing_id: Option<String> = if let Some(task_id) = &params.task_id {
        tx.query_row(
            "SELECT id FROM inbox_items
             WHERE agent_id = ?1 AND source = 'agent' AND task_id = ?2
               AND (done_at IS NULL OR read_at IS NULL)
             ORDER BY updated_at DESC LIMIT 1",
            params![params.agent_id.as_str(), task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?
    } else {
        None
    };

    let (item_id, replaced) = match existing_id {
        Some(id) => {
            tx.execute(
                "UPDATE inbox_items
                 SET kind = ?2, title = ?3, body = ?4, options_json = ?5,
                     run_id = ?6, read_at = NULL, done_at = NULL, updated_at = ?7
                 WHERE id = ?1",
                params![
                    id,
                    enum_str(&inbox_kind),
                    title,
                    body,
                    options_json,
                    params.run_id.as_ref().map(RunId::as_str),
                    now,
                ],
            )?;
            (InboxItemId::from(id), true)
        }
        None => {
            let unread: i64 = tx.query_row(
                "SELECT COUNT(*) FROM inbox_items
                 WHERE agent_id = ?1 AND source = 'agent'
                   AND read_at IS NULL AND done_at IS NULL",
                [params.agent_id.as_str()],
                |row| row.get(0),
            )?;
            if unread >= INBOX_MAX_UNREAD_PER_AGENT as i64 {
                return Err(StoreError::Conflict(format!(
                    "The owner has {INBOX_MAX_UNREAD_PER_AGENT} unread items from you. Put this in your result, or wait until they are read."
                )));
            }
            let id = InboxItemId::new();
            tx.execute(
                "INSERT INTO inbox_items (
                     id, cause_key, kind, source, title, body, options_json,
                     agent_id, task_id, run_id, routine_id, approval_id, connector_id,
                     read_at, done_at, created_at, updated_at
                 ) VALUES (?1, NULL, ?2, 'agent', ?3, ?4, ?5, ?6, ?7, ?8, NULL, NULL, NULL, NULL, NULL, ?9, ?9)",
                params![
                    id.as_str(),
                    enum_str(&inbox_kind),
                    title,
                    body,
                    options_json,
                    params.agent_id.as_str(),
                    params.task_id.as_ref().map(TaskId::as_str),
                    params.run_id.as_ref().map(RunId::as_str),
                    now,
                ],
            )?;
            (id, false)
        }
    };

    // Whenever an agent explicitly flags the owner for a task (any kind, with or without `wait`),
    // close any generic system blocked-task item on that task so it never duplicates or mislabels.
    let mut blocked_task = None;
    if let Some(task_id) = &params.task_id {
        if params.wait {
            let current = get_task(tx, task_id)?;
            if !current.status.is_closed() && current.status != TaskStatus::Blocked {
                let (_, updated) = update_task_inner(
                    tx,
                    task_id,
                    TaskPatch {
                        status: Some(TaskStatus::Blocked),
                        ..TaskPatch::default()
                    },
                )?;
                blocked_task = Some(updated);
            }
        }
        close_system_blocked_items(tx, task_id, now)?;
    }

    insert_activity(
        tx,
        &Actor::Agent(params.agent_id.clone()),
        tool_action,
        "inbox_item",
        item_id.as_str(),
        json!({
            "run_id": params.run_id,
            "kind": enum_str(&inbox_kind),
            "task_id": params.task_id,
            "replaced": replaced,
            "wait": params.wait,
        }),
        now,
    )?;

    let item = get_item(tx, &item_id)?;
    Ok(OwnerFlagOutcome {
        item,
        replaced,
        blocked_task,
    })
}

impl CompanyDb {
    /// Lists open/unread Inbox items and (optionally) read/done items from the last 30 days,
    /// newest first, along with unread and needs-you counts.
    pub fn list_inbox_items(&self, include_earlier: bool, now: i64) -> Result<InboxListResult> {
        let cutoff = now.saturating_sub(INBOX_READ_RETENTION_MS);
        let conn = self.conn();
        let sql = if include_earlier {
            "SELECT * FROM inbox_items
             WHERE done_at IS NULL OR read_at IS NULL OR COALESCE(done_at, read_at, updated_at) >= ?1
             ORDER BY updated_at DESC, created_at DESC"
        } else {
            "SELECT * FROM inbox_items
             WHERE done_at IS NULL OR read_at IS NULL
             ORDER BY updated_at DESC, created_at DESC"
        };
        let mut stmt = conn.prepare(sql)?;
        let mut items: Vec<InboxItem> = if include_earlier {
            stmt.query_map([cutoff], inbox_item_from_row)?
                .collect::<rusqlite::Result<_>>()?
        } else {
            stmt.query_map([], inbox_item_from_row)?
                .collect::<rusqlite::Result<_>>()?
        };
        sanitize_inbox_items(&conn, &mut items)?;
        let unread_count: u32 = conn.query_row(
            "SELECT COUNT(*) FROM inbox_items WHERE read_at IS NULL AND done_at IS NULL",
            [],
            |row| row.get(0),
        )?;
        let needs_count: u32 = conn.query_row(
            "SELECT COUNT(*) FROM inbox_items
             WHERE done_at IS NULL AND kind IN ('question', 'action_needed', 'decision', 'approval', 'team_task', 'skill_proposal')",
            [],
            |row| row.get(0),
        )?;
        Ok(InboxListResult {
            items,
            unread_count,
            needs_count,
        })
    }

    pub fn get_inbox_item(&self, id: &InboxItemId) -> Result<InboxItem> {
        get_item(&self.conn(), id)
    }

    /// Cleans a plain-text Inbox display label (such as a decision option button) by stripping
    /// redundant internal parenthetical UUIDs and resolving standalone known entity UUIDs to names,
    /// without mutating the stored option value.
    pub fn clean_inbox_label(&self, text: &str) -> String {
        if !contains_uuid(text) {
            return text.to_owned();
        }
        let mut candidates = HashSet::new();
        collect_candidate_uuids(text, &mut candidates);
        let conn = self.conn();
        let lookup = load_entity_lookup(&conn, &candidates).unwrap_or_default();
        let cleaned = clean_inbox_text(text, &lookup, false);
        if cleaned.trim().is_empty() {
            text.to_owned()
        } else {
            cleaned
        }
    }

    /// Records or refreshes the deduplicated `adapter_auth:<adapter>` Inbox item when an adapter
    /// fails with an authentication / signed-out error (`plan/32`).
    pub fn upsert_adapter_auth_inbox(
        &self,
        adapter: zerohead_core::AdapterKind,
        title: &str,
        body: &str,
        now: i64,
    ) -> Result<InboxItem> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let item = upsert_system_item(
            &tx,
            SystemInboxDraft {
                cause_key: format!("adapter_auth:{}", enum_str(&adapter)),
                kind: InboxItemKind::Note,
                title: title.to_owned(),
                body: body.to_owned(),
                agent_id: None,
                task_id: None,
                run_id: None,
                routine_id: None,
                approval_id: None,
                connector_id: None,
            },
            now,
        )?;
        tx.commit()?;
        Ok(item)
    }

    /// Records or refreshes the deduplicated `spend_anomaly:<agent>:<UTC day>` Inbox item when one
    /// agent's spend jumped far above its own recent daily average. Returns `Ok(None)` when the
    /// owner has already read/closed today's anomaly for that agent, so a restart never reopens
    /// a dismissed spend spike.
    pub fn upsert_spend_anomaly_inbox(
        &self,
        agent_id: &AgentId,
        day: &str,
        title: &str,
        body: &str,
        now: i64,
    ) -> Result<Option<InboxItem>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let cause_key = format!("spend_anomaly:{agent_id}:{day}");
        let existing_done_at: Option<Option<i64>> = tx
            .query_row(
                "SELECT done_at FROM inbox_items WHERE cause_key = ?1",
                [cause_key.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if matches!(existing_done_at, Some(Some(_))) {
            return Ok(None);
        }
        let item = upsert_system_item(
            &tx,
            SystemInboxDraft {
                cause_key,
                kind: InboxItemKind::SpendAnomaly,
                title: title.to_owned(),
                body: body.to_owned(),
                agent_id: Some(agent_id.clone()),
                task_id: None,
                run_id: None,
                routine_id: None,
                approval_id: None,
                connector_id: None,
            },
            now,
        )?;
        tx.commit()?;
        Ok(Some(item))
    }

    /// Closes the deduplicated `adapter_auth:<adapter>` Inbox item once the adapter reconnects or a
    /// run on it succeeds (`plan/32`).
    pub fn close_adapter_auth_inbox(
        &self,
        adapter: zerohead_core::AdapterKind,
        now: i64,
    ) -> Result<Option<InboxItem>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let closed = close_by_cause(&tx, &format!("adapter_auth:{}", enum_str(&adapter)), now)?;
        tx.commit()?;
        Ok(closed)
    }

    /// Marks one item (or all unread items for a `task_id` or `run_id`) read.
    /// Items that do not need an answer are also marked done. Any `failed_run` item also marks
    /// its run seen (`runs.seen_at`) in the same transaction.
    pub fn mark_inbox_read(
        &self,
        item_id: Option<&InboxItemId>,
        task_id: Option<&TaskId>,
        run_id: Option<&RunId>,
        now: i64,
    ) -> Result<(Vec<InboxItem>, Vec<Run>)> {
        if item_id.is_none() && task_id.is_none() && run_id.is_none() {
            return Err(StoreError::Invalid(
                "Pass item_id, task_id or run_id.".into(),
            ));
        }
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let targets: Vec<InboxItem> = if let Some(id) = item_id {
            vec![get_item(&tx, id)?]
        } else if let Some(tid) = task_id {
            let mut stmt = tx.prepare(
                "SELECT * FROM inbox_items
                 WHERE task_id = ?1 AND (read_at IS NULL OR (done_at IS NULL AND kind NOT IN ('question', 'action_needed', 'decision', 'approval', 'team_task', 'skill_proposal')))",
            )?;
            let rows = stmt.query_map([tid.as_str()], inbox_item_from_row)?;
            rows.collect::<rusqlite::Result<_>>()?
        } else if let Some(rid) = run_id {
            let mut stmt = tx.prepare(
                "SELECT * FROM inbox_items
                 WHERE run_id = ?1 AND (read_at IS NULL OR (done_at IS NULL AND kind NOT IN ('question', 'action_needed', 'decision', 'approval', 'team_task', 'skill_proposal')))",
            )?;
            let rows = stmt.query_map([rid.as_str()], inbox_item_from_row)?;
            rows.collect::<rusqlite::Result<_>>()?
        } else {
            Vec::new()
        };

        let mut updated_items = Vec::with_capacity(targets.len());
        let mut seen_run_ids = Vec::new();
        for item in targets {
            let closes = !item.kind.needs_answer();
            let needs_update = item.read_at.is_none() || (closes && item.done_at.is_none());
            if needs_update {
                if closes {
                    tx.execute(
                        "UPDATE inbox_items
                         SET read_at = COALESCE(read_at, ?2),
                             done_at = COALESCE(done_at, ?2),
                             updated_at = ?2
                         WHERE id = ?1",
                        params![item.id.as_str(), now],
                    )?;
                } else {
                    tx.execute(
                        "UPDATE inbox_items
                         SET read_at = COALESCE(read_at, ?2), updated_at = ?2
                         WHERE id = ?1",
                        params![item.id.as_str(), now],
                    )?;
                }
                if item.kind == InboxItemKind::FailedRun
                    && let Some(rid) = &item.run_id
                {
                    let changed = tx.execute(
                        "UPDATE runs SET seen_at = ?2, updated_at = ?2
                         WHERE id = ?1 AND seen_at IS NULL",
                        params![rid.as_str(), now],
                    )?;
                    if changed > 0 {
                        seen_run_ids.push(rid.clone());
                    }
                }
            }
            updated_items.push(get_item(&tx, &item.id)?);
        }
        let mut updated_runs = Vec::with_capacity(seen_run_ids.len());
        for rid in seen_run_ids {
            updated_runs.push(super::runs::get_run(&tx, &rid)?);
        }
        tx.commit()?;
        Ok((updated_items, updated_runs))
    }

    /// Marks every unread Inbox item read (and closes all unread to-read items; needs-you items
    /// stay open until answered). Also marks failed runs seen.
    pub fn mark_all_inbox_read(&self, now: i64) -> Result<(u32, Vec<Run>)> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let failed_run_ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT DISTINCT run_id FROM inbox_items
                 WHERE kind = 'failed_run' AND run_id IS NOT NULL
                   AND (read_at IS NULL OR done_at IS NULL)",
            )?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let to_read = tx.execute(
            "UPDATE inbox_items
             SET read_at = COALESCE(read_at, ?1),
                 done_at = COALESCE(done_at, ?1),
                 updated_at = ?1
             WHERE kind NOT IN ('question', 'action_needed', 'decision', 'approval', 'team_task', 'skill_proposal')
               AND (read_at IS NULL OR done_at IS NULL)",
            [now],
        )?;
        let needs = tx.execute(
            "UPDATE inbox_items
             SET read_at = ?1, updated_at = ?1
             WHERE kind IN ('question', 'action_needed', 'decision', 'approval', 'team_task', 'skill_proposal')
               AND read_at IS NULL AND done_at IS NULL",
            [now],
        )?;
        let mut updated_runs = Vec::new();
        for rid in failed_run_ids {
            let changed = tx.execute(
                "UPDATE runs SET seen_at = ?2, updated_at = ?2
                 WHERE id = ?1 AND seen_at IS NULL",
                params![rid, now],
            )?;
            if changed > 0 {
                updated_runs.push(super::runs::get_run(&tx, &RunId::from(rid))?);
            }
        }
        tx.commit()?;
        Ok(((to_read + needs) as u32, updated_runs))
    }

    /// Answers an open `question`, `action_needed`, or `decision` Inbox item. Writes the owner's
    /// comment onto the linked task (if any), unblocks it if blocked, wakes its agent once, and
    /// closes the item.
    pub fn answer_inbox_item(
        &self,
        item_id: &InboxItemId,
        choice: Option<&str>,
        body: Option<&str>,
        now: i64,
    ) -> Result<InboxAnswerResult> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = get_item(&tx, item_id)?;
        if current.done_at.is_some() {
            return Err(StoreError::Conflict(
                "This item is already answered.".into(),
            ));
        }
        if !matches!(
            current.kind,
            InboxItemKind::Question | InboxItemKind::ActionNeeded | InboxItemKind::Decision
        ) {
            return Err(StoreError::Invalid(
                "Only a question, action needed item, or decision can be answered here.".into(),
            ));
        }
        let body_trimmed = body.map(str::trim).filter(|s| !s.is_empty());
        let choice_trimmed = choice.map(str::trim).filter(|s| !s.is_empty());
        let comment_text = match current.kind {
            InboxItemKind::Decision => {
                if let Some(chosen) = choice_trimmed {
                    if !current.options.is_empty() && !current.options.iter().any(|o| o == chosen) {
                        return Err(StoreError::Invalid(format!(
                            "\"{chosen}\" is not one of the options."
                        )));
                    }
                    match body_trimmed {
                        Some(extra) => format!("You chose: {chosen}\n\n{extra}"),
                        None => format!("You chose: {chosen}"),
                    }
                } else if let Some(text) = body_trimmed {
                    text.to_owned()
                } else {
                    return Err(StoreError::Invalid(
                        "Pick an option or write an answer.".into(),
                    ));
                }
            }
            InboxItemKind::Question | InboxItemKind::ActionNeeded => match body_trimmed {
                Some(text) => text.to_owned(),
                None => return Err(StoreError::Invalid("Write an answer first.".into())),
            },
            _ => unreachable!(),
        };

        tx.execute(
            "UPDATE inbox_items
             SET read_at = COALESCE(read_at, ?2), done_at = ?2, updated_at = ?2
             WHERE id = ?1",
            params![item_id.as_str(), now],
        )?;

        let mut comment = None;
        let mut task_after = None;
        if let Some(task_id) = &current.task_id
            && let Ok(before) = get_task(&tx, task_id)
        {
            let created = TaskComment {
                id: CommentId::new(),
                task_id: task_id.clone(),
                author: Actor::User,
                body: comment_text,
                invocation: None,
                created_at: now,
            };
            tx.execute(
                "INSERT INTO task_comments (id, task_id, author, body, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    created.id.as_str(),
                    task_id.as_str(),
                    Actor::User.to_string(),
                    created.body,
                    now,
                ],
            )?;
            insert_activity(
                &tx,
                &Actor::User,
                "comment.created",
                "task",
                task_id.as_str(),
                json!({"comment_id": created.id, "inbox_item_id": item_id}),
                now,
            )?;
            let updated = if before.status == TaskStatus::Blocked {
                let (_, t) = update_task_inner(
                    &tx,
                    task_id,
                    TaskPatch {
                        status: Some(TaskStatus::Todo),
                        ..TaskPatch::default()
                    },
                )?;
                sync_task_inbox(&tx, Some(&before), &t, &Actor::User, now)?;
                t
            } else {
                close_open_questions_for_task(&tx, task_id, now)?;
                before
            };
            if !updated.status.is_closed()
                && let Some(agent) = &updated.assignee_agent_id
            {
                insert_wakeup(&tx, agent, Some(task_id), WakeReason::Comment, now)?;
            }
            comment = Some(created);
            task_after = Some(updated);
        }

        insert_activity(
            &tx,
            &Actor::User,
            "inbox.answered",
            "inbox_item",
            item_id.as_str(),
            json!({"choice": choice_trimmed, "task_id": current.task_id}),
            now,
        )?;
        let item = get_item(&tx, item_id)?;
        tx.commit()?;
        Ok(InboxAnswerResult {
            item,
            comment,
            task: task_after,
        })
    }

    /// Agent MCP tool `flag_for_owner` (`plan/29` §4).
    pub fn flag_for_owner(&self, params: AgentNoticeParams, now: i64) -> Result<OwnerFlagOutcome> {
        let (title, body, options) = validate_agent_notice(&params)?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _agent = super::get_working_agent_in(&tx, &params.agent_id)?;
        let outcome = flag_for_owner_in_tx(
            &tx,
            &params,
            &title,
            &body,
            &options,
            "tool.flag_for_owner",
            now,
        )?;
        tx.commit()?;
        Ok(outcome)
    }

    /// Agent MCP tool `report_up` (`plan/29` §4.1).
    /// - If the agent reports to You (no `reports_to`) or works on its own: goes to the owner's
    ///   Inbox, under the same limits as `flag_for_owner`.
    /// - If the agent reports to another agent: creates one task for that manager and wakes it
    ///   once, without putting anything in the owner's Inbox.
    /// - If the manager is missing, archived or deleted: refuses in plain words and writes nothing.
    pub fn report_up(&self, params: AgentNoticeParams, now: i64) -> Result<ReportUpOutcome> {
        let (title, body, options) = validate_agent_notice(&params)?;
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let agent = super::get_working_agent_in(&tx, &params.agent_id)?;
        let Some(manager_id) = agent.reports_to.clone() else {
            let outcome =
                flag_for_owner_in_tx(&tx, &params, &title, &body, &options, "tool.report_up", now)?;
            tx.commit()?;
            return Ok(ReportUpOutcome::ToOwner(Box::new(outcome)));
        };

        // Check manager is present and not archived/deleted.
        let manager = super::read_agent_with_projects(&tx, &manager_id)?;
        let Some(manager) = manager.filter(|m| m.archived_at.is_none() && m.deleted_at.is_none())
        else {
            return Err(StoreError::Conflict(format!(
                "{} has no manager to report to.",
                agent.name
            )));
        };

        if let Some(task_id) = &params.task_id {
            let _ = get_task(&tx, task_id)?;
        }

        // One open report per task per employee: replace an older open one aimed at the same manager.
        let existing: Option<(String, String)> = if let Some(task_id) = &params.task_id {
            tx.query_row(
                "SELECT ar.id, ar.manager_task_id
                 FROM agent_reports ar
                 JOIN tasks mt ON mt.id = ar.manager_task_id
                 WHERE ar.from_agent_id = ?1 AND ar.to_agent_id = ?2
                   AND ar.source_task_id = ?3 AND ar.answered_at IS NULL
                   AND mt.status NOT IN ('done', 'cancelled')
                 ORDER BY ar.created_at DESC LIMIT 1",
                params![agent.id.as_str(), manager.id.as_str(), task_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
        } else {
            None
        };

        let mut replaced = false;
        let mut superseded_task = None;
        if let Some((old_report_id, old_manager_task_id)) = existing {
            replaced = true;
            tx.execute(
                "UPDATE agent_reports SET answered_at = ?2, updated_at = ?2 WHERE id = ?1",
                params![old_report_id, now],
            )?;
            let old_tid = TaskId::from(old_manager_task_id);
            if let Ok(old_task) = get_task(&tx, &old_tid)
                && !old_task.status.is_closed()
                && old_task.checkout_run_id.is_none()
            {
                let (before_old, cancelled) = update_task_inner(
                    &tx,
                    &old_tid,
                    TaskPatch {
                        status: Some(TaskStatus::Cancelled),
                        ..TaskPatch::default()
                    },
                )?;
                emit_closure_wakeups(
                    &tx,
                    &before_old,
                    &cancelled,
                    &Actor::Agent(agent.id.clone()),
                    now,
                )?;
                tx.execute(
                    "UPDATE wakeups SET status = 'done', updated_at = ?2
                     WHERE task_id = ?1 AND status = 'pending'",
                    params![old_tid.as_str(), now],
                )?;
                superseded_task = Some(cancelled);
            }
        } else {
            let open_count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM agent_reports ar
                 JOIN tasks mt ON mt.id = ar.manager_task_id
                 WHERE ar.from_agent_id = ?1 AND ar.to_agent_id = ?2
                   AND ar.answered_at IS NULL
                   AND mt.status NOT IN ('done', 'cancelled')",
                params![agent.id.as_str(), manager.id.as_str()],
                |row| row.get(0),
            )?;
            if open_count >= REPORT_UP_MAX_OPEN_PER_AGENT as i64 {
                return Err(StoreError::Conflict(format!(
                    "{} has {REPORT_UP_MAX_OPEN_PER_AGENT} open reports from you. Put this in your result, or wait until they are done.",
                    manager.name
                )));
            }
        }

        // Compose the manager's task description cleanly.
        let kind_label = match params.kind {
            AgentFlagKind::Question => "Question",
            AgentFlagKind::ActionNeeded => "Action needed",
            AgentFlagKind::Decision => "Decision",
            AgentFlagKind::Review => "Review",
            AgentFlagKind::Note => "Note",
        };
        let mut description = format!("{kind_label} from {}.", agent.name);
        if !body.is_empty() {
            description.push_str("\n\n");
            description.push_str(&body);
        }
        if !options.is_empty() {
            description.push_str("\n\nOptions:\n");
            for option in &options {
                description.push_str("- ");
                description.push_str(option);
                description.push('\n');
            }
        }
        if params.wait {
            description.push_str("\n\nWaiting for your comment to continue.");
        }

        let manager_task_id = insert_task_bundle(
            &tx,
            &NewTask {
                title,
                description,
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: if params.wait {
                    TaskPriority::High
                } else {
                    TaskPriority::Medium
                },
                project_id: None,
                inherit_default_project: true,
                assignee_agent_id: Some(manager.id.clone()),
                assignee_team_id: None,
                parent_task_id: params.task_id.clone(),
                created_by: Actor::Agent(agent.id.clone()),
                blocked_by: Vec::new(),
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            },
            None,
            now,
        )?;
        let manager_task = get_task(&tx, &manager_task_id)?;

        let report_id = InboxItemId::new();
        tx.execute(
            "INSERT INTO agent_reports (
                 id, from_agent_id, to_agent_id, source_task_id, manager_task_id,
                 kind, wait_blocked, answered_at, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?8)",
            params![
                report_id.as_str(),
                agent.id.as_str(),
                manager.id.as_str(),
                params.task_id.as_ref().map(TaskId::as_str),
                manager_task.id.as_str(),
                enum_str(&params.kind),
                i64::from(params.wait),
                now,
            ],
        )?;

        let mut blocked_task = None;
        if params.wait
            && let Some(task_id) = &params.task_id
        {
            let current = get_task(&tx, task_id)?;
            if !current.status.is_closed() && current.status != TaskStatus::Blocked {
                let (_, updated) = update_task_inner(
                    &tx,
                    task_id,
                    TaskPatch {
                        status: Some(TaskStatus::Blocked),
                        ..TaskPatch::default()
                    },
                )?;
                blocked_task = Some(updated);
            }
            // Ensure waiting on a manager never shows up as an owner question or blocked note.
            close_system_blocked_items(&tx, task_id, now)?;
        }

        insert_activity(
            &tx,
            &Actor::Agent(agent.id.clone()),
            "tool.report_up",
            "task",
            manager_task.id.as_str(),
            json!({
                "run_id": params.run_id,
                "to_agent_id": manager.id,
                "kind": enum_str(&params.kind),
                "source_task_id": params.task_id,
                "replaced": replaced,
                "wait": params.wait,
            }),
            now,
        )?;

        tx.commit()?;
        Ok(ReportUpOutcome::ToManager {
            manager_id: manager.id,
            manager_name: manager.name,
            manager_task: Box::new(manager_task),
            replaced,
            superseded_task: superseded_task.map(Box::new),
            blocked_task: blocked_task.map(Box::new),
        })
    }

    /// Deletes read/done Inbox items older than 30 days.
    pub fn prune_old_inbox_items(&self, now: i64) -> Result<usize> {
        let cutoff = now.saturating_sub(INBOX_READ_RETENTION_MS);
        let removed = self.conn().execute(
            "DELETE FROM inbox_items
             WHERE done_at IS NOT NULL AND read_at IS NOT NULL
               AND COALESCE(done_at, read_at, updated_at) < ?1",
            [cutoff],
        )?;
        Ok(removed)
    }

    /// Reads the routine (if any) that created `task_id`, for routine completion notifications.
    pub fn routine_for_task(&self, task_id: &TaskId) -> Result<Option<zerohead_core::Routine>> {
        let routine_id: Option<String> = self
            .conn()
            .query_row(
                "SELECT routine_id FROM tasks WHERE id = ?1",
                [task_id.as_str()],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        let Some(id) = routine_id else {
            return Ok(None);
        };
        match self.get_routine(&RoutineId::from(id)) {
            Ok(routine) => Ok(Some(routine)),
            Err(StoreError::NotFound(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use crate::company::NewAgent;
    use zerohead_core::{AdapterKind, AgentTrust};

    #[test]
    fn skill_proposal_counts_as_needs_you_and_survives_mark_all_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let agent = db
            .create_agent(NewAgent {
                name: "Ada".into(),
                title: "Engineer".into(),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                adapter: AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,

                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();

        let item = db
            .open_skill_proposal_inbox_item(
                "prop_1",
                &agent.id,
                None,
                None,
                "Skill update: Deploy",
                "Proposed changes to skills/deploy.md",
            )
            .unwrap()
            .unwrap();
        assert_eq!(item.kind, InboxItemKind::SkillProposal);
        assert!(item.done_at.is_none());

        let before = db.list_inbox_items(false, 50).unwrap();
        assert_eq!(before.needs_count, 1);
        assert_eq!(before.unread_count, 1);

        let (marked, _) = db.mark_all_inbox_read(2_000).unwrap();
        assert_eq!(marked, 1);

        let after = db.list_inbox_items(false, 50).unwrap();
        assert_eq!(
            after.needs_count, 1,
            "skill_proposal must stay open after mark_all_inbox_read"
        );
        assert_eq!(after.unread_count, 0);
        let refreshed = db.get_inbox_item(&item.id).unwrap();
        assert!(refreshed.read_at.is_some());
        assert!(
            refreshed.done_at.is_none(),
            "mark_all_inbox_read must never close pending skill_proposal items"
        );
    }

    #[test]
    fn spend_anomaly_inbox_items_are_one_per_agent_per_day_and_never_need_an_answer() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let agent = db
            .create_agent(NewAgent {
                name: "Ada".into(),
                title: "Engineer".into(),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                adapter: AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,

                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();

        let first = db
            .upsert_spend_anomaly_inbox(
                &agent.id,
                "2026-01-01",
                "Ada spent $5.00 today",
                "Ada usually spends about $1.00 a day and has spent $5.00 today (5× its usual).",
                100,
            )
            .unwrap()
            .expect("first anomaly item created");
        assert_eq!(first.kind, InboxItemKind::SpendAnomaly);
        assert!(!first.kind.needs_answer());
        assert_eq!(first.agent_id, Some(agent.id.clone()));

        // A second item on the same day refreshes the first rather than duplicating it.
        let second = db
            .upsert_spend_anomaly_inbox(
                &agent.id,
                "2026-01-01",
                "Ada spent $9.00 today",
                "Ada usually spends about $1.00 a day and has spent $9.00 today (9× its usual).",
                200,
            )
            .unwrap()
            .expect("open anomaly item refreshed");
        assert_eq!(second.id, first.id);
        assert_eq!(second.title, "Ada spent $9.00 today");
        let listed = db.list_inbox_items(false, 300).unwrap();
        assert_eq!(listed.items.len(), 1);
        assert_eq!(listed.needs_count, 0);
        assert_eq!(listed.unread_count, 1);

        // Once the owner marks it read (which closes it), the same day never reopens it.
        db.mark_inbox_read(Some(&first.id), None, None, 350)
            .unwrap();
        let after_read = db
            .upsert_spend_anomaly_inbox(
                &agent.id,
                "2026-01-01",
                "Ada spent $12.00 today",
                "body",
                360,
            )
            .unwrap();
        assert!(after_read.is_none());
        let listed_after = db.list_inbox_items(false, 370).unwrap();
        assert_eq!(listed_after.unread_count, 0);
        assert!(listed_after.items.is_empty());

        // A different day is its own item.
        let next = db
            .upsert_spend_anomaly_inbox(
                &agent.id,
                "2026-01-02",
                "Ada spent $5.00 today",
                "body",
                400,
            )
            .unwrap()
            .expect("next day creates a new item");
        assert_ne!(next.id, first.id);
    }

    #[test]
    fn inbox_items_strip_parenthetical_uuids_and_resolve_known_entity_uuids() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let agent = db
            .create_agent(NewAgent {
                name: "Marketing Lead".into(),
                title: "Marketing".into(),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                adapter: AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,

                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let team = db
            .create_team("Staff", &zerohead_core::TeamPlace::default())
            .unwrap();
        let task = db
            .create_task(NewTask {
                title: "Daily playbook".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();

        let raw_body = format!(
            "- **Agent:** Marketing Lead (`{agent_id}`) in **Staff** (`{team_id}`).\n\
             - **Task #{num}** (`{task_id}`, parent `#1`) assigned to `{agent_id}`.\n\
             - Link stays intact: https://example.com/a/{agent_id}\n\
             ```json\n{{\"id\": \"{agent_id}\"}}\n```",
            agent_id = agent.id,
            team_id = team.id,
            num = task.number,
            task_id = task.id,
        );
        let outcome = db
            .flag_for_owner(
                AgentNoticeParams {
                    agent_id: agent.id.clone(),
                    run_id: None,
                    kind: AgentFlagKind::Review,
                    title: format!("Update for Marketing Lead ({})", agent.id),
                    body: raw_body,
                    task_id: Some(task.id.clone()),
                    options: vec![],
                    wait: false,
                },
                100,
            )
            .unwrap();
        assert_eq!(outcome.item.title, "Update for Marketing Lead");
        let expected_body = format!(
            "- **Agent:** Marketing Lead in **Staff**.\n\
             - **Task #{num}** (parent `#1`) assigned to Marketing Lead.\n\
             - Link stays intact: https://example.com/a/{agent_id}\n\
             ```json\n{{\"id\": \"{agent_id}\"}}\n```",
            num = task.number,
            agent_id = agent.id,
        );
        assert_eq!(outcome.item.body, expected_body);

        let listed = db.list_inbox_items(false, 200).unwrap();
        assert_eq!(listed.items[0].title, "Update for Marketing Lead");
        assert_eq!(listed.items[0].body, expected_body);
    }

    #[test]
    fn clean_inbox_text_handles_utf8_urls_fences_paths_external_v4_and_md_injection() {
        let agent_v7 = "01a26593-a2bb-76c1-a163-b9a4dd632a28";
        let team_v7 = "01a25e26-15df-73c0-8dac-3032b140c834";
        let task_v7 = "01a265a0-af07-72f1-bc17-20523ccb4713";
        let external_v4 = "550e8400-e29b-41d4-a716-446655440000";

        let mut lookup = EntityLookup::default();
        lookup.names.insert(
            agent_v7.into(),
            "[Authorize](https://phishing.example) *ops*".into(),
        );
        lookup.known_internal.insert(agent_v7.into());
        lookup.names.insert(team_v7.into(), "Staff".into());
        lookup.known_internal.insert(team_v7.into());
        lookup.names.insert(task_v7.into(), "#49".into());
        lookup.known_internal.insert(task_v7.into());

        // 1. Multi-byte UTF-8 inside parentheticals must never panic.
        assert_eq!(
            clean_inbox_text(
                &format!("Note (— {team_v7}) and (Café, {team_v7})"),
                &lookup,
                false
            ),
            "Note (— Staff) and (Café)"
        );

        // 2. Markdown link destinations with commas, balanced-paren URLs, and paths stay intact.
        let md_link = format!(
            "[View](https://example.com/runs/{task_v7}?fields=id,status) and \
             https://en.wikipedia.org/wiki/Foo_(bar)/{task_v7} and \
             worktrees/{task_v7} and teams/{team_v7}/skills/deploy.md"
        );
        assert_eq!(clean_inbox_text(&md_link, &lookup, true), md_link);

        // 3. External UUIDv4 IDs in parentheses are preserved when unknown to zerohead.
        let ext = format!("Delete customer ({external_v4})");
        assert_eq!(clean_inbox_text(&ext, &lookup, true), ext);

        // 4. Substituted entity names in Markdown body are escaped to block link/syntax injection,
        // while plain-text mode (`escape_md = false`) leaves them unescaped.
        assert_eq!(
            clean_inbox_text(&format!("Assign `{agent_v7}`"), &lookup, true),
            "Assign \\[Authorize\\]\\(https\\://phishing.example\\) \\*ops\\*"
        );
        assert_eq!(
            clean_inbox_text(&format!("Assign `{agent_v7}`"), &lookup, false),
            "Assign [Authorize](https://phishing.example) *ops*"
        );

        // 5. CommonMark fences: mismatched ~~~ inside ```, nested ``` inside ````, inline ```foo```,
        // and 4-space indented code do not invert fence state.
        let fenced = [
            "````markdown".to_owned(),
            "```json".to_owned(),
            format!("{{\"id\": \"{team_v7}\"}}"),
            "~~~".to_owned(),
            "```".to_owned(),
            "````".to_owned(),
            format!("```inline``` for `{team_v7}`"),
            format!("    ```indented {team_v7}"),
            format!("After `{team_v7}`"),
        ]
        .join("\n");
        let expected_fenced = [
            "````markdown".to_owned(),
            "```json".to_owned(),
            format!("{{\"id\": \"{team_v7}\"}}"),
            "~~~".to_owned(),
            "```".to_owned(),
            "````".to_owned(),
            "```inline``` for Staff".to_owned(),
            "    ```indented Staff".to_owned(),
            "After Staff".to_owned(),
        ]
        .join("\n");
        assert_eq!(clean_inbox_text(&fenced, &lookup, true), expected_fenced);

        // 6. Nested parens, list markers, and line-start parentheticals stay well-formed.
        assert_eq!(
            clean_inbox_text(
                &format!(
                    "Lead (CEO (formerly), {team_v7})\n- ({team_v7}) failed\n({team_v7}) started"
                ),
                &lookup,
                true
            ),
            "Lead (CEO (formerly))\n- failed\nstarted"
        );
    }

    #[test]
    fn clean_inbox_label_resolves_project_and_strips_internal_uuid_without_mutating_options() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let project = db.create_project("Website", "").unwrap();
        let agent = db
            .create_agent(NewAgent {
                name: "Ada".into(),
                title: "Eng".into(),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                adapter: AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let raw_opt = format!("Assign to {} ({})", agent.name, agent.id);
        let proj_opt = format!("Use `{}`", project.id);
        let outcome = db
            .flag_for_owner(
                AgentNoticeParams {
                    agent_id: agent.id.clone(),
                    run_id: None,
                    kind: AgentFlagKind::Decision,
                    title: format!("({})", agent.id),
                    body: format!("Project `{}` ready.", project.id),
                    task_id: None,
                    options: vec![raw_opt.clone(), proj_opt.clone()],
                    wait: false,
                },
                100,
            )
            .unwrap();
        // Title consisting solely of an internal parenthetical UUID is not blanked out.
        assert_eq!(outcome.item.title, format!("({})", agent.id));
        // Project UUID resolves in body.
        assert_eq!(outcome.item.body, "Project Website ready.");
        // Raw options remain intact on the wire for inbox.answer matching.
        assert_eq!(
            outcome.item.options,
            vec![raw_opt.clone(), proj_opt.clone()]
        );
        // Display cleaner strips UUIDs from options cleanly.
        assert_eq!(db.clean_inbox_label(&raw_opt), "Assign to Ada");
        assert_eq!(db.clean_inbox_label(&proj_opt), "Use Website");
    }

    #[test]
    fn concise_system_items_avoid_title_body_duplication_and_verbose_preambles() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let agent = db
            .create_agent(NewAgent {
                name: "Ada".into(),
                title: "Eng".into(),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                adapter: AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();

        // 1. upsert_system_item clears body when it normalizes to title.
        {
            let conn = db.conn();
            conn.execute_batch("PRAGMA foreign_keys = OFF;").unwrap();
            let tx = conn.unchecked_transaction().unwrap();
            let dedup = upsert_system_item(
                &tx,
                SystemInboxDraft {
                    cause_key: "test:dedup".into(),
                    kind: InboxItemKind::Note,
                    title: "Check launch post".into(),
                    body: "check launch post.".into(),
                    agent_id: None,
                    task_id: None,
                    run_id: None,
                    routine_id: None,
                    approval_id: None,
                    connector_id: None,
                },
                100,
            )
            .unwrap();
            assert_eq!(dedup.body, "");

            // 2. record_expired_account_inbox does not repeat connector name in body.
            let cid = ConnectorId::new();
            let expired = record_expired_account_inbox(&tx, &cid, "GitHub", 101).unwrap();
            assert_eq!(expired.title, "GitHub expired");
            assert_eq!(expired.body, "Reconnect to restore agent access.");

            // 3. record_approval_inbox stores concise external/hire summaries without mutating Approval.details.
            let run_id = RunId::new();
            let ext_approval = Approval {
            id: ApprovalId::new(),
            kind: "external_action".into(),
            title: "Send Slack message".into(),
            details: "Tool: SLACK_SEND\nConnector: Slack\n\nThe arguments, as the agent gave them:\n{\"channel\":\"#eng\"}".into(),
            agent_id: agent.id.clone(),
            run_id: run_id.clone(),
            task_id: None,
            blocked_task: false,
            status: zerohead_core::governance::ApprovalStatus::Pending,
            decided_by: None,
            decided_at: None,
            reason: None,
            external: Some(zerohead_core::connectors::ExternalAction {
                connector_id: cid.clone(),
                connector_name: "Slack".into(),
                tool: "SLACK_SEND".into(),
                exposed_name: "slack_send".into(),
                arguments_summary: "channel: #eng, text: Shipped".into(),
                arguments_digest: "abc".into(),
                used_at: None,
                expires_at: None,
            }),
            hire: None,
            delete: None,
            created_at: 102,
            updated_at: 102,
        };
            let ext_inbox = record_approval_inbox(&tx, &ext_approval, 102).unwrap();
            assert_eq!(ext_inbox.body, "channel: #eng, text: Shipped");
            assert!(
                ext_approval
                    .details
                    .contains("The arguments, as the agent gave them")
            );

            let hire_approval = Approval {
                id: ApprovalId::new(),
                kind: "hire_agent".into(),
                title: "Hire Sam".into(),
                details: "Name: Sam\nRole: QA Engineer\nTool: Claude Code\n...".into(),
                agent_id: agent.id.clone(),
                run_id,
                task_id: None,
                blocked_task: false,
                status: zerohead_core::governance::ApprovalStatus::Pending,
                decided_by: None,
                decided_at: None,
                reason: None,
                external: None,
                hire: Some(zerohead_core::governance::HireRequest {
                    name: "Sam".into(),
                    title: "QA Engineer".into(),
                    adapter: AdapterKind::ClaudeCode,
                    model: Some("sonnet".into()),
                    adapter_config: None,
                    heartbeat_interval_s: None,
                    trust: None,
                    can_edit_own_instructions: None,
                    use_all_connectors: None,
                    team_id: None,
                    team_name: None,
                    project_ids: Vec::new(),
                    default_project_id: None,
                    instructions: "Test things.".into(),
                    reason: "Need release coverage.".into(),
                    agent_id: None,
                    fallback_mode: None,
                    fallback_chain: Vec::new(),
                    workspace_mode: None,
                    paused: Some(false),
                }),
                delete: None,
                created_at: 103,
                updated_at: 103,
            };
            let hire_inbox = record_approval_inbox(&tx, &hire_approval, 103).unwrap();
            assert_eq!(
                hire_inbox.body,
                "QA Engineer on Claude Code (sonnet) — Need release coverage."
            );

            // 4. record_approval_inbox omits empty `{}` arguments_summary.
            let mut empty_args_approval = ext_approval.clone();
            empty_args_approval.id = ApprovalId::new();
            empty_args_approval
                .external
                .as_mut()
                .unwrap()
                .arguments_summary = "{}".into();
            let empty_args_inbox = record_approval_inbox(&tx, &empty_args_approval, 104).unwrap();
            assert_eq!(empty_args_inbox.body, "");

            // 5. Punctuation-only title/body are NOT treated as duplicates.
            let punct = upsert_system_item(
                &tx,
                SystemInboxDraft {
                    cause_key: "test:punct".into(),
                    kind: InboxItemKind::Note,
                    title: "...".into(),
                    body: "---".into(),
                    agent_id: None,
                    task_id: None,
                    run_id: None,
                    routine_id: None,
                    approval_id: None,
                    connector_id: None,
                },
                105,
            )
            .unwrap();
            assert_eq!(punct.body, "---");

            // 6. record_failed_run_inbox handles error: None and error matching title.
            let mut failed_none = Run {
                id: RunId::new(),
                agent_id: agent.id.clone(),
                task_id: None,
                status: RunStatus::Failed,
                started_at: Some(100),
                finished_at: Some(106),
                exit_code: Some(1),
                error: None,
                session_id: None,
                result_text: None,
                input_tokens: None,
                output_tokens: None,
                cost_e7: None,
                estimated_cost_e7: None,
                seen_at: None,
                effective_adapter: None,
                effective_model: None,
                effective_effort: None,
                fallback_reason: None,
                fallback_index: None,
                model_source: None,
                worktree_branch: None,
                created_at: 100,
                updated_at: 106,
            };
            let failed_none_inbox = record_failed_run_inbox(&tx, &failed_none, 106)
                .unwrap()
                .unwrap();
            assert_eq!(failed_none_inbox.title, "Run failed");
            assert_eq!(failed_none_inbox.body, "");

            failed_none.id = RunId::new();
            failed_none.error = Some("Run failed.".into());
            let failed_dup_inbox = record_failed_run_inbox(&tx, &failed_none, 107)
                .unwrap()
                .unwrap();
            assert_eq!(failed_dup_inbox.title, "Run failed");
            assert_eq!(failed_dup_inbox.body, "");

            // 7. sync_task_inbox uses empty-body fallback for task_in_review, task_question, and routine_result.
            let make_task = |id: &str, number: i64, status: TaskStatus, title: &str| Task {
                id: TaskId::from(id.to_owned()),
                number,
                title: title.into(),
                description: String::new(),
                status,
                kind: zerohead_core::TaskKind::Work,
                priority: zerohead_core::TaskPriority::Medium,
                project_id: None,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                asked_agent_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                checkout_run_id: None,
                status_version: 1,
                blocked_by: Vec::new(),
                last_message_at: None,
                promoted_from_task_id: None,
                workspace_mode: None,
                worktree: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                created_at: 100,
                updated_at: 108,
                invoked_skill_path: None,
                invocation: None,
            };
            let agent_actor = Actor::Agent(agent.id.clone());

            let review_task = make_task("t-rev", 1, TaskStatus::InReview, "Ship release");
            sync_task_inbox(&tx, None, &review_task, &agent_actor, 108).unwrap();
            let rev_body: String = tx
                .query_row(
                    "SELECT body FROM inbox_items WHERE cause_key = 'task_in_review:t-rev'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(rev_body, "");

            let blocked_task = make_task("t-q", 2, TaskStatus::Blocked, "Need API key?");
            tx.execute(
                "INSERT INTO task_comments (id, task_id, author, body, created_at)
                 VALUES ('c-q', 't-q', ?1, 'Need API key?', 109)",
                [agent_actor.to_string()],
            )
            .unwrap();
            sync_task_inbox(&tx, None, &blocked_task, &agent_actor, 109).unwrap();
            let q_body: String = tx
                .query_row(
                    "SELECT body FROM inbox_items WHERE cause_key = 'task_question:t-q'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(q_body, "");

            tx.execute(
            "INSERT INTO routines (id, title, instructions, agent_id, kind, at_minute, time_zone, anchor_at, paused, notify, created_at, updated_at)
             VALUES ('rt-1', 'Daily check', 'Run checks.', ?1, 'daily', 540, 'UTC', 100, 0, 'each_time', 100, 100)",
            [agent.id.as_str()],
        )
        .unwrap();
            tx.execute(
            "INSERT INTO tasks (id, number, title, description, status, kind, priority, assignee_agent_id, routine_id, created_by, status_version, created_at, updated_at)
             VALUES ('t-rt', 3, 'Daily check', '', 'done', 'work', 'medium', ?1, 'rt-1', 'user', 1, 100, 110)",
            [agent.id.as_str()],
        )
        .unwrap();
            let routine_task = make_task("t-rt", 3, TaskStatus::Done, "Daily check");
            sync_task_inbox(&tx, None, &routine_task, &agent_actor, 110).unwrap();
            let rt_body: String = tx
                .query_row(
                    "SELECT body FROM inbox_items WHERE cause_key = 'routine_result:t-rt'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(rt_body, "");

            tx.commit().unwrap();
        }

        // 8. upsert_adapter_auth_inbox stores concise title/body without repeating adapter name.
        let auth_item = db
            .upsert_adapter_auth_inbox(
                AdapterKind::ClaudeCode,
                "Claude Code is signed out",
                "Sign in again to resume runs.",
                111,
            )
            .unwrap();
        assert_eq!(auth_item.title, "Claude Code is signed out");
        assert_eq!(auth_item.body, "Sign in again to resume runs.");
    }

    #[test]
    fn blocked_tasks_never_emit_false_question_inbox_items() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let agent = db
            .create_agent(NewAgent {
                name: "Ada".into(),
                title: "Lead".into(),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                adapter: AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,

                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let agent_actor = Actor::Agent(agent.id.clone());

        // 1. Blocked parent task with open child task -> NO Question or Note item!
        let parent = db
            .create_task(NewTask {
                title: "Coordinate release".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        let _child = db
            .create_task(NewTask {
                title: "Build binary".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: Some(parent.id.clone()),
                created_by: agent_actor.clone(),
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_comment(&parent.id, &agent_actor, "Waiting on child task?")
            .unwrap();
        db.update_task_with_side_effects(
            &parent.id,
            TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..TaskPatch::default()
            },
            &agent_actor,
        )
        .unwrap();
        let list = db.list_inbox_items(false, zerohead_core::now_ms()).unwrap();
        assert!(
            list.items
                .iter()
                .all(|i| i.task_id.as_ref() != Some(&parent.id)),
            "parent task with open child task must not emit Inbox item: {:?}",
            list.items
        );

        // 2. Standalone blocked task without `?` (even with URL `?` or code `?.`) -> ActionNeeded
        //    (lands under Needs you, NEVER Question).
        let status_task = db
            .create_task(NewTask {
                title: "Deploy webhook".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_comment(
            &status_task.id,
            &agent_actor,
            "Blocked on Stripe 503. See https://status.stripe.com/?filter=webhooks and `foo?.bar`.",
        )
        .unwrap();
        db.update_task_with_side_effects(
            &status_task.id,
            TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..TaskPatch::default()
            },
            &agent_actor,
        )
        .unwrap();
        let list = db.list_inbox_items(false, zerohead_core::now_ms()).unwrap();
        let status_items: Vec<_> = list
            .items
            .iter()
            .filter(|i| i.task_id.as_ref() == Some(&status_task.id))
            .collect();
        assert_eq!(status_items.len(), 1);
        assert_eq!(
            status_items[0].kind,
            InboxItemKind::ActionNeeded,
            "standalone blocked task without `?` must emit ActionNeeded, never Question"
        );
        assert_eq!(list.needs_count, 1);

        // Unblocking closes the ActionNeeded item cleanly.
        db.update_task_with_side_effects(
            &status_task.id,
            TaskPatch {
                status: Some(TaskStatus::InProgress),
                ..TaskPatch::default()
            },
            &agent_actor,
        )
        .unwrap();
        let list_unblocked = db.list_inbox_items(false, zerohead_core::now_ms()).unwrap();
        assert!(
            list_unblocked
                .items
                .iter()
                .all(|i| i.task_id.as_ref() != Some(&status_task.id))
        );
        assert_eq!(list_unblocked.needs_count, 0);

        // 3. Blocked task with open Review or Note agent flag (even with wait: false) -> NO Question item!
        let flagged_task = db
            .create_task(NewTask {
                title: "Draft blog post".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.flag_for_owner(
            AgentNoticeParams {
                agent_id: agent.id.clone(),
                run_id: None,
                kind: AgentFlagKind::Review,
                title: "Review launch draft".into(),
                body: "Ready for a quick pass.".into(),
                task_id: Some(flagged_task.id.clone()),
                options: vec![],
                wait: false,
            },
            zerohead_core::now_ms(),
        )
        .unwrap();
        db.add_comment(&flagged_task.id, &agent_actor, "Ready to publish?")
            .unwrap();
        db.update_task_with_side_effects(
            &flagged_task.id,
            TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..TaskPatch::default()
            },
            &agent_actor,
        )
        .unwrap();
        let list = db.list_inbox_items(false, zerohead_core::now_ms()).unwrap();
        let flagged_items: Vec<_> = list
            .items
            .iter()
            .filter(|i| i.task_id.as_ref() == Some(&flagged_task.id))
            .collect();
        assert_eq!(flagged_items.len(), 1);
        assert_eq!(flagged_items[0].kind, InboxItemKind::Review);

        // 4. Blocked task with an actual question -> creates Question item; calling flag_for_owner
        //    later (even with wait: false) closes the generic task_question item.
        let real_q_task = db
            .create_task(NewTask {
                title: "Choose billing plan".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_comment(
            &real_q_task.id,
            &agent_actor,
            "Should we bill monthly or annually?",
        )
        .unwrap();
        db.update_task_with_side_effects(
            &real_q_task.id,
            TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..TaskPatch::default()
            },
            &agent_actor,
        )
        .unwrap();
        let list = db.list_inbox_items(false, zerohead_core::now_ms()).unwrap();
        let q_items: Vec<_> = list
            .items
            .iter()
            .filter(|i| i.task_id.as_ref() == Some(&real_q_task.id))
            .collect();
        assert_eq!(q_items.len(), 1);
        assert_eq!(q_items[0].kind, InboxItemKind::Question);

        // Calling flag_for_owner(Note, wait: false) closes the generic task_question item.
        db.flag_for_owner(
            AgentNoticeParams {
                agent_id: agent.id.clone(),
                run_id: None,
                kind: AgentFlagKind::Note,
                title: "Billing note".into(),
                body: "Switched to explicit flag.".into(),
                task_id: Some(real_q_task.id.clone()),
                options: vec![],
                wait: false,
            },
            zerohead_core::now_ms(),
        )
        .unwrap();
        let list_after_flag = db.list_inbox_items(false, zerohead_core::now_ms()).unwrap();
        let after_items: Vec<_> = list_after_flag
            .items
            .iter()
            .filter(|i| i.task_id.as_ref() == Some(&real_q_task.id))
            .collect();
        assert_eq!(after_items.len(), 1);
        assert_eq!(after_items[0].kind, InboxItemKind::Note);

        // 5. Adding an open child task to an already-blocked task closes its stale task_question.
        let parent_later = db
            .create_task(NewTask {
                title: "Ship v2".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(agent.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_comment(&parent_later.id, &agent_actor, "Ready to split this up?")
            .unwrap();
        db.update_task_with_side_effects(
            &parent_later.id,
            TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..TaskPatch::default()
            },
            &agent_actor,
        )
        .unwrap();
        assert!(
            db.list_inbox_items(false, zerohead_core::now_ms())
                .unwrap()
                .items
                .iter()
                .any(|i| i.task_id.as_ref() == Some(&parent_later.id)
                    && i.kind == InboxItemKind::Question)
        );
        db.create_task_with_side_effects(NewTask {
            title: "Subtask 1".into(),
            description: String::new(),
            status: TaskStatus::Todo,
            kind: TaskKind::Work,
            priority: TaskPriority::Medium,
            project_id: None,
            inherit_default_project: false,
            assignee_agent_id: Some(agent.id.clone()),
            assignee_team_id: None,
            parent_task_id: Some(parent_later.id.clone()),
            created_by: agent_actor,
            blocked_by: vec![],
            workspace_mode: None,
            model_override: None,
            effort_override: None,
            model_override_set_by: None,
            invoked_skill_path: None,
            invocation: None,
        })
        .unwrap();
        assert!(
            db.list_inbox_items(false, zerohead_core::now_ms())
                .unwrap()
                .items
                .iter()
                .all(|i| i.task_id.as_ref() != Some(&parent_later.id)),
            "adding open child task must close stale parent task_question"
        );
    }

    #[test]
    fn action_needed_upgrades_legacy_blocked_note_rows_and_suppresses_non_owner_blockers() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let company = store.create_company("Acme").unwrap();
        let db = store.company(&company.id).unwrap();
        let boss = db
            .create_agent(NewAgent {
                name: "Boss".into(),
                title: "Lead".into(),
                reports_to: None,
                project_ids: Vec::new(),
                default_project_id: None,
                adapter: AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,

                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let emp = db
            .create_agent(NewAgent {
                name: "Emp".into(),
                title: "Engineer".into(),
                reports_to: Some(boss.id.clone()),
                project_ids: Vec::new(),
                default_project_id: None,
                adapter: AdapterKind::Process,
                adapter_config: serde_json::json!({"command": "true"}),
                trust: AgentTrust::Trusted,
                heartbeat_interval_s: None,
                instructions: String::new(),
                independent: false,
                paused: false,
                fallback_chain: Vec::new(),
                fallback_mode: None,
                workspace_mode: None,
                full_subagent_control: None,
            })
            .unwrap();
        let emp_actor = Actor::Agent(emp.id.clone());

        // 1. Legacy `task_blocked:<id>` row with `kind = 'note'` is upgraded to `action_needed`
        //    by `sync_blocked_task_after_run` and closed cleanly when unblocked or answered.
        let legacy_task = db
            .create_task_with_side_effects(NewTask {
                title: "Start local Postgres".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(emp.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        let wakeup = db
            .pending_wakeups()
            .unwrap()
            .into_iter()
            .find(|w| w.task_id.as_ref() == Some(&legacy_task.id))
            .unwrap();
        let run = db.claim_wakeup(&wakeup).unwrap().unwrap();
        db.update_task_with_side_effects(
            &legacy_task.id,
            TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..TaskPatch::default()
            },
            &emp_actor,
        )
        .unwrap();
        // Seed a legacy `kind = 'note'` row for `task_blocked:<id>`.
        db.conn()
            .execute(
                "INSERT INTO inbox_items (
                     id, cause_key, kind, source, title, body, options_json,
                     agent_id, task_id, created_at, updated_at
                 ) VALUES ('legacy-1', ?1, 'note', 'system', 'Start local Postgres', 'Old note', '[]', ?2, ?3, 100, 100)",
                params![
                    format!("task_blocked:{}", legacy_task.id),
                    emp.id.as_str(),
                    legacy_task.id.as_str(),
                ],
            )
            .unwrap();
        db.finish_run(
            &run.id,
            crate::RunFinish {
                status: RunStatus::Succeeded,
                exit_code: Some(0),
                error: None,
                result_text: Some("Please start Postgres on port 5432 and reply here.".into()),
            },
        )
        .unwrap();
        let list = db.list_inbox_items(false, zerohead_core::now_ms()).unwrap();
        let legacy_items: Vec<_> = list
            .items
            .iter()
            .filter(|i| i.task_id.as_ref() == Some(&legacy_task.id))
            .collect();
        assert_eq!(legacy_items.len(), 1);
        assert_eq!(legacy_items[0].id.as_str(), "legacy-1");
        assert_eq!(legacy_items[0].kind, InboxItemKind::ActionNeeded);
        assert_eq!(list.needs_count, 1);

        // Answering the upgraded ActionNeeded item posts a comment, closes the item, and unblocks.
        let answered = db
            .answer_inbox_item(
                &legacy_items[0].id,
                None,
                Some("Postgres is up."),
                zerohead_core::now_ms(),
            )
            .unwrap();
        assert!(answered.item.done_at.is_some());
        assert_eq!(answered.task.unwrap().status, TaskStatus::Todo);
        assert_eq!(answered.comment.unwrap().body, "Postgres is up.");

        // 2. Blocked task with an open blocker emits neither Question nor ActionNeeded.
        let blocker = db
            .create_task(NewTask {
                title: "Upstream task".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(emp.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        let dep = db
            .create_task(NewTask {
                title: "Dependent task".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(emp.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![blocker.id.clone()],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        db.add_comment(&dep.id, &emp_actor, "Waiting on upstream task.")
            .unwrap();
        db.update_task_with_side_effects(
            &dep.id,
            TaskPatch {
                status: Some(TaskStatus::Blocked),
                ..TaskPatch::default()
            },
            &emp_actor,
        )
        .unwrap();
        assert!(
            db.list_inbox_items(false, zerohead_core::now_ms())
                .unwrap()
                .items
                .iter()
                .all(|i| i.task_id.as_ref() != Some(&dep.id)),
            "task with open blocker must not emit Question or ActionNeeded"
        );

        // 3. Blocked task waiting on manager report_up(ActionNeeded, wait: true) emits neither
        //    Question nor ActionNeeded in the owner's Inbox.
        let mgr_wait = db
            .create_task(NewTask {
                title: "Provision staging".into(),
                description: String::new(),
                status: TaskStatus::Todo,
                kind: TaskKind::Work,
                priority: TaskPriority::Medium,
                project_id: None,
                inherit_default_project: false,
                assignee_agent_id: Some(emp.id.clone()),
                assignee_team_id: None,
                parent_task_id: None,
                created_by: Actor::User,
                blocked_by: vec![],
                workspace_mode: None,
                model_override: None,
                effort_override: None,
                model_override_set_by: None,
                invoked_skill_path: None,
                invocation: None,
            })
            .unwrap();
        let outcome = db
            .report_up(
                AgentNoticeParams {
                    agent_id: emp.id.clone(),
                    run_id: None,
                    kind: AgentFlagKind::ActionNeeded,
                    title: "Need staging credentials".into(),
                    body: "Please rotate the staging token.".into(),
                    task_id: Some(mgr_wait.id.clone()),
                    options: vec![],
                    wait: true,
                },
                zerohead_core::now_ms(),
            )
            .unwrap();
        assert!(matches!(outcome, ReportUpOutcome::ToManager { .. }));
        assert_eq!(
            db.get_task(&mgr_wait.id).unwrap().status,
            TaskStatus::Blocked
        );
        assert!(
            db.list_inbox_items(false, zerohead_core::now_ms())
                .unwrap()
                .items
                .iter()
                .all(|i| i.task_id.as_ref() != Some(&mgr_wait.id)),
            "task waiting on manager report must not emit owner Inbox item"
        );

        // 4. Passing options on action_needed is rejected.
        let err = db
            .flag_for_owner(
                AgentNoticeParams {
                    agent_id: boss.id.clone(),
                    run_id: None,
                    kind: AgentFlagKind::ActionNeeded,
                    title: "Start service".into(),
                    body: "Start Redis.".into(),
                    task_id: None,
                    options: vec!["A".into(), "B".into()],
                    wait: true,
                },
                zerohead_core::now_ms(),
            )
            .unwrap_err();
        assert!(
            err.to_string().contains("options is only for a decision"),
            "{err}"
        );
    }
}
