//! A per-run MCP config that only the current user can read.
//!
//! Claude Code takes `--mcp-config` as inline JSON or as a file path. Inline JSON puts the
//! bearer token in the process list. The file is created after the executable is resolved, with
//! an unpredictable name, and removed when this value is dropped.

use std::fs::{self, Permissions};
use std::io;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

pub(crate) struct PrivateFile {
    path: PathBuf,
    dir: PathBuf,
}

impl PrivateFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }
}

impl Drop for PrivateFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_dir(&self.dir);
    }
}

pub(crate) fn write(contents: &str) -> io::Result<PrivateFile> {
    let root = std::env::temp_dir();
    let mut last = None;
    for _ in 0..8 {
        let dir = root.join(format!("zerohead-mcp-{}", random_name()?));
        match create_dir_private(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                last = Some(error);
                continue;
            }
            Err(error) => return Err(error),
        }
        let path = dir.join("mcp.json");
        if let Err(error) = write_private(&path, contents) {
            let _ = fs::remove_dir(&dir);
            return Err(error);
        }
        return Ok(PrivateFile { path, dir });
    }
    Err(last.unwrap_or_else(|| io::Error::other("could not create a private directory")))
}

fn create_dir_private(dir: &Path) -> io::Result<()> {
    fs::create_dir(dir)?;
    if let Err(error) = restrict(dir, 0o700) {
        let _ = fs::remove_dir(dir);
        return Err(error);
    }
    Ok(())
}

fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    fs::write(path, contents)?;
    if let Err(error) = restrict(path, 0o600) {
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

fn random_name() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| io::Error::other(error.to_string()))?;
    let mut name = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        name.push_str(&format!("{byte:02x}"));
    }
    Ok(name)
}

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(mode))
}

/// `mode` is the unix mode the caller asked for. Windows expresses "current user only" through
/// the ACL instead, and a failure here fails the run (the file is not left behind).
#[cfg(windows)]
fn restrict(path: &Path, _mode: u32) -> io::Result<()> {
    let user = std::env::var("USERNAME").map_err(|error| io::Error::other(error.to_string()))?;
    let mut command = std::process::Command::new("icacls");
    command
        .arg(path)
        .arg("/inheritance:r")
        .arg("/grant:r")
        .arg(format!("{user}:(F)"))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "icacls failed for {}",
            path.display()
        )))
    }
}

#[cfg(not(any(unix, windows)))]
fn restrict(path: &Path, _mode: u32) -> io::Result<()> {
    let _ = path;
    Err(io::Error::other(
        "this platform cannot restrict the MCP config to the current user",
    ))
}
