//! An agent's `adapter_config`: what each adapter accepts, and how secrets stay on the server
//! (design section 5, "Agent settings").
//!
//! The values under `env` and `headers` are secrets. [`mask`] is what any client is shown: the
//! names stay, every value becomes the marker `{"set": true}`. [`prepare`] is what a client's
//! save goes through: it checks the settings against the adapter and turns each marker back into
//! the value that was saved, so the marker can never end up stored as a value.

use serde_json::{Map, Value, json};
use zerohead_core::{AdapterKind, Agent, Event, enum_str};

/// What a client sees in place of a saved secret value.
pub fn marker() -> Value {
    json!({"set": true})
}

fn delegated_key(key: &str) -> bool {
    matches!(key, "model" | "effort" | "provider" | "thinking" | "agent")
}

pub(crate) fn check_delegated(config: &Value) -> Result<(), String> {
    check_strings(config)?;
    if let Some(key) = config
        .as_object()
        .unwrap()
        .keys()
        .find(|key| !delegated_key(key))
    {
        return Err(format!(
            "adapter_config must not set `{key}`: only the owner can change this setting"
        ));
    }
    Ok(())
}

/// Patches only delegated settings. Changing harnesses with an owner-controlled setting
/// would change what policy the harness enforces, so that change requires the owner.
pub(crate) fn for_delegated_update(
    current: AdapterKind,
    stored: &Value,
    next: Option<AdapterKind>,
    sent: Option<&Value>,
) -> Result<Option<Value>, String> {
    let kind = next.unwrap_or(current);
    if kind == current && sent.is_none() {
        return Ok(None);
    }
    let stored = stored.as_object().cloned().unwrap_or_default();
    if kind != current && stored.keys().any(|key| !delegated_key(key)) {
        return Err("Only the owner can switch an adapter with owner-controlled settings.".into());
    }
    let mut delegated = Map::new();
    if kind == current {
        delegated.extend(
            stored
                .iter()
                .filter(|(key, _)| delegated_key(key))
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    if let Some(sent) = sent.and_then(Value::as_object) {
        delegated.extend(sent.clone());
    }
    let mut prepared = prepare(kind, None, &Value::Object(delegated))?;
    prepared
        .as_object_mut()
        .unwrap()
        .extend(stored.into_iter().filter(|(key, _)| !delegated_key(key)));
    Ok(Some(prepared))
}

/// Checks that no string inside `config` contains disallowed control or invisible formatting
/// characters (for `hire_agent` and `agent_update`).
///
/// Non-secret keys and values must be single-line with no control or formatting characters.
/// Inside `env` and `headers`, keys follow the same rule and values reject control characters
/// other than newline and tab as well as formatting characters, never echoing secret values.
pub fn check_strings(config: &Value) -> Result<(), String> {
    let Some(obj) = config.as_object() else {
        return Err("adapter_config must be an object".to_owned());
    };
    for (key, value) in obj {
        if key.chars().any(crate::hiring::hidden) {
            return Err("adapter_config keys must not contain control characters".to_owned());
        }
        if matches!(key.as_str(), "env" | "headers") {
            if let Some(rows) = value.as_object() {
                for (name, entry) in rows {
                    if name.chars().any(crate::hiring::hidden) {
                        return Err(format!(
                            "adapter_config.{key} names must be one line with no control characters"
                        ));
                    }
                    if let Some(text) = entry.as_str()
                        && crate::hiring::has_disallowed_control_chars(text)
                    {
                        return Err(format!(
                            "adapter_config.{key}.{name}: must not contain control characters other than newline and tab"
                        ));
                    }
                }
            } else {
                check_value_strings(key, value)?;
            }
        } else {
            check_value_strings(key, value)?;
        }
    }
    Ok(())
}

fn check_value_strings(key: &str, value: &Value) -> Result<(), String> {
    match value {
        Value::String(text) => {
            if text.chars().any(crate::hiring::hidden) {
                return Err(format!(
                    "adapter_config.{key} must be one line with no control characters"
                ));
            }
        }
        Value::Array(items) => {
            for item in items {
                check_value_strings(key, item)?;
            }
        }
        Value::Object(map) => {
            for (sub, item) in map {
                if sub.chars().any(crate::hiring::hidden) {
                    return Err(format!(
                        "adapter_config.{key} must be one line with no control characters"
                    ));
                }
                check_value_strings(key, item)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Secrets shorter than this are not redacted from run output (same rule as the runner).
const MIN_REDACTED: usize = 8;
const MAX_ROWS: usize = 100;
const MAX_NAME: usize = 128;
const MAX_VALUE: usize = 8192;
const MAX_TEXT: usize = 4096;

// Keep these in step with the adapters in `zerohead-runner`.
const PERMISSION_MODES: &[&str] = &[
    "acceptEdits",
    "auto",
    "bypassPermissions",
    "manual",
    "dontAsk",
    "plan",
];
const SANDBOXES: &[&str] = &["read-only", "workspace-write", "danger-full-access"];
const ANTIGRAVITY_MODES: &[&str] = &["auto", "accept-edits", "plan"];
const ANTIGRAVITY_EFFORTS: &[&str] = &["off", "low", "medium", "high", "xhigh", "max"];
const THINKING_LEVELS: &[&str] = &["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const EFFORT_LEVELS: &[&str] = &[
    "off", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

#[derive(Clone, Copy)]
enum Ty {
    Text,
    Url,
    Bool,
    OneOf(&'static [&'static str]),
}

struct Setting {
    key: &'static str,
    ty: Ty,
    required: bool,
}

const fn opt(key: &'static str, ty: Ty) -> Setting {
    Setting {
        key,
        ty,
        required: false,
    }
}

const fn req(key: &'static str, ty: Ty) -> Setting {
    Setting {
        key,
        ty,
        required: true,
    }
}

const CLAUDE_CODE: &[Setting] = &[
    opt("command", Ty::Text),
    opt("model", Ty::Text),
    opt("effort", Ty::OneOf(EFFORT_LEVELS)),
    opt("permission_mode", Ty::OneOf(PERMISSION_MODES)),
    opt("allowed_tools", Ty::Text),
    opt("disallowed_tools", Ty::Text),
];
/// Claude Code settings that are gone: a run always loads the owner's own settings and MCP
/// servers and has no turn limit. Agents saved with them keep working: a save drops them and a
/// run never passes them on.
const RETIRED: &[&str] = &["max_turns", "inherit_user_mcp", "inherit_user_settings"];
const CODEX: &[Setting] = &[
    opt("command", Ty::Text),
    opt("model", Ty::Text),
    opt("effort", Ty::OneOf(EFFORT_LEVELS)),
    opt("sandbox", Ty::OneOf(SANDBOXES)),
    opt("bypass_approvals_and_sandbox", Ty::Bool),
];
const OPENCODE: &[Setting] = &[
    opt("command", Ty::Text),
    opt("model", Ty::Text),
    opt("effort", Ty::OneOf(EFFORT_LEVELS)),
    opt("agent", Ty::Text),
    opt("auto_approve", Ty::Bool),
];
const PI: &[Setting] = &[
    opt("command", Ty::Text),
    opt("provider", Ty::Text),
    opt("model", Ty::Text),
    opt("effort", Ty::OneOf(THINKING_LEVELS)),
    opt("thinking", Ty::OneOf(THINKING_LEVELS)),
    opt("tools", Ty::Text),
    opt("exclude_tools", Ty::Text),
    opt("session_dir", Ty::Text),
];
const HTTP: &[Setting] = &[req("url", Ty::Url)];
const PROCESS: &[Setting] = &[req("command", Ty::Text)];
const CURSOR: &[Setting] = &[
    opt("command", Ty::Text),
    opt("model", Ty::Text),
    opt("effort", Ty::OneOf(EFFORT_LEVELS)),
    opt("allow_force", Ty::Bool),
];
const ANTIGRAVITY: &[Setting] = &[
    opt("command", Ty::Text),
    opt("model", Ty::Text),
    opt("effort", Ty::OneOf(ANTIGRAVITY_EFFORTS)),
    opt("mode", Ty::OneOf(ANTIGRAVITY_MODES)),
    opt("skip_permissions", Ty::Bool),
    opt("sandbox", Ty::Bool),
    opt("disable_slash_commands", Ty::Bool),
];

fn settings(kind: AdapterKind) -> &'static [Setting] {
    match kind {
        AdapterKind::ClaudeCode => CLAUDE_CODE,
        AdapterKind::Codex => CODEX,
        AdapterKind::Opencode => OPENCODE,
        AdapterKind::Pi => PI,
        AdapterKind::Antigravity => ANTIGRAVITY,
        AdapterKind::Http => HTTP,
        AdapterKind::Process => PROCESS,
        AdapterKind::Cursor => CURSOR,
    }
}

/// The name of the secret list this kind has: `headers` for `http`, `env` for the others.
fn list_key(kind: AdapterKind) -> &'static str {
    match kind {
        AdapterKind::Http => "headers",
        _ => "env",
    }
}

/// Whether an adapter exists for this kind of agent.
pub fn is_available(kind: AdapterKind) -> bool {
    zerohead_runner::adapter(kind).is_ok()
}

fn setting_names(kind: AdapterKind) -> String {
    let mut names: Vec<&str> = settings(kind).iter().map(|setting| setting.key).collect();
    names.push(list_key(kind));
    names.join(", ")
}

/// What a client may be shown of `config`: the settings the kind has, with every secret value
/// replaced by the marker. Anything else in the stored JSON (an old `secrets` list, a key the
/// adapter does not know) is left out, so nothing a person typed into it can leave the server.
pub fn mask(kind: AdapterKind, config: &Value) -> Value {
    let mut out = Map::new();
    let Some(config) = config.as_object() else {
        return Value::Object(out);
    };
    for setting in settings(kind) {
        if let Some(value) = config.get(setting.key)
            && matches!(value, Value::String(_) | Value::Bool(_) | Value::Number(_))
        {
            let value = match (setting.ty, value) {
                // Nothing before the `@` of an address is shown, even if one was stored.
                (Ty::Url, Value::String(url)) => Value::String(without_user_info(url)),
                _ => value.clone(),
            };
            out.insert(setting.key.to_owned(), value);
        }
    }
    let list = list_key(kind);
    if let Some(value) = config.get(list) {
        let names = match value {
            Value::Object(rows) => rows.keys().cloned().collect(),
            _ => Vec::new(),
        };
        out.insert(
            list.to_owned(),
            Value::Object(names.into_iter().map(|name| (name, marker())).collect()),
        );
    }
    Value::Object(out)
}

/// `url` without a user name and password (`https://user:pass@host/` becomes `https://host/`).
fn without_user_info(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    match rest[..end].rfind('@') {
        Some(at) => format!("{scheme}://{}", &rest[at + 1..]),
        None => url.to_owned(),
    }
}

/// The agent as any client may see it.
pub fn mask_agent(mut agent: Agent) -> Agent {
    agent.adapter_config = mask(agent.adapter, &agent.adapter_config);
    agent
}

/// The approval as any client may see it: any hire's `adapter_config` has its secrets masked.
pub fn mask_approval(mut approval: zerohead_core::Approval) -> zerohead_core::Approval {
    if let Some(hire) = approval.hire.as_mut()
        && let Some(config) = hire.adapter_config.as_mut()
    {
        *config = mask(hire.adapter, config);
    }
    approval
}

/// The event as any client may see it. Every event goes through here before it is sent.
pub fn mask_event(event: Event) -> Event {
    match event {
        Event::AgentCreated { agent } => Event::AgentCreated {
            agent: mask_agent(agent),
        },
        Event::AgentUpdated { agent } => Event::AgentUpdated {
            agent: mask_agent(agent),
        },
        Event::ApprovalRequested { approval } => Event::ApprovalRequested {
            approval: mask_approval(approval),
        },
        Event::ApprovalDecided { approval } => Event::ApprovalDecided {
            approval: mask_approval(approval),
        },
        other => other,
    }
}

/// Checks a client's settings for `kind` and returns what to store.
///
/// `stored` is the agent's saved config when the kind is not changing, and `None` for a new
/// agent or a new kind (nothing carries over to a different adapter).
///
/// In the secret list, a string is a new value, the marker keeps the saved value of the same
/// name, and a name that is not sent is removed. A marker with nothing saved under that name is
/// refused. The marker object is never stored. Errors name the setting and never contain a value.
pub fn prepare(kind: AdapterKind, stored: Option<&Value>, sent: &Value) -> Result<Value, String> {
    prepare_in(kind, stored, sent, &is_available)
}

/// [`prepare`] with the answer to "has this kind an adapter" given, so the refusal of a kind that
/// has none can be tested while every kind has one.
fn prepare_in(
    kind: AdapterKind,
    stored: Option<&Value>,
    sent: &Value,
    available: &dyn Fn(AdapterKind) -> bool,
) -> Result<Value, String> {
    let name = enum_str(&kind);
    if !available(kind) {
        return Err(format!(
            "adapter: {name} is not available yet; there is no {name} adapter to run it"
        ));
    }
    let sent = sent.as_object().ok_or("adapter_config must be an object")?;
    if sent.contains_key("args") {
        return Err(format!(
            "adapter_config.args: free-form arguments are not supported; the settings are {}",
            setting_names(kind)
        ));
    }
    if sent.contains_key("secrets") {
        return Err(
            "adapter_config.secrets: not a setting; values in env and headers are hidden and \
             kept out of run output automatically"
                .to_owned(),
        );
    }
    let list = list_key(kind);
    let mut out = Map::new();
    for (key, value) in sent {
        if key == list || (kind == AdapterKind::ClaudeCode && RETIRED.contains(&key.as_str())) {
            continue;
        }
        let Some(setting) = settings(kind).iter().find(|setting| setting.key == key) else {
            return Err(format!(
                "adapter_config.{key}: not a setting of the {name} adapter; the settings are {}",
                setting_names(kind)
            ));
        };
        out.insert(key.clone(), check_setting(&name, setting, value)?);
    }
    for setting in settings(kind) {
        if setting.required && !out.contains_key(setting.key) {
            return Err(format!(
                "adapter_config.{}: required for {} agents",
                setting.key,
                if kind == AdapterKind::Http {
                    "an http"
                } else {
                    "a process"
                }
            ));
        }
    }
    // The runner's own check, so a name it would refuse at every run cannot be saved.
    if matches!(kind, AdapterKind::Cursor | AdapterKind::Antigravity)
        && let Some(problem) = out
            .get("model")
            .and_then(Value::as_str)
            .and_then(zerohead_runner::cursor_model_problem)
    {
        return Err(format!("adapter_config.model: {problem}"));
    }
    if kind == AdapterKind::Pi && out.contains_key("provider") && !out.contains_key("model") {
        return Err("adapter_config.provider: needs `model` as well for a pi agent".to_owned());
    }
    if kind == AdapterKind::Pi && out.contains_key("effort") {
        // Keep stored config single-source when the unified `effort` key is sent.
        out.remove("thinking");
    }
    if kind == AdapterKind::Opencode && out.contains_key("effort") && !out.contains_key("model") {
        return Err(
            "adapter_config.effort: needs `model` as well for an opencode agent".to_owned(),
        );
    }
    let settings_so_far = Value::Object(out.clone());
    if let Some(problem) = crate::openrouter::model_slug(kind, &settings_so_far)
        .and_then(crate::openrouter::slug_problem)
    {
        return Err(format!("adapter_config.model: {problem}"));
    }
    if let Some(sent_list) = sent.get(list) {
        let saved = stored
            .and_then(|config| config.get(list))
            .and_then(Value::as_object);
        out.insert(list.to_owned(), check_list(kind, list, sent_list, saved)?);
    }
    // Old redaction lists are server-only: never shown, never replaced from outside.
    if let Some(secrets) = stored.and_then(|config| config.get("secrets")) {
        out.insert("secrets".to_owned(), secrets.clone());
    }
    Ok(Value::Object(out))
}

/// What `agents.update` stores for the settings, or `None` when nothing about them was sent.
///
/// `new_kind` is the `adapter` the client sent. Settings do not carry over to another adapter,
/// so after a change of kind the settings start from what was sent (nothing, when none were) and
/// a marker has no saved value to keep. Leaving both out changes nothing, so a rename from a form
/// that is out of date neither fails nor loses a value another device added.
pub fn for_update(
    current_kind: AdapterKind,
    stored: &Value,
    new_kind: Option<AdapterKind>,
    sent: Option<&Value>,
) -> Result<Option<Value>, String> {
    for_update_in(current_kind, stored, new_kind, sent, &is_available)
}

fn for_update_in(
    current_kind: AdapterKind,
    stored: &Value,
    new_kind: Option<AdapterKind>,
    sent: Option<&Value>,
    available: &dyn Fn(AdapterKind) -> bool,
) -> Result<Option<Value>, String> {
    let kind = new_kind.unwrap_or(current_kind);
    let kind_changed = kind != current_kind;
    if sent.is_none() && !kind_changed {
        return Ok(None);
    }
    let stored = (!kind_changed).then_some(stored);
    let empty = json!({});
    prepare_in(kind, stored, sent.unwrap_or(&empty), available).map(Some)
}

fn check_setting(adapter: &str, setting: &Setting, value: &Value) -> Result<Value, String> {
    let key = setting.key;
    match (setting.ty, value) {
        (Ty::Bool, Value::Bool(_)) => Ok(value.clone()),
        (Ty::Bool, _) => Err(format!("adapter_config.{key}: must be true or false")),
        (ty, Value::String(text)) => {
            let text = text.trim();
            if text.is_empty() {
                return Err(format!(
                    "adapter_config.{key}: must not be empty; leave it out to use the default"
                ));
            }
            if text.len() > MAX_TEXT {
                return Err(format!("adapter_config.{key}: is too long"));
            }
            match ty {
                Ty::OneOf(choices) if !choices.contains(&text) => Err(format!(
                    "adapter_config.{key}: must be one of {}",
                    choices.join(", ")
                )),
                Ty::Url => check_url(text).map(|()| Value::String(text.to_owned())),
                _ => Ok(Value::String(text.to_owned())),
            }
        }
        _ => Err(format!(
            "adapter_config.{key}: must be text for the {adapter} adapter"
        )),
    }
}

fn check_url(text: &str) -> Result<(), String> {
    let rest = text
        .strip_prefix("http://")
        .or_else(|| text.strip_prefix("https://"));
    match rest {
        Some(rest)
            if !rest.is_empty()
                && !rest.starts_with('/')
                && !text.chars().any(|c| c.is_whitespace() || c.is_control()) =>
        {
            // The address is shown to every paired device, so it cannot hold a credential.
            let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
            if rest[..end].contains('@') {
                return Err(
                    "adapter_config.url: must not contain a user name or password; \
                     put the credential in a header, for example Authorization"
                        .to_owned(),
                );
            }
            Ok(())
        }
        _ => Err("adapter_config.url: must be an http:// or https:// address".to_owned()),
    }
}

fn check_list(
    kind: AdapterKind,
    list: &str,
    sent: &Value,
    saved: Option<&Map<String, Value>>,
) -> Result<Value, String> {
    let rows = sent
        .as_object()
        .ok_or_else(|| format!("adapter_config.{list}: must be an object of names and values"))?;
    if rows.len() > MAX_ROWS {
        return Err(format!(
            "adapter_config.{list}: at most {MAX_ROWS} entries are allowed"
        ));
    }
    let mut out = Map::new();
    // Header names are not case-sensitive: `Authorization` and `authorization` are one header.
    let mut headers_seen: Vec<&String> = Vec::new();
    for (name, value) in rows {
        let at = format!("adapter_config.{list}.{name}");
        check_name(kind, name).map_err(|why| format!("adapter_config.{list}: {why}"))?;
        if kind == AdapterKind::Http {
            if let Some(first) = headers_seen
                .iter()
                .find(|seen| seen.eq_ignore_ascii_case(name))
            {
                return Err(format!(
                    "adapter_config.{list}: `{first}` and `{name}` are the same header; names are not case-sensitive"
                ));
            }
            headers_seen.push(name);
        }
        let value = match value {
            Value::String(text) if text.is_empty() => {
                return Err(format!(
                    "{at}: the value must not be empty; remove the entry to unset it"
                ));
            }
            Value::String(text) if text.len() > MAX_VALUE => {
                return Err(format!("{at}: the value is too long"));
            }
            Value::String(text) if kind == AdapterKind::Http && !header_value_ok(text) => {
                return Err(format!(
                    "{at}: the value must be one line of visible characters"
                ));
            }
            Value::String(text) if text.contains('\0') => {
                return Err(format!("{at}: the value must not contain a NUL character"));
            }
            Value::String(_) => value.clone(),
            keep if *keep == marker() => match saved.and_then(|rows| rows.get(name)) {
                Some(Value::String(text)) if !text.is_empty() => Value::String(text.clone()),
                _ => return Err(format!("{at}: there is no saved value to keep")),
            },
            _ => return Err(format!("{at}: the value must be text")),
        };
        out.insert(name.clone(), value);
    }
    Ok(Value::Object(out))
}

fn check_name(kind: AdapterKind, name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err("a name must be 1 to 128 characters".to_owned());
    }
    let ok = if kind == AdapterKind::Http {
        // An HTTP header name is a token (RFC 9110).
        name.chars()
            .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
    } else {
        name.chars()
            .all(|c| !c.is_whitespace() && !c.is_control() && c != '=')
    };
    if ok {
        Ok(())
    } else if kind == AdapterKind::Http {
        Err("a header name may only use letters, digits and !#$%&'*+-.^_`|~".to_owned())
    } else {
        Err("a name must not contain spaces, control characters or `=`".to_owned())
    }
}

fn header_value_ok(text: &str) -> bool {
    text.chars()
        .all(|c| c == '\t' || (c >= ' ' && c != '\u{7f}'))
}

/// The saved values the runner must keep out of run output, besides the run's own token.
pub fn secret_values(config: &Value) -> Vec<String> {
    let mut values = Vec::new();
    for key in ["env", "headers"] {
        if let Some(rows) = config.get(key).and_then(Value::as_object) {
            values.extend(rows.values().filter_map(Value::as_str).map(str::to_owned));
        }
    }
    if let Some(list) = config.get("secrets").and_then(Value::as_array) {
        values.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    values.retain(|value| value.len() >= MIN_REDACTED);
    values
}

/// The config handed to the runner: what was saved, plus every saved secret value in `secrets`
/// so the runner removes it from output.
pub fn config_for_run(config: &Value) -> Value {
    let mut config = config.clone();
    let values = secret_values(&config);
    if let Some(object) = config.as_object_mut() {
        object.retain(|key, _| !RETIRED.contains(&key.as_str()));
        object.insert("secrets".to_owned(), json!(values));
    }
    config
}

/// Removes every saved secret value from text that is going to be stored or shown.
pub fn redact(text: &str, config: &Value) -> String {
    let mut values = secret_values(config);
    values.sort_by_key(|value| std::cmp::Reverse(value.len()));
    let mut text = text.to_owned();
    for value in values {
        text = text.replace(&value, "[redacted]");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(kind: AdapterKind, stored: Option<&Value>, sent: Value) -> Value {
        prepare(kind, stored, &sent).unwrap()
    }

    fn err(kind: AdapterKind, stored: Option<&Value>, sent: Value) -> String {
        prepare(kind, stored, &sent).unwrap_err()
    }

    #[test]
    fn retired_claude_code_settings_are_dropped_on_save_and_never_reach_a_run() {
        let stored = json!({
            "model": "opus", "max_turns": 5, "inherit_user_mcp": true,
            "inherit_user_settings": false, "env": {"K": "a-long-secret-value"},
        });
        // The app sends back what it was shown; an older app also sends the old keys.
        let sent = json!({
            "model": "opus", "max_turns": 5, "inherit_user_mcp": true,
            "inherit_user_settings": false, "disallowed_tools": "WebFetch",
            "env": {"K": {"set": true}},
        });
        let saved = prepare(AdapterKind::ClaudeCode, Some(&stored), &sent).unwrap();
        assert_eq!(
            saved,
            json!({"model": "opus", "disallowed_tools": "WebFetch", "env": {"K": "a-long-secret-value"}})
        );
        let run = config_for_run(&stored);
        for key in RETIRED {
            assert!(run.get(key).is_none(), "{key} reached the run");
        }
        assert_eq!(run["model"], "opus");
        // Only Claude Code had them: another adapter still refuses the name.
        assert!(err(AdapterKind::Codex, None, json!({"max_turns": 5})).contains("max_turns"));
    }

    #[test]
    fn mask_keeps_names_and_hides_every_value() {
        let stored = json!({
            "command": "claude", "model": "opus", "inherit_user_mcp": true,
            "env": {"ANTHROPIC_API_KEY": "sk-secret-value", "OTHER": "x"},
            "secrets": ["sk-secret-value"],
            "api_key": "sk-typed-into-a-wrong-key",
        });
        let view = mask(AdapterKind::ClaudeCode, &stored);
        assert_eq!(
            view,
            json!({
                "command": "claude", "model": "opus",
                "env": {"ANTHROPIC_API_KEY": {"set": true}, "OTHER": {"set": true}},
            })
        );
        let view = mask(
            AdapterKind::Http,
            &json!({"url": "https://x.test", "headers": {"Authorization": "Bearer abc"}}),
        );
        assert_eq!(
            view,
            json!({"url": "https://x.test", "headers": {"Authorization": {"set": true}}})
        );
        assert!(!view.to_string().contains("abc"));
        // A corrupt list never leaks either.
        let view = mask(AdapterKind::Process, &json!({"env": "TOKEN=abcdefgh"}));
        assert_eq!(view, json!({"env": {}}));
        assert_eq!(mask(AdapterKind::Codex, &json!("text")), json!({}));
    }

    #[test]
    fn keep_replace_and_remove_a_secret() {
        let stored = json!({"command": "run", "env": {"A": "alpha-value", "B": "beta-value", "C": "gamma-value"}});
        let saved = ok(
            AdapterKind::Process,
            Some(&stored),
            json!({"command": "run", "env": {"A": {"set": true}, "B": "new-beta", "D": "delta"}}),
        );
        assert_eq!(
            saved,
            json!({"command": "run", "env": {"A": "alpha-value", "B": "new-beta", "D": "delta"}})
        );
        // Not sent means removed; sending no list at all removes them all.
        let saved = ok(
            AdapterKind::Process,
            Some(&stored),
            json!({"command": "run"}),
        );
        assert_eq!(saved, json!({"command": "run"}));
    }

    #[test]
    fn the_marker_cannot_be_saved_as_a_value() {
        let marker_row = json!({"command": "run", "env": {"NEW": {"set": true}}});
        let message = err(AdapterKind::Process, None, marker_row.clone());
        assert!(
            message.contains("env.NEW") && message.contains("no saved value"),
            "{message}"
        );
        let stored = json!({"command": "run", "env": {"OTHER": "value-1234"}});
        let message = err(AdapterKind::Process, Some(&stored), marker_row);
        assert!(message.contains("env.NEW"), "{message}");
        // Other shapes are refused too.
        for bad in [
            json!({"set": false}),
            json!({"set": true, "x": 1}),
            json!(true),
            json!(5),
            json!(null),
            json!(["a"]),
        ] {
            let message = err(
                AdapterKind::Process,
                Some(&stored),
                json!({"command": "run", "env": {"OTHER": bad}}),
            );
            assert!(message.contains("env.OTHER"), "{message}");
        }
        // The text of the marker is just a string like any other.
        let saved = ok(
            AdapterKind::Process,
            None,
            json!({"command": "run", "env": {"X": "{\"set\":true}"}}),
        );
        assert_eq!(saved["env"]["X"], json!("{\"set\":true}"));
    }

    #[test]
    fn changing_kind_carries_nothing_over() {
        let stored =
            json!({"command": "x", "env": {"A": "alpha-value"}, "secrets": ["old-secret-value"]});
        // The same kind keeps the saved value for a marker, and nothing sent changes nothing.
        let same = for_update(
            AdapterKind::Process,
            &stored,
            Some(AdapterKind::Process),
            Some(&json!({"command": "x", "env": {"A": {"set": true}}})),
        )
        .unwrap()
        .unwrap();
        assert_eq!(same["env"]["A"], "alpha-value");
        assert_eq!(same["secrets"], json!(["old-secret-value"]));
        assert_eq!(
            for_update(
                AdapterKind::Process,
                &stored,
                Some(AdapterKind::Process),
                None
            ),
            Ok(None)
        );
        assert_eq!(
            for_update(AdapterKind::Process, &stored, None, None),
            Ok(None)
        );

        // A new kind has no saved value to keep, so the marker is refused ...
        let message = for_update(
            AdapterKind::Process,
            &stored,
            Some(AdapterKind::Codex),
            Some(&json!({"env": {"A": {"set": true}}})),
        )
        .unwrap_err();
        assert!(message.contains("env.A"), "{message}");
        // ... a new value is fine, and neither the old value nor the old `secrets` follow it.
        let moved = for_update(
            AdapterKind::Process,
            &stored,
            Some(AdapterKind::Codex),
            Some(&json!({"env": {"A": "new-value"}})),
        )
        .unwrap()
        .unwrap();
        assert_eq!(moved, json!({"env": {"A": "new-value"}}));
        // With no settings sent, a kind that needs some refuses and one that does not starts empty.
        assert!(
            for_update(
                AdapterKind::Codex,
                &json!({}),
                Some(AdapterKind::Http),
                None
            )
            .unwrap_err()
            .contains("url")
        );
        assert_eq!(
            for_update(
                AdapterKind::Process,
                &stored,
                Some(AdapterKind::Codex),
                None
            ),
            Ok(Some(json!({})))
        );
    }

    #[test]
    fn validation_names_the_setting() {
        let cases = [
            (AdapterKind::Http, json!({}), "url"),
            (AdapterKind::Http, json!({"url": "ftp://x"}), "url"),
            (AdapterKind::Http, json!({"url": "https://"}), "url"),
            (
                AdapterKind::Http,
                json!({"url": "https://user:pass-1234@host.test/run"}),
                "url",
            ),
            (
                AdapterKind::Http,
                json!({"url": "http://token@host.test"}),
                "url",
            ),
            (
                AdapterKind::Http,
                json!({"url": "https://a.test", "headers": {"Authorization": "a", "authorization": "b"}}),
                "headers",
            ),
            (
                AdapterKind::Http,
                json!({"url": "https://x", "env": {}}),
                "env",
            ),
            (
                AdapterKind::Http,
                json!({"url": "https://x", "command": "a"}),
                "command",
            ),
            (
                AdapterKind::Http,
                json!({"url": "https://x", "headers": {"Bad Name": "v"}}),
                "headers",
            ),
            (
                AdapterKind::Http,
                json!({"url": "https://x", "headers": {"A": "v\nw"}}),
                "headers.A",
            ),
            (AdapterKind::Process, json!({}), "command"),
            (AdapterKind::Process, json!({"command": " "}), "command"),
            (
                AdapterKind::Process,
                json!({"command": "a", "model": "m"}),
                "model",
            ),
            (
                AdapterKind::Process,
                json!({"command": "a", "args": ["x"]}),
                "args",
            ),
            (
                AdapterKind::Process,
                json!({"command": "a", "secrets": ["abcdefgh"]}),
                "secrets",
            ),
            (
                AdapterKind::Process,
                json!({"command": "a", "env": {"A=B": "v"}}),
                "env",
            ),
            (
                AdapterKind::Process,
                json!({"command": "a", "env": {"A": ""}}),
                "env.A",
            ),
            (
                AdapterKind::Codex,
                json!({"sandbox": "everything"}),
                "sandbox",
            ),
            (
                AdapterKind::Codex,
                json!({"bypass_approvals_and_sandbox": "yes"}),
                "bypass_approvals_and_sandbox",
            ),
            (
                AdapterKind::ClaudeCode,
                json!({"permission_mode": "yolo"}),
                "permission_mode",
            ),
            (
                AdapterKind::Opencode,
                json!({"auto_approve": 1}),
                "auto_approve",
            ),
            (AdapterKind::Pi, json!({"provider": "openai"}), "provider"),
            (AdapterKind::Pi, json!({"thinking": "lots"}), "thinking"),
        ];
        for (kind, config, named) in cases {
            let message = err(kind, None, config.clone());
            assert!(message.starts_with("adapter_config"), "{config}: {message}");
            assert!(message.contains(named), "{config}: {message}");
        }
        assert_eq!(
            err(AdapterKind::Codex, None, json!("x")),
            "adapter_config must be an object"
        );
    }

    #[test]
    fn an_openrouter_model_must_be_a_model_name() {
        for (kind, config) in [
            (
                AdapterKind::Pi,
                json!({"provider": "openrouter", "model": "noslash"}),
            ),
            (
                AdapterKind::Pi,
                json!({"provider": "openrouter", "model": "a/b c"}),
            ),
            (AdapterKind::Pi, json!({"model": "openrouter/-x/y"})),
            (AdapterKind::Opencode, json!({"model": "openrouter/"})),
            (AdapterKind::Opencode, json!({"model": "openrouter/a/"})),
        ] {
            let message = err(kind, None, config.clone());
            assert!(
                message.starts_with("adapter_config.model:"),
                "{config}: {message}"
            );
            assert!(message.contains("OpenRouter"), "{config}: {message}");
        }
        ok(
            AdapterKind::Pi,
            None,
            json!({"provider": "openrouter", "model": "anthropic/claude-sonnet-4-5"}),
        );
        ok(
            AdapterKind::Opencode,
            None,
            json!({"model": "openrouter/@preset/mine"}),
        );
        // Another provider's model is not checked by these rules.
        ok(AdapterKind::Opencode, None, json!({"model": "anthropic"}));
    }

    #[test]
    fn credentials_in_an_address_are_refused_and_never_shown() {
        for url in [
            "https://user:pass-1234@host.test/run",
            "http://token-abcd@host.test",
            "https://host.test@evil.test/run",
        ] {
            let message = err(AdapterKind::Http, None, json!({"url": url}));
            assert!(message.contains("adapter_config.url"), "{message}");
            assert!(message.contains("Authorization"), "{message}");
            assert!(
                !message.contains("pass-1234") && !message.contains("token-abcd"),
                "{message}"
            );
        }
        // An `@` after the host is not user-info.
        let url = "https://host.test/run?to=a@b.test";
        assert_eq!(ok(AdapterKind::Http, None, json!({"url": url}))["url"], url);
        // A stored row that somehow holds one is shown without it.
        for (stored, shown) in [
            (
                "https://user:pass-1234@host.test/run?k=a@b",
                "https://host.test/run?k=a@b",
            ),
            ("http://token-abcd@127.0.0.1:9/", "http://127.0.0.1:9/"),
            ("https://a@b@host.test", "https://host.test"),
            ("https://host.test/run", "https://host.test/run"),
        ] {
            let view = mask(AdapterKind::Http, &json!({"url": stored}));
            assert_eq!(view["url"], shown);
        }
    }

    #[test]
    fn header_names_that_differ_only_by_case_are_one_header() {
        let message = err(
            AdapterKind::Http,
            None,
            json!({"url": "https://a.test", "headers": {"authorization": "aaa", "Authorization": "bbb"}}),
        );
        assert!(
            message.contains("`Authorization`") && message.contains("`authorization`"),
            "{message}"
        );
        // Environment variables are case-sensitive.
        ok(
            AdapterKind::Process,
            None,
            json!({"command": "x", "env": {"Path": "a", "PATH": "b"}}),
        );
        // Names that are also words of an object are ordinary names.
        let rows =
            json!({"command": "x", "env": {"constructor": "a", "toString": "b", "__proto__": "c"}});
        assert_eq!(ok(AdapterKind::Process, None, rows.clone()), rows);
    }

    /// The settings and values listed here are copies of what the runner's adapters accept
    /// (the runner's own lists are private). Start each adapter with every one of them and it
    /// must take it; a setting it does not know must be refused. If the runner changes, this
    /// fails and the copy here, and the form's, are updated.
    #[tokio::test]
    async fn every_listed_setting_and_value_is_accepted_by_the_runner_and_an_unknown_one_is_not() {
        use zerohead_runner::{RunSpec, RunnerError, adapter};

        let fake = zerohead_fake_agent::binary_path()
            .to_string_lossy()
            .into_owned();
        let dir = tempfile::tempdir().unwrap();
        let start = |kind: AdapterKind, config: Value| {
            let spec = RunSpec {
                run_id: "r".into(),
                agent_id: "a".into(),
                task_id: None,
                adapter: kind,
                config,
                cwd: dir.path().to_path_buf(),
                prompt: "hello".into(),
                system_append: None,
                mcp: None,
                env: Vec::new(),
                resume_session: None,
                timeout: std::time::Duration::from_secs(10),
            };
            async move { adapter(kind).unwrap().start(spec).await }
        };
        // Starts the adapter, which must accept the config, then stops what it started.
        let accepted = |kind: AdapterKind, config: Value| {
            let started = start(kind, config.clone());
            async move {
                match started.await {
                    Ok(mut handle) => {
                        handle.cancel.cancel();
                        while handle.events.recv().await.is_some() {}
                    }
                    Err(error) => panic!("{kind:?} refused {config}: {error}"),
                }
            }
        };
        let base = |kind: AdapterKind| match kind {
            AdapterKind::Http => json!({"url": "http://127.0.0.1:9/run"}),
            _ => json!({"command": fake}),
        };
        let kinds = [
            AdapterKind::ClaudeCode,
            AdapterKind::Codex,
            AdapterKind::Opencode,
            AdapterKind::Cursor,
            AdapterKind::Pi,
            AdapterKind::Http,
            AdapterKind::Process,
        ];
        for kind in kinds {
            accepted(kind, base(kind)).await;
            for setting in settings(kind) {
                let samples: Vec<Value> = match setting.ty {
                    Ty::Text => vec![json!(if setting.key == "command" {
                        fake.as_str()
                    } else {
                        "x"
                    })],
                    Ty::Url => vec![json!("http://127.0.0.1:9/run")],
                    Ty::Bool => vec![json!(true), json!(false)],
                    Ty::OneOf(choices) => choices.iter().map(|choice| json!(choice)).collect(),
                };
                for sample in samples {
                    let mut config = base(kind);
                    config[setting.key] = sample;
                    // `provider` (Pi) and `effort` (OpenCode) are only valid together with `model`.
                    if setting.key == "provider"
                        || (kind == AdapterKind::Opencode && setting.key == "effort")
                    {
                        config["model"] = json!("m");
                    }
                    // What this module accepts, the runner accepts.
                    prepare(kind, None, &config).unwrap();
                    accepted(kind, config).await;
                }
            }
            let mut config = base(kind);
            config[list_key(kind)] = json!({"NAME": "value"});
            prepare(kind, None, &config).unwrap();
            accepted(kind, config).await;

            let mut config = base(kind);
            config["zz_unknown_setting"] = json!("x");
            let refused = start(kind, config).await.err();
            assert!(
                matches!(refused, Some(RunnerError::InvalidConfig(_))),
                "{kind:?} did not refuse an unknown setting"
            );
        }
        // Not just any value: the runner refuses one outside the lists.
        for (kind, key) in [
            (AdapterKind::ClaudeCode, "permission_mode"),
            (AdapterKind::Codex, "sandbox"),
            (AdapterKind::Pi, "thinking"),
        ] {
            let mut config = base(kind);
            config[key] = json!("zz-not-a-choice");
            if key == "thinking" {
                config["model"] = json!("m");
            }
            assert!(
                matches!(
                    start(kind, config).await.err(),
                    Some(RunnerError::InvalidConfig(_))
                ),
                "{kind:?} {key}"
            );
        }
    }

    #[test]
    fn valid_settings_are_accepted_for_every_kind() {
        let cases = [
            (AdapterKind::ClaudeCode, json!({})),
            (
                AdapterKind::ClaudeCode,
                json!({"command": "claude", "model": "opus", "permission_mode": "plan", "allowed_tools": "Bash", "disallowed_tools": "WebFetch Bash(rm *)", "env": {"K": "v"}}),
            ),
            (
                AdapterKind::Codex,
                json!({"sandbox": "read-only", "bypass_approvals_and_sandbox": false}),
            ),
            (
                AdapterKind::Opencode,
                json!({"agent": "build", "auto_approve": false, "model": "a/b"}),
            ),
            (
                AdapterKind::Cursor,
                json!({"command": "cursor-agent", "model": "gpt-5", "env": {"CURSOR_API_KEY": "key-1234567890"}}),
            ),
            (
                AdapterKind::Pi,
                json!({"provider": "openai", "model": "gpt", "thinking": "high", "tools": "a,b", "exclude_tools": "c", "session_dir": "d", "env": {"OPENAI_API_KEY": "sk-1234567890"}}),
            ),
            (
                AdapterKind::Http,
                json!({"url": "https://agent.test/run", "headers": {"Authorization": "Bearer abcdefgh", "X-Api-Key": "k"}}),
            ),
            (
                AdapterKind::Process,
                json!({"command": "./run.sh", "env": {"A": "b"}}),
            ),
        ];
        for (kind, config) in cases {
            assert_eq!(ok(kind, None, config.clone()), config, "{kind:?}");
        }
    }

    #[test]
    fn a_kind_with_no_adapter_is_refused_by_name_and_its_settings_are_not_replaced() {
        // Every kind has an adapter today, so the answer is given: this is what the next kind that
        // arrives before its adapter gets.
        let none = |_: AdapterKind| false;
        let message = prepare_in(AdapterKind::Cursor, None, &json!({}), &none).unwrap_err();
        assert!(
            message.contains("cursor") && message.contains("not available yet"),
            "{message}"
        );
        let stored = json!({"command": "cursor-agent"});
        // A rename sends nothing about the settings, so nothing is checked and nothing changes.
        assert_eq!(
            for_update_in(AdapterKind::Cursor, &stored, None, None, &none),
            Ok(None)
        );
        for (new_kind, sent) in [
            (Some(AdapterKind::Cursor), Some(json!({"command": "x"}))),
            (None, Some(json!({"command": "x"}))),
        ] {
            let message =
                for_update_in(AdapterKind::Cursor, &stored, new_kind, sent.as_ref(), &none)
                    .unwrap_err();
            assert!(message.contains("not available yet"), "{message}");
        }
        for sent in [Some(json!({})), None] {
            let message = for_update_in(
                AdapterKind::Process,
                &json!({"command": "x"}),
                Some(AdapterKind::Cursor),
                sent.as_ref(),
                &|kind| kind != AdapterKind::Cursor,
            )
            .unwrap_err();
            assert!(message.contains("not available yet"), "{message}");
        }
        // What was stored for a kind is still shown, and only the settings it has.
        let shown = mask(
            AdapterKind::Cursor,
            &json!({"command": "cursor-agent", "api_key": "sk-typed-in-a-wrong-key"}),
        );
        assert_eq!(shown, json!({"command": "cursor-agent"}));
        assert!(is_available(AdapterKind::Cursor));
    }

    #[test]
    fn a_cursor_agent_takes_a_command_a_model_and_an_environment_and_nothing_else() {
        let good = json!({"command": "agent", "model": "sonnet-4-thinking",
            "env": {"CURSOR_API_KEY": "key-1234567890"}});
        assert_eq!(
            ok(AdapterKind::Cursor, None, good.clone())["model"],
            "sonnet-4-thinking"
        );
        let masked = mask(AdapterKind::Cursor, &good);
        assert_eq!(masked["env"], json!({"CURSOR_API_KEY": {"set": true}}));
        for (config, named) in [
            (json!({"args": ["--api-key", "x"]}), "args"),
            (json!({"sandbox": "enabled"}), "sandbox"),
            (json!({"force": true}), "force"),
            (json!({"secrets": ["abcdefghij"]}), "secrets"),
            (json!({"model": "--force"}), "model"),
            (json!({"model": "a\nb"}), "model"),
            (json!({"model": "a\u{7}b"}), "model"),
            (json!({"model": ""}), "model"),
            (json!({"model": 5}), "model"),
            (json!({"headers": {"A": "b"}}), "headers"),
        ] {
            let message = err(AdapterKind::Cursor, None, config.clone());
            assert!(message.starts_with("adapter_config"), "{config}: {message}");
            assert!(message.contains(named), "{config}: {message}");
        }
    }

    #[test]
    fn old_redaction_lists_are_kept_but_never_sent() {
        let stored = json!({"command": "run", "secrets": ["old-secret-value"]});
        let saved = ok(
            AdapterKind::Process,
            Some(&stored),
            json!({"command": "run2"}),
        );
        assert_eq!(saved["secrets"], json!(["old-secret-value"]));
        assert!(mask(AdapterKind::Process, &saved).get("secrets").is_none());
    }

    #[test]
    fn run_config_and_error_redaction_use_every_saved_secret() {
        let config = json!({"command": "run", "env": {"A": "alpha-secret", "S": "short"}, "headers": {"H": "header-secret"}});
        let run = config_for_run(&config);
        assert_eq!(run["secrets"], json!(["alpha-secret", "header-secret"]));
        assert_eq!(
            redact("failed with alpha-secret and short", &config),
            "failed with [redacted] and short"
        );
    }

    #[test]
    fn effort_is_accepted_across_all_five_harnesses_and_pi_drops_legacy_thinking() {
        for kind in [
            AdapterKind::ClaudeCode,
            AdapterKind::Codex,
            AdapterKind::Cursor,
            AdapterKind::Pi,
        ] {
            let saved = ok(kind, None, json!({"effort": "high"}));
            assert_eq!(saved["effort"], json!("high"));
            assert!(err(kind, None, json!({"effort": "galaxy"})).contains("effort"));
        }

        // OpenCode requires `model` when `effort` is set.
        assert!(err(AdapterKind::Opencode, None, json!({"effort": "high"})).contains("model"));
        let saved = ok(
            AdapterKind::Opencode,
            None,
            json!({"model": "anthropic/claude-sonnet-5-5", "effort": "high"}),
        );
        assert_eq!(saved["effort"], json!("high"));

        // Pi accepts legacy `thinking` alone, and drops `thinking` when `effort` is sent.
        let legacy = ok(AdapterKind::Pi, None, json!({"thinking": "medium"}));
        assert_eq!(legacy["thinking"], json!("medium"));
        let unified = ok(
            AdapterKind::Pi,
            Some(&legacy),
            json!({"effort": "xhigh", "thinking": "medium"}),
        );
        assert_eq!(unified["effort"], json!("xhigh"));
        assert!(unified.get("thinking").is_none());

        // Pi validates effort against THINKING_LEVELS (rejecting `ultra`).
        for level in ["off", "minimal", "low", "medium", "high", "xhigh", "max"] {
            let saved = ok(AdapterKind::Pi, None, json!({"effort": level}));
            assert_eq!(saved["effort"], json!(level));
        }
        assert!(err(AdapterKind::Pi, None, json!({"effort": "ultra"})).contains("effort"));
    }
}
