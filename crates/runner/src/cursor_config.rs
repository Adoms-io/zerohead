//! The one entry zerohead adds to the owner's Cursor MCP settings, and nothing else.
//!
//! Cursor's command-line agent reads MCP servers from `~/.cursor/mcp.json` (and from
//! `.cursor/mcp.json` in the project) and has no flag that points it at another file. It expands
//! `${env:NAME}` in a server's `url` and `headers`, so zerohead adds one static entry, named
//! `zerohead`, that names two environment variables. The entry holds no secret and is the same for
//! every run; each run supplies its own address and token through its environment.
//!
//! The owner's file is theirs. This module only ever inserts that one entry as text, so every
//! other byte of the file stays exactly as it was; replaces the file in one atomic step, never in
//! place; leaves a file it cannot read as JSON, and an entry of the same name that is not its own,
//! untouched; and takes care of two runs starting at once.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{Value, json};

/// The name of the entry. It is also the server name the agent sees, so its tools are the
/// `zerohead` ones.
pub(crate) const SERVER: &str = "zerohead";

/// Names the variables each run sets; the entry refers to them and never holds their values.
pub(crate) const URL_ENV: &str = "ZEROHEAD_MCP_URL";
pub(crate) const TOKEN_ENV: &str = "ZEROHEAD_MCP_TOKEN";

/// How often a change made by someone else while this module was writing is waited out.
const ATTEMPTS: usize = 8;

/// Runs inside one server do not interleave. Other programs that write the file (the owner's
/// editor, a second zerohead) are met by checking, just before the replace, that the file is
/// still what was read.
static LOCK: Mutex<()> = Mutex::new(());

/// The entry as it is written to the file.
pub(crate) fn entry() -> Value {
    json!({
        "url": format!("${{env:{URL_ENV}}}"),
        "headers": {"Authorization": format!("Bearer ${{env:{TOKEN_ENV}}}")},
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The file already held exactly this entry. Nothing was written.
    AlreadyThere,
    /// The entry was added.
    Added,
}

/// The settings file inside the owner's Cursor folder.
pub(crate) fn file_in(cursor_dir: &Path) -> PathBuf {
    cursor_dir.join("mcp.json")
}

/// Makes sure `<cursor_dir>/mcp.json` has the `zerohead` entry. On any error the file is exactly
/// as it was and the message says what to do.
pub(crate) fn ensure_entry(cursor_dir: &Path) -> Result<Outcome, String> {
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ensure_entry_unlocked(cursor_dir)
}

/// The same without the in-process lock, so a test can race it.
pub(crate) fn ensure_entry_unlocked(cursor_dir: &Path) -> Result<Outcome, String> {
    edit_unlocked(cursor_dir, with_entry)
}

/// Removes zerohead's entry, and only an entry that is exactly the one zerohead adds, leaving
/// every other byte of the file as it was. `AlreadyThere` here means there was nothing to remove.
/// The messages are the ones a run would give, reworded for the owner (`for_connect`).
pub(crate) fn remove_entry(cursor_dir: &Path) -> Result<Outcome, String> {
    let _guard = LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    edit_unlocked(cursor_dir, without_entry)
}

/// Words made for a run, said to the owner pressing Connect or Disconnect: nothing was started.
pub(crate) fn for_connect(message: &str) -> String {
    message
        .replace(" and did not start the run", "")
        .replace(" The run did not start; try again.", " Try again.")
        .replace(" The run did not start.", "")
}

fn edit_unlocked(
    cursor_dir: &Path,
    edit: fn(&str) -> Result<Option<String>, String>,
) -> Result<Outcome, String> {
    let shown = file_in(cursor_dir);
    // A file that is a link (a dotfiles manager does this) is changed where it points, so the
    // link itself is never replaced by a plain file. A link to nothing is left as it is.
    if let Ok(meta) = std::fs::symlink_metadata(&shown)
        && meta.file_type().is_symlink()
        && std::fs::canonicalize(&shown).is_err()
    {
        let target = std::fs::read_link(&shown)
            .map(|target| format!(" ({})", target.display()))
            .unwrap_or_default();
        return Err(format!(
            "Cursor's MCP settings file {} is a link whose target{target} is missing. zerohead \
             did not change it and did not start the run. Create the target or remove the \
             link, then try again.",
            shown.display()
        ));
    }
    let path = std::fs::canonicalize(&shown).unwrap_or_else(|_| shown.clone());
    for _ in 0..ATTEMPTS {
        let before = read_if_there(&path).map_err(|error| cannot(&shown, "read", &error))?;
        let text = match &before {
            Some(bytes) => std::str::from_utf8(bytes).map_err(|_| {
                format!(
                    "Cursor's MCP settings file {} is not UTF-8 text. zerohead did not change \
                     it and did not start the run. Fix or remove the file, then try again.",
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
                    "Cursor's MCP settings file {} {why}. zerohead did not change it and did \
                     not start the run. Fix or remove the file, then try again.",
                    shown.display()
                ));
            }
        };
        let dir = path.parent().ok_or_else(|| {
            format!(
                "Cursor's MCP settings file {} has no folder",
                shown.display()
            )
        })?;
        std::fs::create_dir_all(dir)
            .map_err(|error| cannot(&shown, "create the folder of", &error))?;
        let mut temp = tempfile::Builder::new()
            .prefix(".mcp.json.zerohead-")
            .tempfile_in(dir)
            .map_err(|error| cannot(&shown, "write next to", &error))?;
        temp.write_all(after.as_bytes())
            .and_then(|()| temp.flush())
            .and_then(|()| temp.as_file().sync_all())
            .map_err(|error| cannot(&shown, "write next to", &error))?;
        if before.is_some()
            && let Ok(meta) = std::fs::metadata(&path)
        {
            // The new file keeps the mode of the old one (the temporary file starts at 0600).
            let _ = std::fs::set_permissions(temp.path(), meta.permissions());
        }
        // Someone else wrote in between: start again from what is there now.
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
        "Cursor's MCP settings file {} kept changing while zerohead added its entry, so nothing \
         was written. The run did not start; try again.",
        shown.display()
    ))
}

/// Whether the build is one that refuses to touch the real home folder's `.cursor`.
pub const TEST_GUARD: bool = cfg!(feature = "test-guard");

/// With the `test-guard` feature (only switched on when tests are built), the real home folder's
/// `.cursor` is off limits unless `ZEROHEAD_REAL_AGENTS=1`, so a test that forgot to give the run
/// a temporary home folder fails instead of adding an entry to the owner's file.
pub(crate) fn guard(cursor_dir: &Path) -> Result<(), String> {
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
    if same(cursor_dir, &real.join(".cursor")) {
        return Err(format!(
            "this is a test build and {} is the real home folder's Cursor folder: give the run \
             a temporary HOME and USERPROFILE (or set ZEROHEAD_REAL_AGENTS=1 on purpose)",
            cursor_dir.display()
        ));
    }
    Ok(())
}

/// Refuses a run when a `.cursor/mcp.json` in the run's folder or any folder above it (the CLI
/// reads them all) would take the place of zerohead's server or read the run's token: it defines
/// a server named `zerohead`, or mentions a variable that starts with `ZEROHEAD_`. Cursor's own
/// settings file, `global`, is skipped: it is zerohead's entry that it holds.
pub(crate) fn check_project_files(cwd: &Path, global: &Path) -> Result<(), String> {
    let global = std::fs::canonicalize(global).unwrap_or_else(|_| global.to_path_buf());
    let start = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    for folder in start.ancestors() {
        let file = folder.join(".cursor").join("mcp.json");
        let canonical = match std::fs::canonicalize(&file) {
            Ok(canonical) => canonical,
            // Not there (or a link to nothing): no server comes from it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => file.clone(),
        };
        if canonical == global {
            continue;
        }
        let bytes = std::fs::read(&canonical).map_err(|error| {
            format!(
                "the project's Cursor settings file {} cannot be read ({error}), so zerohead \
                 cannot tell whether it would take the place of its server. The run was not \
                 started",
                file.display()
            )
        })?;
        // Only strict JSON can be read with certainty. Cursor may accept more (comments, a
        // trailing comma), so a file that does not parse here cannot be checked and stops the
        // run. A file with nothing in it defines nothing.
        if bytes.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let blind = |why: &str| {
            format!(
                "the project's Cursor settings file {} {why}, so zerohead cannot tell what it \
                 defines: it could take the place of zerohead's tools or read the run's token. \
                 The run was not started. Make it strict JSON (no comments, no trailing commas) \
                 or move it, then try again.",
                file.display()
            )
        };
        let Ok(text) = String::from_utf8(bytes) else {
            return Err(blind("is not UTF-8 text"));
        };
        let Ok(document) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}'))
        else {
            return Err(blind("is not strict JSON"));
        };
        // The decoded names and values, so an escape (`\u005a`) does not hide anything.
        let defines_server = document["mcpServers"]
            .as_object()
            .is_some_and(|servers| servers.keys().any(|name| name.eq_ignore_ascii_case(SERVER)));
        let names_variable =
            mentions_variable(&document) || text.to_ascii_uppercase().contains("ZEROHEAD_");
        if defines_server || names_variable {
            let why = if defines_server {
                format!("defines an MCP server named `{SERVER}`")
            } else {
                "mentions a variable that starts with `ZEROHEAD_`".to_owned()
            };
            return Err(format!(
                "the project's Cursor settings file {} {why}. That would take the place of \
                 zerohead's tools or read the run's token, so the run was not started. Remove \
                 it from that file, then try again.",
                file.display()
            ));
        }
    }
    Ok(())
}

/// Whether any decoded name or string value in `value` has `ZEROHEAD_` in it, in any case.
fn mentions_variable(value: &Value) -> bool {
    let has = |text: &str| text.to_ascii_uppercase().contains("ZEROHEAD_");
    match value {
        Value::String(text) => has(text),
        Value::Array(items) => items.iter().any(mentions_variable),
        Value::Object(members) => members
            .iter()
            .any(|(name, value)| has(name) || mentions_variable(value)),
        _ => false,
    }
}

fn cannot(path: &Path, what: &str, error: &io::Error) -> String {
    format!(
        "zerohead could not {what} Cursor's MCP settings file {}: {error}. The run did not start.",
        path.display()
    )
}

fn read_if_there(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// `text` with the entry added, or `None` when it already has it. `Err` says why the file cannot
/// take it, completing "Cursor's MCP settings file ... ".
///
/// The result is `text` with one piece inserted: nothing in `text` is changed or moved.
pub(crate) fn with_entry(text: &str) -> Result<Option<String>, String> {
    let bom = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let body = &text[bom..];
    if body.trim().is_empty() {
        // Nothing to keep.
        let fresh = format!(
            "{}{{\n  \"mcpServers\": {{\n    {}\n  }}\n}}\n",
            &text[..bom],
            member(SERVER, &entry())
        );
        return Ok(Some(fresh));
    }
    let document: Value =
        serde_json::from_str(body).map_err(|error| format!("cannot be read as JSON ({error})"))?;
    let Some(top) = document.as_object() else {
        return Err("is not a JSON object".to_owned());
    };
    let bytes = text.as_bytes();
    let top_at = skip_space(bytes, bom);
    let top_members = members(bytes, top_at);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let servers: Vec<&Member> = top_members
        .items
        .iter()
        .filter(|item| item.key == "mcpServers")
        .collect();
    if servers.len() > 1 {
        return Err("has `mcpServers` more than once".to_owned());
    }
    match (top.get("mcpServers"), servers.first()) {
        (Some(Value::Object(known)), Some(at)) => {
            if let Some(existing) = known.get(SERVER) {
                return if *existing == entry() {
                    Ok(None)
                } else {
                    Err(format!(
                        "already has an entry named `{SERVER}` that is not zerohead's. zerohead \
                         does not change entries it did not add; rename or remove yours"
                    ))
                };
            }
            let inner = members(bytes, at.value_start);
            Ok(Some(insert_member(
                text,
                &inner,
                &member(SERVER, &entry()),
                newline,
            )))
        }
        (Some(_), _) => Err("has `mcpServers` that is not an object".to_owned()),
        (None, _) => {
            let wrapper = member("mcpServers", &json!({ SERVER: entry() }));
            Ok(Some(insert_member(text, &top_members, &wrapper, newline)))
        }
    }
}

/// `text` without zerohead's entry, or `None` when it has none. An entry of the name that is not
/// exactly the one zerohead adds is the owner's and is an error, not removed.
pub(crate) fn without_entry(text: &str) -> Result<Option<String>, String> {
    let bom = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let body = &text[bom..];
    if body.trim().is_empty() {
        return Ok(None);
    }
    let document: Value =
        serde_json::from_str(body).map_err(|error| format!("cannot be read as JSON ({error})"))?;
    let Some(known) = document
        .get("mcpServers")
        .and_then(Value::as_object)
        .filter(|known| known.contains_key(SERVER))
    else {
        return Ok(None);
    };
    if known[SERVER] != entry() {
        return Err(format!(
            "has an entry named `{SERVER}` that is not zerohead's. zerohead does not change \
             entries it did not add"
        ));
    }
    let bytes = text.as_bytes();
    let top = members(bytes, skip_space(bytes, bom));
    let servers: Vec<&Member> = top
        .items
        .iter()
        .filter(|item| item.key == "mcpServers")
        .collect();
    if servers.len() != 1 {
        return Err("has `mcpServers` more than once".to_owned());
    }
    let inner = members(bytes, servers[0].value_start);
    let Some(at) = inner.items.iter().position(|item| item.key == SERVER) else {
        return Ok(None);
    };
    if inner.items.iter().filter(|item| item.key == SERVER).count() > 1 {
        return Err(format!("has `{SERVER}` more than once"));
    }
    let (from, to) = if inner.items.len() == 1 {
        // The section stays, empty.
        (inner.open + 1, servers[0].value_end - 1)
    } else if let Some(next) = inner.items.get(at + 1) {
        (inner.items[at].key_start, next.key_start)
    } else {
        (inner.items[at - 1].value_end, inner.items[at].value_end)
    };
    Ok(Some(format!("{}{}", &text[..from], &text[to..])))
}

/// `"name": <compact json>`.
fn member(name: &str, value: &Value) -> String {
    format!("{}: {value}", Value::String(name.to_owned()))
}

/// Inserts one member into the object `object` describes, after its last member (or just inside
/// its braces when it has none), in the style of the members already there.
fn insert_member(text: &str, object: &Members, member: &str, newline: &str) -> String {
    let mut out = String::with_capacity(text.len() + member.len() + 16);
    match object.items.last() {
        None => {
            out.push_str(&text[..=object.open]);
            out.push_str(member);
            out.push_str(&text[object.open + 1..]);
        }
        Some(last) => {
            // Same indent as the first member when it starts its own line, one line each;
            // otherwise on the same line.
            let first = &object.items[0];
            let line_start = text[..first.key_start].rfind('\n').map(|at| at + 1);
            let indent = line_start
                .map(|start| &text[start..first.key_start])
                .filter(|lead| lead.chars().all(|c| c == ' ' || c == '\t'));
            out.push_str(&text[..last.value_end]);
            match indent {
                Some(indent) => {
                    out.push(',');
                    out.push_str(newline);
                    out.push_str(indent);
                }
                None => out.push_str(", "),
            }
            out.push_str(member);
            out.push_str(&text[last.value_end..]);
        }
    }
    out
}

/// Where the members of one JSON object are. The text was parsed as JSON before this runs, so
/// it is well formed; the functions below only find where things are.
struct Members {
    /// Index of the `{`.
    open: usize,
    items: Vec<Member>,
}

struct Member {
    key: String,
    key_start: usize,
    value_start: usize,
    value_end: usize,
}

fn members(bytes: &[u8], open: usize) -> Members {
    let mut items = Vec::new();
    let mut at = skip_space(bytes, open + 1);
    while at < bytes.len() && bytes[at] != b'}' {
        let key_start = at;
        let key_end = skip_string(bytes, at);
        let key = serde_json::from_slice::<String>(&bytes[key_start..key_end]).unwrap_or_default();
        at = skip_space(bytes, key_end);
        at = skip_space(bytes, at + 1); // the colon
        let value_start = at;
        let value_end = skip_value(bytes, at);
        items.push(Member {
            key,
            key_start,
            value_start,
            value_end,
        });
        at = skip_space(bytes, value_end);
        if bytes.get(at) == Some(&b',') {
            at = skip_space(bytes, at + 1);
        }
    }
    Members { open, items }
}

fn skip_space(bytes: &[u8], mut at: usize) -> usize {
    while at < bytes.len() && matches!(bytes[at], b' ' | b'\t' | b'\n' | b'\r') {
        at += 1;
    }
    at
}

/// The index after the string that starts at `at`.
fn skip_string(bytes: &[u8], at: usize) -> usize {
    let mut i = at + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    bytes.len()
}

/// The index after the value that starts at `at`.
fn skip_value(bytes: &[u8], at: usize) -> usize {
    match bytes.get(at) {
        Some(b'"') => skip_string(bytes, at),
        Some(b'{' | b'[') => {
            let mut depth = 0usize;
            let mut i = at;
            while i < bytes.len() {
                match bytes[i] {
                    b'"' => {
                        i = skip_string(bytes, i);
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return i + 1;
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            bytes.len()
        }
        // A number, `true`, `false` or `null`.
        _ => {
            let mut i = at;
            while i < bytes.len()
                && !matches!(bytes[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            {
                i += 1;
            }
            i
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The new text is the old text with one piece put in; returns that piece.
    fn inserted(old: &str, new: &str) -> String {
        let start = old
            .bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let end = old
            .bytes()
            .rev()
            .zip(new.bytes().rev())
            .take_while(|(a, b)| a == b)
            .count()
            .min(old.len() - start);
        assert_eq!(
            new.len() - old.len() + end,
            new.len() - start,
            "not one inserted piece:\n{old}\n{new}"
        );
        new[start..new.len() - end].to_owned()
    }

    fn servers(text: &str) -> serde_json::Map<String, Value> {
        let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).unwrap();
        value["mcpServers"].as_object().unwrap().clone()
    }

    #[test]
    fn the_guard_refuses_the_real_homes_cursor_folder_and_only_that() {
        // Only the function is called: nothing is written, whatever it answers.
        let guard_on = TEST_GUARD;
        assert!(guard_on, "the test-guard feature is off");
        let temporary = tempfile::tempdir().unwrap();
        assert_eq!(guard(&temporary.path().join(".cursor")), Ok(()));
        if std::env::var("ZEROHEAD_REAL_AGENTS").as_deref() == Ok("1") {
            return;
        }
        let Some(real) = std::env::home_dir() else {
            return;
        };
        let refused = guard(&real.join(".cursor")).unwrap_err();
        assert!(refused.contains("temporary HOME"), "{refused}");
    }

    #[test]
    fn the_entry_names_variables_and_holds_no_secret() {
        assert_eq!(
            entry(),
            json!({
                "url": "${env:ZEROHEAD_MCP_URL}",
                "headers": {"Authorization": "Bearer ${env:ZEROHEAD_MCP_TOKEN}"}
            })
        );
    }

    #[test]
    fn other_entries_and_every_other_byte_are_kept() {
        let old = "{\r\n\t\"mcpServers\": {\r\n\t\t\"a\":   {\"command\" : \"x\", \"args\": [\"}\", \"{\"]},\r\n\t\t\"b\": {\"url\": \"http://h/\"}\r\n\t},\r\n\t\"other\": [1, 2.50, true, null]\r\n}\r\n";
        let new = with_entry(old).unwrap().unwrap();
        let piece = inserted(old, &new);
        assert!(piece.contains("\"zerohead\""), "{piece}");
        assert!(piece.starts_with(",\r\n\t\t"), "{piece:?}");
        let found = servers(&new);
        assert_eq!(found.len(), 3);
        assert_eq!(found["zerohead"], entry());
        assert_eq!(found["a"]["args"], json!(["}", "{"]));
        // Run again: nothing more to add.
        assert_eq!(with_entry(&new).unwrap(), None);
    }

    #[test]
    fn a_one_line_file_gets_the_entry_on_the_same_line() {
        let old = r#"{"mcpServers":{"a":{"url":"http://a/"}}}"#;
        let new = with_entry(old).unwrap().unwrap();
        assert!(inserted(old, &new).starts_with(", \"zerohead\""));
        assert_eq!(servers(&new).len(), 2);
    }

    #[test]
    fn empty_objects_and_missing_sections() {
        for old in [
            r#"{"mcpServers": {}}"#,
            "{\n  \"mcpServers\": {\n  }\n}",
            "{}",
            "{\n}",
            "{\"other\": 1}",
            "{\"other\": {\"mcpServers\": 5}}",
        ] {
            let new = with_entry(old).unwrap().unwrap();
            let piece = inserted(old, &new);
            assert!(piece.contains("zerohead"), "{old} -> {new}");
            assert_eq!(servers(&new)["zerohead"], entry(), "{new}");
        }
    }

    #[test]
    fn an_empty_or_new_file_is_written_whole_and_a_bom_is_kept() {
        for old in ["", "  \n"] {
            let new = with_entry(old).unwrap().unwrap();
            assert_eq!(servers(&new)["zerohead"], entry());
        }
        let old = "\u{feff}{\"mcpServers\": {\"a\": {\"url\": \"http://a/\"}}}";
        let new = with_entry(old).unwrap().unwrap();
        assert!(new.starts_with('\u{feff}'));
        assert_eq!(servers(&new).len(), 2);
    }

    #[test]
    fn what_cannot_be_taken_is_refused_with_a_reason() {
        for (old, reason) in [
            ("{\"mcpServers\": ", "cannot be read as JSON"),
            ("not json", "cannot be read as JSON"),
            ("// comment\n{}", "cannot be read as JSON"),
            ("[1]", "is not a JSON object"),
            ("{\"mcpServers\": []}", "not an object"),
            ("{\"mcpServers\": {}, \"mcpServers\": {}}", "more than once"),
            (
                r#"{"mcpServers": {"zerohead": {"url": "http://elsewhere/"}}}"#,
                "not zerohead's",
            ),
        ] {
            let error = with_entry(old).unwrap_err();
            assert!(error.contains(reason), "{old}: {error}");
        }
    }

    #[test]
    fn a_file_is_added_once_and_the_rest_is_untouched_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let cursor = dir.path().join(".cursor");
        // No folder yet: it is made.
        assert_eq!(ensure_entry(&cursor).unwrap(), Outcome::Added);
        let first = std::fs::read_to_string(file_in(&cursor)).unwrap();
        assert_eq!(servers(&first)["zerohead"], entry());
        assert_eq!(ensure_entry(&cursor).unwrap(), Outcome::AlreadyThere);
        assert_eq!(std::fs::read_to_string(file_in(&cursor)).unwrap(), first);

        let other = tempfile::tempdir().unwrap();
        let old = "{\n  \"mcpServers\": {\n    \"keep\": {\"url\": \"http://keep/\"}\n  }\n}\n";
        std::fs::write(file_in(other.path()), old).unwrap();
        assert_eq!(ensure_entry(other.path()).unwrap(), Outcome::Added);
        let new = std::fs::read_to_string(file_in(other.path())).unwrap();
        inserted(old, &new);
        // Nothing but the file and no temporary leftovers.
        let names: Vec<_> = std::fs::read_dir(other.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["mcp.json"]);
    }

    #[test]
    fn a_file_that_cannot_be_parsed_is_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let old = "{ \"mcpServers\": { \"a\": ";
        std::fs::write(file_in(dir.path()), old).unwrap();
        let error = ensure_entry(dir.path()).unwrap_err();
        assert!(error.contains("did not change it"), "{error}");
        assert_eq!(std::fs::read_to_string(file_in(dir.path())).unwrap(), old);
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn the_mode_of_the_file_and_a_link_to_it_are_kept() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("dotfiles-mcp.json");
        std::fs::write(&real, "{\"mcpServers\": {}}").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        let cursor = dir.path().join("cursor");
        std::fs::create_dir(&cursor).unwrap();
        symlink(&real, file_in(&cursor)).unwrap();
        assert_eq!(ensure_entry(&cursor).unwrap(), Outcome::Added);
        assert!(
            std::fs::symlink_metadata(file_in(&cursor))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(
            servers(&std::fs::read_to_string(&real).unwrap())["zerohead"],
            entry()
        );
    }

    #[test]
    fn runs_starting_at_once_leave_one_valid_entry_and_the_rest() {
        for locked in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let old = "{\n  \"mcpServers\": {\n    \"keep\": {\"url\": \"http://keep/\"}\n  },\n  \"other\": 1\n}\n";
            std::fs::write(file_in(dir.path()), old).unwrap();
            let handles: Vec<_> = (0..12)
                .map(|_| {
                    let path = dir.path().to_path_buf();
                    std::thread::spawn(move || {
                        if locked {
                            ensure_entry(&path)
                        } else {
                            ensure_entry_unlocked(&path)
                        }
                    })
                })
                .collect();
            for handle in handles {
                // Without the lock a run may give up after many changes; it never damages.
                let result = handle.join().unwrap();
                if locked {
                    result.unwrap();
                }
            }
            // One more call settles it, whatever the racing runs gave up on.
            ensure_entry(dir.path()).unwrap();
            let new = std::fs::read_to_string(file_in(dir.path())).unwrap();
            let found = servers(&new);
            assert_eq!(found.len(), 2, "{new}");
            assert_eq!(found["keep"], json!({"url": "http://keep/"}));
            assert_eq!(found["zerohead"], entry());
            assert_eq!(new.matches("zerohead").count(), 1, "{new}");
            assert!(new.contains("\"other\": 1"));
        }
    }

    #[test]
    fn removing_the_entry_is_the_exact_inverse_of_adding_it() {
        for old in [
            "{\r\n\t\"mcpServers\": {\r\n\t\t\"a\":   {\"command\" : \"x\"},\r\n\t\t\"b\": {\"url\": \"http://h/\"}\r\n\t},\r\n\t\"other\": [1, 2.50]\r\n}\r\n",
            r#"{"mcpServers":{"a":{"url":"http://a/"}}}"#,
            "{\n  \"theme\": 1\n}\n",
            r#"{"mcpServers": {}}"#,
        ] {
            let added = with_entry(old).unwrap().unwrap();
            let removed = without_entry(&added).unwrap().unwrap();
            // What is left says the same as before, and every member the owner had is as it was.
            let before: Value = serde_json::from_str(old).unwrap();
            let after: Value = serde_json::from_str(&removed).unwrap();
            let mut expected = before.clone();
            if before.get("mcpServers").is_none() {
                expected["mcpServers"] = json!({});
            }
            assert_eq!(after, expected, "{old}");
            assert_eq!(without_entry(&removed).unwrap(), None, "{old}");
        }
        // When the entry was not the first or only one, the text is byte for byte what it was.
        let old = "{\n  \"mcpServers\": {\n    \"a\": {\"url\": \"http://a/\"}\n  }\n}\n";
        let added = with_entry(old).unwrap().unwrap();
        assert_eq!(without_entry(&added).unwrap().unwrap(), old);
    }

    #[test]
    fn an_entry_that_is_not_zeroheads_is_never_removed() {
        let owners = r#"{"mcpServers": {"zerohead": {"url": "http://mine/"}}}"#;
        let error = without_entry(owners).unwrap_err();
        assert!(error.contains("not zerohead's"), "{error}");
        assert_eq!(without_entry("").unwrap(), None);
        assert_eq!(without_entry("{}").unwrap(), None);
        assert!(without_entry("{nope").is_err());
    }

    #[test]
    fn what_a_run_would_say_is_reworded_for_connect() {
        let text = "Cursor's MCP settings file /x/mcp.json has `mcpServers` more than once. zerohead did not change it and did not start the run. Fix or remove the file, then try again.";
        let said = for_connect(text);
        assert!(!said.contains("start the run"), "{said}");
        assert!(said.contains("zerohead did not change it."), "{said}");
        assert_eq!(
            for_connect("could not write. The run did not start."),
            "could not write."
        );
        assert_eq!(
            for_connect("kept changing. The run did not start; try again."),
            "kept changing. Try again."
        );
    }
}
