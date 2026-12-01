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
    if let Some(warning) = key_file_warning(
        cfg!(windows),
        &absolute(home),
        profile_folder().as_deref(),
        roaming_folder().as_deref(),
    ) {
        eprintln!("WARNING: {warning}");
    }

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
                // The service did not answer this time: keep asking until the code expires.
                Err(LinkError::Request) => {}
                Err(error) => bail!("the sign-in failed: {error}"),
            }
        };
        let account = account_info(&cfg, &session)
            .await
            .map_err(|error| anyhow::anyhow!("could not read the account: {error}"))?;

        // The new sign-in is approved: only now let go of the old link, which frees its place
        // in the plan.
        let unlinked_previous = match &previous {
            Some(previous) => unlink_previous(previous).await,
            None => false,
        };

        let keys = generate_computer_keys();
        let registered = register_computer(&cfg, &session, &name, &keys).await;
        let computer = match registered {
            Ok(computer) => computer,
            Err(error) => {
                sign_out(&cfg, &session).await;
                if unlinked_previous {
                    // The old link is dead at the service now; don't leave it looking usable.
                    let _ = connect_link::remove(home);
                    bail!(
                        "{}. This computer is now unlinked: the previous link was removed at the service. Link it again with `zerohead connect --url {}`.",
                        register_error(&error),
                        url.as_str().trim_end_matches('/')
                    );
                }
                bail!("{}", register_error(&error));
            }
        };
        sign_out(&cfg, &session).await;
        drop(session);
        let stored = StoredLink {
            service_url: url.as_str().trim_end_matches('/').to_owned(),
            computer,
            keys,
            account,
            linked_at: now_ms(),
        };
        // A running server removes the previous link's devices from the list when it sees the
        // file change.
        connect_link::save(home, &stored).context("could not store the link")?;
        println!(
            "Linked to {} ({}) as \"{name}\".",
            stored.account.email, stored.service_url
        );
        println!("A running `zerohead serve` connects within a second; otherwise it connects when it starts.");
        Ok(())
    })
}

fn register_error(error: &LinkError) -> String {
    match error {
        LinkError::PlanLimit => "the account's plan allows no more computers. Unlink one in your Connect account, or run this again with --relink on the computer that is linked now".to_owned(),
        error => format!("could not link this computer: {error}"),
    }
}

/// Signs the account session out at the service. The computer never needs it again; a failure
/// only leaves it to expire.
async fn sign_out(cfg: &ConnectConfig, session: &zerohead_link::AccountSession) {
    let _ = tokio::time::timeout(UNLINK_TIMEOUT, zerohead_link::sign_out(cfg, session)).await;
}

/// `true` when the service removed the previous registration.
async fn unlink_previous(previous: &StoredLink) -> bool {
    let Ok(url) = connect_link::service_url(&previous.service_url) else {
        return false;
    };
    let Ok(cfg) = ConnectConfig::new(url) else {
        return false;
    };
    match tokio::time::timeout(
        UNLINK_TIMEOUT,
        unlink_this_computer(&cfg, &previous.computer),
    )
    .await
    {
        Ok(Ok(())) => {
            println!("The previous link was removed at the service.");
            true
        }
        _ => {
            println!(
                "The previous link could not be removed at the service; remove it in your Connect account."
            );
            false
        }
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
    // A running server removes the Connect devices from the list when it sees the file go;
    // a stopped one does when it next starts.
    connect_link::remove(home).context("could not remove the link file")?;
    println!(
        "Unlinked. A running server drops the relay connection and every remote session within a second."
    );
    Ok(())
}

/// `zerohead connect status`
pub fn status(home: &Path, server: SocketAddr) -> Result<()> {
    let linked = connect_link::load(home);
    if let Some(warning) = key_file_warning(
        cfg!(windows),
        &absolute(home),
        profile_folder().as_deref(),
        roaming_folder().as_deref(),
    ) {
        println!("Warning: {}", warning.lines().next().unwrap_or(warning));
    }
    match &linked {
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
            if let Some(hint) = link_hint(matches!(linked, Ok(Some(_))), &status) {
                println!("{hint}");
            }
        }
    } else {
        println!("Server: not running at http://{server}");
    }
    let current = match &linked {
        Ok(Some(stored)) => Some(stored.computer.computer_id.as_str()),
        _ => None,
    };
    let devices = store.list_connect_devices(current)?;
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

/// What to say when the running server's status and the link file disagree: the server reads
/// the file every half second.
fn link_hint(file_linked: bool, status: &ConnectStatus) -> Option<&'static str> {
    match (file_linked, status.linked) {
        (true, false) if status.relay == RelayState::NotLinked => {
            Some("The server has not picked up the link yet.")
        }
        (false, true) => Some("The server has not seen the unlinking yet."),
        _ => None,
    }
}

fn absolute(path: &Path) -> std::path::PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The user's roaming profile folder on Windows (`%APPDATA%`), which may be copied to a file
/// server.
fn roaming_folder() -> Option<std::path::PathBuf> {
    std::env::var_os("APPDATA").map(std::path::PathBuf::from)
}

/// The user's profile folder on Windows.
fn profile_folder() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE").map(std::path::PathBuf::from)
}

/// On Windows the link file's privacy rests on its folder's access list (zerohead sets none of
/// its own). A data folder under the user's local profile is private to the user; one under the
/// roaming profile may be copied to a file server, and one elsewhere may not be private at all.
/// The check compares the paths' text: it does not follow a link or junction that leads out of
/// the profile. `None` when there is nothing to warn about.
fn key_file_warning(
    windows: bool,
    home: &Path,
    profile: Option<&Path>,
    roaming: Option<&Path>,
) -> Option<&'static str> {
    if !windows {
        return None;
    }
    if roaming.is_some_and(|roaming| is_inside(home, roaming)) {
        return Some(
            "the data folder is in your roaming profile folder.\nThe file with this computer's Connect key may be copied to a file server with your roaming profile. Use a data folder in your local profile (%LOCALAPPDATA%\\zerohead, the default), for example with ZEROHEAD_HOME.",
        );
    }
    if profile.is_some_and(|profile| is_inside(home, profile)) {
        return None;
    }
    Some(
        "the data folder is outside your user profile folder.\nThe file with this computer's Connect key is protected only by that folder's permissions, and other users of this computer may be able to read it. Use a data folder under your profile (the default), or limit the folder to your account.",
    )
}

/// Whether `path` is `folder` or inside it. Windows paths are compared without regard to case.
fn is_inside(path: &Path, folder: &Path) -> bool {
    let fold = |component: std::path::Component<'_>| {
        component.as_os_str().to_string_lossy().to_lowercase()
    };
    let mut path = path.components().map(fold);
    folder
        .components()
        .map(fold)
        .all(|part| path.next().as_deref() == Some(part.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn a_data_folder_outside_the_profile_is_warned_about_on_windows_only() {
        let profile = PathBuf::from("/Users/Alice");
        let roaming = PathBuf::from("/Users/Alice/AppData/Roaming");
        for inside in [
            "/Users/Alice/AppData/Local/zerohead",
            "/users/alice/data",
            "/Users/Alice",
        ] {
            assert!(
                key_file_warning(true, Path::new(inside), Some(&profile), Some(&roaming)).is_none(),
                "{inside}"
            );
        }
        for outside in [
            "/zerohead",
            "/Users/Alicia/zerohead",
            "/Users",
            "/Shared/zerohead",
        ] {
            assert!(
                key_file_warning(true, Path::new(outside), Some(&profile), Some(&roaming))
                    .is_some(),
                "{outside}"
            );
        }
        assert!(key_file_warning(true, Path::new("/Users/Alice/x"), None, None).is_some());
        assert!(key_file_warning(false, Path::new("/zerohead"), Some(&profile), None).is_none());
        // Under the roaming folder, which is inside the profile, it warns too: also the old
        // default when LOCALAPPDATA is missing.
        let warning = key_file_warning(
            true,
            Path::new("/Users/Alice/AppData/Roaming/zerohead"),
            Some(&profile),
            Some(&roaming),
        );
        assert!(warning.is_some_and(|text| text.contains("roaming")));
        assert!(
            key_file_warning(
                false,
                Path::new("/Users/Alice/AppData/Roaming/zerohead"),
                Some(&profile),
                Some(&roaming)
            )
            .is_none()
        );
    }

    fn status(linked: bool, relay: RelayState) -> ConnectStatus {
        ConnectStatus {
            linked,
            service_url: None,
            computer_id: None,
            account: None,
            relay,
            detail: None,
            retry_at: None,
            devices: vec![],
            pairing: None,
        }
    }

    #[test]
    fn status_says_when_the_server_has_not_caught_up_with_the_link_file() {
        assert!(link_hint(true, &status(false, RelayState::NotLinked)).is_some());
        assert!(link_hint(false, &status(true, RelayState::Online)).is_some());
        assert!(link_hint(true, &status(true, RelayState::Online)).is_none());
        assert!(link_hint(false, &status(false, RelayState::NotLinked)).is_none());
        assert!(link_hint(true, &status(false, RelayState::Failed)).is_none());
    }
}
