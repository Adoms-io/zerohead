//! The OS differences: starting a process as the root of its own tree and killing that tree
//! (process groups on macOS and Linux, a Job Object on Windows, both through `process-wrap`),
//! and the signals that ask zerohead itself to stop.
//!
//! [`process_start_time`] and [`kill_process_tree`] identify a process by id and start time.
//! The engine records [`ProcessStartedAt`] when a run starts and, after a crash, kills that
//! process only if the same one is still there. The start time is not on `RunEvent`, because
//! that type lives in `zerohead-core`.

use std::collections::{HashMap, HashSet};
use std::io;
use std::process::ExitStatus;

use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::process::Command;

use crate::RunnerError;

pub(crate) type Child = Box<dyn ChildWrapper>;

/// When a process started. Values from different operating systems are not comparable.
///
/// On Linux this is the `starttime` field of `/proc/<pid>/stat`, in clock ticks since boot.
/// Elsewhere it is seconds since the unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessStartedAt(u128);

impl ProcessStartedAt {
    /// Decimal text for storage. A start time does not fit in a 64-bit integer.
    pub fn to_persist(self) -> String {
        self.0.to_string()
    }

    /// The inverse of [`Self::to_persist`]. Anything else is `None`, so it is never used to kill.
    pub fn from_persist(value: &str) -> Option<Self> {
        value.parse().ok().map(Self)
    }
}

/// The start time of a running process.
///
/// `NotFound` means no process has that id.
pub fn process_start_time(pid: u32) -> io::Result<ProcessStartedAt> {
    #[cfg(target_os = "linux")]
    {
        let (started, _) = linux_identity(pid)?;
        Ok(ProcessStartedAt(started))
    }
    #[cfg(not(target_os = "linux"))]
    {
        sysinfo_start(pid)
    }
}

/// Kills `pid` and every process it started, but only when that pid is still the process that
/// started at `started_at`. A recycled id is left alone.
///
/// Returns whether that process was killed. A process that is already gone is `Ok(false)`.
///
/// The start time is read again immediately before the signal. A process that exits and whose
/// id is reused in that gap, with the same start time, can still be killed. On Linux the start
/// time is in clock ticks, so that gap is one tick. On macOS and Windows it is one second.
pub fn kill_process_tree(pid: u32, started_at: ProcessStartedAt) -> io::Result<bool> {
    let nodes = snapshot()?;
    let Some(root) = nodes.iter().find(|node| node.pid == pid) else {
        return Ok(false);
    };
    if root.started != started_at.0 {
        return Ok(false);
    }
    for child in descendants(pid, &nodes) {
        if same_process(child.pid, child.started)? {
            send_kill(child.pid)?;
        }
    }
    if same_process(pid, started_at.0)? {
        send_kill(pid)
    } else {
        Ok(false)
    }
}

/// Resolves `program` the way a shell would (`PATH`, and `PATHEXT` on Windows) and prepares a
/// command that does not flash a console window.
///
/// `claude` and `codex` are usually `.cmd` shims on Windows. `Command::new("claude")` does not
/// search `PATHEXT`, so the path comes from `which`. The shim is then started by path. Rust
/// escapes batch arguments and rejects any it cannot escape, which is what stops argument
/// injection: the arguments are never joined into one `cmd /c` string.
pub(crate) fn command(program: &str, hint: &str) -> Result<Command, RunnerError> {
    let path = which::which(program).map_err(|_| RunnerError::MissingCommand {
        command: program.to_owned(),
        hint: hint.to_owned(),
    })?;
    #[cfg(windows)]
    let mut command = Command::new(path);
    #[cfg(not(windows))]
    let command = Command::new(path);
    #[cfg(windows)]
    {
        // CREATE_NO_WINDOW: when the server has no console, a child console app would otherwise
        // allocate one for every run.
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    Ok(command)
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
    match process_start_time(pid) {
        Ok(actual) => Ok(actual.0 == started),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn send_kill(pid: u32) -> io::Result<bool> {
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
    if process.kill() {
        Ok(true)
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("could not kill process {pid}"),
        ))
    }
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
    Ok(ProcessStartedAt(node.started))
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
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn a_start_time_round_trips_as_decimal_text() {
        let started = ProcessStartedAt(1_234_567_890_123_456_789);
        assert_eq!(
            ProcessStartedAt::from_persist(&started.to_persist()),
            Some(started)
        );
        assert_eq!(ProcessStartedAt::from_persist("not-a-time"), None);
        assert_eq!(ProcessStartedAt::from_persist(""), None);
        assert_eq!(ProcessStartedAt::from_persist("1.0"), None);
        assert_eq!(ProcessStartedAt::from_persist(" 1"), None);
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
}
