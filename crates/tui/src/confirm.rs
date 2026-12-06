//! The two-button confirmation of Spending and Connectors (Milestone 7). It starts on the safe
//! button, sends once, and then ignores a held Enter or Space until another key arrives.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::text::Span;

use crate::memory_ui::{button, confirm_popup, status_of};
use crate::theme::Palette;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm<K> {
    pub kind: K,
    pub title: String,
    pub body: String,
    pub confirm_label: &'static str,
    pub busy_label: &'static str,
    /// Starts false (Go back), so an accidental Enter closes harmlessly.
    pub focus_confirm: bool,
    pub submitting: bool,
    /// The confirm was sent. Enter and Space do nothing until another key.
    pub held: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmKey {
    Stay,
    Close,
    /// The owner pressed the confirm button, once. The caller sends the call.
    Send,
}

impl<K> Confirm<K> {
    pub fn new(
        kind: K,
        title: impl Into<String>,
        body: impl Into<String>,
        confirm_label: &'static str,
        busy_label: &'static str,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            body: body.into(),
            confirm_label,
            busy_label,
            focus_confirm: false,
            submitting: false,
            held: false,
            error: None,
        }
    }

    pub fn key(&mut self, key: KeyEvent) -> ConfirmKey {
        if self.submitting {
            return ConfirmKey::Stay;
        }
        let is_press = matches!(key.code, KeyCode::Enter | KeyCode::Char(' '));
        if self.held {
            if is_press {
                return ConfirmKey::Stay;
            }
            self.held = false;
        }
        match key.code {
            KeyCode::Esc => ConfirmKey::Close,
            KeyCode::Tab
            | KeyCode::BackTab
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Up
            | KeyCode::Down
            | KeyCode::Char('h')
            | KeyCode::Char('l') => {
                self.focus_confirm = !self.focus_confirm;
                ConfirmKey::Stay
            }
            _ if is_press => {
                if !self.focus_confirm {
                    return ConfirmKey::Close;
                }
                self.submitting = true;
                self.held = true;
                self.error = None;
                ConfirmKey::Send
            }
            _ => ConfirmKey::Stay,
        }
    }

    /// The call failed: show why, keep the dialog, and wait for a fresh press.
    pub fn fail(&mut self, message: &str) {
        self.submitting = false;
        let text = message.trim();
        self.error = Some(if text.is_empty() {
            "That did not work. Nothing was changed.".into()
        } else {
            text.to_owned()
        });
    }
}

pub fn render<K>(frame: &mut Frame, confirm: &Confirm<K>, palette: &Palette) {
    confirm_popup(
        frame,
        &confirm.title,
        &confirm.body,
        status_of(&confirm.error, confirm.submitting, confirm.busy_label),
        vec![
            button("Go back", !confirm.focus_confirm, palette),
            Span::raw("  "),
            button(confirm.confirm_label, confirm.focus_confirm, palette),
        ],
        palette,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn sample() -> Confirm<()> {
        Confirm::new(
            (),
            "Remove it?",
            "This removes it.",
            "Remove it",
            "Removing…",
        )
    }

    #[test]
    fn it_opens_on_go_back_and_enter_there_only_closes() {
        let mut c = sample();
        assert!(!c.focus_confirm);
        assert_eq!(c.key(press(KeyCode::Enter)), ConfirmKey::Close);
    }

    #[test]
    fn confirm_sends_once_and_a_held_key_sends_nothing_more() {
        let mut c = sample();
        assert_eq!(c.key(press(KeyCode::Tab)), ConfirmKey::Stay);
        assert_eq!(c.key(press(KeyCode::Enter)), ConfirmKey::Send);
        // In flight, then failed: Enter and Space still do nothing until another key.
        assert_eq!(c.key(press(KeyCode::Enter)), ConfirmKey::Stay);
        c.fail("It did not work.");
        assert_eq!(c.key(press(KeyCode::Enter)), ConfirmKey::Stay);
        assert_eq!(c.key(press(KeyCode::Char(' '))), ConfirmKey::Stay);
        // Another key frees the latch; the next deliberate press sends again.
        assert_eq!(c.key(press(KeyCode::Char('x'))), ConfirmKey::Stay);
        assert_eq!(c.key(press(KeyCode::Enter)), ConfirmKey::Send);
    }

    #[test]
    fn esc_closes_unless_a_call_is_in_flight() {
        let mut c = sample();
        assert_eq!(c.key(press(KeyCode::Esc)), ConfirmKey::Close);
        c.focus_confirm = true;
        assert_eq!(c.key(press(KeyCode::Enter)), ConfirmKey::Send);
        assert_eq!(c.key(press(KeyCode::Esc)), ConfirmKey::Stay);
    }
}
