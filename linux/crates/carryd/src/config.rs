//! What carryd keeps on this device (~/.local/share/carry): its settings, the folder of each sync,
//! the last library seen (to answer `status` offline), one base per sync, and the sign-in tokens
//! (files mode 0600: no keyring, Steam Deck's Game Mode has none).

use carry_core::crypto::FolderKey;
use carry_core::merge::Mode;
use carry_core::model::{Files, Library, StorageKind};
use carry_storage::{DriveAccount, NextcloudAccount};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum When {
    Change,
    Schedule,
    Manual,
}

/// `Settings` of web/src/lib/bridge.ts (defaults from docs/sync.md).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub when: When,
    pub every: u32,
    pub wifi_only: bool,
    pub keep_versions: u32,
    /// docs/options.md §4
    pub charging_only: bool,
    pub pause_while_playing: bool,
    pub notify_new: bool,
    /// KB/s for all transfers together, 0 = none
    pub speed_limit: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            when: When::Change,
            every: 60,
            wifi_only: true,
            keep_versions: 10,
            charging_only: false,
            pause_while_playing: false,
            notify_new: false,
            speed_limit: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageConf {
    pub kind: StorageKind,
    pub account: String,
}

/// One sync on this device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LocalSync {
    pub folder: Option<String>,
    pub last_sync: i64,
    pub error: String,
    /// Files were left for the next run (still being written).
    pub waiting: bool,
    pub files: u64,
    pub size: u64,
    /// state.json's version at this device's last run (`Storage::version`), for the light check
    pub seen: Option<String>,
    /// This device's direction and what send only does with deletions (docs/options.md §2).
    pub mode: Mode,
    pub keep_deleted: bool,
    /// Why automatic runs wait ("Waiting for the charger."), '' when they don't.
    pub held: String,
}

impl Default for LocalSync {
    fn default() -> Self {
        LocalSync {
            folder: None,
            last_sync: 0,
            error: String::new(),
            waiting: false,
            files: 0,
            size: 0,
            seen: None,
            mode: Mode::Both,
            keep_deleted: true,
            held: String::new(),
        }
    }
}

impl LocalSync {
    /// A fresh start in `folder`, keeping this device's options.
    pub fn moved_to(&self, folder: &str) -> LocalSync {
        LocalSync {
            folder: Some(folder.to_string()),
            mode: self.mode,
            keep_deleted: self.keep_deleted,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub device_id: String,
    pub device_name: String,
    pub storage: Option<StorageConf>,
    pub settings: Settings,
    pub syncs: BTreeMap<String, LocalSync>,
    /// carry.json as last read: status works offline, and shows syncs from other devices
    pub library: Option<Library>,
    pub moved: Option<StorageKind>,
}

/// Writes through a temporary file and a rename: a crash never leaves half a file.
pub fn write_atomic(path: &Path, data: &[u8], private: bool) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("carry")
    ));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(if private { 0o600 } else { 0o644 })
        .open(&tmp)?;
    if private {
        f.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(data)?;
    f.sync_all()?;
    fs::rename(&tmp, path)
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let data = fs::read(path).ok()?;
    match serde_json::from_slice(&data) {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("carryd: {} is damaged: {e}", path.display());
            None
        }
    }
}

pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    fn config_path(&self) -> PathBuf {
        self.dir.join("carryd.json")
    }
    fn base_path(&self, sync: &str) -> PathBuf {
        self.dir.join("bases").join(format!("{sync}.json"))
    }
    fn secret_path(&self, kind: StorageKind) -> PathBuf {
        self.dir.join(match kind {
            StorageKind::Drive => "drive.json",
            StorageKind::Nextcloud => "nextcloud.json",
        })
    }

    pub fn load(&self) -> Config {
        read_json(&self.config_path()).unwrap_or_default()
    }

    pub fn save(&self, c: &Config) {
        let data = serde_json::to_vec_pretty(c).expect("serializable");
        if let Err(e) = write_atomic(&self.config_path(), &data, false) {
            eprintln!("carryd: can't save settings: {e}");
        }
    }

    pub fn base(&self, sync: &str) -> Files {
        read_json(&self.base_path(sync)).unwrap_or_default()
    }

    pub fn save_base(&self, sync: &str, base: &Files) -> std::io::Result<()> {
        write_atomic(
            &self.base_path(sync),
            &serde_json::to_vec(base).expect("serializable"),
            false,
        )
    }

    pub fn delete_base(&self, sync: &str) {
        let _ = fs::remove_file(self.base_path(sync));
    }

    pub fn delete_all_bases(&self) {
        let _ = fs::remove_dir_all(self.dir.join("bases"));
    }

    fn key_path(&self, sync: &str) -> PathBuf {
        self.dir.join("keys").join(sync)
    }

    /// An unlocked folder key (docs/options.md §7), kept 0600 like the sign-in tokens.
    pub fn key(&self, sync: &str) -> Option<FolderKey> {
        let text = fs::read_to_string(self.key_path(sync)).ok()?;
        let bytes: Vec<u8> = (0..text.trim().len())
            .step_by(2)
            .map(|i| u8::from_str_radix(text.trim().get(i..i + 2)?, 16).ok())
            .collect::<Option<_>>()?;
        Some(FolderKey::from_bytes(bytes.try_into().ok()?))
    }

    pub fn has_key(&self, sync: &str) -> bool {
        self.key_path(sync).exists()
    }

    pub fn save_key(&self, sync: &str, key: &FolderKey) -> std::io::Result<()> {
        let dir = self.dir.join("keys");
        fs::create_dir_all(&dir)?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        write_atomic(
            &self.key_path(sync),
            carry_core::hash::hex(key.bytes()).as_bytes(),
            true,
        )
    }

    pub fn delete_key(&self, sync: &str) {
        let _ = fs::remove_file(self.key_path(sync));
    }

    pub fn drive(&self) -> Option<DriveAccount> {
        read_json(&self.secret_path(StorageKind::Drive))
    }

    pub fn nextcloud(&self) -> Option<NextcloudAccount> {
        read_json(&self.secret_path(StorageKind::Nextcloud))
    }

    pub fn save_secret<T: Serialize>(&self, kind: StorageKind, v: &T) -> std::io::Result<()> {
        write_atomic(
            &self.secret_path(kind),
            &serde_json::to_vec(v).expect("serializable"),
            true,
        )
    }

    pub fn delete_secrets(&self) {
        for k in [StorageKind::Drive, StorageKind::Nextcloud] {
            let _ = fs::remove_file(self.secret_path(k));
        }
    }
}

/// This device's default name: "Steam Deck" on one, else the host name.
pub fn default_device_name() -> String {
    let read = |p: &str| fs::read_to_string(p).unwrap_or_default().trim().to_string();
    let vendor = read("/sys/devices/virtual/dmi/id/board_vendor");
    let product = read("/sys/devices/virtual/dmi/id/product_name");
    if vendor == "Valve" && matches!(product.as_str(), "Jupiter" | "Galileo") {
        return "Steam Deck".into();
    }
    let host = read("/proc/sys/kernel/hostname");
    if host.is_empty() {
        "Linux PC".into()
    } else {
        host
    }
}
