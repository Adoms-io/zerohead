//! Key rules shared by the Team, Projects and Memory screens (and the forms of the earlier ones
//! that use `enter_next`). One copy, so the safety rules cannot drift apart.
//!
//! The rule that keeps a held key from spending anything: **Enter means "next field", never
//! "press the button that writes".** A button that writes or wakes (Save, Create agent, Confirm,
//! Submit) is reached with Tab, Shift-Tab or the arrows, so a press on it is always a new press
//! after the form or step that leads to it has opened. Enter and Space then press it once, and
//! `held_confirm` swallows the repeats of that same press.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// A form's focus positions. `writes` is true for the buttons that send a call.
pub trait WritesOnPress: Copy {
    fn writes(self) -> bool;
}

/// Where Enter takes the focus: on to `next`, unless `next` is a button that writes. Then the
/// focus stays where it is.
pub fn enter_next<F: WritesOnPress>(current: F, next: F) -> F {
    if next.writes() { current } else { next }
}

/// Enter and Space confirm. After a call has been sent, further presses of those keys are the
/// same held key and send nothing. Any other key clears the latch and is handled.
pub fn held_confirm(latched: &mut bool, code: KeyCode) -> bool {
    if !*latched {
        return false;
    }
    if matches!(code, KeyCode::Enter | KeyCode::Char(' ')) {
        true
    } else {
        *latched = false;
        false
    }
}

pub fn edit_line(buf: &mut String, key: KeyEvent, max_chars: usize) -> bool {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        if key.code == KeyCode::Char('u') {
            buf.clear();
            return true;
        }
        return false;
    }
    if key.modifiers.contains(KeyModifiers::ALT) {
        return false;
    }
    match key.code {
        KeyCode::Backspace => {
            buf.pop();
            true
        }
        KeyCode::Char(ch) if !ch.is_control() => {
            if buf.chars().count() < max_chars {
                buf.push(ch);
            }
            true
        }
        _ => false,
    }
}

pub fn cycle(current: usize, len: usize, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if forward {
        (current + 1) % len
    } else {
        current.checked_sub(1).unwrap_or(len - 1)
    }
}

pub fn clamp_index(index: &mut usize, len: usize) {
    if len == 0 {
        *index = 0;
    } else if *index >= len {
        *index = len - 1;
    }
}
