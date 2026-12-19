//! Rendering and keybar for the dedicated Skills screen (`Screen::Skills`).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use zerohead_core::{HarnessState, SkillScope, SkillSummary, Team};

use crate::memory_ui::{
    bold, clean, fit, muted_line, muted_style, paint, secondary_style, text_line, text_style,
};
use crate::skills::{
    EditorField, FolderForm, FolderFormFocus, PERSONAL_SKILLS_API_LEVEL, SkillEditor, SkillsState,
    SkillsTab, SkillsView, StorageTarget, effective_alias, redact_remote_history_message,
};
use crate::state::AppState;
use crate::theme::Palette;

/// Computes the total wrapped visual row count for `lines` inside `width`.
fn wrapped_rows(lines: &[Line<'_>], width: u16) -> usize {
    let w = usize::from(width.max(1));
    lines.iter().map(|l| 1.max(l.width().div_ceil(w))).sum()
}

/// Computes the visual row index where logical line `logical_idx` starts.
fn visual_row_of(lines: &[Line<'_>], logical_idx: usize, width: u16) -> usize {
    let w = usize::from(width.max(1));
    lines
        .iter()
        .take(logical_idx)
        .map(|l| 1.max(l.width().div_ceil(w)))
        .sum()
}

/// Computes a clamped scroll offset that keeps `focus_row..=focus_end` inside the viewport
/// (`0..=max_scroll`) without scrolling the first item off-screen or scrolling into blank space.
pub fn scroll_to_keep_visible(
    current: usize,
    focus_row: usize,
    focus_end: usize,
    total_rows: usize,
    viewport_height: u16,
) -> (usize, usize) {
    let h = usize::from(viewport_height.max(1));
    let max_scroll = total_rows.saturating_sub(h);
    let mut scroll = current.min(max_scroll);
    if focus_row < scroll {
        scroll = focus_row;
    } else if focus_end >= scroll + h {
        scroll = focus_end + 1 - h;
    }
    (scroll.min(max_scroll), max_scroll)
}

pub fn keybar(app: &AppState) -> String {
    if app.skills.confirm.is_some() {
        return "←→ Choose  Enter Confirm  Esc Cancel".into();
    }
    match &app.skills.view {
        SkillsView::Editor(_) => {
            "Tab Next field  Shift-Tab Prev  Space Toggle  Ctrl-S Save  Esc Cancel".into()
        }
        SkillsView::ImportLink(_) => {
            "Tab Field  Space Toggle  Ctrl-F Scan  Ctrl-E Import  Ctrl-L Link  Esc Cancel".into()
        }
        SkillsView::Detail { .. } => {
            let read_only = app.skills.detail.as_ref().is_some_and(|d| {
                d.summary.read_only
                    || matches!(
                        d.summary.scope,
                        SkillScope::External | SkillScope::PersonalExternal
                    )
            });
            if read_only {
                let mut parts = vec!["j/k Scroll"];
                if app.api_level >= PERSONAL_SKILLS_API_LEVEL {
                    parts.push("p Copy to Personal");
                }
                if app.active_company_id.is_some() {
                    parts.push("c Copy to Company");
                }
                parts.push("Esc Back");
                parts.join("  ")
            } else {
                "j/k Scroll  e Edit  d Delete  [/] History  u Undo  Esc Back".into()
            }
        }
        SkillsView::List => {
            if app.skills.search_editing {
                return "Type filter  Enter Apply  Esc Clear".into();
            }
            let remote = app.computers.is_remote();
            match app.skills.tab {
                SkillsTab::Commands => {
                    if remote {
                        "Tab Switch tab  j/k Scroll  / Filter  r Reload".into()
                    } else {
                        "Tab Switch tab  j/k Scroll  / Filter  R Refresh (0 tokens)  r Reload"
                            .into()
                    }
                }
                SkillsTab::Linked => {
                    if remote {
                        "Tab Switch tab  j/k Move  Enter Open  / Filter  r Reload".into()
                    } else {
                        "Tab Switch tab  j/k Move  Enter Open  i Import/Link  y Sync  x Remove  / Filter".into()
                    }
                }
                _ => {
                    if remote {
                        "Tab Switch tab  j/k Move  Enter Open  n New  / Filter  r Reload".into()
                    } else {
                        "Tab Switch tab  j/k Move  Enter Open  n New  i Import/Link  / Filter  r Reload"
                            .into()
                    }
                }
            }
        }
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, _now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let has_company = app.active_company_id.is_some();
    if !SkillsState::is_supported(app.api_level, has_company) {
        let lines = vec![
            bold("Skills", palette),
            Line::default(),
            muted_line(
                "Update zerohead on this computer to manage dedicated personal and company skills.",
                palette,
            ),
        ];
        app.skills.last_max_scroll.set(0);
        paint(frame, area, lines, 0, palette);
        return;
    }

    match &app.skills.view {
        SkillsView::List => render_list(frame, area, app, palette),
        SkillsView::Detail {
            scroll,
            history_index,
            ..
        } => render_detail(frame, area, app, *scroll, *history_index, palette),
        SkillsView::Editor(ed) => render_editor(frame, area, app, ed, palette),
        SkillsView::ImportLink(form) => render_folder_form(frame, area, app, form, palette),
    }

    if let Some(confirm) = &app.skills.confirm {
        crate::confirm::render(frame, confirm, palette);
    }
}

fn scope_badge(skill: &SkillSummary, teams: &[Team]) -> String {
    match skill.scope {
        SkillScope::Personal => "Personal".into(),
        SkillScope::PersonalExternal => {
            format!(
                "Linked · {}",
                clean(skill.source_name.as_deref().unwrap_or("personal"))
            )
        }
        SkillScope::External => {
            format!(
                "Linked · {}",
                clean(skill.source_name.as_deref().unwrap_or("external"))
            )
        }
        SkillScope::Company => "Company".into(),
        SkillScope::Agent => "Own".into(),
        SkillScope::Team => skill
            .team_id
            .as_ref()
            .and_then(|id| teams.iter().find(|t| &t.id == id))
            .map(|t| clean(&t.name))
            .unwrap_or_else(|| "Team".into()),
    }
}

fn render_tabs(app: &AppState, palette: &Palette) -> Line<'static> {
    let tabs = app
        .skills
        .visible_tabs(app.api_level, app.active_company_id.is_some());
    let mut spans = Vec::new();
    for (idx, tab) in tabs.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled("  ", muted_style(palette)));
        }
        let active = *tab == app.skills.tab;
        let style = if active {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            secondary_style(palette)
        };
        spans.push(Span::styled(tab.label().to_owned(), style));
    }
    Line::from(spans)
}

fn render_list(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let width = usize::from(area.width.saturating_sub(2));
    let remote = app.computers.is_remote();
    lines.push(bold("Skills", palette));
    lines.push(muted_line(
        "Reusable instructions you can run with a `/` slash command.",
        palette,
    ));
    lines.push(Line::default());
    lines.push(render_tabs(app, palette));

    if app.skills.search_editing || !app.skills.search.is_empty() {
        let cursor = if app.skills.search_editing { "▌" } else { "" };
        lines.push(Line::from(vec![
            Span::styled("Filter: ", muted_style(palette)),
            Span::styled(
                format!("{}{cursor}", clean(&app.skills.search)),
                text_style(palette),
            ),
        ]));
    }

    if let Some(err) = &app.skills.error {
        lines.push(Line::from(Span::styled(
            format!("▲ {}", clean(err)),
            Style::default().fg(palette.light),
        )));
    }
    if let Some(note) = &app.skills.notice {
        lines.push(muted_line(clean(note), palette));
    }
    lines.push(Line::default());

    if app.skills.tab == SkillsTab::Commands {
        render_commands_tab(&mut lines, app, palette);
        let total = wrapped_rows(&lines, area.width);
        let max_scroll = total.saturating_sub(usize::from(area.height.max(1)));
        app.skills.last_max_scroll.set(max_scroll);
        let scroll = app.skills.commands_scroll.min(max_scroll);
        paint(
            frame,
            area,
            lines,
            u16::try_from(scroll).unwrap_or(u16::MAX),
            palette,
        );
        return;
    }

    let mut focus_line_start: Option<usize> = None;
    let mut focus_line_end: Option<usize> = None;

    if app.skills.tab == SkillsTab::Linked {
        let sources = app.skills.all_linked_sources();
        if remote {
            lines.push(muted_line(
                "Linked folder management (scan, import, link, sync, remove) is local-only on that computer.",
                palette,
            ));
            lines.push(Line::default());
        }
        lines.push(Line::from(Span::styled(
            format!("Linked folders ({})", sources.len()),
            text_style(palette).add_modifier(Modifier::BOLD),
        )));
        if sources.is_empty() {
            lines.push(muted_line(
                if remote {
                    "No linked folders."
                } else {
                    "No linked folders yet. Press `i` to import or link a local folder."
                },
                palette,
            ));
        } else {
            let sel_src = app.skills.source_selected.min(sources.len() - 1);
            for (idx, (target, src)) in sources.iter().enumerate() {
                let start_idx = lines.len();
                let marker = if idx == sel_src { "▸ " } else { "  " };
                let kind = match target {
                    StorageTarget::Personal => "Personal",
                    StorageTarget::Company => "Company",
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{marker}{}", clean(&src.name)),
                        text_style(palette).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!(
                            "  [{kind}] · {} skill{}",
                            src.skill_count,
                            if src.skill_count == 1 { "" } else { "s" }
                        ),
                        muted_style(palette),
                    ),
                ]));
                // Never expose host filesystem paths or raw scan/sync errors on remote sessions.
                if remote {
                    lines.push(muted_line("    Linked folder on remote host", palette));
                    if src.last_error.is_some() {
                        lines.push(Line::from(Span::styled(
                            "    ! Sync error (inspect locally)",
                            Style::default().fg(palette.light),
                        )));
                    }
                } else {
                    lines.push(muted_line(format!("    {}", clean(&src.path)), palette));
                    if let Some(err) = &src.last_error {
                        lines.push(Line::from(Span::styled(
                            format!("    ! {}", clean(err)),
                            Style::default().fg(palette.light),
                        )));
                    }
                }
                if idx == sel_src {
                    focus_line_start = Some(start_idx);
                    focus_line_end = Some(lines.len().saturating_sub(1));
                }
            }
        }
        lines.push(Line::default());
    }

    let filtered = app.skills.filtered_skills(&app.company_data.teams);
    if filtered.is_empty() {
        let empty_msg = if app.skills.loading {
            "Loading skills…"
        } else if !app.skills.search.is_empty() {
            "No skills match this filter."
        } else {
            "No skills here yet. Press `n` to create one."
        };
        lines.push(muted_line(empty_msg, palette));
        let total = wrapped_rows(&lines, area.width);
        let (scroll, max_scroll) = if let (Some(fs), Some(fe)) = (focus_line_start, focus_line_end)
        {
            let v_start = visual_row_of(&lines, fs, area.width);
            let v_end = visual_row_of(&lines, fe + 1, area.width).saturating_sub(1);
            scroll_to_keep_visible(
                app.skills.list_scroll.get(),
                v_start,
                v_end,
                total,
                area.height,
            )
        } else {
            (0, total.saturating_sub(usize::from(area.height.max(1))))
        };
        app.skills.list_scroll.set(scroll);
        app.skills.last_max_scroll.set(max_scroll);
        paint(
            frame,
            area,
            lines,
            u16::try_from(scroll).unwrap_or(u16::MAX),
            palette,
        );
        return;
    }

    let selected = app.skills.selected.min(filtered.len() - 1);
    for (idx, (skill, qualified)) in filtered.iter().enumerate() {
        let is_selected = idx == selected;
        let row_start = lines.len();
        let marker = if is_selected { "▸ " } else { "  " };
        let row_bg = if is_selected && !palette.is_plain {
            palette.current_bg
        } else {
            palette.page_bg
        };
        let alias = format!("/{}", clean(effective_alias(skill)));
        let mut row1 = vec![Span::styled(
            format!("{marker}{alias}"),
            if is_selected {
                Style::default()
                    .fg(palette.text)
                    .bg(row_bg)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(palette.text).bg(row_bg)
            },
        )];
        if let Some(q) = qualified {
            row1.push(Span::styled(
                format!(" (/{})", clean(q)),
                Style::default().fg(palette.text_muted).bg(row_bg),
            ));
        }
        if let Some(hint) = skill
            .argument_hint
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            row1.push(Span::styled(
                format!(" {}", clean(hint)),
                Style::default().fg(palette.text_muted).bg(row_bg),
            ));
        }
        row1.push(Span::styled(
            format!("  {}", clean(&skill.name)),
            Style::default()
                .fg(palette.text)
                .bg(row_bg)
                .add_modifier(if is_selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ));
        row1.push(Span::styled(
            format!("  [{}]", scope_badge(skill, &app.company_data.teams)),
            Style::default().fg(palette.text_secondary).bg(row_bg),
        ));
        if skill.frontmatter_error.is_some() {
            row1.push(Span::styled(
                "  ! frontmatter",
                Style::default().fg(palette.light).bg(row_bg),
            ));
        }
        for c in &skill.connector_statuses {
            if c.ready && !c.expired {
                row1.push(Span::styled(
                    format!("  [{}]", clean(&c.name)),
                    Style::default().fg(palette.text_muted).bg(row_bg),
                ));
            } else {
                // Attention/amber styling ONLY when a required connector is missing or expired.
                let suffix = if c.expired { " expired" } else { " missing" };
                row1.push(Span::styled(
                    format!("  [! {}{suffix}]", clean(&c.name)),
                    Style::default().fg(palette.light).bg(row_bg),
                ));
            }
        }
        lines.push(Line::from(row1));

        let summary = if !skill.when_to_use.trim().is_empty() {
            skill.when_to_use.as_str()
        } else {
            skill.description.as_str()
        };
        if !summary.trim().is_empty() {
            lines.push(muted_line(
                format!("    {}", fit(&clean(summary), width.saturating_sub(4))),
                palette,
            ));
        }
        if is_selected {
            focus_line_start = Some(row_start);
            focus_line_end = Some(lines.len().saturating_sub(1));
        }
    }

    let total = wrapped_rows(&lines, area.width);
    let (scroll, max_scroll) = if selected == 0 && app.skills.tab != SkillsTab::Linked {
        // Keep the header and first skill visible at scroll 0.
        (0, total.saturating_sub(usize::from(area.height.max(1))))
    } else if let (Some(fs), Some(fe)) = (focus_line_start, focus_line_end) {
        let v_start = visual_row_of(&lines, fs, area.width);
        let v_end = visual_row_of(&lines, fe + 1, area.width).saturating_sub(1);
        scroll_to_keep_visible(
            app.skills.list_scroll.get(),
            v_start,
            v_end,
            total,
            area.height,
        )
    } else {
        (0, total.saturating_sub(usize::from(area.height.max(1))))
    };
    app.skills.list_scroll.set(scroll);
    app.skills.last_max_scroll.set(max_scroll);
    paint(
        frame,
        area,
        lines,
        u16::try_from(scroll).unwrap_or(u16::MAX),
        palette,
    );
}

fn render_commands_tab(lines: &mut Vec<Line<'static>>, app: &AppState, palette: &Palette) {
    let remote = app.computers.is_remote();
    lines.push(muted_line(
        if remote {
            "Zero-token command catalog on that computer. Manual refresh is local-only."
        } else {
            "Zero-token command catalog on this computer. Press `R` to refresh (uses 0 tokens)."
        },
        palette,
    ));
    lines.push(Line::default());

    let needle = app.skills.search.trim().to_ascii_lowercase();

    let controls: Vec<_> = app
        .skills
        .control_commands
        .iter()
        .filter(|e| {
            needle.is_empty()
                || format!("/{} {}", e.name, e.description)
                    .to_ascii_lowercase()
                    .contains(&needle)
        })
        .collect();
    if !controls.is_empty() {
        lines.push(bold("Model & session (zerohead)", palette));
        for entry in controls {
            lines.push(Line::from(vec![
                Span::styled(format!("  /{}", clean(&entry.name)), text_style(palette)),
                Span::styled(
                    format!("  {}", clean(&entry.description)),
                    secondary_style(palette),
                ),
            ]));
        }
        lines.push(Line::default());
    }

    let connected_harnesses = app.harnesses.as_deref().unwrap_or(&[]);
    for catalog in &app.skills.harness_commands {
        let label = connected_harnesses
            .iter()
            .find(|h| h.harness == catalog.harness)
            .map(|h| h.label.clone())
            .unwrap_or_else(|| zerohead_core::enum_str(&catalog.harness).replace('_', " "));
        let is_connected = connected_harnesses.is_empty()
            || connected_harnesses
                .iter()
                .any(|h| h.harness == catalog.harness && h.state == HarnessState::Connected);
        if !is_connected {
            continue;
        }
        let matching: Vec<_> = catalog
            .commands
            .iter()
            .filter(|c| {
                needle.is_empty()
                    || format!("/{} {}", c.name, c.description)
                        .to_ascii_lowercase()
                        .contains(&needle)
            })
            .collect();
        if matching.is_empty() {
            continue;
        }
        lines.push(bold(&format!("{label} commands"), palette));
        for cmd in matching {
            lines.push(Line::from(vec![
                Span::styled(format!("  /{}", clean(&cmd.name)), text_style(palette)),
                Span::styled(
                    format!("  {}", clean(&cmd.description)),
                    secondary_style(palette),
                ),
            ]));
        }
        lines.push(Line::default());
    }
}

fn render_detail(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    scroll: usize,
    history_index: usize,
    palette: &Palette,
) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let remote = app.computers.is_remote();
    if app.skills.detail_loading || app.skills.detail.is_none() {
        lines.push(bold("Skill", palette));
        lines.push(Line::default());
        lines.push(muted_line(
            if app.skills.detail_loading {
                "Loading skill…"
            } else {
                "Skill not loaded."
            },
            palette,
        ));
        app.skills.last_max_scroll.set(0);
        paint(frame, area, lines, 0, palette);
        return;
    }
    let detail = app.skills.detail.as_ref().unwrap();
    let s = &detail.summary;
    lines.push(bold(&clean(&s.name), palette));
    lines.push(Line::from(vec![
        Span::styled(
            format!("/{}", clean(effective_alias(s))),
            text_style(palette).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "  [{}]  {}",
                scope_badge(s, &app.company_data.teams),
                clean(&s.path)
            ),
            muted_style(palette),
        ),
    ]));
    if s.read_only || matches!(s.scope, SkillScope::External | SkillScope::PersonalExternal) {
        lines.push(muted_line(
            "Read-only linked skill. Press `p` to Copy to Personal or `c` to Copy to Company.",
            palette,
        ));
    }
    if let Some(err) = &s.frontmatter_error {
        lines.push(Line::from(Span::styled(
            format!("▲ Frontmatter issue: {}", clean(err)),
            Style::default().fg(palette.light),
        )));
    }
    if let Some(err) = &app.skills.error {
        lines.push(Line::from(Span::styled(
            format!("▲ {}", clean(err)),
            Style::default().fg(palette.light),
        )));
    }
    if let Some(note) = &app.skills.notice {
        lines.push(muted_line(clean(note), palette));
    }
    lines.push(Line::default());

    if let Some(hint) = &detail.frontmatter.argument_hint {
        lines.push(text_line(
            format!("Argument hint: {}", clean(hint)),
            palette,
        ));
    }
    lines.push(muted_line(
        format!(
            "Show in / menu: {} · Surfaces: {}",
            if detail.frontmatter.user_invocable {
                "Yes"
            } else {
                "No"
            },
            if detail.frontmatter.surfaces.is_empty() {
                "all".into()
            } else {
                detail.frontmatter.surfaces.join(", ")
            }
        ),
        palette,
    ));
    if !s.when_to_use.is_empty() {
        lines.push(text_line(
            format!("When to use: {}", clean(&s.when_to_use)),
            palette,
        ));
    }
    if !s.description.is_empty() {
        lines.push(text_line(
            format!("Description: {}", clean(&s.description)),
            palette,
        ));
    }
    if !s.connector_statuses.is_empty() {
        let mut cspans = vec![Span::styled("Connectors: ", muted_style(palette))];
        for (i, c) in s.connector_statuses.iter().enumerate() {
            if i > 0 {
                cspans.push(Span::styled(", ", muted_style(palette)));
            }
            let style = if c.ready && !c.expired {
                secondary_style(palette)
            } else {
                Style::default().fg(palette.light)
            };
            let suffix = if c.expired {
                " (expired)"
            } else if !c.ready {
                " (missing)"
            } else {
                ""
            };
            cspans.push(Span::styled(format!("{}{suffix}", clean(&c.name)), style));
        }
        lines.push(Line::from(cspans));
    }

    lines.push(Line::default());
    lines.push(bold("Instructions", palette));
    for row in detail.body.lines() {
        lines.push(text_line(clean(row), palette));
    }

    if !detail.recent_changes.is_empty() {
        lines.push(Line::default());
        lines.push(bold("History (use [ / ] and u to undo)", palette));
        let sel = history_index.min(detail.recent_changes.len() - 1);
        for (idx, ch) in detail.recent_changes.iter().enumerate() {
            let marker = if idx == sel { "▸ " } else { "  " };
            let msg = if remote {
                redact_remote_history_message(&ch.message)
            } else {
                ch.message.clone()
            };
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{marker}{}", clean(&msg)),
                    if idx == sel {
                        text_style(palette).add_modifier(Modifier::BOLD)
                    } else {
                        secondary_style(palette)
                    },
                ),
                Span::styled(
                    format!("  ({})", clean(&ch.author_name)),
                    muted_style(palette),
                ),
            ]));
        }
    }

    let total = wrapped_rows(&lines, area.width);
    let max_scroll = total.saturating_sub(usize::from(area.height.max(1)));
    app.skills.last_max_scroll.set(max_scroll);
    let clamped = scroll.min(max_scroll);
    paint(
        frame,
        area,
        lines,
        u16::try_from(clamped).unwrap_or(u16::MAX),
        palette,
    );
}

fn render_editor(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    ed: &SkillEditor,
    palette: &Palette,
) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    let title = if ed.creating {
        "New skill"
    } else {
        "Edit skill"
    };
    lines.push(bold(title, palette));
    if let Some(err) = &ed.error {
        lines.push(Line::from(Span::styled(
            format!("▲ {}", clean(err)),
            Style::default().fg(palette.light),
        )));
    }
    lines.push(Line::default());

    let mut focus_start = 0usize;
    let mut focus_end = 0usize;

    fn push_editor_field(
        lines: &mut Vec<Line<'static>>,
        focus_start: &mut usize,
        focus_end: &mut usize,
        palette: &Palette,
        label: &str,
        value: String,
        focused: bool,
    ) {
        let idx = lines.len();
        let prefix = if focused { "▸ " } else { "  " };
        let cursor = if focused { "▌" } else { "" };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{prefix}{label}: "),
                if focused {
                    text_style(palette).add_modifier(Modifier::BOLD)
                } else {
                    muted_style(palette)
                },
            ),
            Span::styled(format!("{value}{cursor}"), text_style(palette)),
        ]));
        if focused {
            *focus_start = idx;
            *focus_end = idx;
        }
    }

    if ed.creating {
        let scope_label = match ed.target {
            StorageTarget::Personal => "Personal".to_owned(),
            StorageTarget::Company => match &ed.team_id {
                Some(tid) => app
                    .company_data
                    .teams
                    .iter()
                    .find(|t| &t.id == tid)
                    .map(|t| format!("Team: {}", clean(&t.name)))
                    .unwrap_or_else(|| "Team".into()),
                None => "Company".into(),
            },
        };
        push_editor_field(
            &mut lines,
            &mut focus_start,
            &mut focus_end,
            palette,
            "Scope (←/→/Space)",
            scope_label,
            ed.focus == EditorField::Scope,
        );
    }
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Name",
        clean(&ed.name),
        ed.focus == EditorField::Name,
    );
    if ed.creating {
        push_editor_field(
            &mut lines,
            &mut focus_start,
            &mut focus_end,
            palette,
            "Slug",
            if ed.slug.is_empty() {
                format!("(auto: {})", ed.effective_slug())
            } else {
                clean(&ed.slug)
            },
            ed.focus == EditorField::Slug,
        );
    }
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Slash alias",
        if ed.slash.is_empty() {
            format!("/{}", ed.effective_slug())
        } else {
            format!("/{}", clean(ed.slash.trim_start_matches('/')))
        },
        ed.focus == EditorField::Slash,
    );
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Show in / menu (Space)",
        if ed.user_invocable { "Yes" } else { "No" }.into(),
        ed.focus == EditorField::UserInvocable,
    );
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Argument hint",
        clean(&ed.argument_hint),
        ed.focus == EditorField::ArgumentHint,
    );
    let surf_display = if ed.surfaces.is_empty() {
        "all (0:all 1:chat 2:assistants 3:tasks 4:bridge)".into()
    } else {
        format!(
            "{} (0:all 1:chat 2:assistants 3:tasks{})",
            ed.surfaces.join(", "),
            if ed.target == StorageTarget::Personal {
                ""
            } else {
                " 4:bridge"
            }
        )
    };
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Surfaces",
        surf_display,
        ed.focus == EditorField::Surfaces,
    );
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "When to use",
        clean(&ed.when_to_use),
        ed.focus == EditorField::WhenToUse,
    );
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Description",
        clean(&ed.description),
        ed.focus == EditorField::Description,
    );
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Triggers (csv)",
        clean(&ed.triggers),
        ed.focus == EditorField::Triggers,
    );
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Required connectors (csv)",
        clean(&ed.required_connectors),
        ed.focus == EditorField::RequiredConnectors,
    );
    lines.push(Line::default());
    let body_start = lines.len();
    lines.push(Line::from(Span::styled(
        if ed.focus == EditorField::Body {
            "▸ Instructions (Markdown — Enter adds newline, Ctrl-S saves):"
        } else {
            "  Instructions (Markdown):"
        },
        if ed.focus == EditorField::Body {
            text_style(palette).add_modifier(Modifier::BOLD)
        } else {
            muted_style(palette)
        },
    )));
    for row in ed.body.lines() {
        lines.push(text_line(format!("  {}", clean(row)), palette));
    }
    if ed.focus == EditorField::Body {
        lines.push(muted_line("  ▌", palette));
        focus_start = body_start;
        focus_end = lines.len().saturating_sub(1);
    }
    lines.push(Line::default());
    push_editor_field(
        &mut lines,
        &mut focus_start,
        &mut focus_end,
        palette,
        "Change note (Enter saves)",
        clean(&ed.message),
        ed.focus == EditorField::Message,
    );

    let total = wrapped_rows(&lines, area.width);
    let v_start = visual_row_of(&lines, focus_start, area.width);
    let v_end = visual_row_of(&lines, focus_end + 1, area.width).saturating_sub(1);
    let (scroll, max_scroll) = scroll_to_keep_visible(0, v_start, v_end, total, area.height);
    app.skills.last_max_scroll.set(max_scroll);
    paint(
        frame,
        area,
        lines,
        u16::try_from(scroll).unwrap_or(u16::MAX),
        palette,
    );
}

fn render_folder_form(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    form: &FolderForm,
    palette: &Palette,
) {
    let mut lines: Vec<Line<'static>> = Vec::new();
    lines.push(bold("Import or link local skill folder", palette));
    lines.push(muted_line(
        "Local-only. Ctrl-F Scan · Ctrl-L Link read-only · Ctrl-E Import · Tab switch fields.",
        palette,
    ));
    if let Some(err) = &form.error {
        lines.push(Line::from(Span::styled(
            format!("▲ {}", clean(err)),
            Style::default().fg(palette.light),
        )));
    }
    lines.push(Line::default());

    let mut focus_start = 0usize;
    let mut focus_end = 0usize;

    let scope = match form.target {
        StorageTarget::Personal => "Personal",
        StorageTarget::Company => "Company",
    };
    let mut push_row = |label: &str, val: String, focused: bool| {
        let idx = lines.len();
        lines.push(Line::from(vec![
            Span::styled(
                format!("{}{label}: ", if focused { "▸ " } else { "  " }),
                if focused {
                    text_style(palette).add_modifier(Modifier::BOLD)
                } else {
                    muted_style(palette)
                },
            ),
            Span::styled(
                format!("{val}{}", if focused { "▌" } else { "" }),
                text_style(palette),
            ),
        ]));
        if focused {
            focus_start = idx;
            focus_end = idx;
        }
    };
    let can_choose_scope =
        app.api_level >= PERSONAL_SKILLS_API_LEVEL && app.active_company_id.is_some();
    if can_choose_scope {
        push_row(
            "Scope (←/→)",
            scope.into(),
            form.focus == FolderFormFocus::Scope,
        );
    }
    push_row(
        "Folder path",
        clean(&form.path),
        form.focus == FolderFormFocus::Path,
    );
    push_row(
        "Name (for linking)",
        clean(&form.name),
        form.focus == FolderFormFocus::Name,
    );
    lines.push(Line::default());

    if let Some(entries) = &form.scanned {
        lines.push(bold(
            &format!(
                "Scanned skills ({}) — Tab here, Space toggle, Enter/Ctrl-E import",
                entries.len()
            ),
            palette,
        ));
        for (idx, e) in entries.iter().enumerate() {
            let line_idx = lines.len();
            let checked = if form.selected_slugs.contains(&e.slug) {
                "[x]"
            } else {
                "[ ]"
            };
            let focused_item = form.focus == FolderFormFocus::Scanned && idx == form.scan_index;
            let marker = if focused_item { "▸ " } else { "  " };
            let exists = if e.exists { " (exists)" } else { "" };
            let style = if focused_item {
                text_style(palette).add_modifier(Modifier::BOLD)
            } else {
                text_style(palette)
            };
            lines.push(Line::from(Span::styled(
                format!(
                    "{marker}{checked} {} — {}{exists}",
                    clean(&e.slug),
                    clean(&e.name)
                ),
                style,
            )));
            if focused_item {
                focus_start = line_idx;
                focus_end = line_idx;
            }
        }
    }

    let total = wrapped_rows(&lines, area.width);
    let v_start = visual_row_of(&lines, focus_start, area.width);
    let v_end = visual_row_of(&lines, focus_end + 1, area.width).saturating_sub(1);
    let (scroll, max_scroll) = scroll_to_keep_visible(0, v_start, v_end, total, area.height);
    app.skills.last_max_scroll.set(max_scroll);
    paint(
        frame,
        area,
        lines,
        u16::try_from(scroll).unwrap_or(u16::MAX),
        palette,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use zerohead_core::{
        AdapterKind, MemoryChange, SkillAppliesTo, SkillConnectorStatus, SkillDetail,
        SkillFrontmatter, SkillSource, SkillSourceId, SkillStats, SlashExecutionMode,
        SlashInvocation, SlashKind, SlashSurface, StandaloneChatId, StandaloneChatMessage,
        StandaloneChatMessageId, StandaloneChatMessageKind, StandaloneChatMessageStatus,
        StandaloneChatRole, StandaloneChatSummary,
    };

    use crate::state::{ConnectionStatus, Screen};
    use crate::theme::ColorMode;

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn remote_linked_and_history_never_leak_host_paths_or_raw_scan_errors() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: 56,
            screen: Screen::Skills,
            ..Default::default()
        };
        app.computers.direct_remote = true;
        app.skills.tab = SkillsTab::Linked;
        app.skills.personal_sources.push(SkillSource {
            id: SkillSourceId::from("s1"),
            slug: "team-skills".into(),
            name: "Local Repo".into(),
            path: "/home/secret-user/private-repo/.agents/skills".into(),
            project_id: None,
            team_id: None,
            skill_count: 2,
            last_synced_at: None,
            last_error: Some("ENOENT: /home/secret-user/private-repo/.agents/skills".into()),
            created_at: 0,
            updated_at: 0,
        });

        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let palette = Palette::for_state(ColorMode::TrueColor, None);
        terminal
            .draw(|f| render(f, f.area(), &app, 0, &palette))
            .unwrap();
        let linked_text = buffer_text(&terminal);
        assert!(linked_text.contains("Local Repo"));
        assert!(linked_text.contains("Linked folder on remote host"));
        assert!(linked_text.contains("Sync error (inspect locally)"));
        assert!(!linked_text.contains("/home/secret-user"));
        assert!(!linked_text.contains("ENOENT"));

        // History on remote detail view redacts path-bearing import commit messages.
        app.skills.detail = Some(SkillDetail {
            summary: SkillSummary {
                path: "skills/demo.md".into(),
                slug: "demo".into(),
                scope: SkillScope::Personal,
                team_id: None,
                source_id: None,
                source_name: None,
                name: "Demo".into(),
                description: String::new(),
                when_to_use: String::new(),
                triggers: Vec::new(),
                applies_to: SkillAppliesTo::default(),
                required_connectors: Vec::new(),
                slash: "demo".into(),
                user_invocable: true,
                argument_hint: None,
                arguments: Vec::new(),
                surfaces: Vec::new(),
                default_model: None,
                default_effort: None,
                connector_statuses: Vec::new(),
                stats: SkillStats::default(),
                read_only: false,
                frontmatter_error: None,
                changed_at: None,
            },
            frontmatter: SkillFrontmatter::default(),
            body: "# Demo".into(),
            raw: "# Demo".into(),
            revision: "r1".into(),
            recent_changes: vec![MemoryChange {
                id: "c1".into(),
                message: "Import 2 skills from /home/secret-user/work/.claude/skills".into(),
                author_id: "user".into(),
                author_name: "You".into(),
                changed_at: 0,
                paths: Vec::new(),
                changed: true,
            }],
            recent_uses: Vec::new(),
            recent_feedback: Vec::new(),
        });
        app.skills.view = SkillsView::Detail {
            target: StorageTarget::Personal,
            path: "skills/demo.md".into(),
            scroll: 0,
            history_index: 0,
        };
        terminal
            .draw(|f| render(f, f.area(), &app, 0, &palette))
            .unwrap();
        let detail_text = buffer_text(&terminal);
        assert!(detail_text.contains("Imported skills (local path hidden)"));
        assert!(!detail_text.contains("/home/secret-user"));
    }

    #[test]
    fn scrolling_keeps_first_skill_visible_clamps_detail_and_scrolls_small_editor() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: 56,
            screen: Screen::Skills,
            ..Default::default()
        };
        for i in 0..20 {
            app.skills.personal_skills.push(SkillSummary {
                path: format!("skills/s{i}.md"),
                slug: format!("s{i}"),
                scope: SkillScope::Personal,
                team_id: None,
                source_id: None,
                source_name: None,
                name: format!("Skill {i}"),
                description: format!("Summary {i}"),
                when_to_use: format!("Use {i}"),
                triggers: Vec::new(),
                applies_to: SkillAppliesTo::default(),
                required_connectors: Vec::new(),
                slash: format!("s{i}"),
                user_invocable: true,
                argument_hint: None,
                arguments: Vec::new(),
                surfaces: Vec::new(),
                default_model: None,
                default_effort: None,
                connector_statuses: Vec::new(),
                stats: SkillStats::default(),
                read_only: false,
                frontmatter_error: None,
                changed_at: None,
            });
        }
        let palette = Palette::for_state(ColorMode::TrueColor, None);
        let mut terminal = Terminal::new(TestBackend::new(70, 14)).unwrap();
        // List at selected=0 must keep the first skill (/s0) visible at the top!
        terminal
            .draw(|f| render(f, f.area(), &app, 0, &palette))
            .unwrap();
        let top_text = buffer_text(&terminal);
        assert!(
            top_text.contains("/s0"),
            "first skill scrolled off-screen:\n{top_text}"
        );
        assert_eq!(app.skills.list_scroll.get(), 0);

        // Long detail opens at top (scroll=0), NOT near the bottom.
        let long_body = (0..40)
            .map(|i| format!("Body line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        app.skills.detail = Some(SkillDetail {
            summary: app.skills.personal_skills[0].clone(),
            frontmatter: SkillFrontmatter::default(),
            body: long_body,
            raw: String::new(),
            revision: "r1".into(),
            recent_changes: Vec::new(),
            recent_uses: Vec::new(),
            recent_feedback: Vec::new(),
        });
        app.skills.view = SkillsView::Detail {
            target: StorageTarget::Personal,
            path: "skills/s0.md".into(),
            scroll: 0,
            history_index: 0,
        };
        terminal
            .draw(|f| render(f, f.area(), &app, 0, &palette))
            .unwrap();
        let detail_top = buffer_text(&terminal);
        assert!(
            detail_top.contains("Skill 0"),
            "detail did not start at top"
        );
        assert!(detail_top.contains("Body line 0"));

        // Over-scrolling detail clamps cleanly to max_scroll (no blank viewport).
        app.skills.view = SkillsView::Detail {
            target: StorageTarget::Personal,
            path: "skills/s0.md".into(),
            scroll: 999,
            history_index: 0,
        };
        terminal
            .draw(|f| render(f, f.area(), &app, 0, &palette))
            .unwrap();
        let detail_bottom = buffer_text(&terminal);
        assert!(detail_bottom.contains("Body line 39"));

        // Editor on small viewport (70x14) scrolls to keep the focused bottom field visible.
        let mut ed = SkillEditor::new_blank(StorageTarget::Personal);
        ed.focus = EditorField::Message;
        ed.message = "Commit note".into();
        app.skills.view = SkillsView::Editor(Box::new(ed));
        terminal
            .draw(|f| render(f, f.area(), &app, 0, &palette))
            .unwrap();
        let ed_text = buffer_text(&terminal);
        assert!(
            ed_text.contains("Commit note"),
            "editor did not scroll to focused field:\n{ed_text}"
        );
    }

    #[test]
    fn skills_list_uses_amber_only_for_missing_or_expired_connectors() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: 56,
            screen: Screen::Skills,
            ..Default::default()
        };
        app.skills.personal_skills.push(SkillSummary {
            path: "skills/outreach.md".into(),
            slug: "outreach".into(),
            scope: SkillScope::Personal,
            team_id: None,
            source_id: None,
            source_name: None,
            name: "Outreach".into(),
            description: "Send follow-ups".into(),
            when_to_use: "When reaching out".into(),
            triggers: Vec::new(),
            applies_to: SkillAppliesTo::default(),
            required_connectors: vec!["github".into(), "gmail".into()],
            slash: "outreach".into(),
            user_invocable: true,
            argument_hint: Some("<lead>".into()),
            arguments: Vec::new(),
            surfaces: Vec::new(),
            default_model: None,
            default_effort: None,
            connector_statuses: vec![
                SkillConnectorStatus {
                    name: "github".into(),
                    ready: true,
                    expired: false,
                },
                SkillConnectorStatus {
                    name: "gmail".into(),
                    ready: false,
                    expired: true,
                },
            ],
            stats: SkillStats::default(),
            read_only: false,
            frontmatter_error: None,
            changed_at: None,
        });

        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let palette = Palette::for_state(ColorMode::TrueColor, None);
        terminal
            .draw(|f| render(f, f.area(), &app, 0, &palette))
            .unwrap();
        let text = buffer_text(&terminal);
        assert!(text.contains("/outreach"));
        assert!(text.contains("<lead>"));
        assert!(text.contains("[Personal]"));
        assert!(text.contains("[github]"));
        assert!(text.contains("[! gmail expired]"));

        let buf = terminal.backend().buffer();
        let mut found_amber_gmail = false;
        let mut found_amber_github = false;
        for y in 0..buf.area.height {
            let mut row = String::new();
            for x in 0..buf.area.width {
                row.push_str(buf[(x, y)].symbol());
            }
            if let Some(pos) = row.find("! gmail expired")
                && buf[(pos as u16, y)].fg == palette.light
            {
                found_amber_gmail = true;
            }
            if let Some(pos) = row.find("[github]")
                && buf[(pos as u16, y)].fg == palette.light
            {
                found_amber_github = true;
            }
        }
        assert!(found_amber_gmail, "expired connector must use amber");
        assert!(!found_amber_github, "ready connector must not use amber");
    }

    #[test]
    fn standalone_chat_renders_command_notice_muted_and_invocation_chip_without_raw_markdown() {
        let mut app = AppState {
            connection: ConnectionStatus::Connected,
            api_level: 56,
            screen: Screen::StandaloneChat,
            ..Default::default()
        };
        let cid = StandaloneChatId::from("c1");
        app.standalone_chat.active_chat = Some(StandaloneChatSummary {
            id: cid.clone(),
            title: "Slash chat".into(),
            adapter: AdapterKind::ClaudeCode,
            model: None,
            effort: None,
            company_id: None,
            archived_at: None,
            created_at: 0,
            updated_at: 0,
            last_message_at: 10,
            last_preview: None,
            is_running: false,
            company_name: None,
        });
        app.standalone_chat.view = crate::standalone_chat::StandaloneChatView::Chat {
            chat_id: cid.clone(),
            scroll: 0,
            follow_tail: true,
        };
        app.standalone_chat.messages = vec![
            StandaloneChatMessage {
                id: StandaloneChatMessageId::from("m1"),
                chat_id: cid.clone(),
                role: StandaloneChatRole::User,
                content: "# SECRET RAW EXPANDED MARKDOWN BODY THAT MUST NEVER RENDER".into(),
                status: StandaloneChatMessageStatus::Complete,
                error: None,
                adapter: None,
                model: None,
                effort: None,
                input_tokens: None,
                output_tokens: None,
                cost_e7: None,
                message_kind: Some(StandaloneChatMessageKind::Turn),
                invocation: Some(SlashInvocation {
                    kind: SlashKind::Skill,
                    execution_mode: SlashExecutionMode::SkillExpansion,
                    command: "/personal:review".into(),
                    label: "Review".into(),
                    surface: Some(SlashSurface::Chat),
                    args: Some("src/lib.rs".into()),
                    skill_path: Some("skills/review.md".into()),
                    skill_scope: Some(SkillScope::Personal),
                    scope_agent_id: None,
                    harness: None,
                }),
                created_at: 1,
                finished_at: Some(1),
            },
            StandaloneChatMessage {
                id: StandaloneChatMessageId::from("m2"),
                chat_id: cid,
                role: StandaloneChatRole::Assistant,
                content: "Tokens: 10 in / 20 out · Cost: $0.0010".into(),
                status: StandaloneChatMessageStatus::Complete,
                error: None,
                adapter: None,
                model: None,
                effort: None,
                input_tokens: None,
                output_tokens: None,
                cost_e7: None,
                message_kind: Some(StandaloneChatMessageKind::CommandNotice),
                invocation: Some(SlashInvocation {
                    kind: SlashKind::SessionCommand,
                    execution_mode: SlashExecutionMode::ControlPlane,
                    command: "/cost".into(),
                    label: "cost".into(),
                    surface: Some(SlashSurface::Chat),
                    args: None,
                    skill_path: None,
                    skill_scope: None,
                    scope_agent_id: None,
                    harness: None,
                }),
                created_at: 2,
                finished_at: Some(2),
            },
        ];

        let backend = TestBackend::new(100, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        let palette = Palette::for_state(ColorMode::TrueColor, None);
        terminal
            .draw(|f| crate::standalone_chat::render(f, f.area(), &app, 0, &palette))
            .unwrap();
        let text = buffer_text(&terminal);
        assert!(text.contains("[/personal:review · personal] src/lib.rs"));
        assert!(!text.contains("SECRET RAW EXPANDED MARKDOWN"));
        assert!(text.contains("· /cost — Tokens: 10 in / 20 out"));
        assert!(!text.contains("\nAssistant\n"));
    }
}
