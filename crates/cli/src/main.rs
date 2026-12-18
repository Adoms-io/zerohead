//! The `zerohead` binary: `serve`, `pair`, `tui`, `status`, `update`, `service`, `harness`, `connect`,
//! `disconnect`, and `agent` inside an agent's run.

mod agent;
mod chat;
mod company;
mod connect;
mod finish;
mod harness;
mod service;
#[cfg(feature = "test-update")]
mod test_update;
mod update;
#[cfg(test)]
#[path = "../../update/tests/common/mod.rs"]
mod update_common;

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::parser::ValueSource;
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use etcetera::base_strategy::{BaseStrategy, choose_native_strategy};
use zerohead_engine::EngineConfig;
use zerohead_server::{Config, MaxRunsOverride, PAIRING_CODE_LIFETIME, Server};
use zerohead_store::Store;

#[derive(Parser)]
#[command(
    name = "zerohead",
    about = "A control plane for autonomous AI companies"
)]
struct Cli {
    /// The data directory. Defaults to the platform data directory plus `zerohead`.
    #[arg(long, env = "ZEROHEAD_HOME", global = true)]
    home: Option<PathBuf>,
    /// The address the server listens on.
    #[arg(
        long,
        env = "ZEROHEAD_BIND",
        default_value = "127.0.0.1",
        global = true
    )]
    bind: IpAddr,
    /// The port the server listens on.
    #[arg(long, env = "ZEROHEAD_PORT", default_value_t = 4747, global = true)]
    port: u16,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server until it is stopped with Ctrl-C.
    Serve {
        /// How often the scheduler looks for work, in milliseconds.
        #[arg(long, env = "ZEROHEAD_TICK_MS", default_value_t = 2000)]
        tick_ms: u64,
        /// How many agent runs may be active at once (defaults to the saved setting, or 2).
        /// Overrides the saved setting in `instance.sqlite` for this process.
        #[arg(long, env = "ZEROHEAD_MAX_RUNS")]
        max_runs: Option<usize>,
        /// Maximum run starts per agent in a rolling hour.
        #[arg(long, env = "ZEROHEAD_RUNS_PER_HOUR", default_value_t = 12)]
        runs_per_hour: u32,
        /// Maximum duration of one agent run, in seconds.
        #[arg(long, env = "ZEROHEAD_RUN_TIMEOUT_S", default_value_t = 1800)]
        run_timeout_s: u64,
        /// A folder holding the built web app. Without it: the app inside the program in a
        /// release build, `web/dist` otherwise. A placeholder page is served when there is none.
        #[arg(long, env = "ZEROHEAD_WEB_DIR")]
        web_dir: Option<PathBuf>,
        /// Additional Host and Origin names accepted by the server, comma-separated.
        #[arg(long, env = "ZEROHEAD_ALLOWED_HOSTS", value_delimiter = ',')]
        allowed_hosts: Vec<String>,
        /// Do not print a pairing code at start (the service uses it, so no code reaches the
        /// journal; `zerohead service install` and `zerohead pair` print one).
        #[arg(long, hide = true)]
        no_pairing_code: bool,
        /// The Connect service the app offers to link this computer to when you pair a device
        /// from the app. Default: https://connect.zerohead.app
        #[arg(long, env = "ZEROHEAD_CONNECT_URL")]
        connect_url: Option<String>,
        /// The service that runs this server, so it can update itself through it: Windows'
        /// scheduled task, which has no environment of its own, writes it in. It also makes the
        /// server write its own log and let go of the console. Linux and macOS name the service
        /// with `ZEROHEAD_SERVICE_NAME` instead ([`served_by`]).
        #[arg(long = "service-name", hide = true)]
        service_name: Option<String>,
        /// The service is a test one.
        #[arg(long = "service-runtime", hide = true)]
        service_runtime: bool,
    },
    /// Print a one-time pairing code and the pairing URL.
    Pair,
    /// Open the terminal user interface connected to the local server.
    Tui {
        /// Disable moving indicators in the terminal.
        #[arg(long, env = "ZEROHEAD_NO_MOTION")]
        no_motion: bool,
    },
    /// Show whether the server is running and what the data directory holds.
    Status,
    /// Link this computer to a zerohead Connect service, so registered devices can reach it.
    #[command(args_conflicts_with_subcommands = true)]
    Connect {
        /// The Connect service address: https, or http to a loopback address for development.
        /// A service you run yourself works the same way.
        #[arg(long, env = "ZEROHEAD_CONNECT_URL", default_value = zerohead_server::DEFAULT_CONNECT_URL)]
        url: String,
        /// Link again even though the install is linked; the old link is removed.
        #[arg(long)]
        relink: bool,
        /// What to call this computer at the service. Defaults to the computer's name.
        #[arg(long)]
        name: Option<String>,
        #[command(subcommand)]
        action: Option<ConnectAction>,
    },
    /// Unlink this computer from Connect, whether or not the service can be reached.
    Disconnect,
    /// Inside an agent's run: zerohead's tools from the command line, as that agent, with the
    /// same powers as its tools and nothing more. Works only while the run lasts.
    Agent {
        #[command(subcommand)]
        action: Box<agent::AgentAction>,
    },
    /// List, install, connect and disconnect the agent tools (Claude Code, Codex, Cursor, OpenCode,
    /// Pi, Antigravity). Only a connected tool runs agents.
    Harness {
        #[command(subcommand)]
        action: HarnessAction,
    },
    /// Configure and inspect the chat-app bridge (Telegram, Slack, WhatsApp).
    Chat {
        #[command(subcommand)]
        action: chat::ChatAction,
    },
    /// List starter templates, export a company bundle, or import a company from a bundle or
    /// starter template.
    Company {
        #[command(subcommand)]
        action: CompanyAction,
    },
    /// Check for a newer release, install it, or choose how zerohead updates: `--check` only
    /// asks, `--mode off|notify|auto` sets the mode, and with neither it installs the latest
    /// signed release in place of this program. It never starts or stops the service.
    Update {
        /// Ask the site now and say what would happen; change no program.
        #[arg(long, conflicts_with = "mode")]
        check: bool,
        /// How zerohead updates: off (only when you ask), notify (it tells you) or auto.
        #[arg(long, value_parser = update::parse_mode)]
        mode: Option<zerohead_store::UpdateMode>,
        /// The service's name, to say how to stop and start it.
        #[arg(
            long = "service-name",
            env = "ZEROHEAD_SERVICE_NAME",
            default_value = "zerohead",
            hide = true
        )]
        service_name: String,
        /// The service lives in the runtime folder (for tests).
        #[arg(
            long = "service-runtime",
            env = "ZEROHEAD_SERVICE_RUNTIME",
            hide = true,
            value_parser = clap::builder::BoolishValueParser::new()
        )]
        service_runtime: bool,
        /// The helper of an update (`plan/10` §4): stop the service, copy the data, swap the
        /// program and start the new one, or go back. Started by the server, never by hand.
        #[arg(long, hide = true, requires_all = ["service", "to"], conflicts_with_all = ["check", "mode"])]
        finish: bool,
        /// The service the helper updates.
        #[arg(long, hide = true, requires = "finish")]
        service: Option<String>,
        /// The version the helper installs.
        #[arg(long, hide = true, requires = "finish")]
        to: Option<String>,
    },
    /// Restart the background service.
    ///
    /// The service is the one `zerohead service install` made. Runs that are going stop and are
    /// marked failed. Refused while an update is swapping the program.
    Restart {
        /// The service's name.
        #[arg(
            long = "service-name",
            env = "ZEROHEAD_SERVICE_NAME",
            default_value = "zerohead",
            hide = true
        )]
        service_name: String,
        /// The service lives in the runtime folder (for tests).
        #[arg(
            long = "service-runtime",
            env = "ZEROHEAD_SERVICE_RUNTIME",
            hide = true,
            value_parser = clap::builder::BoolishValueParser::new()
        )]
        service_runtime: bool,
    },
    /// Run zerohead as your own background service, which starts again when you log in.
    Service {
        /// The service's name.
        #[arg(long, env = "ZEROHEAD_SERVICE_NAME", default_value = "zerohead")]
        name: String,
        /// Install only until the computer restarts, outside your own service folder (for tests).
        #[arg(
            long,
            env = "ZEROHEAD_SERVICE_RUNTIME",
            hide = true,
            value_parser = clap::builder::BoolishValueParser::new()
        )]
        runtime: bool,
        #[command(subcommand)]
        action: ServiceAction,
    },
}

#[derive(Subcommand)]
enum HarnessAction {
    /// Which agent tools are installed and connected, with where they are and their versions.
    Status {
        /// One tool: claude_code, codex, cursor, opencode or pi.
        #[arg(value_parser = harness::parse_name)]
        name: Option<zerohead_core::AdapterKind>,
    },
    /// Install a tool with the vendor's own installer, for you only, never with sudo. The
    /// vendor's command is printed first and its output follows.
    Install {
        #[arg(value_parser = harness::parse_name)]
        name: zerohead_core::AdapterKind,
    },
    /// Check that the tool runs, record it as connected, and add zerohead to its own settings
    /// where it has such a file. Only a connected tool runs agents.
    Connect {
        #[arg(value_parser = harness::parse_name)]
        name: zerohead_core::AdapterKind,
        /// The full path of the program, when it is not on PATH.
        #[arg(long)]
        path: Option<String>,
    },
    /// Remove exactly what Connect added, and stop agents that use the tool from starting runs.
    Disconnect {
        #[arg(value_parser = harness::parse_name)]
        name: zerohead_core::AdapterKind,
    },
}

#[derive(Subcommand)]
enum CompanyAction {
    /// List built-in starter templates.
    Templates,
    /// Export a company to a directory or `.zerohead.tar.gz` bundle (strips all secrets and runtime data).
    Export {
        /// Company ID or exact name.
        company: String,
        /// Output directory or `.zerohead.tar.gz` archive path.
        #[arg(long)]
        out: PathBuf,
        /// Include `memory/handoffs/` pages (off by default).
        #[arg(long)]
        include_handoffs: bool,
        /// Export open `backlog`/`todo` task templates to `tasks.toml` (off by default).
        #[arg(long)]
        include_task_templates: bool,
        /// Abort if the secret-pattern scanner finds anything suspicious.
        #[arg(long)]
        strict: bool,
    },
    /// Import a company from a starter template ID, bundle directory, or `.zerohead.tar.gz` file.
    Import {
        /// Built-in template ID (e.g. `solo-saas-founder`), directory path, or `.zerohead.tar.gz` path.
        source: String,
        /// Override the imported company name.
        #[arg(long)]
        name: Option<String>,
        /// Override all agents to use this harness.
        #[arg(long, value_parser = harness::parse_name)]
        adapter: Option<zerohead_core::AdapterKind>,
        /// Remap a recommended harness to another (`from=to`), repeatable.
        #[arg(long, value_parser = company::parse_adapter_pair)]
        map: Vec<(zerohead_core::AdapterKind, zerohead_core::AdapterKind)>,
        /// Print the import preview and exit without creating anything.
        #[arg(long)]
        dry_run: bool,
        /// Queue an introduction task to run when each agent is resumed.
        #[arg(long)]
        introduce: bool,
        /// Skip the confirmation prompt.
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum ServiceAction {
    /// Install the service and start it; run again to restart it after an update.
    Install {
        /// Print no pairing link and make no pairing code, so none reaches a journal (the update
        /// helper uses it).
        #[arg(long, hide = true)]
        no_pairing_link: bool,
    },
    /// Stop the service and remove it. Your data is kept.
    Uninstall,
    /// Whether the service is installed and running.
    Status,
}

#[derive(Subcommand)]
enum ConnectAction {
    /// Whether the install is linked, and the relay and devices of a running server.
    Status,
    /// Turn a Connect device away on this computer, whatever the service says.
    Refuse {
        /// The device's Connect ID, as `zerohead connect status` lists it.
        connect_device_id: String,
    },
    /// Let a refused Connect device in again.
    Allow { connect_device_id: String },
}

fn main() -> Result<()> {
    #[cfg(feature = "test-update")]
    test_update::init();
    let matches = Cli::command()
        .version(zerohead_core::version())
        .get_matches();
    let cli = Cli::from_arg_matches(&matches)?;
    // Whether a global setting was given on this command, as a flag or its variable.
    let given = |id: &str| {
        matches!(
            matches.value_source(id),
            Some(ValueSource::CommandLine | ValueSource::EnvVariable)
        )
    };
    // Needs no data directory: it reads only the run's session file.
    if let Command::Agent { action } = cli.command {
        std::process::exit(agent::run(*action));
    }
    let home_given = cli.home.is_some();
    let home = match cli.home {
        Some(home) => home,
        None => default_data_parent(
            cfg!(windows),
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from),
            || {
                Ok(choose_native_strategy()
                    .context("this system has no home directory; set ZEROHEAD_HOME")?
                    .data_dir())
            },
        )?
        .join("zerohead"),
    };
    match cli.command {
        Command::Serve {
            tick_ms,
            max_runs,
            runs_per_hour,
            run_timeout_s,
            web_dir,
            allowed_hosts,
            no_pairing_code,
            connect_url,
            service_name,
            service_runtime,
        } => {
            let (service, own_log) = served_by(
                service_name,
                service_runtime,
                std::env::var("ZEROHEAD_SERVICE_NAME").ok(),
                std::env::var("ZEROHEAD_SERVICE_RUNTIME").ok(),
            )?;
            // Windows: a scheduled task's output goes nowhere, so the server writes its own log.
            if let Some(service) = service.as_ref().filter(|_| own_log) {
                zerohead_runner::platform::service::write_output_to(&service.log_file(&home))
                    .context("could not open the service's log")?;
            }
            let max_runs_source = matches
                .subcommand_matches("serve")
                .and_then(|sub| sub.value_source("max_runs"));
            let max_runs_override = resolve_max_runs_override(max_runs, max_runs_source);
            let config = Config {
                home,
                bind: cli.bind,
                port: cli.port,
                web_dir: web_dir.or_else(|| {
                    (!zerohead_server::EMBEDDED_WEB_APP).then(|| PathBuf::from("web/dist"))
                }),
                allowed_hosts,
                engine: EngineConfig {
                    tick: Duration::from_millis(tick_ms.max(1)),
                    runs_per_hour,
                    run_timeout: Duration::from_secs(run_timeout_s.max(1)),
                    ..EngineConfig::default()
                },
                max_runs_override,
                push: None,
                connect_url,
                update: update::server_options(cfg!(feature = "updater"), service),
                harness: Default::default(),
                composio_cli: Default::default(),
            };
            tokio::runtime::Runtime::new()?.block_on(serve(config, !no_pairing_code))
        }
        Command::Pair => pair(&Store::open(&home)?, cli.port),
        Command::Tui { no_motion } => {
            let options = zerohead_tui::TuiOptions {
                target: zerohead_tui::Target::Local {
                    home,
                    addr: local_address(cli.bind, cli.port),
                },
                reduce_motion: no_motion,
            };
            tokio::runtime::Runtime::new()?
                .block_on(zerohead_tui::run(options))
                .map_err(anyhow::Error::from)
        }
        Command::Status => status(&home, local_address(cli.bind, cli.port)),
        Command::Connect {
            url,
            relink,
            name,
            action,
        } => match action {
            None => connect::link(&home, &url, relink, name.as_deref()),
            Some(ConnectAction::Status) => {
                connect::status(&home, local_address(cli.bind, cli.port))
            }
            Some(ConnectAction::Refuse { connect_device_id }) => {
                connect::refuse(&home, &connect_device_id)
            }
            Some(ConnectAction::Allow { connect_device_id }) => {
                connect::allow(&home, &connect_device_id)
            }
        },
        Command::Disconnect => connect::disconnect(&home),
        Command::Agent { .. } => unreachable!("handled before the data directory"),
        Command::Harness { action } => match action {
            HarnessAction::Status { name } => harness::status(&home, name),
            HarnessAction::Install { name } => {
                harness::install(&home, local_address(cli.bind, cli.port), name)
            }
            HarnessAction::Connect { name, path } => harness::connect(&home, name, path.as_deref()),
            HarnessAction::Disconnect { name } => harness::disconnect(&home, name),
        },
        Command::Chat { action } => chat::run(&home, action),
        Command::Company { action } => match action {
            CompanyAction::Templates => company::list_templates(),
            CompanyAction::Export {
                company: company_ref,
                out,
                include_handoffs,
                include_task_templates,
                strict,
            } => company::export(
                &home,
                &company_ref,
                &out,
                include_handoffs,
                include_task_templates,
                strict,
            ),
            CompanyAction::Import {
                source,
                name,
                adapter,
                map,
                dry_run,
                introduce,
                yes,
            } => company::import(
                &home,
                &source,
                name.as_deref(),
                adapter,
                &map,
                dry_run,
                introduce,
                yes,
            ),
        },
        Command::Update {
            check,
            mode,
            service_name,
            service_runtime,
            finish,
            service,
            to,
        } => {
            if finish {
                let (Some(service), Some(to)) = (service, to) else {
                    unreachable!("clap requires both with --finish")
                };
                return update::finish_command(&home, &service, service_runtime, &to);
            }
            let action = match (mode, check) {
                (Some(mode), _) => update::Action::Mode(mode),
                (None, true) => update::Action::Check,
                (None, false) => update::Action::Apply,
            };
            // The service's own address, when none was given: the installed service may not be on
            // the default port.
            let unit =
                zerohead_runner::platform::service::Service::new(&service_name, service_runtime)
                    .ok()
                    .and_then(|service| service::unit_settings(&service).ok().flatten());
            let (bind, port) = service::server_address(
                unit.as_ref(),
                cli.bind,
                given("bind"),
                cli.port,
                given("port"),
            );
            let address = local_address(bind, port);
            update::run(
                action,
                cfg!(feature = "updater"),
                &home,
                || update::system_env(&home, address, &service_name, service_runtime),
                &mut std::io::stdout(),
            )
        }
        Command::Restart {
            service_name,
            service_runtime,
        } => service::restart(
            &zerohead_runner::platform::service::Service::new(&service_name, service_runtime)?,
            &home,
        ),
        Command::Service {
            name,
            runtime,
            action,
        } => {
            let service = zerohead_runner::platform::service::Service::new(&name, runtime)?;
            match action {
                ServiceAction::Install { no_pairing_link } => service::install(
                    &service,
                    &service::Wanted {
                        home,
                        home_given,
                        bind: cli.bind,
                        bind_given: given("bind"),
                        port: cli.port,
                        port_given: given("port"),
                    },
                    no_pairing_link,
                ),
                ServiceAction::Uninstall => service::uninstall(&service, &home),
                ServiceAction::Status => service::status(&service),
            }
        }
    }
}

async fn start_server(config: Config) -> Result<Server> {
    let server = start_server_for_composio(config).await?;
    #[cfg(feature = "test-openrouter")]
    if let Ok(url) = std::env::var("ZEROHEAD_TEST_OPENROUTER_URL")
        && !url.trim().is_empty()
    {
        server
            .point_openrouter_at(url.trim())
            .map_err(anyhow::Error::msg)?;
    }
    Ok(server)
}

async fn start_server_for_composio(config: Config) -> Result<Server> {
    #[cfg(feature = "test-composio")]
    if let Ok(url) = std::env::var("ZEROHEAD_TEST_COMPOSIO_URL")
        && !url.trim().is_empty()
    {
        let trimmed = url.trim().to_owned();
        if !trimmed.starts_with("http://127.0.0.1:") && !trimmed.starts_with("http://localhost:") {
            anyhow::bail!("ZEROHEAD_TEST_COMPOSIO_URL must be a loopback http:// address");
        }
        return Ok(Server::start_with_composio_for_test(
            config,
            Default::default(),
            trimmed,
            Duration::from_millis(100),
        )
        .await?);
    }
    Ok(Server::start(config).await?)
}

/// The service that runs `serve`, and whether `serve` writes its own log: a name on the command
/// line (Windows' task) is that service and gets its own log; otherwise the variables the systemd
/// unit and the LaunchAgent set name it (a bad name there is no service), and the output stays
/// where the service manager or the terminal has it.
fn served_by(
    given: Option<String>,
    given_runtime: bool,
    env_name: Option<String>,
    env_runtime: Option<String>,
) -> Result<(Option<zerohead_runner::platform::service::Service>, bool)> {
    use zerohead_runner::platform::service::Service;
    if let Some(name) = given {
        return Ok((Some(Service::new(&name, given_runtime)?), true));
    }
    let runtime = matches!(env_runtime.as_deref(), Some("1" | "true" | "yes" | "on"));
    Ok((
        env_name.and_then(|name| Service::new(&name, runtime).ok()),
        false,
    ))
}

async fn serve(config: Config, print_pairing_code: bool) -> Result<()> {
    use std::io::IsTerminal as _;
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        // A log file (the service's, on macOS and Windows) gets no colour codes.
        .with_ansi(std::io::stderr().is_terminal())
        .init();
    let home = config.home.clone();
    let server = start_server(config).await?;
    let address = server.local_address();
    println!("zerohead is listening on http://{address}");
    if !server.address().ip().is_loopback() {
        eprintln!(
            "WARNING: zerohead is reachable from the network. Add the host name or address you will use to ZEROHEAD_ALLOWED_HOSTS."
        );
    }
    println!("Data directory: {}", home.display());
    if server.store().list_devices()?.is_empty() {
        println!("No device is paired yet.");
        if print_pairing_code {
            pair(server.store(), address.port())?;
        } else {
            println!("`zerohead pair` prints a pairing link.");
        }
    }
    zerohead_runner::platform::stop_signal().await;
    println!("Stopping: cancelling active runs.");
    server.shutdown().await;
    Ok(())
}

fn pair(store: &Store, port: u16) -> Result<()> {
    let code = store.create_pairing_code(PAIRING_CODE_LIFETIME)?;
    let minutes = PAIRING_CODE_LIFETIME.as_secs() / 60;
    println!("Pairing code: {code} (works once, for {minutes} minutes)");
    println!("Open http://localhost:{port}/pair#code={code}");
    Ok(())
}

/// Where the default data folder goes. On Windows that is the local profile folder
/// (`%LOCALAPPDATA%`): the roaming one is copied to file servers where roaming profiles are
/// used, and the data folder holds this computer's Connect key. Elsewhere, or when the
/// variable is missing, the platform data directory.
fn default_data_parent(
    windows: bool,
    local_app_data: Option<PathBuf>,
    native: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    match local_app_data {
        Some(local) if windows && !local.as_os_str().is_empty() => Ok(local),
        _ => native(),
    }
}

/// The server's `/api/health` answer, `None` when nothing answers at `address`.
fn health(address: SocketAddr) -> Option<String> {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(2)))
        .build();
    let health = config
        .new_agent()
        .get(format!("http://{address}/api/health"))
        .call();
    health
        .and_then(|mut response| response.body_mut().read_to_string())
        .ok()
}

fn status(home: &std::path::Path, address: SocketAddr) -> Result<()> {
    let url = format!("http://{address}");
    match health(address) {
        Some(body) => println!("Server: running at {url} ({})", body.trim()),
        None => println!("Server: not running at {url}"),
    }
    println!("Data directory: {}", home.display());
    // Looking must not create anything.
    if !home.join("instance.sqlite").is_file() {
        println!("No data yet: the server has never run with this data directory.");
        println!("{}", update_line(None)?);
        return Ok(());
    }
    // Only looking: an older or newer database is said so in words, never migrated.
    let store = match Store::open_read_only(home) {
        Ok(store) => store,
        Err(zerohead_store::StoreError::Conflict(why)) => {
            println!("{why}");
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    println!("Companies: {}", store.list_companies()?.len());
    println!("Paired devices: {}", store.list_devices()?.len());
    println!("{}", update_line(Some(&store))?);
    Ok(())
}

/// The `Updates:` line of `zerohead status`; with no database yet, the default.
fn update_line(store: Option<&Store>) -> Result<String> {
    let state = match store {
        Some(store) => store.update_state()?,
        None => zerohead_store::UpdateState::unset(),
    };
    Ok(update::status_line(
        cfg!(feature = "updater"),
        &state,
        zerohead_core::version(),
    ))
}

/// Turns an explicit `--max-runs` flag or `ZEROHEAD_MAX_RUNS` variable into a process override.
fn resolve_max_runs_override(
    value: Option<usize>,
    source: Option<ValueSource>,
) -> Option<MaxRunsOverride> {
    value.map(|value| match source {
        Some(ValueSource::EnvVariable) => MaxRunsOverride::Env(value),
        _ => MaxRunsOverride::Flag(value),
    })
}

/// A server bound to every interface is reached through loopback.
fn local_address(bind: IpAddr, port: u16) -> SocketAddr {
    let ip = match bind {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, port)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `service install` keeps the unit's settings unless one is given; a global flag given
    /// after the subcommand counts as given.
    #[test]
    fn a_global_flag_after_the_subcommand_counts_as_given() {
        for args in [
            &["zerohead", "service", "install", "--port", "5000"][..],
            &["zerohead", "--port", "5000", "service", "install"][..],
        ] {
            let matches = Cli::command().try_get_matches_from(args).unwrap();
            assert_eq!(
                matches.value_source("port"),
                Some(ValueSource::CommandLine),
                "{args:?}"
            );
        }
        let matches = Cli::command()
            .try_get_matches_from(["zerohead", "service", "install"])
            .unwrap();
        assert_ne!(matches.value_source("port"), Some(ValueSource::CommandLine));
    }

    /// The words a scheduled task (and a test service) puts after `serve`, and the helper's
    /// command line the server builds, are what this program reads, whatever the environment.
    #[test]
    fn the_service_and_the_helper_are_named_by_arguments_this_program_reads() {
        let cli = Cli::try_parse_from([
            "zerohead",
            "serve",
            "--no-pairing-code",
            "--service-name",
            "zerohead-test",
            "--service-runtime",
        ])
        .unwrap();
        let Command::Serve {
            service_name,
            service_runtime,
            ..
        } = cli.command
        else {
            panic!("not serve")
        };
        assert_eq!(service_name.as_deref(), Some("zerohead-test"));
        assert!(service_runtime);

        let service =
            zerohead_runner::platform::service::Service::new("zerohead-test", true).unwrap();
        let helper = zerohead_server::update::Helper {
            program: PathBuf::from("zerohead"),
            to: "0.7.0".into(),
            home: PathBuf::from("data"),
        };
        let args = zerohead_server::update::helper_args(&service, &helper);
        let cli = Cli::try_parse_from(std::iter::once("zerohead".into()).chain(args)).unwrap();
        assert_eq!(cli.home.as_deref(), Some(std::path::Path::new("data")));
        let Command::Update {
            finish,
            service,
            to,
            service_runtime,
            ..
        } = cli.command
        else {
            panic!("not update")
        };
        assert!(finish && service_runtime);
        assert_eq!(service.as_deref(), Some("zerohead-test"));
        assert_eq!(to.as_deref(), Some("0.7.0"));
    }

    /// Only a service that names itself on the command line (Windows' task) makes `serve` write
    /// its own log and let go of the console. The variable a terminal may have kept from a test
    /// still names the service for updates, as it did before, but leaves the terminal alone.
    #[test]
    fn only_a_name_on_the_command_line_sends_the_output_to_the_log() {
        let given = |name: &str| Some(name.to_owned());
        let (service, own_log) = served_by(given("zerohead-test"), true, None, None).unwrap();
        let service = service.unwrap();
        assert_eq!(
            (service.name.as_str(), service.runtime, own_log),
            ("zerohead-test", true, true)
        );

        let (service, own_log) =
            served_by(None, false, given("zerohead-test"), given("1")).unwrap();
        let service = service.unwrap();
        assert_eq!(
            (service.name.as_str(), service.runtime, own_log),
            ("zerohead-test", true, false)
        );
        let (service, _) = served_by(None, false, given("zerohead"), given("no")).unwrap();
        assert!(!service.unwrap().runtime);

        // A bad name in the variable is no service, as before; on the command line it is refused.
        assert!(
            served_by(None, false, given("a b"), None)
                .unwrap()
                .0
                .is_none()
        );
        assert!(served_by(given("a b"), false, None, None).is_err());
        assert!(
            served_by(None, false, None, given("1"))
                .unwrap()
                .0
                .is_none()
        );
    }

    #[test]
    fn on_windows_the_data_folder_is_in_the_local_profile_folder() {
        let native = || Ok(PathBuf::from("roaming"));
        let local = Some(PathBuf::from("local"));
        assert_eq!(
            default_data_parent(true, local.clone(), native).unwrap(),
            PathBuf::from("local")
        );
        assert_eq!(
            default_data_parent(true, None, native).unwrap(),
            PathBuf::from("roaming"),
            "without the variable, today's choice"
        );
        assert_eq!(
            default_data_parent(true, Some(PathBuf::new()), native).unwrap(),
            PathBuf::from("roaming")
        );
        assert_eq!(
            default_data_parent(false, local, native).unwrap(),
            PathBuf::from("roaming"),
            "only Windows"
        );
    }

    #[test]
    fn resolve_max_runs_override_distinguishes_flag_env_and_omitted() {
        assert_eq!(resolve_max_runs_override(None, None), None);
        assert_eq!(
            resolve_max_runs_override(Some(5), Some(ValueSource::CommandLine)),
            Some(MaxRunsOverride::Flag(5))
        );
        assert_eq!(
            resolve_max_runs_override(Some(6), Some(ValueSource::EnvVariable)),
            Some(MaxRunsOverride::Env(6))
        );

        let matches = Cli::command()
            .try_get_matches_from(["zerohead", "serve", "--max-runs", "7"])
            .unwrap();
        let source = matches
            .subcommand_matches("serve")
            .and_then(|sub| sub.value_source("max_runs"));
        assert_eq!(source, Some(ValueSource::CommandLine));
        let cli = Cli::from_arg_matches(&matches).unwrap();
        let Command::Serve { max_runs, .. } = cli.command else {
            panic!("not serve");
        };
        assert_eq!(
            resolve_max_runs_override(max_runs, source),
            Some(MaxRunsOverride::Flag(7))
        );
    }
}
