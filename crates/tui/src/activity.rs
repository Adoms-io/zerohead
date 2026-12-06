//! Activity (Milestone 7): the audit log, newest first, read only (`web/src/pages/ActivityPage.tsx`).
//! It asks `activity.list` for 50 entries and, on "load more", for 100 more each time, up to 500
//! (the server's most). Nothing here writes.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use zerohead_core::rpc::{ActivityListParams, ActivityListResult};
use zerohead_core::{Activity, Actor, CompanyId};

use crate::client::RpcClient;
use crate::memory_ui::{
    bold, clean, fit, into_view, muted_line, muted_style, paint, secondary_style, text_line,
    text_style,
};
use crate::spending_ui::paint_split;
use crate::state::{AppState, ConnectionStatus, ago_words};
use crate::theme::Palette;

pub const FIRST_PAGE: u32 = 50;
pub const MORE: u32 = 100;
pub const MAX: u32 = 500;

#[derive(Debug, Clone, Default)]
pub struct ActivityState {
    pub items: Vec<Activity>,
    /// How many the last call asked for (the one in flight, when `loading`).
    pub limit: u32,
    pub loaded: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub index: usize,
    pub latch: Option<KeyCode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityCall {
    List { company_id: CompanyId, limit: u32 },
}

#[derive(Debug, Clone)]
pub struct ActivityResult {
    pub limit: u32,
    pub result: Result<Vec<Activity>, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityEffect {
    Handled,
    Calls(Vec<ActivityCall>),
}

pub async fn execute(client: &RpcClient, call: ActivityCall) -> ActivityResult {
    let ActivityCall::List { company_id, limit } = call;
    ActivityResult {
        limit,
        result: client
            .call::<_, ActivityListResult>(
                "activity.list",
                &ActivityListParams {
                    company_id,
                    limit: Some(limit),
                },
            )
            .await
            .map(|r| r.activity)
            .map_err(crate::format_tui_error),
    }
}

impl ActivityState {
    pub fn can_load_more(&self) -> bool {
        self.loaded && self.items.len() as u32 >= self.limit && self.limit < MAX
    }

    /// What the screen needs when it opens: the first page, once.
    pub fn ensure_loaded(&mut self, company_id: &CompanyId) -> Vec<ActivityCall> {
        if self.loaded || self.loading {
            return Vec::new();
        }
        self.request(company_id, FIRST_PAGE)
    }

    fn request(&mut self, company_id: &CompanyId, limit: u32) -> Vec<ActivityCall> {
        self.loading = true;
        self.error = None;
        self.limit = limit;
        vec![ActivityCall::List {
            company_id: company_id.clone(),
            limit,
        }]
    }

    pub fn apply(&mut self, result: ActivityResult) {
        // An answer to an older request than the one in flight is dropped.
        if result.limit != self.limit {
            return;
        }
        self.loading = false;
        match result.result {
            Ok(items) => {
                self.items = items;
                self.loaded = true;
                self.error = None;
                self.index = self.index.min(self.items.len().saturating_sub(1));
            }
            Err(message) => {
                self.error = Some(if message.trim().is_empty() {
                    "Could not load activity.".into()
                } else {
                    message
                });
            }
        }
    }

    pub fn on_key(&mut self, key: KeyEvent, company_id: &CompanyId) -> Option<ActivityEffect> {
        if let Some(latched) = self.latch {
            if latched == key.code {
                return Some(ActivityEffect::Handled);
            }
            self.latch = None;
        }
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => {
                self.index = (self.index + 1).min(self.items.len().saturating_sub(1));
                Some(ActivityEffect::Handled)
            }
            KeyCode::Char('k') | KeyCode::Up => {
                self.index = self.index.saturating_sub(1);
                Some(ActivityEffect::Handled)
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.index = 0;
                Some(ActivityEffect::Handled)
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.index = self.items.len().saturating_sub(1);
                Some(ActivityEffect::Handled)
            }
            KeyCode::Char('r') => {
                if self.loading {
                    return Some(ActivityEffect::Handled);
                }
                self.latch = Some(key.code);
                let limit = self.limit.max(FIRST_PAGE);
                Some(ActivityEffect::Calls(self.request(company_id, limit)))
            }
            KeyCode::Char('L') | KeyCode::Enter => {
                if self.loading || !self.can_load_more() {
                    return Some(ActivityEffect::Handled);
                }
                self.latch = Some(key.code);
                let limit = (self.limit + MORE).min(MAX);
                Some(ActivityEffect::Calls(self.request(company_id, limit)))
            }
            _ => None,
        }
    }
}

// ---- Words -------------------------------------------------------------------

pub fn actor_label(actor: &Actor, app: &AppState) -> String {
    match actor {
        Actor::User => "You".into(),
        Actor::System => "System".into(),
        Actor::Agent(id) => app
            .company_data
            .agents
            .iter()
            .find(|a| &a.id == id)
            .map_or_else(
                || format!("Agent {}", short(id.as_str())),
                |a| clean(&a.name),
            ),
    }
}

fn short(id: &str) -> String {
    id.chars().take(8).collect()
}

/// The thing an entry is about, named as the app names it.
pub fn entity_label(entry: &Activity, app: &AppState) -> String {
    let data = &app.company_data;
    let id = entry.entity_id.as_str();
    match entry.entity_type.as_str() {
        "task" => data.tasks.iter().find(|t| t.id.as_str() == id).map_or_else(
            || format!("Task {}", short(id)),
            |t| format!("#{} {}", t.number, clean(&t.title)),
        ),
        "agent" => data
            .agents
            .iter()
            .find(|a| a.id.as_str() == id)
            .map_or_else(|| format!("Agent {}", short(id)), |a| clean(&a.name)),
        "run" => format!("Run {}", short(id)),
        "project" => data
            .projects
            .iter()
            .find(|p| p.id.as_str() == id)
            .map_or_else(|| format!("Project {}", short(id)), |p| clean(&p.name)),
        "memory" => clean(id),
        other => format!("{} {}", clean(other), short(id)),
    }
}

/// `key: value · key: value`, leaving out empty values (`formatDetails`).
pub fn format_details(details: &serde_json::Value) -> Option<String> {
    let map = details.as_object()?;
    let parts: Vec<String> = map
        .iter()
        .filter(|(_, v)| !v.is_null() && v.as_str() != Some(""))
        .map(|(k, v)| match v.as_str() {
            Some(s) => format!("{k}: {s}"),
            None => format!("{k}: {v}"),
        })
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(clean(&parts.join(" · ")))
    }
}

// ---- Drawing -----------------------------------------------------------------

pub fn keybar(app: &AppState) -> String {
    let a = &app.activity;
    if a.can_load_more() {
        "j/k Move  L Load more  r Reload".into()
    } else {
        "j/k Move  g/G Top/Bottom  r Reload".into()
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &AppState, now_ms: i64, palette: &Palette) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let width = usize::from(area.width);
    let a = &app.activity;
    let connected = matches!(app.connection, ConnectionStatus::Connected);
    if !app.company_data.loaded || (!a.loaded && a.error.is_none()) {
        let lines = if connected {
            vec![
                bold("One moment.", palette),
                Line::raw(""),
                muted_line("Loading activity.", palette),
            ]
        } else {
            vec![
                bold("Activity", palette),
                Line::raw(""),
                muted_line(
                    "Not connected to zerohead yet, so there is nothing to show.",
                    palette,
                ),
            ]
        };
        paint(frame, area, lines, 0, palette);
        return;
    }
    let mut head = vec![
        bold("Activity", palette),
        muted_line(
            fit(
                "Audit feed of actions, scheduler events and agent tool calls. Newest first.",
                width,
            ),
            palette,
        ),
    ];
    if let Some(notice) = app.status_notice.as_deref() {
        head.push(text_line(fit(&clean(notice), width), palette));
    }
    head.push(Line::raw(""));
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(error) = a.error.as_deref() {
        lines.push(text_line(
            fit(&format!("▲ {}  Press r to try again.", clean(error)), width),
            palette,
        ));
        lines.push(Line::raw(""));
    }
    if a.items.is_empty() && a.error.is_none() {
        lines.push(bold("No activity yet", palette));
        lines.push(muted_line(
            "Actions taken by you, zerohead and your agents will show up here.",
            palette,
        ));
        paint_split(frame, area, head, lines, 0, palette);
        return;
    }
    let mut selected_at = 0;
    for (i, entry) in a.items.iter().enumerate() {
        let selected = i == a.index;
        let style = if selected {
            text_style(palette).add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            text_style(palette)
        };
        let mark = if selected { "▸ " } else { "  " };
        if selected {
            selected_at = lines.len();
        }
        lines.push(Line::from(vec![Span::styled(
            fit(
                &format!(
                    "{mark}{}  {}  {}",
                    actor_label(&entry.actor, app),
                    entry.action,
                    entity_label(entry, app)
                ),
                width,
            ),
            style,
        )]));
        let mut second = ago_words(entry.created_at, now_ms);
        if let Some(details) = format_details(&entry.details) {
            second.push_str("  ·  ");
            second.push_str(&details);
        }
        lines.push(Line::from(Span::styled(
            fit(&format!("    {second}"), width),
            if selected {
                secondary_style(palette)
            } else {
                muted_style(palette)
            },
        )));
    }
    lines.push(Line::raw(""));
    lines.push(muted_line(
        if a.loading {
            "Loading more…".to_owned()
        } else if a.can_load_more() {
            format!("Showing {}.  L Load more", a.items.len())
        } else if a.limit >= MAX && a.items.len() as u32 >= MAX {
            format!("Showing the latest {MAX}, the most the server returns.")
        } else {
            format!("Showing all {}.", a.items.len())
        },
        palette,
    ));
    let body_height = area
        .height
        .saturating_sub(u16::try_from(head.len()).unwrap_or(u16::MAX));
    // On the last entry the footer line comes into view too.
    let tail = if a.index + 1 == a.items.len() { 4 } else { 2 };
    let scroll = into_view(selected_at, body_height, tail);
    paint_split(frame, area, head, lines, scroll, palette);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use zerohead_core::ActivityId;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    pub(crate) fn entry(n: usize) -> Activity {
        Activity {
            id: ActivityId::from(format!("act{n}")),
            actor: Actor::User,
            action: "task.created".into(),
            entity_type: "task".into(),
            entity_id: format!("task{n}"),
            details: serde_json::json!({"title": "Hello", "empty": ""}),
            created_at: 1_000 + n as i64,
        }
    }

    fn page(n: usize) -> Vec<Activity> {
        (0..n).map(entry).collect()
    }

    #[test]
    fn it_loads_one_page_then_more_up_to_the_most_and_sends_once_per_press() {
        let company = CompanyId::from("c1");
        let mut a = ActivityState::default();
        let calls = a.ensure_loaded(&company);
        assert_eq!(
            calls,
            vec![ActivityCall::List {
                company_id: company.clone(),
                limit: 50
            }]
        );
        assert!(a.ensure_loaded(&company).is_empty());
        // Less than a full page: nothing more to load.
        a.apply(ActivityResult {
            limit: 50,
            result: Ok(page(10)),
        });
        assert!(!a.can_load_more());
        assert_eq!(
            a.on_key(press(KeyCode::Char('L')), &company),
            Some(ActivityEffect::Handled)
        );
        // A full page: L loads 100 more, once; the held key sends nothing more.
        a.apply(ActivityResult {
            limit: 50,
            result: Ok(page(50)),
        });
        a.latch = None;
        let more = a.on_key(press(KeyCode::Char('L')), &company);
        assert_eq!(
            more,
            Some(ActivityEffect::Calls(vec![ActivityCall::List {
                company_id: company.clone(),
                limit: 150
            }]))
        );
        for _ in 0..3 {
            assert_eq!(
                a.on_key(press(KeyCode::Char('L')), &company),
                Some(ActivityEffect::Handled)
            );
        }
        // An answer for the old size is dropped; the new one lands.
        a.apply(ActivityResult {
            limit: 50,
            result: Ok(page(1)),
        });
        assert!(a.loading && a.items.len() == 50);
        a.apply(ActivityResult {
            limit: 150,
            result: Ok(page(150)),
        });
        assert!(!a.loading && a.items.len() == 150);
        // Past the most: no more to load.
        a.limit = MAX;
        a.items = page(500);
        assert!(!a.can_load_more());
    }

    #[test]
    fn a_failure_is_shown_and_r_asks_again_once() {
        let company = CompanyId::from("c1");
        let mut a = ActivityState::default();
        a.ensure_loaded(&company);
        a.apply(ActivityResult {
            limit: 50,
            result: Err("The server went away.".into()),
        });
        assert_eq!(a.error.as_deref(), Some("The server went away."));
        let again = a.on_key(press(KeyCode::Char('r')), &company);
        assert!(matches!(again, Some(ActivityEffect::Calls(_))));
        assert_eq!(
            a.on_key(press(KeyCode::Char('r')), &company),
            Some(ActivityEffect::Handled)
        );
    }

    #[test]
    fn details_leave_out_empty_values() {
        let d = serde_json::json!({"title": "Hello", "empty": "", "none": null, "n": 3});
        assert_eq!(format_details(&d).as_deref(), Some("n: 3 · title: Hello"));
        assert_eq!(format_details(&serde_json::json!({})), None);
        assert_eq!(format_details(&serde_json::json!("text")), None);
    }
}
