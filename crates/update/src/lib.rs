//! Finding and fetching a signed zerohead release (`plan/10-auto-update.md`, milestone 2).
//!
//! A library only. It reads `latest/<platform>` from a base address, compares versions, verifies
//! the release's signed statement against the keys built into the program (`keys`), downloads
//! the archive within its limits, checks its SHA-256 against the signed one, unpacks the program
//! and checks that it runs and says `zerohead <version>`. It never replaces any program and
//! never touches an installed one: the caller names the folder it may write into.
//!
//! * [`Updater::check`] asks, and answers an [`Outcome`] (§2, §3 steps 1 and 2). Nothing is
//!   downloaded.
//! * [`Updater::download`] takes the [`Release`] a check found and leaves one file, the checked
//!   program, in the folder (§3 steps 3 and 4). On any failure it leaves nothing.
//!
//! Neither call returns an error the owner must act on: every result has the plain words of §3 and
//! §6 (`Display`), and [`Outcome::skip_version`] / [`Failure::skip_version`] say which version
//! must not be tried again until a later one appears.
//!
//! There is no environment variable, no setting and no setter for the keys or the address: a
//! release build uses `keys::BUILT_IN` and [`DEFAULT_BASE_URL`]. With the `test-support` feature
//! (tests only) `Updater::for_test` takes both.
//!
//! The calls are blocking; an async caller runs them on a blocking thread.

pub mod keys;
mod statement;

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use statement::{NotesStatement, Statement};

/// Maximum UTF-8 bytes allowed per release note entry (`plan/37` §4).
pub const MAX_NOTE_ENTRY_BYTES: usize = 16 * 1024;
/// Maximum lines allowed per release note entry (`plan/37` §2.1).
pub const MAX_NOTE_ENTRY_LINES: usize = 200;
/// Maximum releases bundled in `notes.json` (`plan/37` §2.1).
pub const MAX_NOTE_ENTRIES: usize = 10;

/// Where releases are served from (the same place `install.sh` reads).
pub const DEFAULT_BASE_URL: &str = "https://zerohead.app/download";

/// The platform this program is built for, as the bucket and the statement name it.
/// `plan/19` §4 names each: the archive is `zerohead-<version>-<platform>.tar.gz` (`.zip` on
/// Windows) and holds `zerohead-<version>-<platform>/zerohead` (`zerohead.exe` on Windows).
pub const PLATFORM: &str = if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    "linux-x86_64"
} else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
    "macos-aarch64"
} else if cfg!(all(windows, target_arch = "x86_64")) {
    "windows-x86_64"
} else {
    "unsupported"
};

/// While the archive downloads (§4). A leftover one is deleted at the next try.
pub const DOWNLOAD_FILE: &str = ".zerohead.download";
/// The checked program (§4), once it is whole. On Windows a program must end in `.exe` to run.
pub const NEW_FILE: &str = if cfg!(windows) {
    ".zerohead.new.exe"
} else {
    ".zerohead.new"
};
/// The program kept beside the one that runs (`plan/10` §4): what the update helper runs, and
/// what a rollback puts back.
pub const PREVIOUS_FILE: &str = if cfg!(windows) {
    ".zerohead.previous.exe"
} else {
    ".zerohead.previous"
};
/// The program's own file name where an install puts it (`~/.local/bin/zerohead`,
/// `%LOCALAPPDATA%\Programs\zerohead\zerohead.exe`).
pub const PROGRAM_FILE: &str = if cfg!(windows) {
    "zerohead.exe"
} else {
    "zerohead"
};

/// Limits and timeouts. The defaults are the ones in `plan/10` §2 and §3.
#[derive(Debug, Clone)]
pub struct Tuning {
    /// To connect.
    pub connect: Duration,
    /// For `latest/` or a statement, connecting to the last byte.
    pub small_total: Duration,
    /// For the archive, connecting to the last byte.
    pub archive_total: Duration,
    /// For the unpacked program to say its version.
    pub run_check: Duration,
    /// Bytes: `latest/` and a statement are a few hundred.
    pub max_small: u64,
    /// Bytes: `notes.json` (`plan/37` §4, 64 KiB).
    pub max_notes: u64,
    /// Bytes of the archive.
    pub max_archive: u64,
    /// Bytes of the unpacked program.
    pub max_program: u64,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            connect: Duration::from_secs(10),
            small_total: Duration::from_secs(30),
            archive_total: Duration::from_secs(15 * 60),
            run_check: Duration::from_secs(10),
            max_small: 4 * 1024,
            max_notes: 64 * 1024,
            max_archive: 200 * 1024 * 1024,
            max_program: 400 * 1024 * 1024,
        }
    }
}

/// One release entry in `notes.json` (`plan/37` §2.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseNoteEntry {
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub notes: String,
}

/// Why an [`Updater`] cannot be made.
#[derive(Debug, thiserror::Error)]
pub enum SetupError {
    #[error("zerohead has no updates for this kind of computer yet")]
    UnsupportedPlatform,
    #[error("the running version {0:?} is not a version number")]
    BadVersion(String),
}

/// A release found and verified: its signed statement is good and agrees with `latest/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    version: Version,
    file: String,
    sha256: String,
    notes: Vec<ReleaseNoteEntry>,
}

impl Release {
    pub fn version(&self) -> &Version {
        &self.version
    }
    /// The archive's name, `zerohead-<version>-<platform>.tar.gz`.
    pub fn file(&self) -> &str {
        &self.file
    }
    /// The archive's SHA-256 (lowercase hex), as signed.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    /// Verified release notes filtered to `running < v <= target` (`plan/37`). Empty when the
    /// release has no `notes.json` or its signature/body failed verification.
    pub fn notes(&self) -> &[ReleaseNoteEntry] {
        &self.notes
    }
}

/// The answer of [`Updater::check`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// `latest/` names the running version or an older one. The updater never moves back.
    UpToDate,
    /// A later release, signed by zerohead.
    Available(Release),
    /// A later version is named but its statement is missing, malformed, signed with an unknown
    /// key or badly, or disagrees with `latest/`. Not tried again until a later version appears.
    NotSigned { version: Version },
    /// `latest/` is not an answer the program understands. Nothing to do; asked again at the next
    /// check.
    CouldNotRead,
    /// Refused connection, timeout, a status other than 200 or a body that is too large.
    CouldNotReach { host: String },
}

impl Outcome {
    /// The version that must not be tried again until a later one appears.
    pub fn skip_version(&self) -> Option<&Version> {
        match self {
            Outcome::NotSigned { version } => Some(version),
            _ => None,
        }
    }
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Outcome::UpToDate => write!(f, "Up to date."),
            Outcome::Available(release) => write!(f, "{} is available.", release.version),
            Outcome::NotSigned { version } => not_signed(f, version),
            Outcome::CouldNotRead => write!(f, "Could not read the list of releases."),
            Outcome::CouldNotReach { host } => write!(f, "Could not reach {host}."),
        }
    }
}

/// Why [`Updater::download`] left nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The archive's checksum is not the signed one. Not tried again until a later version.
    NotSigned { version: Version },
    /// The archive is over the size limit, or has no program in it, or the program does not run
    /// or says another version. Not tried again until a later version.
    BadRelease { version: Version, why: String },
    /// Connection, timeout, a status other than 200, or a body cut short. Tried again later.
    CouldNotReach { host: String },
    /// The folder could not be written. Tried again later.
    Disk { why: String },
}

impl Failure {
    /// The version that must not be tried again until a later one appears.
    pub fn skip_version(&self) -> Option<&Version> {
        match self {
            Failure::NotSigned { version } | Failure::BadRelease { version, .. } => Some(version),
            _ => None,
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::NotSigned { version } => not_signed(f, version),
            Failure::BadRelease { version, why } => write!(
                f,
                "The download of {version} could not be used ({why}), so nothing was changed."
            ),
            Failure::CouldNotReach { host } => write!(f, "Could not reach {host}."),
            Failure::Disk { why } => write!(f, "Could not write the download ({why})."),
        }
    }
}

fn not_signed(f: &mut std::fmt::Formatter<'_>, version: &Version) -> std::fmt::Result {
    write!(
        f,
        "The download of {version} is not signed by zerohead, so nothing was changed."
    )
}

/// A downloaded release that passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub version: Version,
    /// `<folder>/.zerohead.new`, executable, and the only file left in the folder.
    pub program: PathBuf,
}

pub struct Updater {
    base: String,
    host: String,
    platform: String,
    current: Version,
    keys: Vec<[u8; 32]>,
    tuning: Tuning,
}

impl Updater {
    /// The updater of a release build: the built-in keys, the default address, this platform.
    pub fn new(current: &str) -> Result<Updater, SetupError> {
        if PLATFORM == "unsupported" {
            return Err(SetupError::UnsupportedPlatform);
        }
        Updater::build(current, DEFAULT_BASE_URL, PLATFORM, keys::BUILT_IN.to_vec())
    }

    /// Other limits and timeouts for the downloads (they weaken nothing about trust).
    pub fn with_tuning(mut self, tuning: Tuning) -> Updater {
        self.tuning = tuning;
        self
    }

    /// Only for tests: any `keys` (at most two), a loopback `base`.
    #[cfg(feature = "test-support")]
    pub fn for_test(current: &str, base: &str, keys: &[[u8; 32]]) -> Updater {
        let url = url::Url::parse(base).expect("a base address");
        let loopback = match url.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            _ => false,
        };
        assert!(loopback, "a test talks to loopback only");
        Updater::build(current, base, "linux-x86_64", keys.to_vec()).expect("a test updater")
    }

    /// Only for tests: the updater of another platform (its archive's name and kind and the
    /// program's name inside), so a Linux test downloads a Windows-shaped release.
    #[cfg(feature = "test-support")]
    pub fn on_platform(mut self, platform: &str) -> Updater {
        self.platform = platform.to_owned();
        self
    }

    fn build(
        current: &str,
        base: &str,
        platform: &str,
        keys: Vec<[u8; 32]>,
    ) -> Result<Updater, SetupError> {
        assert!(keys.len() <= keys::MOST_KEYS, "at most two keys");
        let current =
            Version::parse(current).map_err(|_| SetupError::BadVersion(current.to_owned()))?;
        let host = url::Url::parse(base)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_else(|| "the download site".to_owned());
        Ok(Updater {
            base: base.trim_end_matches('/').to_owned(),
            host,
            platform: platform.to_owned(),
            current,
            keys,
            tuning: Tuning::default(),
        })
    }

    /// Whether a later signed release exists (`plan/10` §2 and §3, steps 1 and 2). Downloads no
    /// archive and changes nothing.
    pub fn check(&self) -> Outcome {
        let Some(latest_bytes) = self.get_small(&format!("latest/{}", self.platform)) else {
            return Outcome::CouldNotReach {
                host: self.host.clone(),
            };
        };
        let Some(latest) = Latest::parse(&latest_bytes, &self.platform) else {
            return Outcome::CouldNotRead;
        };
        if latest.version <= self.current {
            return Outcome::UpToDate;
        }
        let version = latest.version.clone();
        let not_signed = || Outcome::NotSigned {
            version: version.clone(),
        };
        let path = format!("releases/{version}/{}.signed", latest.file);
        let statement = match self.get_small_status(&path) {
            Fetch::Body(bytes) => bytes,
            // A release published before signing existed has no statement.
            Fetch::Status(404) => return not_signed(),
            Fetch::Status(_) | Fetch::Failed => {
                return Outcome::CouldNotReach {
                    host: self.host.clone(),
                };
            }
        };
        let Some(statement) = Statement::parse(&statement) else {
            return not_signed();
        };
        let agrees = statement.platform == self.platform
            && statement.version == version.to_string()
            && statement.file == latest.file
            && statement.sha256 == latest.sha256
            && is_sha256(&statement.sha256);
        if !agrees || !statement.signed_by(&self.keys) {
            return not_signed();
        }
        let notes = self.fetch_notes(&version);
        Outcome::Available(Release {
            version,
            file: latest.file,
            sha256: statement.sha256,
            notes,
        })
    }

    /// Fetches and verifies `releases/<target>/notes.json.signed` + `notes.json`, returning
    /// entries in `self.current < entry.version <= target` (reverse chronological, capped).
    /// Returns an empty list on any 404, network error, signature failure, or malformed payload so
    /// release notes never block an update (`plan/37` §4).
    fn fetch_notes(&self, target: &Version) -> Vec<ReleaseNoteEntry> {
        let stmt_path = format!("releases/{target}/notes.json.signed");
        let Fetch::Body(stmt_bytes) = self.get_small_status(&stmt_path) else {
            return Vec::new();
        };
        let Some(stmt) = NotesStatement::parse(&stmt_bytes) else {
            return Vec::new();
        };
        if stmt.version != target.to_string()
            || stmt.file != "notes.json"
            || !is_sha256(&stmt.sha256)
            || !stmt.signed_by(&self.keys)
        {
            return Vec::new();
        }
        let notes_path = format!("releases/{target}/notes.json");
        let Fetch::Body(notes_bytes) = self.get_capped_status(&notes_path, self.tuning.max_notes)
        else {
            return Vec::new();
        };
        if hex(&Sha256::digest(&notes_bytes)) != stmt.sha256 {
            return Vec::new();
        }
        let Ok(raw_entries) = serde_json::from_slice::<Vec<ReleaseNoteEntry>>(&notes_bytes) else {
            return Vec::new();
        };
        filter_notes(&self.current, target, raw_entries)
    }

    /// Downloads `release` into `dir` and leaves `dir/.zerohead.new`, a program whose archive
    /// matched the signed checksum and that ran and said `zerohead <version>`. `dir` must exist.
    /// Anything it downloaded is deleted on every failure; a download a crash left is deleted
    /// first. Only `.zerohead.download` and `.zerohead.new` in `dir` are touched.
    pub fn download(&self, release: &Release, dir: &Path) -> Result<Fetched, Failure> {
        let archive_path = dir.join(DOWNLOAD_FILE);
        let program_path = dir.join(NEW_FILE);
        let mut cleanup = Cleanup(vec![archive_path.clone(), program_path.clone()]);
        cleanup.run();

        let skip = |why: &str| Failure::BadRelease {
            version: release.version.clone(),
            why: why.to_owned(),
        };
        let disk = |error: io::Error| Failure::Disk {
            why: error.to_string(),
        };

        let url = format!(
            "{}/releases/{}/{}",
            self.base, release.version, release.file
        );
        let response = self
            .agent(self.tuning.archive_total)
            .get(&url)
            .call()
            .map_err(|_| self.unreachable())?;
        if response.status().as_u16() != 200 {
            return Err(self.unreachable());
        }
        let max = self.tuning.max_archive;
        let mut response = response;
        let too_large = || skip("the archive is over the size limit");
        if response.body().content_length().is_some_and(|n| n > max) {
            return Err(too_large());
        }
        let mut reader = response.body_mut().as_reader().take(max + 1);
        let mut file = File::create(&archive_path).map_err(disk)?;
        let mut hash = Sha256::new();
        let mut size = 0u64;
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            // A body cut short or a timeout is the network's: tried again later.
            let n = reader.read(&mut chunk).map_err(|_| self.unreachable())?;
            if n == 0 {
                break;
            }
            size += n as u64;
            if size > max {
                return Err(too_large());
            }
            hash.update(&chunk[..n]);
            file.write_all(&chunk[..n]).map_err(disk)?;
        }
        file.sync_all().map_err(disk)?;
        drop(file);
        if hex(&hash.finalize()) != release.sha256 {
            return Err(Failure::NotSigned {
                version: release.version.clone(),
            });
        }

        let inside = inside_name(&release.version.to_string(), &self.platform);
        match unpack(
            &archive_path,
            Kind::of(&release.file),
            &inside,
            &program_path,
            self.tuning.max_program,
        ) {
            Ok(true) => {}
            Ok(false) => return Err(skip("the archive has no program in it")),
            Err(Unpack::Bad) => return Err(skip("the archive could not be unpacked")),
            Err(Unpack::Disk(error)) => return Err(disk(error)),
        }
        let _ = fs::remove_file(&archive_path);
        match self.program_says(&program_path) {
            Some(said) if said == format!("zerohead {}", release.version) => {}
            Some(_) => return Err(skip("the program says another version")),
            None => return Err(skip("the program does not run")),
        }
        cleanup.0.pop(); // keep `.zerohead.new`
        Ok(Fetched {
            version: release.version.clone(),
            program: program_path,
        })
    }

    fn unreachable(&self) -> Failure {
        Failure::CouldNotReach {
            host: self.host.clone(),
        }
    }

    fn agent(&self, total: Duration) -> ureq::Agent {
        ureq::Agent::config_builder()
            .timeout_connect(Some(self.tuning.connect))
            .timeout_global(Some(total))
            .user_agent("zerohead")
            .max_redirects(0)
            // No proxy from `HTTPS_PROXY` and the like: nothing in the environment changes where
            // the updater's requests go.
            .proxy(None)
            .http_status_as_error(false)
            .build()
            .new_agent()
    }

    fn get_small(&self, path: &str) -> Option<Vec<u8>> {
        match self.get_small_status(path) {
            Fetch::Body(bytes) => Some(bytes),
            _ => None,
        }
    }

    fn get_small_status(&self, path: &str) -> Fetch {
        self.get_capped_status(path, self.tuning.max_small)
    }

    fn get_capped_status(&self, path: &str, limit: u64) -> Fetch {
        let url = format!("{}/{path}", self.base);
        let Ok(mut response) = self.agent(self.tuning.small_total).get(&url).call() else {
            return Fetch::Failed;
        };
        let status = response.status().as_u16();
        if status != 200 {
            return Fetch::Status(status);
        }
        if response.body().content_length().is_some_and(|n| n > limit) {
            return Fetch::Failed;
        }
        match response.body_mut().with_config().limit(limit).read_to_vec() {
            Ok(bytes) => Fetch::Body(bytes),
            Err(_) => Fetch::Failed,
        }
    }

    /// What `<program> --version` printed, trimmed; `None` when it did not run, failed, or ran
    /// out of time (then it is killed).
    fn program_says(&self, program: &Path) -> Option<String> {
        let mut child = spawn_retrying(program)?;
        let mut stdout = child.stdout.take()?;
        let (sent, said) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = (&mut stdout).take(4096).read_to_end(&mut out);
            let _ = sent.send(out);
        });
        let deadline = Instant::now() + self.tuning.run_check;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        if !status?.success() {
            return None;
        }
        // A grandchild that keeps stdout open must not hold the check past its time limit.
        let left = deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(200);
        let said = said.recv_timeout(left).ok()?;
        Some(String::from_utf8_lossy(&said).trim().to_owned())
    }
}

enum Fetch {
    Body(Vec<u8>),
    Status(u16),
    Failed,
}

fn parse_strict_version(text: &str) -> Option<Version> {
    let parsed = Version::parse(text).ok()?;
    if parsed.to_string() != text || !parsed.pre.is_empty() || !parsed.build.is_empty() {
        return None;
    }
    Some(parsed)
}

fn filter_notes(
    current: &Version,
    target: &Version,
    raw: Vec<ReleaseNoteEntry>,
) -> Vec<ReleaseNoteEntry> {
    let mut kept: Vec<(Version, ReleaseNoteEntry)> = Vec::new();
    for mut entry in raw {
        let Some(ver) = parse_strict_version(&entry.version) else {
            continue;
        };
        if ver <= *current || ver > *target {
            continue;
        }
        if kept.iter().any(|(existing, _)| existing == &ver) {
            continue;
        }
        entry.notes = cap_note_text(&entry.notes);
        if entry.notes.is_empty() {
            continue;
        }
        entry.date = entry
            .date
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty());
        kept.push((ver, entry));
    }
    kept.sort_by(|a, b| b.0.cmp(&a.0));
    kept.truncate(MAX_NOTE_ENTRIES);
    kept.into_iter().map(|(_, entry)| entry).collect()
}

fn cap_note_text(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut lines: Vec<&str> = trimmed.lines().collect();
    let mut truncated = false;
    if lines.len() > MAX_NOTE_ENTRY_LINES {
        lines.truncate(MAX_NOTE_ENTRY_LINES - 1);
        truncated = true;
    }
    let join = |ls: &[&str], add_ellipsis: bool| -> String {
        if !add_ellipsis {
            return ls.join("\n");
        }
        let mut out = ls.join("\n");
        if ls.last().copied() != Some("…") {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push('…');
        }
        out
    };
    let mut out = join(&lines, truncated);
    while out.len() > MAX_NOTE_ENTRY_BYTES {
        if lines.len() > 1 {
            lines.pop();
            out = join(&lines, true);
        } else {
            // Single long line exceeding 16 KiB: slice cleanly on a char boundary.
            let budget = MAX_NOTE_ENTRY_BYTES.saturating_sub(4);
            let mut end = budget.min(out.len());
            while !out.is_char_boundary(end) {
                end -= 1;
            }
            out = format!("{}\n…", &out[..end]).trim().to_owned();
            break;
        }
    }
    out
}

/// `latest/<platform>`: `version=`, `file=`, `sha256=` lines, and nothing the program does not
/// know. Only a pointer: nothing is trusted until the statement agrees with it.
struct Latest {
    version: Version,
    file: String,
    sha256: String,
}

impl Latest {
    fn parse(bytes: &[u8], platform: &str) -> Option<Latest> {
        let text = std::str::from_utf8(bytes).ok()?;
        let (mut version, mut file, mut sha256) = (None, None, None);
        for line in text.lines().filter(|line| !line.is_empty()) {
            let (name, value) = line.split_once('=')?;
            let slot = match name {
                "version" => &mut version,
                "file" => &mut file,
                "sha256" => &mut sha256,
                _ => return None,
            };
            if slot.replace(value.to_owned()).is_some() {
                return None;
            }
        }
        let (version, file, sha256) = (version?, file?, sha256?);
        // Three numbers, as `scripts/release-plan.sh` allows nothing else.
        let parsed = Version::parse(&version).ok()?;
        if parsed.to_string() != version || !parsed.pre.is_empty() || !parsed.build.is_empty() {
            return None;
        }
        if file != archive_name(&version, platform) || !is_sha256(&sha256) {
            return None;
        }
        Some(Latest {
            version: parsed,
            file,
            sha256,
        })
    }
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

/// Deletes its files when it runs or is dropped.
struct Cleanup(Vec<PathBuf>);

impl Cleanup {
    fn run(&self) {
        for path in &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.run();
    }
}

enum Unpack {
    /// Not a gzip tar, or an entry the `tar` crate cannot read.
    Bad,
    Disk(io::Error),
}

/// How a release's archive is packed, from its signed file name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    TarGz,
    Zip,
}

impl Kind {
    fn of(file: &str) -> Kind {
        if file.ends_with(".zip") {
            Kind::Zip
        } else {
            Kind::TarGz
        }
    }
}

/// Copies the one regular file called `inside` out of the archive into `to` (executable on
/// Unix). Nothing else is unpacked. `Ok(false)` when the archive has no such file: an entry is
/// the program only when its name is exactly `inside` (so no `..`, no absolute path, no `\`)
/// and it is a plain file, not a folder or a link.
fn unpack(archive: &Path, kind: Kind, inside: &str, to: &Path, max: u64) -> Result<bool, Unpack> {
    let file = File::open(archive).map_err(Unpack::Disk)?;
    match kind {
        Kind::TarGz => {
            let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
            for entry in tar.entries().map_err(|_| Unpack::Bad)? {
                let entry = entry.map_err(|_| Unpack::Bad)?;
                if !entry.header().entry_type().is_file() {
                    continue;
                }
                if entry.path().map_err(|_| Unpack::Bad)?.as_ref() != Path::new(inside) {
                    continue;
                }
                return copy_out(entry, to, max).map(|()| true);
            }
            Ok(false)
        }
        Kind::Zip => {
            let mut zip = zip::ZipArchive::new(file).map_err(|_| Unpack::Bad)?;
            for index in 0..zip.len() {
                let entry = zip.by_index(index).map_err(|_| Unpack::Bad)?;
                // The raw name, compared byte for byte: the crate's own path cleaning is not
                // what decides which file is the program.
                if entry.name_raw() != inside.as_bytes() || !entry.is_file() || entry.is_symlink() {
                    continue;
                }
                if entry.size() > max {
                    return Err(Unpack::Bad);
                }
                return copy_out(entry, to, max).map(|()| true);
            }
            Ok(false)
        }
    }
}

/// Writes one entry's bytes to `to`, at most `max` of them. On any failure nothing is left at
/// `to`.
fn copy_out(mut entry: impl Read, to: &Path, max: u64) -> Result<(), Unpack> {
    let mut out = File::create(to).map_err(Unpack::Disk)?;
    // A read error comes from the signed content (`Bad`); a write error is the disk's
    // (`Disk`, tried again), so a full disk never skips a good release.
    let mut chunk = vec![0u8; 64 * 1024];
    let mut copied = 0u64;
    let written = loop {
        let n = match entry.read(&mut chunk) {
            Ok(0) => break out.sync_all().map_err(Unpack::Disk),
            Ok(n) => n,
            Err(_) => break Err(Unpack::Bad),
        };
        copied += n as u64;
        if copied > max {
            break Err(Unpack::Bad);
        }
        if let Err(error) = out.write_all(&chunk[..n]) {
            break Err(Unpack::Disk(error));
        }
    };
    drop(out);
    if let Err(error) = written {
        let _ = fs::remove_file(to);
        return Err(error);
    }
    make_executable(to).map_err(Unpack::Disk)
}

#[cfg(unix)]
fn make_executable(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Starts `<program> --version`. A program written a moment ago can be "text file busy" while
/// another thread's fork still holds the file open for writing; that passes in milliseconds.
fn spawn_retrying(program: &Path) -> Option<std::process::Child> {
    for _ in 0..50 {
        match Command::new(program)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => return Some(child),
            Err(error) if error.raw_os_error() == Some(26) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
    None
}

/// The archive's name on a platform: a `.zip` for Windows, a `.tar.gz` elsewhere (`plan/19` §4).
pub fn archive_name(version: &str, platform: &str) -> String {
    let suffix = if platform.starts_with("windows-") {
        "zip"
    } else {
        "tar.gz"
    };
    format!("zerohead-{version}-{platform}.{suffix}")
}

/// The program's path inside the archive: `zerohead.exe` for Windows, `zerohead` elsewhere.
pub fn inside_name(version: &str, platform: &str) -> String {
    let program = if platform.starts_with("windows-") {
        "zerohead.exe"
    } else {
        "zerohead"
    };
    format!("zerohead-{version}-{platform}/{program}")
}

#[cfg(test)]
mod zip_tests {
    use super::*;
    use std::io::Cursor;

    const INSIDE: &str = "zerohead-0.2.0-windows-x86_64/zerohead.exe";

    enum Entry<'a> {
        File(&'a str, &'a [u8]),
        Dir(&'a str),
        Link(&'a str, &'a str),
    }

    fn zip_of(path: &Path, entries: &[Entry]) {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for entry in entries {
            match entry {
                Entry::File(name, body) => {
                    zip.start_file(*name, options).unwrap();
                    zip.write_all(body).unwrap();
                }
                Entry::Dir(name) => zip.add_directory(*name, options).unwrap(),
                Entry::Link(name, target) => zip.add_symlink(*name, *target, options).unwrap(),
            }
        }
        fs::write(path, zip.finish().unwrap().into_inner()).unwrap();
    }

    fn unpacked(entries: &[Entry], max: u64) -> (Result<bool, Unpack>, Option<Vec<u8>>) {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        zip_of(&archive, entries);
        let to = dir.path().join("out");
        let result = unpack(&archive, Kind::Zip, INSIDE, &to, max);
        (result, fs::read(&to).ok())
    }

    #[test]
    fn the_names_follow_the_platform() {
        assert_eq!(
            archive_name("0.2.0", "windows-x86_64"),
            "zerohead-0.2.0-windows-x86_64.zip"
        );
        assert_eq!(
            archive_name("0.2.0", "macos-aarch64"),
            "zerohead-0.2.0-macos-aarch64.tar.gz"
        );
        assert_eq!(
            archive_name("0.2.0", "linux-x86_64"),
            "zerohead-0.2.0-linux-x86_64.tar.gz"
        );
        assert_eq!(inside_name("0.2.0", "windows-x86_64"), INSIDE);
        assert_eq!(
            inside_name("0.2.0", "macos-aarch64"),
            "zerohead-0.2.0-macos-aarch64/zerohead"
        );
    }

    #[test]
    fn only_the_one_program_comes_out_of_a_zip() {
        let (result, out) = unpacked(
            &[
                Entry::Dir("zerohead-0.2.0-windows-x86_64/"),
                Entry::File("zerohead-0.2.0-windows-x86_64/LICENSE", b"MIT"),
                Entry::File(INSIDE, b"the program"),
            ],
            1 << 20,
        );
        assert!(matches!(result, Ok(true)));
        assert_eq!(out.as_deref(), Some(&b"the program"[..]));
    }

    #[test]
    fn a_zip_without_the_program_at_its_exact_path_gives_nothing() {
        for name in [
            "zerohead-0.2.0-windows-x86_64/zerohead",
            "zerohead-0.2.0-windows-x86_64/../zerohead-0.2.0-windows-x86_64/zerohead.exe",
            "/zerohead-0.2.0-windows-x86_64/zerohead.exe",
            "zerohead-0.2.0-windows-x86_64\\zerohead.exe",
            "zerohead-0.2.1-windows-x86_64/zerohead.exe",
            "C:/zerohead-0.2.0-windows-x86_64/zerohead.exe",
        ] {
            let (result, out) = unpacked(&[Entry::File(name, b"x")], 1 << 20);
            assert!(matches!(result, Ok(false)), "{name}");
            assert!(out.is_none(), "{name}");
        }
    }

    #[test]
    fn a_link_or_a_folder_at_the_programs_path_is_not_the_program() {
        let (result, out) = unpacked(&[Entry::Link(INSIDE, "C:/Windows/notepad.exe")], 1 << 20);
        assert!(matches!(result, Ok(false)));
        assert!(out.is_none());
        let (result, out) = unpacked(&[Entry::Dir(&format!("{INSIDE}/"))], 1 << 20);
        assert!(matches!(result, Ok(false)));
        assert!(out.is_none());
    }

    #[test]
    fn a_program_over_the_limit_is_refused() {
        let (result, _) = unpacked(&[Entry::File(INSIDE, &[7u8; 4096])], 1024);
        assert!(matches!(result, Err(Unpack::Bad)));
    }

    /// A zip whose headers say the program is small, while its data unpacks to more than the
    /// limit, is stopped by the count of bytes written, and nothing of it is left.
    #[test]
    fn a_program_whose_header_says_less_than_it_holds_is_stopped_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        zip_of(&archive, &[Entry::File(INSIDE, &[7u8; 4096])]);
        let mut bytes = fs::read(&archive).unwrap();
        // The uncompressed size: offset 22 of the local header, 24 of the central one.
        for (signature, at) in [(b"PK\x03\x04", 22), (b"PK\x01\x02", 24)] {
            let start = bytes
                .windows(4)
                .position(|window| window == signature)
                .unwrap();
            bytes[start + at..start + at + 4].copy_from_slice(&16u32.to_le_bytes());
        }
        fs::write(&archive, &bytes).unwrap();
        let to = dir.path().join("out");
        let result = unpack(&archive, Kind::Zip, INSIDE, &to, 1024);
        assert!(matches!(result, Err(Unpack::Bad)), "{:?}", result.ok());
        assert!(!to.exists(), "a partial program is removed");
    }

    #[test]
    fn a_file_that_is_not_a_zip_is_bad() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        fs::write(&archive, b"not a zip at all").unwrap();
        let result = unpack(
            &archive,
            Kind::Zip,
            INSIDE,
            &dir.path().join("out"),
            1 << 20,
        );
        assert!(matches!(result, Err(Unpack::Bad)));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A good archive holding `inside`, written to `path`.
    fn archive(path: &Path, inside: &str) {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
            File::create(path).unwrap(),
            flate2::Compression::fast(),
        ));
        let body = vec![7u8; 128 * 1024];
        let mut header = tar::Header::new_gnu();
        header.set_size(body.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, inside, body.as_slice())
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn a_disk_that_cannot_be_written_is_the_disks_fault_not_the_releases() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.tar.gz");
        archive(&path, "zerohead-0.2.0-linux-x86_64/zerohead");
        // `/dev/full` takes the open and refuses every write with "no space left".
        let result = unpack(
            &path,
            Kind::TarGz,
            "zerohead-0.2.0-linux-x86_64/zerohead",
            Path::new("/dev/full"),
            1 << 20,
        );
        assert!(
            matches!(result, Err(Unpack::Disk(_))),
            "a full disk is Disk"
        );
    }

    #[test]
    fn cap_note_text_slices_single_oversized_line_instead_of_discarding_it() {
        let single = "a".repeat(MAX_NOTE_ENTRY_BYTES + 100);
        let capped = cap_note_text(&single);
        assert!(capped.len() <= MAX_NOTE_ENTRY_BYTES);
        assert!(capped.starts_with("aaaa"));
        assert!(capped.ends_with("\n…"));
    }
}
