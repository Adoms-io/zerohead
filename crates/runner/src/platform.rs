//! The OS differences: starting a process as the root of its own tree and killing that tree
//! (process groups on macOS and Linux, a Job Object on Windows, both through `process-wrap`),
//! the signals that ask zerohead itself to stop, and the per-user service ([`service`]).
//!
//! [`process_start_time`] and [`kill_process_tree`] identify a process by id and start time.
//! The engine records [`ProcessStartedAt`] when a run starts and, after a crash, kills that
//! process only if the same one is still there. The start time is not on `RunEvent`, because
//! that type lives in `zerohead-core`.

pub mod private;
pub mod program;
pub mod service;

use std::collections::{HashMap, HashSet};
use std::io;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::process::Command;

use crate::RunnerError;

pub(crate) type Child = Box<dyn ChildWrapper>;

/// When a process started. Values from different operating systems are not comparable.
///
/// On Linux this is the `starttime` field of `/proc/<pid>/stat`, in clock ticks since boot.
/// Elsewhere it is seconds since the unix epoch.
///
/// A server stores [`Self::to_persist`] when it sees a run start, and passes
/// [`Self::from_persist`] back to [`kill_process_tree`] after a crash. `0` and any text that
/// is not a positive decimal integer, including `unknown`, are not a usable start time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessStartedAt(u128);

impl ProcessStartedAt {
    /// Decimal text for storage. A start time does not fit in a 64-bit integer, so this is
    /// text rather than an integer column.
    pub fn to_persist(self) -> String {
        self.0.to_string()
    }

    /// The inverse of [`Self::to_persist`].
    ///
    /// `None` for anything that is not a positive decimal integer. `0` is `None`: a start
    /// time of 0 means the time was not known, and it must never be used to kill.
    pub fn from_persist(value: &str) -> Option<Self> {
        let value: u128 = value.parse().ok()?;
        (value != 0).then_some(Self(value))
    }
}

/// The name this computer gives itself on zerohead Connect when it links: `ZEROHEAD_COMPUTER_NAME`
/// when set, else the system's host name (a Mac's `.local` left off), else "zerohead computer".
/// The service never sets `HOSTNAME`, so the system is asked, not the environment.
pub fn computer_name() -> String {
    let set = std::env::var("ZEROHEAD_COMPUTER_NAME").ok();
    let host = sysinfo::System::host_name().ok();
    pick_computer_name(set.as_deref(), host.as_deref())
}

fn pick_computer_name(set: Option<&str>, host: Option<&str>) -> String {
    let host = host.map(|name| name.trim().trim_end_matches(".local"));
    let name = [set.map(str::trim), host]
        .into_iter()
        .flatten()
        .find(|name| !name.is_empty())
        .unwrap_or("zerohead computer");
    name.chars().take(100).collect()
}

/// This process's user id: on Linux who owns `/proc/self`, on macOS what `id -u` says (macOS has
/// no `/proc`). launchd's `gui/<uid>` domain and the updater's ownership check need it.
#[cfg(unix)]
pub fn current_uid() -> io::Result<u32> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt as _;
        Ok(std::fs::metadata("/proc/self")?.uid())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let output = std::process::Command::new("id").arg("-u").output()?;
        String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .map_err(|_| io::Error::other("could not tell which user this is (id -u)"))
    }
}

/// A path as every program reads it. On Windows `std::fs::canonicalize` gives the verbatim form
/// (`\\?\C:\...`), which a scheduled task's command, a log line or a command printed for the
/// owner should not carry; a drive path is given back in its plain form (`C:\...`). A network
/// path (`\\?\UNC\...`) and every path elsewhere are left as they are.
pub fn plain_path(path: std::path::PathBuf) -> std::path::PathBuf {
    if cfg!(windows)
        && let Some(plain) = path.to_str().and_then(strip_verbatim)
    {
        return plain.into();
    }
    path
}

/// `std::fs::canonicalize`, in the plain form of [`plain_path`].
pub fn canonicalize(path: impl AsRef<std::path::Path>) -> io::Result<std::path::PathBuf> {
    std::fs::canonicalize(path).map(plain_path)
}

/// The plain form of a verbatim drive path: `\\?\C:\x` is `C:\x`. `None` for anything else: a
/// verbatim network path (`\\?\UNC\...`), and `\\?\C:` alone, whose plain form would mean
/// another folder. Plain text, so it is tested on every system.
pub fn strip_verbatim(text: &str) -> Option<&str> {
    let rest = text.strip_prefix(r"\\?\")?;
    let bytes = rest.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if !drive {
        return None;
    }
    (bytes.get(2) == Some(&b'\\')).then_some(rest)
}

/// The start time of a running process.
///
/// `NotFound` means no process has that id.
pub fn process_start_time(pid: u32) -> io::Result<ProcessStartedAt> {
    #[cfg(target_os = "linux")]
    {
        let (started, _) = linux_identity(pid)?;
        known_start(started)
    }
    #[cfg(not(target_os = "linux"))]
    {
        sysinfo_start(pid)
    }
}

/// Kills `pid` and every process it started, but only when that pid is still the process that
/// started at `started_at`. A recycled id is left alone.
///
/// Returns whether that process was killed. A process that is already gone is `Ok(false)`,
/// and that is not an error: the rest of the tree is still killed. A start time of 0 never
/// matches, so nothing is killed on a guess. One real failure does not skip the remaining
/// processes; the first such error is returned after the rest have been signalled.
///
/// The start time is read again immediately before the signal. A process that exits and whose
/// id is reused in that gap, with the same start time, can still be killed. On Linux the start
/// time is in clock ticks, so that gap is one tick. On macOS and Windows it is one second.
pub fn kill_process_tree(pid: u32, started_at: ProcessStartedAt) -> io::Result<bool> {
    if started_at.0 == 0 {
        return Ok(false);
    }
    let nodes = snapshot()?;
    let Some(root) = nodes.iter().find(|node| node.pid == pid) else {
        return Ok(false);
    };
    if root.started == 0 || root.started != started_at.0 {
        return Ok(false);
    }
    let mut first_error = None;
    for child in descendants(pid, &nodes) {
        if let Err(error) = signal_if_same(child.pid, child.started)
            && first_error.is_none()
        {
            first_error = Some(error);
        }
    }
    let killed = match signal_if_same(pid, started_at.0) {
        Ok(killed) => killed,
        Err(error) => {
            if first_error.is_none() {
                first_error = Some(error);
            }
            false
        }
    };
    match first_error {
        Some(error) => Err(error),
        None => Ok(killed),
    }
}

/// Resolves `program` the way a shell would (`PATH`, and `PATHEXT` on Windows) and prepares a
/// command that does not flash a console window.
///
/// `claude` and `codex` are usually `.cmd` shims on Windows. `Command::new("claude")` does not
/// search `PATHEXT`, so the path comes from `which`. The shim is then started by path. Rust
/// escapes batch arguments and rejects any it cannot escape, which is what stops argument
/// injection: the arguments are never joined into one `cmd /c` string.
/// Like [`command`], but skips local PATH resolution when running inside a remote/container
/// environment (`DockerDriver` / `SshDriver`), since the executable lives in the sandbox.
pub(crate) fn command_with_env(
    program: &str,
    hint: &str,
    env: Option<&crate::env::RunEnvironment>,
) -> Result<Command, RunnerError> {
    if env.is_some() {
        return Ok(Command::new(program));
    }
    command(program, hint)
}

pub(crate) fn command(program: &str, hint: &str) -> Result<Command, RunnerError> {
    let path = which::which(program).map_err(|_| RunnerError::MissingCommand {
        command: program.to_owned(),
        hint: hint.to_owned(),
    })?;
    let mut command = Command::new(path);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: when the server has no console, a child console app would otherwise
        // allocate one for every run.
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    // Applied before the owner's `env`, so the owner can still replace it on purpose.
    let listed = |name| std::env::var(name).unwrap_or_default();
    let no_proxy = no_proxy_with_loopback(&[&listed("NO_PROXY"), &listed("no_proxy")]);
    command
        .env("NO_PROXY", &no_proxy)
        .env("no_proxy", &no_proxy);
    Ok(command)
}

/// What the server's own `NO_PROXY` and `no_proxy` list, plus the loopback names, once each.
/// A command-line agent calls zerohead's `/mcp` on loopback with the run's token. If it honours
/// `HTTP_PROXY` and loopback is not exempt, that request, token included, goes to the proxy.
fn no_proxy_with_loopback(existing: &[&str]) -> String {
    let mut entries: Vec<&str> = Vec::new();
    for entry in existing
        .iter()
        .flat_map(|list| list.split(','))
        .map(str::trim)
        .chain(["127.0.0.1", "localhost", "::1"])
    {
        if !entry.is_empty() && !entries.iter().any(|seen| seen.eq_ignore_ascii_case(entry)) {
            entries.push(entry);
        }
    }
    entries.join(",")
}

/// Starts the command so that it and everything it starts can be killed together.
pub(crate) fn spawn(command: Command) -> io::Result<Child> {
    let mut command = CommandWrap::from(command);
    command.wrap(KillOnDrop);
    #[cfg(unix)]
    command.wrap(process_wrap::tokio::ProcessGroup::leader());
    #[cfg(windows)]
    command.wrap(process_wrap::tokio::JobObject);
    command.spawn()
}

/// Kills the process and everything it started. Fine to call after the process has exited: it
/// then removes whatever the process left running.
pub(crate) fn kill_tree(child: &mut Child) {
    // An error here means there was nothing left to kill.
    let _ = child.start_kill();
}

/// Waits for the process itself, not for the processes it started.
pub(crate) async fn wait(child: &mut Child) -> io::Result<ExitStatus> {
    child.inner_mut().wait().await
}

/// Completes when zerohead is asked to stop: Ctrl-C on every OS, and also SIGTERM on macOS and
/// Linux, which is what service managers send.
pub async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            },
            Err(_) => drop(tokio::signal::ctrl_c().await),
        }
    }
    #[cfg(not(unix))]
    drop(tokio::signal::ctrl_c().await);
}

#[derive(Clone, Copy)]
struct Proc {
    pid: u32,
    started: u128,
    parent: u32,
}

fn snapshot() -> io::Result<Vec<Proc>> {
    #[cfg(target_os = "linux")]
    {
        linux_snapshot()
    }
    #[cfg(not(target_os = "linux"))]
    {
        sysinfo_snapshot()
    }
}

fn descendants(root: u32, nodes: &[Proc]) -> Vec<Proc> {
    let mut by_parent: HashMap<u32, Vec<Proc>> = HashMap::new();
    for node in nodes {
        if node.pid != root {
            by_parent.entry(node.parent).or_default().push(*node);
        }
    }
    let mut out = Vec::new();
    let mut stack = vec![(root, 0usize)];
    let mut seen = HashSet::from([root]);
    while let Some((pid, depth)) = stack.pop() {
        let Some(children) = by_parent.get(&pid) else {
            continue;
        };
        for child in children {
            if seen.insert(child.pid) {
                out.push((depth + 1, *child));
                stack.push((child.pid, depth + 1));
            }
        }
    }
    out.sort_by_key(|node| std::cmp::Reverse(node.0));
    out.into_iter().map(|(_, node)| node).collect()
}

fn same_process(pid: u32, started: u128) -> io::Result<bool> {
    if started == 0 {
        return Ok(false);
    }
    match process_start_time(pid) {
        Ok(actual) => Ok(actual.0 == started),
        // Gone, or a start time we cannot trust. Either way it is not this process.
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.kind() == io::ErrorKind::InvalidData =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn signal_if_same(pid: u32, started: u128) -> io::Result<bool> {
    if !same_process(pid, started)? {
        return Ok(false);
    }
    send_kill(pid, started)
}

fn send_kill(pid: u32, started: u128) -> io::Result<bool> {
    let mut system = System::new().map_err(io::Error::other)?;
    let id = Pid::from_u32(pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing().without_tasks(),
    );
    let Some(process) = system.process(id) else {
        return Ok(false);
    };
    before_signal(pid);
    if signal(process, pid) {
        return Ok(true);
    }
    // The signal is false both when the process disappears between the refresh and the signal
    // and when the signal is refused. A process that is gone, or a different one in its
    // place, is not an error and must not stop the rest of the tree.
    if !same_process(pid, started)? {
        return Ok(false);
    }
    // Refused, and still there. On Windows the signal is a separate program (`taskkill`), and
    // it can report failure for a process that is gone a moment later. So ask once more, and
    // give a process that is on its way out a moment to go, before calling the kill a failure.
    if signal(process, pid) {
        return Ok(true);
    }
    let deadline = Instant::now() + REFUSED_KILL_GRACE;
    while Instant::now() < deadline {
        if !same_process(pid, started)? {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("could not kill process {pid}"),
    ))
}

/// How long a process that refused the signal twice may take to go before that is an error.
const REFUSED_KILL_GRACE: Duration = Duration::from_secs(1);

#[cfg(test)]
thread_local! {
    static REFUSE: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Sends the kill and says whether it was taken. Test hook: each time `pid` is listed in
/// `REFUSE`, one signal is refused without being sent, which stands in for a kill that fails.
/// Production builds only send the signal.
fn signal(process: &sysinfo::Process, pid: u32) -> bool {
    #[cfg(test)]
    {
        let refuse = REFUSE.with(|cell| {
            let mut pids = cell.borrow_mut();
            match pids.iter().position(|listed| *listed == pid) {
                Some(index) => {
                    pids.remove(index);
                    true
                }
                None => false,
            }
        });
        if refuse {
            return false;
        }
    }
    #[cfg(not(test))]
    {
        let _ = pid;
    }
    process.kill()
}

/// A start time of 0 is what the OS reports when it does not know. It never identifies a process.
fn known_start(raw: u128) -> io::Result<ProcessStartedAt> {
    if raw == 0 {
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "process start time is unknown",
        ))
    } else {
        Ok(ProcessStartedAt(raw))
    }
}

#[cfg(test)]
thread_local! {
    static PREKILL: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Test hook: the first time `pid` is about to be signalled, exit it first so `kill` races a
/// process that has already been reaped. Production builds do nothing.
fn before_signal(pid: u32) {
    #[cfg(test)]
    {
        let reap = PREKILL.with(|cell| {
            let mut pids = cell.borrow_mut();
            if pids.contains(&pid) {
                pids.clear();
                true
            } else {
                false
            }
        });
        if reap {
            force_exit(pid);
        }
    }
    #[cfg(not(test))]
    {
        let _ = pid;
    }
}

#[cfg(test)]
fn force_exit(pid: u32) {
    let mut command = if cfg!(windows) {
        let mut command = std::process::Command::new("taskkill");
        command.args(["/F", "/PID", &pid.to_string()]);
        command
    } else {
        let mut command = std::process::Command::new("kill");
        command.args(["-9", &pid.to_string()]);
        command
    };
    command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = command.status();
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match process_start_time(pid) {
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    || error.kind() == io::ErrorKind::InvalidData =>
            {
                return;
            }
            _ => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    panic!("process {pid} was still visible after it was killed");
}

#[cfg(target_os = "linux")]
fn linux_identity(pid: u32) -> io::Result<(u128, u32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    parse_stat(&stat)
}

#[cfg(target_os = "linux")]
fn linux_snapshot() -> io::Result<Vec<Proc>> {
    let mut nodes = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if let Ok((started, parent)) = linux_identity(pid) {
            nodes.push(Proc {
                pid,
                started,
                parent,
            });
        }
    }
    Ok(nodes)
}

/// `pid (comm) state ppid ... starttime`. `comm` can itself contain spaces and parentheses, so
/// the split is the last `)`. `starttime` is field 22, which is index 19 of what follows.
// Only Linux reads `/proc`; the test of the parsing itself runs everywhere.
#[cfg(any(target_os = "linux", test))]
fn parse_stat(stat: &str) -> io::Result<(u128, u32)> {
    let rest = stat
        .rsplit_once(')')
        .map(|(_, rest)| rest)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "process stat has no comm"))?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let ppid = fields
        .get(1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "process stat has no parent"))?;
    let started = fields.get(19).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, "process stat has no start time")
    })?;
    let ppid = ppid.parse::<u32>().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "process stat parent is not a number",
        )
    })?;
    let started = started.parse::<u128>().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "process stat start time is not a number",
        )
    })?;
    Ok((started, ppid))
}

#[cfg(not(target_os = "linux"))]
fn sysinfo_start(pid: u32) -> io::Result<ProcessStartedAt> {
    let node = sysinfo_one(pid)?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("process {pid} is not running"),
        )
    })?;
    known_start(node.started)
}

#[cfg(not(target_os = "linux"))]
fn sysinfo_snapshot() -> io::Result<Vec<Proc>> {
    let mut system = System::new().map_err(io::Error::other)?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().without_tasks(),
    );
    let mut nodes = Vec::new();
    for process in system.processes().values() {
        nodes.push(Proc {
            pid: process.pid().as_u32(),
            started: u128::from(process.start_time()),
            parent: process.parent().map(|pid| pid.as_u32()).unwrap_or(0),
        });
    }
    Ok(nodes)
}

#[cfg(not(target_os = "linux"))]
fn sysinfo_one(pid: u32) -> io::Result<Option<Proc>> {
    let mut system = System::new().map_err(io::Error::other)?;
    let id = Pid::from_u32(pid);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing().without_tasks(),
    );
    Ok(system.process(id).map(|process| Proc {
        pid,
        started: u128::from(process.start_time()),
        parent: process.parent().map(|pid| pid.as_u32()).unwrap_or(0),
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_computer_is_named_by_its_setting_then_its_host_name() {
        use super::pick_computer_name as pick;
        assert_eq!(pick(Some(" Studio "), Some("box")), "Studio");
        assert_eq!(
            pick(Some("  "), Some("Jawads-MacBook-Pro.local")),
            "Jawads-MacBook-Pro"
        );
        assert_eq!(pick(None, Some("DESKTOP-7Q2")), "DESKTOP-7Q2");
        assert_eq!(pick(None, Some("")), "zerohead computer");
        assert_eq!(pick(None, None), "zerohead computer");
        assert_eq!(pick(Some(&"x".repeat(150)), None).len(), 100);
    }

    #[test]
    fn a_verbatim_drive_path_is_given_its_plain_form_and_nothing_else_changes() {
        for (verbatim, plain) in [
            (
                r"\\?\C:\Users\A B\zerohead.exe",
                r"C:\Users\A B\zerohead.exe",
            ),
            (r"\\?\c:\x", r"c:\x"),
            (r"\\?\D:\", r"D:\"),
        ] {
            assert_eq!(super::strip_verbatim(verbatim), Some(plain), "{verbatim}");
        }
        for other in [
            r"\\?\UNC\server\share\zerohead.exe",
            r"\\server\share\x",
            r"\\.\C:\x",
            r"\\?\Volume{1234}\x",
            r"\\?\CC:\x",
            r"\\?\C:x",
            r"\\?\C:",
            r"C:\Users\x",
            "/usr/bin/zerohead",
            "",
        ] {
            assert_eq!(super::strip_verbatim(other), None, "{other}");
        }
    }

    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn loopback_is_added_once_and_what_was_listed_is_kept() {
        assert_eq!(no_proxy_with_loopback(&["", ""]), "127.0.0.1,localhost,::1");
        assert_eq!(
            no_proxy_with_loopback(&["corp.example, 10.0.0.0/8", "LOCALHOST,other.example"]),
            "corp.example,10.0.0.0/8,LOCALHOST,other.example,127.0.0.1,::1"
        );
        assert_eq!(
            no_proxy_with_loopback(&["127.0.0.1,localhost,::1", "::1"]),
            "127.0.0.1,localhost,::1"
        );
    }

    #[test]
    fn a_start_time_round_trips_as_decimal_text() {
        let started = ProcessStartedAt(1_234_567_890_123_456_789);
        assert_eq!(
            ProcessStartedAt::from_persist(&started.to_persist()),
            Some(started)
        );
        assert_eq!(ProcessStartedAt::from_persist("not-a-time"), None);
        assert_eq!(ProcessStartedAt::from_persist("unknown"), None);
        assert_eq!(ProcessStartedAt::from_persist(""), None);
        assert_eq!(ProcessStartedAt::from_persist("0"), None);
        assert_eq!(ProcessStartedAt::from_persist("1.0"), None);
        assert_eq!(ProcessStartedAt::from_persist(" 1"), None);
    }

    #[test]
    fn a_zero_start_time_kills_nothing() {
        let mut child = sleeper();
        let pid = child.id();
        assert!(!kill_process_tree(pid, ProcessStartedAt(0)).unwrap());
        assert!(
            process_start_time(pid).is_ok(),
            "the process is still alive"
        );
        let started = process_start_time(pid).unwrap();
        assert!(kill_process_tree(pid, started).unwrap());
        let _ = child.wait();
    }

    #[test]
    fn stat_comm_may_contain_parentheses() {
        let mut fields = vec!["0".to_owned(); 20];
        fields[0] = "R".to_owned();
        fields[1] = "34".to_owned();
        fields[19] = "99999".to_owned();
        let stat = format!("12 (we)ird) name) {}", fields.join(" "));
        let (started, ppid) = parse_stat(&stat).unwrap();
        assert_eq!(ppid, 34);
        assert_eq!(started, 99999);
    }

    struct Running {
        child: Option<std::process::Child>,
        started: ProcessStartedAt,
    }

    impl Drop for Running {
        fn drop(&mut self) {
            let Some(child) = self.child.as_ref() else {
                return;
            };
            let _ = kill_process_tree(child.id(), self.started);
            if let Some(mut child) = self.child.take() {
                let _ = child.wait();
            }
        }
    }

    fn port_open(port: u16) -> bool {
        std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(50),
        )
        .is_ok()
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting");
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn sleeper() -> std::process::Child {
        if cfg!(windows) {
            Command::new("ping")
                .args(["-n", "30", "127.0.0.1"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        } else {
            Command::new("sleep")
                .arg("30")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        }
    }

    fn spawn_fake(scenario: &str) -> (Running, u16) {
        let mut child = Command::new(zerohead_fake_agent::binary_path())
            .env("ZEROHEAD_FAKE_SCENARIO", scenario)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let started = process_start_time(pid).unwrap();
        let stdout = child.stdout.take().unwrap();
        let port = read_port(stdout);
        (
            Running {
                child: Some(child),
                started,
            },
            port,
        )
    }

    fn read_port(stdout: std::process::ChildStdout) -> u16 {
        let mut reader = BufReader::new(stdout);
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let mut line = String::new();
            let read = reader.read_line(&mut line).unwrap();
            if read == 0 {
                break;
            }
            if let Some(index) = line.find("leaf port ") {
                let digits: String = line[index + "leaf port ".len()..]
                    .chars()
                    .take_while(|ch| ch.is_ascii_digit())
                    .collect();
                return digits.parse().unwrap();
            }
            let trimmed = line.trim();
            if trimmed.chars().all(|ch| ch.is_ascii_digit()) && !trimmed.is_empty() {
                return trimmed.parse().unwrap();
            }
        }
        panic!("the child never reported a port");
    }

    fn child_pids(parent: u32) -> Vec<u32> {
        let mut system = System::new().unwrap();
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().without_tasks(),
        );
        let parent = Pid::from_u32(parent);
        system
            .processes()
            .values()
            .filter(|process| process.parent() == Some(parent))
            .map(|process| process.pid().as_u32())
            .collect()
    }

    #[test]
    fn a_recycled_id_is_not_killed_and_the_matching_tree_is() {
        let (mut leaf, port) = spawn_fake("hang_leaf");
        let pid = leaf.child.as_ref().unwrap().id();
        let started = leaf.started;
        assert!(port_open(port));

        let wrong = ProcessStartedAt(started.0.wrapping_add(1));
        assert!(!kill_process_tree(pid, wrong).unwrap());
        assert!(port_open(port), "a different start time must not kill");

        let mut other = sleeper();
        let other_started = process_start_time(other.id()).unwrap();
        if other_started != started {
            assert!(!kill_process_tree(pid, other_started).unwrap());
            assert!(port_open(port));
        }
        assert!(kill_process_tree(other.id(), other_started).unwrap());
        let _ = other.wait();

        assert!(kill_process_tree(pid, started).unwrap());
        wait_until(|| !port_open(port));
        let _ = leaf.child.take().unwrap().wait();
        assert!(
            !kill_process_tree(pid, started).unwrap(),
            "a process that is already gone reports that nothing was killed"
        );

        let (mut parent, port) = spawn_fake("hang");
        let parent_pid = parent.child.as_ref().unwrap().id();
        let parent_started = parent.started;
        let child_pid = wait_for_child(parent_pid);
        let child_started = process_start_time(child_pid).unwrap();
        if parent_started != child_started {
            assert!(!kill_process_tree(parent_pid, child_started).unwrap());
            assert!(
                port_open(port),
                "the parent's id with the child's start time"
            );
            assert!(!kill_process_tree(child_pid, parent_started).unwrap());
            assert!(
                port_open(port),
                "the child's id with the parent's start time"
            );
        }
        assert!(kill_process_tree(parent_pid, parent_started).unwrap());
        wait_until(|| !port_open(port));
        let _ = parent.child.take().unwrap().wait();
    }

    fn wait_for_child(parent: u32) -> u32 {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(pid) = child_pids(parent).into_iter().next() {
                return pid;
            }
            assert!(
                Instant::now() < deadline,
                "the child process never appeared"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    struct ClearPrekill;
    impl Drop for ClearPrekill {
        fn drop(&mut self) {
            PREKILL.with(|cell| cell.borrow_mut().clear());
        }
    }

    fn read_leaf_ports(stdout: std::process::ChildStdout, count: usize) -> Vec<u16> {
        let mut reader = BufReader::new(stdout);
        let mut ports = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(10);
        while ports.len() < count && Instant::now() < deadline {
            let mut line = String::new();
            let read = reader.read_line(&mut line).unwrap();
            if read == 0 {
                break;
            }
            if let Some(index) = line.find("leaf port ") {
                let digits: String = line[index + "leaf port ".len()..]
                    .chars()
                    .take_while(|ch| ch.is_ascii_digit())
                    .collect();
                ports.push(digits.parse().unwrap());
            }
        }
        assert_eq!(ports.len(), count, "leaf ports: {ports:?}");
        ports
    }

    fn spawn_reap() -> (Running, Vec<u16>) {
        let mut child = Command::new(zerohead_fake_agent::binary_path())
            .env("ZEROHEAD_FAKE_SCENARIO", "reap_leaves")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let started = process_start_time(pid).unwrap();
        let stdout = child.stdout.take().unwrap();
        let ports = read_leaf_ports(stdout, 2);
        (
            Running {
                child: Some(child),
                started,
            },
            ports,
        )
    }

    fn wait_for_children(parent: u32, count: usize) -> Vec<u32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let children = child_pids(parent);
            if children.len() >= count {
                return children;
            }
            assert!(
                Instant::now() < deadline,
                "expected {count} children, saw {children:?}"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    /// Empties the list of signals to refuse when a test ends, however it ends.
    struct ClearRefuse;
    impl Drop for ClearRefuse {
        fn drop(&mut self) {
            REFUSE.with(|cell| cell.borrow_mut().clear());
        }
    }

    fn refuse(pid: u32, times: usize) {
        REFUSE.with(|cell| {
            let mut pids = cell.borrow_mut();
            pids.clear();
            pids.extend(std::iter::repeat_n(pid, times));
        });
    }

    #[test]
    fn a_refused_kill_is_asked_once_more() {
        let _clear = ClearRefuse;
        let mut child = sleeper();
        let pid = child.id();
        let started = process_start_time(pid).unwrap();
        refuse(pid, 1);

        let result = kill_process_tree(pid, started);

        assert!(
            result.as_ref().is_ok_and(|killed| *killed),
            "the second signal kills it: {result:?}"
        );
        let _ = child.wait();
        assert!(process_start_time(pid).is_err());
    }

    #[test]
    fn a_process_that_goes_after_refusing_the_kill_is_not_a_failure() {
        let _clear = ClearRefuse;
        let mut child = sleeper();
        let pid = child.id();
        let started = process_start_time(pid).unwrap();
        refuse(pid, 2);
        // It refuses both signals, and is on its way out all the same.
        let leaving = thread::spawn(move || {
            thread::sleep(Duration::from_millis(150));
            let _ = child.kill();
            let _ = child.wait();
        });

        let result = kill_process_tree(pid, started);

        assert!(
            result.as_ref().is_ok_and(|killed| !*killed),
            "gone within the grace is not an error, and not our kill: {result:?}"
        );
        leaving.join().unwrap();
    }

    #[test]
    fn a_kill_refused_for_good_is_an_error() {
        let _clear = ClearRefuse;
        let mut child = sleeper();
        let pid = child.id();
        let started = process_start_time(pid).unwrap();
        refuse(pid, 2);
        let before = Instant::now();

        let error = kill_process_tree(pid, started).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(error.to_string(), format!("could not kill process {pid}"));
        assert!(
            before.elapsed() >= REFUSED_KILL_GRACE,
            "it was given the whole grace first"
        );
        assert!(
            process_start_time(pid).is_ok(),
            "the process is still alive"
        );
        assert!(kill_process_tree(pid, started).unwrap());
        let _ = child.wait();
    }

    #[test]
    fn an_exited_descendant_does_not_spare_the_rest_of_the_tree() {
        let _clear = ClearPrekill;
        let (mut parent, ports) = spawn_reap();
        let parent_pid = parent.child.as_ref().unwrap().id();
        let started = parent.started;
        assert!(ports.iter().all(|port| port_open(*port)));
        let children = wait_for_children(parent_pid, 2);
        PREKILL.with(|cell| {
            cell.borrow_mut().clear();
            cell.borrow_mut().push(children[0]);
        });
        let result = kill_process_tree(parent_pid, started);
        assert!(
            result.as_ref().is_ok_and(|killed| *killed),
            "a child that has already exited must not abort the tree: {result:?}"
        );
        // The parent stays visible in /proc until this wait reaps it. The ports are the
        // proof that the other child was killed too, not only the one that had exited.
        for port in ports {
            wait_until(|| !port_open(port));
        }
        let _ = parent.child.take().unwrap().wait();
        assert!(process_start_time(parent_pid).is_err());
    }
}
