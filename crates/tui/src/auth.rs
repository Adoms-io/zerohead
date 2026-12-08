//! Local device credential storage (`<data dir>/tui-device.json`) and automatic local pairing.

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zerohead_core::DeviceId;
use zerohead_core::rpc::{ErrorBody, PairRequest, PairResponse};
use zerohead_store::Store;

use crate::TuiError;

pub const CREDENTIAL_FILE: &str = "tui-device.json";
const TEMPORARY_FILE: &str = "tui-device.json.tmp";
const LOCAL_PAIR_CODE_TTL: Duration = Duration::from_secs(60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(5);

/// Saved terminal device credentials. `Debug` intentionally omits `token`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDevice {
    pub device_id: DeviceId,
    pub token: String,
}

impl std::fmt::Debug for StoredDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredDevice")
            .field("device_id", &self.device_id)
            .finish_non_exhaustive()
    }
}

pub fn credential_path(home: &Path) -> PathBuf {
    home.join(CREDENTIAL_FILE)
}

/// Loads the saved credential from `<data dir>/tui-device.json`, returning `None` if absent.
/// On Unix, tightens permissions back to `0600` on the opened file if wider permissions are
/// found. A failed tighten is an error, and the credential is not used.
pub fn load_device(home: &Path) -> Result<Option<StoredDevice>, TuiError> {
    let path = credential_path(home);
    let mut file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(TuiError::Io(error)),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = file.metadata()?;
        if meta.permissions().mode() & 0o077 != 0 {
            tracing::warn!(
                path = %path.display(),
                "tightening permissions on tui-device.json to 0600"
            );
            // On the same descriptor that is about to be read, so a replaced directory
            // entry is not the file whose mode changes. Failure refuses the credential.
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
    }
    // Windows: this user alone, again, before it is read; a failure refuses the credential.
    #[cfg(windows)]
    zerohead_runner::platform::private::make_private(&path)?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut file, &mut bytes)?;
    let device: StoredDevice = serde_json::from_slice(&bytes)
        .map_err(|error| TuiError::Protocol(format!("{CREDENTIAL_FILE} is not valid: {error}")))?;
    if device.token.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(device))
}

/// Atomically writes `<data dir>/tui-device.json` with mode `0600` on Unix.
pub fn save_device(home: &Path, device: &StoredDevice) -> Result<(), TuiError> {
    std::fs::create_dir_all(home)?;
    let temporary = home.join(TEMPORARY_FILE);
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
    let json = serde_json::to_vec_pretty(device)
        .map_err(|error| TuiError::Protocol(format!("could not encode credentials: {error}")))?;
    file.write_all(&json)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, credential_path(home))?;
    Ok(())
}

/// Deletes `<data dir>/tui-device.json`. Returns `false` if it did not exist.
pub fn remove_device(home: &Path) -> Result<bool, TuiError> {
    match std::fs::remove_file(credential_path(home)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(TuiError::Io(error)),
    }
}

/// Default device name shown in Settings -> Devices: `Terminal (<host>)` or `Terminal`.
pub fn default_device_name() -> String {
    let host = ["ZEROHEAD_COMPUTER_NAME", "COMPUTERNAME", "HOSTNAME"]
        .iter()
        .find_map(|key| {
            std::env::var(key)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        });
    let raw = match host {
        Some(host) => format!("Terminal ({host})"),
        None => "Terminal".to_owned(),
    };
    raw.chars().take(100).collect()
}

fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(HTTP_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .new_agent()
}

/// Checks `/api/health` before mutating `instance.sqlite` with a pairing code.
pub fn check_server_reachable(addr: SocketAddr) -> Result<(), TuiError> {
    let agent = http_agent();
    let response = agent
        .get(format!("http://{addr}/api/health"))
        .call()
        .map_err(|_| TuiError::ServerUnreachable { addr })?;
    if response.status().as_u16() == 200 {
        Ok(())
    } else {
        Err(TuiError::ServerUnreachable { addr })
    }
}

/// Creates a short-lived local pairing code in `<home>/instance.sqlite` and redeems it via
/// `POST http://<addr>/api/pair`, then saves `<home>/tui-device.json`.
pub fn pair_local(
    home: &Path,
    addr: SocketAddr,
    device_name: &str,
) -> Result<StoredDevice, TuiError> {
    if !home.join("instance.sqlite").is_file() {
        return Err(TuiError::NoDataDirectory {
            path: home.to_path_buf(),
        });
    }
    check_server_reachable(addr)?;

    let store = Store::open(home)?;
    let code = store.create_pairing_code(LOCAL_PAIR_CODE_TTL)?;
    let request = PairRequest {
        code,
        device_name: device_name.trim().chars().take(100).collect(),
    };
    let body = serde_json::to_string(&request)
        .map_err(|error| TuiError::Protocol(format!("could not encode pair request: {error}")))?;
    let mut response = http_agent()
        .post(format!("http://{addr}/api/pair"))
        .header("Content-Type", "application/json")
        .send(body)
        .map_err(|_| TuiError::ServerUnreachable { addr })?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|error| TuiError::Protocol(format!("could not read pair response: {error}")))?;

    if status == 200 {
        let paired: PairResponse = serde_json::from_str(&text)
            .map_err(|error| TuiError::Protocol(format!("unexpected pair response: {error}")))?;
        let device = StoredDevice {
            device_id: paired.device_id,
            token: paired.token,
        };
        save_device(home, &device)?;
        return Ok(device);
    }

    let message = serde_json::from_str::<ErrorBody>(&text)
        .map(|body| {
            if status == 401 {
                format!(
                    "{} (the server at http://{addr} may be using a different --home than {})",
                    body.error.message,
                    home.display()
                )
            } else {
                body.error.message
            }
        })
        .unwrap_or_else(|_| format!("HTTP {status}"));
    Err(TuiError::PairingFailed { addr, message })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_device_round_trips_is_private_and_redacts_debug() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_device(dir.path()).unwrap(), None);

        let made_up_token = ["tok", "_", "local", "_", "test", "_", "value"].join("");
        let device = StoredDevice {
            device_id: DeviceId::from("dev-1"),
            token: made_up_token.clone(),
        };
        save_device(dir.path(), &device).unwrap();

        let loaded = load_device(dir.path()).unwrap().unwrap();
        assert_eq!(loaded, device);
        assert!(!format!("{loaded:?}").contains(&made_up_token));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(credential_path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);

            // Widening permissions should be tightened back to 0600 on load.
            std::fs::set_permissions(
                credential_path(dir.path()),
                std::fs::Permissions::from_mode(0o644),
            )
            .unwrap();
            let _ = load_device(dir.path()).unwrap().unwrap();
            let tightened = std::fs::metadata(credential_path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(tightened & 0o777, 0o600);
        }

        assert!(remove_device(dir.path()).unwrap());
        assert!(!remove_device(dir.path()).unwrap());
    }

    #[test]
    fn pair_local_fails_without_existing_instance_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let addr: SocketAddr = "127.0.0.1:9".parse().unwrap();
        let err = pair_local(dir.path(), addr, "Terminal").unwrap_err();
        assert!(matches!(err, TuiError::NoDataDirectory { .. }));
        assert!(
            !dir.path().join("instance.sqlite").exists(),
            "must not create instance.sqlite when missing"
        );
    }
}
