//! The owner's Inbox (`plan/29`, API level 31): one list of everything that wants the owner's
//! eyes, with read/unread and open/done states, plus the types for `flag_for_owner` and
//! `report_up`.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{
    AgentId, ApprovalId, CompanyId, ConnectorId, InboxItemId, RoutineId, RunId, TaskId,
};
use crate::model::{Task, TaskComment};

/// Most characters in an Inbox item's title.
pub const INBOX_TITLE_CHARS: usize = 120;
/// Most characters in an Inbox item's Markdown body.
pub const INBOX_BODY_CHARS: usize = 4_000;
/// Most unread agent-made Inbox items one agent may have open toward the owner at a time.
pub const INBOX_MAX_UNREAD_PER_AGENT: usize = 5;
/// Most open reports one employee may have to its manager at a time.
pub const REPORT_UP_MAX_OPEN_PER_AGENT: usize = 5;
/// How long read/done items stay under Earlier (30 days, in milliseconds).
pub const INBOX_READ_RETENTION_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Decision options bounds.
pub const INBOX_MIN_OPTIONS: usize = 2;
pub const INBOX_MAX_OPTIONS: usize = 4;

/// What kind of thing is in the Inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum InboxItemKind {
    /// A question for the owner (from a blocked task with `?` or `flag_for_owner`).
    Question,
    /// An owner-only action or external unblock (from a standalone blocked task without `?` or `flag_for_owner`).
    ActionNeeded,
    /// A choice with 2 to 4 options (from `flag_for_owner`).
    Decision,
    /// Work to check before it goes on (from `flag_for_owner`).
    Review,
    /// Something the owner should know (from `flag_for_owner`; never pushes).
    Note,
    /// A pending approval request.
    Approval,
    /// A team task waiting for the owner to pick an agent.
    TeamTask,
    /// A task an agent moved to In review.
    InReview,
    /// A run that failed or timed out.
    FailedRun,
    /// A routine's task that finished.
    RoutineResult,
    /// A routine that paused itself because its agent was archived or deleted.
    RoutinePaused,
    /// A Composio account an agent needs expired.
    ExpiredAccount,
    /// A low-trust or approval-gated skill proposal waiting for the owner (`plan/33`).
    SkillProposal,
    /// One agent's spend jumped far above its own recent daily average.
    SpendAnomaly,
}

impl InboxItemKind {
    /// Items that need an answer or a decision stay open under **Needs you** until answered,
    /// even after they are read. Everything else is done once read.
    pub fn needs_answer(self) -> bool {
        matches!(
            self,
            Self::Question
                | Self::ActionNeeded
                | Self::Decision
                | Self::Approval
                | Self::TeamTask
                | Self::SkillProposal
        )
    }
}

/// Who made an Inbox item: zerohead itself, an agent calling `flag_for_owner` / `report_up`,
/// or a skill proposal waiting for approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum InboxItemSource {
    System,
    Agent,
    SkillProposal,
}

/// The five kinds an agent may pass to `flag_for_owner` or `report_up`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum AgentFlagKind {
    Question,
    ActionNeeded,
    Decision,
    Review,
    Note,
}

impl From<AgentFlagKind> for InboxItemKind {
    fn from(kind: AgentFlagKind) -> Self {
        match kind {
            AgentFlagKind::Question => Self::Question,
            AgentFlagKind::ActionNeeded => Self::ActionNeeded,
            AgentFlagKind::Decision => Self::Decision,
            AgentFlagKind::Review => Self::Review,
            AgentFlagKind::Note => Self::Note,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxItem {
    pub id: InboxItemId,
    pub kind: InboxItemKind,
    pub source: InboxItemSource,
    pub title: String,
    pub body: String,
    /// Choices for a `decision` item (2 to 4). Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routine_id: Option<RoutineId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<ApprovalId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connector_id: Option<ConnectorId>,
    /// Memory proposal ID for `kind = "skill_proposal"` (`plan/33`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposal_id: Option<String>,
    /// When the owner opened the item (or its task/run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_at: Option<i64>,
    /// When the item closed (read for to-read items; answered/decided/resolved for needs-you items).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxListParams {
    pub company_id: CompanyId,
    /// Include read/done items from the last 30 days (default true).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_earlier: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InboxListResult {
    pub items: Vec<InboxItem>,
    /// Count of unread items (`read_at` unset and `done_at` unset).
    pub unread_count: u32,
    /// Count of open items under **Needs you** (`done_at` unset and `kind.needs_answer()`).
    pub needs_count: u32,
}

/// Marks one Inbox item read — or every unread item linked to `task_id` or `run_id` when opening
/// that page. Pass at least one of `item_id`, `task_id` or `run_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxMarkReadParams {
    pub company_id: CompanyId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<InboxItemId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InboxMarkReadResult {
    pub items: Vec<InboxItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InboxMarkAllReadParams {
    pub company_id: CompanyId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct InboxMarkAllReadResult {
    pub marked: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxAnswerParams {
    pub company_id: CompanyId,
    pub item_id: InboxItemId,
    /// For a `decision` item: one of its `options`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<String>,
    /// Free-text answer (or extra note alongside `choice`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, optional_fields)]
pub struct InboxAnswerResult {
    pub item: InboxItem,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<TaskComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<Task>,
}

/// Tracks CommonMark §4.5 fenced code blocks (`0..=3` leading spaces, `>= 3` backticks or tildes,
/// no backticks in backtick opening info strings, matching char and `>=` length with whitespace-only
/// tail to close). Returns `(in_fence, opened_info)`.
pub fn step_markdown_fence(line: &str, fence: &mut Option<(u8, usize)>) -> (bool, Option<String>) {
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
                        return (true, Some(tail.trim().to_owned()));
                    }
                }
                Some((open_ch, open_len)) => {
                    if ch == open_ch
                        && len >= open_len
                        && tail.bytes().all(|c| c == b' ' || c == b'\t')
                    {
                        *fence = None;
                        return (true, None);
                    }
                }
            }
        }
    }
    (fence.is_some(), None)
}

fn is_ident_boundary(b: &[u8], idx: usize) -> bool {
    match b.get(idx) {
        None => true,
        Some(&c) => !c.is_ascii_alphanumeric() && !matches!(c, b'_' | b'-' | b'/'),
    }
}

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

/// Returns `true` when `text` contains an actual question in prose (a `?` or full-width `？`
/// ending a clause/sentence), ignoring `?` inside fenced code blocks, inline code spans,
/// URLs / Markdown link destinations, and code operators (`?.`, `?:`, `??`, `x ? y : z`, `()?;`).
pub fn text_contains_question(text: &str) -> bool {
    let mut fence: Option<(u8, usize)> = None;
    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let (in_fence, _) = step_markdown_fence(line, &mut fence);
        if in_fence {
            continue;
        }
        if line_contains_question(line) {
            return true;
        }
    }
    false
}

fn line_contains_question(line: &str) -> bool {
    let b = line.as_bytes();
    let mut i = 0usize;
    let mut prev_prose_char: Option<char> = None;

    while i < b.len() {
        // Skip CommonMark inline code spans (matching run of N backticks).
        if b[i] == b'`' {
            let ticks = b[i..].iter().take_while(|&&c| c == b'`').count();
            let search_start = i + ticks;
            let mut j = search_start;
            let mut found_close = None;
            while j < b.len() {
                if b[j] == b'`' {
                    let close_ticks = b[j..].iter().take_while(|&&c| c == b'`').count();
                    if close_ticks == ticks {
                        found_close = Some(j + close_ticks);
                        break;
                    }
                    j += close_ticks;
                } else {
                    j += 1;
                }
            }
            if let Some(end) = found_close {
                prev_prose_char = Some('`');
                i = end;
                continue;
            }
            prev_prose_char = Some('`');
            i += ticks;
            continue;
        }

        // Skip Markdown link/image destinations `](...)` (which often carry `?query=params`).
        if b[i] == b'('
            && i > 0
            && b[i - 1] == b']'
            && let Some(end) = find_matching_paren(line, i)
        {
            prev_prose_char = Some(')');
            i = end + 1;
            continue;
        }

        // Skip URLs (`http://`, `https://`, `mailto:`). A trailing `?` at the very end of the URL
        // token (followed by whitespace/EOF/closing punctuation) still counts as sentence punctuation
        // (e.g. "Did you check https://example.com/page?").
        if (b[i..].starts_with(b"http://")
            || b[i..].starts_with(b"https://")
            || b[i..].starts_with(b"mailto:"))
            && (i == 0 || is_ident_boundary(b, i - 1))
        {
            let end = scan_url(line, i);
            let url = &line[i..end];
            if url.ends_with('?') && url.len() > 8 {
                let before_q = url[..url.len() - 1].chars().next_back();
                let after_char = line[end..].chars().next();
                if before_q.is_some_and(|c| c != '?' && c != '/')
                    && is_question_terminator_after(after_char)
                {
                    return true;
                }
            }
            prev_prose_char = Some('a');
            i = end;
            continue;
        }

        let ch = line[i..].chars().next().unwrap();
        let next_i = i + ch.len_utf8();
        if ch == '?' || ch == '？' {
            let after_char = line[next_i..].chars().next();
            if is_question_preceded_by(prev_prose_char) && is_question_terminator_after(after_char)
            {
                return true;
            }
        }
        prev_prose_char = Some(ch);
        i = next_i;
    }
    false
}

fn is_question_preceded_by(prev: Option<char>) -> bool {
    let Some(ch) = prev else {
        return false;
    };
    ch.is_alphanumeric()
        || matches!(
            ch,
            ')' | ']' | '"' | '\'' | '`' | '*' | '_' | '”' | '’' | '%' | '!'
        )
}

fn is_question_terminator_after(after: Option<char>) -> bool {
    match after {
        None => true,
        Some(ch) => {
            ch.is_whitespace()
                || matches!(
                    ch,
                    ')' | ']' | '"' | '\'' | '*' | '_' | '~' | '!' | '?' | '？' | '”' | '’' | '—'
                )
        }
    }
}

fn is_horizontal_rule(line: &str) -> bool {
    let trimmed_cr = line.strip_suffix('\r').unwrap_or(line);
    let indent = trimmed_cr.bytes().take_while(|&c| c == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &trimmed_cr[indent..];
    let Some(&ch) = rest.as_bytes().first() else {
        return false;
    };
    if !matches!(ch, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0usize;
    for &c in rest.as_bytes() {
        if c == ch {
            count += 1;
        } else if !matches!(c, b' ' | b'\t') {
            return false;
        }
    }
    count >= 3
}

fn is_atx_heading(line: &str) -> bool {
    let trimmed_cr = line.strip_suffix('\r').unwrap_or(line);
    let indent = trimmed_cr.bytes().take_while(|&c| c == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &trimmed_cr[indent..];
    let hashes = rest.bytes().take_while(|&c| c == b'#').count();
    if !(1..=6).contains(&hashes) {
        return false;
    }
    let after = &rest[hashes..];
    after.is_empty() || after.starts_with(' ') || after.starts_with('\t')
}

fn is_table_divider(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || !t.contains('-') || !t.contains('|') {
        return false;
    }
    let mut cells = 0usize;
    for raw_cell in t
        .strip_prefix('|')
        .unwrap_or(t)
        .strip_suffix('|')
        .unwrap_or(t)
        .split('|')
    {
        let cell = raw_cell.trim();
        let inner = cell
            .strip_prefix(':')
            .unwrap_or(cell)
            .strip_suffix(':')
            .unwrap_or(cell);
        if inner.len() < 3 || !inner.bytes().all(|c| c == b'-') {
            return false;
        }
        cells += 1;
    }
    cells >= 1
}

fn is_table_row(line: &str) -> bool {
    let t = line.trim();
    t.contains('|') && (t.starts_with('|') || t.ends_with('|') || t.split('|').count() >= 3)
}

fn is_indented_code(line: &str) -> bool {
    let rest = if let Some(r) = line.strip_prefix("    ") {
        r
    } else if let Some(r) = line.strip_prefix('\t') {
        r
    } else {
        return false;
    };
    !rest.trim().is_empty()
}

fn strip_markdown_links(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        let is_image = b[i] == b'!' && b.get(i + 1) == Some(&b'[');
        if is_image || b[i] == b'[' {
            let open_bracket = if is_image { i + 1 } else { i };
            if let Some(rel_close) = text[open_bracket + 1..].find(']') {
                let close_bracket = open_bracket + 1 + rel_close;
                if b.get(close_bracket + 1) == Some(&b'(')
                    && let Some(close_paren) = find_matching_paren(text, close_bracket + 1)
                {
                    out.push_str(&text[open_bracket + 1..close_bracket]);
                    i = close_paren + 1;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_delimited(text: &str, delim: &str, word_bounded: bool) -> String {
    let bytes = text.as_bytes();
    let dlen = delim.len();
    let dbyte = delim.as_bytes()[0];
    let single = dlen == 1;
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        if text[i..].starts_with(delim) {
            let left_ok = if single {
                let not_dup_left = i == 0 || bytes[i - 1] != dbyte;
                let not_dup_right = bytes.get(i + 1) != Some(&dbyte);
                let not_ws_right = bytes.get(i + 1).is_some_and(|c| !c.is_ascii_whitespace());
                let word_ok = !word_bounded
                    || i == 0
                    || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_');
                not_dup_left && not_dup_right && not_ws_right && word_ok
            } else {
                true
            };
            if left_ok && let Some(rel_end) = text[i + dlen..].find(delim) {
                let end = i + dlen + rel_end;
                let inner = &text[i + dlen..end];
                let after = end + dlen;
                let inner_ok = !inner.is_empty()
                    && !inner.contains('\n')
                    && (dlen < 2 || !inner.as_bytes().contains(&dbyte))
                    && (!single || !inner.as_bytes().last().unwrap().is_ascii_whitespace());
                let right_ok = if word_bounded {
                    after >= bytes.len() || !bytes[after].is_ascii_alphanumeric()
                } else {
                    true
                };
                if inner_ok && right_ok {
                    out.push_str(inner);
                    i = after;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn unescape_markdown_punctuation(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && let Some(&next) = b.get(i + 1)
            && matches!(
                next,
                b'\\'
                    | b'`'
                    | b'*'
                    | b'_'
                    | b'['
                    | b']'
                    | b'('
                    | b')'
                    | b'<'
                    | b'>'
                    | b'|'
                    | b'~'
                    | b':'
                    | b'#'
                    | b'!'
                    | b'+'
                    | b'-'
            )
        {
            out.push(next as char);
            i += 2;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_inline_markdown(line: &str) -> String {
    let mut s = line.trim();
    let hashes = s.bytes().take_while(|&c| c == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &s[hashes..];
        if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
            s = rest.trim_start();
            let trimmed_end = s.trim_end_matches('#');
            if trimmed_end.len() < s.len() && trimmed_end.ends_with([' ', '\t']) {
                s = trimmed_end.trim_end();
            }
        }
    }
    while let Some(rest) = s.strip_prefix('>') {
        s = rest.trim_start();
    }
    if let Some(rest) = s
        .strip_prefix("- ")
        .or_else(|| s.strip_prefix("* "))
        .or_else(|| s.strip_prefix("+ "))
    {
        s = rest.trim_start();
    } else {
        let digits = s.bytes().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 {
            let after = &s[digits..];
            if let Some(rest) = after
                .strip_prefix(". ")
                .or_else(|| after.strip_prefix(") "))
            {
                s = rest.trim_start();
            }
        }
    }
    if let Some(rest) = s
        .strip_prefix("[ ] ")
        .or_else(|| s.strip_prefix("[x] "))
        .or_else(|| s.strip_prefix("[X] "))
    {
        s = rest.trim_start();
    }

    let mut owned = strip_markdown_links(s);
    owned = strip_delimited(&owned, "`", false);
    for _ in 0..4 {
        let next = strip_delimited(&owned, "~~", false);
        let next = strip_delimited(&next, "***", false);
        let next = strip_delimited(&next, "___", false);
        let next = strip_delimited(&next, "**", false);
        let next = strip_delimited(&next, "__", false);
        let next = strip_delimited(&next, "*", false);
        let next = strip_delimited(&next, "_", true);
        if next == owned {
            break;
        }
        owned = next;
    }
    owned = unescape_markdown_punctuation(&owned);
    owned.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn boilerplate_label_len(trimmed: &str) -> Option<usize> {
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 4 && bytes[..2].eq_ignore_ascii_case(b"tl") {
        let mut i = 2;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b';' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
        }
        if bytes
            .get(i..i + 2)
            .is_some_and(|s| s.eq_ignore_ascii_case(b"dr"))
        {
            return Some(i + 2);
        }
    }
    const LABELS: &[&str] = &[
        "tldr",
        "summary",
        "status",
        "update",
        "result",
        "overview",
        "note",
        "takeaway",
        "details",
        "context",
        "background",
        "recap",
        "progress",
        "fyi",
    ];
    LABELS
        .iter()
        .find(|lbl| {
            trimmed
                .get(..lbl.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(lbl))
        })
        .map(|lbl| lbl.len())
}

fn strip_boilerplate_prefix(plain: &str) -> (&str, bool, bool) {
    let trimmed = plain.trim();
    if trimmed.is_empty() {
        return ("", false, false);
    }
    let Some(len) = boilerplate_label_len(trimmed) else {
        return (trimmed, false, false);
    };
    let after_label = &trimmed[len..];
    let has_space_before = after_label.starts_with(char::is_whitespace);
    let rest = after_label.trim_start();
    if rest.is_empty() {
        return ("", true, true);
    }
    let Some(first_ch) = rest.chars().next() else {
        return ("", true, true);
    };
    let is_sep = first_ch == ':' || (has_space_before && matches!(first_ch, '-' | '–' | '—'));
    if is_sep {
        let after = rest[first_ch.len_utf8()..].trim();
        if after.is_empty() {
            ("", true, true)
        } else {
            (after, true, false)
        }
    } else if matches!(first_ch, '-' | '–' | '—') && rest[first_ch.len_utf8()..].trim().is_empty()
    {
        ("", true, true)
    } else {
        (trimmed, false, false)
    }
}

fn normalize_for_compare(text: &str) -> String {
    let plain = strip_inline_markdown(text);
    let (without_prefix, _, _) = strip_boilerplate_prefix(&plain);
    let collapsed: String = without_prefix
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    collapsed
        .trim_end_matches(['.', '!', '?', ':', ';', '…', '—', '–', '-'])
        .trim()
        .to_lowercase()
}

fn is_abbreviation_end(chars: &[char], dot_idx: usize) -> bool {
    let start = dot_idx.saturating_sub(4);
    let tail: String = chars[start..=dot_idx]
        .iter()
        .collect::<String>()
        .to_lowercase();
    for abbr in ["e.g.", "i.e.", "etc.", "vs."] {
        if tail.ends_with(abbr) {
            let abbr_len = abbr.chars().count();
            if dot_idx + 1 == abbr_len {
                return true;
            }
            let before = chars[dot_idx + 1 - abbr_len - 1];
            if !before.is_ascii_alphanumeric() {
                return true;
            }
        }
    }
    false
}

fn clip_words(text: &str, max_chars: usize) -> String {
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_owned();
    }
    let slice: String = text.chars().take(max_chars).collect();
    let trimmed_slice = slice.trim_end();
    let cut = match trimmed_slice.rfind(' ') {
        Some(pos) if pos > (trimmed_slice.len() * 3) / 5 => &trimmed_slice[..pos],
        _ => trimmed_slice,
    };
    format!(
        "{}…",
        cut.trim_end_matches([',', ':', ';', '.', '-', '–', '—'])
            .trim_end()
    )
}

fn first_sentence_or_clip(text: &str, max_chars: usize, max_sentences: usize) -> (String, bool) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return (String::new(), false);
    }
    let mut sentences = 0usize;
    let mut last_end = None;
    let scan_limit = chars.len().min(max_chars);

    for i in 0..scan_limit {
        let ch = chars[i];
        if ch != '.' && ch != '!' && ch != '?' {
            continue;
        }
        if ch == '.' {
            let prev = if i > 0 { chars[i - 1] } else { '\0' };
            let next = if i + 1 < chars.len() {
                chars[i + 1]
            } else {
                '\0'
            };
            if prev == '.' || next == '.' {
                continue;
            }
            if prev.is_ascii_digit() && next.is_ascii_digit() {
                continue;
            }
            if is_abbreviation_end(&chars, i) {
                continue;
            }
        }
        if i + 1 < chars.len() && !chars[i + 1].is_whitespace() {
            continue;
        }
        let end = i + 1;
        if end >= 20 {
            sentences += 1;
        }
        last_end = Some(end);
        if end >= 20 && sentences >= max_sentences {
            let lead: String = chars[..end]
                .iter()
                .collect::<String>()
                .trim_end()
                .to_owned();
            return (lead, end < chars.len());
        }
    }

    if chars.len() <= max_chars {
        return (text.to_owned(), false);
    }
    if let Some(end) = last_end
        && end >= 20
    {
        let lead: String = chars[..end]
            .iter()
            .collect::<String>()
            .trim_end()
            .to_owned();
        return (lead, true);
    }
    (clip_words(text, max_chars), true)
}

fn strip_lowercase_prefix<'a>(s: &'a str, lower_prefix: &str) -> Option<&'a str> {
    let mut s_chars = s.char_indices().peekable();
    let mut p_chars = lower_prefix.chars();
    while let Some(pc) = p_chars.next() {
        let (_, sc) = s_chars.next()?;
        let mut lower = sc.to_lowercase();
        if lower.next() != Some(pc) {
            return None;
        }
        for extra in lower {
            if p_chars.next() != Some(extra) {
                return None;
            }
        }
    }
    let next_byte = s_chars.peek().map_or(s.len(), |(idx, _)| *idx);
    Some(&s[next_byte..])
}

/// Builds a concise, scannable plain-text preview for an Inbox body. Deduplicates against `title`,
/// strips Markdown and boilerplate prefixes (`Summary:`, `Status:`, `TL;DR:`, `Update:`, etc.),
/// and returns `(preview, truncated)`.
pub fn inbox_body_preview(body: &str, title: &str, needs_answer: bool) -> (String, bool) {
    let max_chars = if needs_answer { 180 } else { 120 };
    let max_lines = if needs_answer { 2 } else { 1 };
    let max_sentences = if needs_answer { 2 } else { 1 };
    inbox_body_preview_with_limits(
        body,
        title,
        needs_answer,
        max_chars,
        max_lines,
        max_sentences,
    )
}

/// Same as [`inbox_body_preview`] with caller-chosen character, line, and sentence bounds (used by
/// chat bridge and push notifications).
pub fn inbox_body_preview_with_limits(
    body: &str,
    title: &str,
    allow_multi_paragraph: bool,
    max_chars: usize,
    max_lines: usize,
    max_sentences: usize,
) -> (String, bool) {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return (String::new(), false);
    }
    let normalized_title = if title.trim().is_empty() {
        String::new()
    } else {
        normalize_for_compare(title)
    };

    let mut fence: Option<(u8, usize)> = None;
    let mut has_fence = false;
    let mut first_fence_is_diff = false;
    let mut has_rule = false;
    let mut has_table = false;
    let mut has_indented_code = false;
    let mut has_secondary_heading = false;
    let mut non_empty_outside_fence = 0usize;
    let mut seen_non_heading_outside_fence = false;
    let mut prev_was_blank_or_start = true;
    let mut prev_saw_rule = false;

    struct ProseLine<'a> {
        text: &'a str,
        is_heading: bool,
        after_blank: bool,
        after_rule: bool,
    }
    let mut prose_lines: Vec<ProseLine<'_>> = Vec::new();
    let mut first_table_row: Option<String> = None;

    for raw_line in trimmed.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let was_in_fence = fence.is_some();
        let (in_fence, opened_info) = step_markdown_fence(line, &mut fence);
        if let Some(info) = opened_info {
            if !has_fence {
                has_fence = true;
                let info_lower = info.to_ascii_lowercase();
                first_fence_is_diff = info_lower == "diff" || info_lower.starts_with("diff ");
            }
            prev_was_blank_or_start = true;
            continue;
        }
        if in_fence {
            if !first_fence_is_diff && was_in_fence && line.trim_start().starts_with("diff --git ")
            {
                first_fence_is_diff = true;
            }
            continue;
        }
        if line.trim().is_empty() {
            prev_was_blank_or_start = true;
            continue;
        }
        if is_horizontal_rule(line) {
            has_rule = true;
            prev_was_blank_or_start = true;
            prev_saw_rule = true;
            continue;
        }
        if is_table_divider(line) {
            has_table = true;
            continue;
        }
        if is_table_row(line) {
            has_table = true;
            if first_table_row.is_none() {
                let cells: Vec<String> = line
                    .trim()
                    .trim_matches('|')
                    .split('|')
                    .map(strip_inline_markdown)
                    .filter(|c| !c.is_empty())
                    .collect();
                if !cells.is_empty() {
                    first_table_row = Some(cells.join(" · "));
                }
            }
            prev_was_blank_or_start = false;
            continue;
        }
        if prev_was_blank_or_start && is_indented_code(line) {
            has_indented_code = true;
            continue;
        }

        let heading = is_atx_heading(line);
        if heading && seen_non_heading_outside_fence {
            has_secondary_heading = true;
        }
        if !heading {
            seen_non_heading_outside_fence = true;
        }
        non_empty_outside_fence += 1;
        prose_lines.push(ProseLine {
            text: line,
            is_heading: heading,
            after_blank: prev_was_blank_or_start,
            after_rule: prev_saw_rule,
        });
        prev_was_blank_or_start = false;
        prev_saw_rule = false;
    }

    let has_structured =
        has_fence || has_rule || has_table || has_indented_code || has_secondary_heading;

    if !normalized_title.is_empty()
        && !has_structured
        && normalize_for_compare(trimmed) == normalized_title
    {
        return (String::new(), false);
    }

    let mut summary = String::new();
    let mut has_body_prose = false;
    let mut last_was_heading = false;
    let mut total_chars = 0usize;
    let mut checked_leading_title = false;
    let mut dropped_content = has_structured || non_empty_outside_fence > max_lines;
    let mut has_formatting_or_link =
        trimmed.contains("http://") || trimmed.contains("https://") || trimmed.contains("](");

    for (idx, entry) in prose_lines.iter().enumerate() {
        if (entry.is_heading || entry.after_rule) && has_body_prose {
            dropped_content = true;
            break;
        }
        if entry.after_blank && has_body_prose && !allow_multi_paragraph {
            dropped_content = true;
            break;
        }
        let entry_normalized = entry.text.split_whitespace().collect::<Vec<_>>().join(" ");
        let raw_plain = strip_inline_markdown(entry.text);
        if raw_plain != entry_normalized {
            has_formatting_or_link = true;
        }
        let (stripped_plain, stripped, is_only_label) = strip_boilerplate_prefix(&raw_plain);
        if stripped {
            dropped_content = true;
        }
        if is_only_label || stripped_plain.is_empty() {
            continue;
        }
        let mut plain = stripped_plain.to_owned();
        if !checked_leading_title {
            if !normalized_title.is_empty() {
                let norm_line = normalize_for_compare(&plain);
                let has_more_lines = idx + 1 < prose_lines.len();
                if norm_line == normalized_title {
                    dropped_content = true;
                    continue;
                }
                if let Some(norm_tail) = norm_line.strip_prefix(&normalized_title)
                    && (norm_tail.starts_with([':', '-', '–', '—', '.', '!', '?'])
                        || (norm_tail.starts_with(' ')
                            && norm_tail
                                .trim_start_matches(' ')
                                .starts_with(['-', '–', '—'])))
                {
                    if entry.is_heading && has_more_lines {
                        dropped_content = true;
                        continue;
                    }
                    if let Some(after_title) = strip_lowercase_prefix(&plain, &normalized_title) {
                        let after_trim = after_title.trim_start();
                        if let Some(sep_ch) = after_trim.chars().next() {
                            let has_space_before = after_title.starts_with(char::is_whitespace);
                            let after_sep = &after_trim[sep_ch.len_utf8()..];
                            let is_sep = matches!(sep_ch, ':' | '.' | '!' | '?')
                                || (matches!(sep_ch, '-' | '–' | '—')
                                    && (has_space_before
                                        || after_sep.is_empty()
                                        || after_sep.starts_with(char::is_whitespace)));
                            if is_sep {
                                let rest = after_sep.trim();
                                dropped_content = true;
                                if rest.is_empty() {
                                    continue;
                                }
                                plain = rest.to_owned();
                            }
                        }
                    }
                }
            }
            checked_leading_title = true;
        }
        if !summary.is_empty() {
            let sep = if last_was_heading && !summary.ends_with(['.', '?', '!', ':', '—', '–', '-'])
            {
                " — "
            } else {
                " "
            };
            summary.push_str(sep);
            total_chars += sep.chars().count();
        }
        total_chars += plain.chars().count();
        summary.push_str(&plain);
        last_was_heading = entry.is_heading;
        if !entry.is_heading {
            has_body_prose = true;
        }
        if total_chars >= max_chars {
            if idx + 1 < prose_lines.len() {
                dropped_content = true;
            }
            break;
        }
    }

    if summary.is_empty() {
        if has_fence {
            return (
                if first_fence_is_diff {
                    "Diff".to_owned()
                } else {
                    "Code snippet".to_owned()
                },
                true,
            );
        }
        if has_table {
            return (first_table_row.unwrap_or_else(|| "Table".to_owned()), true);
        }
        if has_indented_code {
            return ("Code snippet".to_owned(), true);
        }
        return (String::new(), false);
    }

    let (preview, clipped) = first_sentence_or_clip(&summary, max_chars, max_sentences);
    (
        preview,
        clipped || dropped_content || has_formatting_or_link,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_split_into_needs_answer_and_to_read() {
        for kind in [
            InboxItemKind::Question,
            InboxItemKind::ActionNeeded,
            InboxItemKind::Decision,
            InboxItemKind::Approval,
            InboxItemKind::TeamTask,
            InboxItemKind::SkillProposal,
        ] {
            assert!(kind.needs_answer(), "{kind:?} should need an answer");
        }
        for kind in [
            InboxItemKind::Review,
            InboxItemKind::Note,
            InboxItemKind::InReview,
            InboxItemKind::FailedRun,
            InboxItemKind::RoutineResult,
            InboxItemKind::RoutinePaused,
            InboxItemKind::ExpiredAccount,
            InboxItemKind::SpendAnomaly,
        ] {
            assert!(!kind.needs_answer(), "{kind:?} should be to-read");
        }
    }

    #[test]
    fn text_contains_question_distinguishes_real_questions_from_code_urls_and_status_updates() {
        // Real questions in prose.
        for q in [
            "Should we launch at $29 or $49?",
            "Can you check `config.toml`?",
            "**Should we merge this today?**",
            "Pick Option A (or Option B)?",
            "Did you see https://example.com/page?",
            "Wait, really?!",
            "这个要今天上线吗？",
            "Blocked on billing.\nWhich Stripe account should we use?",
        ] {
            assert!(text_contains_question(q), "expected question for: {q:?}");
        }

        // Non-questions: status updates, blockers, URLs with query strings, code blocks, operators.
        for non_q in [
            "",
            "?",
            "Delegated to Bo and Cy. Waiting on open subtasks.",
            "Blocked on external Stripe sandbox outage (503).",
            "Status: finished backend changes, awaiting review.",
            "See https://example.com/search?q=test&sort=asc for details.",
            "Open [the logs](https://example.com/runs?id=123&tab=raw).",
            "Check [settings](/settings?tab=general) when ready.",
            "Run `cmd --help?` or inspect `foo?.bar`.",
            "```rust\nlet x = fetch_data()?;\nlet y = a ? b : c;\n```",
            "~~~ts\nconst v = cfg?.host ?? 'localhost';\n~~~",
            "Type is `value?: string` and fallback uses a ?? b or x ? y : z.",
            "Call foo?.bar or handle name?: string outside backticks.",
        ] {
            assert!(
                !text_contains_question(non_q),
                "unexpected false positive for: {non_q:?}"
            );
        }
    }

    #[test]
    fn inbox_body_preview_strips_boilerplate_and_deduplicates_title() {
        assert_eq!(
            inbox_body_preview("Summary: Shipped the fix.", "Release", false),
            ("Shipped the fix.".into(), true)
        );
        assert_eq!(
            inbox_body_preview("Context: DNS propagated.\n\nMore logs.", "DNS", false),
            ("DNS propagated.".into(), true)
        );
        assert_eq!(
            inbox_body_preview("FYI — Cache cleared.", "Cache", false),
            ("Cache cleared.".into(), true)
        );
        assert_eq!(
            inbox_body_preview("Context-aware routing passed.", "Routing", false),
            ("Context-aware routing passed.".into(), false)
        );
        assert_eq!(
            inbox_body_preview(
                "### Shipped release\n\nShipped release",
                "Shipped release",
                false
            ),
            (String::new(), false)
        );
    }
}
