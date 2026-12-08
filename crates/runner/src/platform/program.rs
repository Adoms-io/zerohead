//! Replacing zerohead's own program file (`plan/10` §4, `plan/19` §4). The file names beside the
//! program are `zerohead_update`'s (`NEW_FILE`, `PREVIOUS_FILE`); this module only moves files.
//!
//! On macOS and Linux the old program is kept as a hard link and the new one is renamed over the
//! program: the rename is atomic, and a running program keeps running from its old file.
//!
//! Windows cannot replace or delete a file that a process runs, and a hard link is that same
//! file. It can rename one. So there `zerohead update` renames the program (the command itself)
//! to the previous file and the new one takes its name; for the update helper the server copies
//! the program to the previous file and keeps running from the program, which the helper replaces
//! once it has stopped the server.

use std::io;
use std::path::Path;

/// A swap that did not finish. The program file is whole in every case.
#[derive(Debug)]
pub struct SwapError {
    pub error: io::Error,
    /// An older previous file was removed before the failure.
    pub previous_removed: bool,
}

/// Keeps `program` as `previous` (replacing an older one) and puts `new` in its place. At every
/// moment there is a whole program at `program`, but on Windows for the instant between two
/// renames. Used by `zerohead update` when no service runs.
pub fn swap(program: &Path, new: &Path, previous: &Path) -> Result<(), SwapError> {
    let previous_removed = remove_previous(previous).map_err(|error| SwapError {
        error,
        previous_removed: false,
    })?;
    let done = {
        #[cfg(windows)]
        {
            swap_by_rename(program, new, previous)
        }
        #[cfg(not(windows))]
        {
            std::fs::hard_link(program, previous).and_then(|()| std::fs::rename(new, program))
        }
    };
    done.map_err(|error| SwapError {
        error,
        previous_removed,
    })
}

/// Keeps `program` as `previous` (replacing an older one) and leaves `program` in place, for the
/// update helper to run `previous` while `program` is replaced. On Windows `previous` is a copy,
/// so the file the server runs stays `program` and the file the helper runs is never the one the
/// swap replaces.
pub fn keep_previous(program: &Path, previous: &Path) -> io::Result<()> {
    remove_previous(previous)?;
    #[cfg(windows)]
    {
        keep_by_copy(program, previous)
    }
    #[cfg(not(windows))]
    {
        std::fs::hard_link(program, previous)
    }
}

/// Puts `from` in place of `program` (the helper's swap and its rollback). Both are renames on
/// one folder; on Windows `program` must not be running, which it is not while the service is
/// stopped, and `from` may be (the helper runs the previous file).
pub fn put_in_place(from: &Path, program: &Path) -> io::Result<()> {
    std::fs::rename(from, program)
}

/// `Ok(true)` when an older previous file was there and is gone.
fn remove_previous(previous: &Path) -> io::Result<bool> {
    match std::fs::remove_file(previous) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Windows' swap: the program (running or not) is renamed to `previous`, then `new` takes its
/// name. When the second rename fails the first is undone.
#[cfg(any(windows, test))]
fn swap_by_rename(program: &Path, new: &Path, previous: &Path) -> io::Result<()> {
    std::fs::rename(program, previous)?;
    if let Err(error) = std::fs::rename(new, program) {
        // Back where it was; if even that fails the program is whole under `previous`.
        let _ = std::fs::rename(previous, program);
        return Err(error);
    }
    Ok(())
}

/// Windows' keeping: the program is copied to a temporary name beside it, which is then renamed
/// to `previous`. The running program is never moved, so a helper that never starts (or that the
/// server gives up on) leaves `previous` free to be removed by the next update. When anything
/// fails nothing but the temporary copy was made, and it is removed.
#[cfg(any(windows, test))]
fn keep_by_copy(program: &Path, previous: &Path) -> io::Result<()> {
    let copy = program.with_file_name(".zerohead.copy");
    let _ = std::fs::remove_file(&copy);
    let kept = std::fs::copy(program, &copy).and_then(|_| std::fs::rename(&copy, previous));
    if kept.is_err() {
        let _ = std::fs::remove_file(&copy);
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn the_windows_swap_renames_the_program_aside_and_the_new_one_takes_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let (program, new, previous) = (
            dir.path().join("zerohead.exe"),
            dir.path().join(".zerohead.new.exe"),
            dir.path().join(".zerohead.previous.exe"),
        );
        std::fs::write(&program, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        swap_by_rename(&program, &new, &previous).unwrap();
        assert_eq!(read(&program), "new");
        assert_eq!(read(&previous), "old");
        assert_eq!(
            names(dir.path()),
            [".zerohead.previous.exe", "zerohead.exe"]
        );
    }

    #[test]
    fn a_windows_swap_that_cannot_place_the_new_program_puts_the_old_one_back() {
        let dir = tempfile::tempdir().unwrap();
        let (program, previous) = (
            dir.path().join("zerohead.exe"),
            dir.path().join(".zerohead.previous.exe"),
        );
        std::fs::write(&program, "old").unwrap();
        let missing = dir.path().join(".zerohead.new.exe");
        assert!(swap_by_rename(&program, &missing, &previous).is_err());
        assert_eq!(read(&program), "old");
        assert_eq!(names(dir.path()), ["zerohead.exe"]);
    }

    /// The server runs the program while it is kept: on Windows a running file cannot be deleted,
    /// so the running file must stay the program and the copy become the previous one. Otherwise
    /// a helper that never started would leave the previous file locked to the server, and every
    /// later update would fail to remove it.
    #[test]
    fn the_windows_keeping_leaves_the_running_file_in_place_and_a_copy_as_previous() {
        let dir = tempfile::tempdir().unwrap();
        let (program, previous) = (
            dir.path().join("zerohead.exe"),
            dir.path().join(".zerohead.previous.exe"),
        );
        std::fs::write(&program, "old").unwrap();
        #[cfg(unix)]
        let inode = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&program).unwrap().ino()
        };
        keep_by_copy(&program, &previous).unwrap();
        assert_eq!(read(&program), "old");
        assert_eq!(read(&previous), "old");
        assert_eq!(
            names(dir.path()),
            [".zerohead.previous.exe", "zerohead.exe"]
        );
        #[cfg(unix)]
        {
            // The file that runs keeps the program's name; the previous one is a new file.
            use std::os::unix::fs::MetadataExt;
            assert_eq!(std::fs::metadata(&program).unwrap().ino(), inode);
            assert_ne!(std::fs::metadata(&previous).unwrap().ino(), inode);
        }
        // An older previous file is replaced the same way.
        std::fs::write(&previous, "older").unwrap();
        std::fs::remove_file(&previous).unwrap();
        keep_by_copy(&program, &previous).unwrap();
        assert_eq!(read(&previous), "old");
    }

    #[test]
    fn keeping_a_program_that_is_not_there_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("zerohead.exe");
        let previous = dir.path().join(".zerohead.previous.exe");
        assert!(keep_by_copy(&program, &previous).is_err());
        assert!(names(dir.path()).is_empty());
    }

    #[test]
    fn this_systems_swap_keeps_the_old_program_and_says_when_an_older_copy_went() {
        let dir = tempfile::tempdir().unwrap();
        let (program, new, previous) = (
            dir.path().join("zerohead"),
            dir.path().join(".zerohead.new"),
            dir.path().join(".zerohead.previous"),
        );
        std::fs::write(&program, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        std::fs::write(&previous, "older").unwrap();
        swap(&program, &new, &previous).unwrap();
        assert_eq!(read(&program), "new");
        assert_eq!(read(&previous), "old");
        std::fs::write(&new, "newer").unwrap();
        std::fs::remove_file(&new).unwrap();
        let failed = swap(&program, &new, &previous).unwrap_err();
        assert!(failed.previous_removed);
        assert_eq!(read(&program), "new");
    }

    #[test]
    fn this_systems_keeping_leaves_the_program_whole() {
        let dir = tempfile::tempdir().unwrap();
        let (program, previous) = (
            dir.path().join("zerohead"),
            dir.path().join(".zerohead.previous"),
        );
        std::fs::write(&program, "old").unwrap();
        std::fs::write(&previous, "older").unwrap();
        keep_previous(&program, &previous).unwrap();
        assert_eq!(read(&program), "old");
        assert_eq!(read(&previous), "old");
        // The helper's swap, then its rollback.
        let new = dir.path().join(".zerohead.new");
        std::fs::write(&new, "new").unwrap();
        put_in_place(&new, &program).unwrap();
        assert_eq!(read(&program), "new");
        put_in_place(&previous, &program).unwrap();
        assert_eq!(read(&program), "old");
        assert_eq!(names(dir.path()), ["zerohead"]);
    }
}
