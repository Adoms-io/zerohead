//! Canonical `people/` Markdown pages, rebuildable metadata, and 3-tier people resolver.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::frontmatter::{
    parse_yaml_string_allow_empty, parse_yaml_string_list, parse_yaml_string_map,
    split_frontmatter, strip_inline_comment, yaml_scalar,
};
use crate::phonetic::double_metaphone;
use crate::trigram::trigram_similarity;

/// Default maximum number of candidates returned by [`resolve_person`].
pub const DEFAULT_MAX_CANDIDATES: usize = 5;

/// Minimum trigram Dice similarity for Tier 2 matches.
const TRIGRAM_THRESHOLD: f64 = 0.60;
/// Top confidence below this (in hundredths, `0.85`) triggers disambiguation.
const CONFIDENCE_DISAMBIGUATION_FLOOR_HUNDREDTHS: i32 = 85;
/// Gap between the top two candidates below this (in hundredths, `0.08`) triggers disambiguation.
const CLOSE_CANDIDATE_GAP_HUNDREDTHS: i32 = 8;
/// Maximum number of extracted mentions evaluated per transcript.
const MAX_EXTRACTED_MENTIONS: usize = 20;

/// Returns `true` for paths inside the top-level `people/` folder.
pub fn is_person_path(path: &str) -> bool {
    path.starts_with("people/")
}

/// Extracts the file-stem slug from a `people/<slug>.md` path.
pub fn person_slug(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(path)
        .to_owned()
}

/// Frontmatter fields of a `people/<slug>.md` page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonFrontmatter {
    pub name: String,
    pub aliases: Vec<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub role: Option<String>,
    pub handles: BTreeMap<String, String>,
}

/// Rebuildable index row stored in `people_meta`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonMeta {
    pub path: String,
    pub slug: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub role: Option<String>,
    pub handles: BTreeMap<String, String>,
}

/// Parsed person page with metadata and Markdown body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPerson {
    pub meta: PersonMeta,
    pub body: String,
}

/// One candidate returned by [`resolve_person`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PersonMatch {
    pub path: String,
    pub slug: String,
    pub name: String,
    pub email: Option<String>,
    pub role: Option<String>,
    pub confidence: f64,
    /// `"exact"`, `"trigram"`, or `"phonetic"`.
    pub tier: &'static str,
    pub matched_field: String,
    pub matched_value: String,
}

/// Per-query result from [`resolve_person`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PersonResolution {
    pub query: String,
    pub candidates: Vec<PersonMatch>,
    pub requires_disambiguation: bool,
}

/// Parses a `people/*.md` document gracefully so indexing never fails on freeform edits.
pub fn parse_person_document(path: &str, content: &str) -> ParsedPerson {
    let slug = person_slug(path);
    let (fm, body) = match split_frontmatter(content) {
        Ok(Some((yaml, body))) => (parse_person_yaml(yaml), body.to_owned()),
        Ok(None) | Err(_) => (PersonFrontmatter::default(), content.to_owned()),
    };
    let name = if fm.name.trim().is_empty() {
        first_heading(&body).unwrap_or_else(|| slug.clone())
    } else {
        fm.name.trim().to_owned()
    };
    ParsedPerson {
        meta: PersonMeta {
            path: path.to_owned(),
            slug,
            name,
            aliases: fm.aliases,
            email: fm.email,
            phone: fm.phone,
            role: fm.role,
            handles: fm.handles,
        },
        body,
    }
}

/// Renders a canonical `people/<slug>.md` document.
pub fn render_person_document(fm: &PersonFrontmatter, notes: Option<&str>) -> String {
    let mut out = String::new();
    let name = fm.name.replace(['\r', '\n'], " ");
    let name = name.trim();
    out.push_str("---\n");
    out.push_str(&format!("name: {}\n", yaml_scalar(name)));
    if fm.aliases.is_empty() {
        out.push_str("aliases: []\n");
    } else {
        out.push_str("aliases:\n");
        for alias in &fm.aliases {
            let trimmed = alias.trim();
            if !trimmed.is_empty() {
                out.push_str(&format!("  - {}\n", yaml_scalar(trimmed)));
            }
        }
    }
    out.push_str(&format!(
        "email: {}\n",
        yaml_scalar(fm.email.as_deref().map(str::trim).unwrap_or(""))
    ));
    out.push_str(&format!(
        "phone: {}\n",
        yaml_scalar(fm.phone.as_deref().map(str::trim).unwrap_or(""))
    ));
    out.push_str(&format!(
        "role: {}\n",
        yaml_scalar(fm.role.as_deref().map(str::trim).unwrap_or(""))
    ));
    if fm.handles.is_empty() {
        out.push_str("handles: {}\n");
    } else {
        out.push_str("handles:\n");
        for (k, v) in &fm.handles {
            let k = k.trim();
            let v = v.trim();
            if !k.is_empty() && !v.is_empty() {
                out.push_str(&format!("  {}: {}\n", yaml_scalar(k), yaml_scalar(v)));
            }
        }
    }
    out.push_str("---\n\n");
    out.push_str(&format!("# {name}\n"));
    if let Some(body) = notes.map(str::trim).filter(|s| !s.is_empty()) {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
    out
}

fn parse_person_yaml(yaml: &str) -> PersonFrontmatter {
    let mut fm = PersonFrontmatter::default();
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
            "name" => {
                if let Ok(s) = parse_yaml_string_allow_empty(val, "name") {
                    fm.name = s.trim().to_owned();
                }
            }
            "aliases" => {
                if let Ok((items, next)) = parse_yaml_string_list(val, &lines, i, 0, "aliases") {
                    fm.aliases = items;
                    i = next;
                }
            }
            "email" => {
                if let Ok(s) = parse_yaml_string_allow_empty(val, "email") {
                    let t = s.trim();
                    fm.email = (!t.is_empty()).then(|| t.to_owned());
                }
            }
            "phone" => {
                if let Ok(s) = parse_yaml_string_allow_empty(val, "phone") {
                    let t = s.trim();
                    fm.phone = (!t.is_empty()).then(|| t.to_owned());
                }
            }
            "role" => {
                if let Ok(s) = parse_yaml_string_allow_empty(val, "role") {
                    let t = s.trim();
                    fm.role = (!t.is_empty()).then(|| t.to_owned());
                }
            }
            "handles" => {
                if let Ok((map, next)) = parse_yaml_string_map(val, &lines, i, 0, "handles") {
                    fm.handles = map;
                    i = next;
                }
            }
            _ => {}
        }
    }
    fm
}

fn first_heading(body: &str) -> Option<String> {
    body.lines()
        .find_map(|l| {
            l.strip_prefix("# ")
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_owned)
}

/// Resolves a single `query` against `people` using the 3-tier pipeline:
///
/// 1. **Exact** (`confidence = 1.0`): case-insensitive trimmed equality against `name`, `aliases`,
///    `email`, or `handles` values.
/// 2. **Trigram** (`s >= 0.60`): padded Unicode Dice similarity against full `name`, individual
///    name words, and each alias; `confidence = round((0.40 + 0.60 * s) * 100) / 100`.
/// 3. **Double Metaphone**: primary/secondary 4-char codes on query tokens vs first name, last
///    name, and aliases; strength `1.0` / `0.9` / `0.8`,
///    `confidence = round((0.65 + 0.15 * strength) * 100) / 100`.
///
/// `requires_disambiguation` is `true` if the top candidate's confidence `< 0.85`, multiple
/// Tier 1 exact matches exist, or the second candidate is within `0.08` of the top candidate.
pub fn resolve_person(
    people: &[PersonMeta],
    query: &str,
    max_candidates: usize,
) -> PersonResolution {
    let trimmed = query.trim();
    if trimmed.is_empty() || max_candidates == 0 || people.is_empty() {
        return PersonResolution {
            query: trimmed.to_owned(),
            candidates: Vec::new(),
            requires_disambiguation: false,
        };
    }
    let q_lower = trimmed.to_lowercase();

    // Tier 1: Exact match.
    let mut exact: Vec<PersonMatch> = Vec::new();
    for person in people {
        if let Some((field, value)) = exact_match(person, &q_lower) {
            exact.push(PersonMatch {
                path: person.path.clone(),
                slug: person.slug.clone(),
                name: person.name.clone(),
                email: person.email.clone(),
                role: person.role.clone(),
                confidence: 1.0,
                tier: "exact",
                matched_field: field,
                matched_value: value,
            });
        }
    }
    if !exact.is_empty() {
        exact.sort_by(|a, b| a.slug.cmp(&b.slug).then_with(|| a.path.cmp(&b.path)));
        let requires_disambiguation = exact.len() > 1;
        exact.truncate(max_candidates);
        return PersonResolution {
            query: trimmed.to_owned(),
            candidates: exact,
            requires_disambiguation,
        };
    }

    // Tier 2 (trigram) and Tier 3 (Double Metaphone): keep best match per unique full path.
    let mut best_by_path: HashMap<&str, PersonMatch> = HashMap::new();
    let q_tokens = query_tokens(trimmed);

    for person in people {
        let trigram_cand = best_trigram_match(person, &q_lower);
        let phonetic_cand = best_phonetic_match(person, &q_tokens);

        let chosen = match (trigram_cand, phonetic_cand) {
            (Some(t), Some(p)) => {
                if p.confidence > t.confidence {
                    Some(p)
                } else {
                    Some(t)
                }
            }
            (Some(t), None) => Some(t),
            (None, Some(p)) => Some(p),
            (None, None) => None,
        };
        if let Some(cand) = chosen {
            match best_by_path.get(person.path.as_str()) {
                Some(prev) if prev.confidence >= cand.confidence => {}
                _ => {
                    best_by_path.insert(person.path.as_str(), cand);
                }
            }
        }
    }

    let mut candidates: Vec<PersonMatch> = best_by_path.into_values().collect();
    candidates.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| a.slug.cmp(&b.slug))
            .then_with(|| a.path.cmp(&b.path))
    });

    let requires_disambiguation = needs_disambiguation(&candidates);

    candidates.truncate(max_candidates);
    PersonResolution {
        query: trimmed.to_owned(),
        candidates,
        requires_disambiguation,
    }
}

fn exact_match(person: &PersonMeta, q_lower: &str) -> Option<(String, String)> {
    if person.name.trim().to_lowercase() == q_lower {
        return Some(("name".to_owned(), person.name.clone()));
    }
    for alias in &person.aliases {
        if alias.trim().to_lowercase() == q_lower {
            return Some(("alias".to_owned(), alias.clone()));
        }
    }
    if let Some(email) = &person.email {
        let t = email.trim();
        if !t.is_empty() && t.to_lowercase() == q_lower {
            return Some(("email".to_owned(), email.clone()));
        }
    }
    for (platform, handle) in &person.handles {
        let t = handle.trim();
        if !t.is_empty() && t.to_lowercase() == q_lower {
            return Some((format!("handles.{platform}"), handle.clone()));
        }
    }
    None
}

fn best_trigram_match(person: &PersonMeta, q_lower: &str) -> Option<PersonMatch> {
    let mut best: Option<(f64, String, String)> = None;
    let mut consider = |s: f64, field: &str, value: &str| {
        if s >= TRIGRAM_THRESHOLD && best.as_ref().is_none_or(|(prev, _, _)| s > *prev) {
            best = Some((s, field.to_owned(), value.to_owned()));
        }
    };

    consider(
        trigram_similarity(q_lower, &person.name.to_lowercase()),
        "name",
        &person.name,
    );
    for word in person.name.split_whitespace() {
        consider(
            trigram_similarity(q_lower, &word.to_lowercase()),
            "name",
            word,
        );
    }
    for alias in &person.aliases {
        consider(
            trigram_similarity(q_lower, &alias.to_lowercase()),
            "alias",
            alias,
        );
    }

    best.map(|(s, field, value)| {
        let confidence = ((0.40 + 0.60 * s) * 100.0).round() / 100.0;
        PersonMatch {
            path: person.path.clone(),
            slug: person.slug.clone(),
            name: person.name.clone(),
            email: person.email.clone(),
            role: person.role.clone(),
            confidence,
            tier: "trigram",
            matched_field: field,
            matched_value: value,
        }
    })
}

fn best_phonetic_match(
    person: &PersonMeta,
    q_tokens: &[(&str, (String, String))],
) -> Option<PersonMatch> {
    if q_tokens.is_empty() {
        return None;
    }
    let mut targets: Vec<(&str, &str)> = Vec::new();
    let words: Vec<&str> = person.name.split_whitespace().collect();
    if let Some(first) = words.first() {
        targets.push(("name", first));
    }
    if words.len() > 1
        && let Some(last) = words.last()
    {
        targets.push(("name", last));
    }
    for alias in &person.aliases {
        targets.push(("alias", alias.as_str()));
        for w in alias.split_whitespace() {
            if w != alias.as_str() {
                targets.push(("alias", w));
            }
        }
    }

    let mut best: Option<(f64, String, String)> = None;
    for (field, target_val) in targets {
        let (tp, ts) = double_metaphone(target_val);
        if tp.is_empty() && ts.is_empty() {
            continue;
        }
        for (_, (qp, qs)) in q_tokens {
            if let Some(strength) = phonetic_strength(qp, qs, &tp, &ts)
                && best.as_ref().is_none_or(|(prev, _, _)| strength > *prev)
            {
                best = Some((strength, field.to_owned(), target_val.to_owned()));
            }
        }
    }

    best.map(|(strength, field, value)| {
        let confidence = ((0.65 + 0.15 * strength) * 100.0).round() / 100.0;
        PersonMatch {
            path: person.path.clone(),
            slug: person.slug.clone(),
            name: person.name.clone(),
            email: person.email.clone(),
            role: person.role.clone(),
            confidence,
            tier: "phonetic",
            matched_field: field,
            matched_value: value,
        }
    })
}

fn phonetic_strength(qp: &str, qs: &str, tp: &str, ts: &str) -> Option<f64> {
    if !qp.is_empty() && qp == tp {
        Some(1.0)
    } else if (!qp.is_empty() && qp == ts) || (!qs.is_empty() && qs == tp) {
        Some(0.9)
    } else if !qs.is_empty() && qs == ts {
        Some(0.8)
    } else {
        None
    }
}

fn query_tokens(query: &str) -> Vec<(&str, (String, String))> {
    query
        .split_whitespace()
        .filter(|t| t.chars().any(char::is_alphabetic))
        .filter_map(|t| {
            let codes = double_metaphone(t);
            if codes.0.is_empty() && codes.1.is_empty() {
                None
            } else {
                Some((t, codes))
            }
        })
        .collect()
}

/// Lightweight mention extractor for transcripts: pulls `@handles`, emails, and capitalized name
/// spans while filtering common English sentence-start stopwords.
pub fn extract_mentions(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut i = 0usize;
    while i < tokens.len() && out.len() < MAX_EXTRACTED_MENTIONS {
        let raw = tokens[i];
        let trimmed = raw.trim_matches(|c: char| {
            matches!(
                c,
                ',' | '.' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']' | '"' | '\''
            )
        });
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        if trimmed.starts_with('@') && trimmed.len() >= 2 {
            push_unique_mention(&mut out, &mut seen, trimmed);
            i += 1;
            continue;
        }
        if trimmed.contains('@') && trimmed.contains('.') {
            push_unique_mention(&mut out, &mut seen, trimmed);
            i += 1;
            continue;
        }
        if is_capitalized_name_word(trimmed) {
            let mut phrase = vec![trimmed];
            let mut ends_sentence = raw.ends_with(['.', ',', ';', ':', '!', '?']);
            while !ends_sentence && phrase.len() < 3 && i + phrase.len() < tokens.len() {
                let next_raw = tokens[i + phrase.len()];
                let next_trimmed = next_raw.trim_matches(|c: char| {
                    matches!(
                        c,
                        ',' | '.' | ';' | ':' | '!' | '?' | '(' | ')' | '[' | ']' | '"' | '\''
                    )
                });
                if is_capitalized_name_word(next_trimmed) && !is_stopword(next_trimmed) {
                    phrase.push(next_trimmed);
                    ends_sentence = next_raw.ends_with(['.', ',', ';', ':', '!', '?']);
                } else {
                    break;
                }
            }
            if phrase.len() >= 2 {
                // Skip leading stopword like "Ask Sarah Chen" -> "Sarah Chen".
                let start = usize::from(is_stopword(phrase[0]));
                let joined = phrase[start..].join(" ");
                if !joined.is_empty() && !is_stopword(&joined) {
                    push_unique_mention(&mut out, &mut seen, &joined);
                }
            } else if !is_stopword(trimmed) {
                push_unique_mention(&mut out, &mut seen, trimmed);
            }
            i += phrase.len();
            continue;
        }
        i += 1;
    }
    out
}

fn push_unique_mention(out: &mut Vec<String>, seen: &mut HashSet<String>, cand: &str) {
    if out.len() >= MAX_EXTRACTED_MENTIONS {
        return;
    }
    let trimmed = cand.trim();
    if trimmed.len() < 2 {
        return;
    }
    if seen.insert(trimmed.to_lowercase()) {
        out.push(trimmed.to_owned());
    }
}

/// Extracts candidate mentions from `text` and resolves them against `people`, returning only
/// mentions that matched at least one candidate.
pub fn resolve_mentions(
    people: &[PersonMeta],
    text: &str,
    max_candidates: usize,
) -> Vec<PersonResolution> {
    if people.is_empty() || text.trim().is_empty() {
        return Vec::new();
    }
    let mentions = extract_mentions(text);
    let mut results = Vec::new();
    for mention in mentions {
        let res = resolve_person(people, &mention, max_candidates);
        if !res.candidates.is_empty() {
            results.push(res);
        }
    }
    results
}

fn is_capitalized_name_word(word: &str) -> bool {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    if rest.is_empty() {
        return false;
    }
    rest.iter().any(|c| c.is_lowercase())
        && rest
            .iter()
            .all(|c| c.is_alphabetic() || *c == '-' || *c == '\'')
}

fn is_stopword(word: &str) -> bool {
    matches!(
        word.to_ascii_lowercase().as_str(),
        "the"
            | "this"
            | "that"
            | "these"
            | "those"
            | "today"
            | "tomorrow"
            | "yesterday"
            | "monday"
            | "tuesday"
            | "wednesday"
            | "thursday"
            | "friday"
            | "saturday"
            | "sunday"
            | "january"
            | "february"
            | "march"
            | "april"
            | "may"
            | "june"
            | "july"
            | "august"
            | "september"
            | "october"
            | "november"
            | "december"
            | "please"
            | "remember"
            | "follow"
            | "check"
            | "call"
            | "email"
            | "send"
            | "schedule"
            | "meeting"
            | "note"
            | "notes"
            | "need"
            | "make"
            | "update"
            | "review"
            | "talk"
            | "ask"
            | "tell"
            | "also"
            | "next"
            | "first"
            | "last"
            | "after"
            | "before"
            | "when"
            | "what"
            | "where"
            | "who"
            | "why"
            | "how"
            | "yes"
            | "no"
            | "okay"
            | "ok"
            | "hi"
            | "hey"
            | "hello"
            | "thanks"
            | "thank"
            | "we"
            | "they"
            | "he"
            | "she"
            | "it"
            | "you"
            | "our"
            | "my"
            | "his"
            | "her"
            | "their"
            | "its"
            | "and"
            | "but"
            | "for"
            | "with"
            | "from"
            | "about"
            | "into"
            | "over"
            | "under"
            | "just"
            | "maybe"
            | "probably"
            | "action"
            | "todo"
            | "summary"
            | "idea"
            | "quick"
    )
}

fn confidence_hundredths(c: f64) -> i32 {
    (c * 100.0).round() as i32
}

fn needs_disambiguation(candidates: &[PersonMatch]) -> bool {
    let Some(top) = candidates.first() else {
        return false;
    };
    let top_h = confidence_hundredths(top.confidence);
    if top_h < CONFIDENCE_DISAMBIGUATION_FLOOR_HUNDREDTHS {
        return true;
    }
    candidates.get(1).is_some_and(|second| {
        let second_h = confidence_hundredths(second.confidence);
        top_h - second_h < CLOSE_CANDIDATE_GAP_HUNDREDTHS
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stub_match(slug: &str, confidence: f64) -> PersonMatch {
        PersonMatch {
            path: format!("people/{slug}.md"),
            slug: slug.to_owned(),
            name: slug.to_owned(),
            email: None,
            role: None,
            confidence,
            tier: "trigram",
            matched_field: "name".to_owned(),
            matched_value: slug.to_owned(),
        }
    }

    #[test]
    fn disambiguation_gap_uses_integer_hundredths() {
        // In IEEE-754 f64, `1.00 - 0.92 == 0.07999999999999996 < 0.08`.
        // Comparing integer hundredths ensures an exact 0.08 gap does not falsely disambiguate.
        let exact_gap = vec![stub_match("a", 1.00), stub_match("b", 0.92)];
        assert!(!needs_disambiguation(&exact_gap));

        let narrow_gap = vec![stub_match("a", 1.00), stub_match("b", 0.93)];
        assert!(needs_disambiguation(&narrow_gap));

        let exact_floor = vec![stub_match("a", 0.85)];
        assert!(!needs_disambiguation(&exact_floor));

        let below_floor = vec![stub_match("a", 0.84)];
        assert!(needs_disambiguation(&below_floor));
    }
}
