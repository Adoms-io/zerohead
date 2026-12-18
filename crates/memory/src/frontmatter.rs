//! Shared YAML frontmatter splitting and lightweight scalar/list/map parsing helpers.

use std::collections::BTreeMap;

/// Splits optional YAML frontmatter (`---` ... `---`) from the Markdown body.
///
/// Returns:
/// - `Ok(None)` when the document does not start with a frontmatter fence (`---`).
/// - `Ok(Some((yaml_block, body)))` when a valid frontmatter fence is found.
/// - `Err(msg)` when the document starts with `---` but has no closing `---`.
pub fn split_frontmatter(content: &str) -> Result<Option<(&str, &str)>, String> {
    let stripped = content.strip_prefix('\u{feff}').unwrap_or(content);
    let after_open = if let Some(rest) = stripped.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = stripped.strip_prefix("---\n") {
        rest
    } else if stripped == "---" {
        return Err("frontmatter starts with `---` but has no closing `---`".into());
    } else {
        return Ok(None);
    };

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == "---" {
            let yaml = &after_open[..offset];
            let body = &after_open[offset + line.len()..];
            return Ok(Some((yaml, body)));
        }
        offset += line.len();
    }

    // Handle closing `---` at EOF with no trailing newline.
    let tail = &after_open[offset..];
    if tail.trim_end_matches(['\r', '\n']) == "---" {
        return Ok(Some((&after_open[..offset], "")));
    }

    Err("frontmatter starts with `---` but has no closing `---`".into())
}

/// Converts arbitrary text into a lowercase ASCII hyphenated slug suitable for filenames.
/// Returns `"item"` if the input has no ASCII alphanumeric characters.
pub fn slugify(input: &str, max_len: usize) -> String {
    let mut out = String::new();
    let mut prev_dash = true;
    for ch in input.chars() {
        if out.len() >= max_len {
            break;
        }
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "item".to_owned()
    } else {
        out
    }
}

/// Validates a frontmatter `handles` mapping key (non-empty, no colons, whitespace, or control chars).
pub fn validate_handle_key(key: &str) -> Result<(), String> {
    if key.is_empty() {
        return Err("handle key must not be empty".into());
    }
    if key
        .chars()
        .any(|c| c == ':' || c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "handle key `{key}` must not contain colons, whitespace, or control characters"
        ));
    }
    Ok(())
}

pub(crate) fn yaml_scalar(s: &str) -> String {
    let needs_quotes = s.is_empty()
        || s.starts_with([
            ' ', '\t', '-', '?', ':', ',', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'',
            '"', '%', '@', '`',
        ])
        || s.ends_with([' ', '\t', ':'])
        || s.contains(": ")
        || s.contains(":\t")
        || s.contains(" #")
        || s.contains("\t#")
        || s.chars()
            .any(|c| matches!(c, '\n' | '\r' | '\0') || c.is_control())
        || matches!(
            s.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "~" | "yes" | "no"
        );
    if !needs_quotes {
        return s.to_owned();
    }
    let mut escaped = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\0' => escaped.push_str("\\0"),
            c if c.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(escaped, "\\u{:04x}", c as u32);
            }
            c => escaped.push(c),
        }
    }
    format!("\"{escaped}\"")
}

pub(crate) fn parse_yaml_string_list(
    val: &str,
    lines: &[&str],
    mut i: usize,
    parent_indent: usize,
    field: &str,
) -> Result<(Vec<String>, usize), String> {
    if !val.is_empty() {
        let items = parse_flow_list(val, field)?;
        return Ok((items, i));
    }
    let mut items = Vec::new();
    while i < lines.len() {
        let raw = lines[i].trim_end_matches('\r');
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        let indent = leading_spaces(raw);
        if indent <= parent_indent && !(parent_indent == 0 && trimmed.starts_with("- ")) {
            break;
        }
        if !trimmed.starts_with('-') {
            if indent <= parent_indent {
                break;
            }
            return Err(format!(
                "expected list item `- ...` under `{field}` on line {}",
                i + 1
            ));
        }
        let after_dash = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix('-'))
            .unwrap_or("")
            .trim();
        let cleaned = strip_inline_comment(after_dash);
        items.push(parse_yaml_string(cleaned, field)?);
        i += 1;
    }
    Ok((items, i))
}

pub(crate) fn parse_yaml_string_map(
    val: &str,
    lines: &[&str],
    mut i: usize,
    parent_indent: usize,
    field: &str,
) -> Result<(BTreeMap<String, String>, usize), String> {
    let mut map = BTreeMap::new();
    if val == "{}" {
        return Ok((map, i));
    }
    if !val.is_empty() {
        if val.starts_with('{') && val.ends_with('}') {
            let inner = val[1..val.len() - 1].trim();
            if inner.is_empty() {
                return Ok((map, i));
            }
            for part in split_flow_top_level(inner)? {
                let Some((k_raw, v_raw)) = part.split_once(':') else {
                    return Err(format!("invalid `{field}` entry: expected `key: value`"));
                };
                let k = parse_yaml_string(k_raw.trim(), field)?;
                let v = parse_yaml_string_allow_empty(v_raw.trim(), field)?;
                if !v.is_empty() {
                    map.insert(k, v);
                }
            }
            return Ok((map, i));
        }
        return Err(format!(
            "`{field}` must be a YAML mapping (e.g. `{{}}` or indented `key: value` lines)"
        ));
    }
    while i < lines.len() {
        let raw = lines[i].trim_end_matches('\r');
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        let indent = leading_spaces(raw);
        if indent <= parent_indent {
            break;
        }
        let Some((k_raw, v_raw)) = trimmed.split_once(':') else {
            return Err(format!(
                "invalid `{field}` line {}: expected `key: value`",
                i + 1
            ));
        };
        let k = parse_yaml_string(k_raw.trim(), field)?;
        let v_clean = strip_inline_comment(v_raw.trim());
        let v = parse_yaml_string_allow_empty(v_clean, field)?;
        if !v.is_empty() {
            map.insert(k, v);
        }
        i += 1;
    }
    Ok((map, i))
}

pub(crate) fn parse_flow_list(val: &str, field: &str) -> Result<Vec<String>, String> {
    if !val.starts_with('[') || !val.ends_with(']') {
        return Err(format!(
            "`{field}` must be a YAML list (e.g. `[a, b]` or indented `- item` lines)"
        ));
    }
    let inner = val[1..val.len() - 1].trim();
    if inner.is_empty() {
        return Ok(Vec::new());
    }
    let parts = split_flow_top_level(inner)?;
    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        out.push(parse_yaml_string(part.trim(), field)?);
    }
    Ok(out)
}

pub(crate) fn split_flow_top_level(input: &str) -> Result<Vec<&str>, String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut depth_bracket = 0usize;
    let mut depth_brace = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for (idx, ch) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        match ch {
            '"' => in_double = true,
            '\'' => in_single = true,
            '[' => depth_bracket += 1,
            ']' => depth_bracket = depth_bracket.saturating_sub(1),
            '{' => depth_brace += 1,
            '}' => depth_brace = depth_brace.saturating_sub(1),
            ',' if depth_bracket == 0 && depth_brace == 0 => {
                out.push(input[start..idx].trim());
                start = idx + 1;
            }
            _ => {}
        }
    }
    if in_single || in_double {
        return Err("unterminated quoted string in frontmatter".into());
    }
    let tail = input[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    Ok(out)
}

pub(crate) fn parse_yaml_string_allow_empty(val: &str, field: &str) -> Result<String, String> {
    if val.is_empty() {
        return Ok(String::new());
    }
    if val.starts_with('"') {
        if val.len() < 2 || !val.ends_with('"') {
            return Err(format!("unterminated double-quoted string in `{field}`"));
        }
        let inner = &val[1..val.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('0') => out.push('\0'),
                    Some('u') => {
                        let mut hex = String::with_capacity(4);
                        for _ in 0..4 {
                            let Some(h) = chars.next() else {
                                return Err(format!("incomplete `\\u` escape in `{field}`"));
                            };
                            hex.push(h);
                        }
                        let code = u32::from_str_radix(&hex, 16)
                            .map_err(|_| format!("invalid `\\u` escape `\\u{hex}` in `{field}`"))?;
                        let Some(decoded) = char::from_u32(code) else {
                            return Err(format!("invalid Unicode scalar `\\u{hex}` in `{field}`"));
                        };
                        out.push(decoded);
                    }
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => return Err(format!("trailing backslash in `{field}`")),
                }
            } else {
                out.push(ch);
            }
        }
        return Ok(out);
    }
    if val.starts_with('\'') {
        if val.len() < 2 || !val.ends_with('\'') {
            return Err(format!("unterminated single-quoted string in `{field}`"));
        }
        return Ok(val[1..val.len() - 1].replace("''", "'"));
    }
    Ok(val.to_owned())
}

pub(crate) fn parse_yaml_string(val: &str, field: &str) -> Result<String, String> {
    let parsed = parse_yaml_string_allow_empty(val, field)?;
    if parsed.trim().is_empty() {
        return Err(format!("frontmatter `{field}` must not be empty"));
    }
    Ok(parsed)
}

pub(crate) fn strip_inline_comment(val: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let bytes = val.as_bytes();
    for (idx, ch) in val.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        if ch == '"' {
            in_double = true;
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '#' && idx > 0 && bytes[idx - 1].is_ascii_whitespace() {
            return val[..idx].trim_end();
        }
    }
    val
}

pub(crate) fn leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}
