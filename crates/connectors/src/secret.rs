//! Credentials in memory, and the second line of defence that keeps them out of text.
//!
//! The first line is structural: a credential is only ever handed to the outgoing connection.
//! This module is the second: every piece of text that leaves the crate passes through a
//! [`Redactor`] built from the credentials in play.

use std::fmt;

use serde_json::Value;
use zeroize::Zeroizing;

/// What replaces a credential in text.
pub(crate) const REDACTED: &str = "[redacted]";

/// The shortest credential accepted. A shorter one would also match ordinary words.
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

/// Finds whole credentials in text.
///
/// **Whole, and only whole, on purpose.** Agents choose some of the text this runs over: a
/// tool's arguments, a tool's name, anything a tool echoes back. If a piece of a credential
/// were enough to match, an agent that knows a public prefix could try one next character at
/// a time and watch which guess gets redacted or refused, and read the credential out. A
/// match on the whole value tells an agent nothing it did not already have.
///
/// So this does not catch pieces, or transformed copies (base64, reversed, split up). It
/// does not need to catch pieces cut by this crate, because every cut here happens after
/// redaction, and no text is taken from anything upstream that cuts first.
#[derive(Clone, Default)]
pub(crate) struct Redactor {
    secrets: Vec<Secret>,
}

impl Redactor {
    pub(crate) fn new<'a>(secrets: impl IntoIterator<Item = &'a Secret>) -> Self {
        let secrets = secrets
            .into_iter()
            .filter(|secret| secret.expose().len() >= MIN_SECRET_LEN)
            .cloned()
            .collect();
        Self { secrets }
    }

    /// `text` with every copy of every credential replaced.
    pub(crate) fn text(&self, text: &str) -> String {
        // Every copy of every credential, found on the text as it came, so that replacing
        // one cannot hide another that overlaps it.
        let mut found: Vec<(usize, usize)> = Vec::new();
        for secret in &self.secrets {
            let needle = secret.expose();
            let mut from = 0;
            while let Some(at) = text[from..].find(needle) {
                let start = from + at;
                found.push((start, start + needle.len()));
                // One character on, not past the match, so a copy that overlaps is found.
                from = start + text[start..].chars().next().map_or(1, char::len_utf8);
            }
        }
        if found.is_empty() {
            return text.to_owned();
        }
        found.sort_unstable();
        let mut out = String::with_capacity(text.len());
        // `done` is how far `text` has been dealt with, either copied or replaced.
        let mut done = 0;
        let mut marked = false;
        for (start, end) in found {
            // Copies that overlap or touch get one marker between them.
            if !marked || start > done {
                out.push_str(&text[done..start]);
                out.push_str(REDACTED);
                marked = true;
            }
            done = done.max(end);
        }
        out.push_str(&text[done..]);
        out
    }

    /// Whether `text` holds a whole credential.
    pub(crate) fn finds(&self, text: &str) -> bool {
        self.secrets
            .iter()
            .any(|secret| text.contains(secret.expose()))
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
    fn every_copy_of_a_whole_credential_is_replaced() {
        let r = redactor(&["tok_ABCDEFGHIJKLMNOP"]);
        assert_eq!(r.text("a tok_ABCDEFGHIJKLMNOP b"), "a [redacted] b");
        assert_eq!(r.text("tok_ABCDEFGHIJKLMNOP"), "[redacted]");
        assert_eq!(
            r.text("tok_ABCDEFGHIJKLMNOP, tok_ABCDEFGHIJKLMNOP."),
            "[redacted], [redacted]."
        );
        // Back to back is one run, with one marker.
        assert_eq!(
            r.text("tok_ABCDEFGHIJKLMNOPtok_ABCDEFGHIJKLMNOP"),
            "[redacted]"
        );
        assert_eq!(r.text("nothing here"), "nothing here");
        assert!(r.finds("x tok_ABCDEFGHIJKLMNOP y") && !r.finds("x tok_ABCDEFGHIJKLMNO y"));
    }

    #[test]
    fn a_piece_of_a_credential_is_not_matched_because_that_would_be_an_oracle() {
        // If a piece matched, an agent could guess the next character and watch.
        let r = redactor(&["tok_ABCDEFGHIJKLMNOP"]);
        for piece in [
            "tok_ABCDEFGHIJKLMNO",
            "ok_ABCDEFGHIJKLMNOP",
            "ABCDEFGH",
            "tok_ABCD",
        ] {
            assert_eq!(r.text(piece), piece);
            assert!(!r.finds(piece));
        }
    }

    #[test]
    fn credentials_that_overlap_in_the_text_are_both_gone() {
        // One ends where the other begins, and one contains itself shifted by a character.
        let r = redactor(&["abcdefgh-shared", "shared-ijklmnop", "aaaaaaaa"]);
        assert_eq!(r.text("x abcdefgh-shared-ijklmnop y"), "x [redacted] y");
        assert_eq!(r.text("x aaaaaaaaa y"), "x [redacted] y");
        // A credential too short to tell from ordinary words is not used at all.
        assert_eq!(redactor(&["short"]).text("a short word"), "a short word");
    }

    #[test]
    fn text_around_a_match_keeps_its_non_ascii_characters() {
        let r = redactor(&["secret-value-1234"]);
        assert_eq!(r.text("é secret-value-1234 ü"), "é [redacted] ü");
        assert_eq!(r.text("日本secret-value-1234語"), "日本[redacted]語");
        // A credential that is not ASCII is matched on character boundaries too.
        assert_eq!(
            redactor(&["clé-secrète"]).text("la clé-secrète."),
            "la [redacted]."
        );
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
