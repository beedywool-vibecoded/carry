//! The files on the storage (docs/sync.md, "On the storage"). Unknown keys are kept as read
//! (`extra`): a newer Carry may add some, and an older one must not drop them when it writes.

use crate::crypto::CryptoInfo;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const LIBRARY_PATH: &str = "carry.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageKind {
    Drive,
    Nextcloud,
}

impl StorageKind {
    /// The storage's name for people.
    pub fn label(self) -> &'static str {
        match self {
            StorageKind::Drive => "Google Drive",
            StorageKind::Nextcloud => "Nextcloud",
        }
    }
}

/// `carry.json`: the library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Library {
    pub format: u32,
    #[serde(default)]
    pub syncs: Vec<SyncEntry>,
    #[serde(default)]
    pub devices: Vec<DeviceEntry>,
    #[serde(default = "default_keep")]
    pub keep_versions: u32,
    #[serde(default)]
    pub moved: Option<Moved>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_keep() -> u32 {
    10
}

impl Default for Library {
    fn default() -> Self {
        Library {
            format: 1,
            syncs: Vec::new(),
            devices: Vec::new(),
            keep_versions: default_keep(),
            moved: None,
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub created: i64,
    /// The person's skip patterns, shared (docs/options.md §3).
    #[serde(default)]
    pub skip: Vec<String>,
    /// Set: the sync is encrypted (docs/options.md §7).
    #[serde(default)]
    pub crypto: Option<CryptoInfo>,
    /// The sync this one took over (encryption turned on or off): devices move their folder here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl SyncEntry {
    pub fn new(id: &str, name: &str, preset: &str, created: i64) -> SyncEntry {
        SyncEntry {
            id: id.into(),
            name: name.into(),
            preset: preset.into(),
            created,
            skip: Vec::new(),
            crypto: None,
            replaces: None,
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceEntry {
    pub id: String,
    pub name: String,
    pub platform: String,
    #[serde(default)]
    pub seen: i64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// The extra key a device entry carries on the Linux side: the syncs set up on that device, so
/// `SyncInfo.devices` can name them (proposed for docs/sync.md).
pub const DEVICE_SYNCS_KEY: &str = "syncs";

impl DeviceEntry {
    pub fn syncs(&self) -> Option<Vec<String>> {
        let list = self.extra.get(DEVICE_SYNCS_KEY)?.as_array()?;
        Some(
            list.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    pub to: StorageKind,
    pub at: i64,
    pub by: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One file as the merge sees it, and as `state.json` stores it. `by` is empty for local and
/// base entries (only the storage's entries say who sent them).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    pub hash: String,
    pub size: u64,
    pub modified: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    #[serde(default)]
    pub deleted: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl FileEntry {
    pub fn new(hash: impl Into<String>, size: u64, modified: i64) -> Self {
        FileEntry {
            hash: hash.into(),
            size,
            modified,
            by: String::new(),
            deleted: false,
            extra: Map::new(),
        }
    }
}

/// path → entry, sorted byte-wise (the merge's order).
pub type Files = BTreeMap<String, FileEntry>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    Replaced,
    Removed,
    Conflict,
    Restored,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VersionEntry {
    pub id: String,
    pub at: i64,
    pub by: String,
    pub reason: Reason,
    pub files: Vec<String>,
    /// Bytes in the version. Not in docs/sync.md yet (proposed): written so `versions` can show a
    /// size without listing the storage; versions written without it are measured on the storage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `syncs/<id>/state.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub format: u32,
    #[serde(default)]
    pub rev: u64,
    #[serde(default)]
    pub files: Files,
    #[serde(default)]
    pub versions: Vec<VersionEntry>,
    /// What the runs did, newest first, at most [`ACTIVITY_MAX`] (docs/options.md §5).
    #[serde(default)]
    pub activity: Vec<Activity>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

pub const ACTIVITY_MAX: usize = 50;
/// Paths kept per activity entry.
pub const ACTIVITY_PATHS: usize = 10;

/// One run that changed something.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Activity {
    pub at: i64,
    pub device: String,
    pub up: u32,
    pub down: u32,
    pub removed: u32,
    pub conflicts: u32,
    pub paths: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for State {
    fn default() -> Self {
        State {
            format: 1,
            rev: 0,
            files: Files::new(),
            versions: Vec::new(),
            activity: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl State {
    /// Files and bytes in the sync now, tombstones left out (`SyncInfo.files` / `.size`).
    pub fn totals(&self) -> (u64, u64) {
        self.files
            .values()
            .filter(|e| !e.deleted)
            .fold((0, 0), |(n, s), e| (n + 1, s + e.size))
    }
}

pub fn state_path(sync: &str) -> String {
    format!("syncs/{sync}/state.json")
}
pub fn file_path(sync: &str, path: &str) -> String {
    format!("syncs/{sync}/files/{path}")
}
pub fn version_dir(sync: &str, version: &str) -> String {
    format!("syncs/{sync}/versions/{version}")
}
pub fn version_path(sync: &str, version: &str, path: &str) -> String {
    format!("syncs/{sync}/versions/{version}/{path}")
}

/// A path from the storage or the network is only used if it stays inside its folder.
pub fn safe_path(p: &str) -> bool {
    !p.is_empty()
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains('\0')
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_keys_are_kept() {
        let text = r#"{"format":1,"syncs":[{"id":"k3m9x2","name":"R","preset":"p","created":5,"icon":"x"}],
            "devices":[{"id":"d","name":"P","platform":"android","seen":1,"battery":3}],
            "keepVersions":5,"moved":null,"future":{"a":1}}"#;
        let lib: Library = serde_json::from_str(text).unwrap();
        assert_eq!(lib.keep_versions, 5);
        assert_eq!(lib.extra["future"]["a"], 1);
        assert_eq!(lib.syncs[0].extra["icon"], "x");
        let back: Value = serde_json::to_value(&lib).unwrap();
        assert_eq!(back["future"]["a"], 1);
        assert_eq!(back["devices"][0]["battery"], 3);
        assert!(back["moved"].is_null());

        let st: State = serde_json::from_str(
            r#"{"format":1,"rev":42,"files":{"a":{"hash":"h","size":1,"modified":2,"by":"d","deleted":false,"x":true}},
            "versions":[{"id":"v","at":1,"by":"d","reason":"conflict","files":["a"]}],"y":2}"#,
        )
        .unwrap();
        assert_eq!(st.rev, 42);
        assert_eq!(st.versions[0].reason, Reason::Conflict);
        let back: Value = serde_json::to_value(&st).unwrap();
        assert_eq!(back["files"]["a"]["x"], true);
        assert_eq!(back["files"]["a"]["deleted"], false);
        assert_eq!(back["y"], 2);
    }

    #[test]
    fn paths() {
        assert!(safe_path("SNES/a.srm"));
        assert!(!safe_path("../a"));
        assert!(!safe_path("/a"));
        assert!(!safe_path("a//b"));
        assert!(!safe_path("a/./b"));
    }
}
