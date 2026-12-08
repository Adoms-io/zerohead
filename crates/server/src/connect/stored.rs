//! The link to a Connect service, kept in `<data dir>/connect-link.json`: the service address,
//! the computer's credential, its private key and the account it is linked to.
//!
//! The file holds secrets (PROTOCOL.md §7.1 asks for the computer's private key to be kept in
//! 0600 or OS-protected storage), so it is written apart from `instance.sqlite`: created with mode
//! 0600 on Unix, and on Windows created with an access list for this user alone
//! (`zerohead_runner::platform::private`), and replaced atomically through a temporary file in the
//! same folder. On Windows each read checks that list again and narrows a wider one; on Unix the
//! mode is set when the file is written and not read back. The CLI writes it (`zerohead connect`,
//! `zerohead disconnect`); a running server re-reads it every half second, so linking and
//! unlinking reach it without a message from the CLI.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::Url;
use zerohead_link::{AccountInfo, ComputerKeys, ComputerLink};

const FILE: &str = "connect-link.json";
const TEMPORARY: &str = "connect-link.json.tmp";

/// Everything the server needs to run the link.
#[derive(Clone, Serialize, Deserialize)]
pub struct StoredLink {
    /// The service's origin, as validated by [`service_url`].
    pub service_url: String,
    pub computer: ComputerLink,
    pub keys: ComputerKeys,
    pub account: AccountInfo,
    pub linked_at: i64,
}

impl std::fmt::Debug for StoredLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredLink")
            .field("service_url", &self.service_url)
            .field("computer", &self.computer)
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

/// The path of the link file in a data directory.
pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The stored link, `None` when the install is not linked. A file that cannot be read or
/// parsed is an error: the server reports it and makes no connection.
pub fn load(home: &Path) -> Result<Option<StoredLink>, String> {
    // Windows: the access list is checked on every read (the server reads every half second; the
    // check is two system calls, no process) and narrowed when it is wider; a failure refuses it.
    #[cfg(windows)]
    match zerohead_runner::platform::private::make_private(&path(home)) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("could not read {FILE}: {error}")),
    }
    let bytes = match std::fs::read(path(home)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("could not read {FILE}: {error}")),
    };
    let link: StoredLink =
        serde_json::from_slice(&bytes).map_err(|error| format!("{FILE} is not valid: {error}"))?;
    service_url(&link.service_url).map_err(|error| format!("{FILE}: {error}"))?;
    Ok(Some(link))
}

/// Writes the link, replacing any other one.
pub fn save(home: &Path, link: &StoredLink) -> std::io::Result<()> {
    std::fs::create_dir_all(home)?;
    let temporary = home.join(TEMPORARY);
    let _ = std::fs::remove_file(&temporary);
    #[cfg(not(windows))]
    let mut file = {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&temporary)?
    };
    // Windows: created with an access list for this user alone, before anything is written.
    #[cfg(windows)]
    let mut file = zerohead_runner::platform::private::create_private(&temporary)?;
    let json = serde_json::to_vec_pretty(link).map_err(std::io::Error::other)?;
    file.write_all(&json)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path(home))
}

/// Deletes the link. `false` if there was none.
pub fn remove(home: &Path) -> std::io::Result<bool> {
    match std::fs::remove_file(path(home)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Checks a Connect service address: `https`, or `http` to a loopback address for development
/// and tests; an origin only (no path, query, fragment or credentials), because the access
/// passes' issuer is compared with it exactly.
pub fn service_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw.trim()).map_err(|error| format!("not a URL: {error}"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err("the service address must not contain a user name or password".into());
    }
    if url.path() != "/" || url.query().is_some() || url.fragment().is_some() {
        return Err(
            "the service address must be an origin such as https://connect.example, with no path"
                .into(),
        );
    }
    let loopback = match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => return Err("the service address has no host".into()),
    };
    match url.scheme() {
        "https" => Ok(url),
        "http" if loopback => Ok(url),
        "http" => Err("the service address must use https (plain http is allowed only for a loopback address)".into()),
        other => Err(format!("the service address must use https, not {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_origins_and_loopback_http_are_service_addresses() {
        for good in [
            "https://connect.example",
            "https://connect.example/",
            "https://connect.example:8443",
            "http://127.0.0.1:8787",
            "http://localhost:8787",
            "http://[::1]:8787",
        ] {
            assert!(service_url(good).is_ok(), "{good}");
        }
        for bad in [
            "http://connect.example",
            "http://192.168.1.5:8787",
            "ws://127.0.0.1:8787",
            "ftp://connect.example",
            "https://connect.example/base",
            "https://connect.example/?x=1",
            "https://connect.example/#x",
            "https://user:pass@connect.example",
            "connect.example",
            "",
        ] {
            assert!(service_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_link_file_round_trips_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).unwrap().is_none());
        let link = StoredLink {
            service_url: "https://connect.example".into(),
            computer: ComputerLink {
                computer_id: "c".into(),
                user_id: "u".into(),
                credential: "zhc_secret".into(),
            },
            keys: zerohead_link::generate_computer_keys(),
            account: AccountInfo {
                id: "u".into(),
                email: "owner@example.test".into(),
                name: "Owner".into(),
            },
            linked_at: 1,
        };
        save(dir.path(), &link).unwrap();
        save(dir.path(), &link).unwrap();
        let loaded = load(dir.path()).unwrap().unwrap();
        assert_eq!(loaded.computer.credential, "zhc_secret");
        assert_eq!(loaded.keys.public_key, link.keys.public_key);
        assert!(!format!("{loaded:?}").contains("zhc_secret"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(path(dir.path()), b"{").unwrap();
        assert!(load(dir.path()).is_err());
        assert!(remove(dir.path()).unwrap());
        assert!(!remove(dir.path()).unwrap());
    }
}
