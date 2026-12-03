//! `<data dir>/connect-remotes.json` — remembered computers.
//!
//! The file holds each remote's device credential and key pair, so it is created with mode 0600
//! on Unix and replaced atomically through a temporary file in the same folder. On Windows the
//! data directory is under the user's profile, whose permissions already keep other users out.
//! A client never sees this struct: it sees [`zerohead_core::RemoteComputer`].

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zerohead_core::{RemoteComputer, RemoteId};
use zeroize::{Zeroize, Zeroizing};

const FILE: &str = "connect-remotes.json";
/// The mutators write through this name. Until they land, only the store tests call [`save`].
#[allow(dead_code)]
const TEMPORARY: &str = "connect-remotes.json.tmp";

/// One remembered computer, including the secrets a client must not see.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct StoredRemote {
    pub id: RemoteId,
    pub name: String,
    pub computer_id: String,
    pub computer_public_key: Vec<u8>,
    pub device_id: String,
    pub private_key: Vec<u8>,
    pub public_key: Vec<u8>,
    pub credential: String,
    pub added_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_connected_at: Option<i64>,
}

impl StoredRemote {
    /// The view a client is allowed to have.
    pub(crate) fn projected(&self) -> RemoteComputer {
        RemoteComputer {
            id: self.id.clone(),
            name: self.name.clone(),
            computer_id: self.computer_id.clone(),
            device_id: self.device_id.clone(),
            added_at: self.added_at,
            last_connected_at: self.last_connected_at,
        }
    }
}

impl std::fmt::Debug for StoredRemote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredRemote")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("computer_id", &self.computer_id)
            .field("computer_public_key", &"[REDACTED]")
            .field("device_id", &self.device_id)
            .field("private_key", &"[REDACTED]")
            .field("public_key", &"[REDACTED]")
            .field("credential", &"[REDACTED]")
            .field("added_at", &self.added_at)
            .field("last_connected_at", &self.last_connected_at)
            .finish()
    }
}

impl Zeroize for StoredRemote {
    fn zeroize(&mut self) {
        self.computer_public_key.zeroize();
        self.private_key.zeroize();
        self.public_key.zeroize();
        self.credential.zeroize();
    }
}

impl Drop for StoredRemote {
    fn drop(&mut self) {
        self.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
struct File {
    remotes: Vec<StoredRemote>,
}

/// The path of the remotes file in a data directory.
pub(crate) fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

/// The remembered computers. A missing file is an empty list. A file that cannot be read or
/// parsed is an error whose text does not include the file's contents.
pub(crate) fn load(home: &Path) -> Result<Vec<StoredRemote>, String> {
    let file_path = path(home);
    match std::fs::metadata(&file_path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("could not read {FILE}: {error}")),
    }
    tighten(&file_path).map_err(|error| format!("could not read {FILE}: {error}"))?;
    let bytes = Zeroizing::new(
        std::fs::read(&file_path).map_err(|error| format!("could not read {FILE}: {error}"))?,
    );
    let file: File = serde_json::from_slice(&bytes).map_err(|_| format!("{FILE} is not valid"))?;
    Ok(file.remotes)
}

/// Writes the list, replacing any other one.
///
/// The mutators are the callers. The store tests call it already; the library build does not yet.
#[allow(dead_code)]
pub(crate) fn save(home: &Path, remotes: &[StoredRemote]) -> std::io::Result<()> {
    std::fs::create_dir_all(home)?;
    let temporary = home.join(TEMPORARY);
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary)?;
    let json = Zeroizing::new(
        serde_json::to_vec_pretty(&File {
            remotes: remotes.to_vec(),
        })
        .map_err(std::io::Error::other)?,
    );
    file.write_all(&json)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(temporary, path(home))
}

/// On Unix, a file that anyone but its owner can read or write is made owner-only (0600).
#[cfg(unix)]
fn tighten(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = std::fs::metadata(path)?.permissions().mode();
    if mode & 0o077 != 0 {
        tracing::warn!(
            mode = format_args!("{:o}", mode & 0o777),
            "connect-remotes.json was open to other users; it is now private to its owner"
        );
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn tighten(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made_up_credential() -> String {
        format!("zhd-test-{}-{}", std::process::id(), 48_001)
    }

    fn sample(credential: &str) -> StoredRemote {
        StoredRemote {
            id: zerohead_core::RemoteId::from("018f0b1c-2d3e-7f4a-8b5c-6d7e8f901234"),
            name: "Home".into(),
            computer_id: "computer-1".into(),
            computer_public_key: vec![0x04; 65],
            device_id: "device-1".into(),
            private_key: vec![0x11; 32],
            public_key: vec![0x22; 65],
            credential: credential.to_owned(),
            added_at: 10,
            last_connected_at: None,
        }
    }

    #[test]
    fn the_file_is_created_private_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).unwrap().is_empty());
        let credential = made_up_credential();
        let remote = sample(&credential);
        save(dir.path(), std::slice::from_ref(&remote)).unwrap();
        save(dir.path(), std::slice::from_ref(&remote)).unwrap();
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].credential, credential);
        assert_eq!(loaded[0].private_key, remote.private_key);
        assert!(!dir.path().join("connect-remotes.json.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_file_open_to_others_is_tightened_on_load() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let credential = made_up_credential();
        let remote = sample(&credential);
        save(dir.path(), std::slice::from_ref(&remote)).unwrap();
        std::fs::set_permissions(path(dir.path()), std::fs::Permissions::from_mode(0o644)).unwrap();
        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded[0].credential, credential);
        let mode = std::fs::metadata(path(dir.path()))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        let shown = format!("{:?}", loaded[0]);
        assert!(!shown.contains(&credential));
        assert!(!shown.contains("17, 17"), "{shown}");
    }

    #[test]
    fn debug_redacts_secrets_and_drop_wipes_them() {
        let credential = made_up_credential();
        let mut remote = sample(&credential);
        let shown = format!("{remote:?}");
        assert!(!shown.contains(&credential), "{shown}");
        assert!(!shown.contains("private_key: [17"), "{shown}");
        remote.zeroize();
        assert!(remote.credential.is_empty());
        assert!(remote.private_key.is_empty());
        assert!(remote.public_key.is_empty());
    }

    #[test]
    fn a_bad_file_does_not_echo_its_contents() {
        let dir = tempfile::tempdir().unwrap();
        let credential = made_up_credential();
        std::fs::write(path(dir.path()), format!("{{ not json {credential}")).unwrap();
        let error = load(dir.path()).unwrap_err();
        assert!(!error.contains(&credential), "{error}");
    }
}
