//! Updates (`plan/10` §6, milestone 6b): the words for the state of an update, the calls
//! (`update.status`, `update.check`, `update.apply`, `update.set_mode`) and Home's line while new
//! runs are held. The screen is Settings → Updates (`settings.rs`, `settings_ui.rs`).
//!
//! The words are the app's. An update never needs the owner, so nothing here is amber. Only a
//! computer of API level 8 has any of this; below it nothing about updates is asked or shown.

use zerohead_core::rpc::Empty;
use zerohead_core::update::{UpdateMode, UpdatePhase, UpdateSetModeParams, UpdateStatus};

use crate::client::RpcClient;
use jiff::tz::TimeZone;

use crate::state::{ago_words, date_words};

/// From this level a computer has `update.*` (`UPDATE_API_LEVEL` in the app).
pub const UPDATE_API_LEVEL: u32 = 8;

/// From this level a computer sends release notes in `UpdateStatus` and has `update.dismiss_notes`
/// (`UPDATE_NOTES_API_LEVEL` in the app).
pub const UPDATE_NOTES_API_LEVEL: u32 = 36;

/// What the terminal says when the computer stops answering while it swaps its program in (the
/// socket closing; the state line says the same with the version once the phase is known).
pub const RESTARTING: &str = "Restarting to finish the update";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCall {
    Load,
    Check,
    Apply,
    SetMode(UpdateMode),
    DismissNotes(String),
}

pub async fn execute(client: &RpcClient, call: UpdateCall) -> Result<Box<UpdateStatus>, String> {
    let answer = match call {
        UpdateCall::Load => client.call("update.status", &Empty {}).await,
        UpdateCall::Check => client.call("update.check", &Empty {}).await,
        UpdateCall::Apply => client.call("update.apply", &Empty {}).await,
        UpdateCall::SetMode(mode) => {
            client
                .call("update.set_mode", &UpdateSetModeParams { mode })
                .await
        }
        UpdateCall::DismissNotes(version) => {
            client
                .call(
                    "update.dismiss_notes",
                    &zerohead_core::update::UpdateDismissNotesParams { version },
                )
                .await
        }
    };
    answer.map(Box::new).map_err(crate::format_tui_error)
}

/// Strip ANSI escape sequences and terminal control characters line by line so untrusted release
/// notes cannot forge terminal state.
pub fn sanitize_notes_text(raw: &str) -> String {
    let stripped = strip_ansi_sequences(raw);
    stripped
        .split('\n')
        .map(|line| crate::memory_ui::clean(line.trim_end_matches('\r')))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn strip_ansi_sequences(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            match chars.peek().copied() {
                Some('[') => {
                    chars.next();
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        out.push(ch);
    }
    out
}

/// Which notes (if any) belong in Settings -> Updates right now: `(heading, entries)`.
pub fn settings_whats_new(
    status: &UpdateStatus,
    api_level: u32,
) -> Option<(String, &[zerohead_core::update::ReleaseNoteEntry])> {
    if api_level < UPDATE_NOTES_API_LEVEL {
        return None;
    }
    if let Some(notes) = status.available_notes.as_deref()
        && !notes.is_empty()
    {
        let target = status.available.as_deref().unwrap_or(&status.running);
        let title = if notes.len() > 1 {
            format!("What's new through {}", crate::memory_ui::clean(target))
        } else {
            format!("What's new in {}", crate::memory_ui::clean(target))
        };
        return Some((title, notes));
    }
    if let Some(notes) = status.installed_notes.as_deref()
        && !notes.is_empty()
    {
        let title = if notes.len() > 1 {
            format!(
                "What's new through {}",
                crate::memory_ui::clean(&status.running)
            )
        } else {
            format!("What's new in {}", crate::memory_ui::clean(&status.running))
        };
        return Some((title, notes));
    }
    None
}

/// Scrollable release-notes modal shared by Settings -> Updates and Home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotesPopup {
    pub title: String,
    pub lines: Vec<String>,
    pub scroll: usize,
    max_scroll: std::cell::Cell<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesPopupKey {
    Stay,
    Close,
}

impl NotesPopup {
    pub fn from_entries(
        title: String,
        entries: &[zerohead_core::update::ReleaseNoteEntry],
    ) -> Self {
        let lines = format_notes_lines(entries);
        let max_scroll = lines.len().saturating_sub(1);
        Self {
            title,
            lines,
            scroll: 0,
            max_scroll: std::cell::Cell::new(max_scroll),
        }
    }

    pub fn key(&mut self, key: crossterm::event::KeyEvent) -> NotesPopupKey {
        match key.code {
            crossterm::event::KeyCode::Esc
            | crossterm::event::KeyCode::Enter
            | crossterm::event::KeyCode::Char('q' | 'w') => NotesPopupKey::Close,
            crossterm::event::KeyCode::Down | crossterm::event::KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1).min(self.max_scroll.get());
                NotesPopupKey::Stay
            }
            crossterm::event::KeyCode::Up | crossterm::event::KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
                NotesPopupKey::Stay
            }
            crossterm::event::KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(10).min(self.max_scroll.get());
                NotesPopupKey::Stay
            }
            crossterm::event::KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(10);
                NotesPopupKey::Stay
            }
            _ => NotesPopupKey::Stay,
        }
    }
}

fn wrap_notes_lines(
    raw_lines: &[String],
    width: usize,
    palette: &crate::theme::Palette,
) -> Vec<ratatui::text::Line<'static>> {
    use ratatui::style::{Modifier, Style};
    use ratatui::text::Line;

    let mut wrapped = Vec::new();
    for line in raw_lines {
        let clean = crate::memory_ui::clean(line);
        let is_version_header = !clean.is_empty()
            && !clean.starts_with(' ')
            && !clean.starts_with('-')
            && !clean.starts_with('#')
            && clean.chars().next().is_some_and(|c| c.is_ascii_digit());
        let style = if is_version_header {
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text_secondary)
        };
        if clean.is_empty() {
            wrapped.push(Line::styled(String::new(), style));
            continue;
        }
        let rows = crate::memory_ui::wrap_plain(&clean, width);
        if rows.is_empty() {
            wrapped.push(Line::styled(String::new(), style));
        } else {
            for row in rows {
                wrapped.push(Line::styled(row, style));
            }
        }
    }
    wrapped
}

/// Render a release-notes popup over the current screen using theme tokens only.
pub(crate) fn render_notes_popup(
    frame: &mut ratatui::Frame,
    popup: &NotesPopup,
    palette: &crate::theme::Palette,
) {
    use ratatui::widgets::Clear;

    let area = frame.area();
    if area.width < 12 || area.height < 6 {
        return;
    }
    let width = area.width.saturating_sub(4).clamp(20, 78);
    let height = area.height.saturating_sub(4).clamp(8, 26);
    let box_area = crate::memory_ui::centered(width, height, area);
    frame.render_widget(Clear, box_area);
    let title = format!(" {} (Esc Close) ", crate::memory_ui::clean(&popup.title));
    let block = crate::memory_ui::popup_block(title, palette);
    let inner = crate::memory_ui::inset(block.inner(box_area));
    frame.render_widget(block, box_area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let lines = wrap_notes_lines(&popup.lines, usize::from(inner.width), palette);
    let max_scroll = lines.len().saturating_sub(usize::from(inner.height));
    popup.max_scroll.set(max_scroll);
    let scroll = u16::try_from(popup.scroll.min(max_scroll)).unwrap_or(u16::MAX);
    crate::memory_ui::paint_on(frame, inner, lines, scroll, palette.raised_bg);
}

/// Format release notes entries as clean lines for a scrollable TUI popup.
pub fn format_notes_lines(entries: &[zerohead_core::update::ReleaseNoteEntry]) -> Vec<String> {
    let mut lines = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        if idx > 0 {
            lines.push(String::new());
        }
        let version = crate::memory_ui::clean(&entry.version);
        let date = entry
            .date
            .as_deref()
            .map(crate::memory_ui::clean)
            .filter(|d| !d.is_empty());
        if let Some(date) = date {
            lines.push(format!("{version} ({date})"));
        } else {
            lines.push(version);
        }
        let body = sanitize_notes_text(&entry.notes);
        for line in body.lines() {
            lines.push(line.to_string());
        }
    }
    if entries.len() >= 10 {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push("Earlier releases omitted.".to_string());
    }
    lines
}

/// Compact preview of pending release notes for the Update confirmation dialog.
pub fn confirm_notes_preview(
    entries: &[zerohead_core::update::ReleaseNoteEntry],
    max_lines: usize,
) -> Option<String> {
    if entries.is_empty() || max_lines == 0 {
        return None;
    }
    let all = format_notes_lines(entries);
    let non_empty: Vec<&str> = all
        .iter()
        .map(String::as_str)
        .filter(|l| !l.trim().is_empty())
        .collect();
    if non_empty.is_empty() {
        return None;
    }
    let truncated = non_empty.len() > max_lines;
    let mut preview: Vec<String> = non_empty
        .into_iter()
        .take(max_lines)
        .map(|l| crate::ui::truncate(l, 72))
        .collect();
    if truncated {
        preview.push("… (press w before updating to read all)".to_string());
    }
    Some(preview.join("\n"))
}

/// Whether Home should show the quiet post-update `"Updated to …"` banner.
pub fn should_show_home_whats_new(
    status: &UpdateStatus,
    api_level: u32,
    remote_dismissed_version: Option<&str>,
) -> bool {
    if api_level < UPDATE_NOTES_API_LEVEL {
        return false;
    }
    if !matches!(status.phase, UpdatePhase::Done { .. } | UpdatePhase::Idle) {
        return false;
    }
    if status.whats_new_unseen != Some(true) {
        return false;
    }
    if remote_dismissed_version == Some(status.running.as_str()) {
        return false;
    }
    status
        .installed_notes
        .as_deref()
        .is_some_and(|notes| !notes.is_empty())
}

#[cfg(test)]
mod changelog_tests {
    use super::*;
    use zerohead_core::update::ReleaseNoteEntry;

    #[test]
    fn sanitize_strips_ansi_and_control_characters() {
        let dirty = "\x1b[31mRed\x1b[0m\tline\r\nNext\x07line\x1b]0;evil\x07!";
        let clean = sanitize_notes_text(dirty);
        assert!(!clean.contains('\x1b'));
        assert!(!clean.contains('\x07'));
        assert!(!clean.contains('\r'));
        assert_eq!(clean, "Red    line\nNextline!");
    }

    #[test]
    fn home_banner_visibility_gates_on_level_unseen_notes_and_remote_dismiss() {
        let mut s = crate::updates::sample::status();
        assert!(!should_show_home_whats_new(&s, 36, None));

        s.whats_new_unseen = Some(true);
        s.installed_notes = Some(vec![ReleaseNoteEntry {
            version: "0.14.0".into(),
            date: Some("2026-12-10".into()),
            notes: "- Added fallback".into(),
        }]);
        assert!(!should_show_home_whats_new(&s, 34, None));
        assert!(should_show_home_whats_new(&s, 36, None));
        assert!(!should_show_home_whats_new(&s, 36, Some(&s.running)));

        s.phase = UpdatePhase::Trial {
            version: "0.14.0".into(),
        };
        assert!(!should_show_home_whats_new(&s, 36, None));
        s.phase = UpdatePhase::Done {
            version: "0.14.0".into(),
        };
        assert!(should_show_home_whats_new(&s, 36, None));
    }

    #[test]
    fn format_notes_appends_earlier_releases_omitted_at_ten_entries() {
        let ten: Vec<ReleaseNoteEntry> = (0..10)
            .map(|i| ReleaseNoteEntry {
                version: format!("0.{}.0", 10 - i),
                date: None,
                notes: format!("- Item {i}"),
            })
            .collect();
        assert_eq!(
            format_notes_lines(&ten).last().map(String::as_str),
            Some("Earlier releases omitted.")
        );
        assert!(
            !format_notes_lines(&ten[..2])
                .iter()
                .any(|l| l == "Earlier releases omitted.")
        );
    }

    #[test]
    fn notes_popup_wraps_long_lines_and_scrolls_to_bottom() {
        use crossterm::event::{KeyCode, KeyEvent};
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let long_bullet = format!(
            "- {} TAIL_MARKER",
            std::iter::repeat_n("word", 60)
                .collect::<Vec<_>>()
                .join(" ")
        );
        let entries = vec![ReleaseNoteEntry {
            version: "0.15.0".into(),
            date: Some("2026-12-11".into()),
            notes: long_bullet,
        }];
        let mut popup = NotesPopup::from_entries("What's new in 0.15.0".into(), &entries);
        // Only 2 logical lines (header + 1 long bullet).
        assert_eq!(popup.lines.len(), 2);

        let palette = crate::theme::Palette::for_state(crate::theme::ColorMode::Plain, None);
        let mut terminal = Terminal::new(TestBackend::new(40, 12)).expect("terminal");
        let render_text = |term: &mut Terminal<TestBackend>, p: &NotesPopup| -> String {
            term.draw(|frame| render_notes_popup(frame, p, &palette))
                .expect("draw");
            let buf = term.backend().buffer();
            (0..buf.area.height)
                .map(|y| {
                    (0..buf.area.width)
                        .map(|x| buf[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
                .join("\n")
        };

        let first = render_text(&mut terminal, &popup);
        assert!(!first.contains("TAIL_MARKER"), "tail should be below fold");
        assert!(
            popup.max_scroll.get() > popup.lines.len(),
            "wrapped visual scroll limit ({}) should exceed logical line count ({})",
            popup.max_scroll.get(),
            popup.lines.len()
        );

        for _ in 0..popup.max_scroll.get() {
            popup.key(KeyEvent::from(KeyCode::Down));
        }
        let bottom = render_text(&mut terminal, &popup);
        assert!(
            bottom.contains("TAIL_MARKER"),
            "scrolling to bottom must reach wrapped tail:\n{bottom}"
        );
    }

    #[test]
    fn confirm_preview_truncates_and_adds_hint() {
        let entries = vec![ReleaseNoteEntry {
            version: "0.15.0".into(),
            date: Some("2026-12-11".into()),
            notes: "- One\n- Two\n- Three\n- Four\n- Five\n- Six\n- Seven".into(),
        }];
        let preview = confirm_notes_preview(&entries, 4).expect("preview");
        assert!(preview.contains("0.15.0 (2026-12-11)"));
        assert!(preview.contains("press w before updating"));
    }
}

/// Whether an update is going: it is not the owner's moment to check, change the mode or press
/// Update again (the computer refuses).
pub fn in_progress(status: &UpdateStatus) -> bool {
    status.phase.is_in_progress()
}

pub fn mode_words(mode: UpdateMode) -> &'static str {
    match mode {
        UpdateMode::Off => "Off",
        UpdateMode::Notify => "Notify",
        UpdateMode::Auto => "Automatic",
    }
}

pub fn mode_help(mode: UpdateMode) -> &'static str {
    match mode {
        UpdateMode::Off => "Checks and updates only when you ask.",
        UpdateMode::Notify => "Checks every day; updates only when you press Update now.",
        UpdateMode::Auto => "Checks every day and updates by itself, between runs.",
    }
}

fn runs(n: u32) -> String {
    if n == 1 {
        "1 run".into()
    } else {
        format!("{n} runs")
    }
}

/// The one line of state: what an update is doing, or what the last check found. The sentences
/// are the app's (`updateLine` in `web/src/lib/updates.ts`), phase for phase.
pub fn state_line(status: &UpdateStatus, now_ms: i64, zone: &TimeZone) -> String {
    match &status.phase {
        UpdatePhase::Checking => "Checking for a new version.".into(),
        UpdatePhase::Downloading { version } => format!("Downloading {version}."),
        UpdatePhase::Waiting { version } if status.runs_going > 0 => format!(
            "Updating to {version}: waiting for {} to end.",
            runs(status.runs_going)
        ),
        UpdatePhase::Waiting { version } => {
            format!("Updating to {version}: no run is going, so it starts now.")
        }
        UpdatePhase::Ready { version } => status
            .detail
            .clone()
            .unwrap_or_else(|| format!("Updating to {version}: getting ready to restart.")),
        UpdatePhase::Restarting { version } => status
            .detail
            .clone()
            .unwrap_or_else(|| format!("Restarting to finish the update to {version}.")),
        UpdatePhase::Trial { .. } => format!(
            "zerohead {} has just started. Runs begin again in a moment.",
            status.running
        ),
        UpdatePhase::Done { .. } | UpdatePhase::Idle => idle_line(status, now_ms, zone),
    }
}

fn idle_line(status: &UpdateStatus, now_ms: i64, zone: &TimeZone) -> String {
    let result = status.result.as_deref().map(str::trim).unwrap_or("");
    if let Some(version) = status.available.as_deref() {
        // A version that did not finish is still offered, and the computer's own sentence (with
        // its date) says what happened, as in the app.
        if result == format!("The update to {version} did not finish.") {
            return dated(result, status.finished_at, zone);
        }
        return format!("{version} is available.");
    }
    let running = &status.running;
    if result.is_empty() {
        // Nothing has checked: a build from source, Off mode, or a release's first minutes.
        return format!("zerohead {running}. Not checked yet.");
    }
    if result == "Up to date." {
        let when = status
            .checked_at
            .map(|at| format!(", checked {}", ago_words(at, now_ms)))
            .unwrap_or_default();
        let failing = status
            .last_error
            .as_deref()
            .map(|error| format!(" Checks have been failing: {error}"))
            .unwrap_or_default();
        return format!("zerohead {running}. Up to date{when}.{failing}");
    }
    // "Updated to 0.2.0.", "0.2.0 did not start, so zerohead went back to 0.1.4.", "The update to
    // 0.2.0 did not finish.", or why a check could not be made: the computer's own words. The
    // first three are the end of an update and get its date when the computer knows it, as the
    // app's `withDate` does.
    dated(result, status.finished_at, zone)
}

/// "Updated to 0.2.0." becomes "Updated to 0.2.0 on 6 Dec."; any other words get the date in
/// front ("6 Dec: …"), so it is never glued to a path or a version. With no time the words stay.
/// The app's `withDate` keeps the same rule.
fn dated(sentence: &str, finished_at: Option<i64>, zone: &TimeZone) -> String {
    let Some(at) = finished_at else {
        return sentence.to_owned();
    };
    let date = date_words(at, zone);
    match sentence
        .strip_suffix('.')
        .filter(|words| is_short_end(words))
    {
        Some(words) => format!("{words} on {date}."),
        None => format!("{date}: {sentence}"),
    }
}

/// The short sentences that end an update (without their full stop): "Updated to X", "X did not
/// start, so zerohead went back to Y", "The update to X did not finish".
fn is_short_end(words: &str) -> bool {
    let one_word = |part: &str| !part.is_empty() && !part.contains(char::is_whitespace);
    words.strip_prefix("Updated to ").is_some_and(one_word)
        || words
            .strip_prefix("The update to ")
            .and_then(|rest| rest.strip_suffix(" did not finish"))
            .is_some_and(one_word)
        || words
            .split_once(" did not start, so zerohead went back to ")
            .is_some_and(|(from, to)| one_word(from) && one_word(to))
}

/// Home's line while new runs are held for an update (`plan/10` §5), phase for phase as the app's
/// `holdSentence`: while the update waits for the runs going, while zerohead restarts, and in the
/// new version's first moments. Nothing otherwise.
pub fn holding_words(status: &UpdateStatus) -> Option<String> {
    match &status.phase {
        UpdatePhase::Waiting { .. } => {
            let mut words = String::from("Holding new runs to update zerohead.");
            match status.runs_going {
                0 => {}
                1 => words.push_str(" 1 run is still going."),
                n => words.push_str(&format!(" {n} runs are still going.")),
            }
            Some(words)
        }
        UpdatePhase::Restarting { .. } => {
            Some("Holding new runs while zerohead restarts to update.".into())
        }
        UpdatePhase::Trial { .. } => Some(format!(
            "zerohead {} has just started. New runs begin again in a moment.",
            status.running
        )),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod sample {
    use super::*;

    pub fn status() -> UpdateStatus {
        UpdateStatus {
            mode: UpdateMode::Notify,
            running: "0.1.4".into(),
            available: Some("0.2.0".into()),
            available_notes: None,
            installed_notes: None,
            whats_new_unseen: None,
            phase: UpdatePhase::Idle,
            runs_going: 0,
            checked_at: Some(1_000_000),
            result: Some("0.2.0 is available.".into()),
            finished_at: None,
            last_error: None,
            detail: None,
            can_update: true,
            why_not: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::tz::{Offset, TimeZone};

    const NOW: i64 = 1_000_000 + 2 * 3_600_000;
    const UTC: TimeZone = TimeZone::UTC;
    /// 2026-12-06 20:00 UTC, which is already 7 Dec at +10.
    const ENDED: i64 = 1_796_587_200_000;

    fn with(change: impl FnOnce(&mut UpdateStatus)) -> UpdateStatus {
        let mut status = sample::status();
        change(&mut status);
        status
    }

    /// The same sentences as the app's `updateLine` (`web/src/lib/updates.ts`), phase by phase.
    #[test]
    fn every_phase_has_its_words() {
        let phase = |status: &mut UpdateStatus, f: fn(String) -> UpdatePhase| {
            status.phase = f("0.2.0".into());
        };
        let up_to_date = with(|s| {
            s.available = None;
            s.result = Some("Up to date.".into());
        });
        assert_eq!(
            state_line(&up_to_date, NOW, &UTC),
            "zerohead 0.1.4. Up to date, checked 2 hours ago."
        );
        let failing = with(|s| {
            s.available = None;
            s.result = Some("Up to date.".into());
            s.last_error = Some("Could not reach zerohead.app.".into());
        });
        assert_eq!(
            state_line(&failing, NOW, &UTC),
            "zerohead 0.1.4. Up to date, checked 2 hours ago. Checks have been failing: Could not reach zerohead.app."
        );
        let never = with(|s| {
            s.available = None;
            s.checked_at = None;
            s.result = None;
        });
        assert_eq!(
            state_line(&never, NOW, &UTC),
            "zerohead 0.1.4. Not checked yet."
        );
        assert_eq!(
            state_line(&sample::status(), NOW, &UTC),
            "0.2.0 is available."
        );
        let checking = with(|s| s.phase = UpdatePhase::Checking);
        assert_eq!(
            state_line(&checking, NOW, &UTC),
            "Checking for a new version."
        );
        let downloading = with(|s| phase(s, |version| UpdatePhase::Downloading { version }));
        assert_eq!(state_line(&downloading, NOW, &UTC), "Downloading 0.2.0.");
        let waiting = |n| {
            with(|s| {
                phase(s, |version| UpdatePhase::Waiting { version });
                s.runs_going = n;
            })
        };
        assert_eq!(
            state_line(&waiting(1), NOW, &UTC),
            "Updating to 0.2.0: waiting for 1 run to end."
        );
        assert_eq!(
            state_line(&waiting(3), NOW, &UTC),
            "Updating to 0.2.0: waiting for 3 runs to end."
        );
        assert_eq!(
            state_line(&waiting(0), NOW, &UTC),
            "Updating to 0.2.0: no run is going, so it starts now."
        );
        let ready = with(|s| phase(s, |version| UpdatePhase::Ready { version }));
        assert_eq!(
            state_line(&ready, NOW, &UTC),
            "Updating to 0.2.0: getting ready to restart."
        );
        let ready_says = with(|s| {
            phase(s, |version| UpdatePhase::Ready { version });
            s.detail = Some("Downloaded and checked.".into());
        });
        assert_eq!(
            state_line(&ready_says, NOW, &UTC),
            "Downloaded and checked."
        );
        let restarting = with(|s| phase(s, |version| UpdatePhase::Restarting { version }));
        assert_eq!(
            state_line(&restarting, NOW, &UTC),
            "Restarting to finish the update to 0.2.0."
        );
        let restarting_says = with(|s| {
            phase(s, |version| UpdatePhase::Restarting { version });
            s.detail = Some("The computer's own words.".into());
        });
        assert_eq!(
            state_line(&restarting_says, NOW, &UTC),
            "The computer's own words."
        );
        let trial = with(|s| {
            s.running = "0.2.0".into();
            phase(s, |version| UpdatePhase::Trial { version });
        });
        assert_eq!(
            state_line(&trial, NOW, &UTC),
            "zerohead 0.2.0 has just started. Runs begin again in a moment."
        );
        let done = with(|s| {
            s.running = "0.2.0".into();
            s.available = None;
            s.result = Some("Updated to 0.2.0.".into());
            phase(s, |version| UpdatePhase::Done { version });
        });
        assert_eq!(state_line(&done, NOW, &UTC), "Updated to 0.2.0.");
        // The next check's answer replaces a finished update's.
        let checked_after = with(|s| {
            s.running = "0.2.0".into();
            s.available = None;
            s.checked_at = Some(NOW - 60_000);
            s.result = Some("Up to date.".into());
            phase(s, |version| UpdatePhase::Done { version });
        });
        assert_eq!(
            state_line(&checked_after, NOW, &UTC),
            "zerohead 0.2.0. Up to date, checked 1 minute ago."
        );
        let went_back = with(|s| {
            s.available = None;
            s.result = Some("0.2.0 did not start, so zerohead went back to 0.1.4.".into());
        });
        assert_eq!(
            state_line(&went_back, NOW, &UTC),
            "0.2.0 did not start, so zerohead went back to 0.1.4."
        );
        let unfinished = with(|s| {
            s.available = None;
            s.result = Some("The update to 0.2.0 did not finish.".into());
        });
        assert_eq!(
            state_line(&unfinished, NOW, &UTC),
            "The update to 0.2.0 did not finish."
        );
    }

    #[test]
    fn only_the_waiting_phase_holds_runs() {
        let waiting = |n| {
            with(|s| {
                s.phase = UpdatePhase::Waiting {
                    version: "0.2.0".into(),
                };
                s.runs_going = n;
            })
        };
        assert_eq!(
            holding_words(&waiting(1)).as_deref(),
            Some("Holding new runs to update zerohead. 1 run is still going.")
        );
        assert_eq!(
            holding_words(&waiting(2)).as_deref(),
            Some("Holding new runs to update zerohead. 2 runs are still going.")
        );
        assert_eq!(
            holding_words(&waiting(0)).as_deref(),
            Some("Holding new runs to update zerohead.")
        );
        assert_eq!(holding_words(&sample::status()), None);
        let downloading = with(|s| {
            s.phase = UpdatePhase::Downloading {
                version: "0.2.0".into(),
            }
        });
        assert_eq!(holding_words(&downloading), None);
    }

    #[test]
    fn the_end_of_an_update_says_its_date_in_the_devices_time_and_never_on_a_check() {
        let ended = |result: &str, available: Option<&str>| {
            with(|s| {
                s.available = available.map(Into::into);
                s.result = Some(result.into());
                s.finished_at = Some(ENDED);
            })
        };
        let plus_ten = TimeZone::fixed(Offset::from_hours(10).unwrap());
        let done = ended("Updated to 0.2.0.", None);
        assert_eq!(state_line(&done, NOW, &UTC), "Updated to 0.2.0 on 6 Dec.");
        assert_eq!(
            state_line(&done, NOW, &plus_ten),
            "Updated to 0.2.0 on 7 Dec.",
            "the device's own day"
        );
        assert_eq!(
            state_line(
                &ended("0.2.0 did not start, so zerohead went back to 0.1.4.", None),
                NOW,
                &UTC
            ),
            "0.2.0 did not start, so zerohead went back to 0.1.4 on 6 Dec."
        );
        assert_eq!(
            state_line(
                &ended("The update to 0.2.0 did not finish.", Some("0.2.0")),
                NOW,
                &UTC
            ),
            "The update to 0.2.0 did not finish on 6 Dec."
        );
        // Any other words get the date in front, never glued to a path or a version.
        for (words, said) in [
            (
                "The update to 0.2.0 did not start (no such file). zerohead is still 0.1.4.",
                "6 Dec: The update to 0.2.0 did not start (no such file). zerohead is still 0.1.4.",
            ),
            (
                "0.2.0 did not start, and zerohead could not go back to 0.1.4 (disk full). The old \
                 program is /opt/z/.zerohead.previous and a copy of the data is in \
                 /opt/z/updates/0.1.4.",
                "6 Dec: 0.2.0 did not start, and zerohead could not go back to 0.1.4 (disk full). \
                 The old program is /opt/z/.zerohead.previous and a copy of the data is in \
                 /opt/z/updates/0.1.4.",
            ),
            (
                "The download of 0.2.0 is not signed by zerohead, so nothing was changed.",
                "6 Dec: The download of 0.2.0 is not signed by zerohead, so nothing was changed.",
            ),
        ] {
            assert_eq!(state_line(&ended(words, None), NOW, &UTC), said);
        }
        // An older computer sends no time: the words stand as they are.
        let older = with(|s| {
            s.available = None;
            s.result = Some("Updated to 0.2.0.".into());
        });
        assert_eq!(state_line(&older, NOW, &UTC), "Updated to 0.2.0.");
        // A check's words never carry it.
        let check = with(|s| {
            s.available = None;
            s.result = Some("Up to date.".into());
            s.checked_at = Some(NOW - 60_000);
            s.finished_at = Some(ENDED);
        });
        assert_eq!(
            state_line(&check, NOW, &UTC),
            "zerohead 0.1.4. Up to date, checked 1 minute ago."
        );
    }

    /// Home says the same as the app's `holdSentence`: while new runs wait for the ones going,
    /// while zerohead restarts, and in the new version's first moments; nothing otherwise.
    #[test]
    fn home_follows_the_phases_that_hold_new_runs() {
        let in_phase = |phase: UpdatePhase| {
            with(|s| {
                s.running = "0.2.0".into();
                s.phase = phase;
            })
        };
        let v = || "0.2.0".to_owned();
        assert_eq!(
            holding_words(&in_phase(UpdatePhase::Restarting { version: v() })).as_deref(),
            Some("Holding new runs while zerohead restarts to update.")
        );
        assert_eq!(
            holding_words(&in_phase(UpdatePhase::Trial { version: v() })).as_deref(),
            Some("zerohead 0.2.0 has just started. New runs begin again in a moment.")
        );
        for quiet in [
            UpdatePhase::Idle,
            UpdatePhase::Checking,
            UpdatePhase::Downloading { version: v() },
            UpdatePhase::Ready { version: v() },
            UpdatePhase::Done { version: v() },
        ] {
            assert_eq!(holding_words(&in_phase(quiet.clone())), None, "{quiet:?}");
        }
    }
}
