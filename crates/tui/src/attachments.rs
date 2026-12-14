//! Agent media attachments in the terminal UI (`plan/44`, API level 44):
//! - ANSI / control-character / BiDi sanitization for titles, captions, URLs, and paths
//! - Scannable single-line summaries beneath task, assistant, and standalone chat turns
//! - `v` overlay to inspect attachments and open local files or links in the OS viewer

use std::path::Path;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use zerohead_core::{Attachment, AttachmentKind};

use crate::theme;

/// From this level the computer supports `attachments.list`, `standalone_chat.attachments`,
/// and attachment live events (`plan/44`).
pub const ATTACHMENTS_API_LEVEL: u32 = 44;

/// Returns true for Unicode BiDi override, isolate, and directional mark characters.
fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{202A}'..='\u{202E}'
            | '\u{2066}'..='\u{2069}'
            | '\u{200E}'
            | '\u{200F}'
            | '\u{061C}'
    )
}

/// Consumes a string-terminated escape sequence (DCS/APC/PM/SOS or OSC) until ST (`ESC \`)
/// or (when `allow_bel` is true) BEL (`\x07`).
fn consume_st_terminated(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, allow_bel: bool) {
    while let Some(ch) = chars.next() {
        if allow_bel && ch == '\x07' {
            break;
        }
        if ch == '\x1b' && chars.peek() == Some(&'\\') {
            chars.next();
            break;
        }
    }
}

/// Strips ANSI CSI/OSC/DCS/APC/PM/SOS escape sequences, Unicode BiDi controls, and ASCII/Unicode
/// control characters so untrusted attachment metadata can never manipulate the terminal.
pub fn sanitize_terminal_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if let Some(&next) = chars.peek() {
                chars.next();
                match next {
                    '[' => {
                        for ch in chars.by_ref() {
                            if ('@'..='~').contains(&ch) {
                                break;
                            }
                        }
                    }
                    ']' => {
                        consume_st_terminated(&mut chars, true);
                    }
                    'P' | '_' | '^' | 'X' => {
                        consume_st_terminated(&mut chars, false);
                    }
                    _ => {}
                }
            }
            continue;
        }
        if is_bidi_control(c) {
            continue;
        }
        if c.is_control() {
            if c == '\n' || c == '\t' {
                out.push(' ');
            }
            continue;
        }
        out.push(c);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Formats a byte count cleanly for terminal display.
pub fn format_bytes(bytes: Option<u64>) -> String {
    let Some(n) = bytes else {
        return String::new();
    };
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{} KB", (n + 512) / 1024)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

/// Formats one compact attachment summary line for Tasks, Assistants, or Standalone Chat.
pub fn format_summary_line(att: &Attachment) -> String {
    let tag = match att.kind {
        AttachmentKind::Image => "[Image]",
        AttachmentKind::Video => "[Video]",
        AttachmentKind::Link => "[Link]",
    };
    let title = sanitize_terminal_text(&att.title);
    let mut line = format!("{tag} {title}");
    if att.kind == AttachmentKind::Link {
        if let Some(ref url) = att.url {
            let clean_url = sanitize_terminal_text(url);
            let host = extract_host(&clean_url);
            if !host.is_empty() {
                line.push_str(&format!(" — {host}"));
            }
        }
    } else {
        let size = format_bytes(att.bytes);
        if !size.is_empty() {
            line.push_str(&format!(" ({size})"));
        }
    }
    if let Some(ref caption) = att.caption {
        let cap = sanitize_terminal_text(caption);
        if !cap.is_empty() {
            let short: String = cap.chars().take(80).collect();
            line.push_str(&format!(" — {short}"));
        }
    }
    line
}

fn extract_host(url: &str) -> String {
    let without_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_owned()
}

/// State of the TUI `v` Attachments overlay.
#[derive(Debug, Clone, Default)]
pub struct AttachmentOverlay {
    pub open: bool,
    pub selected: usize,
    pub notice: Option<String>,
}

impl AttachmentOverlay {
    pub fn toggle(&mut self, count: usize) {
        if self.open {
            self.open = false;
            self.notice = None;
        } else if count > 0 {
            self.open = true;
            self.selected = 0;
            self.notice = None;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.notice = None;
    }

    /// Clamps selection when the attachment list shrinks while the overlay is open, closing if empty.
    pub fn clamp_selection(&mut self, len: usize) {
        if len == 0 {
            self.close();
        } else if self.selected >= len {
            self.selected = len - 1;
        }
    }

    /// Handles a key event while the overlay is open. Returns `true` if consumed.
    pub fn on_key(&mut self, key: KeyEvent, attachments: &[Attachment], is_remote: bool) -> bool {
        if !self.open {
            return false;
        }
        self.clamp_selection(attachments.len());
        if !self.open {
            return false;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('v') | KeyCode::Char('q') => {
                self.close();
                true
            }
            KeyCode::Up | KeyCode::Char('k') => {
                if self.selected > 0 {
                    self.selected -= 1;
                }
                self.notice = None;
                true
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if !attachments.is_empty() && self.selected + 1 < attachments.len() {
                    self.selected += 1;
                }
                self.notice = None;
                true
            }
            KeyCode::Char('o') | KeyCode::Enter => {
                if let Some(att) = attachments.get(self.selected) {
                    self.notice = Some(open_attachment(att, is_remote));
                }
                true
            }
            _ => true,
        }
    }
}

fn open_attachment(att: &Attachment, is_remote: bool) -> String {
    if att.kind == AttachmentKind::Link {
        let Some(ref url) = att.url else {
            return "No URL on this link attachment.".to_owned();
        };
        return match spawn_os_open(url, true) {
            Ok(opened) => format!("Opened {}", sanitize_terminal_text(&opened)),
            Err(err) => format!("Could not open link: {err}"),
        };
    }

    if is_remote {
        return "Viewing a remote computer: open the web app to preview remote media.".to_owned();
    }
    let Some(ref path) = att.local_path else {
        return "Local file path is unavailable for this attachment.".to_owned();
    };
    match spawn_os_open(path, false) {
        Ok(opened) => format!("Opened {}", sanitize_terminal_text(&opened)),
        Err(err) => format!("Could not open file: {err}"),
    }
}

/// Validates a URL or local file path before passing it to the OS launcher.
fn validate_open_target(raw: &str, is_link: bool) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("target is empty".to_owned());
    }
    if trimmed
        .chars()
        .any(|c| c.is_control() || is_bidi_control(c))
    {
        return Err("target contains control characters".to_owned());
    }
    if trimmed.starts_with('-') {
        return Err("target must not start with `-`".to_owned());
    }
    if is_link {
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return Err("only http:// and https:// links can be opened".to_owned());
        }
        if trimmed.chars().any(char::is_whitespace) {
            return Err("link URL must not contain whitespace".to_owned());
        }
        return Ok(trimmed.to_owned());
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err("file path must be absolute".to_owned());
    }
    Ok(trimmed.to_owned())
}

/// Builds the OS launcher `Command` without invoking a shell parser on untrusted targets.
fn build_os_open_command(
    raw: &str,
    is_link: bool,
) -> Result<(std::process::Command, String), String> {
    let target = validate_open_target(raw, is_link)?;
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.args(["--", &target]);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        // Pass the target strictly via an environment variable so neither cmd.exe nor PowerShell
        // ever parses metacharacters in untrusted URLs or file paths.
        let mut c = std::process::Command::new("powershell.exe");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Process -FilePath $env:ZEROHEAD_OPEN_TARGET",
        ]);
        c.env("ZEROHEAD_OPEN_TARGET", &target);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(&target);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    Ok((cmd, target))
}

fn spawn_os_open(target: &str, is_link: bool) -> Result<String, String> {
    let (mut cmd, validated) = build_os_open_command(target, is_link)?;
    cmd.spawn().map_err(|e| e.to_string())?;
    Ok(validated)
}

/// Renders the Attachments overlay popup centered in `area`.
pub fn draw_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    overlay: &AttachmentOverlay,
    attachments: &[Attachment],
    is_remote: bool,
    palette: &theme::Palette,
) {
    if !overlay.open || area.width < 4 || area.height < 3 {
        return;
    }
    let width = area.width.min(78);
    let height = area.height.min(20);
    let popup = Rect {
        x: area.x + area.width.saturating_sub(width) / 2,
        y: area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, popup);
    let block = Block::default()
        .title(" Attachments (j/k move · o open · Esc close) ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(palette.line));
    let inner = block.inner(popup);
    frame.render_widget(block, popup);

    let selected_idx = overlay.selected.min(attachments.len().saturating_sub(1));
    let mut lines: Vec<Line<'static>> = Vec::new();
    for (idx, att) in attachments.iter().enumerate() {
        let selected = idx == selected_idx;
        let prefix = if selected { "▸ " } else { "  " };
        let summary = format_summary_line(att);
        let style = if selected {
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text_muted)
        };
        lines.push(Line::from(Span::styled(
            format!("{prefix}{summary}"),
            style,
        )));
        if selected {
            if att.kind == AttachmentKind::Link {
                if let Some(ref url) = att.url {
                    lines.push(Line::from(Span::styled(
                        format!("    {}", sanitize_terminal_text(url)),
                        Style::default().fg(palette.text_secondary),
                    )));
                }
            } else if is_remote {
                lines.push(Line::from(Span::styled(
                    "    Remote attachment — open in web app to preview",
                    Style::default().fg(palette.text_muted),
                )));
            } else if let Some(ref path) = att.local_path {
                lines.push(Line::from(Span::styled(
                    format!("    {}", sanitize_terminal_text(path)),
                    Style::default().fg(palette.text_muted),
                )));
            }
        }
    }
    if let Some(ref notice) = overlay.notice {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            sanitize_terminal_text(notice),
            Style::default().fg(palette.light),
        )));
    }

    let para = Paragraph::new(lines).wrap(Wrap { trim: true });
    frame.render_widget(para, inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::AttachmentId;

    #[test]
    fn sanitizes_ansi_escapes_bidi_and_control_chars() {
        let dirty = "\x1b[31mEvil\x1b[0m\x1b]0;title\\still-title\x1b\\\x1bPignored-dcs\x1b\\\x1b_ignored-apc\x1b\\\r\n\u{202E}Chart\t2026\u{2066}";
        assert_eq!(sanitize_terminal_text(dirty), "Evil Chart 2026");
    }

    #[test]
    fn launcher_validates_targets_and_rejects_unsafe_inputs() {
        assert!(build_os_open_command("https://example.com/docs?a=1&b=2", true).is_ok());
        assert!(build_os_open_command("-flag", true).is_err());
        assert!(build_os_open_command("javascript:alert(1)", true).is_err());
        assert!(build_os_open_command("https://example.com/\nwhoami", true).is_err());
        assert!(build_os_open_command("https://example.com/\u{202E}spoof", true).is_err());
        assert!(build_os_open_command("relative/file.png", false).is_err());
        assert!(build_os_open_command("-weird", false).is_err());
        #[cfg(unix)]
        assert!(build_os_open_command("/tmp/chart.png", false).is_ok());
    }

    #[test]
    fn draw_overlay_handles_narrow_terminal_without_panicking() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let backend = TestBackend::new(28, 7);
        let mut terminal = Terminal::new(backend).unwrap();
        let palette = theme::Palette::for_state(theme::ColorMode::TrueColor, None);
        let overlay = AttachmentOverlay {
            open: true,
            selected: 5, // out-of-bounds selection clamped cleanly
            notice: Some("Opened /tmp/a1.png".into()),
        };
        let attachments = vec![Attachment {
            id: AttachmentId::from("a1"),
            task_id: None,
            run_id: None,
            comment_id: None,
            agent_id: None,
            chat_id: None,
            message_id: None,
            kind: AttachmentKind::Image,
            title: "Chart".into(),
            caption: None,
            mime_type: Some("image/png".into()),
            bytes: Some(2048),
            url: None,
            local_path: Some("/tmp/a1.png".into()),
            created_at: 1,
        }];
        terminal
            .draw(|frame| {
                draw_overlay(frame, frame.area(), &overlay, &attachments, false, &palette);
            })
            .unwrap();
    }

    #[test]
    fn formats_image_video_and_link_summaries() {
        let img = Attachment {
            id: AttachmentId::from("a1"),
            task_id: None,
            run_id: None,
            comment_id: None,
            agent_id: None,
            chat_id: None,
            message_id: None,
            kind: AttachmentKind::Image,
            title: "Q4 Revenue".into(),
            caption: Some("Generated from CSV".into()),
            mime_type: Some("image/png".into()),
            bytes: Some(145_408),
            url: None,
            local_path: Some("/tmp/a1.png".into()),
            created_at: 1,
        };
        assert_eq!(
            format_summary_line(&img),
            "[Image] Q4 Revenue (142 KB) — Generated from CSV"
        );

        let link = Attachment {
            id: AttachmentId::from("a2"),
            task_id: None,
            run_id: None,
            comment_id: None,
            agent_id: None,
            chat_id: None,
            message_id: None,
            kind: AttachmentKind::Link,
            title: "API Reference".into(),
            caption: None,
            mime_type: None,
            bytes: None,
            url: Some("https://docs.example.com/api".into()),
            local_path: None,
            created_at: 2,
        };
        assert_eq!(
            format_summary_line(&link),
            "[Link] API Reference — docs.example.com"
        );
    }
}
