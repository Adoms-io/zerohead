//! `<data dir>/connect-remotes.json` — remembered computers.
//!
//! The file holds each remote's device credential and key pair, so it is created with mode 0600
//! on Unix and replaced atomically through a temporary file in the same folder. On Windows the
//! data directory is under the user's profile, whose permissions already keep other users out.
//! A client never sees this struct: it sees [`zerohead_core::RemoteComputer`].

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use zerohead_core::{RemoteComputer, RemoteId};
use zeroize::{Zeroize, Zeroizing};

const FILE: &str = "connect-remotes.json";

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
/// The temporary file has a unique name in `home` and is removed if the write does not finish,
/// so a second process cannot rename a half-written file into place and a failed write does not
/// leave the secrets on disk.
pub(crate) fn save(home: &Path, remotes: &[StoredRemote]) -> std::io::Result<()> {
    warn_windows_home(home);
    std::fs::create_dir_all(home)?;
    let temporary = temporary_path(home);
    let mut written = TemporaryFile {
        path: temporary.clone(),
        finished: false,
    };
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
    // Windows: created with an access list for this user alone, before the secrets are written
    // (`TemporaryFile` removes it on failure).
    #[cfg(windows)]
    let mut file = zerohead_runner::platform::private::create_private(&temporary)?;
    let json = Zeroizing::new(
        serde_json::to_vec_pretty(&File {
            remotes: remotes.to_vec(),
        })
        .map_err(std::io::Error::other)?,
    );
    file.write_all(&json)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path(home))?;
    written.finished = true;
    Ok(())
}

/// A temporary file removed on drop unless [`save`] renamed it into place.
struct TemporaryFile {
    path: PathBuf,
    finished: bool,
}

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        if !self.finished {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn temporary_path(home: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    home.join(format!(".connect-remotes.{}.{n}.tmp", std::process::id()))
}

/// On Windows, a data folder outside the user profile, or inside the roaming profile, does not
/// keep this file as private as `%LOCALAPPDATA%`. The check compares path text and does not
/// follow a link that leads out of the profile.
fn warn_windows_home(home: &Path) {
    if !cfg!(windows) {
        return;
    }
    let non_empty = |key: &str| {
        std::env::var_os(key)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let profile = non_empty("USERPROFILE");
    let roaming = non_empty("APPDATA");
    if let Some(warning) =
        windows_profile_warning(true, home, profile.as_deref(), roaming.as_deref())
    {
        tracing::warn!("{warning}");
    }
}

/// `Some` when `windows` and `home` is inside the roaming profile, or outside the user profile.
/// `None` on any other system, and when `home` is in the local profile.
pub(crate) fn windows_profile_warning(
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
            "the data folder is in your roaming profile folder.\nThe file that remembers other computers may be copied to a file server with your roaming profile. Use a data folder in your local profile (%LOCALAPPDATA%\\zerohead, the default), for example with ZEROHEAD_HOME.",
        );
    }
    if profile.is_some_and(|profile| is_inside(home, profile)) {
        return None;
    }
    Some(
        "the data folder is outside your user profile folder.\nThe file that remembers other computers is protected only by that folder's permissions, and other users of this computer may be able to read it. Use a data folder under your profile (the default), or limit the folder to your account.",
    )
}

/// Whether `path` is `folder` or inside it. Windows paths are compared without regard to case.
/// An empty `folder` matches nothing.
fn is_inside(path: &Path, folder: &Path) -> bool {
    let fold = |component: std::path::Component<'_>| {
        component.as_os_str().to_string_lossy().to_lowercase()
    };
    let mut folder = folder.components().map(fold).peekable();
    if folder.peek().is_none() {
        return false;
    }
    let mut path = path.components().map(fold);
    folder.all(|part| path.next().as_deref() == Some(part.as_str()))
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

/// On Windows the file is given its access list for this user alone again, each time it is read:
/// it may have come back from a copy. A failure refuses the file.
#[cfg(not(unix))]
fn tighten(path: &Path) -> std::io::Result<()> {
    zerohead_runner::platform::private::make_private(path).map(drop)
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
        assert!(
            std::fs::read_dir(dir.path()).unwrap().all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            }),
            "a temporary file was left behind"
        );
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

    #[cfg(unix)]
    #[test]
    fn a_failed_save_removes_its_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the real file should be makes `rename` fail.
        std::fs::create_dir_all(path(dir.path())).unwrap();
        let error = save(
            dir.path(),
            std::slice::from_ref(&sample(&made_up_credential())),
        );
        assert!(error.is_err(), "renaming onto a directory should fail");
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "the temporary file was left behind: {leftovers:?}"
        );
    }

    #[test]
    fn windows_warns_outside_the_profile_and_in_the_roaming_profile() {
        let profile = PathBuf::from("/Users/Alice");
        let roaming = PathBuf::from("/Users/Alice/AppData/Roaming");
        for inside in [
            "/Users/Alice/AppData/Local/zerohead",
            "/users/alice/data",
            "/Users/Alice",
        ] {
            assert!(
                windows_profile_warning(true, Path::new(inside), Some(&profile), Some(&roaming))
                    .is_none(),
                "{inside}"
            );
        }
        let roaming_home = Path::new("/Users/Alice/AppData/Roaming/zerohead");
        let roaming_warning =
            windows_profile_warning(true, roaming_home, Some(&profile), Some(&roaming))
                .expect("roaming profile");
        assert!(roaming_warning.contains("roaming profile"));
        let outside = windows_profile_warning(
            true,
            Path::new("/var/zerohead"),
            Some(&profile),
            Some(&roaming),
        )
        .expect("outside the profile");
        assert!(outside.contains("outside your user profile"));
        assert!(
            windows_profile_warning(false, Path::new("/var/zerohead"), Some(&profile), None)
                .is_none()
        );
    }

    #[test]
    fn empty_windows_profile_or_roaming_paths_do_not_match() {
        let profile = PathBuf::from("/Users/Alice");
        let empty = PathBuf::from("");
        assert!(
            windows_profile_warning(
                true,
                Path::new("/Users/Alice/AppData/Local/zerohead"),
                Some(&profile),
                Some(&empty),
            )
            .is_none(),
            "empty APPDATA must not trigger a false roaming-profile warning"
        );
        let outside = windows_profile_warning(true, Path::new("/var/zerohead"), Some(&empty), None)
            .expect("empty USERPROFILE must not suppress the outside-profile warning");
        assert!(outside.contains("outside your user profile"), "{outside}");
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
