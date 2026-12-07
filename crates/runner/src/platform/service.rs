//! The per-user background service that runs `zerohead serve` and starts again at login
//! (`plan/03`, "The server"). On Linux it is a `systemd --user` unit. macOS (a LaunchAgent) and
//! Windows are not built yet: every call there says so.
//!
//! Installing writes the unit, enables it and (re)starts it, so running it again after the
//! program was replaced restarts the new program. Nothing here starts an agent run: the server
//! never starts, retries or wakes a run because it was started (`engine::scheduler::recover`
//! only fails runs a previous process left behind).

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

/// One per-user service.
#[derive(Debug, Clone)]
pub struct Service {
    /// The unit's name, without `.service`: ASCII letters, digits, `-` and `_`.
    pub name: String,
    /// Install only until the computer restarts, in the runtime folder
    /// (`$XDG_RUNTIME_DIR/systemd/user`), leaving the user's own unit folder alone. For tests.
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
}

/// A one-off job the user's service manager runs outside any unit of ours, for the update helper
/// (`plan/10` §4): stopping a unit kills everything in its control group, so the process that stops
/// the server and starts the new one cannot be a child of it.
#[derive(Debug, Clone)]
pub struct TransientCommand {
    /// The transient unit's name, without `.service`.
    pub unit: String,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Environment the job gets (`--setenv`), besides the manager's own.
    pub env: Vec<(String, OsString)>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Installed {
    /// The unit is written, enabled and (re)started.
    Started { unit: PathBuf },
    /// This system has no user service manager; nothing was changed.
    NoManager { reason: String },
}

#[derive(Debug, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    /// `active` and `enabled` are the manager's own words (`active`, `inactive`, `failed`, …).
    Installed {
        unit: PathBuf,
        active: String,
        enabled: String,
    },
    /// The unit file exists, but no user service manager answers.
    NoManager {
        unit: PathBuf,
        reason: String,
    },
}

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

    /// Writes, enables and (re)starts the service. Safe to run again: it rewrites the unit and
    /// restarts the service.
    pub fn install(&self, command: &ServiceCommand) -> io::Result<Installed> {
        #[cfg(target_os = "linux")]
        return systemd::install(self, command);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = command;
            Err(unsupported())
        }
    }

    /// Stops the service and removes it. `None` when it was not installed. Leaves the data alone.
    pub fn uninstall(&self) -> io::Result<Option<PathBuf>> {
        #[cfg(target_os = "linux")]
        return systemd::uninstall(self);
        #[cfg(not(target_os = "linux"))]
        Err(unsupported())
    }

    pub fn state(&self) -> io::Result<ServiceState> {
        #[cfg(target_os = "linux")]
        return systemd::state(self);
        #[cfg(not(target_os = "linux"))]
        Err(unsupported())
    }

    /// The arguments the installed unit passes to the program (after the program itself), read
    /// back from the unit file this code wrote. `None` when no unit is installed.
    pub fn installed_args(&self) -> io::Result<Option<Vec<String>>> {
        #[cfg(target_os = "linux")]
        return systemd::installed_args(self);
        #[cfg(not(target_os = "linux"))]
        Ok(None)
    }

    /// Whether the service's own main process holds a listening TCP socket on `port`. It tells
    /// this service's server apart from any other program that answers on the port, without
    /// asking the server anything.
    pub fn listens_on(&self, port: u16) -> io::Result<bool> {
        #[cfg(target_os = "linux")]
        return systemd::listens_on(self, port);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = port;
            Ok(false)
        }
    }

    /// The unit's main process id from the manager (`MainPID`); 0 when it has none.
    pub fn main_pid(&self) -> io::Result<u32> {
        #[cfg(target_os = "linux")]
        return systemd::main_pid(self);
        #[cfg(not(target_os = "linux"))]
        Err(unsupported())
    }

    /// Stops the unit and waits until it has stopped. Does nothing else to it.
    pub fn stop(&self) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        return systemd::stop(self);
        #[cfg(not(target_os = "linux"))]
        Err(unsupported())
    }

    /// Stops the unit and starts it again (`systemctl --user restart`); starts it if it was
    /// stopped.
    pub fn restart(&self) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        return systemd::restart(self);
        #[cfg(not(target_os = "linux"))]
        Err(unsupported())
    }

    /// Forgets a failed state, so the start limit does not block the next start.
    pub fn reset_failed(&self) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        return systemd::reset_failed(self);
        #[cfg(not(target_os = "linux"))]
        Err(unsupported())
    }

    /// Stops a transient unit by its exact name (without `.service`) and returns once it is down.
    /// A unit that is not running, or that the manager no longer knows (a transient unit is
    /// collected when it ends), is already stopped: that is `Ok`.
    pub fn stop_transient(unit: &str) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        return systemd::stop_transient(unit);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = unit;
            Err(unsupported())
        }
    }

    /// Runs `command` as a transient unit of the user's manager and returns once it is started.
    pub fn run_transient(command: &TransientCommand) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        return systemd::run_transient(command);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = command;
            Err(unsupported())
        }
    }

    /// Whether this user's services keep running after their last session ends (systemd's
    /// "linger"). `None` when it cannot be told. Only read, never changed.
    pub fn lingers() -> Option<bool> {
        #[cfg(target_os = "linux")]
        return systemd::lingers();
        #[cfg(not(target_os = "linux"))]
        None
    }
}

#[cfg(not(target_os = "linux"))]
fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "zerohead does not install itself as a background service on this system yet; that works on Linux today. Start it with `zerohead serve`",
    )
}

#[cfg(target_os = "linux")]
mod systemd {
    use std::ffi::OsStr;
    use std::io;
    use std::path::PathBuf;
    use std::process::Command;

    use super::{Installed, Service, ServiceCommand, ServiceState, TransientCommand};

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

    pub(super) fn stop_transient(unit: &str) -> io::Result<()> {
        let file = format!("{unit}.service");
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

    /// The arguments of `systemd-run` for a transient unit.
    pub(super) fn run_args(command: &TransientCommand) -> Vec<std::ffi::OsString> {
        let mut args: Vec<std::ffi::OsString> = vec![
            "--user".into(),
            "--collect".into(),
            "--quiet".into(),
            format!("--unit={}", command.unit).into(),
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

    pub(super) fn run_transient(command: &TransientCommand) -> io::Result<()> {
        let output = Command::new("systemd-run")
            .args(run_args(command))
            .output()?;
        if output.status.success() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "`systemd-run` could not start {}: {}",
            command.unit,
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
        let args = systemd::run_args(&TransientCommand {
            unit: "zerohead-update".into(),
            program: PathBuf::from("/bin/.zerohead.previous"),
            args: vec![OsString::from("update"), OsString::from("--finish")],
            env: vec![
                ("PATH".into(), OsString::from("/usr/bin")),
                ("ZEROHEAD_SERVICE_RUNTIME".into(), OsString::from("1")),
            ],
        });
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
