//! `DESIGN.md` stone, water and light palette mapped to terminal colours.
//!
//! Rules from `DESIGN.md`:
//! - Amber (`light`) is ONLY for what needs the owner.
//! - Water (`water`) is ONLY for what is running, NEVER as text.
//! - No red, green or blue.
//! - `NO_COLOR` / `TERM=dumb` falls back to `Color::Reset` with text weight and glyphs.

use ratatui::style::Color;

use crate::state::AgentsState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorMode {
    TrueColor,
    Ansi256,
    Plain,
}

impl ColorMode {
    pub fn from_env_values(
        no_color: Option<&str>,
        term: Option<&str>,
        colorterm: Option<&str>,
    ) -> Self {
        if no_color.is_some_and(|value| !value.is_empty()) {
            return Self::Plain;
        }
        if term.is_some_and(|value| value.eq_ignore_ascii_case("dumb")) {
            return Self::Plain;
        }
        if colorterm.is_some_and(|value| {
            let lower = value.to_ascii_lowercase();
            lower.contains("truecolor") || lower.contains("24bit")
        }) {
            return Self::TrueColor;
        }
        Self::Ansi256
    }

    pub fn detect() -> Self {
        Self::from_env_values(
            std::env::var("NO_COLOR").ok().as_deref(),
            std::env::var("TERM").ok().as_deref(),
            std::env::var("COLORTERM").ok().as_deref(),
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub page_bg: Color,
    pub side_bg: Color,
    pub raised_bg: Color,
    pub current_bg: Color,
    pub line: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    /// Water: running indicator ONLY, never used as text colour.
    pub water: Color,
    /// Light (amber): ONLY for what needs the owner.
    pub light: Color,
    pub is_plain: bool,
}

impl Palette {
    pub fn for_state(mode: ColorMode, state: Option<AgentsState>) -> Self {
        match mode {
            ColorMode::Plain => Self {
                page_bg: Color::Reset,
                side_bg: Color::Reset,
                raised_bg: Color::Reset,
                current_bg: Color::Reset,
                line: Color::Reset,
                text: Color::Reset,
                text_secondary: Color::Reset,
                text_muted: Color::Reset,
                water: Color::Reset,
                light: Color::Reset,
                is_plain: true,
            },
            ColorMode::TrueColor => {
                let (page_bg, side_bg, raised_bg) = match state {
                    Some(AgentsState::Quiet) => (
                        Color::Rgb(0x16, 0x17, 0x1a),
                        Color::Rgb(0x11, 0x12, 0x15),
                        Color::Rgb(0x24, 0x25, 0x29),
                    ),
                    Some(AgentsState::Needs) => (
                        Color::Rgb(0x1b, 0x1a, 0x17),
                        Color::Rgb(0x15, 0x14, 0x12),
                        Color::Rgb(0x29, 0x27, 0x23),
                    ),
                    Some(AgentsState::Stopped) => (
                        Color::Rgb(0x11, 0x12, 0x14),
                        Color::Rgb(0x0c, 0x0d, 0x0f),
                        Color::Rgb(0x1f, 0x20, 0x23),
                    ),
                    Some(AgentsState::Working) | None => (
                        Color::Rgb(0x19, 0x19, 0x17),
                        Color::Rgb(0x14, 0x14, 0x12),
                        Color::Rgb(0x27, 0x26, 0x23),
                    ),
                };
                Self {
                    page_bg,
                    side_bg,
                    raised_bg,
                    current_bg: Color::Rgb(0x2c, 0x2b, 0x28),
                    line: Color::Rgb(0x3d, 0x3b, 0x37),
                    text: Color::Rgb(0xec, 0xe7, 0xdc),
                    text_secondary: Color::Rgb(0xc2, 0xbc, 0xaf),
                    text_muted: Color::Rgb(0xa8, 0xa2, 0x95),
                    water: Color::Rgb(0x9f, 0xcd, 0xc4),
                    light: Color::Rgb(0xe9, 0xa4, 0x3e),
                    is_plain: false,
                }
            }
            ColorMode::Ansi256 => {
                let (page_bg, side_bg, raised_bg) = match state {
                    Some(AgentsState::Stopped) => (
                        Color::Indexed(233),
                        Color::Indexed(232),
                        Color::Indexed(234),
                    ),
                    _ => (
                        Color::Indexed(234),
                        Color::Indexed(233),
                        Color::Indexed(235),
                    ),
                };
                Self {
                    page_bg,
                    side_bg,
                    raised_bg,
                    current_bg: Color::Indexed(236),
                    line: Color::Indexed(238),
                    text: Color::Indexed(254),
                    text_secondary: Color::Indexed(250),
                    text_muted: Color::Indexed(247),
                    water: Color::Indexed(116),
                    light: Color::Indexed(214),
                    is_plain: false,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_color_and_dumb_term_use_plain_mode() {
        assert_eq!(
            ColorMode::from_env_values(Some("1"), Some("xterm-256color"), Some("truecolor")),
            ColorMode::Plain
        );
        assert_eq!(
            ColorMode::from_env_values(Some(""), Some("xterm-256color"), Some("truecolor")),
            ColorMode::TrueColor
        );
        assert_eq!(
            ColorMode::from_env_values(None, Some("dumb"), Some("truecolor")),
            ColorMode::Plain
        );
        assert_eq!(
            ColorMode::from_env_values(None, Some("xterm-256color"), Some("24bit")),
            ColorMode::TrueColor
        );
        assert_eq!(
            ColorMode::from_env_values(None, Some("xterm-256color"), None),
            ColorMode::Ansi256
        );
    }

    #[test]
    fn plain_palette_uses_only_reset_colours() {
        for state in [
            None,
            Some(AgentsState::Quiet),
            Some(AgentsState::Working),
            Some(AgentsState::Needs),
            Some(AgentsState::Stopped),
        ] {
            let p = Palette::for_state(ColorMode::Plain, state);
            assert!(p.is_plain);
            assert_eq!(p.page_bg, Color::Reset);
            assert_eq!(p.side_bg, Color::Reset);
            assert_eq!(p.raised_bg, Color::Reset);
            assert_eq!(p.water, Color::Reset);
            assert_eq!(p.light, Color::Reset);
        }
    }

    #[test]
    fn truecolor_surfaces_match_design_tokens_and_states_differ() {
        let working = Palette::for_state(ColorMode::TrueColor, Some(AgentsState::Working));
        let quiet = Palette::for_state(ColorMode::TrueColor, Some(AgentsState::Quiet));
        let needs = Palette::for_state(ColorMode::TrueColor, Some(AgentsState::Needs));
        let stopped = Palette::for_state(ColorMode::TrueColor, Some(AgentsState::Stopped));

        assert_eq!(working.page_bg, Color::Rgb(0x19, 0x19, 0x17));
        assert_eq!(quiet.page_bg, Color::Rgb(0x16, 0x17, 0x1a));
        assert_eq!(needs.page_bg, Color::Rgb(0x1b, 0x1a, 0x17));
        assert_eq!(stopped.page_bg, Color::Rgb(0x11, 0x12, 0x14));
        assert_eq!(working.water, Color::Rgb(0x9f, 0xcd, 0xc4));
        assert_eq!(working.light, Color::Rgb(0xe9, 0xa4, 0x3e));
    }
}
