//! Shared inline `/` autocomplete overlay, sub-pickers, and `slash.execute` state
//! (`API_LEVEL = 55` catalog, `API_LEVEL = 56` execution).
//!
//! Used by Standalone Chat, Personal Assistants, and Task comments.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use zerohead_core::harness::{EffortLevel, HarnessInfo, HarnessState};
use zerohead_core::{
    AdapterKind, AgentId, Company, CompanyId, SkillScope, SlashCatalogParams, SlashCatalogResult,
    SlashEntry, SlashExecuteParams, SlashExecuteResult, SlashInvocation, SlashKind, SlashOutcome,
    SlashSurface, StandaloneChatId, TaskId, enum_str,
};

use crate::client::RpcClient;
use crate::confirm::{Confirm, ConfirmKey};
use crate::memory_ui::clean;
use crate::models::{ModelCatalogs, effort_label, resolve_model};
use crate::theme::Palette;

/// First server API level exposing `slash.catalog` and `harness.commands`.
pub const SLASH_COMMANDS_API_LEVEL: u32 = 55;
/// First server API level exposing `slash.execute` and `invocation` transcript metadata.
pub const SLASH_DISPATCH_API_LEVEL: u32 = 56;

/// Cache key identifying the context a `slash.catalog` response belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CatalogKey {
    pub surface: SlashSurface,
    pub company_id: Option<CompanyId>,
    pub agent_id: Option<AgentId>,
    pub chat_id: Option<StandaloneChatId>,
    pub adapter: Option<AdapterKind>,
}

impl CatalogKey {
    pub fn to_params(&self) -> SlashCatalogParams {
        SlashCatalogParams {
            surface: self.surface,
            company_id: self.company_id.clone(),
            agent_id: self.agent_id.clone(),
            chat_id: self.chat_id.clone(),
            adapter: self.adapter,
        }
    }
}

/// Which TUI surface initiated a `slash.execute` call so its outcome routes back cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashTarget {
    StandaloneChat {
        chat_id: Option<StandaloneChatId>,
        adapter: AdapterKind,
        model: Option<String>,
        effort: Option<EffortLevel>,
        company_id: Option<CompanyId>,
    },
    AssistantNewChat {
        company_id: CompanyId,
        agent_id: AgentId,
    },
    AssistantReply {
        company_id: CompanyId,
        agent_id: AgentId,
        thread_id: TaskId,
    },
    TaskComment {
        company_id: CompanyId,
        task_id: TaskId,
        reopen: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashConfirmPayload {
    pub target: SlashTarget,
    pub action_payload: SlashExecuteParams,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashCall {
    LoadCatalog(CatalogKey),
    Execute {
        request_gen: u64,
        target: SlashTarget,
        params: SlashExecuteParams,
    },
}

#[derive(Debug, Clone)]
pub enum SlashResult {
    CatalogLoaded {
        key: CatalogKey,
        result: Result<Vec<SlashEntry>, String>,
    },
    Executed {
        request_gen: u64,
        target: SlashTarget,
        original_input: String,
        result: Result<SlashOutcome, String>,
    },
}

pub async fn execute(client: &RpcClient, call: SlashCall) -> SlashResult {
    match call {
        SlashCall::LoadCatalog(key) => {
            let params = key.to_params();
            let result = client
                .call::<_, SlashCatalogResult>("slash.catalog", &params)
                .await
                .map(|r| r.entries)
                .map_err(crate::format_tui_error);
            SlashResult::CatalogLoaded { key, result }
        }
        SlashCall::Execute {
            request_gen,
            target,
            params,
        } => {
            let original_input = params.input.clone();
            let result = client
                .call::<_, SlashExecuteResult>("slash.execute", &params)
                .await
                .map(|r| r.outcome)
                .map_err(crate::format_tui_error);
            SlashResult::Executed {
                request_gen,
                target,
                original_input,
                result,
            }
        }
    }
}

/// Cached catalog + inline overlay + confirmation state shared across TUI composers.
#[derive(Debug, Clone, Default)]
pub struct SlashState {
    pub catalog_key: Option<CatalogKey>,
    pub entries: Vec<SlashEntry>,
    pub loading: bool,
    pub selection: Option<usize>,
    /// True only when the user explicitly moved selection with `Up`/`Down`/`Ctrl+P`/`Ctrl+N`.
    pub user_selected: bool,
    pub dismissed_text: Option<String>,
    pub pending_confirm: Option<Confirm<SlashConfirmPayload>>,
    /// Monotonic generation bumped on every context switch or invalidation so delayed responses
    /// are dropped cleanly.
    pub request_gen: u64,
    pub busy: bool,
}

impl SlashState {
    /// Bumps the execution generation and returns the new value.
    pub fn next_request_gen(&mut self) -> u64 {
        self.request_gen = self.request_gen.wrapping_add(1);
        self.request_gen
    }

    /// Full invalidation on screen/company/computer/context switches: clears cached catalog,
    /// bumps `request_gen`, clears `pending_confirm`, releases `busy`, and resets overlay.
    pub fn invalidate(&mut self) {
        self.catalog_key = None;
        self.entries.clear();
        self.loading = false;
        self.pending_confirm = None;
        self.busy = false;
        self.next_request_gen();
        self.reset_overlay();
    }

    /// Invalidates only the cached catalog (for background skill/memory/harness events) so the
    /// next open or active composer reloads without tearing down an unrelated in-flight request.
    pub fn invalidate_catalog(&mut self) {
        self.catalog_key = None;
        self.entries.clear();
        self.loading = false;
        self.reset_overlay();
    }

    pub fn reset_overlay(&mut self) {
        self.selection = None;
        self.user_selected = false;
        self.dismissed_text = None;
    }

    pub fn clear_confirm(&mut self) {
        self.pending_confirm = None;
    }

    /// Requests a catalog load once per context key when `api_level >= SLASH_COMMANDS_API_LEVEL`.
    /// Never fires per keystroke.
    pub fn ensure_catalog(&mut self, key: CatalogKey, api_level: u32) -> Option<SlashCall> {
        if api_level < SLASH_COMMANDS_API_LEVEL {
            return None;
        }
        if self.catalog_key.as_ref() == Some(&key) {
            return None;
        }
        self.catalog_key = Some(key.clone());
        self.entries.clear();
        self.loading = true;
        self.reset_overlay();
        Some(SlashCall::LoadCatalog(key))
    }

    pub fn apply_catalog(&mut self, key: &CatalogKey, result: Result<Vec<SlashEntry>, String>) {
        if self.catalog_key.as_ref() != Some(key) {
            return;
        }
        self.loading = false;
        match result {
            Ok(entries) => self.entries = entries,
            // Release failed cache key so subsequent opens retry instead of staying stuck empty.
            Err(_) => {
                self.catalog_key = None;
                self.entries.clear();
            }
        }
    }

    /// Handles keys while a `ConfirmRequired` modal is active.
    pub fn on_confirm_key(&mut self, key: KeyEvent) -> Option<Option<SlashCall>> {
        let confirm = self.pending_confirm.as_mut()?;
        match confirm.key(key) {
            ConfirmKey::Stay => Some(None),
            ConfirmKey::Close => {
                self.pending_confirm = None;
                self.busy = false;
                Some(None)
            }
            ConfirmKey::Send => {
                let mut payload = confirm.kind.action_payload.clone();
                payload.confirm_agent_update = Some(true);
                let target = confirm.kind.target.clone();
                let req_gen = self.next_request_gen();
                self.busy = true;
                Some(Some(SlashCall::Execute {
                    request_gen: req_gen,
                    target,
                    params: payload,
                }))
            }
        }
    }

    /// Opens the confirmation modal for a `SlashOutcome::ConfirmRequired` result.
    pub fn open_confirm(
        &mut self,
        target: SlashTarget,
        summary: String,
        action_payload: SlashExecuteParams,
    ) {
        self.pending_confirm = Some(Confirm::new(
            SlashConfirmPayload {
                target,
                action_payload,
            },
            "Confirm default change",
            summary,
            "Confirm",
            "Updating…",
        ));
    }

    /// Handles a key event inside an inline composer. Returns `PassThrough` when the overlay is
    /// closed or the key is a regular text edit / submission key.
    pub fn on_composer_key(
        &mut self,
        key: KeyEvent,
        input: &str,
        picker_ctx: &PickerContext<'_>,
        api_level: u32,
    ) -> SlashKeyResult {
        if api_level < SLASH_COMMANDS_API_LEVEL {
            return SlashKeyResult::PassThrough;
        }
        let Some(menu) = self.active_menu(input, picker_ctx) else {
            return SlashKeyResult::PassThrough;
        };
        let count = menu.len();
        if count == 0 {
            return SlashKeyResult::PassThrough;
        }
        let active = self.active_index(&menu);

        let is_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let is_alt = key.modifiers.contains(KeyModifiers::ALT);
        if is_alt {
            return SlashKeyResult::PassThrough;
        }

        match key.code {
            KeyCode::Down if !is_ctrl => {
                self.selection = Some((active + 1) % count);
                self.user_selected = true;
                SlashKeyResult::Consumed
            }
            KeyCode::Char('n') if is_ctrl => {
                self.selection = Some((active + 1) % count);
                self.user_selected = true;
                SlashKeyResult::Consumed
            }
            KeyCode::Up if !is_ctrl => {
                self.selection = Some((active + count - 1) % count);
                self.user_selected = true;
                SlashKeyResult::Consumed
            }
            KeyCode::Char('p') if is_ctrl => {
                self.selection = Some((active + count - 1) % count);
                self.user_selected = true;
                SlashKeyResult::Consumed
            }
            KeyCode::Esc => {
                self.dismissed_text = Some(input.to_owned());
                self.selection = None;
                self.user_selected = false;
                SlashKeyResult::Consumed
            }
            KeyCode::Tab => self.choose(&menu, active, input, true, api_level),
            KeyCode::Enter => self.choose(&menu, active, input, false, api_level),
            _ => SlashKeyResult::PassThrough,
        }
    }

    fn choose(
        &mut self,
        menu: &ActiveMenu,
        index: usize,
        raw_input: &str,
        is_tab: bool,
        api_level: u32,
    ) -> SlashKeyResult {
        match menu {
            ActiveMenu::SubPicker {
                command_name: cmd,
                query,
                options,
                ..
            } => {
                let Some(option) = options.get(index) else {
                    return SlashKeyResult::PassThrough;
                };
                let exact = query.trim().eq_ignore_ascii_case(&option.value);
                if !is_tab && !self.user_selected && !exact {
                    // Never hijack partial unnavigated input on Enter; pass literal text through.
                    self.dismissed_text = Some(raw_input.to_owned());
                    self.selection = None;
                    self.user_selected = false;
                    return SlashKeyResult::PassThrough;
                }
                let next = format!("/{cmd} {}", option.value);
                self.selection = None;
                self.user_selected = false;
                self.dismissed_text = Some(next.clone());
                SlashKeyResult::UpdateBuffer(next)
            }
            ActiveMenu::Commands { query, groups, .. } => {
                let flat: Vec<&SlashEntry> = groups.iter().flat_map(|g| g.entries.iter()).collect();
                let Some(entry) = flat.get(index) else {
                    return SlashKeyResult::PassThrough;
                };
                let token = command_name(entry);
                let exact = query.eq_ignore_ascii_case(token)
                    || query.eq_ignore_ascii_case(&entry.qualified_name);
                if !is_tab && !self.user_selected && !exact {
                    // Prevent fuzzy autocomplete from hijacking incomplete tokens (e.g. `/sto`)
                    // or single-component literal paths (e.g. `/tmp`) on Enter.
                    self.dismissed_text = Some(raw_input.to_owned());
                    self.selection = None;
                    self.user_selected = false;
                    return SlashKeyResult::PassThrough;
                }
                // Gate immediate execution strictly on API level >= 56. On API 55, autocomplete
                // remains completion-only and never invokes `slash.execute`.
                if !is_tab
                    && api_level >= SLASH_DISPATCH_API_LEVEL
                    && entry.picker.is_none()
                    && entry.runs_without_args
                {
                    self.selection = None;
                    self.user_selected = false;
                    self.dismissed_text = Some(format!("/{token}"));
                    SlashKeyResult::ExecuteNow(format!("/{token}"))
                } else {
                    let next = format!("/{token} ");
                    self.selection = None;
                    self.user_selected = false;
                    self.dismissed_text = None;
                    SlashKeyResult::UpdateBuffer(next)
                }
            }
        }
    }

    /// Call whenever the composer text changes due to normal typing/backspace.
    pub fn on_buffer_edited(&mut self) {
        self.selection = None;
        self.user_selected = false;
        self.dismissed_text = None;
    }

    /// Computes the currently open menu (main command list or sub-picker), if any.
    pub fn active_menu(&self, input: &str, picker_ctx: &PickerContext<'_>) -> Option<ActiveMenu> {
        if self.dismissed_text.as_deref() == Some(input) {
            return None;
        }
        let (name, args) = parse_slash_input(input)?;
        if let Some(args) = args {
            let exact = self
                .entries
                .iter()
                .find(|e| command_name(e) == name || e.qualified_name == name)?;
            let picker = exact.picker.as_deref()?;
            let options = filter_picker_options(picker, args, picker_ctx);
            if options.is_empty() {
                return None;
            }
            let preferred = options.iter().position(|o| o.value == args);
            Some(ActiveMenu::SubPicker {
                command_name: name.to_owned(),
                picker: picker.to_owned(),
                query: args.to_owned(),
                options,
                preferred,
            })
        } else {
            let groups = filter_commands(&self.entries, name);
            if groups.is_empty() {
                return None;
            }
            let preferred = groups
                .iter()
                .flat_map(|g| g.entries.iter())
                .position(|e| command_name(e) == name);
            Some(ActiveMenu::Commands {
                query: name.to_owned(),
                groups,
                preferred,
            })
        }
    }

    pub fn active_index(&self, menu: &ActiveMenu) -> usize {
        let count = menu.len();
        if count == 0 {
            return 0;
        }
        if let Some(sel) = self.selection
            && sel < count
        {
            return sel;
        }
        menu.preferred().unwrap_or(0).min(count - 1)
    }

    pub fn is_menu_open(
        &self,
        input: &str,
        picker_ctx: &PickerContext<'_>,
        api_level: u32,
    ) -> bool {
        api_level >= SLASH_COMMANDS_API_LEVEL && self.active_menu(input, picker_ctx).is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashKeyResult {
    PassThrough,
    Consumed,
    UpdateBuffer(String),
    ExecuteNow(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct CommandGroup {
    pub label: String,
    pub start: usize,
    pub entries: Vec<SlashEntry>,
}

#[derive(Debug, Clone)]
pub enum ActiveMenu {
    Commands {
        query: String,
        groups: Vec<CommandGroup>,
        preferred: Option<usize>,
    },
    SubPicker {
        command_name: String,
        picker: String,
        query: String,
        options: Vec<PickerOption>,
        preferred: Option<usize>,
    },
}

impl ActiveMenu {
    pub fn len(&self) -> usize {
        match self {
            ActiveMenu::Commands { groups, .. } => groups.iter().map(|g| g.entries.len()).sum(),
            ActiveMenu::SubPicker { options, .. } => options.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn preferred(&self) -> Option<usize> {
        match self {
            ActiveMenu::Commands { preferred, .. } | ActiveMenu::SubPicker { preferred, .. } => {
                *preferred
            }
        }
    }
}

/// Read-only context used to populate inline sub-pickers from cached client state.
pub struct PickerContext<'a> {
    pub adapter: Option<AdapterKind>,
    pub active_model: Option<&'a str>,
    pub model_catalogs: &'a ModelCatalogs,
    pub harnesses: &'a [HarnessInfo],
    pub companies: &'a [Company],
}

/// Returns the display/insertion token (without leading `/`).
pub fn command_name(entry: &SlashEntry) -> &str {
    if entry.requires_qualification {
        &entry.qualified_name
    } else {
        &entry.name
    }
}

/// Returns true when `input` should be sent through `slash.execute` (at `api_level >= 56`).
/// Rejects literal paths like `/usr/local/bin/foo` (contains `/` inside the command token).
pub fn should_execute_slash(input: &str, api_level: u32) -> bool {
    if api_level < SLASH_DISPATCH_API_LEVEL {
        return false;
    }
    let Some(rest) = input.strip_prefix('/') else {
        return false;
    };
    let token = rest
        .split_once(char::is_whitespace)
        .map_or(rest, |(name, _)| name);
    !token.is_empty() && !token.contains('/')
}

/// Returns true for `/compact` or `/compress` (with optional focus arguments), which Standalone
/// Chat routes through `standalone_chat.send` to receive the ordered `(user, assistant)` pair.
pub fn is_compact_command(input: &str) -> bool {
    let trimmed = input.trim();
    let Some(rest) = trimmed.strip_prefix('/') else {
        return false;
    };
    let token = rest
        .split_once(char::is_whitespace)
        .map_or(rest, |(name, _)| name);
    matches!(token, "compact" | "compress")
}

/// Returns true for bare `/skills` or `/help` (with no filter arguments).
pub fn is_bare_skills_command(input: &str) -> bool {
    matches!(input.trim(), "/skills" | "/help")
}

/// Parses a composer input starting with `/` at index 0.
/// Returns `None` if it does not start with `/` or if the command token contains `/` (e.g. a path).
pub fn parse_slash_input(input: &str) -> Option<(&str, Option<&str>)> {
    let rest = input.strip_prefix('/')?;
    if let Some(pos) = rest.find(char::is_whitespace) {
        let name = &rest[..pos];
        if name.contains('/') {
            return None;
        }
        let after_ws = &rest[pos + rest[pos..].chars().next()?.len_utf8()..];
        Some((name, Some(after_ws)))
    } else {
        if rest.contains('/') {
            return None;
        }
        Some((rest, None))
    }
}

pub fn group_name(entry: &SlashEntry) -> String {
    match entry.kind {
        SlashKind::Skill => "Skills".to_owned(),
        SlashKind::ModelCommand | SlashKind::SessionCommand => "Model & session".to_owned(),
        SlashKind::HarnessCommand => {
            let prefix = entry
                .harness
                .map(|h| enum_str(&h).replace('_', " "))
                .unwrap_or_else(|| "Harness".to_owned());
            format!("{prefix} commands")
        }
    }
}

pub fn filter_commands(entries: &[SlashEntry], query: &str) -> Vec<CommandGroup> {
    let needle = query.to_ascii_lowercase();
    let mut order: Vec<String> = vec!["Skills".to_owned(), "Model & session".to_owned()];
    let mut map: std::collections::HashMap<String, Vec<SlashEntry>> =
        std::collections::HashMap::new();
    for entry in entries {
        let name = command_name(entry);
        let matches = name.to_ascii_lowercase().contains(&needle)
            || entry.label.to_ascii_lowercase().contains(&needle)
            || entry.description.to_ascii_lowercase().contains(&needle);
        if !matches {
            continue;
        }
        let g = group_name(entry);
        if !order.contains(&g) {
            order.push(g.clone());
        }
        map.entry(g).or_default().push(entry.clone());
    }
    let mut offset = 0usize;
    let mut out = Vec::new();
    for label in order {
        let Some(mut group) = map.remove(&label) else {
            continue;
        };
        if group.is_empty() {
            continue;
        }
        group.sort_by(|a, b| {
            let an = command_name(a).to_ascii_lowercase();
            let bn = command_name(b).to_ascii_lowercase();
            let exact_cmp = (bn == needle).cmp(&(an == needle));
            if exact_cmp != std::cmp::Ordering::Equal {
                return exact_cmp;
            }
            (bn.starts_with(&needle)).cmp(&(an.starts_with(&needle)))
        });
        let start = offset;
        offset += group.len();
        out.push(CommandGroup {
            label,
            start,
            entries: group,
        });
    }
    out
}

pub fn picker_options(picker: &str, ctx: &PickerContext<'_>) -> Vec<PickerOption> {
    match picker {
        "model" => {
            let Some(adapter) = ctx.adapter else {
                return Vec::new();
            };
            let mut models = ctx.model_catalogs.harness_catalog(adapter).models;
            if matches!(adapter, AdapterKind::Pi | AdapterKind::Opencode) {
                for m in ctx.model_catalogs.openrouter_models() {
                    if !models.iter().any(|existing| existing.id == m.id) {
                        models.push(m);
                    }
                }
            }
            models
                .into_iter()
                .map(|m| PickerOption {
                    label: if m.label.trim().is_empty() {
                        m.id.clone()
                    } else {
                        m.label
                    },
                    value: m.id,
                })
                .collect()
        }
        "effort" => {
            let Some(adapter) = ctx.adapter else {
                return Vec::new();
            };
            let mut models = ctx.model_catalogs.harness_catalog(adapter).models;
            let openrouter = if matches!(adapter, AdapterKind::Pi | AdapterKind::Opencode) {
                ctx.model_catalogs.openrouter_models()
            } else {
                Vec::new()
            };
            for m in &openrouter {
                if !models.iter().any(|existing| existing.id == m.id) {
                    models.push(m.clone());
                }
            }
            let active = ctx.active_model.unwrap_or("");
            let selected = resolve_model(&models, active).map(|(m, _)| m).or_else(|| {
                let slug = active.strip_prefix("openrouter/")?;
                openrouter
                    .iter()
                    .find(|m| m.id == slug || m.resolved_id.as_deref() == Some(slug))
            });
            let levels: Vec<EffortLevel> = selected
                .map(|m| m.effort_levels.clone())
                .unwrap_or_default();
            levels
                .into_iter()
                .map(|level| PickerOption {
                    value: level.as_str().to_owned(),
                    label: effort_label(level).to_owned(),
                })
                .collect()
        }
        "harness" => ctx
            .harnesses
            .iter()
            .filter(|h| h.state == HarnessState::Connected && !h.missing)
            .map(|h| PickerOption {
                value: enum_str(&h.harness),
                label: h.label.clone(),
            })
            .collect(),
        "company" => {
            let mut out = vec![PickerOption {
                value: "off".to_owned(),
                label: "Independent".to_owned(),
            }];
            for c in ctx.companies {
                out.push(PickerOption {
                    value: c.name.clone(),
                    label: c.name.clone(),
                });
            }
            out
        }
        _ => Vec::new(),
    }
}

pub fn filter_picker_options(
    picker: &str,
    query: &str,
    ctx: &PickerContext<'_>,
) -> Vec<PickerOption> {
    let needle = query.trim().to_ascii_lowercase();
    picker_options(picker, ctx)
        .into_iter()
        .filter(|o| {
            needle.is_empty()
                || o.label.to_ascii_lowercase().contains(&needle)
                || o.value.to_ascii_lowercase().contains(&needle)
        })
        .collect()
}

/// Human-readable scope label for a skill invocation badge or menu tag.
pub fn scope_label(scope: SkillScope) -> &'static str {
    match scope {
        SkillScope::Personal => "personal",
        SkillScope::PersonalExternal => "personal linked",
        SkillScope::Company => "company",
        SkillScope::Team => "team",
        SkillScope::Agent => "agent",
        SkillScope::External => "linked",
    }
}

/// Formats a compact invocation chip (e.g. `[/review · personal]`) so user bubbles never dump raw
/// expanded skill Markdown.
pub fn format_invocation_badge(invocation: &SlashInvocation) -> String {
    let cmd = clean(&invocation.command);
    if let Some(scope) = invocation.skill_scope {
        format!("[{cmd} · {}]", scope_label(scope))
    } else if let Some(harness) = invocation.harness {
        format!("[{cmd} · {}]", enum_str(&harness).replace('_', " "))
    } else {
        format!("[{cmd}]")
    }
}

/// Formats a user message with an attached `SlashInvocation` as a compact badge + args pair,
/// never showing raw expanded Markdown.
pub fn format_invocation_user_text(invocation: &SlashInvocation) -> (String, Option<String>) {
    let badge = format_invocation_badge(invocation);
    let args = invocation
        .args
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(clean);
    (badge, args)
}

/// Renders the inline `/` autocomplete overlay or sub-picker anchored above the composer.
pub fn render_overlay(
    frame: &mut Frame,
    bounds: Rect,
    slash: &SlashState,
    input: &str,
    picker_ctx: &PickerContext<'_>,
    api_level: u32,
    palette: &Palette,
) {
    if api_level < SLASH_COMMANDS_API_LEVEL {
        return;
    }
    let Some(menu) = slash.active_menu(input, picker_ctx) else {
        return;
    };
    let active = slash.active_index(&menu);
    let mut lines: Vec<Line<'static>> = Vec::new();
    let title: String;

    match &menu {
        ActiveMenu::SubPicker {
            picker, options, ..
        } => {
            title = format!("Choose {picker} (↑↓/Ctrl-P/N  Tab complete  Enter pick  Esc close)");
            for (idx, opt) in options.iter().enumerate() {
                let selected = idx == active;
                let marker = if selected { "▸ " } else { "  " };
                let row_bg = if selected && !palette.is_plain {
                    palette.current_bg
                } else {
                    palette.raised_bg
                };
                let label_style = if selected {
                    Style::default()
                        .fg(palette.text)
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.text).bg(row_bg)
                };
                let mut spans = vec![Span::styled(
                    format!("{marker}{}", clean(&opt.label)),
                    label_style,
                )];
                if opt.label != opt.value {
                    spans.push(Span::styled(
                        format!("  {}", clean(&opt.value)),
                        Style::default().fg(palette.text_muted).bg(row_bg),
                    ));
                }
                lines.push(Line::from(spans));
            }
        }
        ActiveMenu::Commands { groups, .. } => {
            title = if api_level >= SLASH_DISPATCH_API_LEVEL {
                "Slash commands (↑↓/Ctrl-P/N  Tab complete  Enter run/pick  Esc close)".into()
            } else {
                "Slash commands (↑↓/Ctrl-P/N  Tab complete  Esc close)".into()
            };
            for group in groups {
                lines.push(Line::from(Span::styled(
                    clean(&group.label),
                    Style::default()
                        .fg(palette.text_muted)
                        .bg(palette.raised_bg)
                        .add_modifier(Modifier::BOLD),
                )));
                for (offset, entry) in group.entries.iter().enumerate() {
                    let idx = group.start + offset;
                    let selected = idx == active;
                    let marker = if selected { "▸ " } else { "  " };
                    let row_bg = if selected && !palette.is_plain {
                        palette.current_bg
                    } else {
                        palette.raised_bg
                    };
                    let name_style = if selected {
                        Style::default()
                            .fg(palette.text)
                            .bg(row_bg)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(palette.text).bg(row_bg)
                    };
                    let mut spans = vec![Span::styled(
                        format!("{marker}/{}", clean(command_name(entry))),
                        name_style,
                    )];
                    if let Some(hint) = entry
                        .argument_hint
                        .as_deref()
                        .filter(|s| !s.trim().is_empty())
                    {
                        spans.push(Span::styled(
                            format!(" {}", clean(hint)),
                            Style::default().fg(palette.text_muted).bg(row_bg),
                        ));
                    }
                    let desc = if !entry.description.trim().is_empty() {
                        entry.description.as_str()
                    } else {
                        entry.label.as_str()
                    };
                    if !desc.trim().is_empty() {
                        spans.push(Span::styled(
                            format!("  {}", clean(desc)),
                            Style::default().fg(palette.text_secondary).bg(row_bg),
                        ));
                    }
                    if let Some(scope) = entry.skill_scope {
                        spans.push(Span::styled(
                            format!("  [{}]", scope_label(scope)),
                            Style::default().fg(palette.text_muted).bg(row_bg),
                        ));
                    }
                    let attn: Vec<String> = entry
                        .connector_statuses
                        .iter()
                        .filter(|c| !c.ready || c.expired)
                        .map(|c| {
                            if c.expired {
                                format!("{} expired", clean(&c.name))
                            } else {
                                format!("{} missing", clean(&c.name))
                            }
                        })
                        .collect();
                    if !attn.is_empty() {
                        spans.push(Span::styled(
                            format!("  ! {}", attn.join(", ")),
                            Style::default().fg(palette.light).bg(row_bg),
                        ));
                    }
                    lines.push(Line::from(spans));
                }
            }
        }
    }

    let max_h = bounds.height.saturating_sub(3).clamp(4, 14);
    let desired_h = u16::try_from(lines.len() + 2).unwrap_or(max_h).min(max_h);
    let width = bounds.width.min(96).max(20.min(bounds.width));
    let y = bounds
        .y
        .saturating_add(bounds.height.saturating_sub(desired_h.saturating_add(3)));
    let popup = Rect::new(bounds.x, y, width, desired_h);
    if popup.width < 4 || popup.height < 3 {
        return;
    }

    let inner_h = usize::from(popup.height.saturating_sub(2));
    let selected_line = match &menu {
        ActiveMenu::SubPicker { .. } => active,
        ActiveMenu::Commands { groups, .. } => {
            let mut row = 0usize;
            for g in groups {
                row += 1;
                if active >= g.start && active < g.start + g.entries.len() {
                    row += active - g.start;
                    break;
                }
                row += g.entries.len();
            }
            row
        }
    };
    let scroll = if inner_h > 0 && selected_line >= inner_h {
        u16::try_from(selected_line + 1 - inner_h).unwrap_or(u16::MAX)
    } else {
        0
    };

    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(title)
        .style(Style::default().bg(palette.raised_bg).fg(palette.text))
        .border_style(Style::default().fg(palette.line).bg(palette.raised_bg));
    let widget = Paragraph::new(lines)
        .block(block)
        .scroll((scroll, 0))
        .wrap(Wrap { trim: false });
    frame.render_widget(widget, popup);
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::harness::{HarnessModels, ModelOption, ModelSource};
    use zerohead_core::{SkillConnectorStatus, SlashExecutionMode};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    fn entry(
        name: &str,
        qualified: &str,
        requires_qualification: bool,
        kind: SlashKind,
        picker: Option<&str>,
        runs_without_args: bool,
    ) -> SlashEntry {
        SlashEntry {
            name: name.into(),
            qualified_name: qualified.into(),
            requires_qualification,
            kind,
            execution_mode: match kind {
                SlashKind::Skill => SlashExecutionMode::SkillExpansion,
                SlashKind::HarnessCommand => SlashExecutionMode::NativePassthrough,
                _ => SlashExecutionMode::ControlPlane,
            },
            label: name.into(),
            description: format!("Desc for {name}"),
            argument_hint: None,
            picker: picker.map(str::to_owned),
            skill_scope: (kind == SlashKind::Skill).then_some(SkillScope::Personal),
            skill_path: (kind == SlashKind::Skill).then(|| format!("skills/{name}.md")),
            team_id: None,
            connector_statuses: Vec::new(),
            harness: (kind == SlashKind::HarnessCommand).then_some(AdapterKind::ClaudeCode),
            runs_without_args,
        }
    }

    fn sample_harness(harness: AdapterKind, label: &str) -> HarnessInfo {
        HarnessInfo {
            harness,
            label: label.into(),
            program: enum_str(&harness),
            state: HarnessState::Connected,
            path: None,
            version: None,
            connected_at: None,
            settings_file: None,
            check: None,
            missing: false,
            install: zerohead_core::harness::HarnessInstall {
                supported: false,
                command: String::new(),
                vendor_url: String::new(),
                run: None,
            },
        }
    }

    fn sample_catalogs() -> ModelCatalogs {
        let mut catalogs = ModelCatalogs::default();
        catalogs.harnesses.insert(
            AdapterKind::Pi,
            HarnessModels {
                harness: AdapterKind::Pi,
                source: ModelSource::Discovered,
                fetched_at: Some(0),
                account_note: None,
                problem: None,
                models: vec![ModelOption {
                    id: "fast".into(),
                    label: "Fast".into(),
                    resolved_id: None,
                    description: None,
                    context_window: None,
                    is_default: true,
                    default_effort: Some(EffortLevel::Low),
                    effort_levels: vec![EffortLevel::Low, EffortLevel::High],
                    effort_model_ids: Default::default(),
                    secondary: false,
                    subscription_note: None,
                    source: ModelSource::Discovered,
                }],
            },
        );
        catalogs.openrouter = Some(zerohead_core::harness::OpenRouterModelsResult {
            source: ModelSource::Discovered,
            fetched_at: Some(0),
            problem: None,
            models: vec![ModelOption {
                id: "provider/remote".into(),
                label: "Remote".into(),
                resolved_id: None,
                description: None,
                context_window: None,
                is_default: false,
                default_effort: Some(EffortLevel::Medium),
                effort_levels: vec![EffortLevel::Medium],
                effort_model_ids: Default::default(),
                secondary: false,
                subscription_note: None,
                source: ModelSource::Discovered,
            }],
        });
        catalogs
    }

    #[test]
    fn api_55_is_completion_only_and_never_emits_execute_now() {
        let catalogs = sample_catalogs();
        let harnesses = vec![sample_harness(AdapterKind::Pi, "Pi")];
        let ctx = PickerContext {
            adapter: Some(AdapterKind::Pi),
            active_model: Some("fast"),
            model_catalogs: &catalogs,
            harnesses: &harnesses,
            companies: &[],
        };
        let mut slash = SlashState {
            entries: vec![entry(
                "cost",
                "cost",
                false,
                SlashKind::SessionCommand,
                None,
                true,
            )],
            ..Default::default()
        };

        // API 55: exact `/cost` + Enter completes instead of ExecuteNow.
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Enter), "/cost", &ctx, SLASH_COMMANDS_API_LEVEL),
            SlashKeyResult::UpdateBuffer("/cost ".into())
        );

        // API 56: exact `/cost` + Enter executes immediately.
        slash.on_buffer_edited();
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Enter), "/cost", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::ExecuteNow("/cost".into())
        );
    }

    #[test]
    fn fuzzy_autocomplete_never_executes_unnavigated_incomplete_tokens_or_single_component_paths() {
        let catalogs = sample_catalogs();
        let harnesses = vec![sample_harness(AdapterKind::Pi, "Pi")];
        let ctx = PickerContext {
            adapter: Some(AdapterKind::Pi),
            active_model: Some("fast"),
            model_catalogs: &catalogs,
            harnesses: &harnesses,
            companies: &[],
        };
        let mut cleanup = entry(
            "clean",
            "personal:clean",
            false,
            SlashKind::Skill,
            None,
            true,
        );
        cleanup.description = "Clear /tmp build files".into();
        let mut slash = SlashState {
            entries: vec![
                entry("stop", "stop", false, SlashKind::SessionCommand, None, true),
                cleanup,
            ],
            ..Default::default()
        };

        // 1. `/sto` + Enter (without navigating) -> PassThrough (literal preserved, not `/stop`).
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Enter), "/sto", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::PassThrough
        );

        // 2. `/sto` + Tab -> completes `/stop `.
        slash.on_buffer_edited();
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Tab), "/sto", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::UpdateBuffer("/stop ".into())
        );

        // 3. `/sto` + Down + Enter -> explicit navigation selects and executes `/stop`.
        slash.on_buffer_edited();
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Down), "/sto", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::Consumed
        );
        assert!(slash.user_selected);
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Enter), "/sto", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::ExecuteNow("/stop".into())
        );

        // 4. Single-component literal path `/tmp` matching a description + Enter -> PassThrough.
        slash.on_buffer_edited();
        assert!(slash.is_menu_open("/tmp", &ctx, SLASH_DISPATCH_API_LEVEL));
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Enter), "/tmp", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::PassThrough
        );
    }

    #[test]
    fn failed_catalog_load_clears_cache_key_so_subsequent_open_retries() {
        let mut slash = SlashState::default();
        let key = CatalogKey {
            surface: SlashSurface::Chat,
            company_id: None,
            agent_id: None,
            chat_id: None,
            adapter: Some(AdapterKind::ClaudeCode),
        };
        assert!(
            slash
                .ensure_catalog(key.clone(), SLASH_COMMANDS_API_LEVEL)
                .is_some()
        );
        assert!(
            slash
                .ensure_catalog(key.clone(), SLASH_COMMANDS_API_LEVEL)
                .is_none()
        );

        slash.apply_catalog(&key, Err("temporary failure".into()));
        assert!(!slash.loading);
        assert!(slash.catalog_key.is_none());

        // Subsequent open retries!
        assert!(
            slash
                .ensure_catalog(key, SLASH_COMMANDS_API_LEVEL)
                .is_some()
        );
    }

    #[test]
    fn groups_filters_navigates_completes_qualified_and_preserves_literal_paths() {
        let catalogs = sample_catalogs();
        let harnesses = vec![sample_harness(AdapterKind::Pi, "Pi")];
        let companies = vec![Company {
            id: CompanyId::from("c1"),
            name: "Acme".into(),
            created_at: 0,
            updated_at: 0,
        }];
        let ctx = PickerContext {
            adapter: Some(AdapterKind::Pi),
            active_model: Some("fast"),
            model_catalogs: &catalogs,
            harnesses: &harnesses,
            companies: &companies,
        };
        let mut slash = SlashState {
            entries: vec![
                entry(
                    "report",
                    "personal:report",
                    false,
                    SlashKind::Skill,
                    None,
                    true,
                ),
                entry("read", "company:read", true, SlashKind::Skill, None, false),
                entry(
                    "model",
                    "model",
                    false,
                    SlashKind::ModelCommand,
                    Some("model"),
                    true,
                ),
                entry("cost", "cost", false, SlashKind::SessionCommand, None, true),
                entry(
                    "review",
                    "claude:review",
                    false,
                    SlashKind::HarnessCommand,
                    None,
                    true,
                ),
            ],
            ..Default::default()
        };

        let groups = filter_commands(&slash.entries, "");
        assert_eq!(
            groups.iter().map(|g| g.label.as_str()).collect::<Vec<_>>(),
            vec!["Skills", "Model & session", "claude code commands"]
        );

        assert_eq!(
            slash.on_composer_key(key(KeyCode::Up), "/", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::Consumed
        );
        assert_eq!(slash.selection, Some(4));
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Down), "/", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::Consumed
        );
        assert_eq!(slash.selection, Some(0));
        assert_eq!(
            slash.on_composer_key(ctrl('n'), "/", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::Consumed
        );
        assert_eq!(slash.selection, Some(1));
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Tab), "/", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::UpdateBuffer("/company:read ".into())
        );

        slash.on_buffer_edited();
        slash.selection = Some(1);
        assert_eq!(
            slash.on_composer_key(ctrl('p'), "/", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::Consumed
        );
        assert_eq!(slash.selection, Some(0));
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Enter), "/", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::ExecuteNow("/report".into())
        );

        // Esc dismisses overlay and leaves raw text untouched.
        slash.on_buffer_edited();
        assert_eq!(
            slash.on_composer_key(key(KeyCode::Esc), "/r", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::Consumed
        );
        assert!(!slash.is_menu_open("/r", &ctx, SLASH_DISPATCH_API_LEVEL));

        // Literal file path never triggers overlay or slash.execute.
        slash.on_buffer_edited();
        assert!(!slash.is_menu_open("/usr/local/bin/foo", &ctx, SLASH_DISPATCH_API_LEVEL));
        assert!(!should_execute_slash(
            "/usr/local/bin/foo",
            SLASH_DISPATCH_API_LEVEL
        ));
        assert!(should_execute_slash("/cost", SLASH_DISPATCH_API_LEVEL));
        assert!(!should_execute_slash("/cost", SLASH_COMMANDS_API_LEVEL));
        assert!(is_compact_command("/compact"));
        assert!(is_compact_command("/compress focus on tests"));
        assert!(!is_compact_command("/company Acme"));
    }

    #[test]
    fn sub_pickers_populate_from_cached_catalogs_and_openrouter_effort() {
        let catalogs = sample_catalogs();
        let harnesses = vec![sample_harness(AdapterKind::Pi, "Pi")];
        let companies = vec![Company {
            id: CompanyId::from("c1"),
            name: "Acme".into(),
            created_at: 0,
            updated_at: 0,
        }];
        let ctx = PickerContext {
            adapter: Some(AdapterKind::Pi),
            active_model: Some("openrouter/provider/remote"),
            model_catalogs: &catalogs,
            harnesses: &harnesses,
            companies: &companies,
        };
        let mut slash = SlashState {
            entries: vec![
                entry(
                    "model",
                    "model",
                    false,
                    SlashKind::ModelCommand,
                    Some("model"),
                    true,
                ),
                entry(
                    "effort",
                    "effort",
                    false,
                    SlashKind::ModelCommand,
                    Some("effort"),
                    true,
                ),
                entry(
                    "harness",
                    "harness",
                    false,
                    SlashKind::ModelCommand,
                    Some("harness"),
                    true,
                ),
                entry(
                    "company",
                    "company",
                    false,
                    SlashKind::SessionCommand,
                    Some("company"),
                    true,
                ),
            ],
            ..Default::default()
        };

        assert_eq!(
            slash.on_composer_key(key(KeyCode::Tab), "/model", &ctx, SLASH_DISPATCH_API_LEVEL),
            SlashKeyResult::UpdateBuffer("/model ".into())
        );
        // Tab completes filtered OpenRouter model even without Down; Down + Enter also picks.
        assert_eq!(
            slash.on_composer_key(
                key(KeyCode::Tab),
                "/model rem",
                &ctx,
                SLASH_DISPATCH_API_LEVEL
            ),
            SlashKeyResult::UpdateBuffer("/model provider/remote".into())
        );

        slash.on_buffer_edited();
        assert_eq!(
            slash.on_composer_key(
                key(KeyCode::Tab),
                "/effort ",
                &ctx,
                SLASH_DISPATCH_API_LEVEL
            ),
            SlashKeyResult::UpdateBuffer("/effort medium".into())
        );

        slash.on_buffer_edited();
        assert_eq!(
            slash.on_composer_key(
                key(KeyCode::Tab),
                "/harness ",
                &ctx,
                SLASH_DISPATCH_API_LEVEL
            ),
            SlashKeyResult::UpdateBuffer("/harness pi".into())
        );

        slash.on_buffer_edited();
        assert_eq!(
            slash.on_composer_key(
                key(KeyCode::Tab),
                "/company ac",
                &ctx,
                SLASH_DISPATCH_API_LEVEL
            ),
            SlashKeyResult::UpdateBuffer("/company Acme".into())
        );
        slash.on_buffer_edited();
        assert_eq!(
            slash.on_composer_key(
                key(KeyCode::Tab),
                "/company ind",
                &ctx,
                SLASH_DISPATCH_API_LEVEL
            ),
            SlashKeyResult::UpdateBuffer("/company off".into())
        );
    }

    #[test]
    fn formats_compact_invocation_badge_without_raw_markdown() {
        let inv = SlashInvocation {
            kind: SlashKind::Skill,
            execution_mode: SlashExecutionMode::SkillExpansion,
            command: "/personal:review".into(),
            label: "Review".into(),
            surface: Some(SlashSurface::Chat),
            args: Some("src/main.rs".into()),
            skill_path: Some("skills/review.md".into()),
            skill_scope: Some(SkillScope::Personal),
            scope_agent_id: None,
            harness: None,
        };
        let (badge, args) = format_invocation_user_text(&inv);
        assert_eq!(badge, "[/personal:review · personal]");
        assert_eq!(args.as_deref(), Some("src/main.rs"));

        let mut e = entry("send", "company:send", false, SlashKind::Skill, None, true);
        e.connector_statuses.push(SkillConnectorStatus {
            name: "gmail".into(),
            ready: false,
            expired: true,
        });
        assert_eq!(command_name(&e), "send");
    }
}
