//! Credentials in memory, and the second line of defence that keeps them out of text.
//!
//! The first line is structural: a credential is only ever handed to the outgoing connection.
//! This module is the second: every piece of text that leaves the crate passes through a
//! [`Redactor`] built from the credentials in play.

use std::collections::HashSet;
use std::fmt;

use serde_json::Value;
use zeroize::Zeroizing;

/// What replaces a credential, or a piece of one, in text.
pub(crate) const REDACTED: &str = "[redacted]";

/// The shortest credential accepted, and the shortest piece of one that redaction finds.
pub const MIN_SECRET_LEN: usize = 8;

/// A credential held in memory. It has no `Serialize`, its `Debug` prints nothing of the value,
/// and the memory is wiped when it is dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    /// The value itself. Only the outgoing connection and the vault may call this.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

/// Finds credentials in text, whole or in part.
///
/// It knows every run of [`MIN_SECRET_LEN`] bytes of every credential, so a credential that
/// was cut somewhere upstream is still caught as long as 8 of its characters survive
/// together. Shorter pieces, and transformed copies (base64, reversed, split up), are not
/// caught: the server on the other end already holds the credential, so this guards against
/// reflection by accident, not against a server that sets out to leak its own key.
#[derive(Clone, Default)]
pub(crate) struct Redactor {
    windows: HashSet<[u8; MIN_SECRET_LEN]>,
}

impl Redactor {
    pub(crate) fn new<'a>(secrets: impl IntoIterator<Item = &'a Secret>) -> Self {
        let mut windows = HashSet::new();
        for secret in secrets {
            for window in secret.expose().as_bytes().windows(MIN_SECRET_LEN) {
                let mut key = [0u8; MIN_SECRET_LEN];
                key.copy_from_slice(window);
                windows.insert(key);
            }
        }
        Self { windows }
    }

    /// `text` with every credential, and every piece of one of 8 characters or more, replaced.
    pub(crate) fn text(&self, text: &str) -> String {
        let bytes = text.as_bytes();
        if self.windows.is_empty() || bytes.len() < MIN_SECRET_LEN {
            return text.to_owned();
        }
        let mut out = String::with_capacity(text.len());
        // `done` is how far `text` has been dealt with, either copied or replaced. Credentials
        // are ASCII, so every match starts and ends on a character boundary.
        let mut done = 0;
        let mut in_run = false;
        for start in 0..=bytes.len() - MIN_SECRET_LEN {
            if !self.windows.contains(&bytes[start..start + MIN_SECRET_LEN]) {
                continue;
            }
            // Matches that overlap or touch are one run, and a run gets one marker.
            if !in_run || start > done {
                out.push_str(&text[done..start]);
                out.push_str(REDACTED);
                in_run = true;
            }
            done = start + MIN_SECRET_LEN;
        }
        out.push_str(&text[done..]);
        out
    }

    /// Redacts every string and every object key inside `value`. Walking the value, rather
    /// than its serialized text, means JSON escaping cannot hide a credential.
    pub(crate) fn value(&self, value: &mut Value) {
        walk_strings(value, &|text| self.text(text));
    }
}

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Redactor")
    }
}

/// Rewrites every string and object key in `value`.
pub(crate) fn walk_strings(value: &mut Value, rewrite: &dyn Fn(&str) -> String) {
    match value {
        Value::String(text) => *text = rewrite(text),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| walk_strings(item, rewrite)),
        Value::Object(map) => {
            let entries = std::mem::take(map);
            for (key, mut item) in entries {
                walk_strings(&mut item, rewrite);
                map.insert(rewrite(&key), item);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

/// Characters that carry no visible text and can hide instructions from a person reading:
/// controls, zero-width and direction marks, and the Unicode tag block.
fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

/// Outside text as one line: invisible characters dropped, every run of whitespace one space.
pub(crate) fn clean_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split(|c: char| c.is_whitespace() || invisible(c)) {
        if word.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Outside text that keeps its lines: invisible characters dropped, newlines and tabs kept.
pub(crate) fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !invisible(*c))
        .collect()
}

/// Cuts `text` to at most `max` bytes on a character boundary. True when something was cut.
pub(crate) fn cut(text: &mut String, max: usize) -> bool {
    if text.len() <= max {
        return false;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redactor(secrets: &[&str]) -> Redactor {
        let secrets: Vec<Secret> = secrets.iter().map(|s| Secret::new(*s)).collect();
        Redactor::new(&secrets)
    }

    #[test]
    fn whole_credentials_and_pieces_of_them_are_replaced() {
        let r = redactor(&["tok_ABCDEFGHIJKLMNOP"]);
        assert_eq!(r.text("a tok_ABCDEFGHIJKLMNOP b"), "a [redacted] b");
        // Twice, back to back, and at both ends.
        assert_eq!(
            r.text("tok_ABCDEFGHIJKLMNOPtok_ABCDEFGHIJKLMNOP"),
            "[redacted]"
        );
        assert_eq!(r.text("tok_ABCDEFGHIJKLMNOP"), "[redacted]");
        // A piece cut out of the middle, and a prefix left by a cut upstream.
        assert_eq!(r.text("x EFGHIJKLMN y"), "x [redacted] y");
        assert_eq!(r.text("error: tok_ABCD"), "error: [redacted]");
        // Two separate pieces get two markers, with the text between them kept.
        assert_eq!(
            r.text("tok_ABCD and IJKLMNOP."),
            "[redacted] and [redacted]."
        );
        // Seven characters are below what can be told apart from ordinary text.
        assert_eq!(r.text("tok_ABC"), "tok_ABC");
        assert_eq!(r.text("nothing here"), "nothing here");
    }

    #[test]
    fn text_around_a_match_keeps_its_non_ascii_characters() {
        let r = redactor(&["secret-value-1234"]);
        assert_eq!(r.text("é secret-value-1234 ü"), "é [redacted] ü");
        assert_eq!(r.text("日本secret-v語"), "日本[redacted]語");
    }

    #[test]
    fn no_credentials_means_no_change() {
        assert_eq!(
            Redactor::default().text("anything at all"),
            "anything at all"
        );
    }

    #[test]
    fn json_is_redacted_by_value_so_escaping_cannot_hide_it() {
        let r = redactor(&["quote\"and\\slash-secret"]);
        let mut value = serde_json::json!({
            "plain": "quote\"and\\slash-secret",
            "nested": [{"quote\"and\\slash-secret": 1}],
        });
        r.value(&mut value);
        let text = value.to_string();
        assert!(!text.contains("slash-secret"), "{text}");
        assert_eq!(value["plain"], "[redacted]");
        assert_eq!(value["nested"][0]["[redacted]"], 1);
    }

    #[test]
    fn debug_never_shows_the_value() {
        let secret = Secret::new("tok_ABCDEFGHIJKLMNOP");
        assert_eq!(format!("{secret:?}"), "Secret([redacted])");
        assert_eq!(format!("{:?}", Redactor::new([&secret])), "Redactor");
    }

    #[test]
    fn cleaning_drops_what_cannot_be_seen() {
        assert_eq!(
            clean_line("a\u{200B}b\n\n  c\u{E0041}\u{202E}d\te\u{0007}"),
            "a b c d e"
        );
        assert_eq!(clean_text("a\u{200B}b\nc\td\u{0000}\r"), "ab\nc\td");
    }

    #[test]
    fn cutting_respects_character_boundaries() {
        let mut text = "aé".repeat(4);
        assert!(cut(&mut text, 4));
        assert_eq!(text, "aéa");
        let mut short = "abc".to_owned();
        assert!(!cut(&mut short, 3));
    }
}
