//! Ratatui rendering for Memory (Milestone 6): the pages list, a readable Markdown view, the
//! inline editor, search, the change feed with its diff, and proposals to review.
//!
//! `DESIGN.md` rules enforced here:
//! - Amber (`palette.light`) only for proposals that need the owner.
//! - Water is never used.
//! - No red, green or blue: a diff's added lines are bold and removed lines are muted.
//!
//! Everything the server sends (page text, titles, paths, authors, messages, diffs, snippets,
//! errors) goes through [`clean`] before it is drawn, so a page cannot move the cursor, set the
//! window title or reach the clipboard through a terminal escape sequence.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use zerohead_core::{MemoryChange, MemoryPathAction, MemoryProposal};

use crate::memory::{
    DeletePageConfirm, EditorFocus, MemoryEditor, MemoryOverlay, MemoryTab, ProposalConfirmFocus,
    ProposalDecisionConfirm, UndoChangeConfirm, format_memory_author, group_pages_by_folder,
    is_handoff_path, normalize_new_memory_path, sorted_proposals,
};
use crate::screens::wrapped_line_count;
use crate::state::{AppState, ConnectionStatus, ago_words};
use crate::theme::Palette;

/// Text from the server or from a page, made safe to draw: control characters are dropped (a tab
/// becomes four spaces), and so are the invisible marks that can reorder or hide text.
/// A page's path as the screens say it: a team's folder by its team's name, at level 22.
fn path_words(app: &AppState, path: &str) -> String {
    if app.api_level >= crate::teams::TEAM_MEMORY_API_LEVEL {
        crate::teams::team_memory_path(path, &app.company_data.teams)
    } else {
        path.to_owned()
    }
}

pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\t' => out.push_str("    "),
            '\n' | '\r' => {}
            c if c.is_control() => {}
            '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            '\u{feff}' => {}
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn cell_width(ch: char) -> usize {
    Span::raw(ch.to_string()).width()
}

/// `text` cut to `width` cells, with an ellipsis when it was cut.
pub(crate) fn fit(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if Span::raw(text).width() <= width {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let w = cell_width(ch);
        if used + w + 1 > width {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// One row of styled pieces cut to `width` cells.
pub(crate) fn fit_spans(spans: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let total: usize = spans.iter().map(Span::width).sum();
    if total <= width {
        return Line::from(spans);
    }
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    'outer: for span in spans {
        let mut piece = String::new();
        for ch in span.content.chars() {
            let w = cell_width(ch);
            if used + w + 1 > width {
                if !piece.is_empty() {
                    out.push(Span::styled(piece, span.style));
                }
                out.push(Span::styled("…", span.style));
                break 'outer;
            }
            piece.push(ch);
            used += w;
        }
        out.push(Span::styled(piece, span.style));
    }
    Line::from(out)
}

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if !app.company_data.loaded {
        render_unloaded(frame, area, app, palette);
        return;
    }

    if let Some(path) = app.memory.open_path.as_deref() {
        render_page_view(frame, area, app, path, now_ms, palette);
    } else if let Some(change_id) = app.memory.open_change.as_deref() {
        render_change_detail(frame, area, app, change_id, now_ms, palette);
    } else if let Some(proposal) = app
        .memory
        .open_proposal
        .as_deref()
        .and_then(|id| app.company_data.proposals.iter().find(|p| p.id == id))
    {
        render_proposal_detail(frame, area, app, proposal, now_ms, palette);
    } else {
        match app.memory.tab {
            MemoryTab::Pages => render_pages_list(frame, area, app, now_ms, palette),
            MemoryTab::Skills => render_skills_list(frame, area, app, palette),
            MemoryTab::Search => render_search(frame, area, app, palette),
            MemoryTab::Changes => render_changes_list(frame, area, app, now_ms, palette),
            MemoryTab::Proposals => render_proposals_list(frame, area, app, now_ms, palette),
        }
    }

    if let Some(overlay) = app.memory.overlay.as_ref() {
        render_overlay(frame, overlay, palette);
    }
}

pub fn keybar(app: &AppState) -> String {
    let mem = &app.memory;
    if let Some(overlay) = mem.overlay.as_ref() {
        return match overlay {
            MemoryOverlay::Editor(ed) if ed.conflict.is_some() => {
                "Tab Move  Enter Press button  Esc Close".into()
            }
            MemoryOverlay::Editor(ed) => {
                let mode = if ed.preview { "Write" } else { "Preview" };
                format!("Tab Move  Ctrl-P {mode}  Enter Newline / press  Esc Close")
            }
            _ => "Tab Move  Enter Press  Esc Go back".into(),
        };
    }
    if mem.open_path.is_some() {
        return "e Edit  x Delete  h History  j/k Scroll  Esc Back".into();
    }
    if mem.open_change.is_some() {
        return "u Undo  j/k Scroll  Esc Back".into();
    }
    if mem.open_proposal.is_some() {
        return "a Approve  d Reject  g Raw/Rendered  j/k Scroll  Esc Back".into();
    }
    if mem.tab == MemoryTab::Search && mem.search_focused {
        return "Enter Search  Ctrl-U Clear  Esc Done typing".into();
    }
    match mem.tab {
        MemoryTab::Pages => {
            if app.api_level >= crate::memory::SKILLS_API_LEVEL {
                "n New  Enter Open  s Skills  / Search  h Changes  v Proposals".into()
            } else {
                "n New  Enter Open  / Search  h Changes  v Proposals".into()
            }
        }
        MemoryTab::Skills => "j/k Move  Enter Open  r Refresh  p Pages  v Proposals".into(),
        MemoryTab::Search => "/ Type  Enter Open  x Clear  p Pages  h Changes".into(),
        MemoryTab::Changes if mem.changes_path_filter.is_some() => {
            "Enter Diff  u Undo  x All changes  L Older  p Pages".into()
        }
        MemoryTab::Changes => "Enter Diff  u Undo  L Older  p Pages  v Proposals".into(),
        MemoryTab::Proposals => "a Approve  d Reject  Enter Open  p Pages  h Changes".into(),
    }
}

fn render_skills_list(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let mem = &app.memory;
    let subtitle = if mem.skills_loading && !mem.skills_loaded {
        "Loading skills…".to_owned()
    } else if mem.skills.is_empty() {
        "No skills yet.".to_owned()
    } else {
        format!(
            "{} skill{}",
            mem.skills.len(),
            if mem.skills.len() == 1 { "" } else { "s" }
        )
    };
    let width = area.width as usize;
    let mut lines = header("Skills", subtitle, app, width, palette);
    if let Some(err) = &mem.skills_error {
        lines.push(text_line(clean(err), palette));
        lines.push(Line::raw(""));
    }
    if mem.skills.is_empty() && !mem.skills_loading {
        lines.push(muted_line(
            "Add skills under skills/ or teams/<team id>/skills/, or import from a local folder.",
            palette,
        ));
        paint(frame, area, lines, 0, palette);
        return;
    }
    let selected = mem.skill_index.min(mem.skills.len().saturating_sub(1));
    let mut focus_line = lines.len();
    for (idx, skill) in mem.skills.iter().enumerate() {
        if idx == selected {
            focus_line = lines.len();
        }
        let scope = match skill.scope {
            zerohead_core::SkillScope::Company => "Company",
            zerohead_core::SkillScope::Team => "Team",
            zerohead_core::SkillScope::Agent => "Own",
            zerohead_core::SkillScope::Personal => "Personal",
            zerohead_core::SkillScope::PersonalExternal | zerohead_core::SkillScope::External => {
                "Linked"
            }
        };
        let stats = if skill.stats.runs_used == 0
            && skill.stats.thumbs_up == 0
            && skill.stats.thumbs_down == 0
        {
            "no runs".to_owned()
        } else {
            format!(
                "{} runs · {} 👍 {} 👎",
                skill.stats.runs_used, skill.stats.thumbs_up, skill.stats.thumbs_down
            )
        };
        let marker = if idx == selected { "▸ " } else { "  " };
        let title_style = if idx == selected {
            text_style(palette)
                .bg(palette.current_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            text_style(palette)
        };
        lines.push(fit_spans(
            vec![
                Span::styled(format!("{marker}{} ", clean(&skill.name)), title_style),
                Span::styled(format!("[{scope}] "), muted_style(palette)),
                Span::styled(stats, muted_style(palette)),
            ],
            width,
        ));
        if !skill.when_to_use.is_empty() {
            lines.push(Line::from(Span::styled(
                fit(&format!("    {}", clean(&skill.when_to_use)), width),
                secondary_style(palette),
            )));
        }
    }
    let offset = into_view(focus_line, area.height, lines.len());
    paint(frame, area, lines, offset, palette);
}

fn render_unloaded(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let mut lines = Vec::new();
    if matches!(app.connection, ConnectionStatus::Connected) {
        lines.push(bold("One moment.", palette));
        lines.push(Line::raw(""));
        lines.push(muted_line("Loading company memory.", palette));
    } else {
        lines.push(bold("Memory", palette));
        lines.push(Line::raw(""));
        lines.push(muted_line(
            "Not connected to zerohead yet, so there is nothing to show.",
            palette,
        ));
    }
    paint(frame, area, lines, 0, palette);
}

fn tabs_line(app: &AppState, palette: &Palette) -> Line<'static> {
    let pending = app.company_data.proposals.len();
    let tab = |key: &str, label: &str, active: bool| -> Span<'static> {
        let style = if active {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            secondary_style(palette)
        };
        Span::styled(format!(" {key} {label} "), style)
    };
    let mut spans = vec![tab("p", "Pages", app.memory.tab == MemoryTab::Pages)];
    if app.api_level >= crate::memory::SKILLS_API_LEVEL {
        spans.push(tab("s", "Skills", app.memory.tab == MemoryTab::Skills));
    }
    spans.extend([
        tab("/", "Search", app.memory.tab == MemoryTab::Search),
        tab("h", "Changes", app.memory.tab == MemoryTab::Changes),
        tab("v", "Proposals", app.memory.tab == MemoryTab::Proposals),
    ]);
    // Amber, because a proposal waits for the owner.
    if pending > 0 {
        spans.push(Span::styled(
            format!(" {pending} waiting"),
            amber_style(palette).add_modifier(Modifier::BOLD),
        ));
    }
    Line::from(spans)
}

fn header(
    title: &str,
    subtitle: String,
    app: &AppState,
    width: usize,
    palette: &Palette,
) -> Vec<Line<'static>> {
    let mut lines = vec![
        bold(title, palette),
        muted_line(fit(&subtitle, width), palette),
        tabs_line(app, palette),
    ];
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(fit(&clean(notice), width), palette));
    }
    lines.push(Line::raw(""));
    lines
}

fn render_pages_list(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    now_ms: i64,
    palette: &Palette,
) {
    let width = usize::from(area.width);
    let pages = &app.company_data.memory_pages;
    let n = pages.len();
    let unit = if n == 1 { "page" } else { "pages" };
    let mut lines = header(
        "Memory",
        format!("{n} {unit} in company memory"),
        app,
        width,
        palette,
    );

    if pages.is_empty() {
        lines.push(bold("Company memory is empty", palette));
        for row in wrap_plain(
            "Memory holds decisions, skills and lasting facts in git. Agents read it before each run and add to it only what stays true. Press n to write the first page.",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }

    let groups = group_pages_by_folder(pages);
    let total: usize = groups.iter().map(|g| g.pages.len()).sum();
    let selected_index = app.memory.page_index.min(total.saturating_sub(1));
    let mut flat = 0usize;
    let mut selected_at = 0usize;

    for group in groups {
        let note = if group.folder == "handoffs" {
            "  Written by an older zerohead"
        } else {
            ""
        };
        lines.push(fit_spans(
            vec![
                Span::styled(
                    format!("{} ({})", clean(&group.label), group.pages.len()),
                    text_style(palette).add_modifier(Modifier::BOLD),
                ),
                Span::styled(note, muted_style(palette)),
            ],
            width,
        ));
        for page in group.pages {
            let selected = flat == selected_index;
            if selected {
                selected_at = lines.len();
            }
            let author = page.changed_by.as_ref().map(|a| {
                clean(&format_memory_author(
                    &a.id,
                    &a.name,
                    &app.company_data.known_agents(),
                ))
            });
            let when = page.changed_at.map(|ts| ago_words(ts, now_ms));
            let meta = match (author, when) {
                (Some(a), Some(w)) => {
                    format!("{}  ·  {a} · {w}", clean(&path_words(app, &page.path)))
                }
                (None, Some(w)) => format!("{}  ·  {w}", clean(&path_words(app, &page.path))),
                _ => clean(&path_words(app, &page.path)),
            };
            let title_style = if selected {
                text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                text_style(palette)
            };
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(
                    fit(&clean(&page.title), width.saturating_sub(2)),
                    title_style,
                ),
            ]));
            lines.push(muted_line(fit(&format!("    {meta}"), width), palette));
            flat += 1;
        }
        lines.push(Line::raw(""));
    }

    paint(
        frame,
        area,
        lines,
        into_view(selected_at, area.height, 2),
        palette,
    );
}

fn render_page_view(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    path: &str,
    now_ms: i64,
    palette: &Palette,
) {
    let mem = &app.memory;
    let mut lines = vec![muted_line(format!("Memory / {}", clean(path)), palette)];
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(clean(notice), palette));
    }
    if mem.page_stale {
        lines.push(text_line(
            "▲ Changed since you opened it. Press r to reload.",
            palette,
        ));
    }
    if let Some(err) = mem.page_error.as_deref() {
        lines.push(text_line(format!("▲ {}", clean(err)), palette));
    }

    if let Some(page) = mem.pages_cache.get(path) {
        lines.push(bold(&clean(&page.title), palette));
        let mut meta = vec![clean(&path_words(app, &page.path))];
        if let (Some(author), Some(ts)) = (page.changed_by.as_ref(), page.changed_at) {
            let who =
                format_memory_author(&author.id, &author.name, &app.company_data.known_agents());
            meta.push(format!(
                "Last changed by {} · {}",
                clean(&who),
                ago_words(ts, now_ms)
            ));
        }
        lines.push(muted_line(meta.join("  ·  "), palette));
        if is_handoff_path(path) {
            lines.push(Line::raw(""));
            lines.push(muted_line(
                "This handoff page was written by an older zerohead after a run on this task. zerohead no longer writes these pages.",
                palette,
            ));
        }
        lines.push(Line::raw(""));
        if page.content.trim().is_empty() {
            lines.push(muted_line("This page is empty.", palette));
        } else {
            lines.extend(render_markdown(&page.content, palette));
        }
    } else if mem.page_error.is_none() {
        lines.push(muted_line("Loading page…", palette));
    }

    let offset = crate::state::log_offset(app, wrapped_line_count(&lines, area.width), area.height);
    paint(frame, area, lines, offset, palette);
}

fn render_search(frame: &mut Frame, area: Rect, app: &AppState, palette: &Palette) {
    let width = usize::from(area.width);
    let mem = &app.memory;
    let mut lines = header(
        "Memory",
        "Full-text search across every page in company memory.".into(),
        app,
        width,
        palette,
    );

    let search_line = if mem.search_focused {
        Line::from(vec![
            Span::styled("Search: ", text_style(palette).add_modifier(Modifier::BOLD)),
            Span::styled(
                fit(&format!("{}_", mem.search_input), width.saturating_sub(8)),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
        ])
    } else if mem.search_input.is_empty() {
        Line::from(vec![
            Span::styled("Search: ", muted_style(palette)),
            Span::styled("Press / to type a query…", muted_style(palette)),
        ])
    } else {
        Line::from(vec![
            Span::styled("Search: ", muted_style(palette)),
            Span::styled(
                fit(&mem.search_input, width.saturating_sub(8)),
                text_style(palette),
            ),
        ])
    };
    lines.push(search_line);
    lines.push(Line::raw(""));

    if mem.search_loading {
        lines.push(muted_line("Searching memory…", palette));
        paint(frame, area, lines, 0, palette);
        return;
    }
    if let Some(err) = mem.search_error.as_deref() {
        lines.push(text_line(format!("▲ {}", clean(err)), palette));
        paint(frame, area, lines, 0, palette);
        return;
    }
    if mem.search_query.is_empty() {
        lines.push(muted_line(
            "Type a keyword and press Enter to search company memory.",
            palette,
        ));
        paint(frame, area, lines, 0, palette);
        return;
    }
    if mem.search_hits.is_empty() {
        lines.push(bold("No matching pages", palette));
        lines.push(muted_line(
            fit(
                &format!("No pages matched \"{}\".", mem.search_query),
                width,
            ),
            palette,
        ));
        paint(frame, area, lines, 0, palette);
        return;
    }

    let n = mem.search_hits.len();
    let unit = if n == 1 { "result" } else { "results" };
    lines.push(muted_line(
        fit(&format!("{n} {unit} for \"{}\"", mem.search_query), width),
        palette,
    ));
    lines.push(Line::raw(""));

    let selected_index = mem.search_index.min(n - 1);
    let mut selected_at = 0usize;
    for (idx, hit) in mem.search_hits.iter().enumerate() {
        let selected = idx == selected_index && !mem.search_focused;
        if selected {
            selected_at = lines.len();
        }
        let title_style = if selected {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            text_style(palette).add_modifier(Modifier::BOLD)
        };
        lines.push(Line::from(Span::styled(
            fit(&clean(&hit.title), width),
            title_style,
        )));
        lines.push(muted_line(
            fit(&format!("  {}", clean(&path_words(app, &hit.path))), width),
            palette,
        ));
        if !hit.snippet.is_empty() {
            let mut spans = vec![Span::raw("  ")];
            for part in &hit.snippet {
                let style = if part.matched {
                    text_style(palette).add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
                } else {
                    secondary_style(palette)
                };
                spans.push(Span::styled(clean(&part.text), style));
            }
            lines.push(fit_spans(spans, width));
        }
    }

    paint(
        frame,
        area,
        lines,
        into_view(selected_at, area.height, 3),
        palette,
    );
}

fn change_tag(action: MemoryPathAction) -> &'static str {
    match action {
        MemoryPathAction::Added => "Added",
        MemoryPathAction::Modified => "Changed",
        MemoryPathAction::Deleted => "Deleted",
    }
}

fn render_changes_list(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    now_ms: i64,
    palette: &Palette,
) {
    let width = usize::from(area.width);
    let mem = &app.memory;
    let mut lines = header(
        "Memory",
        "Every commit to company memory, newest first.".into(),
        app,
        width,
        palette,
    );
    if let Some(path) = mem.changes_path_filter.as_deref() {
        lines.insert(
            3,
            muted_line(
                fit(&format!("Showing changes touching {}", clean(path)), width),
                palette,
            ),
        );
    }

    if mem.changes_loading && mem.changes.is_empty() {
        lines.push(muted_line("Loading change feed…", palette));
        paint(frame, area, lines, 0, palette);
        return;
    }
    if let Some(err) = mem.changes_error.as_deref() {
        lines.push(text_line(format!("▲ {}", clean(err)), palette));
    }
    if mem.changes.is_empty() {
        if mem.changes_error.is_none() {
            let (title, body) = if mem.changes_path_filter.is_some() {
                (
                    "No changes for this page",
                    "No changes touching this page were found in history.",
                )
            } else {
                (
                    "No changes yet",
                    "Every page edit and agent note will appear here.",
                )
            };
            lines.push(bold(title, palette));
            lines.push(muted_line(fit(body, width), palette));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }

    let selected_index = mem.change_index.min(mem.changes.len() - 1);
    let mut selected_at = 0usize;
    for (idx, change) in mem.changes.iter().enumerate() {
        let selected = idx == selected_index;
        if selected {
            selected_at = lines.len();
        }
        let author = clean(&format_memory_author(
            &change.author_id,
            &change.author_name,
            &app.company_data.known_agents(),
        ));
        let head_style = if selected {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            text_style(palette).add_modifier(Modifier::BOLD)
        };
        let short: String = change.id.chars().take(8).collect();
        lines.push(fit_spans(
            vec![
                Span::styled(clean(&change.message), head_style),
                Span::styled(
                    format!("  ({})", clean(&short)),
                    if selected {
                        head_style
                    } else {
                        muted_style(palette)
                    },
                ),
            ],
            width,
        ));
        let paths: Vec<String> = change
            .paths
            .iter()
            .map(|p| format!("[{}] {}", change_tag(p.action), clean(&p.path)))
            .collect();
        lines.push(muted_line(
            fit(
                &format!(
                    "  {author} · {}  {}",
                    ago_words(change.changed_at, now_ms),
                    paths.join("  ")
                ),
                width,
            ),
            palette,
        ));
    }
    if mem.changes_next_before.is_some() {
        lines.push(Line::raw(""));
        lines.push(muted_line(
            if mem.changes_loading {
                "Loading older changes…"
            } else {
                "Press L to load older changes."
            },
            palette,
        ));
    }

    paint(
        frame,
        area,
        lines,
        into_view(selected_at, area.height, 2),
        palette,
    );
}

fn render_change_detail(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    change_id: &str,
    now_ms: i64,
    palette: &Palette,
) {
    let short: String = change_id.chars().take(8).collect();
    let mut lines = vec![muted_line(
        format!("Memory / Changes / {}", clean(&short)),
        palette,
    )];
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(clean(notice), palette));
    }
    if let Some(change) = app.memory.changes.iter().find(|c| c.id == change_id) {
        let author = clean(&format_memory_author(
            &change.author_id,
            &change.author_name,
            &app.company_data.known_agents(),
        ));
        lines.push(bold(&clean(&change.message), palette));
        lines.push(muted_line(
            format!(
                "Commit {}  ·  {author} · {}",
                clean(&short),
                ago_words(change.changed_at, now_ms)
            ),
            palette,
        ));
        push_change_paths(&mut lines, app, change, palette);
    }
    lines.push(Line::raw(""));

    if let Some(diff) = app.memory.diffs_cache.get(change_id) {
        if diff.trim().is_empty() {
            lines.push(muted_line("No diff lines for this commit.", palette));
        } else {
            lines.extend(render_diff(diff, palette));
        }
    } else if let Some(err) = app.memory.diff_error.as_deref() {
        lines.push(text_line(format!("▲ {}", clean(err)), palette));
    } else {
        lines.push(muted_line("Loading diff…", palette));
    }

    let offset = crate::state::log_offset(app, wrapped_line_count(&lines, area.width), area.height);
    paint(frame, area, lines, offset, palette);
}

fn push_change_paths(
    lines: &mut Vec<Line<'static>>,
    app: &AppState,
    change: &MemoryChange,
    palette: &Palette,
) {
    for item in &change.paths {
        lines.push(Line::from(vec![
            Span::styled(
                format!("  [{}] ", change_tag(item.action)),
                secondary_style(palette),
            ),
            Span::styled(clean(&path_words(app, &item.path)), muted_style(palette)),
        ]));
    }
}

fn render_proposals_list(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    now_ms: i64,
    palette: &Palette,
) {
    let width = usize::from(area.width);
    let mut lines = header(
        "Memory",
        "Memory changes from low-trust agents waiting for your approval.".into(),
        app,
        width,
        palette,
    );

    let list = sorted_proposals(&app.company_data.proposals);
    if list.is_empty() {
        lines.push(bold("No pending proposals", palette));
        for row in wrap_plain(
            "When an agent with low trust writes to company memory, its changes wait here until you approve or reject them.",
            width,
        ) {
            lines.push(muted_line(row, palette));
        }
        paint(frame, area, lines, 0, palette);
        return;
    }

    let selected_index = app.memory.proposal_index.min(list.len() - 1);
    let mut selected_at = 0usize;
    for (idx, proposal) in list.iter().enumerate() {
        let selected = idx == selected_index;
        if selected {
            selected_at = lines.len();
        }
        let author = clean(&format_memory_author(
            &proposal.author.id,
            &proposal.author.name,
            &app.company_data.known_agents(),
        ));
        let head_style = if selected {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            text_style(palette).add_modifier(Modifier::BOLD)
        };
        lines.push(fit_spans(
            vec![
                Span::styled("● ", amber_style(palette)),
                Span::styled(clean(&path_words(app, &proposal.path)), head_style),
                Span::raw("  "),
                Span::styled(
                    format!("[{}]", proposal_kind(app, proposal)),
                    amber_style(palette).add_modifier(Modifier::BOLD),
                ),
            ],
            width,
        ));
        lines.push(fit_spans(
            vec![
                Span::raw("  "),
                Span::styled(clean(&proposal.message), secondary_style(palette)),
                Span::styled(
                    format!("  ·  {author} · {}", ago_words(proposal.created_at, now_ms)),
                    muted_style(palette),
                ),
            ],
            width,
        ));
    }

    paint(
        frame,
        area,
        lines,
        into_view(selected_at, area.height, 2),
        palette,
    );
}

fn proposal_kind(app: &AppState, proposal: &MemoryProposal) -> &'static str {
    if app
        .company_data
        .memory_pages
        .iter()
        .any(|p| p.path == proposal.path)
    {
        "Update"
    } else {
        "New page"
    }
}

fn render_proposal_detail(
    frame: &mut Frame,
    area: Rect,
    app: &AppState,
    proposal: &MemoryProposal,
    now_ms: i64,
    palette: &Palette,
) {
    let author = clean(&format_memory_author(
        &proposal.author.id,
        &proposal.author.name,
        &app.company_data.known_agents(),
    ));
    let view = if app.memory.proposal_raw {
        "Raw Markdown"
    } else {
        "Rendered"
    };
    let mut lines = vec![
        muted_line(
            format!(
                "Memory / Proposals / {}",
                clean(&path_words(app, &proposal.path))
            ),
            palette,
        ),
        Line::from(vec![
            Span::styled("● ", amber_style(palette)),
            Span::styled(
                clean(&path_words(app, &proposal.path)),
                text_style(palette).add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                format!("[{} · Needs review]", proposal_kind(app, proposal)),
                amber_style(palette).add_modifier(Modifier::BOLD),
            ),
        ]),
        text_line(clean(&proposal.message), palette),
        muted_line(
            format!(
                "Proposed by {author} · {}  ·  View: {view}",
                ago_words(proposal.created_at, now_ms)
            ),
            palette,
        ),
    ];
    if let Some(notice) = app.status_notice.as_deref() {
        lines.push(text_line(clean(notice), palette));
    }
    lines.push(Line::raw(""));

    if app.memory.proposal_raw {
        for raw in proposal.content.lines() {
            lines.push(Line::from(Span::styled(
                clean(raw),
                secondary_style(palette),
            )));
        }
    } else if proposal.content.trim().is_empty() {
        lines.push(muted_line("This proposal is empty.", palette));
    } else {
        lines.extend(render_markdown(&proposal.content, palette));
    }

    let offset = crate::state::log_offset(app, wrapped_line_count(&lines, area.width), area.height);
    paint(frame, area, lines, offset, palette);
}

// ---- Overlays --------------------------------------------------------------

fn render_overlay(frame: &mut Frame, overlay: &MemoryOverlay, palette: &Palette) {
    match overlay {
        MemoryOverlay::Editor(ed) => render_editor(frame, ed, palette),
        MemoryOverlay::Delete(c) => render_delete(frame, c, palette),
        MemoryOverlay::Undo(c) => render_undo(frame, c, palette),
        MemoryOverlay::ProposalDecision(c) => render_proposal_decision(frame, c, palette),
    }
}

pub(crate) fn popup_block(title: String, palette: &Palette) -> Block<'static> {
    Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line))
        .style(Style::default().bg(palette.raised_bg).fg(palette.text))
}

/// The page text cut into screen rows of at most `width` cells, with where the cursor falls.
/// A control character shows as `·` so one character is always one cell and the cursor stays
/// where the next typed character will land.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorRows {
    pub rows: Vec<String>,
    pub cursor_row: usize,
    pub cursor_col: usize,
}

pub fn editor_rows(text: &str, cursor: usize, width: usize) -> EditorRows {
    let width = width.max(1);
    let mut rows: Vec<String> = vec![String::new()];
    let mut used = 0usize;
    let mut cursor_row = 0usize;
    let mut cursor_col = 0usize;
    let mut index = 0usize;
    let mut placed = false;
    for ch in text.chars() {
        if ch == '\n' {
            if index == cursor {
                cursor_row = rows.len() - 1;
                cursor_col = used;
                placed = true;
            }
            index += 1;
            rows.push(String::new());
            used = 0;
            continue;
        }
        let shown = if ch.is_control() { '·' } else { ch };
        let w = cell_width(shown).max(1);
        if used + w > width {
            rows.push(String::new());
            used = 0;
        }
        if index == cursor {
            cursor_row = rows.len() - 1;
            cursor_col = used;
            placed = true;
        }
        index += 1;
        if let Some(row) = rows.last_mut() {
            row.push(shown);
        }
        used += w;
    }
    if !placed {
        if used >= width {
            rows.push(String::new());
            used = 0;
        }
        cursor_row = rows.len() - 1;
        cursor_col = used;
    }
    EditorRows {
        rows,
        cursor_row,
        cursor_col,
    }
}

/// One row of the editor, with the cursor drawn as a reversed cell.
fn cursor_line(row: &str, col: Option<usize>, style: Style) -> Line<'static> {
    let Some(col) = col else {
        return Line::from(Span::styled(row.to_owned(), style));
    };
    let mut before = String::new();
    let mut at = None;
    let mut after = String::new();
    let mut used = 0usize;
    for ch in row.chars() {
        if at.is_none() && used >= col {
            at = Some(ch);
        } else if at.is_none() {
            before.push(ch);
        } else {
            after.push(ch);
        }
        used += cell_width(ch).max(1);
    }
    Line::from(vec![
        Span::styled(before, style),
        Span::styled(
            at.map_or_else(|| " ".to_owned(), |c| c.to_string()),
            style.add_modifier(Modifier::REVERSED),
        ),
        Span::styled(after, style),
    ])
}

fn render_editor(frame: &mut Frame, ed: &MemoryEditor, palette: &Palette) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(76);
    let h = area.height.saturating_sub(2).clamp(14, 34);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);

    let title = if ed.creating {
        " New memory page ".to_owned()
    } else {
        format!(
            " Edit {} ",
            fit(&clean(&ed.path), usize::from(w).saturating_sub(10))
        )
    };
    let block = popup_block(title, palette);
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width < 4 || inner.height < 6 {
        return;
    }
    let width = usize::from(inner.width);

    // Fixed fields above the text.
    let mut head: Vec<Line<'static>> = Vec::new();
    if ed.creating {
        head.push(field_label(
            "Folder",
            ed.focus == EditorFocus::Folder,
            palette,
        ));
        head.push(picker_value(
            &ed.folder_label(),
            ed.focus == EditorFocus::Folder,
            palette,
        ));
        head.push(field_label(
            "File name",
            ed.focus == EditorFocus::FileName,
            palette,
        ));
        let saved_as = if ed.file_name.trim().is_empty() {
            None
        } else {
            normalize_new_memory_path(&ed.folder_id(), &ed.file_name).ok()
        };
        head.push(input_value(
            &fit(&clean(&ed.file_name), width.saturating_sub(3)),
            "stack-choices.md",
            ed.focus == EditorFocus::FileName,
            palette,
        ));
        if let Some(path) = saved_as {
            head.push(muted_line(
                fit(
                    &format!("  Will be saved as {}", clean(&ed.path_words(&path))),
                    width,
                ),
                palette,
            ));
        }
    }
    if let Some(conflict) = ed.conflict.as_ref() {
        head.push(text_line(
            if conflict.deleted {
                "▲ This page was deleted while you were editing."
            } else {
                "▲ This page changed while you were editing."
            },
            palette,
        ));
        let detail = if conflict.fetching {
            "Your text has not been changed. Fetching the new version…".to_owned()
        } else if let Some(err) = conflict.fetch_error.as_deref() {
            format!(
                "Your text has not been changed, but the new version could not be loaded: {}. Keep editing and save again to try once more.",
                clean(err)
            )
        } else if conflict.deleted {
            "Your text has not been changed. Keep editing, or save anyway to write the page again."
                .to_owned()
        } else {
            "Your text has not been changed. Load the new version, keep editing, or save anyway on top of it."
                .to_owned()
        };
        for row in wrap_plain(&detail, width) {
            head.push(muted_line(row, palette));
        }
    }
    let mode = if ed.preview {
        "Preview (Ctrl-P to write)"
    } else {
        "Write (Ctrl-P to preview)"
    };
    head.push(field_label(
        &format!("Markdown content  ·  {mode}"),
        ed.focus == EditorFocus::Content,
        palette,
    ));

    // Fixed rows below the text.
    let mut tail: Vec<Line<'static>> = vec![
        field_label(
            "Change note (optional)",
            ed.focus == EditorFocus::Note,
            palette,
        ),
        input_value(
            &fit(&clean(&ed.note), width.saturating_sub(3)),
            "Recorded in the memory change feed",
            ed.focus == EditorFocus::Note,
            palette,
        ),
    ];
    if let Some(err) = ed.error.as_deref() {
        tail.push(text_line(fit(&format!("▲ {}", clean(err)), width), palette));
    } else if ed.esc_armed {
        tail.push(text_line(
            fit("▲ Unsaved changes. Press Esc again to discard them.", width),
            palette,
        ));
    } else if ed.submitting {
        tail.push(muted_line("Saving…", palette));
    }
    let mut buttons: Vec<Span<'static>> = Vec::new();
    let mut add = |label: &str, focus: EditorFocus| {
        if !buttons.is_empty() {
            buttons.push(Span::raw(" "));
        }
        buttons.push(button(label, ed.focus == focus, palette));
    };
    match ed.conflict.as_ref() {
        None => {
            let label = if ed.submitting {
                "Saving…"
            } else if ed.creating {
                "Create page"
            } else {
                "Save page"
            };
            add(label, EditorFocus::Save);
        }
        Some(conflict) => {
            if conflict.latest.is_some() {
                add("Load new version", EditorFocus::LoadNew);
            }
            add("Keep editing", EditorFocus::KeepEditing);
            if conflict.deleted || conflict.latest.is_some() {
                add(
                    if ed.submitting {
                        "Saving…"
                    } else {
                        "Save anyway"
                    },
                    EditorFocus::SaveAnyway,
                );
            }
        }
    }
    add("Cancel", EditorFocus::Cancel);
    if let Some(load) = ed.confirm_load {
        // The app's question, in its words. It starts on Keep editing.
        for row in wrap_plain(
            "Load the new version? This will replace your unsaved edits in the editor with the newest version of the page.",
            width,
        ) {
            tail.push(text_line(row, palette));
        }
        tail.push(Line::from(vec![
            button("Keep editing", !load, palette),
            Span::raw(" "),
            button("Load new version", load, palette),
        ]));
    } else {
        tail.push(Line::from(buttons));
    }

    let head_h = u16::try_from(head.len()).unwrap_or(u16::MAX);
    let tail_h = u16::try_from(wrapped_line_count(&tail, inner.width)).unwrap_or(u16::MAX);
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(head_h.min(inner.height.saturating_sub(3))),
            Constraint::Min(1),
            Constraint::Length(tail_h.min(inner.height.saturating_sub(2))),
        ])
        .split(inner);

    paint_on(frame, parts[0], head, 0, palette.raised_bg);
    paint_on(frame, parts[2], tail, 0, palette.raised_bg);

    let body = parts[1];
    if ed.preview {
        let lines = if ed.content.trim().is_empty() {
            vec![muted_line("  Nothing to preview yet.", palette)]
        } else {
            render_markdown(&ed.content, palette)
        };
        paint_on(frame, body, lines, 0, palette.raised_bg);
        return;
    }
    let laid = editor_rows(
        &ed.content,
        ed.cursor,
        usize::from(body.width.saturating_sub(2)),
    );
    let focused = ed.focus == EditorFocus::Content;
    let style = if focused {
        text_style(palette)
    } else {
        secondary_style(palette)
    };
    let height = usize::from(body.height.max(1));
    let top = (laid.cursor_row + 1).saturating_sub(height);
    let mut lines: Vec<Line<'static>> = Vec::new();
    if ed.content.is_empty() && !focused {
        lines.push(muted_line(
            "  # Title — write Markdown notes here…",
            palette,
        ));
    } else {
        for (i, row) in laid.rows.iter().enumerate().skip(top).take(height) {
            let col = (focused && i == laid.cursor_row).then_some(laid.cursor_col);
            let mark = if i == top { "> " } else { "  " };
            let mut line = cursor_line(row, col, style);
            line.spans
                .insert(0, Span::styled(mark, muted_style(palette)));
            lines.push(line);
        }
    }
    paint_on(frame, body, lines, 0, palette.raised_bg);
}

pub(crate) fn confirm_popup(
    frame: &mut Frame,
    title: &str,
    body: &str,
    status: Option<(bool, &str)>,
    buttons: Vec<Span<'static>>,
    palette: &Palette,
) {
    let area = frame.area();
    let w = area.width.saturating_sub(4).min(64);
    let inner_w = usize::from(w.saturating_sub(4)).max(1);
    let mut lines: Vec<Line<'static>> = body
        .split('\n')
        .flat_map(|para| {
            if para.is_empty() {
                vec![String::new()]
            } else {
                wrap_plain(para, inner_w)
            }
        })
        .map(|row| muted_line(row, palette))
        .collect();
    lines.push(Line::raw(""));
    if let Some((is_error, text)) = status {
        let text = if is_error {
            format!("▲ {}", clean(text))
        } else {
            text.to_owned()
        };
        for row in wrap_plain(&text, inner_w) {
            lines.push(if is_error {
                text_line(row, palette)
            } else {
                muted_line(row, palette)
            });
        }
    }
    lines.push(Line::from(buttons));
    let h = u16::try_from(lines.len() + 4)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let popup = centered(w, h, area);
    frame.render_widget(Clear, popup);
    let block = popup_block(format!(" {title} "), palette);
    let inner = inset(block.inner(popup));
    frame.render_widget(block, popup);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    paint_on(frame, inner, lines, 0, palette.raised_bg);
}

pub(crate) fn status_of<'a>(
    error: &'a Option<String>,
    submitting: bool,
    busy: &'a str,
) -> Option<(bool, &'a str)> {
    match error.as_deref() {
        Some(err) => Some((true, err)),
        None if submitting => Some((false, busy)),
        None => None,
    }
}

fn render_delete(frame: &mut Frame, confirm: &DeletePageConfirm, palette: &Palette) {
    confirm_popup(
        frame,
        "Delete memory page?",
        &format!(
            "This deletes {} from company memory. You can still restore it later by undoing the deletion in the Changes feed.",
            clean(&confirm.path)
        ),
        status_of(&confirm.error, confirm.submitting, "Deleting…"),
        vec![
            button("Go back", !confirm.focus_confirm, palette),
            Span::raw("  "),
            button("Delete page", confirm.focus_confirm, palette),
        ],
        palette,
    );
}

fn render_undo(frame: &mut Frame, confirm: &UndoChangeConfirm, palette: &Palette) {
    confirm_popup(
        frame,
        "Undo this change?",
        &format!(
            "This will revert \"{}\" and record a new undo commit in the change feed.",
            clean(&confirm.message)
        ),
        status_of(&confirm.error, confirm.submitting, "Undoing…"),
        vec![
            button("Go back", !confirm.focus_confirm, palette),
            Span::raw("  "),
            button("Undo change", confirm.focus_confirm, palette),
        ],
        palette,
    );
}

fn render_proposal_decision(
    frame: &mut Frame,
    confirm: &ProposalDecisionConfirm,
    palette: &Palette,
) {
    let (title, body, label, busy) = if confirm.approve {
        (
            "Approve proposal?",
            format!(
                "This writes the proposed content to {} in company memory.",
                clean(&confirm.path)
            ),
            "Approve proposal",
            "Approving…",
        )
    } else {
        (
            "Reject proposal?",
            format!(
                "This discards the proposed change to {}. The page in company memory stays as it is.",
                clean(&confirm.path)
            ),
            "Reject proposal",
            "Rejecting…",
        )
    };
    confirm_popup(
        frame,
        title,
        &body,
        status_of(&confirm.error, confirm.submitting, busy),
        vec![
            button(
                "Go back",
                confirm.focus == ProposalConfirmFocus::Cancel,
                palette,
            ),
            Span::raw("  "),
            button(
                label,
                confirm.focus == ProposalConfirmFocus::Confirm,
                palette,
            ),
        ],
        palette,
    );
}

// ---- Readable Markdown and diff (stone only: no amber, no colour) ----------

pub fn render_markdown(content: &str, palette: &Palette) -> Vec<Line<'static>> {
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut in_code = false;

    for raw in content.lines() {
        let line = clean(raw);
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            out.push(muted_line("────────────────", palette));
            continue;
        }
        if in_code {
            out.push(Line::from(Span::styled(
                format!("  {line}"),
                secondary_style(palette),
            )));
            continue;
        }
        if trimmed.is_empty() {
            out.push(Line::raw(""));
            continue;
        }
        if matches!(trimmed, "---" | "***" | "___") {
            out.push(muted_line("────────────────────────", palette));
            continue;
        }
        let depth = (line.len() - line.trim_start().len()).min(8);
        let indent = " ".repeat(depth);
        if let Some(rest) = ["#### ", "### ", "## ", "# "]
            .iter()
            .find_map(|prefix| trimmed.strip_prefix(prefix))
        {
            if !out.is_empty() {
                out.push(Line::raw(""));
            }
            out.push(Line::from(Span::styled(
                rest.trim().to_owned(),
                text_style(palette).add_modifier(Modifier::BOLD),
            )));
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("> ") {
            let mut spans = vec![Span::styled("│ ", muted_style(palette))];
            spans.extend(parse_inline(rest, secondary_style(palette), palette));
            out.push(Line::from(spans));
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let mut spans = vec![Span::styled(format!("{indent}  • "), muted_style(palette))];
            spans.extend(parse_inline(rest, text_style(palette), palette));
            out.push(Line::from(spans));
            continue;
        }
        if let Some((number, rest)) = split_ordered_item(trimmed) {
            let mut spans = vec![Span::styled(
                format!("{indent}  {number} "),
                muted_style(palette),
            )];
            spans.extend(parse_inline(rest, text_style(palette), palette));
            out.push(Line::from(spans));
            continue;
        }
        out.push(Line::from(parse_inline(
            trimmed,
            text_style(palette),
            palette,
        )));
    }
    out
}

fn split_ordered_item(line: &str) -> Option<(&str, &str)> {
    let dot = line.find(". ")?;
    if dot > 0 && dot <= 4 && line[..dot].bytes().all(|b| b.is_ascii_digit()) {
        Some((&line[..=dot], &line[dot + 2..]))
    } else {
        None
    }
}

fn parse_inline(text: &str, base: Style, palette: &Palette) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut rest = text;
    let mut buf = String::new();

    let flush = |buf: &mut String, spans: &mut Vec<Span<'static>>| {
        if !buf.is_empty() {
            spans.push(Span::styled(std::mem::take(buf), base));
        }
    };

    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
        {
            flush(&mut buf, &mut spans);
            spans.push(Span::styled(
                after[..end].to_owned(),
                base.add_modifier(Modifier::BOLD),
            ));
            rest = &after[end + 2..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
        {
            flush(&mut buf, &mut spans);
            spans.push(Span::styled(
                after[..end].to_owned(),
                secondary_style(palette).add_modifier(Modifier::BOLD),
            ));
            rest = &after[end + 1..];
            continue;
        }
        if let Some(after) = rest.strip_prefix('[')
            && let Some(mid) = after.find("](")
            && let Some(close) = after[mid + 2..].find(')')
        {
            flush(&mut buf, &mut spans);
            let label = &after[..mid];
            let url = after[mid + 2..mid + 2 + close].trim();
            spans.push(Span::styled(
                label.to_owned(),
                base.add_modifier(Modifier::UNDERLINED),
            ));
            if !url.is_empty() {
                spans.push(Span::styled(format!(" ({url})"), muted_style(palette)));
            }
            rest = &after[mid + 2 + close + 1..];
            continue;
        }
        let mut chars = rest.chars();
        if let Some(ch) = chars.next() {
            buf.push(ch);
            rest = chars.as_str();
        }
    }
    flush(&mut buf, &mut spans);
    spans
}

fn render_diff(diff: &str, palette: &Palette) -> Vec<Line<'static>> {
    diff.lines()
        .map(|raw| {
            let line = clean(raw);
            let style = if line.starts_with("+++")
                || line.starts_with("---")
                || line.starts_with("diff ")
                || line.starts_with("index ")
            {
                muted_style(palette)
            } else if line.starts_with("@@") {
                secondary_style(palette).add_modifier(Modifier::BOLD)
            } else if line.starts_with('+') {
                text_style(palette).add_modifier(Modifier::BOLD)
            } else if line.starts_with('-') {
                muted_style(palette)
            } else {
                secondary_style(palette)
            };
            Line::from(Span::styled(line, style))
        })
        .collect()
}

// ---- Style and layout helpers ----------------------------------------------

/// Words wrapped to `width` cells, one string per row (an unbroken word is cut).
pub(crate) fn wrap_plain(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut current = String::new();
    for word in clean(text).split_whitespace() {
        let word_w = Span::raw(word).width();
        let cur_w = Span::raw(current.as_str()).width();
        if !current.is_empty() && cur_w + 1 + word_w > width {
            rows.push(std::mem::take(&mut current));
        }
        if word_w > width {
            for ch in word.chars() {
                if Span::raw(current.as_str()).width() + cell_width(ch) > width {
                    rows.push(std::mem::take(&mut current));
                }
                current.push(ch);
            }
            continue;
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        rows.push(current);
    }
    rows
}

pub(crate) fn text_style(palette: &Palette) -> Style {
    Style::default().fg(palette.text)
}

pub(crate) fn secondary_style(palette: &Palette) -> Style {
    Style::default().fg(palette.text_secondary)
}

pub(crate) fn muted_style(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(palette.text_muted)
    }
}

pub(crate) fn amber_style(palette: &Palette) -> Style {
    if palette.is_plain {
        Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        Style::default().fg(palette.light)
    }
}

pub(crate) fn bold(text: &str, palette: &Palette) -> Line<'static> {
    Line::from(Span::styled(
        text.to_owned(),
        text_style(palette).add_modifier(Modifier::BOLD),
    ))
}

pub(crate) fn text_line(text: impl Into<String>, palette: &Palette) -> Line<'static> {
    Line::from(Span::styled(text.into(), text_style(palette)))
}

pub(crate) fn muted_line(text: impl Into<String>, palette: &Palette) -> Line<'static> {
    Line::from(Span::styled(text.into(), muted_style(palette)))
}

pub(crate) fn field_label(label: &str, focused: bool, palette: &Palette) -> Line<'static> {
    let style = if focused {
        text_style(palette).add_modifier(Modifier::BOLD)
    } else {
        muted_style(palette)
    };
    Line::from(Span::styled(label.to_owned(), style))
}

pub(crate) fn input_value(
    value: &str,
    placeholder: &str,
    focused: bool,
    palette: &Palette,
) -> Line<'static> {
    if value.is_empty() && !focused {
        return Line::from(Span::styled(
            format!("  {placeholder}"),
            muted_style(palette),
        ));
    }
    let prefix = if focused { "> " } else { "  " };
    let cursor = if focused { "_" } else { "" };
    let style = if focused {
        text_style(palette).add_modifier(Modifier::BOLD)
    } else {
        secondary_style(palette)
    };
    Line::from(Span::styled(format!("{prefix}{value}{cursor}"), style))
}

pub(crate) fn picker_value(value: &str, focused: bool, palette: &Palette) -> Line<'static> {
    let (text, style) = if focused {
        (
            format!("▸ < {value} >"),
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED),
        )
    } else {
        (format!("  {value}"), secondary_style(palette))
    };
    Line::from(Span::styled(text, style))
}

pub(crate) fn button(label: &str, focused: bool, palette: &Palette) -> Span<'static> {
    if focused {
        Span::styled(
            format!("▸ [ {label} ]"),
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED),
        )
    } else {
        Span::styled(format!("[ {label} ]"), secondary_style(palette))
    }
}

pub(crate) fn centered(width: u16, height: u16, area: Rect) -> Rect {
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width.min(area.width), height.min(area.height))
}

pub(crate) fn inset(rect: Rect) -> Rect {
    Rect::new(
        rect.x.saturating_add(1),
        rect.y.saturating_add(1),
        rect.width.saturating_sub(2),
        rect.height.saturating_sub(2),
    )
}

/// First visible row so the selected item (`row`, `rows` tall) stays in view. Every list row is
/// one screen row, so a source row index is a screen row index.
pub(crate) fn into_view(row: usize, height: u16, rows: usize) -> u16 {
    let h = usize::from(height);
    let end = row + rows;
    if h == 0 || end <= h {
        0
    } else {
        u16::try_from(end - h).unwrap_or(u16::MAX)
    }
}

pub(crate) fn paint(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    scroll: u16,
    palette: &Palette,
) {
    paint_on(frame, area, lines, scroll, palette.page_bg);
}

pub(crate) fn paint_on(
    frame: &mut Frame,
    area: Rect,
    lines: Vec<Line<'static>>,
    scroll: u16,
    bg: Color,
) {
    let paragraph = Paragraph::new(lines)
        .style(Style::default().bg(bg))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(paragraph, area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_drops_escapes_and_hidden_marks_but_keeps_words() {
        let hostile = "ok\u{1b}]0;title\u{7}\u{1b}[31m red\u{202e}gnp\u{200b}\r\tend\u{9b}x";
        let cleaned = clean(hostile);
        assert!(!cleaned.chars().any(char::is_control));
        assert!(!cleaned.contains('\u{202e}') && !cleaned.contains('\u{200b}'));
        assert!(cleaned.starts_with("ok]0;title[31m red"));
        assert!(cleaned.contains("    end"));
    }

    #[test]
    fn fit_cuts_to_width_with_an_ellipsis() {
        assert_eq!(fit("short", 10), "short");
        assert_eq!(fit("a longer sentence", 8), "a longe…");
        assert_eq!(fit("anything", 0), "");
    }

    #[test]
    fn editor_rows_wrap_and_place_the_cursor() {
        let laid = editor_rows("abcdef\nxy", 3, 4);
        assert_eq!(laid.rows, vec!["abcd", "ef", "xy"]);
        assert_eq!((laid.cursor_row, laid.cursor_col), (0, 3));
        let end = editor_rows("abcdef\nxy", 9, 4);
        assert_eq!((end.cursor_row, end.cursor_col), (2, 2));
        // The end of a full row opens the next row, where the next character will land.
        let full = editor_rows("abcd", 4, 4);
        assert_eq!(full.rows, vec!["abcd", ""]);
        assert_eq!((full.cursor_row, full.cursor_col), (1, 0));
        // A control character is one visible cell.
        assert_eq!(editor_rows("a\u{1b}b", 3, 10).rows, vec!["a·b"]);
    }
}
