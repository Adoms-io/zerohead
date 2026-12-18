//! Skill path detection, YAML frontmatter parsing/validation/rendering, and index metadata
//! (`plan/33`).

use std::path::Path;

use serde::{Deserialize, Serialize};

pub use crate::frontmatter::split_frontmatter;
use crate::frontmatter::{
    leading_spaces, parse_flow_list, parse_yaml_string, parse_yaml_string_allow_empty,
    parse_yaml_string_list, split_flow_top_level, strip_inline_comment, yaml_scalar,
};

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
/// Canonical wire names. The engine checks these against EffortLevel::ALL so memory
/// can validate documents independently of the client protocol crate.
pub const SKILL_EFFORT_LEVELS: &[&str] = &[
    "off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillArgument {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

/// Parsed structured frontmatter for a skill page.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slash: Option<String>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub user_invocable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<SkillArgument>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
}

impl Default for SkillFrontmatter {
    fn default() -> Self {
        Self {
            name: None,
            description: None,
            when_to_use: None,
            triggers: Vec::new(),
            applies_to: SkillAppliesTo::default(),
            required_connectors: Vec::new(),
            slash: None,
            user_invocable: true,
            argument_hint: None,
            arguments: Vec::new(),
            surfaces: Vec::new(),
            default_model: None,
            default_effort: None,
        }
    }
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
    #[serde(default)]
    pub slash: String,
    #[serde(default = "default_true")]
    pub user_invocable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    #[serde(default)]
    pub arguments: Vec<SkillArgument>,
    #[serde(default)]
    pub surfaces: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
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

/// Personal pages use only the two supported layouts under the install's skills folder.
pub fn is_personal_skill_path(path: &str) -> bool {
    if crate::validate_path(path).is_err() {
        return false;
    }
    match path.strip_prefix("skills/") {
        Some(tail) => match tail.split_once('/') {
            None => true,
            Some((_, file)) => file.eq_ignore_ascii_case("SKILL.md"),
        },
        None => false,
    }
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

fn validate_identifier(value: &str, field: &str, max: usize) -> Result<(), String> {
    if value.is_empty()
        || value.len() > max
        || !value.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || (i > 0 && matches!(b, b'_' | b'-'))
        })
    {
        return Err(format!(
            "frontmatter `{field}` must be 1–{max} lowercase letters, digits, underscores or hyphens, starting with a letter or digit"
        ));
    }
    Ok(())
}

fn single_line(value: &str, field: &str, max: usize) -> Result<(), String> {
    if value
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(format!("frontmatter `{field}` must be one line"));
    }
    if value.chars().count() > max {
        return Err(format!("frontmatter `{field}` is at most {max} characters"));
    }
    Ok(())
}

/// Validates a [`SkillFrontmatter`] against all field length and count rules.
pub fn validate_frontmatter(fm: &SkillFrontmatter) -> Result<(), String> {
    if let Some(slash) = &fm.slash {
        validate_identifier(slash, "slash", 48)?;
    }
    if let Some(hint) = &fm.argument_hint {
        single_line(hint, "argument_hint", 80)?;
    }
    if fm.arguments.len() > 6 {
        return Err("frontmatter arguments may contain at most 6 entries".into());
    }
    for (i, arg) in fm.arguments.iter().enumerate() {
        validate_identifier(&arg.name, "arguments.name", 32)?;
        if fm.arguments[..i].iter().any(|prev| prev.name == arg.name) {
            return Err(format!("duplicate skill argument name {:?}", arg.name));
        }
        single_line(&arg.description, "arguments.description", 120)?;
        if let Some(value) = &arg.default {
            single_line(value, "arguments.default", 120)?;
        }
    }
    if fm.surfaces != ["all"] {
        for (i, surface) in fm.surfaces.iter().enumerate() {
            if fm.surfaces[..i].contains(surface) {
                return Err(format!("duplicate skill surface {surface:?}"));
            }
            if !matches!(surface.as_str(), "chat" | "assistants" | "tasks" | "bridge") {
                return Err(format!(
                    "invalid skill surface {surface:?}, expected chat, assistants, tasks, bridge or all alone"
                ));
            }
        }
    }
    if let Some(model) = &fm.default_model {
        single_line(model, "default_model", 120)?;
    }
    if let Some(effort) = &fm.default_effort {
        single_line(effort, "default_effort", 32)?;
        if !SKILL_EFFORT_LEVELS.contains(&effort.as_str()) {
            return Err(format!(
                "invalid default_effort, expected one of {}",
                SKILL_EFFORT_LEVELS.join(", ")
            ));
        }
    }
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
        slash: fm.slash.clone().unwrap_or_else(|| slug.clone()),
        user_invocable: fm.user_invocable,
        argument_hint: fm.argument_hint.clone(),
        arguments: fm.arguments.clone(),
        surfaces: if fm.surfaces.is_empty() {
            vec!["all".into()]
        } else {
            fm.surfaces.clone()
        },
        default_model: fm.default_model.clone(),
        default_effort: fm.default_effort.clone(),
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

    let has_any = cleaned != SkillFrontmatter::default();

    let mut out = String::new();
    if has_any {
        out.push_str("---\n");
        for (key, value) in [
            ("slash", &cleaned.slash),
            ("argument_hint", &cleaned.argument_hint),
            ("default_model", &cleaned.default_model),
            ("default_effort", &cleaned.default_effort),
        ] {
            if let Some(value) = value {
                out.push_str(&format!("{key}: {}\n", yaml_scalar(value)));
            }
        }
        if !cleaned.user_invocable {
            out.push_str("user_invocable: false\n");
        }
        if !cleaned.arguments.is_empty() {
            out.push_str("arguments:\n");
            for arg in &cleaned.arguments {
                out.push_str(&format!("  - name: {}\n", yaml_scalar(&arg.name)));
                if !arg.description.is_empty() {
                    out.push_str(&format!(
                        "    description: {}\n",
                        yaml_scalar(&arg.description)
                    ));
                }
                if arg.required {
                    out.push_str("    required: true\n");
                }
                if let Some(value) = &arg.default {
                    out.push_str(&format!("    default: {}\n", yaml_scalar(value)));
                }
            }
        }
        if !cleaned.surfaces.is_empty() {
            out.push_str(&format!("surfaces: [{}]\n", cleaned.surfaces.join(", ")));
        }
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
        argument_hint: norm_opt(&fm.argument_hint),
        default_model: norm_opt(&fm.default_model),
        default_effort: norm_opt(&fm.default_effort),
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
        ..fm.clone()
    }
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

fn parse_bool(value: &str, field: &str) -> Result<bool, String> {
    value
        .parse()
        .map_err(|_| format!("{field} must be true or false"))
}

fn argument_field(arg: &mut SkillArgument, item: &str) -> Result<(), String> {
    let (key, value) = item
        .split_once(':')
        .ok_or("expected a key and value in arguments")?;
    let value = strip_inline_comment(value.trim());
    match parse_yaml_string(key.trim(), "arguments")?.as_str() {
        "name" => arg.name = parse_yaml_string(value, "arguments.name")?,
        "description" => {
            arg.description = parse_yaml_string_allow_empty(value, "arguments.description")?
        }
        "required" => arg.required = parse_bool(value, "arguments.required")?,
        "default" => arg.default = Some(parse_yaml_string_allow_empty(value, "arguments.default")?),
        other => return Err(format!("unknown argument field {other:?}")),
    }
    Ok(())
}

fn flow_argument(item: &str) -> Result<SkillArgument, String> {
    let inner = item
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or("expected a mapping in arguments")?;
    let mut arg = SkillArgument::default();
    for field in split_flow_top_level(inner)? {
        argument_field(&mut arg, field)?;
    }
    Ok(arg)
}

fn parse_arguments(val: &str, lines: &[&str], i: &mut usize) -> Result<Vec<SkillArgument>, String> {
    if !val.is_empty() {
        let inner = val
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or("arguments must be a list")?;
        return split_flow_top_level(inner)?
            .into_iter()
            .map(flow_argument)
            .collect();
    }
    let mut args = Vec::new();
    while let Some(line) = lines.get(*i) {
        let item = strip_inline_comment(line.trim());
        if item.is_empty() || item.starts_with('#') {
            *i += 1;
            continue;
        }
        if let Some(rest) = item
            .strip_prefix("- ")
            .or_else(|| (item == "-").then_some(""))
        {
            let rest = rest.trim();
            let mut arg = SkillArgument::default();
            if rest.starts_with('{') {
                arg = flow_argument(rest)?;
            } else if !rest.is_empty() {
                argument_field(&mut arg, rest)?;
            }
            args.push(arg);
        } else if leading_spaces(line) > 0 {
            argument_field(
                args.last_mut().ok_or("expected a list under arguments")?,
                item,
            )?;
        } else {
            break;
        }
        *i += 1;
    }
    Ok(args)
}

fn optional_text(val: &str, key: &str) -> Result<Option<String>, String> {
    let s = parse_yaml_string_allow_empty(val, key)?;
    Ok((!s.trim().is_empty()).then_some(s))
}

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
            "slash" => fm.slash = Some(parse_yaml_string(val, key)?),
            "user_invocable" => fm.user_invocable = parse_bool(val, key)?,
            "argument_hint" => fm.argument_hint = optional_text(val, key)?,
            "arguments" => fm.arguments = parse_arguments(val, &lines, &mut i)?,
            "surfaces" => (fm.surfaces, i) = parse_yaml_string_list(val, &lines, i, 0, key)?,
            "default_model" => fm.default_model = optional_text(val, key)?,
            "default_effort" => fm.default_effort = optional_text(val, key)?,
            "name" => {
                fm.name = Some(parse_yaml_string(val, "name")?);
            }
            "description" => fm.description = optional_text(val, key)?,
            "when_to_use" => fm.when_to_use = optional_text(val, key)?,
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

fn parse_yaml_string_allow_flow(val: &str) -> String {
    if let Ok(s) = parse_yaml_string(val, "applies_to") {
        s
    } else {
        val.to_owned()
    }
}

/// A reserved bare name may still be used as a skill slug.
pub fn is_reserved_slash_command(name: &str) -> bool {
    matches!(
        name,
        "model"
            | "m"
            | "effort"
            | "thinking"
            | "harness"
            | "adapter"
            | "new"
            | "clear"
            | "reset"
            | "compact"
            | "compress"
            | "mode"
            | "company"
            | "cost"
            | "usage"
            | "stop"
            | "cancel"
            | "skills"
            | "help"
    )
}

pub fn is_reserved_bridge_command(name: &str) -> bool {
    is_reserved_slash_command(name)
        || matches!(
            name,
            "status" | "inbox" | "companies" | "use" | "pause" | "resume" | "pair" | "note"
        )
}

fn positional_tokens(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = raw.chars().peekable();
    while tokens.len() < 6 {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut token = String::new();
        let mut quote = None;
        for c in chars.by_ref() {
            if quote == Some(c) {
                quote = None;
            } else if quote.is_none() && c.is_whitespace() {
                break;
            } else if quote.is_none() && token.is_empty() && matches!(c, '\'' | '"') {
                quote = Some(c);
            } else {
                token.push(c);
            }
        }
        tokens.push(token);
    }
    tokens
}

fn placeholder_boundary(tail: &[u8]) -> bool {
    tail.first()
        .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_')
}

/// Scan only the original body. Values and defaults are opaque text, even when they
/// contain placeholders of their own. Unrelated template syntax stays intact.
pub fn substitute_skill_arguments(body: &str, raw_args: &str, defs: &[SkillArgument]) -> String {
    substitute_skill_arguments_until(body, raw_args, defs, usize::MAX)
}

/// Same single pass as `substitute_skill_arguments`, stopping after the first chunk past
/// the caller's cutoff. Repeated placeholders cannot multiply a large request without bound.
/// The caller trims the final chunk to fit its truncation marker.
pub fn substitute_skill_arguments_until(
    body: &str,
    raw_args: &str,
    defs: &[SkillArgument],
    cutoff: usize,
) -> String {
    let raw = raw_args.trim();
    let tokens = positional_tokens(raw);
    let mut rest = body;
    let mut out = String::with_capacity(body.len());
    let mut replaced = false;
    while let Some(i) = rest.find(['$', '{']) {
        if out.len() > cutoff {
            return out;
        }
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if let Some(tail) = rest.strip_prefix("$ARGUMENTS")
            && placeholder_boundary(tail.as_bytes())
        {
            out.push_str(raw);
            rest = tail;
        } else if let [b'$', n @ b'1'..=b'6', tail @ ..] = rest.as_bytes()
            && placeholder_boundary(tail)
        {
            if let Some(value) = tokens.get((n - b'1') as usize) {
                out.push_str(value);
            }
            rest = &rest[2..];
        } else if let Some(after) = rest.strip_prefix("{{")
            && let Some((idx, tail)) = defs.iter().enumerate().find_map(|(idx, arg)| {
                after
                    .strip_prefix(&arg.name)?
                    .strip_prefix("}}")
                    .map(|tail| (idx, tail))
            })
        {
            if let Some(value) = tokens.get(idx).or(defs[idx].default.as_ref()) {
                out.push_str(value);
            }
            rest = tail;
        } else {
            out.push_str(&rest[..1]);
            rest = &rest[1..];
            continue;
        }
        replaced = true;
    }
    out.push_str(rest);
    if !replaced && !raw.is_empty() {
        out.push_str("\n\n## User request\n\n");
        out.push_str(raw);
    }
    out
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
