//! `zerohead service install | uninstall | status` and `zerohead restart`: zerohead as a per-user background service
//! (`zerohead_runner::platform::service`). Installing starts the server, waits until this
//! service's own process answers, and prints the address and, while no browser is paired, a
//! pairing link.
//!
//! An install keeps the data folder, the bind address and the port the installed unit already
//! has, unless this command gives one (a flag or its variable), so an update never moves it.

use std::ffi::OsString;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use zerohead_runner::platform::service::{Installed, Service, ServiceCommand, ServiceState};
use zerohead_store::{Store, UpdateMode};

/// How long `install` waits for the server to answer.
const PATIENCE: Duration = Duration::from_secs(30);
pub const DEFAULT_BIND: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
pub const DEFAULT_PORT: u16 = 4747;

/// The settings of this command. `home` is the default data folder when it was not given.
pub struct Wanted {
    pub home: PathBuf,
    pub home_given: bool,
    pub bind: IpAddr,
    pub bind_given: bool,
    pub port: u16,
    pub port_given: bool,
}

/// The data folder, bind address and port an installed unit passes to `serve`.
#[derive(Debug, Default, PartialEq)]
pub struct UnitSettings {
    pub home: Option<PathBuf>,
    pub bind: Option<IpAddr>,
    pub port: Option<u16>,
}

/// The bind address and port to look for the server at: the ones given, else the installed
/// service's own (so `zerohead update` finds a service that is not on the default port), else the
/// defaults.
pub fn server_address(
    unit: Option<&UnitSettings>,
    bind: IpAddr,
    bind_given: bool,
    port: u16,
    port_given: bool,
) -> (IpAddr, u16) {
    let theirs = |given: bool| if given { None } else { unit };
    (
        theirs(bind_given)
            .and_then(|unit| unit.bind)
            .unwrap_or(bind),
        theirs(port_given)
            .and_then(|unit| unit.port)
            .unwrap_or(port),
    )
}

pub fn unit_settings(service: &Service) -> Result<Option<UnitSettings>> {
    let Some(args) = service.installed_args()? else {
        return Ok(None);
    };
    parse_settings(&args).map(Some)
}

fn parse_settings(args: &[String]) -> Result<UnitSettings> {
    let value = |flag: &str| {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|at| args.get(at + 1))
    };
    Ok(UnitSettings {
        home: value("--home").map(PathBuf::from),
        bind: value("--bind")
            .map(|bind| bind.parse())
            .transpose()
            .context("the installed service has an unreadable --bind")?,
        port: value("--port")
            .map(|port| port.parse())
            .transpose()
            .context("the installed service has an unreadable --port")?,
    })
}

/// Picks each setting: given on this command, else the unit's, else the default. Returns the
/// settings and the lines that say what was kept or changed.
fn resolve(wanted: &Wanted, unit: &UnitSettings) -> (PathBuf, IpAddr, u16, Vec<String>) {
    let mut kept = Vec::new();
    let mut said = Vec::new();
    let mut pick =
        |name: &str, given: bool, mine: String, theirs: Option<String>, default: String| {
            match theirs {
                Some(theirs) if !given => {
                    if theirs != default {
                        kept.push(format!("{name} {theirs}"));
                    }
                    theirs
                }
                Some(theirs) if theirs != mine => {
                    said.push(format!("The {name} changes from {theirs} to {mine}."));
                    mine
                }
                _ => mine,
            }
        };
    let home = pick(
        "data folder",
        wanted.home_given,
        wanted.home.display().to_string(),
        unit.home.as_ref().map(|home| home.display().to_string()),
        wanted.home.display().to_string(),
    );
    let bind = pick(
        "bind address",
        wanted.bind_given,
        wanted.bind.to_string(),
        unit.bind.map(|bind| bind.to_string()),
        DEFAULT_BIND.to_string(),
    );
    let port = pick(
        "port",
        wanted.port_given,
        wanted.port.to_string(),
        unit.port.map(|port| port.to_string()),
        DEFAULT_PORT.to_string(),
    );
    if !kept.is_empty() {
        said.insert(
            0,
            format!(
                "Keeping what the installed service has: {}.",
                kept.join(", ")
            ),
        );
    }
    (
        PathBuf::from(home),
        bind.parse().unwrap_or(DEFAULT_BIND),
        port.parse().unwrap_or(DEFAULT_PORT),
        said,
    )
}

/// Whether this service's own process is running and listening on `port`.
fn ours(service: &Service, port: u16) -> Result<bool> {
    let active = matches!(service.state()?, ServiceState::Installed { ref active, .. } if active == "active");
    Ok(active && service.listens_on(port)?)
}

pub fn install(service: &Service, wanted: &Wanted, no_pairing_link: bool) -> Result<()> {
    let unit = unit_settings(service)?.unwrap_or_default();
    let (home, bind, port, said) = resolve(wanted, &unit);
    let home = std::path::absolute(home)?;
    let address = super::local_address(bind, port);
    // Something else answering at the address would look like this server. Refuse before
    // changing anything, unless it is this service's own process (an update on the same port).
    if !ours(service, port)? && super::health(address).is_some() {
        bail!(
            "something already answers at http://{address}. Stop it first, or install on another port with --port"
        );
    }
    for line in &said {
        println!("{line}");
    }
    let program = std::env::current_exe().context("cannot find this program's own path")?;
    let args = [
        OsString::from("--home"),
        home.clone().into_os_string(),
        OsString::from("--bind"),
        OsString::from(bind.to_string()),
        OsString::from("--port"),
        OsString::from(port.to_string()),
        OsString::from("serve"),
        // The service writes no pairing code to the journal; this command prints the link.
        OsString::from("--no-pairing-code"),
    ];
    let command = ServiceCommand {
        program: program.clone(),
        args: args.to_vec(),
        path: std::env::var_os("PATH"),
        log: Some(service.log_file(&home)),
    };
    let unit = match service.install(&command)? {
        Installed::NoManager { reason } => {
            println!("zerohead cannot run as a background service here: {reason}.");
            println!("Start it yourself whenever you want to use it, and keep that terminal open:");
            println!();
            println!(
                "  {} serve",
                zerohead_runner::platform::plain_path(program.clone()).display()
            );
            println!();
            println!("It prints its address and a link to pair your browser.");
            if System::THIS != System::Windows {
                println!(
                    "To keep it running after you close the terminal, start it inside `tmux` or `screen`, or with `nohup zerohead serve &`."
                );
            }
            println!("Docs: https://zerohead.app/docs/get-started/install");
            return Ok(());
        }
        Installed::Started { unit } => unit,
    };
    // Only this service's own process counts as an answer.
    let started = Instant::now();
    while !(ours(service, port)? && super::health(address).is_some()) {
        if started.elapsed() > PATIENCE {
            bail!(
                "the service {name} was started but does not answer at http://{address}. See {log}",
                name = service.name,
                log = System::THIS.log_words(service, &home),
            );
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    let until = if service.runtime {
        "until this computer restarts"
    } else {
        "and starts again when you log in"
    };
    println!(
        "zerohead is running in the background as your user service {} ({until}).",
        service.name
    );
    let lingers = Service::lingers();
    if lingers == Some(false) {
        println!(
            "It stops when you log out of your last session, which cancels runs that are still going. To keep it running, you can turn on `loginctl enable-linger` yourself."
        );
    }
    println!("Service file: {}", unit.display());
    println!("Data folder: {}", home.display());
    println!("Address: http://localhost:{port}");
    // The update helper asks for no link: it runs in the journal, which must never hold a code,
    // and it makes none (`zerohead pair` makes one when the owner asks).
    if no_pairing_link {
        return Ok(());
    }
    let store = Store::open(&home)?;
    if store.list_devices()?.is_empty() {
        println!();
        println!("Pair this browser: open the link below. The code works once.");
        super::pair(&store, port)?;
    } else {
        println!("To pair another browser: zerohead pair");
    }
    println!();
    // Only a program that may update itself says how (`plan/10` §6); a source build has no updater.
    let updates =
        cfg!(feature = "updater").then(|| store.update_state().map(|state| state.effective_mode()));
    let updates = updates.transpose()?;
    print!(
        "{}",
        commands(System::THIS, service, &home, lingers, updates)
    );
    Ok(())
}

/// The system whose service manager the words name. Pure, so each system's words are tested on
/// every system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    Linux,
    MacOs,
    Windows,
}

impl System {
    pub const THIS: System = if cfg!(target_os = "macos") {
        System::MacOs
    } else if cfg!(windows) {
        System::Windows
    } else {
        System::Linux
    };

    /// The command that shows what the service manager knows of the service.
    pub fn status_command(self, service: &Service) -> String {
        match self {
            System::Linux => format!("systemctl --user status {}", service.name),
            System::MacOs => format!("launchctl print gui/$(id -u)/{}", service.launchd_label()),
            System::Windows => format!("schtasks /Query /TN {}", service.task_path()),
        }
    }

    /// Where the service's output is, in words that fit after "See".
    pub fn log_words(self, service: &Service, home: &Path) -> String {
        match self {
            System::Linux => format!("`journalctl --user -u {}`", service.name),
            System::MacOs | System::Windows => self.shown(&service.log_file(home)),
        }
    }

    /// Where the update helper's output is, in words that fit before "has the helper's log".
    pub fn helper_log_words(self, service: &Service, home: &Path) -> String {
        match self {
            System::Linux => format!("`journalctl --user -u {}-update`", service.name),
            System::MacOs | System::Windows => self.shown(&service.helper_log_file(home)),
        }
    }

    /// A path as the owner reads it: on Windows a verbatim drive path (`\\?\C:\...`) in its
    /// plain form.
    fn shown(self, path: &Path) -> String {
        let text = path.display().to_string();
        match self {
            System::Windows => zerohead_runner::platform::strip_verbatim(&text)
                .unwrap_or(&text)
                .to_owned(),
            System::Linux | System::MacOs => text,
        }
    }

    /// A path as one word of a command typed in this system's shell: in single quotes, a quote
    /// inside written as `'\''` for a POSIX shell and `''` for PowerShell.
    fn quoted(self, path: &Path) -> String {
        let text = self.shown(path);
        match self {
            System::Windows => format!("'{}'", text.replace('\'', "''")),
            System::Linux | System::MacOs => format!("'{}'", text.replace('\'', r"'\''")),
        }
    }
}

/// The commands to run, stop and keep the service, printed after it is installed.
///
/// `updates` is the owner's update mode when this program updates itself, `None` in a build from
/// source, which is still updated by the install command.
fn commands(
    system: System,
    service: &Service,
    home: &Path,
    lingers: Option<bool>,
    updates: Option<UpdateMode>,
) -> String {
    let (name, runtime) = (service.name.as_str(), service.runtime);
    let mut out = String::from("Commands:\n");
    let mut line = |what: &str, command: &str| out.push_str(&format!("  {what:<28}{command}\n"));
    line("Is it running?", "zerohead status");
    let log = service.log_file(home);
    let label = format!("gui/$(id -u)/{}", service.launchd_label());
    let task = service.task_path();
    let (stop, start, restart, follow, disable) = match system {
        System::Linux => (
            format!("systemctl --user stop {name}"),
            format!("systemctl --user start {name}"),
            format!("systemctl --user restart {name}"),
            format!("journalctl --user -u {name} -f"),
            format!("systemctl --user disable {name}"),
        ),
        System::MacOs => (
            format!("launchctl bootout {label}"),
            format!(
                "launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/{}.plist",
                service.launchd_label()
            ),
            format!("launchctl kickstart -k {label}"),
            format!("tail -f {}", system.quoted(&log)),
            format!("launchctl disable {label}"),
        ),
        System::Windows => (
            format!("schtasks /End /TN {task}"),
            format!("schtasks /Run /TN {task}"),
            format!("schtasks /End /TN {task}; schtasks /Run /TN {task}"),
            format!(
                "Get-Content -Wait -Tail 50 -LiteralPath {}",
                system.quoted(&log)
            ),
            format!("schtasks /Change /TN {task} /Disable"),
        ),
    };
    line("Stop it", &stop);
    line("Start it again", &start);
    // `zerohead restart` aims at the default name; another name needs its own command.
    line(
        "Restart it",
        if name == "zerohead" {
            "zerohead restart"
        } else {
            &restart
        },
    );
    line("Follow its log", &follow);
    line("Pair another browser", "zerohead pair");
    if !runtime {
        // Windows' switch turns the task off altogether, not only at log-on.
        let what = match system {
            System::Windows => "Turn it off",
            System::Linux | System::MacOs => "Do not start it at login",
        };
        line(what, &disable);
        if system == System::Linux && lingers != Some(true) {
            line("Keep it running logged out", "loginctl enable-linger");
        }
    }
    match (updates, system) {
        (Some(_), _) => line("Update", "zerohead update"),
        (None, System::Windows) => line("Update", "irm https://zerohead.app/install.ps1 | iex"),
        (None, _) => line("Update", "curl -fsSL https://zerohead.app/install.sh | sh"),
    }
    match system {
        System::Windows => line(
            "Remove (keeps your data)",
            "& ([scriptblock]::Create((irm https://zerohead.app/install.ps1))) -Uninstall",
        ),
        System::Linux | System::MacOs => line(
            "Remove (keeps your data)",
            "curl -fsSL https://zerohead.app/install.sh | sh -s -- --uninstall",
        ),
    }
    match updates {
        Some(UpdateMode::Auto) => out.push_str(
            "zerohead updates itself; `zerohead update --mode notify` to choose yourself.\n",
        ),
        Some(UpdateMode::Notify) => out.push_str(
            "zerohead tells you when an update is ready; `zerohead update --mode auto` to let it update itself.\n",
        ),
        Some(UpdateMode::Off) => out.push_str(
            "zerohead updates only when you ask; `zerohead update --mode auto` to let it update itself.\n",
        ),
        None => {}
    }
    out.push_str("Docs: https://zerohead.app/docs/get-started/install\n");
    out
}

pub fn uninstall(service: &Service, home: &Path) -> Result<()> {
    // The data folder the service really used, read before its file goes.
    let used = unit_settings(service)
        .ok()
        .flatten()
        .and_then(|unit| unit.home)
        .unwrap_or_else(|| home.to_path_buf());
    match service.uninstall()? {
        Some(unit) => println!(
            "Stopped and removed the user service {} ({}).",
            service.name,
            unit.display()
        ),
        None => println!("No user service called {} is installed.", service.name),
    }
    println!(
        "Your data is kept in {}. Delete that folder yourself if you want it gone.",
        used.display()
    );
    Ok(())
}

/// `zerohead restart`: restarts the installed service, unless an update's helper has it.
pub fn restart(service: &Service, home: &Path) -> Result<()> {
    match service.state()? {
        ServiceState::NotInstalled => bail!(
            "No user service called {} is installed. Install it with `zerohead service install`.",
            service.name
        ),
        ServiceState::NoManager { reason, .. } => {
            bail!("{} cannot be restarted: {reason}.", service.name)
        }
        ServiceState::Installed { .. } => {}
    }
    // The data folder the service really uses.
    let used = unit_settings(service)?
        .and_then(|unit| unit.home)
        .unwrap_or_else(|| home.to_path_buf());
    if used.join("instance.sqlite").is_file() {
        // Only looking: a database of another version is not this command's business.
        if let Ok(store) = Store::open_read_only(&used)
            && let Some(why) = restart_refusal(&store.update_state()?.phase)
        {
            bail!(why);
        }
    }
    service.restart()?;
    println!("Restarted {}.", service.name);
    Ok(())
}

/// Why a restart must wait: the update helper is stopping, swapping and starting the service.
fn restart_refusal(phase: &zerohead_core::update::UpdatePhase) -> Option<&'static str> {
    matches!(phase, zerohead_core::update::UpdatePhase::Restarting { .. }).then_some(
        "zerohead is restarting to finish an update and starts again by itself. \
         Follow it with `zerohead status`.",
    )
}

pub fn status(service: &Service) -> Result<()> {
    match service.state()? {
        ServiceState::NotInstalled => {
            println!("No user service called {} is installed.", service.name)
        }
        ServiceState::Installed {
            unit,
            active,
            enabled,
        } => {
            println!("Service: {} ({active}, {enabled})", service.name);
            println!("Service file: {}", unit.display());
        }
        ServiceState::NoManager { unit, reason } => {
            println!("Service file: {}", unit.display());
            println!("But {reason}.");
        }
    }
    if let Some(unit) = unit_settings(service)? {
        if let Some(home) = unit.home {
            println!("Data folder: {}", home.display());
        }
        let bind = unit.bind.unwrap_or(DEFAULT_BIND);
        println!(
            "Address: http://{}",
            super::local_address(bind, unit.port.unwrap_or(DEFAULT_PORT))
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commands_on(
        system: System,
        name: &str,
        runtime: bool,
        lingers: Option<bool>,
        updates: Option<UpdateMode>,
    ) -> String {
        let service = Service::new(name, runtime).unwrap();
        commands(system, &service, Path::new("data"), lingers, updates)
    }

    #[test]
    fn a_restart_waits_only_while_the_update_helper_has_the_service() {
        use zerohead_core::update::UpdatePhase;
        let v = || "0.2.0".to_owned();
        assert!(restart_refusal(&UpdatePhase::Restarting { version: v() }).is_some());
        for phase in [
            UpdatePhase::Idle,
            UpdatePhase::Checking,
            UpdatePhase::Downloading { version: v() },
            UpdatePhase::Waiting { version: v() },
            UpdatePhase::Ready { version: v() },
            UpdatePhase::Trial { version: v() },
            UpdatePhase::Done { version: v() },
        ] {
            assert!(restart_refusal(&phase).is_none(), "{phase:?}");
        }
    }

    #[test]
    fn the_server_is_looked_for_where_the_service_listens_unless_told_otherwise() {
        let unit = UnitSettings {
            home: None,
            bind: Some("127.0.0.2".parse().unwrap()),
            port: Some(5151),
        };
        let at = |unit: Option<&UnitSettings>, given: bool| {
            server_address(unit, DEFAULT_BIND, given, DEFAULT_PORT, given)
        };
        assert_eq!(at(Some(&unit), false), ("127.0.0.2".parse().unwrap(), 5151));
        assert_eq!(at(Some(&unit), true), (DEFAULT_BIND, DEFAULT_PORT));
        assert_eq!(at(None, false), (DEFAULT_BIND, DEFAULT_PORT));
    }

    fn wanted(given: bool) -> Wanted {
        Wanted {
            home: PathBuf::from("/default/zerohead"),
            home_given: given,
            bind: DEFAULT_BIND,
            bind_given: given,
            port: DEFAULT_PORT,
            port_given: given,
        }
    }

    #[test]
    fn an_update_keeps_the_settings_of_the_unit() {
        let unit = parse_settings(
            &[
                "--home",
                "/my data",
                "--bind",
                "127.0.0.1",
                "--port",
                "5000",
                "serve",
            ]
            .map(String::from),
        )
        .unwrap();
        let (home, bind, port, said) = resolve(&wanted(false), &unit);
        assert_eq!(
            (home, bind, port),
            (PathBuf::from("/my data"), DEFAULT_BIND, 5000)
        );
        assert_eq!(
            said,
            ["Keeping what the installed service has: data folder /my data, port 5000."]
        );
    }

    #[test]
    fn a_given_setting_wins_and_says_what_changed() {
        let unit =
            parse_settings(&["--home", "/my data", "--port", "5000"].map(String::from)).unwrap();
        let mut given = wanted(false);
        given.port = 6000;
        given.port_given = true;
        let (home, _, port, said) = resolve(&given, &unit);
        assert_eq!((home, port), (PathBuf::from("/my data"), 6000));
        assert_eq!(
            said,
            [
                "Keeping what the installed service has: data folder /my data.",
                "The port changes from 5000 to 6000."
            ]
        );
    }

    #[test]
    fn without_a_unit_the_defaults_and_nothing_said() {
        let (home, bind, port, said) = resolve(&wanted(false), &UnitSettings::default());
        assert_eq!(
            (home, bind, port),
            (
                PathBuf::from("/default/zerohead"),
                DEFAULT_BIND,
                DEFAULT_PORT
            )
        );
        assert!(said.is_empty());
        assert!(parse_settings(&["--port".into(), "x".into()]).is_err());
    }

    #[test]
    fn the_commands_name_the_service_and_follow_lingering() {
        let usual = commands_on(System::Linux, "zerohead", false, Some(false), None);
        for want in [
            "systemctl --user stop zerohead",
            "systemctl --user start zerohead",
            "zerohead restart",
            "journalctl --user -u zerohead -f",
            "systemctl --user disable zerohead",
            "loginctl enable-linger",
            "sh -s -- --uninstall",
            "https://zerohead.app/docs/get-started/install",
        ] {
            assert!(usual.contains(want), "missing {want:?} in:\n{usual}");
        }
        assert!(
            !commands_on(System::Linux, "zerohead", false, Some(true), None)
                .contains("enable-linger")
        );
        let test = commands_on(System::Linux, "zerohead-test", true, Some(false), None);
        assert!(test.contains("systemctl --user stop zerohead-test"));
        assert!(test.contains("systemctl --user restart zerohead-test"));
        assert!(!test.contains("disable") && !test.contains("enable-linger"));
    }

    #[test]
    fn a_mac_is_told_launchctl_and_its_log_file() {
        let usual = commands_on(System::MacOs, "zerohead", false, None, None);
        for want in [
            "launchctl bootout gui/$(id -u)/app.zerohead.zerohead",
            "launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/app.zerohead.zerohead.plist",
            "zerohead restart",
            "tail -f ",
            "zerohead.log",
            "launchctl disable gui/$(id -u)/app.zerohead.zerohead",
            "curl -fsSL https://zerohead.app/install.sh | sh -s -- --uninstall",
        ] {
            assert!(usual.contains(want), "missing {want:?} in:\n{usual}");
        }
        assert!(!usual.contains("systemctl") && !usual.contains("journalctl"));
        assert!(!usual.contains("linger"));
        let test = commands_on(System::MacOs, "zerohead-test", true, None, None);
        assert!(test.contains("launchctl kickstart -k gui/$(id -u)/app.zerohead.zerohead-test"));
        assert!(!test.contains("disable"));
    }

    #[test]
    fn windows_is_told_schtasks_and_powershell() {
        let usual = commands_on(System::Windows, "zerohead", false, None, None);
        for want in [
            r"schtasks /End /TN \zerohead\zerohead",
            r"schtasks /Run /TN \zerohead\zerohead",
            "zerohead restart",
            "Get-Content -Wait -Tail 50 ",
            r"schtasks /Change /TN \zerohead\zerohead /Disable",
            "irm https://zerohead.app/install.ps1 | iex",
            "install.ps1))) -Uninstall",
        ] {
            assert!(usual.contains(want), "missing {want:?} in:\n{usual}");
        }
        for never in ["systemctl", "journalctl", "linger", "install.sh", "curl"] {
            assert!(!usual.contains(never), "{never:?} in:\n{usual}");
        }
        let test = commands_on(System::Windows, "zerohead-test", true, None, None);
        assert!(test.contains(r"schtasks /End /TN \zerohead\zerohead-test"));
        assert!(!test.contains("/Disable"));
    }

    /// A log path holds spaces on every Mac (`Application Support`) and often on Windows, and may
    /// hold a quote: the printed command quotes it for its shell. A verbatim Windows path is
    /// printed in its plain form.
    #[test]
    fn the_log_command_quotes_its_path_for_the_shell_it_is_typed_in() {
        let service = Service::new("zerohead", false).unwrap();
        let mac = commands(
            System::MacOs,
            &service,
            Path::new("/Users/o'neil/Library/Application Support/zerohead"),
            None,
            None,
        );
        // The path is joined by the host's own rule, so a Windows host puts `\` before `logs`.
        assert!(
            mac.contains(
                r"tail -f '/Users/o'\''neil/Library/Application Support/zerohead/logs/zerohead.log'"
            ) || mac.contains(
                r"tail -f '/Users/o'\''neil/Library/Application Support/zerohead\logs\zerohead.log'"
            ),
            "{mac}"
        );
        let windows = commands(
            System::Windows,
            &service,
            Path::new(r"\\?\C:\Users\O'Brien & Co\AppData\Local\zerohead"),
            None,
            None,
        );
        assert!(
            windows.contains(
                r"Get-Content -Wait -Tail 50 -LiteralPath 'C:\Users\O''Brien & Co\AppData\Local\zerohead/logs/zerohead.log'"
            ) || windows.contains(
                r"Get-Content -Wait -Tail 50 -LiteralPath 'C:\Users\O''Brien & Co\AppData\Local\zerohead\logs\zerohead.log'"
            ),
            "{windows}"
        );
        assert!(!windows.contains(r"\\?\"), "{windows}");
        let words = System::Windows.log_words(&service, Path::new(r"\\?\C:\Users\A B\zerohead"));
        assert!(words.starts_with(r"C:\Users\A B\zerohead"), "{words}");
    }

    #[test]
    fn each_system_names_its_own_way_to_look_at_the_service() {
        let service = Service::new("zerohead-test", true).unwrap();
        let home = Path::new("data");
        assert_eq!(
            System::Linux.status_command(&service),
            "systemctl --user status zerohead-test"
        );
        assert_eq!(
            System::MacOs.status_command(&service),
            "launchctl print gui/$(id -u)/app.zerohead.zerohead-test"
        );
        assert_eq!(
            System::Windows.status_command(&service),
            r"schtasks /Query /TN \zerohead\zerohead-test"
        );
        assert_eq!(
            System::Linux.log_words(&service, home),
            "`journalctl --user -u zerohead-test`"
        );
        assert!(
            System::Windows
                .log_words(&service, home)
                .contains("zerohead-test.log")
        );
        assert_eq!(
            System::Linux.helper_log_words(&service, home),
            "`journalctl --user -u zerohead-test-update`"
        );
        assert!(
            System::MacOs
                .helper_log_words(&service, home)
                .contains("zerohead-test-update.log")
        );
    }

    #[test]
    fn only_a_program_that_updates_itself_says_so_and_names_its_command() {
        // A build from source keeps today's words: the install command is how it is updated.
        let source = commands_on(System::Linux, "zerohead", false, Some(true), None);
        assert!(source.contains("curl -fsSL https://zerohead.app/install.sh | sh\n"));
        assert!(!source.contains("zerohead update") && !source.contains("updates itself"));

        let said = |mode| commands_on(System::Linux, "zerohead", false, Some(true), Some(mode));
        let auto = said(UpdateMode::Auto);
        assert!(
            auto.contains("Update                      zerohead update\n"),
            "{auto}"
        );
        assert!(
            auto.contains(
                "zerohead updates itself; `zerohead update --mode notify` to choose yourself."
            ),
            "{auto}"
        );
        assert!(
            !auto.contains("install.sh | sh\n"),
            "the install command is not the update"
        );
        // Removing is still by the installer.
        assert!(auto.contains("sh -s -- --uninstall"));
        // The sentence says only what is true of the mode the owner chose.
        for mode in [UpdateMode::Notify, UpdateMode::Off] {
            let other = said(mode);
            assert!(!other.contains("updates itself;"), "{mode:?}: {other}");
            assert!(
                other.contains("`zerohead update --mode auto`"),
                "{mode:?}: {other}"
            );
        }
    }
}
