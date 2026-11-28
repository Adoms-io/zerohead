//! The `zerohead` binary: `serve`, `pair` and `status`.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use etcetera::base_strategy::{BaseStrategy, choose_native_strategy};
use zerohead_engine::EngineConfig;
use zerohead_server::{Config, PAIRING_CODE_LIFETIME, Server};
use zerohead_store::Store;

#[derive(Parser)]
#[command(
    name = "zerohead",
    version,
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
        /// How many agent runs may be active at once.
        #[arg(long, env = "ZEROHEAD_MAX_RUNS", default_value_t = 2)]
        max_runs: usize,
        /// The built web app. A placeholder page is served when the folder is missing.
        #[arg(long, env = "ZEROHEAD_WEB_DIR", default_value = "web/dist")]
        web_dir: PathBuf,
    },
    /// Print a one-time pairing code and the pairing URL.
    Pair,
    /// Show whether the server is running and what the data directory holds.
    Status,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let home = match cli.home {
        Some(home) => home,
        None => choose_native_strategy()
            .context("this system has no home directory; set ZEROHEAD_HOME")?
            .data_dir()
            .join("zerohead"),
    };
    match cli.command {
        Command::Serve {
            tick_ms,
            max_runs,
            web_dir,
        } => {
            let config = Config {
                home,
                bind: cli.bind,
                port: cli.port,
                web_dir,
                engine: EngineConfig {
                    tick: Duration::from_millis(tick_ms.max(1)),
                    max_runs,
                    ..EngineConfig::default()
                },
            };
            tokio::runtime::Runtime::new()?.block_on(serve(config))
        }
        Command::Pair => pair(&Store::open(&home)?, cli.port),
        Command::Status => status(&home, local_address(cli.bind, cli.port)),
    }
}

async fn serve(config: Config) -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let home = config.home.clone();
    let server = Server::start(config).await?;
    let address = server.local_address();
    println!("zerohead is listening on http://{address}");
    println!("Data directory: {}", home.display());
    if server.store().list_devices()?.is_empty() {
        println!("No device is paired yet.");
        pair(server.store(), address.port())?;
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

fn status(home: &std::path::Path, address: SocketAddr) -> Result<()> {
    let url = format!("http://{address}");
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(2)))
        .build();
    let health = config.new_agent().get(format!("{url}/api/health")).call();
    match health.and_then(|mut response| response.body_mut().read_to_string()) {
        Ok(body) => println!("Server: running at {url} ({})", body.trim()),
        Err(_) => println!("Server: not running at {url}"),
    }
    println!("Data directory: {}", home.display());
    // Looking must not create anything.
    if !home.join("instance.sqlite").is_file() {
        println!("No data yet: the server has never run with this data directory.");
        return Ok(());
    }
    let store = Store::open(home)?;
    println!("Companies: {}", store.list_companies()?.len());
    println!("Paired devices: {}", store.list_devices()?.len());
    Ok(())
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
