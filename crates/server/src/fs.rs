//! Local host directory browsing and folder creation (`plan/43`, API level 43).
//!
//! Strictly local-only: `rpc::dispatch` rejects both methods when `remote == true`.
//! Never recursive, never spawns `git`, and uses zero `unsafe` code.

use std::fs::FileType;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf, Prefix};

use etcetera::base_strategy::{BaseStrategy, choose_native_strategy};
use zerohead_core::{
    FsCreateDirParams, FsCreateDirResult, FsDirEntry, FsListDirsParams, FsListDirsResult, RpcError,
};

const MAX_ENTRIES: usize = 500;
const MAX_HAS_CHILDREN_PROBE: usize = 256;

/// Lists direct child directories of `params.path` (or the user's home folder when omitted/blank).
pub(crate) fn list_dirs(params: FsListDirsParams) -> Result<FsListDirsResult, RpcError> {
    let home_path = resolve_home_dir();
    let target_raw = params.path.as_deref().map(str::trim).unwrap_or("");
    let target_input = if target_raw.is_empty() {
        home_path.clone()
    } else {
        validate_absolute_dir_input(target_raw, "path")?
    };

    let meta = std::fs::metadata(&target_input).map_err(|err| match err.kind() {
        ErrorKind::NotFound => RpcError::invalid("That folder does not exist."),
        ErrorKind::PermissionDenied => RpcError::conflict("Permission denied opening that folder."),
        _ => RpcError::invalid(format!("Could not open folder: {err}")),
    })?;
    if !meta.is_dir() {
        return Err(RpcError::invalid("That path is not a folder."));
    }

    let read_dir = std::fs::read_dir(&target_input).map_err(|err| match err.kind() {
        ErrorKind::NotFound => RpcError::invalid("That folder does not exist."),
        ErrorKind::PermissionDenied => RpcError::conflict("Permission denied opening that folder."),
        _ => RpcError::invalid(format!("Could not read folder: {err}")),
    })?;

    let current = normalize_display_path(&target_input);
    let current_path = Path::new(&current);
    let home = normalize_display_path(&home_path);
    let parent = current_path.parent().map(normalize_display_path);
    let roots = list_roots(&current);
    let current_is_git_repo = is_git_repo(current_path);

    let query_lower = params
        .query
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .map(str::to_ascii_lowercase);

    let mut matched: Vec<(String, PathBuf, bool)> = Vec::new();

    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let Some(name) = entry_name_utf8(&entry) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let entry_path = entry.path();
        let ft = entry.file_type().ok();
        if !is_entry_dir(ft.as_ref(), &entry_path) {
            continue;
        }
        let hidden = is_hidden(&name, &entry_path);
        if !params.show_hidden && hidden {
            continue;
        }
        if let Some(ref q) = query_lower
            && !name.to_ascii_lowercase().contains(q)
        {
            continue;
        }
        matched.push((name, entry_path, hidden));
    }

    matched.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });

    let truncated = matched.len() > MAX_ENTRIES;
    matched.truncate(MAX_ENTRIES);

    let entries = matched
        .into_iter()
        .map(|(name, entry_path, hidden)| {
            let path = normalize_display_path(&entry_path);
            let is_git_repo = is_git_repo(&entry_path);
            let has_children = dir_has_children(&entry_path, params.show_hidden);
            FsDirEntry {
                name,
                path,
                is_git_repo,
                has_children,
                hidden,
            }
        })
        .collect();

    Ok(FsListDirsResult {
        current,
        parent,
        home,
        roots,
        current_is_git_repo,
        entries,
        truncated,
    })
}

/// Creates a single direct child folder under `params.parent`.
pub(crate) fn create_dir(params: FsCreateDirParams) -> Result<FsCreateDirResult, RpcError> {
    let parent_raw = params.parent.trim();
    if parent_raw.is_empty() {
        return Err(RpcError::invalid("parent must be an absolute folder path"));
    }
    let parent_path = validate_absolute_dir_input(parent_raw, "parent")?;
    let parent_meta = std::fs::metadata(&parent_path).map_err(|err| match err.kind() {
        ErrorKind::NotFound => RpcError::invalid("Parent folder does not exist."),
        ErrorKind::PermissionDenied => {
            RpcError::conflict("Permission denied opening parent folder.")
        }
        _ => RpcError::invalid(format!("Could not open parent folder: {err}")),
    })?;
    if !parent_meta.is_dir() {
        return Err(RpcError::invalid("Parent path is not a folder."));
    }

    let name = validate_dir_name(&params.name)?;
    let target = parent_path.join(name);

    std::fs::create_dir(&target).map_err(|err| match err.kind() {
        ErrorKind::AlreadyExists => RpcError::conflict("A folder with that name already exists."),
        ErrorKind::PermissionDenied => {
            RpcError::conflict("Permission denied creating a folder here.")
        }
        _ => RpcError::invalid(format!("Could not create folder: {err}")),
    })?;

    let path = normalize_display_path(&target);
    let hidden = is_hidden(name, &target);

    Ok(FsCreateDirResult {
        entry: FsDirEntry {
            name: name.to_owned(),
            path,
            is_git_repo: false,
            has_children: false,
            hidden,
        },
    })
}

fn validate_dir_name(raw: &str) -> Result<&str, RpcError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(RpcError::invalid("Folder name must not be empty."));
    }
    if name == "." || name == ".." {
        return Err(RpcError::invalid("Invalid folder name."));
    }
    if name.contains('/') || name.contains('\\') {
        return Err(RpcError::invalid(
            "Folder name must not contain path separators.",
        ));
    }
    if name.chars().any(|c| c == '\0' || c.is_control()) {
        return Err(RpcError::invalid(
            "Folder name contains invalid control characters.",
        ));
    }
    if name.ends_with('.') {
        return Err(RpcError::invalid("Folder name must not end with a dot."));
    }
    if name
        .chars()
        .any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return Err(RpcError::invalid(
            "Folder name contains invalid filename characters.",
        ));
    }
    let stem = name.split('.').next().unwrap_or(name);
    let upper = stem.trim_end().to_ascii_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_reserved {
        return Err(RpcError::invalid("That folder name is reserved by the OS."));
    }
    Ok(name)
}

fn resolve_home_dir() -> PathBuf {
    let candidate = choose_native_strategy()
        .ok()
        .map(|s| s.home_dir().to_path_buf())
        .or_else(std::env::home_dir);

    if let Some(home) = candidate
        && home.is_absolute()
        && std::fs::metadata(&home).is_ok_and(|m| m.is_dir())
    {
        return strip_verbatim_prefix_path(&home);
    }

    fallback_root()
}

#[cfg(unix)]
fn fallback_root() -> PathBuf {
    PathBuf::from("/")
}

#[cfg(windows)]
fn fallback_root() -> PathBuf {
    for letter in 'A'..='Z' {
        let drive = PathBuf::from(format!("{letter}:\\"));
        if std::fs::metadata(&drive).is_ok_and(|m| m.is_dir()) {
            return drive;
        }
    }
    PathBuf::from("C:\\")
}

#[cfg(not(any(unix, windows)))]
fn fallback_root() -> PathBuf {
    PathBuf::from("/")
}

#[cfg(unix)]
fn list_roots(_current: &str) -> Vec<String> {
    vec!["/".to_owned()]
}

#[cfg(windows)]
fn list_roots(current: &str) -> Vec<String> {
    let mut roots = Vec::new();
    for letter in 'A'..='Z' {
        let drive = format!("{letter}:\\");
        if std::fs::metadata(&drive).is_ok_and(|m| m.is_dir()) {
            roots.push(drive);
        }
    }
    if let Some(anchor) = windows_anchor_root(current)
        && !roots.iter().any(|r| r.eq_ignore_ascii_case(&anchor))
    {
        roots.push(anchor);
    }
    if roots.is_empty() {
        roots.push("C:\\".to_owned());
    }
    roots
}

#[cfg(not(any(unix, windows)))]
fn list_roots(_current: &str) -> Vec<String> {
    vec!["/".to_owned()]
}

#[cfg(windows)]
fn windows_anchor_root(path: &str) -> Option<String> {
    let mut comps = Path::new(path).components();
    match comps.next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                let letter = (d as char).to_ascii_uppercase();
                Some(format!("{letter}:\\"))
            }
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => Some(format!(
                "\\\\{}\\{}",
                server.to_string_lossy(),
                share.to_string_lossy()
            )),
            _ => None,
        },
        _ => None,
    }
}

fn validate_absolute_dir_input(raw: &str, field: &str) -> Result<PathBuf, RpcError> {
    let stripped = strip_verbatim_prefix_str(raw);
    if stripped.starts_with(r"\\?\") {
        return Err(RpcError::invalid(format!(
            "{field} must be an absolute folder path"
        )));
    }
    let path = Path::new(&stripped);
    if !path.is_absolute() {
        return Err(RpcError::invalid(format!(
            "{field} must be an absolute folder path"
        )));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(RpcError::invalid(format!(
            "{field} must not contain '..' segments"
        )));
    }
    Ok(PathBuf::from(stripped))
}

/// Strips Windows verbatim prefixes (`\\?\UNC\...` -> `\\...`, `\\?\C:\...` -> `C:\...`)
/// when present. Leaves non-drive/non-UNC verbatim paths (`\\?\foo\bar`, `\\?\..\sub`) untouched.
fn strip_verbatim_prefix_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = strip_verbatim_prefix_str(&raw);
    if stripped.len() == raw.len() && stripped == raw.as_ref() {
        path.to_path_buf()
    } else {
        PathBuf::from(stripped)
    }
}

fn strip_verbatim_prefix_str(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        if rest.len() >= 4 && rest[..4].eq_ignore_ascii_case(r"unc\") {
            return format!(r"\\{}", &rest[4..]);
        }
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
        {
            return rest.to_owned();
        }
    }
    raw.to_owned()
}

/// Cleans `.` / `..` / redundant separators lexically while preserving roots (`/` on POSIX,
/// `C:\` and `\\server\share` on Windows).
pub(crate) fn normalize_display_path(path: &Path) -> String {
    let cleaned_input = strip_verbatim_prefix_path(path);
    let mut out = PathBuf::new();
    let mut has_prefix = false;
    let mut has_root = false;
    let mut is_unc = false;
    let mut depth_after_root: usize = 0;

    for comp in cleaned_input.components() {
        match comp {
            Component::Prefix(prefix) => {
                has_prefix = true;
                match prefix.kind() {
                    Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                        let ch = (d as char).to_ascii_uppercase();
                        out.push(format!("{ch}:"));
                    }
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                        is_unc = true;
                        out.push(format!(
                            "\\\\{}\\{}",
                            server.to_string_lossy(),
                            share.to_string_lossy()
                        ));
                    }
                    _ => out.push(comp.as_os_str()),
                }
            }
            Component::RootDir => {
                has_root = true;
                out.push(comp.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if depth_after_root > 0 && out.parent().is_some() {
                    out.pop();
                    depth_after_root -= 1;
                }
            }
            Component::Normal(part) => {
                out.push(part);
                depth_after_root += 1;
            }
        }
    }

    let mut s = out.to_string_lossy().into_owned();
    if has_prefix && has_root && s.ends_with(':') {
        s.push('\\');
    }
    if is_unc && depth_after_root == 0 && s.ends_with('\\') {
        s.pop();
    }

    // Strip redundant trailing separators on non-root paths only.
    if Path::new(&s).parent().is_some() {
        while s.len() > 1 && (s.ends_with('/') || (cfg!(windows) && s.ends_with('\\'))) {
            let candidate = &s[..s.len() - 1];
            if Path::new(candidate).parent().is_none() && candidate.ends_with(':') {
                break;
            }
            s.pop();
            if Path::new(&s).parent().is_none() {
                break;
            }
        }
    }

    if s.is_empty() { "/".to_owned() } else { s }
}

fn entry_name_utf8(entry: &std::fs::DirEntry) -> Option<String> {
    #[cfg(unix)]
    {
        entry.file_name().into_string().ok()
    }
    #[cfg(not(unix))]
    {
        Some(entry.file_name().to_string_lossy().into_owned())
    }
}

fn is_entry_dir(file_type: Option<&FileType>, path: &Path) -> bool {
    if let Some(ft) = file_type {
        if ft.is_dir() {
            return true;
        }
        if !ft.is_symlink() {
            return false;
        }
    }
    std::fs::metadata(path).is_ok_and(|m| m.is_dir())
}

fn is_git_repo(path: &Path) -> bool {
    path.join(".git").exists()
}

fn dir_has_children(path: &Path, show_hidden: bool) -> bool {
    let Ok(read_dir) = std::fs::read_dir(path) else {
        return false;
    };
    for (idx, entry_res) in read_dir.enumerate() {
        if idx >= MAX_HAS_CHILDREN_PROBE {
            break;
        }
        let Ok(entry) = entry_res else {
            continue;
        };
        let Some(name) = entry_name_utf8(&entry) else {
            continue;
        };
        let entry_path = entry.path();
        let ft = entry.file_type().ok();
        if !is_entry_dir(ft.as_ref(), &entry_path) {
            continue;
        }
        if !show_hidden && is_hidden(&name, &entry_path) {
            continue;
        }
        return true;
    }
    false
}

#[cfg(windows)]
fn is_hidden(name: &str, path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;

    if name.starts_with('.') {
        return true;
    }
    std::fs::symlink_metadata(path)
        .map(|m| {
            let attrs = m.file_attributes();
            (attrs & FILE_ATTRIBUTE_HIDDEN != 0) || (attrs & FILE_ATTRIBUTE_SYSTEM != 0)
        })
        .unwrap_or(false)
}

#[cfg(not(windows))]
fn is_hidden(name: &str, _path: &Path) -> bool {
    name.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;
    use zerohead_core::ErrorCode;

    #[test]
    fn lists_only_subdirectories_sorted_and_skips_files() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("zebra")).unwrap();
        std::fs::create_dir(root.join("Alpha")).unwrap();
        std::fs::create_dir(root.join("beta")).unwrap();
        std::fs::write(root.join("readme.txt"), "hi").unwrap();

        let res = list_dirs(FsListDirsParams {
            path: Some(root.to_string_lossy().into_owned()),
            show_hidden: false,
            query: None,
        })
        .unwrap();

        let names: Vec<&str> = res.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "zebra"]);
        assert!(!res.truncated);
        assert!(!res.current_is_git_repo);
        assert!(!res.roots.is_empty());
    }

    #[test]
    fn show_hidden_toggles_dotfiles() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join(".hidden_dir")).unwrap();
        std::fs::create_dir(root.join("visible")).unwrap();

        let hidden_off = list_dirs(FsListDirsParams {
            path: Some(root.to_string_lossy().into_owned()),
            show_hidden: false,
            query: None,
        })
        .unwrap();
        assert_eq!(
            hidden_off
                .entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            vec!["visible"]
        );

        let hidden_on = list_dirs(FsListDirsParams {
            path: Some(root.to_string_lossy().into_owned()),
            show_hidden: true,
            query: None,
        })
        .unwrap();
        assert_eq!(
            hidden_on
                .entries
                .iter()
                .map(|e| (e.name.as_str(), e.hidden))
                .collect::<Vec<_>>(),
            vec![(".hidden_dir", true), ("visible", false)]
        );
    }

    #[test]
    fn query_filters_case_insensitively_before_cap_and_marks_truncated() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for i in 0..505 {
            std::fs::create_dir(root.join(format!("dir-{i:03}"))).unwrap();
        }
        std::fs::create_dir(root.join("SpecialProject")).unwrap();

        let all = list_dirs(FsListDirsParams {
            path: Some(root.to_string_lossy().into_owned()),
            show_hidden: false,
            query: None,
        })
        .unwrap();
        assert_eq!(all.entries.len(), 500);
        assert!(all.truncated);

        let filtered = list_dirs(FsListDirsParams {
            path: Some(root.to_string_lossy().into_owned()),
            show_hidden: false,
            query: Some("special".into()),
        })
        .unwrap();
        assert!(!filtered.truncated);
        assert_eq!(
            filtered
                .entries
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            vec!["SpecialProject"]
        );
    }

    #[test]
    fn detects_git_dir_and_git_worktree_file_and_has_children() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join(".git")).unwrap();

        let repo_a = root.join("repo-dir");
        std::fs::create_dir_all(repo_a.join(".git")).unwrap();
        std::fs::create_dir_all(repo_a.join("src")).unwrap();

        let repo_b = root.join("repo-wt");
        std::fs::create_dir(&repo_b).unwrap();
        std::fs::write(repo_b.join(".git"), "gitdir: /tmp/other\n").unwrap();

        let empty_dir = root.join("empty");
        std::fs::create_dir(&empty_dir).unwrap();

        let res = list_dirs(FsListDirsParams {
            path: Some(root.to_string_lossy().into_owned()),
            show_hidden: false,
            query: None,
        })
        .unwrap();

        assert!(res.current_is_git_repo);
        assert_eq!(res.entries.len(), 3);

        let by_name: std::collections::HashMap<&str, &FsDirEntry> =
            res.entries.iter().map(|e| (e.name.as_str(), e)).collect();

        assert!(by_name["repo-dir"].is_git_repo);
        assert!(by_name["repo-dir"].has_children);
        assert!(by_name["repo-wt"].is_git_repo);
        assert!(!by_name["repo-wt"].has_children);
        assert!(!by_name["empty"].is_git_repo);
        assert!(!by_name["empty"].has_children);
    }

    #[cfg(unix)]
    #[test]
    fn follows_dir_symlinks_without_looping_and_skips_broken_symlinks() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let real = root.join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::create_dir(real.join("child")).unwrap();

        // Symlink cycle back to root and real
        symlink(root, root.join("loop-root")).unwrap();
        symlink(&real, root.join("link-real")).unwrap();
        // Broken symlink and symlink to file
        symlink(root.join("missing"), root.join("broken")).unwrap();
        std::fs::write(root.join("file.txt"), "hi").unwrap();
        symlink(root.join("file.txt"), root.join("link-file")).unwrap();

        let res = list_dirs(FsListDirsParams {
            path: Some(root.to_string_lossy().into_owned()),
            show_hidden: false,
            query: None,
        })
        .unwrap();

        let names: Vec<&str> = res.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["link-real", "loop-root", "real"]);
    }

    #[test]
    fn has_children_respects_256_entry_probe_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let crowded = root.join("crowded");
        std::fs::create_dir(&crowded).unwrap();
        for i in 0..260 {
            std::fs::write(crowded.join(format!("f-{i:03}.txt")), "").unwrap();
        }
        // Even with >256 entries, dir_has_children returns cleanly without stalling.
        let res = list_dirs(FsListDirsParams {
            path: Some(root.to_string_lossy().into_owned()),
            show_hidden: false,
            query: None,
        })
        .unwrap();
        assert_eq!(res.entries.len(), 1);
    }

    #[test]
    fn rejects_relative_missing_and_file_paths() {
        let err = list_dirs(FsListDirsParams {
            path: Some("relative/path".into()),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid);

        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("nope");
        let err = list_dirs(FsListDirsParams {
            path: Some(missing.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid);

        let file = tmp.path().join("a-file.txt");
        std::fs::write(&file, "hello").unwrap();
        let err = list_dirs(FsListDirsParams {
            path: Some(file.to_string_lossy().into_owned()),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid);
    }

    #[test]
    fn blank_path_starts_in_home() {
        let res = list_dirs(FsListDirsParams {
            path: Some("   ".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(res.current, res.home);
        assert!(!res.roots.is_empty());
    }

    #[test]
    fn create_dir_creates_child_and_validates_names() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().to_string_lossy().into_owned();

        let created = create_dir(FsCreateDirParams {
            parent: parent.clone(),
            name: "  my-repo  ".into(),
        })
        .unwrap();
        assert_eq!(created.entry.name, "my-repo");
        assert!(tmp.path().join("my-repo").is_dir());

        let dup = create_dir(FsCreateDirParams {
            parent: parent.clone(),
            name: "my-repo".into(),
        })
        .unwrap_err();
        assert_eq!(dup.code, ErrorCode::Conflict);

        for bad in [
            "",
            "   ",
            ".",
            "..",
            "a/b",
            "a\\b",
            "bad\0name",
            "bad\nname",
            "bad:name",
            "bad*name",
            "CON",
            "CON.",
            "CON .txt",
            "nul.txt",
            "Nul  .md",
            "lpt1",
            "foo.",
            "...",
        ] {
            let err = create_dir(FsCreateDirParams {
                parent: parent.clone(),
                name: bad.into(),
            })
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::Invalid, "expected Invalid for {bad:?}");
        }
    }

    #[test]
    fn rejects_parent_dir_traversal_in_list_and_create() {
        let tmp = tempfile::tempdir().unwrap();
        let sub = tmp.path().join("sub");
        std::fs::create_dir(&sub).unwrap();
        let with_dotdot = format!("{}/..", sub.display());

        let err = list_dirs(FsListDirsParams {
            path: Some(with_dotdot.clone()),
            ..Default::default()
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid);

        let err = create_dir(FsCreateDirParams {
            parent: with_dotdot,
            name: "child".into(),
        })
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::Invalid);
    }

    #[test]
    fn strip_verbatim_only_accepts_unc_and_drive_roots() {
        assert_eq!(
            strip_verbatim_prefix_str(r"\\?\UNC\server\share\repo"),
            r"\\server\share\repo"
        );
        assert_eq!(
            strip_verbatim_prefix_str(r"\\?\UnC\server\share"),
            r"\\server\share"
        );
        assert_eq!(
            strip_verbatim_prefix_str(r"\\?\C:\Users\jawad"),
            r"C:\Users\jawad"
        );
        // Bare or relative verbatim prefixes must NOT be stripped.
        assert_eq!(strip_verbatim_prefix_str(r"\\?\foo\bar"), r"\\?\foo\bar");
        assert_eq!(strip_verbatim_prefix_str(r"\\?\..\sub"), r"\\?\..\sub");

        // validate_absolute_dir_input rejects bare/relative verbatim paths on all platforms.
        assert_eq!(
            validate_absolute_dir_input(r"\\?\foo\bar", "path")
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
        assert_eq!(
            validate_absolute_dir_input(r"\\?\..\sub", "path")
                .unwrap_err()
                .code,
            ErrorCode::Invalid
        );
    }

    #[cfg(unix)]
    #[test]
    fn skips_non_utf8_directory_entries_cleanly() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let non_utf8 = OsStr::from_bytes(b"bad-\xff-dir");
        std::fs::create_dir(tmp.path().join(non_utf8)).unwrap();
        std::fs::create_dir(tmp.path().join("good-dir")).unwrap();

        let only_bad = tmp.path().join("only-bad");
        std::fs::create_dir(&only_bad).unwrap();
        std::fs::create_dir(only_bad.join(non_utf8)).unwrap();

        let res = list_dirs(FsListDirsParams {
            path: Some(tmp.path().to_string_lossy().into_owned()),
            show_hidden: true,
            query: None,
        })
        .unwrap();

        let names: Vec<&str> = res.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["good-dir", "only-bad"]);
        let only_bad_entry = res.entries.iter().find(|e| e.name == "only-bad").unwrap();
        assert!(!only_bad_entry.has_children);
    }

    #[test]
    fn normalize_display_path_handles_roots_and_verbatim_strings() {
        assert_eq!(normalize_display_path(Path::new("/")), "/");
        assert_eq!(
            normalize_display_path(Path::new("/home/jawad/code/")),
            "/home/jawad/code"
        );
        assert_eq!(
            normalize_display_path(Path::new("/home/jawad/a/../b")),
            "/home/jawad/b"
        );
        #[cfg(windows)]
        {
            assert_eq!(
                normalize_display_path(Path::new(r"c:\users\jawad\")),
                r"C:\users\jawad"
            );
            assert_eq!(normalize_display_path(Path::new(r"c:\")), r"C:\");
            assert_eq!(
                normalize_display_path(Path::new(r"\\server\share\")),
                r"\\server\share"
            );
            assert_eq!(
                normalize_display_path(Path::new(r"\\?\UNC\server\share\")),
                r"\\server\share"
            );
        }
    }
}
