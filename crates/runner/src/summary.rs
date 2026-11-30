//! Short, single-line summaries of tool inputs and outputs for `RunEvent`s.

/// Tool inputs and results are cut to this many characters in events.
pub(crate) const LIMIT: usize = 300;

/// Collapses whitespace and cuts the text so an event stays one line.
pub(crate) fn one_line(text: &str) -> String {
    shorten(&text.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub(crate) fn shorten(text: &str) -> String {
    match text.char_indices().nth(LIMIT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}
