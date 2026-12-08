//! Windows: a scheduled task at log-on (`plan/19` §3), `\zerohead\<name>`, for this user only,
//! run only while they are logged on (`InteractiveToken`), with the least privilege, so no
//! administrator rights are needed. It is created from a task file with `schtasks /Create /XML`
//! (the Task Scheduler's own command, on every Windows; its COM interface would need bindings
//! this workspace does not have), started again after a failure, never stopped for running long,
//! and started again by restarting it (`schtasks /End`, then `/Run`).
//!
//! A task has no environment of its own, so the service's name reaches the server as the hidden
//! arguments `--service-name <name>` (and `--service-runtime` for a test task) at the end of the
//! command line; the server reads them as it reads `ZEROHEAD_SERVICE_NAME` elsewhere. They also
//! tell the service's process apart from every other `zerohead`: the main process is found
//! through `sysinfo` by them, and the task file says nothing about processes. The server writes
//! its output to `<data dir>\logs\<name>.log` and lets go of the console the task gave it, so no
//! window stays open.
//!
//! The task file, the quoting, and the reading of `schtasks` and `netstat` are plain functions,
//! built and tested on every system; the rest runs only on Windows. Nothing reads words the
//! system says in the owner's language.

use std::io;

use super::{HelperCommand, Service, ServiceCommand};

/// The task's path in the Task Scheduler.
pub(super) fn task_name(service: &Service) -> String {
    service.task_path()
}

/// The hidden arguments that name the service to the server.
fn service_args(service: &Service) -> Vec<String> {
    let mut args = vec!["--service-name".to_owned(), service.name.clone()];
    if service.runtime {
        args.push("--service-runtime".to_owned());
    }
    args
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what.to_owned())
}

/// One word of a command line, quoted the way Windows programs (and Rust's own `std::env::args`)
/// split them: in double quotes when it is empty or holds a space, a tab or a quote, with the
/// backslashes before a quote, and before the closing quote, doubled. No shell starts the task's
/// program, so `&`, `<` and `>` mean nothing. Refused: a control character, and a second `%`,
/// since the Task Scheduler expands `%NAME%` in a task's arguments and nothing escapes it.
pub(super) fn quote_arg(word: &str) -> io::Result<String> {
    if word.chars().any(char::is_control) {
        return Err(invalid(
            "a path or argument of the service holds a line break or another control character",
        ));
    }
    if word.matches('%').count() > 1 {
        return Err(invalid(
            "a path or argument of the service holds more than one '%', which the Task Scheduler would read as a variable",
        ));
    }
    if !word.is_empty() && !word.contains([' ', '\t', '"']) {
        return Ok(word.to_owned());
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in word.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            c => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    Ok(out)
}

/// Splits a command line into words as Windows programs do (the rules [`quote_arg`] writes for).
pub(super) fn split_args(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| *c == ' ' || *c == '\t').is_some() {}
        if chars.peek().is_none() {
            return words;
        }
        let mut word = String::new();
        let mut quoted = false;
        while let Some(&c) = chars.peek() {
            match c {
                ' ' | '\t' if !quoted => break,
                '\\' => {
                    let mut backslashes = 0;
                    while chars.next_if_eq(&'\\').is_some() {
                        backslashes += 1;
                    }
                    if chars.peek() == Some(&'"') {
                        word.push_str(&"\\".repeat(backslashes / 2));
                        if backslashes % 2 == 1 {
                            word.push('"');
                            chars.next();
                        }
                    } else {
                        word.push_str(&"\\".repeat(backslashes));
                    }
                }
                '"' => {
                    chars.next();
                    if quoted && chars.peek() == Some(&'"') {
                        // `""` inside quotes is one quote.
                        word.push('"');
                        chars.next();
                    } else {
                        quoted = !quoted;
                    }
                }
                c => {
                    word.push(c);
                    chars.next();
                }
            }
        }
        words.push(word);
    }
}

/// A word of the task as text, a verbatim drive path (`\\?\C:\...`, what `canonicalize` gives on
/// Windows) in its plain form.
fn text(word: &std::ffi::OsStr) -> io::Result<String> {
    let word = word
        .to_str()
        .ok_or_else(|| invalid("a path or argument of the service is not Unicode"))?;
    Ok(crate::platform::strip_verbatim(word)
        .unwrap_or(word)
        .to_owned())
}

fn escape(word: &str) -> String {
    word.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape(word: &str) -> String {
    word.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The task file. `user` is this user's SID: the task starts at their log-on and runs as them.
pub(super) fn task_xml(
    service: &Service,
    command: &ServiceCommand,
    user: &str,
) -> io::Result<String> {
    let mut args = command
        .args
        .iter()
        .map(|arg| text(arg))
        .collect::<io::Result<Vec<_>>>()?;
    args.extend(service_args(service));
    let trigger = if service.runtime {
        // A test task never starts by itself.
        String::new()
    } else {
        format!(
            "\n    <LogonTrigger>\n      <Enabled>true</Enabled>\n      <UserId>{}</UserId>\n    </LogonTrigger>\n  ",
            escape(user)
        )
    };
    // Never stopped for running long; started again after a failure, at most 5 times.
    let limits = "    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n    <Priority>5</Priority>\n    \
                  <RestartOnFailure>\n      <Interval>PT1M</Interval>\n      <Count>5</Count>\n    \
                  </RestartOnFailure>\n";
    xml(
        &trigger,
        limits,
        &text(command.program.as_os_str())?,
        &args,
        user,
    )
}

/// The update helper's own task, `\zerohead\<name>-update`: a task of its own so that it runs
/// outside the service's (ending a task ends every process it started, and a task's processes
/// may not leave it). No trigger: it runs when it is started. Never started again after a
/// failure (that would run `--finish` again), and stopped after an hour.
pub(super) fn helper_xml(command: &HelperCommand, user: &str) -> io::Result<String> {
    let args = command
        .args
        .iter()
        .map(|arg| text(arg))
        .collect::<io::Result<Vec<_>>>()?;
    let limits = "    <ExecutionTimeLimit>PT1H</ExecutionTimeLimit>\n    <Priority>5</Priority>\n";
    xml("", limits, &text(command.program.as_os_str())?, &args, user)
}

fn xml(
    trigger: &str,
    limits: &str,
    program: &str,
    args: &[String],
    user: &str,
) -> io::Result<String> {
    if program.chars().any(char::is_control) || program.contains('%') || program.contains('"') {
        return Err(invalid(
            "the program's path holds a '%', a quote or a control character",
        ));
    }
    let words = args
        .iter()
        .map(|arg| quote_arg(arg))
        .collect::<io::Result<Vec<_>>>()?;
    let arguments = words.join(" ");
    // Two arguments with one `%` each are a `%...%` span once they are joined.
    if arguments.matches('%').count() > 1 {
        return Err(invalid(
            "the service's arguments hold more than one '%', which the Task Scheduler would read as a variable",
        ));
    }
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>zerohead. Written by `zerohead service install`; `zerohead service uninstall` removes it.</Description>
  </RegistrationInfo>
  <Triggers>{trigger}</Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
{limits}  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{program}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        user = escape(user),
        program = escape(program),
        arguments = escape(&arguments),
    ))
}

/// What a task file this code wrote says.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct TaskDef {
    pub command: String,
    pub args: Vec<String>,
    pub enabled: bool,
}

/// The text of the first `<tag>…</tag>` after `from`.
fn element<'a>(xml: &'a str, from: usize, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml[from..].find(&open)? + from + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(&xml[start..end])
}

pub(super) fn parse_task(xml: &str) -> io::Result<TaskDef> {
    let bad = || io::Error::other("a scheduled task zerohead did not write");
    let exec = xml.find("<Exec>").ok_or_else(bad)?;
    let command = unescape(element(xml, exec, "Command").ok_or_else(bad)?.trim());
    let args = element(xml, exec, "Arguments")
        .map(|line| split_args(&unescape(line)))
        .unwrap_or_default();
    let settings = xml.find("<Settings>").ok_or_else(bad)?;
    let enabled = element(xml, settings, "Enabled").is_none_or(|word| word.trim() == "true");
    Ok(TaskDef {
        command,
        args,
        enabled,
    })
}

/// The task's arguments as `zerohead service install` gave them: without the hidden ones that
/// name the service.
pub(super) fn installed_words(service: &Service, def: TaskDef) -> Vec<String> {
    let mut words = def.args;
    let hidden = service_args(service);
    if words.ends_with(&hidden) {
        words.truncate(words.len() - hidden.len());
    }
    words
}

/// What `schtasks /Create /XML` reads: UTF-16, little-endian, with a byte order mark.
pub(super) fn utf16_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = vec![0xFF, 0xFE];
    bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    bytes
}

/// A command's output: UTF-16 (with or without a byte order mark) or UTF-8.
pub(super) fn decode_output(bytes: &[u8]) -> String {
    let utf16 = |bytes: &[u8]| {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return utf16(rest);
    }
    if bytes.len() >= 2 && bytes.len().is_multiple_of(2) && bytes[1] == 0 && bytes[0] != 0 {
        return utf16(bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// The processes `netstat -ano` shows listening on TCP `port`. The state column is in the owner's
/// language, so a listening socket is told by its foreign address, which is port 0 only then.
pub(super) fn listening_pids(netstat: &str, port: u16) -> Vec<u32> {
    let local = format!(":{port}");
    netstat
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.first() != Some(&"TCP") || fields.len() < 5 {
                return None;
            }
            let listening = fields[1].ends_with(&local) && fields[2].ends_with(":0");
            listening
                .then(|| fields[fields.len() - 1].parse().ok())
                .flatten()
        })
        .collect()
}

/// Whether a process's command line is this service's server: the program `zerohead`, with
/// `serve` and this service's hidden name.
pub(super) fn is_service_process(service: &Service, cmd: &[String]) -> bool {
    let program = cmd
        .first()
        .and_then(|first| first.rsplit(['\\', '/']).next())
        .unwrap_or_default()
        .to_ascii_lowercase();
    (program == "zerohead.exe" || program == "zerohead")
        && cmd.iter().any(|word| word == "serve")
        && cmd
            .windows(2)
            .any(|pair| pair[0] == "--service-name" && pair[1] == service.name)
}

/// Whether `sc.exe query Schedule` says the Task Scheduler service runs: its `STATE` line holds
/// the number 4 (`SERVICE_RUNNING`), whatever word follows it in the owner's language.
pub(super) fn scheduler_runs(text: &str) -> bool {
    text.lines().any(|line| {
        line.split_once(':').is_some_and(|(key, value)| {
            key.trim() == "STATE" && value.split_whitespace().next() == Some("4")
        })
    })
}

/// This user's SID from `whoami /user /fo csv /nh` (`"domain\user","S-1-5-…"`): the one field
/// that is never in the owner's language.
pub(super) fn sid_from_whoami(text: &str) -> Option<String> {
    text.split(',')
        .map(|field| field.trim().trim_matches('"'))
        .find(|field| {
            field.starts_with("S-1-")
                && field.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
        .map(str::to_owned)
}

#[cfg(windows)]
pub(super) use system::*;

#[cfg(windows)]
mod system {
    use std::io;
    use std::os::windows::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Output};
    use std::time::{Duration, Instant};

    use super::super::{HelperCommand, Installed, Service, ServiceCommand, ServiceState};
    use super::{
        decode_output, helper_xml, installed_words, is_service_process, listening_pids, parse_task,
        scheduler_runs, task_name, task_xml, utf16_with_bom,
    };

    /// No console window for the commands this code runs.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    fn run(program: &str, args: &[&str]) -> io::Result<Output> {
        Command::new(program)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    }

    fn schtasks(args: &[&str]) -> io::Result<Output> {
        run("schtasks", args)
    }

    /// Runs `schtasks <args>`; `Err` with what it said when it fails.
    fn schtasks_ok(args: &[&str]) -> io::Result<()> {
        let output = schtasks(args)?;
        if output.status.success() {
            return Ok(());
        }
        Err(io::Error::other(format!(
            "`schtasks {}` failed: {}",
            args.join(" "),
            decode_output(&output.stderr).trim()
        )))
    }

    fn helper_task(service: &Service) -> String {
        format!("{}-update", task_name(service))
    }

    /// This user's SID, asked once.
    pub(crate) fn user_sid() -> io::Result<String> {
        static SID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        if let Some(sid) = SID.get() {
            return Ok(sid.clone());
        }
        let output = run("whoami", &["/user", "/fo", "csv", "/nh"])?;
        let sid = super::sid_from_whoami(&decode_output(&output.stdout))
            .ok_or_else(|| io::Error::other("could not tell which user this is (whoami /user)"))?;
        Ok(SID.get_or_init(|| sid).clone())
    }

    /// `Err` with a sentence when the Task Scheduler service does not run (or cannot be asked).
    fn manager() -> Result<(), String> {
        match run("sc.exe", &["query", "Schedule"]) {
            Ok(output) if scheduler_runs(&decode_output(&output.stdout)) => Ok(()),
            Ok(_) => Err("the Task Scheduler service is not running".to_owned()),
            Err(error) => Err(format!("the Task Scheduler could not be asked ({error})")),
        }
    }

    /// Whether the task exists. `Err` only when `schtasks` cannot be started.
    fn exists(name: &str) -> io::Result<bool> {
        Ok(schtasks(&["/Query", "/TN", name])?.status.success())
    }

    /// The task as Windows exports it, read without loss whatever the console's code page: the
    /// UTF-8 bytes of PowerShell's `Export-ScheduledTask`, written as hex. (`schtasks /Query
    /// /XML` writes the console's code page, which loses a name like `Zoë` in a path.)
    fn exported(service: &Service) -> io::Result<Option<String>> {
        if !exists(&task_name(service))? {
            return Ok(None);
        }
        // The name is ASCII letters, digits, `-` and `_` (`Service::new`), so it needs no quoting.
        let script = format!(
            "$t = Export-ScheduledTask -TaskPath '\\zerohead\\' -TaskName '{}'; \
             [BitConverter]::ToString([Text.Encoding]::UTF8.GetBytes($t))",
            service.name
        );
        let output = run(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", &script],
        )?;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "could not read the task {}: {}",
                task_name(service),
                decode_output(&output.stderr).trim()
            )));
        }
        let hex: String = String::from_utf8_lossy(&output.stdout)
            .chars()
            .filter(char::is_ascii_hexdigit)
            .collect();
        let bytes = (0..hex.len() / 2)
            .map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16))
            .collect::<Result<Vec<u8>, _>>()
            .map_err(|_| io::Error::other("an unreadable task export"))?;
        Ok(Some(String::from_utf8_lossy(&bytes).into_owned()))
    }

    /// Writes a task file and creates (or replaces) the task from it.
    fn create(name: &str, xml: &str) -> io::Result<()> {
        let file = std::env::temp_dir().join(format!(
            "zerohead-{}-{}.xml",
            name.trim_start_matches('\\').replace('\\', "-"),
            std::process::id()
        ));
        std::fs::write(&file, utf16_with_bom(xml))?;
        let path = file.to_string_lossy().into_owned();
        let created = schtasks_ok(&["/Create", "/TN", name, "/XML", &path, "/F"]);
        let _ = std::fs::remove_file(&file);
        created
    }

    fn wait_until_stopped(service: &Service) -> io::Result<()> {
        let started = Instant::now();
        while main_pid(service)? != 0 {
            if started.elapsed() > Duration::from_secs(60) {
                return Err(io::Error::other(format!(
                    "the task {} did not stop within 60 seconds",
                    task_name(service)
                )));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    }

    pub(in super::super) fn install(
        service: &Service,
        command: &ServiceCommand,
    ) -> io::Result<Installed> {
        if let Err(reason) = manager() {
            return Ok(Installed::NoManager { reason });
        }
        let name = task_name(service);
        let xml = task_xml(service, command, &user_sid()?)?;
        if let Some(log) = &command.log
            && let Some(dir) = log.parent()
        {
            std::fs::create_dir_all(dir)?;
        }
        create(&name, &xml)?;
        let started = stop(service).and_then(|()| schtasks_ok(&["/Run", "/TN", &name]));
        if let Err(error) = started {
            return Err(io::Error::other(format!(
                "the task {name} is created, but it did not start: {error}. Running `zerohead service install` again repairs it"
            )));
        }
        Ok(Installed::Started {
            unit: PathBuf::from(name),
        })
    }

    pub(in super::super) fn uninstall(service: &Service) -> io::Result<Option<PathBuf>> {
        let name = task_name(service);
        let helper = helper_task(service);
        if exists(&helper)? {
            let _ = schtasks(&["/End", "/TN", &helper]);
            schtasks_ok(&["/Delete", "/TN", &helper, "/F"])?;
        }
        let present = exists(&name)?;
        // Stop it even when the task is gone already.
        let _ = schtasks(&["/End", "/TN", &name]);
        if present {
            schtasks_ok(&["/Delete", "/TN", &name, "/F"])?;
        }
        // The folder goes once it is empty (it fails, and is kept, while another task is in it).
        let _ = run(
            "powershell.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "$s = New-Object -ComObject Schedule.Service; $s.Connect(); \
                 $f = $s.GetFolder('\\zerohead'); \
                 if ($f.GetTasks(1).Count -eq 0 -and $f.GetFolders(0).Count -eq 0) { $s.GetFolder('\\').DeleteFolder('zerohead', 0) }",
            ],
        );
        Ok(present.then(|| PathBuf::from(name)))
    }

    pub(in super::super) fn state(service: &Service) -> io::Result<ServiceState> {
        let name = task_name(service);
        let output = match schtasks(&["/Query", "/TN", &name, "/XML"]) {
            Ok(output) => output,
            Err(error) => {
                return Ok(ServiceState::NoManager {
                    unit: PathBuf::from(name),
                    reason: format!("the Task Scheduler could not be asked ({error})"),
                });
            }
        };
        if !output.status.success() {
            // Not there, unless the Task Scheduler itself did not answer.
            return Ok(match manager() {
                Ok(()) => ServiceState::NotInstalled,
                Err(reason) => ServiceState::NoManager {
                    unit: PathBuf::from(name),
                    reason,
                },
            });
        }
        // Only `<Enabled>` is read from this answer: it is ASCII in any code page.
        let enabled = parse_task(&decode_output(&output.stdout)).is_ok_and(|def| def.enabled);
        Ok(ServiceState::Installed {
            unit: PathBuf::from(name),
            active: if main_pid(service)? != 0 {
                "active"
            } else {
                "inactive"
            }
            .to_owned(),
            enabled: if enabled { "enabled" } else { "disabled" }.to_owned(),
        })
    }

    pub(in super::super) fn installed_args(service: &Service) -> io::Result<Option<Vec<String>>> {
        let Some(xml) = exported(service)? else {
            return Ok(None);
        };
        let def = parse_task(&xml)
            .map_err(|error| io::Error::other(format!("{}: {error}", task_name(service))))?;
        Ok(Some(installed_words(service, def)))
    }

    pub(in super::super) fn main_pid(service: &Service) -> io::Result<u32> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
        let mut system = System::new().map_err(io::Error::other)?;
        system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .without_tasks()
                .with_cmd(UpdateKind::Always),
        );
        Ok(system
            .processes()
            .values()
            .filter(|process| {
                let cmd: Vec<String> = process
                    .cmd()
                    .iter()
                    .map(|word| word.to_string_lossy().into_owned())
                    .collect();
                is_service_process(service, &cmd)
            })
            .min_by_key(|process| process.start_time())
            .map(|process| process.pid().as_u32())
            .unwrap_or(0))
    }

    pub(in super::super) fn listens_on(service: &Service, port: u16) -> io::Result<bool> {
        let pid = main_pid(service).unwrap_or(0);
        if pid == 0 {
            return Ok(false);
        }
        for protocol in ["TCP", "TCPv6"] {
            let output = run("netstat", &["-ano", "-p", protocol])?;
            if listening_pids(&decode_output(&output.stdout), port).contains(&pid) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(in super::super) fn stop(service: &Service) -> io::Result<()> {
        let name = task_name(service);
        if !exists(&name)? {
            return Ok(());
        }
        // Ends the task's processes (agents' included), then waits until they are gone. Asked
        // even when no process runs (it then succeeds, tried on Windows 11), and its answer is
        // checked rather than waited out.
        schtasks_ok(&["/End", "/TN", &name])?;
        wait_until_stopped(service)
    }

    pub(in super::super) fn restart(service: &Service) -> io::Result<()> {
        stop(service)?;
        schtasks_ok(&["/Run", "/TN", &task_name(service)])
    }

    pub(in super::super) fn reset_failed(_: &Service) -> io::Result<()> {
        Ok(())
    }

    pub(in super::super) fn start_helper(
        service: &Service,
        command: &HelperCommand,
    ) -> io::Result<()> {
        let name = helper_task(service);
        let xml = helper_xml(command, &user_sid()?)?;
        if let Some(log) = &command.log
            && let Some(dir) = log.parent()
        {
            std::fs::create_dir_all(dir)?;
        }
        if exists(&name)? {
            let _ = schtasks(&["/End", "/TN", &name]);
        }
        create(&name, &xml)?;
        let started = schtasks_ok(&["/Run", "/TN", &name]);
        if started.is_err() {
            let _ = schtasks(&["/Delete", "/TN", &name, "/F"]);
        }
        started
    }

    /// Ends the helper's task and deletes it: the server gave up on it.
    pub(in super::super) fn stop_helper(service: &Service) -> io::Result<()> {
        let name = helper_task(service);
        if !exists(&name)? {
            return Ok(());
        }
        // `/End` ends the task's processes, and succeeds on a task that is not running (tried on
        // Windows 11).
        schtasks_ok(&["/End", "/TN", &name])?;
        schtasks_ok(&["/Delete", "/TN", &name, "/F"])
    }

    /// Deletes the helper's task without ending it: the helper itself calls this last, and a
    /// task's process outlives the deletion of its task (tried on Windows 11).
    pub(crate) fn forget_helper(service: &Service) -> io::Result<()> {
        let name = helper_task(service);
        if !exists(&name)? {
            return Ok(());
        }
        schtasks_ok(&["/Delete", "/TN", &name, "/F"])
    }

    pub(in super::super) fn lingers() -> Option<bool> {
        None
    }

    /// Sends this process's output to `log` and lets go of the console window the Task Scheduler
    /// opened for it. A log over 10 MB is moved to `<log>.old` first (one kept).
    #[allow(unsafe_code)]
    pub(crate) fn write_output_to(log: &Path) -> io::Result<()> {
        use std::os::windows::io::IntoRawHandle as _;
        use windows_sys::Win32::System::Console::{
            FreeConsole, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
        };
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if std::fs::metadata(log).is_ok_and(|meta| meta.len() > 10 * 1024 * 1024) {
            let _ = std::fs::rename(log, log.with_extension("log.old"));
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)?;
        // The handle stays open for the life of the process: it is standard output now.
        let handle = file.into_raw_handle();
        // SAFETY: `handle` is a valid, open file handle that is never closed; SetStdHandle and
        // FreeConsole take no pointers from Rust and change only this process's standard handles
        // and console attachment. Rust's standard output asks for the handle on every write.
        unsafe {
            if SetStdHandle(STD_OUTPUT_HANDLE, handle as _) == 0
                || SetStdHandle(STD_ERROR_HANDLE, handle as _) == 0
            {
                return Err(io::Error::last_os_error());
            }
            FreeConsole();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::*;

    const USER: &str = "S-1-5-21-1-2-3-1001";

    fn command(args: &[&str]) -> ServiceCommand {
        ServiceCommand {
            program: PathBuf::from(r"C:\Users\A B\AppData\Local\Programs\zerohead\zerohead.exe"),
            args: args.iter().map(OsString::from).collect(),
            path: Some(OsString::from(r"C:\Windows;C:\Users\A B\bin")),
            log: None,
        }
    }

    #[test]
    fn an_argument_is_quoted_as_windows_programs_split_them() {
        assert_eq!(quote_arg("serve").unwrap(), "serve");
        assert_eq!(quote_arg("").unwrap(), "\"\"");
        assert_eq!(quote_arg(r"C:\A B\x").unwrap(), r#""C:\A B\x""#);
        assert_eq!(quote_arg(r"C:\A B\").unwrap(), r#""C:\A B\\""#);
        assert_eq!(quote_arg(r#"say "hi""#).unwrap(), r#""say \"hi\"""#);
        assert_eq!(quote_arg(r#"a\"b"#).unwrap(), r#""a\\\"b""#);
        // Not special to a program started without a shell, which is how a task starts it.
        assert_eq!(quote_arg("R&D").unwrap(), "R&D");
        assert_eq!(quote_arg("100%").unwrap(), "100%");
    }

    #[test]
    fn what_the_task_scheduler_would_change_or_cannot_carry_is_refused() {
        // The Task Scheduler expands `%NAME%` in a task's arguments, and nothing escapes it.
        for bad in ["%USERPROFILE%", r"C:\100%\%x", "a\nb", "a\u{1}b"] {
            let error = quote_arg(bad).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
    }

    #[test]
    fn quoted_arguments_split_back_into_the_same_words() {
        let words = [
            "serve",
            "",
            r"C:\A B\x",
            r"C:\A B\",
            r#"say "hi""#,
            r#"a\"b"#,
            r"\\server\share\",
            "R&D <x> 'y'",
            "100%",
            "Zoë",
        ];
        let line: Vec<String> = words.iter().map(|w| quote_arg(w).unwrap()).collect();
        assert_eq!(split_args(&line.join(" ")), words.map(String::from));
        assert_eq!(split_args("  a   b\t\"c d\" "), ["a", "b", "c d"]);
    }

    #[test]
    fn the_task_runs_the_program_at_log_on_with_its_arguments_and_name() {
        let service = Service::new("zerohead", false).unwrap();
        let xml = task_xml(
            &service,
            &command(&["--home", r"C:\d & <e>", "serve"]),
            USER,
        )
        .unwrap();
        assert!(
            xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-16\"?>"),
            "{xml}"
        );
        assert_eq!(task_name(&service), r"\zerohead\zerohead");
        assert!(xml.contains("<LogonTrigger>"), "{xml}");
        assert!(xml.contains(&format!("<UserId>{USER}</UserId>")), "{xml}");
        assert!(
            xml.contains("<LogonType>InteractiveToken</LogonType>"),
            "{xml}"
        );
        assert!(xml.contains("<RunLevel>LeastPrivilege</RunLevel>"), "{xml}");
        assert!(
            xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"),
            "{xml}"
        );
        assert!(xml.contains("<RestartOnFailure>"), "{xml}");
        assert!(
            xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"),
            "{xml}"
        );
        assert!(
            xml.contains("<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"),
            "{xml}"
        );
        assert!(
            xml.contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>"),
            "{xml}"
        );
        assert!(
            xml.contains(
                r"<Command>C:\Users\A B\AppData\Local\Programs\zerohead\zerohead.exe</Command>"
            ),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<Arguments>--home "C:\d &amp; &lt;e&gt;" serve --service-name zerohead</Arguments>"#),
            "{xml}"
        );
    }

    /// A test task has no log-on trigger, so it never starts by itself, and says it is a test
    /// task, so an update writes it back the same way.
    #[test]
    fn a_runtime_task_has_no_trigger_and_says_so() {
        let service = Service::new("zerohead-test-1", true).unwrap();
        let xml = task_xml(&service, &command(&["serve"]), USER).unwrap();
        assert!(!xml.contains("<LogonTrigger>"), "{xml}");
        assert!(
            xml.contains(
                "<Arguments>serve --service-name zerohead-test-1 --service-runtime</Arguments>"
            ),
            "{xml}"
        );
    }

    #[test]
    fn the_task_reads_back_its_own_arguments_without_the_name() {
        let args = [
            "--home",
            r#"C:\data\100% & "q" <t> Zoë\"#,
            "--port",
            "5000",
            "serve",
            "--no-pairing-code",
        ];
        for runtime in [false, true] {
            let service = Service::new("zerohead", runtime).unwrap();
            let xml = task_xml(&service, &command(&args), USER).unwrap();
            let def = parse_task(&xml).unwrap();
            assert_eq!(
                def.command,
                r"C:\Users\A B\AppData\Local\Programs\zerohead\zerohead.exe"
            );
            assert!(def.enabled);
            assert_eq!(installed_words(&service, def), args.map(String::from));
        }
        assert!(parse_task("<Task><Actions></Actions></Task>").is_err());
    }

    #[test]
    fn the_helpers_task_runs_once_and_is_never_started_again() {
        let xml = helper_xml(
            &HelperCommand {
                program: PathBuf::from(r"C:\P\zerohead\.zerohead.previous.exe"),
                args: [
                    "update",
                    "--finish",
                    "--service",
                    "zerohead",
                    "--home",
                    r"C:\d e",
                ]
                .map(OsString::from)
                .to_vec(),
                env: vec![],
                log: None,
            },
            USER,
        )
        .unwrap();
        assert!(!xml.contains("<LogonTrigger>"), "{xml}");
        assert!(
            !xml.contains("<RestartOnFailure>"),
            "a helper started again would run --finish again: {xml}"
        );
        assert!(
            xml.contains("<ExecutionTimeLimit>PT1H</ExecutionTimeLimit>"),
            "{xml}"
        );
        assert!(
            xml.contains(r"<Command>C:\P\zerohead\.zerohead.previous.exe</Command>"),
            "{xml}"
        );
        assert!(
            xml.contains(
                r#"<Arguments>update --finish --service zerohead --home "C:\d e"</Arguments>"#
            ),
            "{xml}"
        );
    }

    /// `std::fs::canonicalize` gives a verbatim path on Windows; the task gets the plain form in
    /// its command and its arguments, and a network path is kept as it is.
    #[test]
    fn a_verbatim_path_reaches_the_task_in_its_plain_form() {
        let service = Service::new("zerohead", false).unwrap();
        let mut verbatim = command(&["--home", r"\\?\C:\Users\A B\data", "serve"]);
        verbatim.program = PathBuf::from(r"\\?\C:\Users\A B\zerohead.exe");
        let xml = task_xml(&service, &verbatim, USER).unwrap();
        assert!(
            xml.contains(r"<Command>C:\Users\A B\zerohead.exe</Command>"),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<Arguments>--home "C:\Users\A B\data" serve"#),
            "{xml}"
        );
        let helper = helper_xml(
            &HelperCommand {
                program: PathBuf::from(r"\\?\C:\P\.zerohead.previous.exe"),
                args: ["--home", r"\\?\UNC\server\share\d"]
                    .map(OsString::from)
                    .to_vec(),
                env: vec![],
                log: None,
            },
            USER,
        )
        .unwrap();
        assert!(
            helper.contains(r"<Command>C:\P\.zerohead.previous.exe</Command>"),
            "{helper}"
        );
        assert!(
            helper.contains(r"<Arguments>--home \\?\UNC\server\share\d</Arguments>"),
            "{helper}"
        );
    }

    /// Two arguments with one `%` each would make a `%...%` span once joined in `<Arguments>`,
    /// which the Task Scheduler expands; and the program's path may hold no `%`, quote or control
    /// character at all.
    #[test]
    fn a_percent_span_across_arguments_and_an_odd_program_path_are_refused() {
        let service = Service::new("zerohead", false).unwrap();
        let error = task_xml(&service, &command(&["--home", "a%", "PATH%"]), USER).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(task_xml(&service, &command(&["--home", "100%"]), USER).is_ok());
        for bad in [
            r"C:\100%\zerohead.exe",
            r#"C:\a"b\zerohead.exe"#,
            "C:\\a\nb.exe",
        ] {
            let mut odd = command(&["serve"]);
            odd.program = PathBuf::from(bad);
            let error = task_xml(&service, &odd, USER).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
    }

    #[test]
    fn whether_the_task_scheduler_runs_is_read_from_its_state_number() {
        let running = "\r\nSERVICE_NAME: Schedule \r\n        TYPE               : 20  WIN32_SHARE_PROCESS  \r\n        STATE              : 4  RUNNING \r\n        WIN32_EXIT_CODE    : 0  (0x0)\r\n";
        assert!(scheduler_runs(running));
        let stopped = "        TYPE               : 20  WIN32_SHARE_PROCESS\r\n        STATE              : 1  STOPPED\r\n        WIN32_EXIT_CODE    : 4  (0x4)\r\n";
        assert!(!scheduler_runs(stopped));
        assert!(!scheduler_runs("[SC] OpenService FAILED 5:\r\n"));
        assert!(!scheduler_runs("        STATE              : 40  ODD\r\n"));
    }

    #[test]
    fn a_disabled_task_is_read_as_disabled() {
        let service = Service::new("zerohead", false).unwrap();
        let xml = task_xml(&service, &command(&["serve"]), USER)
            .unwrap()
            .replace(
                "<Enabled>true</Enabled>\n    <Hidden>",
                "<Enabled>false</Enabled>\n    <Hidden>",
            );
        assert!(!parse_task(&xml).unwrap().enabled);
    }

    #[test]
    fn task_files_are_utf16_with_a_bom_and_its_answers_are_read_either_way() {
        let bytes = utf16_with_bom("<a>Zoë</a>");
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        assert_eq!(decode_output(&bytes), "<a>Zoë</a>");
        assert_eq!(decode_output("<a>Zoë</a>".as_bytes()), "<a>Zoë</a>");
        let no_bom: Vec<u8> = "<a>x</a>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_output(&no_bom), "<a>x</a>");
    }

    #[test]
    fn a_listening_socket_is_found_by_port_and_process_whatever_the_language() {
        let netstat = "
Active Connections

  Proto  Local Address          Foreign Address        State           PID
  TCP    127.0.0.1:5000         0.0.0.0:0              LISTENING       4242
  TCP    127.0.0.1:5000         127.0.0.1:61000        ESTABLISHED     4242
  TCP    127.0.0.1:61000        127.0.0.1:5000         HERGESTELLT     999
  TCP    0.0.0.0:15000          0.0.0.0:0              ABHÖREN         777
  TCP    [::1]:5000             [::]:0                 LISTENING       4343
  UDP    0.0.0.0:5000           *:*                                    555
";
        assert_eq!(listening_pids(netstat, 5000), vec![4242, 4343]);
        assert_eq!(listening_pids(netstat, 15000), vec![777]);
        assert!(listening_pids(netstat, 4747).is_empty());
    }

    #[test]
    fn the_users_sid_is_read_from_whoami() {
        assert_eq!(
            sid_from_whoami("\"pc\\Zoë\",\"S-1-5-21-1-2-3-1001\"\r\n").as_deref(),
            Some("S-1-5-21-1-2-3-1001")
        );
        assert_eq!(sid_from_whoami("ERROR: no"), None);
    }

    #[test]
    fn the_service_process_is_known_by_its_hidden_name() {
        let service = Service::new("zerohead", false).unwrap();
        let words = |line: &[&str]| line.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert!(is_service_process(
            &service,
            &words(&[
                "zerohead.exe",
                "--home",
                "x",
                "serve",
                "--service-name",
                "zerohead"
            ])
        ));
        assert!(!is_service_process(
            &service,
            &words(&["zerohead.exe", "serve", "--service-name", "zerohead-test"])
        ));
        assert!(!is_service_process(
            &service,
            &words(&[
                "zerohead.exe",
                "update",
                "--finish",
                "--service",
                "zerohead"
            ])
        ));
        assert!(!is_service_process(
            &service,
            &words(&["zerohead.exe", "serve"])
        ));
        // The program itself is zerohead, wherever it is and however Windows spells it.
        assert!(is_service_process(
            &service,
            &words(&[
                r"C:\Users\A B\Programs\zerohead\ZEROHEAD.EXE",
                "serve",
                "--service-name",
                "zerohead"
            ])
        ));
        assert!(!is_service_process(
            &service,
            &words(&["other.exe", "serve", "--service-name", "zerohead"])
        ));
        assert!(!is_service_process(&service, &[]));
    }
}
