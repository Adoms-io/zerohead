//! `zerohead service install | uninstall | status`: zerohead as a per-user background service
//! (`zerohead_runner::platform::service`). Installing starts the server, waits until it answers,
//! and prints the address and, while no browser is paired, a pairing link.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use zerohead_runner::platform::service::{Installed, Service, ServiceCommand, ServiceState};
use zerohead_store::Store;

/// How long `install` waits for the server to answer.
const PATIENCE: Duration = Duration::from_secs(30);

pub fn install(service: &Service, home: &Path, address: SocketAddr, bind: &str) -> Result<()> {
    // Something else answering at the address would look like this server. Refuse before
    // changing anything, unless it is this service itself (an update).
    let ours = matches!(service.state()?, ServiceState::Installed { ref active, .. } if active == "active");
    if !ours && super::health(address).is_some() {
        bail!(
            "something already answers at http://{address}. Stop it first, or install on another port with --port"
        );
    }
    let program = std::env::current_exe().context("cannot find this program's own path")?;
    let home = std::path::absolute(home)?;
    let args = [
        OsString::from("--home"),
        home.clone().into_os_string(),
        OsString::from("--bind"),
        OsString::from(bind),
        OsString::from("--port"),
        OsString::from(address.port().to_string()),
        OsString::from("serve"),
    ];
    let command = ServiceCommand {
        program: program.clone(),
        args: args.to_vec(),
        path: std::env::var_os("PATH"),
    };
    let unit = match service.install(&command)? {
        Installed::NoManager { reason } => {
            println!("zerohead cannot run as a background service here: {reason}.");
            println!("Start it yourself whenever you want to use it, and keep that terminal open:");
            println!();
            println!("  {} serve", program.display());
            println!();
            println!("It prints its address and a link to pair your browser.");
            return Ok(());
        }
        Installed::Started { unit } => unit,
    };
    let started = Instant::now();
    loop {
        let active = matches!(service.state()?, ServiceState::Installed { ref active, .. } if active == "active");
        if active && super::health(address).is_some() {
            break;
        }
        if started.elapsed() > PATIENCE {
            bail!(
                "the service {name} was started but does not answer at http://{address}. See `journalctl --user -u {name}`",
                name = service.name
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
    println!("Service file: {}", unit.display());
    println!("Data folder: {}", home.display());
    println!("Address: http://localhost:{}", address.port());
    let store = Store::open(&home)?;
    if store.list_devices()?.is_empty() {
        println!();
        println!("Pair this browser: open the link below. The code works once.");
        super::pair(&store, address.port())?;
    } else {
        println!("To pair another browser: zerohead pair");
    }
    Ok(())
}

pub fn uninstall(service: &Service, home: &Path) -> Result<()> {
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
        home.display()
    );
    Ok(())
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
    Ok(())
}
