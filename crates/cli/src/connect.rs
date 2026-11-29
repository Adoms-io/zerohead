//! `zerohead connect` and `zerohead disconnect`: linking the install to a Connect service.
//!
//! These commands change only the data directory: the link file (`connect-link.json`) and the
//! Connect devices in `instance.sqlite`. A running server notices within half a second, so it
//! needs no message from here, and unlinking works whether or not the service can be reached.

use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use zerohead_core::{ConnectStatus, RelayState, enum_str, now_ms};
use zerohead_link::{
    ConnectConfig, LinkError, LoginPoll, account_info, generate_computer_keys, poll_device_login,
    register_computer, start_device_login, unlink_this_computer,
};
use zerohead_server::connect_link::{self, StoredLink};
use zerohead_store::Store;

/// How long `disconnect` waits for the service before unlinking locally anyway.
const UNLINK_TIMEOUT: Duration = Duration::from_secs(10);

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?)
}

fn default_name() -> String {
    let name = ["ZEROHEAD_COMPUTER_NAME", "COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|key| {
            std::env::var(key)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "zerohead computer".to_owned());
    name.trim().chars().take(100).collect()
}

/// `zerohead connect --url <address> [--relink] [--name <name>]`
pub fn link(home: &Path, url: Option<&str>, relink: bool, name: Option<&str>) -> Result<()> {
    let existing = connect_link::load(home);
    if let Ok(Some(current)) = &existing
        && !relink
    {
        println!(
            "Already linked to {} at {}. Nothing changed; run `zerohead connect --relink --url <address>` to link again.",
            current.account.email, current.service_url
        );
        return Ok(());
    }
    if let Err(error) = &existing
        && !relink
    {
        bail!("{error}. Run `zerohead disconnect`, or link again with --relink.");
    }
    let Some(url) = url else {
        bail!(
            "give the Connect service address with --url, for example --url https://connect.example"
        );
    };
    let url = connect_link::service_url(url).map_err(anyhow::Error::msg)?;
    let name = name.map(str::to_owned).unwrap_or_else(default_name);
    let previous = existing.ok().flatten();

    runtime()?.block_on(async {
        let cfg = ConnectConfig::new(url.clone()).context("the service address is not usable")?;
        let login = start_device_login(&cfg)
            .await
            .map_err(|error| anyhow::anyhow!("could not reach the Connect service at {url}: {error}"))?;
        println!("To link this computer, open {}", login.verification_uri);
        println!("and enter the code {}", login.user_code);
        println!("Approve it only if you started this sign-in yourself.");
        let _ = std::io::stdout().flush();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(login.expires_in);
        let session = loop {
            if tokio::time::Instant::now() >= deadline {
                bail!("the code expired; run the command again");
            }
            match poll_device_login(&cfg, &login).await {
                Ok(LoginPoll::Approved(session)) => break session,
                Ok(LoginPoll::Pending | LoginPoll::SlowDown) => {}
                Ok(LoginPoll::Denied) => bail!("the sign-in was denied"),
                Ok(LoginPoll::Expired) => bail!("the code expired; run the command again"),
                Err(error) => bail!("the sign-in failed: {error}"),
            }
        };
        let account = account_info(&cfg, &session)
            .await
            .map_err(|error| anyhow::anyhow!("could not read the account: {error}"))?;

        // The new sign-in is approved: only now let go of the old link, which frees its place
        // in the plan.
        if let Some(previous) = &previous {
            unlink_previous(previous).await;
        }

        let keys = generate_computer_keys();
        let computer = match register_computer(&cfg, &session, &name, &keys).await {
            Ok(computer) => computer,
            Err(LinkError::PlanLimit) => bail!(
                "the account's plan allows no more computers. Unlink one in your Connect account, or run this again with --relink on the computer that is linked now"
            ),
            Err(error) => bail!("could not link this computer: {error}"),
        };
        drop(session);
        let stored = StoredLink {
            service_url: url.as_str().trim_end_matches('/').to_owned(),
            computer,
            keys,
            account,
            linked_at: now_ms(),
        };
        connect_link::save(home, &stored).context("could not store the link")?;
        if previous.is_some() {
            Store::open(home)?.remove_connect_devices_from_list()?;
        }
        println!(
            "Linked to {} ({}) as \"{name}\".",
            stored.account.email, stored.service_url
        );
        println!("A running `zerohead serve` connects within a second; otherwise it connects when it starts.");
        Ok(())
    })
}

async fn unlink_previous(previous: &StoredLink) {
    let Ok(url) = connect_link::service_url(&previous.service_url) else {
        return;
    };
    let Ok(cfg) = ConnectConfig::new(url) else {
        return;
    };
    match tokio::time::timeout(
        UNLINK_TIMEOUT,
        unlink_this_computer(&cfg, &previous.computer),
    )
    .await
    {
        Ok(Ok(())) => println!("The previous link was removed at the service."),
        _ => println!(
            "The previous link could not be removed at the service; remove it in your Connect account."
        ),
    }
}

/// `zerohead disconnect`
pub fn disconnect(home: &Path) -> Result<()> {
    let stored = match connect_link::load(home) {
        Ok(Some(stored)) => Some(stored),
        Ok(None) => {
            println!("This computer is not linked to Connect.");
            return Ok(());
        }
        Err(error) => {
            println!("The link file could not be read ({error}); removing it.");
            None
        }
    };
    if let Some(stored) = &stored {
        let told = match connect_link::service_url(&stored.service_url)
            .ok()
            .and_then(|url| ConnectConfig::new(url).ok())
        {
            Some(cfg) => runtime()?.block_on(async {
                tokio::time::timeout(UNLINK_TIMEOUT, unlink_this_computer(&cfg, &stored.computer))
                    .await
            }),
            None => Ok(Err(LinkError::InvalidConfiguration)),
        };
        match told {
            Ok(Ok(())) => println!(
                "The service removed this computer from {}.",
                stored.account.email
            ),
            Ok(Err(error)) => println!(
                "The service could not be told ({error}). This computer is unlinked here anyway; remove it in your Connect account too."
            ),
            Err(_) => println!(
                "The service did not answer. This computer is unlinked here anyway; remove it in your Connect account too."
            ),
        }
    }
    connect_link::remove(home).context("could not remove the link file")?;
    if home.join("instance.sqlite").is_file() {
        Store::open(home)?.remove_connect_devices_from_list()?;
    }
    println!(
        "Unlinked. A running server drops the relay connection and every remote session within a second."
    );
    Ok(())
}

/// `zerohead connect status`
pub fn status(home: &Path, server: SocketAddr) -> Result<()> {
    match connect_link::load(home) {
        Ok(Some(stored)) => {
            println!(
                "Connect: linked to {} at {}",
                stored.account.email, stored.service_url
            );
            println!("Computer: {}", stored.computer.computer_id);
        }
        Ok(None) => println!("Connect: not linked"),
        Err(error) => println!("Connect: the link cannot be used: {error}"),
    }
    let running = crate::health(server).is_some();
    if !home.join("instance.sqlite").is_file() {
        println!("Server: not running at http://{server}");
        return Ok(());
    }
    let store = Store::open(home)?;
    if running {
        println!("Server: running at http://{server}");
        let status = store
            .get_setting(zerohead_server::CONNECT_STATUS_SETTING)?
            .and_then(|json| serde_json::from_str::<ConnectStatus>(&json).ok());
        if let Some(status) = status {
            let mut relay = enum_str(&status.relay);
            if let Some(detail) = &status.detail {
                relay = format!("{relay} ({detail})");
            }
            println!("Relay: {relay}");
            let connected: Vec<_> = status.devices.iter().filter(|d| d.sessions > 0).collect();
            println!("Devices connected now: {}", connected.len());
            if status.relay == RelayState::NotLinked && status.linked {
                println!("The server has not picked up the link yet.");
            }
        }
    } else {
        println!("Server: not running at http://{server}");
    }
    let devices = store.list_connect_devices()?;
    if !devices.is_empty() {
        println!("Connect devices:");
        for device in devices {
            println!(
                "  {}  {}{}",
                device.connect_device_id,
                device.name,
                if device.refused { "  (refused)" } else { "" }
            );
        }
    }
    Ok(())
}

/// `zerohead connect refuse <id>`
pub fn refuse(home: &Path, connect_device_id: &str) -> Result<()> {
    let id = connect_device_id.trim();
    if id.is_empty() || id.len() > 64 {
        bail!("give the device's Connect ID, as `zerohead connect status` lists it");
    }
    Store::open(home)?.refuse_connect_device(id)?;
    println!(
        "Refused {id}. This computer turns its sessions away until `zerohead connect allow {id}`; a running server closes its open sessions within a second."
    );
    Ok(())
}

/// `zerohead connect allow <id>`
pub fn allow(home: &Path, connect_device_id: &str) -> Result<()> {
    let id = connect_device_id.trim();
    if !Store::open(home)?.allow_connect_device(id)? {
        bail!("this computer has no record of a Connect device {id}");
    }
    println!("Allowed {id} again. A running server lets it in within a second.");
    Ok(())
}
