//! macOS: a LaunchAgent (`plan/19` §3), `~/Library/LaunchAgents/app.zerohead.<name>.plist`,
//! loaded into the user's GUI domain with `launchctl bootstrap gui/<uid>`. It starts at load and
//! at login (`RunAtLoad`), is started again only when it fails (`KeepAlive` with
//! `SuccessfulExit = false`), and writes its output to the data folder's `logs/`. Restart is
//! `launchctl kickstart -k`, the state and the main process `launchctl print`.
//!
//! The text of the plists and the reading of `launchctl print` are plain functions, built and
//! tested on every system; the rest runs only on macOS.

use std::ffi::OsStr;
use std::io;

use super::{HelperCommand, Service, ServiceCommand};

/// The LaunchAgent's label.
pub(super) fn label(service: &Service) -> String {
    service.launchd_label()
}

/// The helper's one-off job.
pub(super) fn helper_label(service: &Service) -> String {
    format!("{}.update", label(service))
}

/// The plist of the service. `home` is the HOME a test service was installed under, written in
/// so its update helper finds the plist again (launchd gives a job the user's real HOME).
pub(super) fn plist_text(
    service: &Service,
    command: &ServiceCommand,
    home: Option<&str>,
) -> io::Result<String> {
    let mut env: Vec<(String, String)> = Vec::new();
    if let Some(path) = &command.path {
        env.push(("PATH".into(), text(path)?));
    }
    // Which service this is, so the server can ask launchd whether it is the job's main process
    // (`plan/10` §4).
    env.push(("ZEROHEAD_SERVICE_NAME".into(), service.name.clone()));
    if service.runtime {
        env.push(("ZEROHEAD_SERVICE_RUNTIME".into(), "1".into()));
        if let Some(home) = home {
            env.push(("HOME".into(), home.to_owned()));
        }
    }
    let mut out = head(&label(service), command.program.as_os_str(), &command.args)?;
    environment(&mut out, &env)?;
    out.push_str("\t<key>RunAtLoad</key>\n\t<true/>\n");
    out.push_str(
        "\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n",
    );
    // At most one start in 10 seconds when it keeps failing; 60 seconds to stop, as Ctrl-C.
    out.push_str("\t<key>ThrottleInterval</key>\n\t<integer>10</integer>\n");
    out.push_str("\t<key>ExitTimeOut</key>\n\t<integer>60</integer>\n");
    if let Some(log) = &command.log {
        logs(&mut out, log.as_os_str())?;
    }
    out.push_str("</dict>\n</plist>\n");
    Ok(out)
}

/// The plist of the update helper: run once when loaded, never kept alive (a job launchd starts
/// again would run `--finish` again). A test service's helper also gets `home`, the HOME its
/// plist lives under, as the service itself does.
pub(super) fn helper_plist_text(
    service: &Service,
    command: &HelperCommand,
    home: Option<&str>,
) -> io::Result<String> {
    let mut env = command
        .env
        .iter()
        .map(|(name, value)| Ok((name.clone(), text(value)?)))
        .collect::<io::Result<Vec<_>>>()?;
    if service.runtime
        && let Some(home) = home
    {
        env.push(("HOME".into(), home.to_owned()));
    }
    let mut out = head(
        &helper_label(service),
        command.program.as_os_str(),
        &command.args,
    )?;
    environment(&mut out, &env)?;
    out.push_str("\t<key>RunAtLoad</key>\n\t<true/>\n");
    if let Some(log) = &command.log {
        logs(&mut out, log.as_os_str())?;
    }
    out.push_str("</dict>\n</plist>\n");
    Ok(out)
}

fn head(label: &str, program: &OsStr, args: &[std::ffi::OsString]) -> io::Result<String> {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <!-- Written by `zerohead service install`; `zerohead service uninstall` removes it. -->\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    out.push_str(&format!(
        "\t<key>Label</key>\n\t<string>{}</string>\n",
        escape(label)?
    ));
    out.push_str("\t<key>ProgramArguments</key>\n\t<array>\n");
    for word in std::iter::once(program).chain(args.iter().map(|a| a.as_os_str())) {
        out.push_str(&format!("\t\t<string>{}</string>\n", escape(&text(word)?)?));
    }
    out.push_str("\t</array>\n");
    Ok(out)
}

fn environment(out: &mut String, env: &[(String, String)]) -> io::Result<()> {
    if env.is_empty() {
        return Ok(());
    }
    out.push_str("\t<key>EnvironmentVariables</key>\n\t<dict>\n");
    for (name, value) in env {
        out.push_str(&format!(
            "\t\t<key>{}</key>\n\t\t<string>{}</string>\n",
            escape(name)?,
            escape(value)?
        ));
    }
    out.push_str("\t</dict>\n");
    Ok(())
}

fn logs(out: &mut String, log: &OsStr) -> io::Result<()> {
    let log = escape(&text(log)?)?;
    out.push_str(&format!(
        "\t<key>StandardOutPath</key>\n\t<string>{log}</string>\n"
    ));
    out.push_str(&format!(
        "\t<key>StandardErrorPath</key>\n\t<string>{log}</string>\n"
    ));
    Ok(())
}

fn text(word: &OsStr) -> io::Result<String> {
    word.to_str().map(str::to_owned).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a path or argument of the service is not UTF-8",
        )
    })
}

/// XML text: `&`, `<` and `>` escaped. A control character (a line break included) is refused:
/// a plist cannot carry most of them, and none belongs in a path or an argument.
fn escape(word: &str) -> io::Result<String> {
    if word.chars().any(char::is_control) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a path or argument of the service holds a line break or another control character",
        ));
    }
    Ok(word
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;"))
}

fn unescape(word: &str) -> String {
    word.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The words of `ProgramArguments` in a plist this code wrote.
pub(super) fn plist_arguments(text: &str) -> io::Result<Vec<String>> {
    let bad = || io::Error::other("a LaunchAgent plist zerohead did not write");
    let at = text.find("<key>ProgramArguments</key>").ok_or_else(bad)?;
    let rest = &text[at..];
    let open = rest.find("<array>").ok_or_else(bad)?;
    let close = rest.find("</array>").ok_or_else(bad)?;
    if close < open {
        return Err(bad());
    }
    let mut array = &rest[open + "<array>".len()..close];
    let mut words = Vec::new();
    while let Some(start) = array.find("<string>") {
        let after = &array[start + "<string>".len()..];
        let end = after.find("</string>").ok_or_else(bad)?;
        words.push(unescape(&after[..end]));
        array = &after[end + "</string>".len()..];
    }
    if words.is_empty() {
        return Err(bad());
    }
    Ok(words)
}

/// What `launchctl print gui/<uid>/<label>` says of a job: whether it runs and its process id
/// (0 for none). Only the job's own lines count (one tab in), not those of a nested block.
pub(super) fn parse_print(text: &str) -> (bool, u32) {
    let mut running = false;
    let mut pid = 0;
    for line in text.lines() {
        let Some(line) = line.strip_prefix('\t') else {
            continue;
        };
        if line.starts_with('\t') {
            continue;
        }
        if let Some(value) = line.strip_prefix("state = ") {
            running = value.trim() == "running";
        } else if let Some(value) = line.strip_prefix("pid = ") {
            pid = value.trim().parse().unwrap_or(0);
        }
    }
    (running, if running { pid } else { 0 })
}

#[cfg(target_os = "macos")]
pub(super) use system::*;

#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::super::{HelperCommand, Installed, Service, ServiceCommand, ServiceState};
    use super::{helper_label, helper_plist_text, label, parse_print, plist_arguments, plist_text};

    /// `gui/<uid>`: the logged-in user's own domain.
    fn domain() -> io::Result<String> {
        Ok(format!("gui/{}", crate::platform::current_uid()?))
    }

    fn target(label: &str) -> io::Result<String> {
        Ok(format!("{}/{label}", domain()?))
    }

    fn plist_path(service: &Service) -> io::Result<PathBuf> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is not set"))?;
        Ok(home
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{}.plist", label(service))))
    }

    /// Runs `launchctl <args>`; `Err` with what it said when it fails.
    fn launchctl(args: &[&str]) -> io::Result<String> {
        let output = Command::new("launchctl").args(args).output()?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        Err(io::Error::other(format!(
            "`launchctl {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }

    /// `Some(print)` while launchd has the job loaded.
    fn print(label: &str) -> io::Result<Option<String>> {
        let output = Command::new("launchctl")
            .args(["print", &target(label)?])
            .output()?;
        Ok(output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned()))
    }

    /// Unloads a job (stopping it: SIGTERM, then SIGKILL after its `ExitTimeOut`) and waits until
    /// launchd no longer has it. Not loaded is unloaded.
    fn bootout(label: &str) -> io::Result<()> {
        if print(label)?.is_none() {
            return Ok(());
        }
        let said = launchctl(&["bootout", &target(label)?]);
        let started = Instant::now();
        while print(label)?.is_some() {
            if started.elapsed() > Duration::from_secs(90) {
                return Err(said.err().unwrap_or_else(|| {
                    io::Error::other(format!("launchd still has {label} after 90 seconds"))
                }));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    fn bootstrap(plist: &Path) -> io::Result<()> {
        let path = plist.to_string_lossy();
        launchctl(&["bootstrap", &domain()?, &path]).map(drop)
    }

    /// `Err` with a sentence when launchd cannot be asked, or when this user has no GUI domain
    /// to load a LaunchAgent into (signed in only over SSH, say).
    fn manager() -> Result<(), String> {
        let domain =
            domain().map_err(|error| format!("could not tell which user this is ({error})"))?;
        match Command::new("launchctl").args(["print", &domain]).output() {
            Ok(output) if output.status.success() => Ok(()),
            Ok(_) => Err(format!(
                "this user has no desktop session ({domain}) for a LaunchAgent to run in; sign in on the Mac itself"
            )),
            Err(error) => Err(format!("launchctl could not be started: {error}")),
        }
    }

    fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
        let dir = path.parent().expect("a plist has a folder");
        std::fs::create_dir_all(dir)?;
        let partial = dir.join(format!(
            ".{}.partial",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
        std::fs::write(&partial, text)?;
        std::fs::rename(&partial, path)
    }

    pub(in super::super) fn install(
        service: &Service,
        command: &ServiceCommand,
    ) -> io::Result<Installed> {
        if let Err(reason) = manager() {
            return Ok(Installed::NoManager { reason });
        }
        let home = std::env::var("HOME").ok();
        let text = plist_text(service, command, home.as_deref())?;
        let plist = plist_path(service)?;
        if let Some(log) = &command.log
            && let Some(dir) = log.parent()
        {
            std::fs::create_dir_all(dir)?;
        }
        write_atomically(&plist, &text)?;
        let started = bootout(&label(service)).and_then(|()| bootstrap(&plist));
        if let Err(error) = started {
            return Err(io::Error::other(format!(
                "the service file {} is written, but the service did not start: {error}. Running `zerohead service install` again repairs it",
                plist.display()
            )));
        }
        Ok(Installed::Started { unit: plist })
    }

    pub(in super::super) fn uninstall(service: &Service) -> io::Result<Option<PathBuf>> {
        let plist = plist_path(service)?;
        if manager().is_ok() {
            // Stop it even when the file is gone already.
            bootout(&label(service))?;
            // The helper of an earlier update stays loaded once it has ended.
            let _ = bootout(&helper_label(service));
        }
        if !plist.exists() {
            return Ok(None);
        }
        std::fs::remove_file(&plist)?;
        Ok(Some(plist))
    }

    pub(in super::super) fn state(service: &Service) -> io::Result<ServiceState> {
        let unit = plist_path(service)?;
        if !unit.exists() {
            return Ok(ServiceState::NotInstalled);
        }
        if let Err(reason) = manager() {
            return Ok(ServiceState::NoManager { unit, reason });
        }
        Ok(match print(&label(service))? {
            Some(text) => ServiceState::Installed {
                unit,
                active: if parse_print(&text).0 {
                    "active"
                } else {
                    "inactive"
                }
                .to_owned(),
                enabled: "loaded".to_owned(),
            },
            None => ServiceState::Installed {
                unit,
                active: "inactive".to_owned(),
                enabled: "not loaded".to_owned(),
            },
        })
    }

    pub(in super::super) fn installed_args(service: &Service) -> io::Result<Option<Vec<String>>> {
        let plist = plist_path(service)?;
        let text = match std::fs::read_to_string(&plist) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut words = plist_arguments(&text)
            .map_err(|error| io::Error::other(format!("{}: {error}", plist.display())))?;
        words.remove(0);
        Ok(Some(words))
    }

    pub(in super::super) fn main_pid(service: &Service) -> io::Result<u32> {
        Ok(print(&label(service))?
            .map(|text| parse_print(&text).1)
            .unwrap_or(0))
    }

    pub(in super::super) fn listens_on(service: &Service, port: u16) -> io::Result<bool> {
        let pid = main_pid(service).unwrap_or(0);
        if pid == 0 {
            return Ok(false);
        }
        // `lsof` prints the process id when that process holds a listening TCP socket on the
        // port, and nothing otherwise.
        let output = Command::new("lsof")
            .args([
                "-nP",
                "-a",
                "-p",
                &pid.to_string(),
                &format!("-iTCP:{port}"),
                "-sTCP:LISTEN",
                "-t",
            ])
            .output()?;
        Ok(String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .any(|word| word == pid.to_string()))
    }

    pub(in super::super) fn stop(service: &Service) -> io::Result<()> {
        bootout(&label(service))
    }

    pub(in super::super) fn restart(service: &Service) -> io::Result<()> {
        if print(&label(service))?.is_some() {
            return launchctl(&["kickstart", "-k", &target(&label(service))?]).map(drop);
        }
        // Stopped (unloaded): load it again, which starts it.
        bootstrap(&plist_path(service)?)
    }

    pub(in super::super) fn reset_failed(_: &Service) -> io::Result<()> {
        Ok(())
    }

    pub(in super::super) fn start_helper(
        service: &Service,
        command: &HelperCommand,
    ) -> io::Result<()> {
        let label = helper_label(service);
        let home = std::env::var("HOME").ok();
        let text = helper_plist_text(service, command, home.as_deref())?;
        if let Some(log) = &command.log
            && let Some(dir) = log.parent()
        {
            std::fs::create_dir_all(dir)?;
        }
        // A helper of an earlier update stays loaded once it has ended; it is unloaded first.
        bootout(&label)?;
        // launchd reads the plist when it loads it, so the file goes at once: nothing would load
        // it again at login.
        let plist = std::env::temp_dir().join(format!("{label}.plist"));
        write_atomically(&plist, &text)?;
        let loaded = bootstrap(&plist);
        let _ = std::fs::remove_file(&plist);
        loaded
    }

    pub(in super::super) fn stop_helper(service: &Service) -> io::Result<()> {
        bootout(&helper_label(service))
    }

    pub(in super::super) fn lingers() -> Option<bool> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use super::*;

    fn command(args: &[&str]) -> ServiceCommand {
        ServiceCommand {
            program: PathBuf::from("/Users/a b/.local/bin/zerohead"),
            args: args.iter().map(OsString::from).collect(),
            path: Some(OsString::from("/Users/a b/.local/bin:/usr/bin")),
            log: Some(PathBuf::from(
                "/Users/a b/Library/Application Support/zerohead/logs/zerohead.log",
            )),
        }
    }

    #[test]
    fn the_plist_runs_the_program_with_its_arguments_path_and_name() {
        let service = Service::new("zerohead", false).unwrap();
        let text = plist_text(&service, &command(&["--home", "/d & <e>", "serve"]), None).unwrap();
        assert!(
            text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"),
            "{text}"
        );
        assert!(
            text.contains("<key>Label</key>\n\t<string>app.zerohead.zerohead</string>"),
            "{text}"
        );
        assert_eq!(helper_label(&service), "app.zerohead.zerohead.update");
        assert!(
            text.contains("<string>/Users/a b/.local/bin/zerohead</string>"),
            "{text}"
        );
        assert!(
            text.contains("<string>/d &amp; &lt;e&gt;</string>"),
            "{text}"
        );
        assert!(
            text.contains("<key>PATH</key>\n\t\t<string>/Users/a b/.local/bin:/usr/bin</string>"),
            "{text}"
        );
        assert!(
            text.contains("<key>ZEROHEAD_SERVICE_NAME</key>\n\t\t<string>zerohead</string>"),
            "{text}"
        );
        assert!(text.contains("<key>RunAtLoad</key>\n\t<true/>"), "{text}");
        // Started again only when it fails, never after a clean stop.
        assert!(
            text.contains(
                "<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>"
            ),
            "{text}"
        );
        assert!(text.contains("<key>StandardOutPath</key>\n\t<string>/Users/a b/Library/Application Support/zerohead/logs/zerohead.log</string>"), "{text}");
        assert!(text.contains("<key>StandardErrorPath</key>"), "{text}");
        assert!(!text.contains("ZEROHEAD_SERVICE_RUNTIME"), "{text}");
        assert!(!text.contains("<key>HOME</key>"), "{text}");
    }

    /// A test service says so, and carries the temporary HOME its plist lives under, so the
    /// update helper it starts writes the plist back in the same place.
    #[test]
    fn a_runtime_plist_says_so_and_carries_its_home() {
        let service = Service::new("zerohead-t_1", true).unwrap();
        let text = plist_text(&service, &command(&["serve"]), Some("/tmp/home")).unwrap();
        assert!(
            text.contains("<string>app.zerohead.zerohead-t_1</string>"),
            "{text}"
        );
        assert!(
            text.contains("<key>ZEROHEAD_SERVICE_RUNTIME</key>\n\t\t<string>1</string>"),
            "{text}"
        );
        assert!(
            text.contains("<key>HOME</key>\n\t\t<string>/tmp/home</string>"),
            "{text}"
        );
    }

    #[test]
    fn the_plist_reads_back_its_own_arguments() {
        let args = [
            "--home",
            "/data/100%/$x \"q\" & <t> back\\slash 'a'",
            "--port",
            "5000",
            "serve",
            "--no-pairing-code",
        ];
        let service = Service::new("zerohead", false).unwrap();
        let text = plist_text(&service, &command(&args), None).unwrap();
        let words = plist_arguments(&text).unwrap();
        assert_eq!(words[0], "/Users/a b/.local/bin/zerohead");
        assert_eq!(&words[1..], &args.map(String::from));
        assert!(
            plist_arguments("<plist><dict></dict></plist>").is_err(),
            "no arguments"
        );
        assert!(
            plist_arguments("<key>ProgramArguments</key><array><string>a").is_err(),
            "cut short"
        );
    }

    #[test]
    fn a_line_break_or_a_control_character_is_refused() {
        let service = Service::new("zerohead", false).unwrap();
        for bad in ["a\nb", "a\u{1}b"] {
            let error = plist_text(&service, &command(&[bad]), None).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
    }

    #[test]
    fn the_helper_runs_once_with_its_settings() {
        let text = helper_plist_text(
            &Service::new("zerohead", false).unwrap(),
            &HelperCommand {
                program: PathBuf::from("/Users/a/.local/bin/.zerohead.previous"),
                args: vec![OsString::from("update"), OsString::from("--finish")],
                env: vec![("PATH".into(), OsString::from("/usr/bin"))],
                log: Some(PathBuf::from("/d/logs/zerohead-update.log")),
            },
            None,
        )
        .unwrap();
        assert!(
            text.contains("<string>app.zerohead.zerohead.update</string>"),
            "{text}"
        );
        assert!(text.contains("<string>/Users/a/.local/bin/.zerohead.previous</string>\n\t\t<string>update</string>\n\t\t<string>--finish</string>"), "{text}");
        assert!(
            text.contains("<key>PATH</key>\n\t\t<string>/usr/bin</string>"),
            "{text}"
        );
        assert!(text.contains("<key>RunAtLoad</key>\n\t<true/>"), "{text}");
        assert!(
            !text.contains("KeepAlive"),
            "a helper that is kept alive would run --finish again: {text}"
        );
        assert!(
            text.contains("<string>/d/logs/zerohead-update.log</string>"),
            "{text}"
        );
    }

    /// launchd gives a job the user's real HOME, so a test service's helper is told the HOME the
    /// test plist lives under, or its `service install` would look for the plist elsewhere.
    #[test]
    fn a_test_services_helper_is_given_the_home_its_plist_lives_under() {
        let helper = HelperCommand {
            program: PathBuf::from("/t/.zerohead.previous"),
            args: vec![OsString::from("update")],
            env: vec![("PATH".into(), OsString::from("/usr/bin"))],
            log: None,
        };
        let test = Service::new("zerohead-t_1", true).unwrap();
        let text = helper_plist_text(&test, &helper, Some("/tmp/home")).unwrap();
        assert!(
            text.contains("<string>app.zerohead.zerohead-t_1.update</string>"),
            "{text}"
        );
        assert!(
            text.contains("<key>HOME</key>\n\t\t<string>/tmp/home</string>"),
            "{text}"
        );
        assert!(text.contains("<key>PATH</key>"), "{text}");
        let real = Service::new("zerohead", false).unwrap();
        let text = helper_plist_text(&real, &helper, Some("/Users/a")).unwrap();
        assert!(!text.contains("<key>HOME</key>"), "{text}");
    }

    #[test]
    fn launchctl_print_says_whether_it_runs_and_its_pid() {
        let running = "gui/501/app.zerohead.zerohead = {\n\tactive count = 1\n\tpath = /Users/a/Library/LaunchAgents/app.zerohead.zerohead.plist\n\ttype = LaunchAgent\n\tstate = running\n\n\tprogram = /Users/a/.local/bin/zerohead\n\tpid = 4242\n\tlast exit code = (never exited)\n}\n";
        assert_eq!(parse_print(running), (true, 4242));
        let stopped =
            "gui/501/app.zerohead.zerohead = {\n\tstate = not running\n\tlast exit code = 0\n}\n";
        assert_eq!(parse_print(stopped), (false, 0));
        // A pid line inside a nested block (another process) is not the job's.
        let odd = "x = {\n\tstate = waiting\n\tspawn type = daemon\n}\n";
        assert_eq!(parse_print(odd), (false, 0));
    }
}
