//! Host directory listing and folder creation types (`plan/43`, API level 43).

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// One child directory entry returned by `fs.list_dirs` or `fs.create_dir`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsDirEntry {
    pub name: String,
    pub path: String,
    pub is_git_repo: bool,
    pub has_children: bool,
    pub hidden: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsListDirsParams {
    /// Absolute directory path to list. When omitted or blank, starts in the user's home folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub path: Option<String>,
    /// Include dotfiles / hidden OS folders (default false).
    #[serde(default)]
    pub show_hidden: bool,
    /// Optional case-insensitive substring filter applied before the 500-entry cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsListDirsResult {
    pub current: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub parent: Option<String>,
    pub home: String,
    pub roots: Vec<String>,
    pub current_is_git_repo: bool,
    pub entries: Vec<FsDirEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsCreateDirParams {
    pub parent: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct FsCreateDirResult {
    pub entry: FsDirEntry,
}
