//! The one static entry zerohead adds to the owner's Antigravity MCP settings
//! (`~/.gemini/config/mcp_config.json`), and nothing else.
//!
//! `agy 1.5.29` rejects `mcpServers` in `--settings` and does not expand environment variables in
//! HTTP `serverUrl` or `headers` inside `mcp_config.json`. It does, however, spawn `stdio` MCP
//! servers with the run's environment (`ZEROHEAD_AGENT_SESSION` and `ZEROHEAD_BIN`).
//!
//! Therefore zerohead registers one static, secret-free `stdio` entry named `zerohead` that runs
//! `zerohead agent mcp-stdio`. The bearer token never touches `mcp_config.json`, `<workspace>`,
//! or argv — it lives only in the run's private `0600` `ZEROHEAD_AGENT_SESSION` file.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::cursor_config::TEST_GUARD;

/// The name of the entry in `mcp_config.json`.
pub(crate) const SERVER: &str = "zerohead";

const ATTEMPTS: usize = 8;

static LOCK: Mutex<()> = Mutex::new(());

/// The static, secret-free entry written into `<home>/.gemini/config/mcp_config.json`.
pub(crate) fn entry() -> Value {
    if cfg!(windows) {
        json!({
            "disabled": false,
            "command": "zerohead",
            "args": ["agent", "mcp-stdio"],
        })
    } else {
        json!({
            "disabled": false,
            "command": "sh",
            "args": ["-c", "exec \"${ZEROHEAD_BIN:-zerohead}\" agent mcp-stdio"],
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    AlreadyThere,
    Added,
}

/// `<home>/.gemini/config/mcp_config.json`.
pub(crate) fn file_in(gemini_config_dir: &Path) -> PathBuf {
    gemini_config_dir.join("mcp_config.json")
}

/// Makes sure `<gemini_config_dir>/mcp_config.json` has zerohead's static `zerohead` entry.
pub(crate) fn ensure_entry(gemini_config_dir: &Path) -> Result<Outcome, String> {
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    edit_unlocked(gemini_config_dir, with_entry)
}

/// Removes zerohead's entry, and only an entry that is exactly the one zerohead adds.
pub(crate) fn remove_entry(gemini_config_dir: &Path) -> Result<Outcome, String> {
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    edit_unlocked(gemini_config_dir, without_entry)
}

/// Words made for a run, reworded for Connect/Disconnect.
pub(crate) fn for_connect(message: &str) -> String {
    message
        .replace(" and did not start the run", "")
        .replace(" The run did not start; try again.", " Try again.")
        .replace(" The run did not start.", "")
}

/// Under `test-guard`, refuse touching the real `~/.gemini/config` unless `ZEROHEAD_REAL_AGENTS=1`.
pub(crate) fn guard(gemini_config_dir: &Path) -> Result<(), String> {
    if !TEST_GUARD || std::env::var("ZEROHEAD_REAL_AGENTS").as_deref() == Ok("1") {
        return Ok(());
    }
    let Some(real) = std::env::home_dir() else {
        return Ok(());
    };
    let same = |a: &Path, b: &Path| match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    };
    if same(gemini_config_dir, &real.join(".gemini").join("config")) {
        return Err(format!(
            "this is a test build and {} is the real home folder's Antigravity config folder: \
             give the run a temporary HOME and USERPROFILE (or set ZEROHEAD_REAL_AGENTS=1 on purpose)",
            gemini_config_dir.display()
        ));
    }
    Ok(())
}

fn edit_unlocked(
    gemini_config_dir: &Path,
    edit: fn(&str) -> Result<Option<String>, String>,
) -> Result<Outcome, String> {
    let shown = file_in(gemini_config_dir);
    if let Ok(meta) = std::fs::symlink_metadata(&shown)
        && meta.file_type().is_symlink()
        && std::fs::canonicalize(&shown).is_err()
    {
        let target = std::fs::read_link(&shown)
            .map(|target| format!(" ({})", target.display()))
            .unwrap_or_default();
        return Err(format!(
            "Antigravity's MCP settings file {} is a link whose target{target} is missing. \
             zerohead did not change it and did not start the run. Create the target or remove \
             the link, then try again.",
            shown.display()
        ));
    }
    let path = std::fs::canonicalize(&shown).unwrap_or_else(|_| shown.clone());
    for _ in 0..ATTEMPTS {
        let before = read_if_there(&path).map_err(|error| cannot(&shown, "read", &error))?;
        let text = match &before {
            Some(bytes) => std::str::from_utf8(bytes).map_err(|_| {
                format!(
                    "Antigravity's MCP settings file {} is not UTF-8 text. zerohead did not \
                     change it and did not start the run. Fix or remove the file, then try again.",
                    shown.display()
                )
            })?,
            None => "",
        };
        let after = match edit(text) {
            Ok(Some(text)) => text,
            Ok(None) => return Ok(Outcome::AlreadyThere),
            Err(why) => {
                return Err(format!(
                    "Antigravity's MCP settings file {} {why}. zerohead did not change it and did \
                     not start the run. Fix or remove the file, then try again.",
                    shown.display()
                ));
            }
        };
        let dir = path.parent().ok_or_else(|| {
            format!(
                "Antigravity's MCP settings file {} has no folder",
                shown.display()
            )
        })?;
        std::fs::create_dir_all(dir)
            .map_err(|error| cannot(&shown, "create the folder of", &error))?;
        let mut temp = tempfile::Builder::new()
            .prefix(".mcp_config.json.zerohead-")
            .tempfile_in(dir)
            .map_err(|error| cannot(&shown, "write next to", &error))?;
        temp.write_all(after.as_bytes())
            .and_then(|()| temp.flush())
            .and_then(|()| temp.as_file().sync_all())
            .map_err(|error| cannot(&shown, "write next to", &error))?;
        if before.is_some()
            && let Ok(meta) = std::fs::metadata(&path)
        {
            let _ = std::fs::set_permissions(temp.path(), meta.permissions());
        }
        let now = read_if_there(&path).map_err(|error| cannot(&shown, "read", &error))?;
        if now != before {
            continue;
        }
        let persisted = if before.is_none() {
            temp.persist_noclobber(&path).map(drop)
        } else {
            temp.persist(&path).map(drop)
        };
        match persisted {
            Ok(()) => return Ok(Outcome::Added),
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(cannot(&shown, "replace", &error.error)),
        }
    }
    Err(format!(
        "Antigravity's MCP settings file {} kept changing while zerohead added its entry, so \
         nothing was written. The run did not start; try again.",
        shown.display()
    ))
}

fn with_entry(text: &str) -> Result<Option<String>, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    let mut root: Value = if trimmed.is_empty() {
        json!({})
    } else {
        serde_json::from_str(trimmed).map_err(|_| "is not valid JSON".to_owned())?
    };
    let Some(obj) = root.as_object_mut() else {
        return Err("is not a JSON object".to_owned());
    };
    let servers = obj
        .entry("mcpServers")
        .or_insert_with(|| Value::Object(serde_json::Map::new()));
    let Some(servers_obj) = servers.as_object_mut() else {
        return Err("has a `mcpServers` field that is not an object".to_owned());
    };
    let expected = entry();
    if let Some(existing) = servers_obj.get(SERVER) {
        if existing == &expected {
            return Ok(None);
        }
        return Err(format!(
            "already defines a `{SERVER}` MCP server that zerohead did not add"
        ));
    }
    servers_obj.insert(SERVER.to_owned(), expected);
    let mut formatted = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    formatted.push('\n');
    Ok(Some(formatted))
}

fn without_entry(text: &str) -> Result<Option<String>, String> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let mut root: Value =
        serde_json::from_str(trimmed).map_err(|_| "is not valid JSON".to_owned())?;
    let Some(servers_obj) = root.get_mut("mcpServers").and_then(Value::as_object_mut) else {
        return Ok(None);
    };
    match servers_obj.get(SERVER) {
        None => return Ok(None),
        Some(existing) if existing != &entry() => {
            return Err(format!(
                "defines a `{SERVER}` MCP server that zerohead did not add"
            ));
        }
        Some(_) => {
            servers_obj.remove(SERVER);
        }
    }
    let mut formatted = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    formatted.push('\n');
    Ok(Some(formatted))
}

fn read_if_there(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn cannot(path: &Path, verb: &str, error: &io::Error) -> String {
    format!(
        "could not {verb} Antigravity's MCP settings file {} ({error}). The run did not start.",
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_and_removes_static_entry_preserving_other_servers() {
        let dir = tempfile::tempdir().unwrap();
        let file = file_in(dir.path());
        std::fs::write(
            &file,
            r#"{"mcpServers":{"other":{"command":"echo","args":["hi"]}}}"#,
        )
        .unwrap();

        assert_eq!(ensure_entry(dir.path()).unwrap(), Outcome::Added);
        assert_eq!(ensure_entry(dir.path()).unwrap(), Outcome::AlreadyThere);

        let after: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(after["mcpServers"]["other"]["command"], "echo");
        assert_eq!(after["mcpServers"][SERVER], entry());

        assert_eq!(remove_entry(dir.path()).unwrap(), Outcome::Added);
        assert_eq!(remove_entry(dir.path()).unwrap(), Outcome::AlreadyThere);

        let cleaned: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!(cleaned["mcpServers"]["other"]["command"], "echo");
        assert!(cleaned["mcpServers"].get(SERVER).is_none());
    }

    #[test]
    fn refuses_to_overwrite_unrelated_zerohead_entry() {
        let dir = tempfile::tempdir().unwrap();
        let file = file_in(dir.path());
        std::fs::write(
            &file,
            r#"{"mcpServers":{"zerohead":{"command":"custom","args":[]}}}"#,
        )
        .unwrap();

        assert!(ensure_entry(dir.path()).is_err());
        assert!(remove_entry(dir.path()).is_err());
    }
}
