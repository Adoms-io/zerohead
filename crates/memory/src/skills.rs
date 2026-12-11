//! Skill path detection, YAML frontmatter parsing/validation/rendering, and index metadata
//! (`plan/33`).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Maximum length of `name` in characters.
pub const MAX_SKILL_NAME_CHARS: usize = 80;
/// Maximum length of `description` in characters.
pub const MAX_SKILL_DESCRIPTION_CHARS: usize = 160;
/// Maximum length of `when_to_use` in characters.
pub const MAX_SKILL_WHEN_TO_USE_CHARS: usize = 200;
/// Maximum number of `triggers` phrases.
pub const MAX_SKILL_TRIGGERS: usize = 12;
/// Maximum length of each trigger phrase in characters.
pub const MAX_SKILL_TRIGGER_CHARS: usize = 60;
/// Maximum number of `required_connectors` entries.
pub const MAX_SKILL_CONNECTORS: usize = 12;
/// Maximum length of each connector name in characters.
pub const MAX_SKILL_CONNECTOR_CHARS: usize = 60;
/// Fallback length when extracting `when_to_use` from the first sentence of the body.
const FALLBACK_WHEN_TO_USE_CHARS: usize = 160;

/// Who a skill applies to. Can only narrow visibility — never widens outside `TeamMemory::reaches`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum SkillAppliesTo {
    #[default]
    All,
    Scoped {
        #[serde(default)]
        teams: Vec<String>,
        #[serde(default)]
        agents: Vec<String>,
    },
}

impl SkillAppliesTo {
    pub fn is_all(&self) -> bool {
        matches!(self, Self::All)
    }

    pub fn to_json_string(&self) -> String {
        match self {
            Self::All => "\"all\"".to_owned(),
            Self::Scoped { teams, agents } => serde_json::json!({
                "teams": teams,
                "agents": agents,
            })
            .to_string(),
        }
    }

    pub fn from_json_str(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed == "\"all\"" || trimmed == "all" {
            return Self::All;
        }
        serde_json::from_str::<serde_json::Value>(trimmed)
            .ok()
            .and_then(|v| {
                if v.as_str() == Some("all") {
                    return Some(Self::All);
                }
                let obj = v.as_object()?;
                let teams = obj
                    .get("teams")
                    .and_then(|x| x.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let agents = obj
                    .get("agents")
                    .and_then(|x| x.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                Some(Self::Scoped { teams, agents })
            })
            .unwrap_or(Self::All)
    }
}

/// Parsed structured frontmatter for a skill page.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillFrontmatter {
    pub name: Option<String>,
    pub description: Option<String>,
    pub when_to_use: Option<String>,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub applies_to: SkillAppliesTo,
    #[serde(default)]
    pub required_connectors: Vec<String>,
}

/// Indexed metadata for a skill page stored in `skills_meta`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SkillMeta {
    pub path: String,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub when_to_use: String,
    pub triggers: Vec<String>,
    pub applies_to: SkillAppliesTo,
    pub required_connectors: Vec<String>,
    pub body_bytes: i64,
    pub frontmatter_error: Option<String>,
}

/// Result of parsing a skill document with graceful fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSkill {
    pub meta: SkillMeta,
    pub frontmatter: SkillFrontmatter,
    pub body: String,
}

/// Returns `true` if `path` is a repo skill path: a company/independent-agent skill
/// (`skills/...`) or a team skill (`teams/<team_id>/skills/...`).
///
/// Linked external skills (`external/<source>/<slug>.md`) are virtual paths outside the memory
/// repo and return `false`.
pub fn is_skill_path(path: &str) -> bool {
    if path.starts_with("skills/") {
        return true;
    }
    if let Some(rest) = path.strip_prefix("teams/")
        && let Some((team_id, tail)) = rest.split_once('/')
    {
        return !team_id.is_empty() && tail.starts_with("skills/");
    }
    false
}

/// Returns the team ID if `path` is under `teams/<team_id>/skills/...`.
pub fn skill_team_id(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("teams/")?;
    let (team_id, tail) = rest.split_once('/')?;
    if !team_id.is_empty() && tail.starts_with("skills/") {
        Some(team_id)
    } else {
        None
    }
}

/// Derives the skill slug from a skill path.
///
/// Recognizes both `<prefix>skills/<slug>.md` and `<prefix>skills/<slug>/SKILL.md`
/// (deriving `<slug>` rather than `SKILL`).
pub fn skill_slug(path: &str) -> Option<String> {
    let rest = if let Some(r) = path.strip_prefix("skills/") {
        r
    } else if let Some(r) = path.strip_prefix("teams/") {
        let (team_id, tail) = r.split_once('/')?;
        if team_id.is_empty() {
            return None;
        }
        tail.strip_prefix("skills/")?
    } else {
        let r = path.strip_prefix("external/")?;
        let (source, tail) = r.split_once('/')?;
        if source.is_empty() {
            return None;
        }
        tail
    };

    if rest.is_empty() || !rest.ends_with(".md") {
        return None;
    }

    // `<slug>/SKILL.md` (case-insensitive check for SKILL.md)
    if let Some((parent, file)) = rest.rsplit_once('/')
        && file.eq_ignore_ascii_case("SKILL.md")
        && !parent.is_empty()
    {
        let slug = parent.rsplit('/').next().unwrap_or(parent);
        if !slug.is_empty() {
            return Some(slug.to_owned());
        }
    }

    Path::new(rest)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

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

/// Strictly parses and validates a skill document's frontmatter when present.
/// Plain Markdown without `---` returns `Ok(None)`.
pub fn validate_skill_document(content: &str) -> Result<Option<SkillFrontmatter>, String> {
    let Some((yaml, _body)) = split_frontmatter(content)? else {
        return Ok(None);
    };
    let fm = parse_yaml_frontmatter(yaml)?;
    validate_frontmatter(&fm)?;
    Ok(Some(fm))
}

/// Validates a [`SkillFrontmatter`] against all field length and count rules.
pub fn validate_frontmatter(fm: &SkillFrontmatter) -> Result<(), String> {
    if let Some(name) = &fm.name {
        let t = name.trim();
        if t.is_empty() {
            return Err("frontmatter `name` must not be empty".into());
        }
        if t.contains('\n') || t.contains('\r') {
            return Err("frontmatter `name` must be one line".into());
        }
        if t.chars().count() > MAX_SKILL_NAME_CHARS {
            return Err(format!(
                "frontmatter `name` is at most {MAX_SKILL_NAME_CHARS} characters"
            ));
        }
    }
    if let Some(desc) = &fm.description {
        if desc.contains('\n') || desc.contains('\r') {
            return Err("frontmatter `description` must be one line".into());
        }
        if desc.trim().chars().count() > MAX_SKILL_DESCRIPTION_CHARS {
            return Err(format!(
                "frontmatter `description` is at most {MAX_SKILL_DESCRIPTION_CHARS} characters"
            ));
        }
    }
    if let Some(when) = &fm.when_to_use {
        if when.contains('\n') || when.contains('\r') {
            return Err("frontmatter `when_to_use` must be one line".into());
        }
        if when.trim().chars().count() > MAX_SKILL_WHEN_TO_USE_CHARS {
            return Err(format!(
                "frontmatter `when_to_use` is at most {MAX_SKILL_WHEN_TO_USE_CHARS} characters"
            ));
        }
    }
    if fm.triggers.len() > MAX_SKILL_TRIGGERS {
        return Err(format!(
            "frontmatter `triggers` has at most {MAX_SKILL_TRIGGERS} entries"
        ));
    }
    for trigger in &fm.triggers {
        let t = trigger.trim();
        if t.is_empty() {
            return Err("frontmatter `triggers` entries must not be empty".into());
        }
        if t.contains('\n') || t.contains('\r') {
            return Err("frontmatter `triggers` entries must be one line".into());
        }
        if t.chars().count() > MAX_SKILL_TRIGGER_CHARS {
            return Err(format!(
                "each trigger is at most {MAX_SKILL_TRIGGER_CHARS} characters"
            ));
        }
    }
    if fm.required_connectors.len() > MAX_SKILL_CONNECTORS {
        return Err(format!(
            "frontmatter `required_connectors` has at most {MAX_SKILL_CONNECTORS} entries"
        ));
    }
    for conn in &fm.required_connectors {
        let c = conn.trim();
        if c.is_empty() {
            return Err("frontmatter `required_connectors` entries must not be empty".into());
        }
        if c.contains('\n') || c.contains('\r') {
            return Err("frontmatter `required_connectors` entries must be one line".into());
        }
        if c.chars().count() > MAX_SKILL_CONNECTOR_CHARS {
            return Err(format!(
                "each required connector is at most {MAX_SKILL_CONNECTOR_CHARS} characters"
            ));
        }
    }
    if let SkillAppliesTo::Scoped { teams, agents } = &fm.applies_to {
        for id in teams.iter().chain(agents.iter()) {
            let trimmed = id.trim();
            if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
                return Err("frontmatter `applies_to` ids must be non-empty single lines".into());
            }
        }
    }
    Ok(())
}

/// Parses a skill page with graceful fallback for plain Markdown or malformed frontmatter.
pub fn parse_skill_document(path: &str, content: &str) -> ParsedSkill {
    let slug = skill_slug(path).unwrap_or_else(|| {
        Path::new(path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(path)
            .to_owned()
    });

    let (fm, body, frontmatter_error) = match split_frontmatter(content) {
        Ok(None) => (SkillFrontmatter::default(), content.to_owned(), None),
        Ok(Some((yaml, body))) => match parse_yaml_frontmatter(yaml)
            .and_then(|fm| validate_frontmatter(&fm).map(|()| fm))
        {
            Ok(fm) => (fm, body.to_owned(), None),
            Err(err) => (SkillFrontmatter::default(), content.to_owned(), Some(err)),
        },
        Err(err) => (SkillFrontmatter::default(), content.to_owned(), Some(err)),
    };

    let name = fm
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| first_heading(&body))
        .unwrap_or_else(|| slug.clone());

    let description = fm
        .description
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .to_owned();

    let when_to_use = fm
        .when_to_use
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            if !description.is_empty() {
                Some(description.clone())
            } else {
                None
            }
        })
        .unwrap_or_else(|| first_sentence(&body, FALLBACK_WHEN_TO_USE_CHARS));

    let body_bytes = body.len() as i64;

    let meta = SkillMeta {
        path: path.to_owned(),
        slug,
        name,
        description,
        when_to_use,
        triggers: fm.triggers.clone(),
        applies_to: fm.applies_to.clone(),
        required_connectors: fm.required_connectors.clone(),
        body_bytes,
        frontmatter_error,
    };

    ParsedSkill {
        meta,
        frontmatter: fm,
        body,
    }
}

/// Validates `frontmatter` and serializes a clean Markdown skill document.
pub fn render_skill_document(fm: &SkillFrontmatter, body: &str) -> Result<String, String> {
    let cleaned = normalize_frontmatter(fm);
    validate_frontmatter(&cleaned)?;

    let has_any = cleaned.name.is_some()
        || cleaned.description.is_some()
        || cleaned.when_to_use.is_some()
        || !cleaned.triggers.is_empty()
        || !cleaned.applies_to.is_all()
        || !cleaned.required_connectors.is_empty();

    let mut out = String::new();
    if has_any {
        out.push_str("---\n");
        if let Some(name) = &cleaned.name {
            out.push_str(&format!("name: {}\n", yaml_scalar(name)));
        }
        if let Some(desc) = &cleaned.description {
            out.push_str(&format!("description: {}\n", yaml_scalar(desc)));
        }
        if let Some(when) = &cleaned.when_to_use {
            out.push_str(&format!("when_to_use: {}\n", yaml_scalar(when)));
        }
        if !cleaned.triggers.is_empty() {
            out.push_str("triggers:\n");
            for t in &cleaned.triggers {
                out.push_str(&format!("  - {}\n", yaml_scalar(t)));
            }
        }
        match &cleaned.applies_to {
            SkillAppliesTo::All => {}
            SkillAppliesTo::Scoped { teams, agents } => {
                out.push_str("applies_to:\n");
                if !teams.is_empty() {
                    out.push_str("  teams:\n");
                    for team in teams {
                        out.push_str(&format!("    - {}\n", yaml_scalar(team)));
                    }
                }
                if !agents.is_empty() {
                    out.push_str("  agents:\n");
                    for agent in agents {
                        out.push_str(&format!("    - {}\n", yaml_scalar(agent)));
                    }
                }
            }
        }
        if !cleaned.required_connectors.is_empty() {
            out.push_str("required_connectors:\n");
            for c in &cleaned.required_connectors {
                out.push_str(&format!("  - {}\n", yaml_scalar(c)));
            }
        }
        out.push_str("---\n");
        if !body.is_empty() && !body.starts_with('\n') {
            out.push('\n');
        }
    }
    out.push_str(body);
    Ok(out)
}

fn normalize_frontmatter(fm: &SkillFrontmatter) -> SkillFrontmatter {
    let norm_opt = |opt: &Option<String>| {
        opt.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let applies_to = match &fm.applies_to {
        SkillAppliesTo::All => SkillAppliesTo::All,
        SkillAppliesTo::Scoped { teams, agents } => {
            let teams: Vec<String> = teams
                .iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            let agents: Vec<String> = agents
                .iter()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            if teams.is_empty() && agents.is_empty() {
                SkillAppliesTo::All
            } else {
                SkillAppliesTo::Scoped { teams, agents }
            }
        }
    };
    SkillFrontmatter {
        name: norm_opt(&fm.name),
        description: norm_opt(&fm.description),
        when_to_use: norm_opt(&fm.when_to_use),
        triggers: fm
            .triggers
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        applies_to,
        required_connectors: fm
            .required_connectors
            .iter()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
    }
}

fn yaml_scalar(s: &str) -> String {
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
        || matches!(
            s.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "~" | "yes" | "no"
        );
    if !needs_quotes {
        return s.to_owned();
    }
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\t', "\\t");
    format!("\"{escaped}\"")
}

fn first_heading(body: &str) -> Option<String> {
    body.lines().find_map(|l| {
        let trimmed = l
            .strip_prefix("# ")
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        if trimmed.chars().count() <= MAX_SKILL_NAME_CHARS {
            Some(trimmed.to_owned())
        } else {
            let cut: String = trimmed
                .chars()
                .take(MAX_SKILL_NAME_CHARS.saturating_sub(1))
                .collect();
            Some(format!("{}…", cut.trim_end()))
        }
    })
}

fn first_sentence(body: &str, max_chars: usize) -> String {
    let mut para = String::new();
    let mut in_code_fence = false;
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.starts_with("```") {
            in_code_fence = !in_code_fence;
            continue;
        }
        if in_code_fence {
            continue;
        }
        if line.is_empty() {
            if !para.is_empty() {
                break;
            }
            continue;
        }
        if line.starts_with('#') || line.starts_with("---") {
            if !para.is_empty() {
                break;
            }
            continue;
        }
        if !para.is_empty() {
            para.push(' ');
        }
        para.push_str(line);
    }
    if para.is_empty() {
        return String::new();
    }
    // Cut at the first sentence terminator if one appears before max_chars.
    let mut end_idx = None;
    let chars: Vec<(usize, char)> = para.char_indices().collect();
    for i in 0..chars.len() {
        let (byte_idx, ch) = chars[i];
        if matches!(ch, '.' | '!' | '?') {
            let next_is_space_or_end = chars
                .get(i + 1)
                .map(|(_, next)| next.is_whitespace())
                .unwrap_or(true);
            if next_is_space_or_end {
                end_idx = Some(byte_idx + ch.len_utf8());
                break;
            }
        }
    }
    let sentence = match end_idx {
        Some(idx) => &para[..idx],
        None => &para,
    };
    if sentence.chars().count() <= max_chars {
        sentence.to_owned()
    } else {
        let cut: String = sentence.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{}…", cut.trim_end())
    }
}

/// Minimal, strict YAML parser for the 6 skill frontmatter fields.
fn parse_yaml_frontmatter(yaml: &str) -> Result<SkillFrontmatter, String> {
    let mut fm = SkillFrontmatter::default();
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
            return Err(format!(
                "unexpected indentation on frontmatter line {}: `{trimmed}`",
                i + 1
            ));
        }
        let Some((key_raw, val_raw)) = raw.split_once(':') else {
            return Err(format!(
                "invalid frontmatter line {}: expected `key: value`",
                i + 1
            ));
        };
        let key = key_raw.trim();
        let val = strip_inline_comment(val_raw.trim());
        i += 1;

        match key {
            "name" => {
                fm.name = Some(parse_yaml_string(val, "name")?);
            }
            "description" => {
                if val.is_empty() {
                    fm.description = None;
                } else {
                    let s = parse_yaml_string_allow_empty(val, "description")?;
                    fm.description = if s.trim().is_empty() { None } else { Some(s) };
                }
            }
            "when_to_use" => {
                if val.is_empty() {
                    fm.when_to_use = None;
                } else {
                    let s = parse_yaml_string_allow_empty(val, "when_to_use")?;
                    fm.when_to_use = if s.trim().is_empty() { None } else { Some(s) };
                }
            }
            "triggers" => {
                let (items, next_i) = parse_yaml_string_list(val, &lines, i, 0, "triggers")?;
                fm.triggers = items;
                i = next_i;
            }
            "required_connectors" => {
                let (items, next_i) =
                    parse_yaml_string_list(val, &lines, i, 0, "required_connectors")?;
                fm.required_connectors = items;
                i = next_i;
            }
            "applies_to" => {
                let (applies, next_i) = parse_applies_to(val, &lines, i)?;
                fm.applies_to = applies;
                i = next_i;
            }
            _unknown => {
                // Tolerate unknown top-level frontmatter keys (e.g. `license`, `compatibility`,
                // `metadata`, `allowed-tools`, `argument-hint`, `model` from `.agents/skills/` or
                // `.claude/skills/`) by skipping any indented block or block list belonging to it.
                if val.is_empty() || matches!(val, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
                    while i < lines.len() {
                        let next_raw = lines[i].trim_end_matches('\r');
                        let next_trimmed = next_raw.trim();
                        if next_trimmed.is_empty()
                            || next_trimmed.starts_with('#')
                            || next_raw.starts_with(' ')
                            || next_raw.starts_with('\t')
                            || next_trimmed.starts_with("- ")
                            || next_trimmed == "-"
                        {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }

    Ok(fm)
}

fn parse_applies_to(
    val: &str,
    lines: &[&str],
    mut i: usize,
) -> Result<(SkillAppliesTo, usize), String> {
    if !val.is_empty() {
        let unquoted = parse_yaml_string_allow_flow(val);
        if unquoted == "all" {
            return Ok((SkillAppliesTo::All, i));
        }
        if val.starts_with('{') && val.ends_with('}') {
            let inner = val[1..val.len() - 1].trim();
            let mut teams = Vec::new();
            let mut agents = Vec::new();
            if !inner.is_empty() {
                for entry in split_flow_top_level(inner)? {
                    let Some((k, v)) = entry.split_once(':') else {
                        return Err(format!("invalid `applies_to` entry: `{entry}`"));
                    };
                    match k.trim() {
                        "teams" => teams = parse_flow_list(v.trim(), "applies_to.teams")?,
                        "agents" => agents = parse_flow_list(v.trim(), "applies_to.agents")?,
                        other => {
                            return Err(format!(
                                "unknown `applies_to` key `{other}`; expected `teams` or `agents`"
                            ));
                        }
                    }
                }
            }
            if teams.is_empty() && agents.is_empty() {
                return Ok((SkillAppliesTo::All, i));
            }
            return Ok((SkillAppliesTo::Scoped { teams, agents }, i));
        }
        return Err(format!(
            "invalid `applies_to` value `{val}`; use `all` or a mapping with `teams` / `agents`"
        ));
    }

    // Indented block mapping with `teams:` and/or `agents:`.
    let mut teams = Vec::new();
    let mut agents = Vec::new();
    while i < lines.len() {
        let raw = lines[i].trim_end_matches('\r');
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        let indent = leading_spaces(raw);
        if indent == 0 {
            break;
        }
        let Some((k_raw, v_raw)) = trimmed.split_once(':') else {
            return Err(format!(
                "invalid `applies_to` line {}: expected `teams:` or `agents:`",
                i + 1
            ));
        };
        let k = k_raw.trim();
        let v = strip_inline_comment(v_raw.trim());
        i += 1;
        match k {
            "teams" => {
                let (items, next_i) =
                    parse_yaml_string_list(v, lines, i, indent, "applies_to.teams")?;
                teams = items;
                i = next_i;
            }
            "agents" => {
                let (items, next_i) =
                    parse_yaml_string_list(v, lines, i, indent, "applies_to.agents")?;
                agents = items;
                i = next_i;
            }
            other => {
                return Err(format!(
                    "unknown `applies_to` key `{other}`; expected `teams` or `agents`"
                ));
            }
        }
    }
    if teams.is_empty() && agents.is_empty() {
        Ok((SkillAppliesTo::All, i))
    } else {
        Ok((SkillAppliesTo::Scoped { teams, agents }, i))
    }
}

fn parse_yaml_string_list(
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

fn parse_flow_list(val: &str, field: &str) -> Result<Vec<String>, String> {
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

fn split_flow_top_level(input: &str) -> Result<Vec<&str>, String> {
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

fn parse_yaml_string_allow_empty(val: &str, field: &str) -> Result<String, String> {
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

fn parse_yaml_string(val: &str, field: &str) -> Result<String, String> {
    let parsed = parse_yaml_string_allow_empty(val, field)?;
    if parsed.trim().is_empty() {
        return Err(format!("frontmatter `{field}` must not be empty"));
    }
    Ok(parsed)
}

fn parse_yaml_string_allow_flow(val: &str) -> String {
    if let Ok(s) = parse_yaml_string(val, "applies_to") {
        s
    } else {
        val.to_owned()
    }
}

fn strip_inline_comment(val: &str) -> &str {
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

fn leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_company_team_and_skill_md_paths() {
        assert!(is_skill_path("skills/cold-outreach.md"));
        assert!(is_skill_path("skills/cold-outreach/SKILL.md"));
        assert!(is_skill_path("teams/t_eng/skills/release.md"));
        assert!(is_skill_path("teams/t_eng/skills/release/SKILL.md"));
        assert!(!is_skill_path("knowledge/architecture.md"));
        assert!(!is_skill_path("teams/t_eng/notes.md"));

        assert_eq!(
            skill_slug("skills/cold-outreach.md").as_deref(),
            Some("cold-outreach")
        );
        assert_eq!(
            skill_slug("skills/cold-outreach/SKILL.md").as_deref(),
            Some("cold-outreach")
        );
        assert_eq!(
            skill_slug("teams/t_eng/skills/release/SKILL.md").as_deref(),
            Some("release")
        );
        assert_eq!(
            skill_slug("external/repo/deploy.md").as_deref(),
            Some("deploy")
        );
        assert_eq!(skill_team_id("skills/a.md"), None);
        assert_eq!(skill_team_id("teams/t_eng/skills/a.md"), Some("t_eng"));
    }

    #[test]
    fn parses_full_frontmatter_and_roundtrips() {
        let doc = "\
---
name: Cold outreach follow-up
description: Draft and queue personalized follow-up emails for warm sponsor leads
when_to_use: When drafting, reviewing, or sending sponsor or cold outreach emails
triggers:
  - cold email
  - sponsor outreach
  - follow-up
applies_to:
  teams:
    - t_sales
  agents:
    - a_ada
required_connectors:
  - gmail
---

# Cold outreach follow-up

1. Check `knowledge/sponsors.md`.
";
        let parsed = parse_skill_document("skills/cold-outreach.md", doc);
        assert_eq!(parsed.meta.frontmatter_error, None);
        assert_eq!(parsed.meta.slug, "cold-outreach");
        assert_eq!(parsed.meta.name, "Cold outreach follow-up");
        assert_eq!(
            parsed.meta.description,
            "Draft and queue personalized follow-up emails for warm sponsor leads"
        );
        assert_eq!(
            parsed.meta.when_to_use,
            "When drafting, reviewing, or sending sponsor or cold outreach emails"
        );
        assert_eq!(
            parsed.meta.triggers,
            vec!["cold email", "sponsor outreach", "follow-up"]
        );
        assert_eq!(
            parsed.meta.applies_to,
            SkillAppliesTo::Scoped {
                teams: vec!["t_sales".into()],
                agents: vec!["a_ada".into()],
            }
        );
        assert_eq!(parsed.meta.required_connectors, vec!["gmail"]);

        let rendered = render_skill_document(&parsed.frontmatter, &parsed.body).unwrap();
        let reparsed = parse_skill_document("skills/cold-outreach.md", &rendered);
        assert_eq!(reparsed.meta.frontmatter_error, None);
        assert_eq!(reparsed.frontmatter, parsed.frontmatter);
    }

    #[test]
    fn falls_back_gracefully_for_plain_markdown_and_malformed_frontmatter() {
        let plain = "# Release checklist\n\nRun tests before tagging a release. Then publish.\n";
        let parsed = parse_skill_document("skills/release/SKILL.md", plain);
        assert_eq!(parsed.meta.frontmatter_error, None);
        assert_eq!(parsed.meta.slug, "release");
        assert_eq!(parsed.meta.name, "Release checklist");
        assert_eq!(
            parsed.meta.when_to_use,
            "Run tests before tagging a release."
        );

        let malformed = "---\nname: Unclosed\nbody without closing fence\n";
        let parsed_bad = parse_skill_document("skills/broken.md", malformed);
        assert!(parsed_bad.meta.frontmatter_error.is_some());
        assert_eq!(parsed_bad.meta.slug, "broken");
        assert!(validate_skill_document(malformed).is_err());

        // Very long first heading is truncated to MAX_SKILL_NAME_CHARS.
        let long_h1 = format!("# {}\n\nBody.\n", "x".repeat(120));
        let parsed_long = parse_skill_document("skills/long.md", &long_h1);
        assert!(parsed_long.meta.name.chars().count() <= MAX_SKILL_NAME_CHARS);
    }

    #[test]
    fn ignores_unknown_top_level_frontmatter_keys_while_validating_known_ones() {
        let doc = "\
---
name: Code review
description:
when_to_use: When reviewing a pull request
license: MIT
compatibility: claude-code, codex
allowed-tools: [Read, Grep]
argument-hint: <pr-number>
model: claude-sonnet-4-6
metadata:
  author: team
  version: 2
applies_to: {}
---
# Code review

Check tests and edge cases.
";
        let fm = validate_skill_document(doc).unwrap().unwrap();
        assert_eq!(fm.name.as_deref(), Some("Code review"));
        assert_eq!(fm.description, None);
        assert_eq!(
            fm.when_to_use.as_deref(),
            Some("When reviewing a pull request")
        );
        assert_eq!(fm.applies_to, SkillAppliesTo::All);

        let parsed = parse_skill_document("skills/code-review/SKILL.md", doc);
        assert_eq!(parsed.meta.frontmatter_error, None);
        assert_eq!(parsed.meta.name, "Code review");
        assert_eq!(parsed.meta.applies_to, SkillAppliesTo::All);

        // Known fields are still strictly validated alongside unknown keys.
        let invalid_known = format!(
            "---\nlicense: MIT\nname: {}\n---\nBody\n",
            "a".repeat(MAX_SKILL_NAME_CHARS + 1)
        );
        assert!(validate_skill_document(&invalid_known).is_err());

        // Tab before `#` round-trips cleanly through yaml_scalar.
        let tab_fm = SkillFrontmatter {
            name: Some("Tab\t# comment".into()),
            ..Default::default()
        };
        let rendered = render_skill_document(&tab_fm, "Body\n").unwrap();
        let reparsed = parse_skill_document("skills/tab.md", &rendered);
        assert_eq!(reparsed.meta.frontmatter_error, None);
        assert_eq!(reparsed.meta.name, "Tab\t# comment");
    }

    #[test]
    fn enforces_field_limits_on_strict_validation() {
        let too_long_name = format!("---\nname: {}\n---\nBody", "a".repeat(81));
        assert!(validate_skill_document(&too_long_name).is_err());

        let too_many_triggers = format!(
            "---\ntriggers: [{}]\n---\nBody",
            (0..13)
                .map(|i| format!("t{i}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        assert!(validate_skill_document(&too_many_triggers).is_err());

        let inline_applies = "---\napplies_to: { teams: [\"t1\"], agents: [\"a1\"] }\n---\nBody";
        let fm = validate_skill_document(inline_applies).unwrap().unwrap();
        assert_eq!(
            fm.applies_to,
            SkillAppliesTo::Scoped {
                teams: vec!["t1".into()],
                agents: vec!["a1".into()],
            }
        );
    }
}
