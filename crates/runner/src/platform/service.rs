//! The per-user background service that runs `zerohead serve` and starts again at login
//! (`plan/03`, "The server"; `plan/19` §3). The same commands on every system:
//!
//! * Linux: a `systemd --user` unit, `~/.config/systemd/user/<name>.service`.
//! * macOS: a LaunchAgent, `~/Library/LaunchAgents/app.zerohead.<name>.plist`, in `gui/<uid>`.
//! * Windows: a scheduled task at log-on, `\zerohead\<name>`, for this user only, run only while
//!   they are logged on, no administrator rights.
//!
//! Installing writes the service, enables it and (re)starts it, so running it again after the
//! program was replaced restarts the new program. Nothing here starts an agent run: the server
//! never starts, retries or wakes a run because it was started (`engine::scheduler::recover`
//! only fails runs a previous process left behind).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(any(target_os = "macos", test))]
mod launchd;
#[cfg(any(windows, test))]
mod task;

/// One per-user service.
#[derive(Debug, Clone)]
pub struct Service {
    /// The service's name: ASCII letters, digits, `-` and `_`. The unit is `<name>.service`, the
    /// LaunchAgent's label `app.zerohead.<name>`, the scheduled task `\zerohead\<name>`.
    pub name: String,
    /// A test service: on Linux only until the computer restarts, in the runtime folder
    /// (`$XDG_RUNTIME_DIR/systemd/user`); on macOS its plist carries the HOME it was installed
    /// under; on Windows the task has no log-on trigger. The real service is never touched.
    pub runtime: bool,
}

/// What the service runs.
#[derive(Debug, Clone)]
pub struct ServiceCommand {
    /// The program, as an absolute path.
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// The `PATH` the service gets, so agents' command-line tools are found as in a terminal.
    pub path: Option<OsString>,
    /// Where the server's own output goes when the system keeps no journal (macOS, Windows):
    /// [`Service::log_file`]. Linux writes to the journal and ignores it.
    pub log: Option<PathBuf>,
}

/// The update helper (`plan/10` §4): a one-off job the system runs outside the service, since
/// stopping the service stops everything in it, so the process that stops the server and starts
/// the new one cannot belong to it. A transient unit `<name>-update` on Linux, a one-off launchd
/// job `app.zerohead.<name>.update` on macOS, a scheduled task of its own `\zerohead\<name>-update`
/// on Windows (a task's processes are in a job they cannot leave, and ending the task ends them).
#[derive(Debug, Clone)]
pub struct HelperCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Environment the job gets, besides the system's own.
    pub env: Vec<(String, OsString)>,
    /// Where its output goes on macOS and Windows; Linux writes it to the journal.
    pub log: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Installed {
    /// The service is written, enabled and (re)started. `unit` is its file, or on Windows the
    /// task's path.
    Started { unit: PathBuf },
    /// This system has no user service manager; nothing was changed.
    NoManager { reason: String },
}

#[derive(Debug, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    /// `active` is systemd's word on every system: `active` while the server's process runs,
    /// `inactive` when it does not (and on Linux also `failed`, `activating`, …). `enabled` is the
    /// manager's own word.
    Installed {
        unit: PathBuf,
        active: String,
        enabled: String,
    },
    /// The service's file exists, but no user service manager answers.
    NoManager {
        unit: PathBuf,
        reason: String,
    },
}

#[cfg(target_os = "macos")]
use launchd as imp;
#[cfg(target_os = "linux")]
use systemd as imp;
#[cfg(windows)]
use task as imp;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
use unsupported as imp;

impl Service {
    pub fn new(name: &str, runtime: bool) -> io::Result<Self> {
        let valid = !name.is_empty()
            && name.len() <= 64
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        if !valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a service name is 1 to 64 ASCII letters, digits, '-' or '_'",
            ));
        }
        Ok(Self {
            name: name.to_owned(),
            runtime,
        })
    }

    /// The LaunchAgent's label on macOS: `app.zerohead.<name>`.
    pub fn launchd_label(&self) -> String {
        format!("app.zerohead.{}", self.name)
    }

    /// The scheduled task's path on Windows: `\zerohead\<name>`.
    pub fn task_path(&self) -> String {
        format!(r"\zerohead\{}", self.name)
    }

    /// Where the service writes its output on macOS and Windows: `<data dir>/logs/<name>.log`.
    pub fn log_file(&self, home: &Path) -> PathBuf {
        home.join("logs").join(format!("{}.log", self.name))
    }

    /// Where the update helper writes its output on macOS and Windows.
    pub fn helper_log_file(&self, home: &Path) -> PathBuf {
        home.join("logs").join(format!("{}-update.log", self.name))
    }

    /// Writes, enables and (re)starts the service. Safe to run again: it rewrites the service and
    /// restarts it.
    pub fn install(&self, command: &ServiceCommand) -> io::Result<Installed> {
        imp::install(self, command)
    }

    /// Stops the service and removes it. `None` when it was not installed. Leaves the data alone.
    pub fn uninstall(&self) -> io::Result<Option<PathBuf>> {
        imp::uninstall(self)
    }

    pub fn state(&self) -> io::Result<ServiceState> {
        imp::state(self)
    }

    /// The arguments the installed service passes to the program (after the program itself),
    /// read back from the file this code wrote. `None` when none is installed.
    pub fn installed_args(&self) -> io::Result<Option<Vec<String>>> {
        imp::installed_args(self)
    }

    /// Whether the service's own main process holds a listening TCP socket on `port`. It tells
    /// this service's server apart from any other program that answers on the port, without
    /// asking the server anything.
    pub fn listens_on(&self, port: u16) -> io::Result<bool> {
        imp::listens_on(self, port)
    }

    /// The service's main process id; 0 when it has none.
    pub fn main_pid(&self) -> io::Result<u32> {
        imp::main_pid(self)
    }

    /// Stops the service and waits until it has stopped. Does nothing else to it.
    pub fn stop(&self) -> io::Result<()> {
        imp::stop(self)
    }

    /// Stops the service and starts it again; starts it if it was stopped.
    pub fn restart(&self) -> io::Result<()> {
        imp::restart(self)
    }

    /// Forgets a failed state, so the start limit does not block the next start (Linux only;
    /// nothing to forget elsewhere).
    pub fn reset_failed(&self) -> io::Result<()> {
        imp::reset_failed(self)
    }

    /// Starts the update helper outside the service and returns once it is started.
    pub fn start_helper(&self, command: &HelperCommand) -> io::Result<()> {
        imp::start_helper(self, command)
    }

    /// Stops this service's update helper and returns once it is down. A helper that is not
    /// running, or that the system no longer knows, is already stopped: that is `Ok`.
    pub fn stop_helper(&self) -> io::Result<()> {
        imp::stop_helper(self)
    }

    /// Removes the update helper's registration once it is done; the helper calls it last. On
    /// Windows that deletes its scheduled task `\zerohead\<name>-update` (the process that runs it
    /// goes on). Nothing elsewhere: a transient unit is collected when it ends, and a launchd job
    /// that ended is unloaded by the next update and by `service uninstall`.
    pub fn forget_helper(&self) -> io::Result<()> {
        #[cfg(windows)]
        return task::forget_helper(self);
        #[cfg(not(windows))]
        Ok(())
    }

    /// Whether this user's services keep running after their last session ends (systemd's
    /// "linger"). `None` when it cannot be told, and on macOS and Windows, where a user's
    /// services run while they are logged in. Only read, never changed.
    pub fn lingers() -> Option<bool> {
        imp::lingers()
    }
}

/// This user's SID (Windows), asked once.
#[cfg(windows)]
pub(crate) fn user_sid() -> io::Result<String> {
    task::user_sid()
}

/// Sends this process's output to `log` and lets go of the console window, on Windows, where a
/// scheduled task has no other place for it (`serve` and the update helper call it there). On
/// macOS launchd writes the output to the log itself, and on Linux it goes to the journal, so
/// elsewhere this does nothing.
pub fn write_output_to(log: &Path) -> io::Result<()> {
    #[cfg(windows)]
    return task::write_output_to(log);
    #[cfg(not(windows))]
    {
        let _ = log;
        Ok(())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod unsupported {
    use std::io;
    use std::path::PathBuf;

    use super::{HelperCommand, Installed, Service, ServiceCommand, ServiceState};

    fn no() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "zerohead does not install itself as a background service on this system; it does on Linux, macOS and Windows. Start it with `zerohead serve`",
        )
    }
    pub(super) fn install(_: &Service, _: &ServiceCommand) -> io::Result<Installed> {
        Err(no())
    }
    pub(super) fn uninstall(_: &Service) -> io::Result<Option<PathBuf>> {
        Err(no())
    }
    pub(super) fn state(_: &Service) -> io::Result<ServiceState> {
        Err(no())
    }
    pub(super) fn installed_args(_: &Service) -> io::Result<Option<Vec<String>>> {
        Ok(None)
    }
    pub(super) fn listens_on(_: &Service, _: u16) -> io::Result<bool> {
        Ok(false)
    }
    pub(super) fn main_pid(_: &Service) -> io::Result<u32> {
        Err(no())
    }
    pub(super) fn stop(_: &Service) -> io::Result<()> {
        Err(no())
    }
    pub(super) fn restart(_: &Service) -> io::Result<()> {
        Err(no())
    }
    pub(super) fn reset_failed(_: &Service) -> io::Result<()> {
        Err(no())
    }
    pub(super) fn start_helper(_: &Service, _: &HelperCommand) -> io::Result<()> {
        Err(no())
    }
    pub(super) fn stop_helper(_: &Service) -> io::Result<()> {
        Err(no())
    }
    pub(super) fn lingers() -> Option<bool> {
        None
    }
}

#[cfg(target_os = "linux")]
mod systemd {
    use std::ffi::OsStr;
    use std::io;
    use std::path::PathBuf;
    use std::process::Command;

    use super::{HelperCommand, Installed, Service, ServiceCommand, ServiceState};

    pub(super) fn install(service: &Service, command: &ServiceCommand) -> io::Result<Installed> {
        if let Err(reason) = manager() {
            return Ok(Installed::NoManager { reason });
        }
        let text = unit_text(service, command)?;
        let unit = unit_path(service)?;
        let dir = unit.parent().expect("a unit file has a folder");
        std::fs::create_dir_all(dir)?;
        let partial = dir.join(format!(".{}.service.partial", service.name));
        std::fs::write(&partial, text)?;
        std::fs::rename(&partial, &unit)?;
        let started = systemctl(service, &["daemon-reload"])
            .and_then(|()| {
                systemctl(
                    service,
                    &[enable_or_disable(service, "enable"), &file(service)],
                )
            })
            .and_then(|()| systemctl(service, &["restart", &file(service)]));
        if let Err(error) = started {
            return Err(io::Error::other(format!(
                "the service file {} is written, but the service did not start: {error}. Running `zerohead service install` again repairs it",
                unit.display()
            )));
        }
        Ok(Installed::Started { unit })
    }

    pub(super) fn uninstall(service: &Service) -> io::Result<Option<PathBuf>> {
        let unit = unit_path(service)?;
        let present = unit.exists();
        let managed = manager().is_ok();
        if managed {
            let loaded = query(service, "is-enabled") != "not-found";
            if loaded || present {
                // Stop it even when the file is gone already.
                let _ = systemctl(
                    service,
                    &[
                        enable_or_disable(service, "disable"),
                        "--now",
                        &file(service),
                    ],
                );
            }
        }
        if !present {
            return Ok(None);
        }
        std::fs::remove_file(&unit)?;
        if managed {
            systemctl(service, &["daemon-reload"])?;
            // Forget a failed state, so nothing of the unit is left in the manager.
            let _ = systemctl(service, &["reset-failed", &file(service)]);
        }
        Ok(Some(unit))
    }

    pub(super) fn state(service: &Service) -> io::Result<ServiceState> {
        let unit = unit_path(service)?;
        if !unit.exists() {
            return Ok(ServiceState::NotInstalled);
        }
        if let Err(reason) = manager() {
            return Ok(ServiceState::NoManager { unit, reason });
        }
        Ok(ServiceState::Installed {
            unit,
            active: query(service, "is-active"),
            enabled: query(service, "is-enabled"),
        })
    }

    pub(super) fn installed_args(service: &Service) -> io::Result<Option<Vec<String>>> {
        let unit = unit_path(service)?;
        let text = match std::fs::read_to_string(&unit) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let line = text
            .lines()
            .find_map(|line| line.strip_prefix("ExecStart="))
            .ok_or_else(|| io::Error::other(format!("{} has no ExecStart line", unit.display())))?;
        let mut words = unquote_words(line)?;
        if words.is_empty() {
            return Err(io::Error::other(format!(
                "{} has an empty ExecStart line",
                unit.display()
            )));
        }
        words.remove(0);
        Ok(Some(words))
    }

    /// The words of an `ExecStart=` line as [`quote`] wrote them: each in double quotes, with
    /// `\\`, `\"`, `%%` and `$$` undone.
    pub(super) fn unquote_words(line: &str) -> io::Result<Vec<String>> {
        let bad = || io::Error::other(format!("an ExecStart line zerohead did not write: {line}"));
        let mut words = Vec::new();
        let mut chars = line.trim().chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                ' ' => continue,
                '"' => {}
                _ => return Err(bad()),
            }
            let mut word = String::new();
            loop {
                match chars.next().ok_or_else(bad)? {
                    '"' => break,
                    '\\' => word.push(chars.next().ok_or_else(bad)?),
                    '%' if chars.peek() == Some(&'%') => {
                        chars.next();
                        word.push('%');
                    }
                    '$' if chars.peek() == Some(&'$') => {
                        chars.next();
                        word.push('$');
                    }
                    c => word.push(c),
                }
            }
            words.push(word);
        }
        Ok(words)
    }

    /// `systemctl show -p MainPID --value`: a number, and anything else is no process.
    pub(super) fn parse_pid(text: &str) -> u32 {
        text.trim().parse().unwrap_or(0)
    }

    pub(super) fn main_pid(service: &Service) -> io::Result<u32> {
        let output = Command::new("systemctl")
            .args(["--user", "show", "-p", "MainPID", "--value", &file(service)])
            .output()?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "`systemctl --user show` failed for {}: {}",
                service.name,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        Ok(parse_pid(&String::from_utf8_lossy(&output.stdout)))
    }

    pub(super) fn stop(service: &Service) -> io::Result<()> {
        // `stop` returns once the unit is down (or failed to stop within its own time limit).
        systemctl(service, &["stop", &file(service)])
    }

    pub(super) fn restart(service: &Service) -> io::Result<()> {
        systemctl(service, &["restart", &file(service)])
    }

    /// The helper's transient unit: the service's name and `-update`, never a pattern.
    fn helper_unit(service: &Service) -> String {
        format!("{}-update", service.name)
    }

    pub(super) fn stop_helper(service: &Service) -> io::Result<()> {
        let file = format!("{}.service", helper_unit(service));
        let output = Command::new("systemctl")
            .args(["--user", "stop", &file])
            .output()?;
        if output.status.success() {
            return Ok(());
        }
        // A unit that is not loaded, or that ended on its own just now, is stopped already.
        let active = Command::new("systemctl")
            .args(["--user", "is-active", &file])
            .output()?;
        let word = String::from_utf8_lossy(&active.stdout);
        if matches!(word.trim(), "inactive" | "failed" | "unknown") {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "`systemctl --user stop {file}` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }

    pub(super) fn reset_failed(service: &Service) -> io::Result<()> {
        systemctl(service, &["reset-failed", &file(service)])
    }

    /// The arguments of `systemd-run` for the helper's transient unit.
    pub(super) fn run_args(service: &Service, command: &HelperCommand) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = vec![
            "--user".into(),
            "--collect".into(),
            "--quiet".into(),
            format!("--unit={}", helper_unit(service)).into(),
        ];
        for (name, value) in &command.env {
            let mut setting = std::ffi::OsString::from(format!("--setenv={name}="));
            setting.push(value);
            args.push(setting);
        }
        args.push(command.program.clone().into_os_string());
        args.extend(command.args.iter().cloned());
        args
    }

    pub(super) fn start_helper(service: &Service, command: &HelperCommand) -> io::Result<()> {
        let output = Command::new("systemd-run")
            .args(run_args(service, command))
            .output()?;
        if output.status.success() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "`systemd-run` could not start {}: {}",
            helper_unit(service),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }

    pub(super) fn listens_on(service: &Service, port: u16) -> io::Result<bool> {
        let pid = main_pid(service).unwrap_or(0);
        if pid == 0 {
            return Ok(false);
        }
        // The sockets the process holds open, by inode. A process that ended since the manager
        // named it holds none: that is "not listening", not an error.
        let mut inodes = std::collections::HashSet::new();
        let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            return Ok(false);
        };
        for entry in entries.flatten() {
            if let Ok(target) = std::fs::read_link(entry.path()) {
                let target = target.to_string_lossy();
                if let Some(inode) = target
                    .strip_prefix("socket:[")
                    .and_then(|t| t.strip_suffix(']'))
                {
                    inodes.insert(inode.to_owned());
                }
            }
        }
        // The listening TCP sockets on the port, from the process's own view of the network.
        for table in ["tcp", "tcp6"] {
            let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/net/{table}")) else {
                continue;
            };
            if listening_inodes(&text, port)
                .iter()
                .any(|inode| inodes.contains(inode))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The inodes of the sockets in a `/proc/net/tcp` table that listen on `port`.
    pub(super) fn listening_inodes(table: &str, port: u16) -> Vec<String> {
        table
            .lines()
            .skip(1)
            .filter_map(|line| {
                let fields: Vec<&str> = line.split_whitespace().collect();
                let local_port = fields.get(1)?.rsplit(':').next()?;
                let listening = *fields.get(3)? == "0A";
                (listening && u16::from_str_radix(local_port, 16).ok()? == port)
                    .then(|| fields.get(9).map(|inode| (*inode).to_owned()))
                    .flatten()
            })
            .collect()
    }

    pub(super) fn lingers() -> Option<bool> {
        use std::os::unix::fs::MetadataExt;
        let uid = std::fs::metadata("/proc/self").ok()?.uid();
        let output = Command::new("loginctl")
            .args(["show-user", &uid.to_string(), "-p", "Linger", "--value"])
            .output()
            .ok()?;
        match String::from_utf8_lossy(&output.stdout).trim() {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }

    fn file(service: &Service) -> String {
        format!("{}.service", service.name)
    }

    /// `enable` or `disable`, for this boot only in runtime mode.
    fn enable_or_disable(service: &Service, verb: &'static str) -> &'static str {
        match (service.runtime, verb) {
            (true, "enable") => "enable --runtime",
            (true, _) => "disable --runtime",
            (false, verb) => verb,
        }
    }

    /// Where the unit file goes: the user's unit folder, or the runtime one.
    fn unit_path(service: &Service) -> io::Result<PathBuf> {
        let absolute = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        let base = if service.runtime {
            absolute("XDG_RUNTIME_DIR").ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set")
            })?
        } else {
            match absolute("XDG_CONFIG_HOME") {
                Some(config) => config,
                None => absolute("HOME")
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?
                    .join(".config"),
            }
        };
        Ok(base
            .join("systemd")
            .join("user")
            .join(format!("{}.service", service.name)))
    }

    /// `Err` with a sentence when no user service manager answers.
    fn manager() -> Result<(), String> {
        match Command::new("systemctl")
            .args(["--user", "show-environment"])
            .output()
        {
            Ok(output) if output.status.success() => Ok(()),
            Ok(output) => {
                let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
                Err(if said.is_empty() {
                    "the user service manager (systemd --user) did not answer".to_owned()
                } else {
                    format!("the user service manager (systemd --user) did not answer: {said}")
                })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Err("this system has no systemd (systemctl was not found)".to_owned())
            }
            Err(error) => Err(format!("systemctl could not be started: {error}")),
        }
    }

    /// Runs `systemctl --user <args>`; an `args` item may hold several words.
    fn systemctl(service: &Service, args: &[&str]) -> io::Result<()> {
        let words: Vec<&str> = args.iter().flat_map(|arg| arg.split(' ')).collect();
        let output = Command::new("systemctl")
            .arg("--user")
            .args(&words)
            .output()?;
        if output.status.success() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "`systemctl --user {}` failed for {}: {}",
            words.join(" "),
            service.name,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }

    /// The first word `systemctl --user <verb> <unit>` prints, whatever its exit status.
    fn query(service: &Service, verb: &str) -> String {
        Command::new("systemctl")
            .args(["--user", verb, &file(service)])
            .output()
            .ok()
            .and_then(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .next()
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "unknown".to_owned())
    }

    pub(super) fn unit_text(service: &Service, command: &ServiceCommand) -> io::Result<String> {
        let mut exec = vec![quote(command.program.as_os_str(), true)?];
        for arg in &command.args {
            exec.push(quote(arg, true)?);
        }
        let mut text = String::from(
            "# Written by `zerohead service install`; `zerohead service uninstall` removes it.\n\
             [Unit]\n\
             Description=zerohead\n\
             # A server that keeps failing stops being restarted after 5 tries in 5 minutes.\n\
             StartLimitIntervalSec=300\n\
             StartLimitBurst=5\n\
             \n\
             [Service]\n",
        );
        text.push_str(&format!("ExecStart={}\n", exec.join(" ")));
        if let Some(path) = &command.path {
            let mut value = OsStr::new("PATH=").to_owned();
            value.push(path);
            text.push_str(&format!("Environment={}\n", quote(&value, false)?));
        }
        // Which unit this is, so the server can ask the manager whether it is that unit's main
        // process (`plan/10` §4). A unit in the runtime folder (tests) says so, so an update puts
        // it back in the same place.
        text.push_str(&format!(
            "Environment={}\n",
            quote(
                OsStr::new(&format!("ZEROHEAD_SERVICE_NAME={}", service.name)),
                false
            )?
        ));
        if service.runtime {
            text.push_str("Environment=\"ZEROHEAD_SERVICE_RUNTIME=1\"\n");
        }
        text.push_str(
            "Restart=on-failure\n\
             RestartSec=10\n\
             # Stopping cancels active runs, as Ctrl-C does.\n\
             TimeoutStopSec=60\n\
             \n\
             [Install]\n\
             WantedBy=default.target\n",
        );
        Ok(text)
    }

    /// One word of a unit file, in double quotes: `\` and `"` escaped, `%` doubled (it starts
    /// a specifier), and in `ExecStart=` `$` doubled (it starts a variable).
    fn quote(word: &OsStr, exec: bool) -> io::Result<String> {
        let invalid = |what| io::Error::new(io::ErrorKind::InvalidInput, what);
        let word = word
            .to_str()
            .ok_or_else(|| invalid("a path or argument of the service is not UTF-8"))?;
        if word.contains(['\n', '\r']) {
            return Err(invalid(
                "a path or argument of the service holds a line break",
            ));
        }
        let mut out = String::from("\"");
        for c in word.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '%' => out.push_str("%%"),
                '$' if exec => out.push_str("$$"),
                c => out.push(c),
            }
        }
        out.push('"');
        Ok(out)
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn the_unit_runs_the_program_with_its_arguments_and_path() {
        let text = systemd::unit_text(
            &Service::new("zerohead", false).unwrap(),
            &ServiceCommand {
                program: PathBuf::from("/home/a b/.local/bin/zerohead"),
                args: ["--home", "/data/100%/$x \"q\"", "serve"]
                    .map(OsString::from)
                    .to_vec(),
                path: Some(OsString::from("/home/a b/.local/bin:/usr/bin")),
                log: None,
            },
        )
        .unwrap();
        assert!(
            text.contains(
                "ExecStart=\"/home/a b/.local/bin/zerohead\" \"--home\" \"/data/100%%/$$x \\\"q\\\"\" \"serve\"\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("Environment=\"PATH=/home/a b/.local/bin:/usr/bin\"\n"),
            "{text}"
        );
        assert!(text.contains("Restart=on-failure\n"), "{text}");
        assert!(text.contains("WantedBy=default.target\n"), "{text}");
    }

    /// The unit says which service it is, so the server can ask the manager whether it is that
    /// unit's main process (`plan/10` §4, "Which unit"); a unit in the runtime folder says so too,
    /// so an update installs it back where it was.
    #[test]
    fn the_unit_names_itself_and_whether_it_is_a_runtime_unit() {
        let command = ServiceCommand {
            program: PathBuf::from("/bin/zerohead"),
            args: vec![],
            path: None,
            log: None,
        };
        let usual =
            systemd::unit_text(&Service::new("zerohead", false).unwrap(), &command).unwrap();
        assert!(
            usual.contains("Environment=\"ZEROHEAD_SERVICE_NAME=zerohead\"\n"),
            "{usual}"
        );
        assert!(!usual.contains("ZEROHEAD_SERVICE_RUNTIME"), "{usual}");
        let test =
            systemd::unit_text(&Service::new("zerohead-t_1", true).unwrap(), &command).unwrap();
        assert!(
            test.contains("Environment=\"ZEROHEAD_SERVICE_NAME=zerohead-t_1\"\n"),
            "{test}"
        );
        assert!(
            test.contains("Environment=\"ZEROHEAD_SERVICE_RUNTIME=1\"\n"),
            "{test}"
        );
    }

    #[test]
    fn a_main_pid_is_read_as_a_number_and_nothing_is_zero() {
        assert_eq!(systemd::parse_pid("1062363\n"), 1062363);
        for odd in ["", "0\n", "n/a", "-3", "12 13"] {
            assert_eq!(systemd::parse_pid(odd), 0, "{odd:?}");
        }
    }

    #[test]
    fn the_transient_unit_runs_the_program_with_the_settings_it_is_given() {
        let args = systemd::run_args(
            &Service::new("zerohead", false).unwrap(),
            &HelperCommand {
                program: PathBuf::from("/bin/.zerohead.previous"),
                args: vec![OsString::from("update"), OsString::from("--finish")],
                env: vec![
                    ("PATH".into(), OsString::from("/usr/bin")),
                    ("ZEROHEAD_SERVICE_RUNTIME".into(), OsString::from("1")),
                ],
                log: None,
            },
        );
        let words: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            words,
            [
                "--user",
                "--collect",
                "--quiet",
                "--unit=zerohead-update",
                "--setenv=PATH=/usr/bin",
                "--setenv=ZEROHEAD_SERVICE_RUNTIME=1",
                "/bin/.zerohead.previous",
                "update",
                "--finish"
            ]
        );
    }

    #[test]
    fn the_unit_reads_back_its_own_arguments() {
        let args = [
            "--home",
            "/data/100%/$x \"q\" back\\slash",
            "--bind",
            "127.0.0.1",
            "--port",
            "5000",
            "serve",
            "--no-pairing-code",
        ];
        let text = systemd::unit_text(
            &Service::new("zerohead", false).unwrap(),
            &ServiceCommand {
                program: PathBuf::from("/home/a b/.local/bin/zerohead"),
                args: args.map(OsString::from).to_vec(),
                path: Some(OsString::from("/usr/bin")),
                log: None,
            },
        )
        .unwrap();
        let line = text
            .lines()
            .find_map(|line| line.strip_prefix("ExecStart="))
            .unwrap();
        let words = systemd::unquote_words(line).unwrap();
        assert_eq!(words[0], "/home/a b/.local/bin/zerohead");
        assert_eq!(&words[1..], &args.map(String::from));
        assert!(
            systemd::unquote_words("/bin/zerohead serve").is_err(),
            "not ours"
        );
        assert!(
            systemd::unquote_words("\"/bin/zerohead").is_err(),
            "cut short"
        );
    }

    #[test]
    fn a_listening_socket_is_found_by_port() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1388 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0
   1: 0100007F:1388 0100007F:9C40 01 00000000:00000000 00:00000000 00000000  1000        0 4343 1 0000000000000000 20 4 30 10 -1
   2: 0100007F:1389 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4444 1 0000000000000000 100 0 0 10 0
";
        assert_eq!(systemd::listening_inodes(table, 5000), vec!["4242"]);
        assert!(systemd::listening_inodes(table, 4747).is_empty());
    }

    #[test]
    fn a_line_break_is_refused() {
        let error = systemd::unit_text(
            &Service::new("zerohead", false).unwrap(),
            &ServiceCommand {
                program: PathBuf::from("/bin/zerohead"),
                args: vec![OsString::from("a\nb")],
                path: None,
                log: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_service_name_is_letters_digits_and_dashes() {
        assert!(Service::new("zerohead", false).is_ok());
        assert!(Service::new("zerohead-test_1", true).is_ok());
        for bad in ["", "a/b", "../x", "a b", "a.service", &"x".repeat(65)] {
            assert!(Service::new(bad, false).is_err(), "{bad:?}");
        }
    }
}
