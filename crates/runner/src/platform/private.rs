//! Files that hold keys, made this user's only (`plan/19` §6): mode `0600` (`0700` for a folder)
//! on macOS and Linux; on Windows an access list with one entry, this user with full control, and
//! nothing inherited from the folder. This is the Windows form of `0600`.
//!
//! On Windows a new key file is created with that access list already on it ([`create_private`]),
//! so it is never open to anyone else, not even empty. A file that is read again is checked, and
//! when its list is any other it is replaced in one call that never widens it first
//! ([`make_private`]). A failure is an error: the caller refuses the file rather than use a key
//! others may read.

use std::io;
use std::path::Path;

/// Makes `path` (a file or a folder) this user's only. `Ok(true)` when it changed anything (on
/// Unix the mode was wider, on Windows the access list was another one); `Ok(false)` when it was
/// private already.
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
        let dir = std::fs::metadata(path)?.is_dir();
        let descriptor = windows::Descriptor::for_this_user(dir)?;
        if is_private(&windows::dacl_of(path)?, &descriptor.text) {
            return Ok(false);
        }
        windows::set_dacl(path, &descriptor)?;
        windows::check(path, &descriptor)?;
        Ok(true)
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

/// Creates a new file at `path` (it must not exist) that is this user's only from the moment it
/// exists: mode `0600` on Unix, and on Windows an access list for this user alone given to the
/// file as it is created. The secret is written into the file it returns.
pub fn create_private(path: &Path) -> io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
    }
    #[cfg(windows)]
    {
        let descriptor = windows::Descriptor::for_this_user(false)?;
        let file = windows::create_new(path, &descriptor)?;
        if let Err(error) = windows::check(path, &descriptor) {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(error);
        }
        Ok(file)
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

/// The access list this code gives a key file, in Windows' SDDL: protected (`P`, nothing
/// inherited from the folder) with one entry allowing (`A`) full control (`FA`) to `sid`, which a
/// folder also hands to what is made in it (`OICI`).
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn wanted_sddl(sid: &str, dir: bool) -> String {
    let inherit = if dir { "OICI" } else { "" };
    format!("D:P(A;{inherit};FA;;;{sid})")
}

/// Whether the access list Windows reports for a file (`actual`, its DACL as SDDL) is the one
/// this code gives (`wanted`, the same text as Windows writes it back, so a well-known account is
/// named the way Windows names it). The list must be protected and hold exactly the wanted entry.
/// Windows may add its own flags after `P` (`AI`, `AR`), which change no one's access.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn is_private(actual: &str, wanted: &str) -> bool {
    let split = |sddl: &str| -> Option<(String, String)> {
        let rest = sddl.trim().strip_prefix("D:")?;
        let at = rest.find('(')?;
        let (flags, entries) = rest.split_at(at);
        Some((flags.to_owned(), entries.to_owned()))
    };
    let (Some((flags, entries)), Some((_, wanted_entries))) = (split(actual), split(wanted)) else {
        return false;
    };
    flags.contains('P') && entries == wanted_entries && entries.matches('(').count() == 1
}

#[cfg(windows)]
mod windows {
    //! The Windows security calls, through `windows-sys`. Every `unsafe` block takes pointers
    //! only from Windows itself or from buffers that outlive the call.
    #![allow(unsafe_code)]

    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::FromRawHandle as _;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{
        GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE, LocalFree,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetNamedSecurityInfoW,
        SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows_sys::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorDacl,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE,
    };

    /// Memory Windows allocated with `LocalAlloc`, freed when dropped.
    struct Local(*mut c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the pointer came from a Windows call that says to free it with
                // LocalFree, and it is freed once.
                unsafe { LocalFree(self.0) };
            }
        }
    }

    /// A security descriptor holding the wanted access list, and that list as Windows writes it.
    pub(super) struct Descriptor {
        raw: Local,
        pub(super) text: String,
    }

    impl Descriptor {
        pub(super) fn for_this_user(dir: bool) -> io::Result<Self> {
            let sid = crate::platform::service::user_sid()?;
            let sddl = wide(super::wanted_sddl(&sid, dir).as_ref());
            let mut raw: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: `sddl` is NUL-terminated and outlives the call; `raw` receives memory the
            // descriptor owns and frees.
            let made = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut raw,
                    std::ptr::null_mut(),
                )
            };
            if made == 0 {
                return Err(io::Error::last_os_error());
            }
            let raw = Local(raw);
            let text = dacl_text(raw.0)?;
            Ok(Self { raw, text })
        }

        fn dacl(&self) -> io::Result<*mut ACL> {
            let (mut present, mut defaulted) = (0, 0);
            let mut dacl: *mut ACL = std::ptr::null_mut();
            // SAFETY: `self.raw` is a valid descriptor for the life of `self`; the list returned
            // points into it.
            let ok = unsafe {
                GetSecurityDescriptorDacl(self.raw.0, &mut present, &mut dacl, &mut defaulted)
            };
            if ok == 0 || present == 0 || dacl.is_null() {
                return Err(io::Error::other("the wanted access list could not be read"));
            }
            Ok(dacl)
        }
    }

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    }

    /// The access list of a descriptor, as SDDL.
    fn dacl_text(descriptor: PSECURITY_DESCRIPTOR) -> io::Result<String> {
        let mut text: *mut u16 = std::ptr::null_mut();
        // SAFETY: `descriptor` is valid for the call; `text` receives a NUL-terminated string
        // that is freed below.
        let ok = unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &mut text,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let text = Local(text.cast());
        let start: *const u16 = text.0.cast();
        // SAFETY: Windows wrote a NUL-terminated string at `start`, alive until `text` drops.
        let len = (0..).take_while(|&i| unsafe { *start.add(i) } != 0).count();
        // SAFETY: `len` units were just read from that string.
        let units = unsafe { std::slice::from_raw_parts(start, len) };
        Ok(String::from_utf16_lossy(units))
    }

    /// The access list Windows keeps for `path`, as SDDL.
    pub(super) fn dacl_of(path: &Path) -> io::Result<String> {
        let name = wide(path.as_os_str());
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        // SAFETY: `name` is NUL-terminated and outlives the call; the descriptor it returns is
        // freed by `Local`, and `dacl` points into it and is not kept.
        let error = unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut dacl,
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        let descriptor = Local(descriptor);
        dacl_text(descriptor.0)
    }

    /// Replaces the access list of `path` with the wanted one, protected, in one call: no moment
    /// in which it is wider than it was.
    pub(super) fn set_dacl(path: &Path, descriptor: &Descriptor) -> io::Result<()> {
        let name = wide(path.as_os_str());
        let dacl = descriptor.dacl()?;
        // SAFETY: `name` is NUL-terminated and `dacl` points into `descriptor`; both outlive the
        // call, which copies the list.
        let error = unsafe {
            SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                dacl,
                std::ptr::null(),
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        Ok(())
    }

    /// `Err` unless `path` has the wanted access list now.
    pub(super) fn check(path: &Path, descriptor: &Descriptor) -> io::Result<()> {
        if super::is_private(&dacl_of(path)?, &descriptor.text) {
            return Ok(());
        }
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "could not make {} private to this user (its folder may not keep access lists)",
                path.display()
            ),
        ))
    }

    /// Creates `path`, which must not exist, with the wanted access list on it from the start.
    pub(super) fn create_new(path: &Path, descriptor: &Descriptor) -> io::Result<std::fs::File> {
        let name = wide(path.as_os_str());
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.raw.0,
            bInheritHandle: 0,
        };
        // SAFETY: `name` and `attributes` (and the descriptor it points to) outlive the call.
        // The sharing is std's own default, so the file can be renamed as std's files can.
        let handle = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &attributes,
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `handle` is a new, open file handle that nothing else owns.
        Ok(unsafe { std::fs::File::from_raw_handle(handle) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "S-1-5-21-1-2-3-1001";

    #[test]
    fn the_wanted_list_is_protected_and_names_this_user_alone() {
        assert_eq!(wanted_sddl(ME, false), format!("D:P(A;;FA;;;{ME})"));
        assert_eq!(wanted_sddl(ME, true), format!("D:P(A;OICI;FA;;;{ME})"));
    }

    /// The lists below are what Windows 11 reported on the owner's PC (`plan/19` §10), with the
    /// SID replaced: for a file created with the wanted descriptor, for one tightened by
    /// `SetNamedSecurityInfoW` (which adds `AI`), and for one that inherited its folder's list.
    #[test]
    fn only_the_wanted_list_counts_as_private() {
        let file = wanted_sddl(ME, false);
        let folder = wanted_sddl(ME, true);
        for good in [
            format!("D:P(A;;FA;;;{ME})"),
            format!("D:PAI(A;;FA;;;{ME})"),
            format!("D:PAR(A;;FA;;;{ME})"),
        ] {
            assert!(is_private(&good, &file), "{good}");
        }
        assert!(is_private(&format!("D:PAI(A;OICI;FA;;;{ME})"), &folder));
        for bad in [
            // Inherited from the folder: others can read it.
            format!("D:AI(A;ID;0x1200a9;;;BU)(A;ID;FA;;;SY)(A;ID;FA;;;BA)(A;ID;FA;;;{ME})"),
            // Not protected: the folder's entries would flow in.
            format!("D:(A;;FA;;;{ME})"),
            format!("D:AI(A;;FA;;;{ME})"),
            // A second entry.
            format!("D:PAI(A;;FA;;;{ME})(A;;FA;;;BU)"),
            format!("D:PAI(A;;FA;;;BU)(A;;FA;;;{ME})"),
            // Another user, or less than full control.
            "D:PAI(A;;FA;;;S-1-5-21-1-2-3-1002)".to_owned(),
            format!("D:PAI(A;;0x1200a9;;;{ME})"),
            // A folder's entry on a file, and no list at all (everyone may do anything).
            format!("D:PAI(A;OICI;FA;;;{ME})"),
            "D:NO_ACCESS_CONTROL".to_owned(),
            String::new(),
        ] {
            assert!(!is_private(&bad, &file), "{bad}");
        }
        assert!(!is_private(&format!("D:PAI(A;;FA;;;{ME})"), &folder));
    }

    /// Windows writes a well-known account by its short name (the built-in Administrator is
    /// `LA`), so the wanted list is compared as Windows writes it back.
    #[test]
    fn an_account_windows_names_by_alias_is_compared_as_written() {
        assert!(is_private("D:PAI(A;;FA;;;LA)", "D:P(A;;FA;;;LA)"));
        assert!(!is_private("D:PAI(A;;FA;;;LA)", "D:P(A;;FA;;;BA)"));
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

    /// On every system: a new key file is private from the start, and never replaces one.
    #[test]
    fn a_created_file_is_private_and_new() {
        use std::io::{Read as _, Seek as _, Write as _};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key.tmp");
        let mut file = create_private(&path).unwrap();
        file.write_all(b"secret").unwrap();
        file.rewind().unwrap();
        let mut back = String::new();
        file.read_to_string(&mut back).unwrap();
        assert_eq!(back, "secret");
        drop(file);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        // Private already: nothing to change.
        assert!(!make_private(&path).unwrap());
        let again = create_private(&path).unwrap_err();
        assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
    }

    /// Windows only (it runs in `tests.yml`): a file that inherited a wider list is narrowed to
    /// this user alone, and a second call changes nothing.
    #[cfg(windows)]
    #[test]
    fn windows_narrows_an_inherited_list_and_leaves_a_private_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("key");
        std::fs::write(&file, "x").unwrap();
        let descriptor = windows::Descriptor::for_this_user(false).unwrap();
        assert!(!is_private(
            &windows::dacl_of(&file).unwrap(),
            &descriptor.text
        ));
        assert!(make_private(&file).unwrap());
        assert!(is_private(
            &windows::dacl_of(&file).unwrap(),
            &descriptor.text
        ));
        assert!(!make_private(&file).unwrap());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
        assert!(make_private(dir.path()).unwrap());
    }
}
