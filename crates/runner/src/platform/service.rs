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

    use super::{Installed, Service, ServiceCommand, ServiceState};

    pub(super) fn install(service: &Service, command: &ServiceCommand) -> io::Result<Installed> {
        if let Err(reason) = manager() {
            return Ok(Installed::NoManager { reason });
        }
        let text = unit_text(command)?;
        let unit = unit_path(service)?;
        let dir = unit.parent().expect("a unit file has a folder");
        std::fs::create_dir_all(dir)?;
        let partial = dir.join(format!(".{}.service.partial", service.name));
        std::fs::write(&partial, text)?;
        std::fs::rename(&partial, &unit)?;
        systemctl(service, &["daemon-reload"])?;
        systemctl(
            service,
            &[enable_or_disable(service, "enable"), &file(service)],
        )?;
        systemctl(service, &["restart", &file(service)])?;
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

    pub(super) fn unit_text(command: &ServiceCommand) -> io::Result<String> {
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
        let text = systemd::unit_text(&ServiceCommand {
            program: PathBuf::from("/home/a b/.local/bin/zerohead"),
            args: ["--home", "/data/100%/$x \"q\"", "serve"]
                .map(OsString::from)
                .to_vec(),
            path: Some(OsString::from("/home/a b/.local/bin:/usr/bin")),
        })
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

    #[test]
    fn a_line_break_is_refused() {
        let error = systemd::unit_text(&ServiceCommand {
            program: PathBuf::from("/bin/zerohead"),
            args: vec![OsString::from("a\nb")],
            path: None,
        })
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
