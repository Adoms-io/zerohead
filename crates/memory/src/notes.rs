//! Canonical `notes/` Markdown pages and rebuildable metadata indexing.

use serde::{Deserialize, Serialize};

use crate::frontmatter::{
    parse_yaml_string_allow_empty, parse_yaml_string_list, split_frontmatter, strip_inline_comment,
    yaml_scalar,
};

/// Returns `true` for paths inside the top-level `notes/` folder.
pub fn is_note_path(path: &str) -> bool {
    path.starts_with("notes/")
}

/// Frontmatter fields of a `notes/YYYY-MM-DD-<slug>.md` page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteFrontmatter {
    pub captured_at: i64,
    pub source: String,
    pub people: Vec<String>,
    pub tags: Vec<String>,
    pub audio_duration_s: Option<u32>,
    pub disambiguation_pending: bool,
}

/// Rebuildable index row stored in `notes_meta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteMeta {
    pub path: String,
    pub captured_at: i64,
    pub source: String,
    pub people: Vec<String>,
    pub tags: Vec<String>,
    pub audio_duration_s: Option<u32>,
    pub disambiguation_pending: bool,
}

/// Parsed note page with metadata and Markdown body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedNote {
    pub meta: NoteMeta,
    pub body: String,
}

/// Parses a `notes/*.md` document gracefully (plain Markdown or malformed frontmatter falls back
/// to defaults so indexing never fails).
pub fn parse_note_document(path: &str, content: &str, fallback_ts_ms: i64) -> ParsedNote {
    let (fm, body) = match split_frontmatter(content) {
        Ok(Some((yaml, body))) => (
            parse_note_yaml(yaml, fallback_ts_ms).unwrap_or_else(|_| NoteFrontmatter {
                captured_at: fallback_ts_ms,
                source: "manual".to_owned(),
                ..Default::default()
            }),
            body.to_owned(),
        ),
        Ok(None) | Err(_) => (
            NoteFrontmatter {
                captured_at: fallback_ts_ms,
                source: "manual".to_owned(),
                ..Default::default()
            },
            content.to_owned(),
        ),
    };
    ParsedNote {
        meta: NoteMeta {
            path: path.to_owned(),
            captured_at: fm.captured_at,
            source: fm.source,
            people: fm.people,
            tags: fm.tags,
            audio_duration_s: fm.audio_duration_s,
            disambiguation_pending: fm.disambiguation_pending,
        },
        body,
    }
}

/// Renders a canonical `notes/YYYY-MM-DD-<slug>.md` document.
pub fn render_note_document(fm: &NoteFrontmatter, title: &str, text: &str) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!(
        "captured_at: {}\n",
        format_utc_iso(fm.captured_at)
    ));
    let source = fm.source.trim();
    out.push_str(&format!(
        "source: {}\n",
        yaml_scalar(if source.is_empty() { "manual" } else { source })
    ));
    if fm.people.is_empty() {
        out.push_str("people: []\n");
    } else {
        out.push_str("people:\n");
        for person in &fm.people {
            out.push_str(&format!("  - {}\n", yaml_scalar(person.trim())));
        }
    }
    if fm.tags.is_empty() {
        out.push_str("tags: []\n");
    } else {
        out.push_str("tags:\n");
        for tag in &fm.tags {
            out.push_str(&format!("  - {}\n", yaml_scalar(tag.trim())));
        }
    }
    if let Some(dur) = fm.audio_duration_s {
        out.push_str(&format!("audio_duration_s: {dur}\n"));
    }
    out.push_str(&format!(
        "disambiguation_pending: {}\n",
        if fm.disambiguation_pending {
            "true"
        } else {
            "false"
        }
    ));
    out.push_str("---\n\n");
    let clean_title = title.replace(['\r', '\n'], " ");
    let clean_title = clean_title.trim();
    let heading = if clean_title.is_empty() {
        "Quick note"
    } else {
        clean_title
    };
    out.push_str(&format!("# {heading}\n\n"));
    out.push_str(text.trim_end());
    out.push('\n');
    out
}

/// Derives a short single-line title from captured note text when no explicit title is supplied.
pub fn derive_note_title(text: &str) -> String {
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Quick note")
        .trim_start_matches('#')
        .trim();
    if first_line.is_empty() {
        return "Quick note".to_owned();
    }
    const MAX_CHARS: usize = 80;
    if first_line.chars().count() <= MAX_CHARS {
        return first_line.to_owned();
    }
    let cut: String = first_line.chars().take(MAX_CHARS - 1).collect();
    let cut = match cut.rfind(char::is_whitespace) {
        Some(pos) if pos >= MAX_CHARS / 2 => &cut[..pos],
        _ => &cut,
    };
    format!("{}…", cut.trim_end())
}

fn parse_note_yaml(yaml: &str, fallback_ts_ms: i64) -> Result<NoteFrontmatter, String> {
    let mut fm = NoteFrontmatter {
        captured_at: fallback_ts_ms,
        source: "manual".to_owned(),
        ..Default::default()
    };
    let lines: Vec<&str> = yaml.lines().collect();
    let mut i = 0usize;
    while i < lines.len() {
        let raw = lines[i].trim_end_matches('\r');
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        if raw.starts_with(' ') || raw.starts_with('\t') {
            i += 1;
            continue;
        }
        let Some((k_raw, v_raw)) = raw.split_once(':') else {
            i += 1;
            continue;
        };
        let key = k_raw.trim();
        let val = strip_inline_comment(v_raw.trim());
        i += 1;
        match key {
            "captured_at" => {
                let s = parse_yaml_string_allow_empty(val, "captured_at")?;
                if let Some(ms) = parse_utc_iso_ms(s.trim()) {
                    fm.captured_at = ms;
                } else if let Ok(n) = s.trim().parse::<i64>() {
                    fm.captured_at = n;
                }
            }
            "source" => {
                let s = parse_yaml_string_allow_empty(val, "source")?;
                if !s.trim().is_empty() {
                    fm.source = s.trim().to_owned();
                }
            }
            "people" => {
                if let Ok((items, next)) = parse_yaml_string_list(val, &lines, i, 0, "people") {
                    fm.people = items;
                    i = next;
                }
            }
            "tags" => {
                if let Ok((items, next)) = parse_yaml_string_list(val, &lines, i, 0, "tags") {
                    fm.tags = items;
                    i = next;
                }
            }
            "audio_duration_s" => {
                let s = parse_yaml_string_allow_empty(val, "audio_duration_s")?;
                fm.audio_duration_s = s.trim().parse::<u32>().ok();
            }
            "disambiguation_pending" => {
                let s = parse_yaml_string_allow_empty(val, "disambiguation_pending")?;
                fm.disambiguation_pending =
                    matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "yes" | "1");
            }
            _ => {}
        }
    }
    Ok(fm)
}

/// Formats Unix milliseconds as `YYYY-MM-DD` (UTC).
pub fn format_utc_date(unix_ms: i64) -> String {
    let secs = unix_ms.div_euclid(1_000);
    let days = secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Formats Unix milliseconds as `YYYY-MM-DDTHH:MM:SSZ` (UTC).
pub fn format_utc_iso(unix_ms: i64) -> String {
    let secs = unix_ms.div_euclid(1_000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let hh = sod / 3_600;
    let mm = (sod % 3_600) / 60;
    let ss = sod % 60;
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// Parses an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ` or with fractional seconds) into Unix ms.
pub fn parse_utc_iso_ms(s: &str) -> Option<i64> {
    let body = s.strip_suffix('Z').or_else(|| s.strip_suffix('z'))?;
    let (date, time) = body.split_once('T').or_else(|| body.split_once('t'))?;
    let mut dp = date.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let m: u32 = dp.next()?.parse().ok()?;
    let d: u32 = dp.next()?.parse().ok()?;
    if dp.next().is_some()
        || !(1970..=9999).contains(&y)
        || !(1..=12).contains(&m)
        || d < 1
        || d > days_in_month(y, m)
    {
        return None;
    }
    let (hms, frac) = match time.split_once('.') {
        Some((h, f)) => (h, Some(f)),
        None => (time, None),
    };
    let mut tp = hms.split(':');
    let hh: i64 = tp.next()?.parse().ok()?;
    let mm: i64 = tp.next()?.parse().ok()?;
    let ss: i64 = tp.next()?.parse().ok()?;
    if tp.next().is_some()
        || !(0..24).contains(&hh)
        || !(0..60).contains(&mm)
        || !(0..60).contains(&ss)
    {
        return None;
    }
    let ms: i64 = if let Some(f) = frac {
        let digits: String = f.chars().take(3).collect();
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let padded = format!("{digits:0<3}");
        padded.parse().ok()?
    } else {
        0
    };
    let days = days_from_civil(y, m, d);
    days.checked_mul(86_400)?
        .checked_add(hh * 3_600 + mm * 60 + ss)?
        .checked_mul(1_000)?
        .checked_add(ms)
}

/// Howard Hinnant's `civil_from_days` algorithm (proleptic Gregorian calendar).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Howard Hinnant's `days_from_civil` algorithm (proleptic Gregorian calendar).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(y) => 29,
        2 => 28,
        _ => 0,
    }
}
