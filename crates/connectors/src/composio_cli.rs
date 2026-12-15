//! Composio through its own CLI (`plan/28`).
//!
//! zerohead never reads Composio's key file. It runs the pinned CLI, parses the JSON (or, for
//! `login --no-wait`, the prose) the CLI prints, and keeps grants, approvals and call records in
//! front of every tool call. A session key from `login --no-wait` is an argument of `login --key`
//! and is never written to a log, an error or a prompt. A user key (`uak_`) or a project key
//! (`ak_`) is never taken from the CLI's output.
//!
//! The shapes this parses are the ones Composio's CLI source prints at `@composio/cli@0.6.6`
//! (the `next` tree read 2026-12-10). Tests run a stand-in program, never the real CLI.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

use crate::composio::{COMPOSIO_UNREACHABLE_MSG, ComposioAccountInfo, ComposioToolkitInfo};

/// The only CLI version zerohead will install or run.
pub const PINNED_CLI_VERSION: &str = "0.6.6";

/// What **Turn on Composio** shows, and the only install command it will run.
/// Plugins for coding agents are skipped (`COMPOSIO_INSTALL_PLUGINS=0`).
pub const CLI_INSTALL_COMMAND: &str = "curl -fsSL https://composio.dev/install | \
     COMPOSIO_INSTALL_VERSION=0.6.6 COMPOSIO_INSTALL_PLUGINS=0 sh";

/// `user_id` stored on a connector that was connected through the CLI, so tool calls for it
/// go through the CLI and a project-key import does not treat the account as vanished.
pub const CLI_USER_ID: &str = "composio-cli";

/// How long `login --key` may wait. A pending CLI login expires after ten minutes.
pub const LOGIN_WAIT: Duration = Duration::from_secs(10 * 60);

const VERSION_TIME: Duration = Duration::from_secs(15);
const COMMAND_TIME: Duration = Duration::from_secs(60);
const MAX_OUTPUT: usize = 2 * 1024 * 1024;

/// The address and session key `composio login --no-wait` printed. The key is not an API key.
#[derive(Clone, PartialEq, Eq)]
pub struct LoginStart {
    pub login_url: String,
    pub cli_key: String,
}

impl std::fmt::Debug for LoginStart {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginStart")
            .field("login_url", &"[redacted]")
            .field("cli_key", &"[redacted]")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Whoami {
    pub email: Option<String>,
    pub org: Option<String>,
}

/// The sign-in link `composio link --no-browser --no-wait` printed.
///
/// `@composio/cli@0.6.6` prints a bare dashboard URL (`https://dashboard.composio.dev/...`)
/// without a pre-created `connected_account_id`; older/legacy shapes printed JSON with both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliConnectLink {
    pub redirect_url: String,
    pub connected_account_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    pub message: String,
}

impl CliError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    fn unreachable() -> Self {
        Self::new(COMPOSIO_UNREACHABLE_MSG)
    }
}

/// Linux and macOS. Windows keeps the project key: Composio marks the CLI experimental there.
pub fn sign_in_offered() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos"))
}

pub fn platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// What to say when `found` is not [`PINNED_CLI_VERSION`].
pub fn version_words(found: &str) -> String {
    format!("Composio's CLI is {found}. zerohead needs {PINNED_CLI_VERSION}.")
}

/// The first `x.y.z` in `text`, which is what `composio --version` prints.
pub fn parse_version(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let token = &text[start..i];
            let boundary = i >= bytes.len() || bytes[i] != b'-';
            let mut parts = token.split('.');
            if boundary
                && let (Some(major), Some(minor), Some(patch)) =
                    (parts.next(), parts.next(), parts.next())
                && parts.next().is_none()
                && !major.is_empty()
                && !minor.is_empty()
                && !patch.is_empty()
                && major.chars().all(|c| c.is_ascii_digit())
                && minor.chars().all(|c| c.is_ascii_digit())
                && patch.chars().all(|c| c.is_ascii_digit())
            {
                return Some(token.to_owned());
            }
        } else {
            i += 1;
        }
    }
    None
}

pub fn version_ok(text: &str) -> bool {
    parse_version(text).as_deref() == Some(PINNED_CLI_VERSION)
}

/// Drops session keys, user keys and project keys from text that might be shown or logged.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if let Some(rest) = lower.get(i..)
            && (rest.starts_with("clikey=") || rest.starts_with("cli_key"))
        {
            let key_at = if rest.starts_with("clikey=") {
                i + "clikey=".len()
            } else if let Some(eq) = text[i..].find('=') {
                i + eq + 1
            } else {
                i + 1
            };
            out.push_str(&text[i..key_at.min(text.len())]);
            i = key_at;
            while i < bytes.len() && is_secret_char(bytes[i]) {
                i += 1;
            }
            out.push_str("[redacted]");
            continue;
        }
        if starts_key_prefix(&lower[i..]) {
            let start = i;
            i += 4;
            while i < bytes.len() && is_secret_char(bytes[i]) {
                i += 1;
            }
            if i - start > 8 {
                out.push_str("[redacted]");
                continue;
            }
            i = start;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn is_secret_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn starts_key_prefix(lower: &str) -> bool {
    lower.starts_with("uak_") || lower.starts_with("ak_") || lower.starts_with("ck_")
}

/// Finds `composio` on `PATH`, then in `~/.local/bin` under `home`.
pub fn locate(home: Option<&Path>) -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "composio.exe"
    } else {
        "composio"
    };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = home {
        let candidate = home.join(".local").join("bin").join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub struct Cli {
    program: PathBuf,
}

impl Cli {
    pub fn new(program: PathBuf) -> Self {
        Self { program }
    }

    pub async fn version(&self, cancel: &CancellationToken) -> Result<String, CliError> {
        let ran = self
            .run(&["--version".to_owned()], None, VERSION_TIME, cancel)
            .await?;
        if !ran.success {
            return Err(CliError::unreachable());
        }
        parse_version(&ran.stdout)
            .or_else(|| parse_version(&ran.stderr))
            .ok_or_else(CliError::unreachable)
    }

    pub async fn whoami(&self, cancel: &CancellationToken) -> Result<Option<Whoami>, CliError> {
        let ran = self
            .run(&["whoami".to_owned()], None, COMMAND_TIME, cancel)
            .await?;
        if !ran.success {
            return Ok(None);
        }
        parse_whoami(&ran.stdout)
            .map(Some)
            .ok_or_else(CliError::unreachable)
    }

    pub async fn login_start(&self, cancel: &CancellationToken) -> Result<LoginStart, CliError> {
        let ran = self
            .run(
                &[
                    "login".to_owned(),
                    "--no-wait".to_owned(),
                    "-y".to_owned(),
                    "--no-skill-install".to_owned(),
                ],
                None,
                COMMAND_TIME,
                cancel,
            )
            .await?;
        if !ran.success {
            return Err(CliError::unreachable());
        }
        parse_login_start(&ran.stdout)
            .or_else(|| parse_login_start(&ran.stderr))
            .ok_or_else(CliError::unreachable)
    }

    /// Waits until the browser sign-in finishes. `key` is the session key, not an API key.
    pub async fn login_wait(
        &self,
        key: &str,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<(), CliError> {
        let ran = self
            .run(
                &["login".to_owned(), "--key".to_owned(), key.to_owned()],
                None,
                timeout,
                cancel,
            )
            .await?;
        if ran.success {
            Ok(())
        } else if ran.cancelled {
            Err(CliError::new("Sign-in was cancelled."))
        } else {
            Err(CliError::new(
                "Sign-in was not finished. It waits ten minutes, then you can start it again.",
            ))
        }
    }

    pub async fn logout(&self, cancel: &CancellationToken) -> Result<(), CliError> {
        let _ = self
            .run(
                &["logout".to_owned(), "-y".to_owned()],
                None,
                COMMAND_TIME,
                cancel,
            )
            .await?;
        Ok(())
    }

    pub async fn link(
        &self,
        toolkit: &str,
        cancel: &CancellationToken,
    ) -> Result<CliConnectLink, CliError> {
        let ran = self
            .run(
                &[
                    "link".to_owned(),
                    toolkit.to_owned(),
                    "--no-browser".to_owned(),
                    "--no-wait".to_owned(),
                ],
                None,
                COMMAND_TIME,
                cancel,
            )
            .await?;
        if !ran.success {
            return Err(CliError::unreachable());
        }
        parse_link(&ran.stdout)
            .or_else(|| parse_link(&ran.stderr))
            .ok_or_else(|| {
                tracing::warn!(toolkit, "composio link returned no redirect URL");
                CliError::unreachable()
            })
    }

    pub async fn toolkits(
        &self,
        search: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Vec<ComposioToolkitInfo>, CliError> {
        let mut args = vec![
            "dev".to_owned(),
            "toolkits".to_owned(),
            "list".to_owned(),
            "--limit".to_owned(),
            "100".to_owned(),
        ];
        if let Some(s) = search.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--query".to_owned());
            args.push(s.to_owned());
        }
        let ran = self.run(&args, None, COMMAND_TIME, cancel).await?;
        if !ran.success {
            return Err(CliError::unreachable());
        }
        parse_toolkits(&ran.stdout).ok_or_else(CliError::unreachable)
    }

    pub async fn toolkit(
        &self,
        slug: &str,
        cancel: &CancellationToken,
    ) -> Result<ComposioToolkitInfo, CliError> {
        let items = self.toolkits(Some(slug), cancel).await?;
        items
            .into_iter()
            .find(|item| item.slug.eq_ignore_ascii_case(slug))
            .ok_or_else(|| CliError::new(format!("Composio has no app called {slug}.")))
    }

    /// Raw tool objects, the shape [`crate::composio::normalize_composio_tool`] reads.
    pub async fn tools(
        &self,
        toolkit: &str,
        search: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<Vec<Value>, CliError> {
        let mut args = vec![
            "tools".to_owned(),
            "list".to_owned(),
            toolkit.to_owned(),
            "--limit".to_owned(),
            "1000".to_owned(),
        ];
        if let Some(s) = search.map(str::trim).filter(|s| !s.is_empty()) {
            args.push("--query".to_owned());
            args.push(s.to_owned());
        }
        let ran = self.run(&args, None, COMMAND_TIME, cancel).await?;
        if !ran.success {
            return Err(CliError::unreachable());
        }
        parse_tools(&ran.stdout).ok_or_else(CliError::unreachable)
    }

    pub async fn accounts(
        &self,
        cancel: &CancellationToken,
    ) -> Result<Vec<ComposioAccountInfo>, CliError> {
        let ran = self
            .run(
                &["connections".to_owned(), "list".to_owned()],
                None,
                COMMAND_TIME,
                cancel,
            )
            .await?;
        if !ran.success {
            return Err(CliError::unreachable());
        }
        parse_accounts(&ran.stdout).ok_or_else(CliError::unreachable)
    }

    /// Runs one tool. Arguments go on stdin, not on the command line. The result is the same
    /// MCP-shaped JSON the project-key client returns.
    pub async fn execute(
        &self,
        tool_slug: &str,
        account_id: &str,
        arguments: &Map<String, Value>,
        cancel: &CancellationToken,
    ) -> Result<Value, CliError> {
        let body = serde_json::to_vec(&Value::Object(arguments.clone()))
            .map_err(|_| CliError::unreachable())?;
        let ran = self
            .run(
                &[
                    "execute".to_owned(),
                    tool_slug.to_owned(),
                    "--account".to_owned(),
                    account_id.to_owned(),
                    "-d".to_owned(),
                    "-".to_owned(),
                ],
                Some(body),
                COMMAND_TIME,
                cancel,
            )
            .await?;
        if !ran.success {
            return Err(CliError::unreachable());
        }
        parse_execute(&ran.stdout).ok_or_else(CliError::unreachable)
    }

    pub async fn delete_account(
        &self,
        account_id: &str,
        cancel: &CancellationToken,
    ) -> Result<(), CliError> {
        let ran = self
            .run(
                &[
                    "connections".to_owned(),
                    "remove".to_owned(),
                    account_id.to_owned(),
                    "--yes".to_owned(),
                ],
                None,
                COMMAND_TIME,
                cancel,
            )
            .await?;
        if ran.success {
            Ok(())
        } else {
            Err(CliError::unreachable())
        }
    }

    async fn run(
        &self,
        args: &[String],
        stdin: Option<Vec<u8>>,
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<Ran, CliError> {
        let mut command = Command::new(&self.program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|_| CliError::unreachable())?;
        if let Some(bytes) = stdin {
            if let Some(mut pipe) = child.stdin.take() {
                let _ = pipe.write_all(&bytes).await;
            }
        } else {
            drop(child.stdin.take());
        }
        let mut stdout = child.stdout.take().ok_or_else(CliError::unreachable)?;
        let mut stderr = child.stderr.take().ok_or_else(CliError::unreachable)?;
        let mut out = Vec::new();
        let mut err = Vec::new();
        let read = async {
            use tokio::io::AsyncReadExt;
            let _ = stdout.read_to_end(&mut out).await;
            let _ = stderr.read_to_end(&mut err).await;
            (out, err)
        };
        let read = tokio::time::timeout(timeout, read);
        tokio::pin!(read);
        let pair = tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = child.kill().await;
                return Ok(Ran { success: false, cancelled: true, stdout: String::new(), stderr: String::new() });
            }
            done = &mut read => done,
        };
        let Ok((out, err)) = pair else {
            let _ = child.kill().await;
            return Err(CliError::unreachable());
        };
        if out.len() > MAX_OUTPUT || err.len() > MAX_OUTPUT {
            let _ = child.kill().await;
            return Err(CliError::unreachable());
        }
        let status = child.wait().await.map_err(|_| CliError::unreachable())?;
        let stderr = String::from_utf8_lossy(&err).into_owned();
        if !status.success() {
            let cmd = args.first().map(String::as_str).unwrap_or("");
            let first_line = stderr
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(|line| redact(line).chars().take(200).collect::<String>())
                .unwrap_or_default();
            tracing::warn!(
                subcommand = cmd,
                code = status.code(),
                stderr = %first_line,
                "composio CLI command failed"
            );
        }
        // stdout is parsed for the fields zerohead needs. Errors never quote it, so a key the
        // CLI printed cannot land in a log line built from an error.
        Ok(Ran {
            success: status.success(),
            cancelled: false,
            stdout: String::from_utf8_lossy(&out).into_owned(),
            stderr,
        })
    }
}

struct Ran {
    success: bool,
    cancelled: bool,
    stdout: String,
    stderr: String,
}

pub fn parse_login_start(text: &str) -> Option<LoginStart> {
    for value in json_values(text) {
        let Some(obj) = value.as_object() else {
            continue;
        };
        if let (Some(url), Some(key)) = (
            obj.get("login_url").and_then(Value::as_str),
            obj.get("cli_key").and_then(Value::as_str),
        ) && url.starts_with("https://")
            && !key.is_empty()
        {
            return Some(LoginStart {
                login_url: url.to_owned(),
                cli_key: key.to_owned(),
            });
        }
    }
    for token in text.split_whitespace() {
        let token = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ')' | '('));
        if let Some(key) = cli_key_of(token) {
            return Some(LoginStart {
                login_url: token.to_owned(),
                cli_key: key,
            });
        }
    }
    None
}

fn cli_key_of(url: &str) -> Option<String> {
    if !url.starts_with("https://") {
        return None;
    }
    let query = url.split_once('?')?.1;
    for pair in query.split('&') {
        let (name, value) = pair.split_once('=')?;
        if name.eq_ignore_ascii_case("cliKey") && !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    None
}

pub fn parse_whoami(text: &str) -> Option<Whoami> {
    for value in json_values(text) {
        let Some(obj) = value.as_object() else {
            continue;
        };
        if !obj.contains_key("email") && !obj.contains_key("account_type") {
            continue;
        }
        let email = obj
            .get("email")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let org = obj
            .get("current_org_name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        return Some(Whoami { email, org });
    }
    None
}

pub fn parse_link(text: &str) -> Option<CliConnectLink> {
    for value in json_values(text) {
        let Some(obj) = value.as_object() else {
            continue;
        };
        let Some(url) = obj.get("redirect_url").and_then(Value::as_str) else {
            continue;
        };
        if !is_safe_https_url(url) {
            continue;
        }
        let id = obj
            .get("connected_account_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        return Some(CliConnectLink {
            redirect_url: url.to_owned(),
            connected_account_id: id,
        });
    }
    for token in text.split_whitespace() {
        let token = token.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ')' | '('));
        if is_safe_https_url(token) {
            return Some(CliConnectLink {
                redirect_url: token.to_owned(),
                connected_account_id: None,
            });
        }
    }
    None
}

fn is_safe_https_url(text: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(text) else {
        return false;
    };
    url.scheme() == "https" && url.host_str().is_some()
}

pub fn parse_toolkits(text: &str) -> Option<Vec<ComposioToolkitInfo>> {
    let items = json_items(text)?;
    let mut out = Vec::new();
    for item in items {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(slug) = obj.get("slug").and_then(Value::as_str) else {
            continue;
        };
        if slug.trim().is_empty() {
            continue;
        }
        let name = obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(slug)
            .to_owned();
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(512)
            .collect();
        let schemes = |key: &str| {
            obj.get(key)
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let latest = obj
            .get("latest_version")
            .and_then(Value::as_str)
            .or_else(|| {
                obj.get("meta")
                    .and_then(|meta| meta.get("version"))
                    .and_then(Value::as_str)
            })
            .map(str::to_owned);
        out.push(ComposioToolkitInfo {
            slug: slug.to_owned(),
            name,
            description,
            auth_schemes: schemes("auth_schemes"),
            managed_auth_schemes: schemes("managed_auth_schemes"),
            latest_version: latest.clone(),
            available_versions: latest.into_iter().collect(),
        });
    }
    Some(out)
}

pub fn parse_tools(text: &str) -> Option<Vec<Value>> {
    json_items(text)
}

pub fn parse_accounts(text: &str) -> Option<Vec<ComposioAccountInfo>> {
    // 0.6.6 `composio connections list` prints a JSON object keyed by toolkit slug:
    // `{ "gmail": [ { "id": "ca_...", "status": "ACTIVE", "display_name": ... } ] }` (or `{}`).
    // Also accept a flat array or `{ "items": [...] }`.
    let mut out = Vec::new();
    let mut parsed_any = false;
    for value in json_values(text) {
        if let Some(items) = value.as_array() {
            parsed_any = true;
            for item in items {
                if let Some(acc) = parse_account_item(item, None) {
                    out.push(acc);
                }
            }
            break;
        }
        let Some(obj) = value.as_object() else {
            continue;
        };
        if let Some(items) = obj.get("items").and_then(Value::as_array) {
            parsed_any = true;
            for item in items {
                if let Some(acc) = parse_account_item(item, None) {
                    out.push(acc);
                }
            }
            break;
        }
        if obj.is_empty() || obj.values().all(Value::is_array) {
            parsed_any = true;
            for (toolkit_slug, arr) in obj {
                if let Some(items) = arr.as_array() {
                    for item in items {
                        if let Some(acc) = parse_account_item(item, Some(toolkit_slug)) {
                            out.push(acc);
                        }
                    }
                }
            }
            break;
        }
    }
    parsed_any.then_some(out)
}

fn parse_account_item(item: &Value, default_toolkit: Option<&str>) -> Option<ComposioAccountInfo> {
    let obj = item.as_object()?;
    let id = obj.get("id").and_then(Value::as_str)?;
    if id.is_empty() {
        return None;
    }
    let toolkit = obj
        .get("toolkit_slug")
        .and_then(Value::as_str)
        .or_else(|| {
            obj.get("toolkit")
                .and_then(|toolkit| toolkit.get("slug"))
                .and_then(Value::as_str)
        })
        .or(default_toolkit)
        .unwrap_or("")
        .to_owned();
    let status = obj
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("ACTIVE")
        .to_owned();
    let user_id = obj
        .get("user_id")
        .and_then(Value::as_str)
        .unwrap_or(CLI_USER_ID)
        .to_owned();
    let label = obj
        .get("display_name")
        .and_then(Value::as_str)
        .or_else(|| obj.get("alias").and_then(Value::as_str))
        .or_else(|| obj.get("label").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(ComposioAccountInfo {
        id: id.to_owned(),
        user_id,
        toolkit_slug: toolkit,
        status,
        auth_config_id: None,
        auth_scheme: None,
        label,
    })
}

/// The MCP-shaped result [`crate::catalog`] reads, from the CLI's execute JSON.
pub fn parse_execute(text: &str) -> Option<Value> {
    for value in json_values(text) {
        let Some(obj) = value.as_object() else {
            continue;
        };
        if obj.contains_key("isError") {
            return Some(value);
        }
        let Some(successful) = obj.get("successful").and_then(Value::as_bool) else {
            continue;
        };
        if successful {
            let data = obj.get("data").cloned().unwrap_or(Value::Null);
            if data.is_null() {
                return Some(json!({ "content": [], "isError": false }));
            }
            return Some(json!({
                "content": [],
                "structuredContent": data,
                "isError": false,
            }));
        }
        let err = obj.get("error").cloned().unwrap_or(Value::Null);
        let text = match err {
            Value::String(s) if !s.trim().is_empty() => s,
            Value::Null => "Composio reported a tool error".to_owned(),
            other => other.to_string(),
        };
        return Some(json!({
            "content": [{ "type": "text", "text": text }],
            "isError": true,
        }));
    }
    None
}

fn json_items(text: &str) -> Option<Vec<Value>> {
    for value in json_values(text) {
        if let Some(items) = value.as_array() {
            return Some(items.clone());
        }
        if let Some(items) = value.get("items").and_then(Value::as_array) {
            return Some(items.clone());
        }
        if let Some(items) = value.get("tools").and_then(Value::as_array) {
            return Some(items.clone());
        }
    }
    None
}

fn json_values(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if (bytes[i] == b'{' || bytes[i] == b'[')
            && let Some(end) = json_end(text, i)
            && let Ok(value) = serde_json::from_str::<Value>(&text[i..=end])
        {
            out.push(value);
            i = end + 1;
            continue;
        }
        i += 1;
    }
    out
}

fn json_end(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escape = false;
    for (offset, byte) in bytes.iter().enumerate().skip(start) {
        if in_string {
            if escape {
                escape = false;
            } else if *byte == b'\\' {
                escape = true;
            } else if *byte == b'"' {
                in_string = false;
            }
            continue;
        }
        match *byte {
            b'"' => in_string = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(offset);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOGIN_PROSE: &str = "Open this URL in your browser to log in:\n\n https://dashboard.composio.dev/?cliKey=sess_test\n\nConfirmation code: ABCD\n\nThen run this command to complete login:\n\n composio login --poll\n";

    #[test]
    fn login_prose_and_legacy_json_both_yield_a_url_and_session_key() {
        let prose = parse_login_start(LOGIN_PROSE).unwrap();
        assert_eq!(prose.cli_key, "sess_test");
        assert!(prose.login_url.contains("cliKey=sess_test"));
        assert!(!format!("{prose:?}").contains("sess_test"));

        let legacy = r#"{"status":"pending","login_url":"https://dashboard.composio.dev/?cliKey=old","cli_key":"old","expires_at":"2026-12-10T00:00:00Z"}"#;
        let parsed = parse_login_start(legacy).unwrap();
        assert_eq!(parsed.cli_key, "old");
    }

    #[test]
    fn whoami_link_tools_and_execute_match_the_pinned_cli_shapes() {
        let who = parse_whoami(
            r#"{"account_type":"human","email":"ada@example.com","current_org_name":"Ada","enhanced_controls_enabled":false}"#,
        )
        .unwrap();
        assert_eq!(who.email.as_deref(), Some("ada@example.com"));

        let link = parse_link(
            r#"{"status":"pending","message":"Complete authorization by opening the URL","connected_account_id":"ca_test","redirect_url":"https://connect.composio.dev/link/test","toolkit":"gmail","project_type":"CONSUMER"}"#,
        )
        .unwrap();
        assert_eq!(link.connected_account_id.as_deref(), Some("ca_test"));

        let bare_link =
            parse_link("https://dashboard.composio.dev/jawad/~/connect/apps/twitter?open=true\n")
                .unwrap();
        assert_eq!(
            bare_link.redirect_url,
            "https://dashboard.composio.dev/jawad/~/connect/apps/twitter?open=true"
        );
        assert_eq!(bare_link.connected_account_id, None);

        let prose_link = parse_link(
            "Open this URL in your browser:\n\n  https://dashboard.composio.dev/org/~/connect/apps/gmail?open=true\n",
        )
        .unwrap();
        assert_eq!(
            prose_link.redirect_url,
            "https://dashboard.composio.dev/org/~/connect/apps/gmail?open=true"
        );
        assert_eq!(prose_link.connected_account_id, None);
        assert!(parse_link("http://example.com/not-https").is_none());

        let tools = parse_tools(
            r#"[{"slug":"GMAIL_SEND_EMAIL","name":"Send","description":"Send an email","tags":[]}]"#,
        )
        .unwrap();
        assert_eq!(tools[0]["slug"], "GMAIL_SEND_EMAIL");

        let executed =
            parse_execute(r#"{"successful":true,"data":{"ok":true},"error":null}"#).unwrap();
        assert_eq!(executed["isError"], false);
        assert_eq!(executed["structuredContent"]["ok"], true);

        let failed = parse_execute(r#"{"successful":false,"data":null,"error":"nope"}"#).unwrap();
        assert_eq!(failed["isError"], true);

        let empty_accounts = parse_accounts("{}").unwrap();
        assert!(empty_accounts.is_empty());

        let grouped_accounts = parse_accounts(
            r#"{"gmail":[{"id":"ca_1","status":"ACTIVE","display_name":"ada@example.com","word_id":"castle"}]}"#,
        )
        .unwrap();
        assert_eq!(grouped_accounts.len(), 1);
        assert_eq!(grouped_accounts[0].id, "ca_1");
        assert_eq!(grouped_accounts[0].toolkit_slug, "gmail");
        assert_eq!(
            grouped_accounts[0].label.as_deref(),
            Some("ada@example.com")
        );
    }

    #[test]
    fn a_version_other_than_the_pin_is_refused_in_words() {
        assert!(version_ok("0.6.6"));
        assert!(version_ok("composio version 0.6.6\n"));
        assert!(!version_ok("0.6.5"));
        assert_eq!(
            version_words("0.6.5"),
            "Composio's CLI is 0.6.5. zerohead needs 0.6.6."
        );
    }

    #[test]
    fn keys_are_stripped_from_text_that_might_be_shown() {
        let leaked = "failed uak_supersecretvalue and ak_projectkeyvalue cliKey=sess_secret";
        let shown = redact(leaked);
        assert!(!shown.contains("supersecret"));
        assert!(!shown.contains("projectkey"));
        assert!(!shown.contains("sess_secret"));
        assert!(shown.contains("[redacted]"));
    }

    #[test]
    fn unreadable_output_does_not_quote_a_key() {
        assert!(parse_login_start("uak_not_a_login").is_none());
        assert!(parse_execute("not json uak_still_secret").is_none());
    }

    /// The stand-in is the only `composio` a test runs. It never opens a network connection.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_stand_in_speaks_the_pinned_shapes() {
        let dir = tempfile::tempdir().unwrap();
        let script = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/composio_cli/composio");
        let state = dir.path().join("state");
        std::fs::create_dir_all(&state).unwrap();
        let bin = dir.path().join("composio");
        std::fs::write(
            &bin,
            format!(
                "#!/bin/sh\nexport COMPOSIO_CLI_STANDIN_STATE='{}'\nexec '{}' \"$@\"\n",
                state.display(),
                script.display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cli = Cli::new(bin);
        let cancel = CancellationToken::new();
        assert_eq!(cli.version(&cancel).await.unwrap(), "0.6.6");
        assert!(cli.whoami(&cancel).await.unwrap().is_none());
        let start = cli.login_start(&cancel).await.unwrap();
        assert!(start.login_url.starts_with("https://"));
        assert!(!format!("{start:?}").contains("sess_test"));
        cli.login_wait(&start.cli_key, Duration::from_secs(5), &cancel)
            .await
            .unwrap();
        let who = cli.whoami(&cancel).await.unwrap().unwrap();
        assert_eq!(who.email.as_deref(), Some("ada@example.com"));
        let toolkits = cli.toolkits(None, &cancel).await.unwrap();
        assert!(toolkits.iter().any(|t| t.slug == "gmail"));
        let gmail_only = cli.toolkits(Some("gmail"), &cancel).await.unwrap();
        assert_eq!(gmail_only.len(), 1);
        assert_eq!(gmail_only[0].slug, "gmail");
        let link = cli.link("gmail", &cancel).await.unwrap();
        assert_eq!(link.connected_account_id.as_deref(), Some("ca_test"));
        let accounts = cli.accounts(&cancel).await.unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "ca_test");
        assert_eq!(accounts[0].toolkit_slug, "gmail");
        let tools = cli.tools("gmail", Some("send"), &cancel).await.unwrap();
        assert_eq!(tools[0]["slug"], "GMAIL_SEND_EMAIL");
        let mut args = Map::new();
        args.insert("subject".into(), Value::String("Hello".into()));
        let out = cli
            .execute("GMAIL_SEND_EMAIL", "ca_test", &args, &cancel)
            .await
            .unwrap();
        assert_eq!(out["structuredContent"]["ok"], true);
        assert!(!out.to_string().contains("uak_"));
        cli.delete_account("ca_test", &cancel).await.unwrap();
        cli.logout(&cancel).await.unwrap();
    }

    /// Offline contract check against the real pinned `composio` binary (zero network calls).
    /// Run after bumping `PINNED_CLI_VERSION` or changing any CLI subcommand/flag:
    /// `cargo test -p zerohead-connectors real_composio_cli_supports_every_invoked_subcommand_and_flag -- --ignored`
    #[tokio::test]
    #[ignore = "requires local pinned composio CLI binary"]
    async fn real_composio_cli_supports_every_invoked_subcommand_and_flag() {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let program =
            locate(home.as_deref()).expect("composio CLI not found on PATH or ~/.local/bin");
        let cli = Cli::new(program);
        let cancel = CancellationToken::new();
        let version = cli.version(&cancel).await.unwrap();
        assert!(
            version_ok(&version),
            "expected composio {PINNED_CLI_VERSION}, found {version}"
        );

        let checks: &[(&[&str], &[&str])] = &[
            (&["whoami", "--help"], &[]),
            (
                &["login", "--help"],
                &["--no-wait", "-y", "--no-skill-install", "--key"],
            ),
            (&["logout", "--help"], &["-y"]),
            (&["link", "--help"], &["--no-browser", "--no-wait"]),
            (
                &["dev", "toolkits", "list", "--help"],
                &["--limit", "--query"],
            ),
            (&["tools", "list", "--help"], &["--limit", "--query"]),
            (&["connections", "list", "--help"], &[]),
            (&["connections", "remove", "--help"], &["--yes"]),
            (&["execute", "--help"], &["--account", "-d"]),
        ];

        for (cmd, expected_flags) in checks {
            let args: Vec<String> = cmd.iter().map(|s| (*s).to_owned()).collect();
            let ran = cli.run(&args, None, VERSION_TIME, &cancel).await.unwrap();
            let combined = format!("{}\n{}", ran.stdout, ran.stderr);
            assert!(
                ran.success,
                "`composio {}` failed:\n{combined}",
                cmd.join(" ")
            );
            for flag in *expected_flags {
                assert!(
                    combined.contains(flag),
                    "`composio {}` help missing flag `{flag}`:\n{combined}",
                    cmd.join(" ")
                );
            }
        }
    }
}
