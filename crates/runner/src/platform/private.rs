//! Files that hold keys, made this user's only (`plan/19` §6): mode `0600` (`0700` for a folder)
//! on macOS and Linux; on Windows an access list with one entry, this user with full control, and
//! nothing inherited from the folder. This is the Windows form of `0600`.
//!
//! The callers make a file private before they write a secret into it, and again when they read
//! one that may have come back from a copy or a backup. A failure is an error: the caller refuses
//! the file rather than use a key others may read.

use std::io;
use std::path::Path;

/// Makes `path` (a file or a folder) this user's only. `Ok(true)` when it changed anything that
/// could be seen (on Unix: the mode was wider); on Windows it is always rewritten and `Ok(false)`.
pub fn make_private(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let meta = std::fs::metadata(path)?;
        let wanted = if meta.is_dir() { 0o700 } else { 0o600 };
        if meta.permissions().mode() & 0o777 & !wanted == 0 {
            return Ok(false);
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(wanted))?;
        Ok(true)
    }
    #[cfg(windows)]
    {
        let sid = super::service::user_sid()?;
        let dir = std::fs::metadata(path)?.is_dir();
        for args in icacls_args(path, &sid, dir) {
            let output = std::process::Command::new("icacls")
                .args(&args)
                .creation_flags(0x0800_0000)
                .output()?;
            if !output.status.success() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "could not make {} private to this user (icacls exit {})",
                        path.display(),
                        output.status
                    ),
                ));
            }
        }
        Ok(false)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "cannot make a file private on this system",
        ))
    }
}

#[cfg(windows)]
use std::os::windows::process::CommandExt as _;

/// The two `icacls` calls: first every entry another program added is dropped (`/reset`), then
/// inheritance is cut and this user alone is granted full control (folders: for what is made in
/// them too). Each is checked by its exit status, never by its words.
#[cfg(any(windows, test))]
fn icacls_args(path: &Path, sid: &str, dir: bool) -> [Vec<std::ffi::OsString>; 2] {
    let grant = if dir {
        format!("*{sid}:(OI)(CI)F")
    } else {
        format!("*{sid}:F")
    };
    [
        vec![path.into(), "/reset".into(), "/q".into()],
        vec![
            path.into(),
            "/inheritance:r".into(),
            "/grant:r".into(),
            grant.into(),
            "/q".into(),
        ],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_drops_every_other_entry_and_grants_this_user_alone() {
        let [reset, grant] = icacls_args(
            Path::new(r"C:\Users\Zoë\d\connector.key"),
            "S-1-5-21-1-2-3-1001",
            false,
        );
        let words = |args: &[std::ffi::OsString]| {
            args.iter()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            words(&reset),
            [r"C:\Users\Zoë\d\connector.key", "/reset", "/q"]
        );
        assert_eq!(
            words(&grant),
            [
                r"C:\Users\Zoë\d\connector.key",
                "/inheritance:r",
                "/grant:r",
                "*S-1-5-21-1-2-3-1001:F",
                "/q"
            ]
        );
        let [_, folder] = icacls_args(Path::new(r"C:\t"), "S-1-5-21-1-2-3-1001", true);
        assert_eq!(words(&folder)[3], "*S-1-5-21-1-2-3-1001:(OI)(CI)F");
    }

    #[cfg(unix)]
    #[test]
    fn unix_narrows_a_wide_mode_and_leaves_a_narrow_one() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        std::fs::write(&file, "x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(make_private(&file).unwrap());
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!make_private(&file).unwrap());
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(make_private(dir.path()).unwrap());
        let mode = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }
}
