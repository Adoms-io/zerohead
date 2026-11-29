//! Credentials in memory, and the second line of defence that keeps them out of text.
//!
//! The first line is structural: a credential is only ever handed to the outgoing connection.
//! This module is the second: every piece of text that leaves the crate passes through a
//! [`Redactor`] built from the credentials in play.

use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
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

/// How [`Redactor::show`] tidies text once the credentials are out of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Shape {
    /// One line: every run of whitespace becomes one space.
    Line,
    /// Lines kept: only newlines and tabs survive among the control characters.
    Text,
}

/// What [`Redactor::show`] returns.
pub(crate) struct Shown {
    pub(crate) text: String,
    /// Something was cut off to fit `max`.
    pub(crate) cut: bool,
    /// How long the text was before it was cut.
    pub(crate) bytes: usize,
}

/// Finds whole credentials in text, and is the one door text leaves this crate through.
///
/// **One rule, in one place.** Everything that goes toward an agent or into a record (tool
/// output of every kind, structured content, error text, summaries, tool names and
/// descriptions) goes through [`Redactor::show`] or [`Redactor::show_value`]. In them,
/// removing credentials is the first step, on the value exactly as the outside server sent
/// it. Tidying (invisible characters, whitespace) and cutting to a size come after, on text
/// that is already clean, and no call site tidies or cuts on its own: [`clean_line`],
/// [`clean_text`] and [`cut`] are private to this module for that reason. Serialising to JSON
/// also comes after: values are walked and redacted by string, then serialised.
///
/// **Whole, and only whole, on purpose.** Agents choose some of the text this runs over: a
/// tool's arguments, a tool's name, anything a tool echoes back. If a piece of a credential
/// were enough to match, an agent that knows a public prefix could try one next character at
/// a time and watch which guess gets redacted or refused, and read the credential out. A
/// match on the whole value tells an agent nothing it did not already have.
///
/// "Whole" includes the forms a whole credential takes when something carries it: with runs
/// of spaces collapsed, JSON-escaped, percent-encoded, base64 (standard and URL-safe, with
/// and without padding), and in any letter case. Pieces, reversed or split copies are not
/// caught. A cut made after redaction cannot leave a piece, because no credential is left to
/// cut.
#[derive(Clone, Default)]
pub(crate) struct Redactor {
    /// Every form of every credential, in lowercase ASCII, each at least [`MIN_SECRET_LEN`]
    /// bytes. Text is searched in lowercase too, so the match ignores letter case.
    needles: Vec<Zeroizing<String>>,
}

impl Redactor {
    pub(crate) fn new<'a>(secrets: impl IntoIterator<Item = &'a Secret>) -> Self {
        // Every copy of a credential made here is wiped when it is dropped.
        let mut needles: Vec<Zeroizing<String>> = Vec::new();
        for secret in secrets {
            let value = secret.expose();
            if value.len() < MIN_SECRET_LEN {
                continue;
            }
            let collapsed = Zeroizing::new(value.split_whitespace().collect::<Vec<_>>().join(" "));
            for form in [value, collapsed.as_str()] {
                // A collapsed form that is too short would match ordinary words, so it is
                // not searched for, in any encoding.
                if form.len() < MIN_SECRET_LEN {
                    continue;
                }
                // The JSON form of a string, without the quotes that go around it.
                let json = Zeroizing::new(serde_json::to_string(form).unwrap_or_default());
                let json_inner = json
                    .get(1..json.len().saturating_sub(1))
                    .unwrap_or_default();
                // Go's encoding/json writes `<`, `>` and `&` as \u003c, \u003e and \u0026
                // (GitHub's server is written in Go), so a credential holding one can come
                // back inside JSON text in that form too.
                let go_json = Zeroizing::new(
                    json_inner
                        .replace('<', "\\u003c")
                        .replace('>', "\\u003e")
                        .replace('&', "\\u0026"),
                );
                let percent = Zeroizing::new(percent_encode(form));
                for variant in [
                    Zeroizing::new(form.to_owned()),
                    Zeroizing::new(json_inner.to_owned()),
                    go_json,
                    Zeroizing::new(percent.replace("%20", "+")),
                    percent.clone(),
                    Zeroizing::new(STANDARD.encode(form)),
                    Zeroizing::new(STANDARD_NO_PAD.encode(form)),
                    Zeroizing::new(URL_SAFE.encode(form)),
                    Zeroizing::new(URL_SAFE_NO_PAD.encode(form)),
                ] {
                    if variant.len() >= MIN_SECRET_LEN {
                        needles.push(Zeroizing::new(variant.to_ascii_lowercase()));
                    }
                }
            }
        }
        needles.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
        needles.dedup_by(|a, b| a.as_str() == b.as_str());
        Self { needles }
    }

    /// `text` with every copy of every credential replaced.
    fn text(&self, text: &str) -> String {
        if self.needles.is_empty() {
            return text.to_owned();
        }
        // ASCII lowercasing keeps every byte offset, so matches in `lower` are matches in
        // `text`.
        let lower = text.to_ascii_lowercase();
        // Every copy of every credential, found on the text as it came, so that replacing
        // one cannot hide another that overlaps it.
        let mut found: Vec<(usize, usize)> = Vec::new();
        for needle in &self.needles {
            let needle = needle.as_str();
            let mut from = 0;
            while let Some(at) = lower[from..].find(needle) {
                let start = from + at;
                found.push((start, start + needle.len()));
                // One character on, not past the match, so a copy that overlaps is found.
                from = start + lower[start..].chars().next().map_or(1, char::len_utf8);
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

    /// Outside text made safe to pass on. In this order, and only this order:
    ///
    /// 1. every credential is removed from `raw`, exactly as it was sent;
    /// 2. invisible characters and whitespace are tidied as `shape` says;
    /// 3. credentials are removed again, because tidying can join the two halves of one
    ///    that the server had split with an invisible character;
    /// 4. the text is cut to `max` bytes.
    pub(crate) fn show(&self, raw: &str, shape: Shape, max: usize) -> Shown {
        let first = self.text(raw);
        let tidy = match shape {
            Shape::Line => clean_line(&first),
            Shape::Text => clean_text(&first),
        };
        let mut text = self.text(&tidy);
        let bytes = text.len();
        let cut = cut(&mut text, max);
        Shown { text, cut, bytes }
    }

    /// [`Redactor::show`] for every string and every object key inside `value`, with no
    /// size limit. Walking the value, rather than its serialized text, means JSON escaping
    /// cannot hide a credential: serialise the result afterwards, not before.
    pub(crate) fn show_value(&self, value: &mut Value) {
        walk_strings(value, &|text| self.show(text, Shape::Text, usize::MAX).text);
    }

    /// Whether `text` holds a whole credential.
    pub(crate) fn finds(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        self.needles
            .iter()
            .any(|needle| lower.contains(needle.as_str()))
    }

    /// Whether any string or object key inside `value` holds a whole credential.
    pub(crate) fn finds_value(&self, value: &Value) -> bool {
        match value {
            Value::String(text) => self.finds(text),
            Value::Array(items) => items.iter().any(|item| self.finds_value(item)),
            Value::Object(map) => map
                .iter()
                .any(|(key, item)| self.finds(key) || self.finds_value(item)),
            Value::Null | Value::Bool(_) | Value::Number(_) => false,
        }
    }
}

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Redactor")
    }
}

/// Everything but `A-Z a-z 0-9 - . _ ~` as `%XX`.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Rewrites every string and object key in `value`.
fn walk_strings(value: &mut Value, rewrite: &dyn Fn(&str) -> String) {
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
/// controls, zero-width and direction marks, variation selectors, and the Unicode tag block.
fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FE00}'..='\u{FE0F}'
                | '\u{FEFF}'
                | '\u{E0000}'..='\u{E007F}'
                | '\u{E0100}'..='\u{E01EF}'
        )
}

/// Outside text as one line: invisible characters dropped, every run of whitespace one space.
fn clean_line(text: &str) -> String {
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
fn clean_text(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(c, '\n' | '\t') || !invisible(*c))
        .collect()
}

/// Cuts `text` to at most `max` bytes on a character boundary. True when something was cut.
fn cut(text: &mut String, max: usize) -> bool {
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
        r.show_value(&mut value);
        let text = value.to_string();
        assert!(!text.contains("slash-secret"), "{text}");
        assert_eq!(value["plain"], "[redacted]");
        assert_eq!(value["nested"][0]["[redacted]"], 1);
    }

    #[test]
    fn a_credential_is_removed_before_anything_is_tidied_or_cut() {
        // Two spaces inside: tidying first would turn it into a text that no longer matches.
        let r = redactor(&["ApiKey  super-secret-9999"]);
        let shown = r.show("key: ApiKey  super-secret-9999 !", Shape::Line, 1000);
        assert_eq!(shown.text, "key: [redacted] !");
        // The same credential after a transformation already collapsed its spaces.
        let shown = r.show("key: ApiKey super-secret-9999 !", Shape::Line, 1000);
        assert_eq!(shown.text, "key: [redacted] !");
        // Quote and backslash, written the way JSON writes them.
        let r = redactor(&["tok_quote\"and\\slash-123456"]);
        let json = serde_json::json!({"k": "tok_quote\"and\\slash-123456"}).to_string();
        assert!(json.contains("\\\""), "{json}");
        let shown = r.show(&json, Shape::Text, 1000);
        assert_eq!(shown.text, "{\"k\":\"[redacted]\"}");
        // A cut cannot leave a piece: the credential straddles the cut, and is gone first.
        let r = redactor(&["tok_ABCDEFGHIJKLMNOP"]);
        let shown = r.show("0123456789tok_ABCDEFGHIJKLMNOP", Shape::Line, 16);
        assert!(shown.cut && shown.bytes == 20 && !shown.text.contains("tok_"));
        // Tidying that joins the halves of a credential the server split is caught too.
        let split = "tok_ABCD\u{200B}EFGHIJKLMNOP";
        assert_eq!(r.show(split, Shape::Text, 1000).text, "[redacted]");
        // On one line an invisible character becomes a space, which does not join anything.
        assert_eq!(
            r.show(split, Shape::Line, 1000).text,
            "tok_ABCD EFGHIJKLMNOP"
        );
    }

    #[test]
    fn a_credential_ending_in_a_quote_is_found_in_its_json_form() {
        let r = redactor(&["key-ends-in-quote\""]);
        let json = serde_json::to_string(&serde_json::json!({"k": "key-ends-in-quote\""})).unwrap();
        assert!(json.contains("quote\\\"\""), "{json}");
        assert_eq!(
            r.show(&json, Shape::Text, 1000).text,
            "{\"k\":\"[redacted]\"}"
        );
        assert_eq!(r.text("a key-ends-in-quote\\\" b"), "a [redacted] b");
    }

    #[test]
    fn a_credential_that_tidying_would_change_is_removed_first() {
        // Tidying drops the invisible character, so after it this text no longer matches.
        let r = redactor(&["ab\u{200B}cdefghij"]);
        for shape in [Shape::Line, Shape::Text] {
            let shown = r.show("x ab\u{200B}cdefghij y", shape, 1000);
            assert_eq!(shown.text, "x [redacted] y");
        }
    }

    #[test]
    fn the_forms_a_whole_credential_travels_in_are_found_too() {
        let r = redactor(&["Key With  Spaces/9999+="]);
        for form in [
            "Key With  Spaces/9999+=",
            "key with  spaces/9999+=",
            "KEY WITH SPACES/9999+=",
            "Key With Spaces/9999+=",
            "Key%20With%20%20Spaces%2F9999%2B%3D",
            "Key+With++Spaces%2F9999%2B%3D",
            &STANDARD.encode("Key With  Spaces/9999+="),
            &STANDARD_NO_PAD.encode("Key With  Spaces/9999+="),
            &URL_SAFE.encode("Key With  Spaces/9999+="),
            &URL_SAFE_NO_PAD.encode("Key With  Spaces/9999+="),
        ] {
            assert_eq!(r.text(&format!("a {form} b")), "a [redacted] b", "{form}");
            assert!(r.finds(form), "{form}");
        }
        // A credential whose JSON form and whose base64 forms all differ from each other.
        let odd = ">>>>>>>?????>>>>?\"\\a";
        assert_ne!(STANDARD.encode(odd), URL_SAFE.encode(odd));
        assert_ne!(STANDARD.encode(odd), STANDARD_NO_PAD.encode(odd));
        let r = redactor(&[odd]);
        for form in [
            serde_json::to_string(odd)
                .unwrap()
                .trim_matches('"')
                .to_owned(),
            STANDARD.encode(odd),
            STANDARD_NO_PAD.encode(odd),
            URL_SAFE.encode(odd),
            URL_SAFE_NO_PAD.encode(odd),
        ] {
            assert_eq!(r.text(&format!("a {form} b")), "a [redacted] b", "{form}");
        }
        let r = redactor(&["Key With  Spaces/9999+="]);
        // Still only whole credentials.
        assert_eq!(r.text("Key With  Spaces"), "Key With  Spaces");
        assert!(!r.finds("Key With  Spaces/9999+"));
        // Values are searched by string and key.
        assert!(r.finds_value(&serde_json::json!({"a": [{"Key With  Spaces/9999+=": 1}]})));
        assert!(r.finds_value(&serde_json::json!(["x", ["Key With  Spaces/9999+="]])));
        assert!(!r.finds_value(&serde_json::json!({"a": 12345678, "b": null, "c": "x"})));
    }

    #[test]
    fn a_collapsed_form_too_short_to_search_for_is_not_searched_for_in_any_encoding() {
        // Collapsed it is `! !`, 3 bytes, whose percent form `%21%20%21` is 9.
        let r = redactor(&["!      !"]);
        let text = "a ! ! b %21%20%21 c";
        assert_eq!(r.text(text), text);
        // The whole credential is still found.
        assert_eq!(r.text("a !      ! b"), "a [redacted] b");
        // A 5 byte collapsed form whose base64 form is 8.
        let r = redactor(&["a  b  c   x"]);
        assert_eq!(r.text("ysbiigm= a%20b%20c"), "ysbiigm= a%20b%20c");
    }

    #[test]
    fn a_credential_is_found_in_the_way_go_writes_json() {
        let r = redactor(&["tok_a<b&c>d/123456"]);
        // encoding/json in Go: `<`, `>` and `&` become \u003c, \u003e and \u0026.
        let text = r#"{"token":"tok_a\u003cb\u0026c\u003ed/123456"}"#;
        assert_eq!(r.text(text), r#"{"token":"[redacted]"}"#);
        assert_eq!(r.text("tok_a\\u003Cb\\u0026c\\u003Ed/123456"), "[redacted]");
    }

    #[test]
    fn a_credential_that_is_the_marker_itself_is_handled() {
        let r = redactor(&["[redacted]"]);
        assert_eq!(r.text("a [redacted] b"), "a [redacted] b");
        assert!(r.finds_value(&serde_json::json!({"k": "[redacted]"})));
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
        // Variation selectors hide text from a reader as well.
        assert_eq!(clean_text("a\u{FE0E}b\u{E0100}c"), "abc");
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
