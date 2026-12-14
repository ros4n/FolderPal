use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: i64,
    pub path: String,
    pub recursive: bool,
    pub enabled: bool,
    pub created_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderInfo {
    #[serde(flatten)]
    pub folder: Folder,
    pub exists: bool,
    /// "usn", "notify" or "off"
    pub source: String,
    pub active_violations: i64,
    pub file_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: i64,
    pub name: String,
    pub note: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub event_count: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStats {
    pub by_kind: HashMap<String, i64>,
    pub distinct_files: i64,
    pub total_bytes: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEvent {
    pub id: i64,
    pub session_id: i64,
    pub folder_id: Option<i64>,
    pub kind: String,
    pub path: String,
    pub old_path: Option<String>,
    pub file_name: String,
    pub extension: Option<String>,
    pub size: Option<i64>,
    pub hash: Option<String>,
    pub is_dir: bool,
    pub source: String,
    pub occurred_at: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    #[serde(flatten)]
    pub event: FileEvent,
    pub session_name: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    #[default]
    Must,
    MustNot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuleSpec {
    FilenamePattern {
        pattern: String,
        #[serde(default)]
        mode: MatchMode,
    },
    AllowedExtensions {
        extensions: Vec<String>,
    },
    ForbiddenExtensions {
        extensions: Vec<String>,
    },
    MaxSize {
        bytes: u64,
    },
    NotEmpty,
    MaxNameLength {
        length: usize,
    },
    MaxDepth {
        depth: usize,
    },
    NoDuplicates,
    RequiredPaths {
        paths: Vec<String>,
    },
    ForbiddenPaths {
        paths: Vec<String>,
    },
    MaxFiles {
        count: u64,
    },
    MinFiles {
        count: u64,
    },
    MaxTotalSize {
        bytes: u64,
    },
    NoEmptyFolders,
    Lowercase,
    Uppercase,
    PathPattern {
        pattern: String,
    },
    MaxAge {
        days: i64,
    },
    ModifiedBefore {
        timestamp: i64,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    pub target: String,
    pub id: i64,
    /// `None` applies the rule to every watched folder.
    pub folder_id: Option<i64>,
    pub name: String,
    /// Optional wildcard list (`*.pdf; report_*`) limiting which files the rule checks.
    pub scope: Option<String>,
    pub severity: String,
    pub enabled: bool,
    pub spec: RuleSpec,
    pub created_at: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleInput {
    pub target: String,
    pub id: Option<i64>,
    pub folder_id: Option<i64>,
    pub name: String,
    pub scope: Option<String>,
    pub severity: String,
    pub enabled: bool,
    pub spec: RuleSpec,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Violation {
    pub id: i64,
    pub folder_id: i64,
    pub rule_id: i64,
    pub rule_name: String,
    pub path: String,
    pub file_name: String,
    pub message: String,
    pub severity: String,
    pub detected_at: i64,
    pub resolved_at: Option<i64>,
    pub dismissed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub notifications: bool,
    pub use_usn: bool,
    pub close_to_tray: bool,
    pub ignore_patterns: Vec<String>,
    pub max_hash_mb: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            notifications: true,
            use_usn: true,
            close_to_tray: true,
            ignore_patterns: [
                "~$*",
                "*.tmp",
                "*.crdownload",
                "*.part",
                "*.partial",
                "*.download",
                "desktop.ini",
                "Thumbs.db",
                ".git",
                "node_modules",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            max_hash_mb: 256,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub folders: Vec<FolderInfo>,
    pub active_session: Option<Session>,
    pub active_violations: i64,
    pub scanning: bool,
    pub monitor_notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatternCheck {
    pub valid: bool,
    pub error: Option<String>,
    pub matches: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Created,
    Modified,
    Renamed,
    Moved,
    Deleted,
    Downloaded,
}

impl ChangeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeKind::Created => "created",
            ChangeKind::Modified => "modified",
            ChangeKind::Renamed => "renamed",
            ChangeKind::Moved => "moved",
            ChangeKind::Deleted => "deleted",
            ChangeKind::Downloaded => "downloaded",
        }
    }
}

pub const EVENT_KINDS: [&str; 6] = [
    "created",
    "modified",
    "renamed",
    "moved",
    "deleted",
    "downloaded",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Notify,
    Usn,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Notify => "notify",
            Source::Usn => "usn",
        }
    }
}

/// A filesystem change normalised from either monitoring backend.
#[derive(Debug, Clone)]
pub struct FsChange {
    pub kind: ChangeKind,
    pub path: String,
    pub old_path: Option<String>,
    pub is_dir: Option<bool>,
    /// Unix milliseconds.
    pub at: i64,
    pub source: Source,
}
