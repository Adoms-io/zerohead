//! A per-run MCP config that only the current user can read.
//!
//! Claude Code takes `--mcp-config` as inline JSON or as a file path. Inline JSON puts the
//! bearer token in the process list. The directory and the file are created private to the
//! current user before the secret is written, and removed when this value is dropped.
//!
//! On Unix, `tempfile` creates the directory at mode `0700` and the file at mode `0600`.
//! On Windows, both live in the per-user temporary directory. Nothing is written and then
//! locked afterwards, and `icacls` is not used.

use std::io::{self, Write};
use std::path::Path;

/// `file` is dropped first, which closes and deletes it, and then `dir` is removed.
/// On Windows a directory cannot be removed while a file inside it is still open.
pub(crate) struct PrivateFile {
    file: tempfile::NamedTempFile,
    dir: tempfile::TempDir,
}

impl PrivateFile {
    pub(crate) fn path(&self) -> &Path {
        self.file.path()
    }

    #[cfg(test)]
    pub(crate) fn dir(&self) -> &Path {
        self.dir.path()
    }

    fn write_secret(&mut self, contents: &str) -> io::Result<()> {
        self.file.write_all(contents.as_bytes())?;
        self.file.flush()?;
        Ok(())
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        // `file` is declared first, so it is closed and deleted before `dir`. Touch `dir`
        // here so that order stays obvious; the directory itself is removed by its own drop.
        let _ = self.dir.path();
    }
}

pub(crate) fn write(contents: &str) -> io::Result<PrivateFile> {
    let mut file = open_private()?;
    file.write_secret(contents)?;
    Ok(file)
}

/// Creates an empty file that is already private. The secret is written afterwards.
fn open_private() -> io::Result<PrivateFile> {
    let mut dirs = tempfile::Builder::new();
    dirs.prefix("zerohead-mcp-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        dirs.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = dirs.tempdir()?;
    let mut files = tempfile::Builder::new();
    files.prefix("mcp").suffix(".json").rand_bytes(0);
    let file = files.tempfile_in(dir.path())?;
    Ok(PrivateFile { file, dir })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_is_private_and_empty_before_the_secret_is_written() {
        let mut file = open_private().unwrap();
        assert!(file.path().ends_with("mcp.json"));
        assert!(
            file.dir()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("zerohead-mcp-")
        );
        assert!(std::fs::read(file.path()).unwrap().is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(file.path()).unwrap().permissions().mode() & 0o777;
            let dir_mode = std::fs::metadata(file.dir()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "the empty file is already current-user only");
            assert_eq!(
                dir_mode, 0o700,
                "the directory is created current-user only"
            );
        }
        file.write_secret("super-secret-token").unwrap();
        assert_eq!(
            std::fs::read_to_string(file.path()).unwrap(),
            "super-secret-token"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(file.path()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let path = file.path().to_path_buf();
        let dir = file.dir().to_path_buf();
        drop(file);
        assert!(!path.exists());
        assert!(!dir.exists());
    }
}
