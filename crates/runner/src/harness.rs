//! Agent harnesses: finding the vendors' command-line agents, checking them, installing them and
//! (for Cursor) the one settings entry Connect adds. Nothing here starts a model run.
//!
//! A check runs `--version` and, where the harness has one, its sign-in status command. Both are
//! local commands that never send a prompt. Everything has a time limit and kills the program's
//! whole process tree at it.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use zerohead_core::{AdapterKind, HarnessCheck, SignIn, now_ms};

use crate::antigravity_config;
use crate::cursor_config;
use crate::platform;

/// The harnesses, in the order the app lists them.
pub const HARNESSES: [AdapterKind; 6] = [
    AdapterKind::ClaudeCode,
    AdapterKind::Codex,
    AdapterKind::Cursor,
    AdapterKind::Opencode,
    AdapterKind::Pi,
    AdapterKind::Antigravity,
];

/// How long `--version` and a sign-in status command may take.
const CHECK_TIME: Duration = Duration::from_secs(15);

/// How long a sign-in status command may take: a stuck one must not hold a check for long.
const SIGN_IN_TIME: Duration = Duration::from_secs(5);

/// How long an installer may run.
const INSTALL_TIME: Duration = Duration::from_secs(15 * 60);

/// Lines of an installer's output that are kept.
const OUTPUT_LINES: usize = 200;

/// What is fixed about one harness.
pub struct Spec {
    pub label: &'static str,
    /// The program's name on `PATH`.
    pub program: &'static str,
    /// Where the vendor documents the install.
    pub vendor_url: &'static str,
    /// The vendor's own installer, as one `bash` command line. `None`: no installer zerohead
    /// can run for this harness on this kind of computer.
    pub install: &'static str,
    /// The arguments of the sign-in status command, or none where there is no such command.
    pub sign_in: &'static [&'static str],
    /// Variables the installer is started with: the switch its script reads to skip questions,
    /// where it has one. Found by reading the script (Codex's `CODEX_NON_INTERACTIVE`); the
    /// scripts of Claude Code, OpenCode and Pi have none, and Cursor's could not be read.
    pub install_env: &'static [(&'static str, &'static str)],
    /// Folders under the home folder the vendor's installer uses, which a service's `PATH` often
    /// lacks.
    pub homes: &'static [&'static str],
}

pub fn is_harness(kind: AdapterKind) -> bool {
    HARNESSES.contains(&kind)
}

pub fn spec(kind: AdapterKind) -> Option<&'static Spec> {
    const CLAUDE: Spec = Spec {
        label: "Claude Code",
        program: "claude",
        vendor_url: "https://code.claude.com/docs/en/setup",
        install: "curl -fsSL https://claude.ai/install.sh | bash",
        sign_in: &["auth", "status"],
        install_env: &[],
        homes: &[".local/bin", ".claude/local"],
    };
    const CODEX: Spec = Spec {
        label: "Codex",
        program: "codex",
        vendor_url: "https://github.com/openai/codex",
        install: "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
        sign_in: &["login", "status"],
        install_env: &[("CODEX_NON_INTERACTIVE", "1")],
        homes: &[".local/bin", ".codex/bin"],
    };
    const CURSOR: Spec = Spec {
        label: "Cursor",
        program: "cursor-agent",
        vendor_url: "https://cursor.com/docs/cli/overview",
        install: "curl -fsS https://cursor.com/install | bash",
        sign_in: &["status"],
        install_env: &[],
        homes: &[".local/bin", ".cursor/bin"],
    };
    const OPENCODE: Spec = Spec {
        label: "OpenCode",
        program: "opencode",
        vendor_url: "https://opencode.ai/docs/",
        install: "curl -fsSL https://opencode.ai/v2/install | bash",
        sign_in: &[],
        install_env: &[],
        homes: &[".local/bin", ".opencode/bin"],
    };
    const PI: Spec = Spec {
        label: "Pi",
        program: "pi",
        vendor_url: "https://github.com/earendil-works/pi",
        install: "curl -fsSL https://pi.dev/install.sh | bash",
        sign_in: &[],
        install_env: &[],
        homes: &[".local/bin", ".pi/bin"],
    };
    const ANTIGRAVITY: Spec = Spec {
        label: "Antigravity",
        program: "agy",
        vendor_url: "https://antigravity.google/docs/cli/reference.md",
        install: "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        sign_in: &["login", "--status"],
        install_env: &[],
        homes: &[".local/bin", ".antigravity/bin", ".gemini/bin"],
    };
    match kind {
        AdapterKind::ClaudeCode => Some(&CLAUDE),
        AdapterKind::Codex => Some(&CODEX),
        AdapterKind::Cursor => Some(&CURSOR),
        AdapterKind::Opencode => Some(&OPENCODE),
        AdapterKind::Pi => Some(&PI),
        AdapterKind::Antigravity => Some(&ANTIGRAVITY),
        AdapterKind::Http | AdapterKind::Process => None,
    }
}

/// What zerohead runs to install a harness: the command line shown to the owner and the program
/// and arguments that run it. They are the same text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallPlan {
    pub shown: String,
    pub argv: Vec<String>,
    /// Variables the installer is started with, for the switches a vendor's script reads to skip
    /// its questions (never anything secret).
    pub env: Vec<(String, String)>,
}

/// The vendor's installer for `kind`, or `None` where zerohead does not run one (the vendors'
/// installers are `bash` scripts, so Windows has none).
pub fn install_plan(kind: AdapterKind) -> Option<InstallPlan> {
    if !cfg!(unix) {
        return None;
    }
    let spec = spec(kind)?;
    Some(InstallPlan {
        shown: spec.install.to_owned(),
        // `pipefail`: a failed download is a failed install, not the empty script's success.
        argv: ["bash", "-o", "pipefail", "-c", spec.install]
            .map(str::to_owned)
            .to_vec(),
        env: spec
            .install_env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    })
}

/// Finds the program of `kind`: the file the owner named, else `PATH` (or only `folders`, when
/// they are given: a test's way to leave the real `PATH` out), else the folders the vendor's
/// installer uses under `home`. `Err` says why a named file cannot be used.
pub fn locate(
    kind: AdapterKind,
    named: Option<&str>,
    home: Option<&Path>,
    folders: Option<&[PathBuf]>,
) -> Result<Option<PathBuf>, String> {
    let Some(spec) = spec(kind) else {
        return Err("this is not an agent harness".to_owned());
    };
    if let Some(named) = named.map(str::trim).filter(|named| !named.is_empty()) {
        let path = PathBuf::from(named);
        if !path.is_absolute() {
            return Err(
                "give the full path of the program, starting at the root folder".to_owned(),
            );
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            return Err(format!("there is no file at {named}"));
        };
        if !meta.is_file() {
            return Err(format!("{named} is not a program"));
        }
        return Ok(Some(path));
    }
    match folders {
        None => {
            if let Ok(found) = which::which(spec.program) {
                return Ok(Some(found));
            }
        }
        Some(folders) => {
            for folder in folders {
                if let Ok(found) = which::which(folder.join(spec.program)) {
                    return Ok(Some(found));
                }
            }
        }
    }
    for folder in spec.homes {
        let Some(home) = home else { break };
        // On Windows the program found is `pi.exe` or `pi.cmd`, not the bare name asked for.
        if let Ok(found) = which::which(home.join(folder).join(spec.program)) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Runs the program's `--version` and its sign-in status command. Never a prompt.
pub async fn check(kind: AdapterKind, program: &Path) -> HarnessCheck {
    let checked_at = now_ms();
    let Some(spec) = spec(kind) else {
        return failed("this is not an agent harness", checked_at);
    };
    let ran = match capture(program, &["--version"], &[], CHECK_TIME).await {
        Ok(ran) => ran,
        Err(why) => return failed(&why, checked_at),
    };
    let said = first_line(&ran.stdout).or_else(|| first_line(&ran.stderr));
    let version = match (ran.status.success(), said) {
        (true, Some(version)) => version,
        (true, None) => {
            return failed("it ran, but printed no version", checked_at);
        }
        (false, said) => {
            return failed(
                &match said {
                    Some(said) => format!("`--version` failed: {said}"),
                    None => "`--version` failed".to_owned(),
                },
                checked_at,
            );
        }
    };
    let (sign_in, note) = sign_in(spec, program).await;
    HarnessCheck {
        version: Some(version),
        sign_in,
        note,
        problem: None,
        checked_at,
    }
}

fn failed(problem: &str, checked_at: i64) -> HarnessCheck {
    HarnessCheck {
        version: None,
        sign_in: SignIn::Unknown,
        note: None,
        problem: Some(problem.to_owned()),
        checked_at,
    }
}

const COULD_NOT_TELL: &str = "zerohead could not tell whether you are signed in.";

async fn sign_in(spec: &Spec, program: &Path) -> (SignIn, Option<String>) {
    if spec.sign_in.is_empty() {
        return (
            SignIn::Unknown,
            Some(format!(
                "{} has no command that says whether it is signed in. Its first run will say.",
                spec.label
            )),
        );
    }
    let Ok(ran) = capture(program, spec.sign_in, &[], SIGN_IN_TIME).await else {
        return (SignIn::Unknown, Some(COULD_NOT_TELL.to_owned()));
    };
    match read_sign_in(&ran.stdout, &ran.stderr) {
        SignIn::Unknown => (SignIn::Unknown, Some(COULD_NOT_TELL.to_owned())),
        known => (
            known,
            first_line(&ran.stdout).or_else(|| first_line(&ran.stderr)),
        ),
    }
}

/// What a status command's words say. Only a clear phrase, or the JSON Claude Code documents
/// (`"loggedIn": true|false`), counts. An exit code alone does not: a crash, a missing network
/// or a command the program does not know are all "not known", and zerohead says so rather than
/// telling the owner to sign in.
fn read_sign_in(stdout: &str, stderr: &str) -> SignIn {
    let text = format!("{stdout} {stderr}").to_ascii_lowercase();
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
    if compact.contains("\"loggedin\":false")
        || says(&[
            "not logged in",
            "not signed in",
            "not authenticated",
            "logged out",
            "no credentials",
        ])
    {
        return SignIn::NotSignedIn;
    }
    if compact.contains("\"loggedin\":true")
        || says(&[
            "logged in as",
            "logged in using",
            "logged in with",
            "signed in as",
            "signed in with",
            "authenticated as",
        ])
    {
        return SignIn::SignedIn;
    }
    SignIn::Unknown
}

fn first_line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(crate::summary::shorten(line))
}

struct Captured {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

/// Runs a program to its end, or kills its whole process tree at `limit`. Stdin is closed, so
/// nothing can wait for an answer. Reads at most 64 KiB of each stream.
async fn capture(
    program: &Path,
    args: &[&str],
    env: &[(&str, &str)],
    limit: Duration,
) -> Result<Captured, String> {
    const HINT: &str = "the program can no longer be found";
    let shown = program.to_string_lossy().into_owned();
    let mut command = platform::command(&shown, HINT).map_err(|error| error.to_string())?;
    command
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    async fn read(pipe: Option<impl AsyncRead + Unpin>) -> String {
        let Some(pipe) = pipe else {
            return String::new();
        };
        let mut bytes = Vec::new();
        let _ = pipe.take(64 * 1024).read_to_end(&mut bytes).await;
        String::from_utf8_lossy(&bytes).into_owned()
    }
    let mut child =
        platform::spawn(command).map_err(|error| format!("it did not start: {error}"))?;
    let out = child.stdout().take();
    let err = child.stderr().take();
    let readers = tokio::spawn(async move { (read(out).await, read(err).await) });
    let status = match tokio::time::timeout(limit, platform::wait(&mut child)).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            readers.abort();
            return Err(format!("it did not finish: {error}"));
        }
        Err(_) => {
            platform::kill_tree(&mut child);
            let _ = crate::process::reap_or_give_up(&mut child, Duration::from_secs(5)).await;
            readers.abort();
            return Err(format!("it took longer than {} seconds", limit.as_secs()));
        }
    };
    // Whatever it left running goes with it, then its output ends.
    platform::kill_tree(&mut child);
    let (stdout, stderr) = match tokio::time::timeout(Duration::from_secs(2), readers).await {
        Ok(Ok(said)) => said,
        _ => (String::new(), String::new()),
    };
    Ok(Captured {
        status,
        stdout,
        stderr,
    })
}

/// Runs an installer and hands each line of its output to `line`. Stops it, and everything it
/// started, after 15 minutes. `Err` says what went wrong and what to do.
pub async fn run_install(
    plan: &InstallPlan,
    home: Option<&Path>,
    line: impl Fn(String) + Send + Sync + 'static,
) -> Result<(), String> {
    let Some((program, args)) = plan.argv.split_first() else {
        return Err("there is nothing to run".to_owned());
    };
    let mut command =
        platform::command(program, "the installer needs this program").map_err(|error| {
            format!("{error}. Install it, or install the harness yourself, then press Connect.")
        })?;
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.envs(plan.env.iter().map(|(name, value)| (name, value)));
    // Never with sudo: a vendor script that offers it is told not to.
    command.env_remove("CLAUDE_INSTALL_ALLOW_SUDO");
    if let Some(home) = home {
        command.env("HOME", home);
    }
    // A fresh folder of its own to work in, removed when the install ends, so the script never
    // runs (or leaves anything) in the folder the server happens to be in.
    let work = tempfile::Builder::new()
        .prefix("zerohead-install-")
        .tempdir()
        .map_err(|error| format!("zerohead could not make a folder for the installer: {error}"))?;
    command.current_dir(work.path());
    let mut child = platform::spawn(command)
        .map_err(|error| format!("the installer did not start: {error}"))?;
    let line = std::sync::Arc::new(line);
    let mut readers = Vec::new();
    let pipes: [Option<Box<dyn AsyncRead + Send + Unpin>>; 2] = [
        child.stdout().take().map(|pipe| Box::new(pipe) as _),
        child.stderr().take().map(|pipe| Box::new(pipe) as _),
    ];
    for pipe in pipes.into_iter().flatten() {
        let line = line.clone();
        readers.push(tokio::spawn(async move {
            let mut reader = BufReader::new(pipe);
            let mut text = String::new();
            loop {
                text.clear();
                match reader.read_line(&mut text).await {
                    Ok(0) | Err(_) => break,
                    // Never more than 16 KiB of one line.
                    Ok(_) => line(text.trim_end().chars().take(16 * 1024).collect()),
                }
            }
        }));
    }
    let status = match tokio::time::timeout(INSTALL_TIME, platform::wait(&mut child)).await {
        Ok(Ok(status)) => status,
        Ok(Err(error)) => {
            platform::kill_tree(&mut child);
            return Err(format!("the installer did not finish: {error}"));
        }
        Err(_) => {
            platform::kill_tree(&mut child);
            let _ = crate::process::reap_or_give_up(&mut child, Duration::from_secs(5)).await;
            return Err("the installer took longer than 15 minutes and was stopped. Try again, or install it yourself and press Connect.".to_owned());
        }
    };
    // Whatever it left running goes with it; then what it printed last is read.
    platform::kill_tree(&mut child);
    for reader in readers {
        let _ = tokio::time::timeout(Duration::from_secs(2), reader).await;
    }
    if status.success() {
        Ok(())
    } else {
        let how = match status.code() {
            Some(code) => format!("exited with code {code}"),
            None => "was stopped by a signal".to_owned(),
        };
        Err(format!(
            "the vendor's installer {how}. Read its output above. You can run the command yourself in a terminal, then press Connect."
        ))
    }
}

/// Keeps the last [`OUTPUT_LINES`] lines.
pub fn keep_tail(lines: &mut Vec<String>, line: String) {
    lines.push(line);
    if lines.len() > OUTPUT_LINES {
        let extra = lines.len() - OUTPUT_LINES;
        lines.drain(..extra);
    }
}

// The settings entry. Cursor is the one harness with a settings file zerohead can add a visible
// entry to that its runs read; see `plan/05` §5.

/// Whether Connect adds an entry to this harness's own settings.
pub fn has_settings_entry(kind: AdapterKind) -> bool {
    matches!(kind, AdapterKind::Cursor | AdapterKind::Antigravity)
}

/// The file Connect adds zerohead's entry to, for `kind` under `home`.
pub fn settings_file(kind: AdapterKind, home: &Path) -> Option<PathBuf> {
    match kind {
        AdapterKind::Cursor => Some(cursor_config::file_in(&home.join(".cursor"))),
        AdapterKind::Antigravity => Some(antigravity_config::file_in(
            &home.join(".gemini").join("config"),
        )),
        _ => None,
    }
}

/// Adds zerohead's entry to the harness's settings. Returns the file when one was involved.
/// Leaves everything else in the file as it was; an entry of that name that is not zerohead's
/// stops Connect.
pub fn add_settings_entry(kind: AdapterKind, home: &Path) -> Result<Option<PathBuf>, String> {
    let Some(file) = settings_file(kind, home) else {
        return Ok(None);
    };
    match kind {
        AdapterKind::Cursor => {
            let dir = home.join(".cursor");
            cursor_config::guard(&dir)?;
            cursor_config::ensure_entry(&dir)
                .map_err(|error| cursor_config::for_connect(&error))?;
        }
        AdapterKind::Antigravity => {
            let dir = home.join(".gemini").join("config");
            antigravity_config::guard(&dir)?;
            antigravity_config::ensure_entry(&dir)
                .map_err(|error| antigravity_config::for_connect(&error))?;
        }
        _ => return Ok(None),
    }
    Ok(Some(file))
}

/// Removes exactly the entry [`add_settings_entry`] adds.
pub fn remove_settings_entry(kind: AdapterKind, home: &Path) -> Result<(), String> {
    match kind {
        AdapterKind::Cursor => {
            let dir = home.join(".cursor");
            cursor_config::guard(&dir)?;
            cursor_config::remove_entry(&dir)
                .map(drop)
                .map_err(|error| cursor_config::for_connect(&error))
        }
        AdapterKind::Antigravity => {
            let dir = home.join(".gemini").join("config");
            antigravity_config::guard(&dir)?;
            antigravity_config::remove_entry(&dir)
                .map(drop)
                .map_err(|error| antigravity_config::for_connect(&error))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_harness_has_a_spec_and_nothing_else_does() {
        for kind in HARNESSES {
            let spec = spec(kind).unwrap();
            assert!(is_harness(kind));
            assert!(spec.install.starts_with("curl "), "{}", spec.install);
            assert!(!spec.program.is_empty());
        }
        assert!(spec(AdapterKind::Http).is_none());
        assert!(spec(AdapterKind::Process).is_none());
        assert!(!is_harness(AdapterKind::Process));
    }

    #[test]
    fn the_install_that_runs_is_the_install_that_is_shown() {
        for kind in HARNESSES {
            let plan = install_plan(kind);
            if cfg!(unix) {
                let plan = plan.unwrap();
                assert_eq!(plan.argv.last().unwrap(), &plan.shown);
                assert!(!plan.shown.contains("sudo"));
            } else {
                assert!(plan.is_none());
            }
        }
    }

    #[test]
    fn sign_in_is_read_from_a_clear_phrase_or_the_documented_json_and_nothing_else() {
        let read = |out: &str| read_sign_in(out, "");
        assert_eq!(read("{\"loggedIn\": true}"), SignIn::SignedIn);
        assert_eq!(read("{ \"loggedIn\" : false }"), SignIn::NotSignedIn);
        assert_eq!(read("Logged in using ChatGPT"), SignIn::SignedIn);
        assert_eq!(read("Logged in as unrecognized-user"), SignIn::SignedIn);
        assert_eq!(read("Not logged in"), SignIn::NotSignedIn);
        assert_eq!(
            read_sign_in("", "error: not signed in"),
            SignIn::NotSignedIn
        );
        // Anything else is not known: a crash, an offline machine, a command it lacks, or silence.
        for said in [
            "",
            "error: unrecognized subcommand 'auth'",
            "unknown command: status",
            "network unreachable",
            "panic: something broke",
            "ok",
        ] {
            assert_eq!(read(said), SignIn::Unknown, "{said:?}");
        }
    }

    #[test]
    fn only_codex_has_an_install_switch_and_no_installer_may_use_sudo() {
        for kind in HARNESSES {
            let spec = spec(kind).unwrap();
            let plan = install_plan(kind);
            if cfg!(unix) {
                let plan = plan.unwrap();
                assert_eq!(plan.env.is_empty(), kind != AdapterKind::Codex, "{kind:?}");
                assert!(!spec.install.contains("sudo"));
            }
        }
        if cfg!(unix) {
            assert_eq!(
                install_plan(AdapterKind::Codex).unwrap().env,
                [("CODEX_NON_INTERACTIVE".to_owned(), "1".to_owned())]
            );
        }
    }

    #[test]
    fn a_named_program_must_be_a_full_path_to_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("claude");
        std::fs::write(&file, "x").unwrap();
        let found = locate(AdapterKind::ClaudeCode, file.to_str(), None, None).unwrap();
        assert_eq!(found, Some(file));
        for bad in ["claude", "relative/claude", "/no/such/file"] {
            assert!(
                locate(AdapterKind::ClaudeCode, Some(bad), None, None).is_err(),
                "{bad}"
            );
        }
        assert!(locate(AdapterKind::ClaudeCode, dir.path().to_str(), None, None).is_err());
        assert!(locate(AdapterKind::Http, None, None, None).is_err());
    }

    #[test]
    fn the_vendors_folders_under_home_are_searched() {
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join(".local/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join("zerohead-nothing-here");
        assert!(which::which(&program).is_err());
        // The fake program is named like the harness's own, which is on no PATH of this test. On
        // Windows a program is found by its extension, and the name found carries it.
        let name = spec(AdapterKind::Pi).unwrap().program;
        let target = bin.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_owned()
        });
        std::fs::write(&target, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        if which::which(name).is_err() {
            let found = locate(AdapterKind::Pi, None, Some(home.path()), None).unwrap();
            assert_eq!(found, Some(target));
        }
    }

    #[test]
    fn the_output_keeps_its_last_lines() {
        let mut lines = Vec::new();
        for n in 0..(OUTPUT_LINES + 30) {
            keep_tail(&mut lines, n.to_string());
        }
        assert_eq!(lines.len(), OUTPUT_LINES);
        assert_eq!(lines.last().unwrap(), &(OUTPUT_LINES + 29).to_string());
        assert_eq!(lines[0], "30");
    }

    #[test]
    fn antigravity_spec_and_sign_in_fixtures() {
        let s = spec(AdapterKind::Antigravity).expect("antigravity spec");
        assert_eq!(s.program, "agy");
        assert_eq!(s.sign_in, &["login", "--status"]);
        assert!(is_harness(AdapterKind::Antigravity));
        let signed_in = include_str!("../tests/fixtures/antigravity/models/login-signed-in.txt");
        let signed_out = include_str!("../tests/fixtures/antigravity/models/login-signed-out.txt");
        assert_eq!(read_sign_in(signed_in, ""), SignIn::SignedIn);
        assert_eq!(read_sign_in("", signed_out), SignIn::NotSignedIn);
    }
}
