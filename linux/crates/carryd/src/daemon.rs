//! carryd's state and the bridge's methods (web/src/lib/bridge.ts, docs/bridge.md). One run at a
//! time (`run_lock`); each request runs on its own short thread, so `status` answers while a
//! `syncNow` is going on.

use crate::config::{Config, LocalSync, Settings, StorageConf, Store, When, default_device_name};
use crate::desktop::Note;
use crate::desktop::new_files_text;
use crate::gates;
use crate::google;
use crate::paths::Dirs;
use crate::pcgames;
use carry_core::crypto::{FolderKey, plain_len};
use carry_core::glob::Skip;
use carry_core::layout::{Got, Layout};
use carry_core::merge::Mode;
use carry_core::model::{
    DEVICE_SYNCS_KEY, DeviceEntry, Library, Reason, State, StorageKind, SyncEntry, safe_path,
    version_dir,
};
use carry_core::presets::{self, Env};
use carry_core::run::{Ctx, Outcome, Progress, is_fatal};
use carry_core::storage::Storage;
use carry_core::{Code, Error, Result, ids, library, now_ms};
use carry_storage::{
    Drive, DriveAccount, Endpoints, Nextcloud, NextcloudAccount, drive, nextcloud,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often a device refreshes its `seen` in carry.json when nothing else changed.
const PAUSED: &str = "Paused. Tap Sync now to go on.";

const SEEN_EVERY_MS: i64 = 3_600_000;
/// While a sync waits for an app to close, and for the charger (docs/options.md §4).
pub const APPS_EVERY: Duration = Duration::from_secs(30);
pub const CHARGER_EVERY: Duration = Duration::from_secs(60);
/// The shortest passphrase taken (the same rule as Android's).
const PASSPHRASE_MIN: usize = 8;
/// PBKDF2 rounds: the contract's, except in tests (debug builds would take minutes).
const ITERATIONS: u32 = if cfg!(test) {
    1000
} else {
    carry_core::crypto::ITER
};

const WAIT_FILE: &str = "Waiting for a file to be written.";
const WAIT_CHARGER: &str = "Waiting for the charger.";
const WAIT_PASSPHRASE: &str = "Waiting for the passphrase.";
const UPDATE_CARRY: &str = "Update Carry to sync this folder.";

/// What the scheduler thread is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// A file changed in a watched folder.
    Changed,
    /// Settings or folders changed: rebuild the watchers and timers.
    Reconfigure,
    /// Run this sync (or all) soon, in the background.
    Run(Option<String>),
    /// A catch-up (docs/sync.md): Carry opened, back from sleep, network back.
    CatchUp(Why),
    /// Carry opened with no folder here, or in 'manual': read the folders list only.
    Look,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Opened,
    Wake,
    Network,
}

/// What a run did that a person may want to know (notifications).
#[derive(Debug, Default)]
pub struct Report {
    /// Per sync failures that weren't fatal for the others (name, error).
    pub errors: Vec<(String, Error)>,
    /// Syncs where this device's copy lost a conflict.
    pub conflicts: Vec<String>,
    /// "Saves: 3 new files from Steam Deck." per sync that brought files in.
    pub new_files: Vec<String>,
    /// Some syncs wait (charger, an app): look again after this long.
    pub recheck: Option<Duration>,
}

/// Who gets events: the socket server implements it; tests collect them.
pub trait Events: Send + Sync {
    fn emit(&self, event: &str, data: Value);
    /// Whether any app is connected (to open a sign-in page).
    fn has_clients(&self) -> bool;
    /// A desktop notification.
    fn notify(&self, note: Note);
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    id: String,
    name: String,
    platform: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SyncInfo {
    id: String,
    name: String,
    preset: String,
    folder: Option<String>,
    state: &'static str,
    last_sync: i64,
    error: String,
    files: u64,
    size: u64,
    devices: Vec<String>,
    mode: Mode,
    keep_deleted: bool,
    skip: Vec<String>,
    encrypted: bool,
    locked: bool,
    waiting: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivityItem {
    at: i64,
    device: String,
    up: u32,
    down: u32,
    removed: u32,
    conflicts: u32,
    paths: Vec<String>,
}

#[derive(Serialize)]
struct StoredFile {
    path: String,
    size: u64,
    modified: i64,
}

type RunningFn = dyn Fn(&[String]) -> bool + Send + Sync;
/// A sync's state.json read for browsing: the storage, its entry, its key, the state.
type Read = (Arc<dyn Storage>, SyncEntry, Option<FolderKey>, State);

/// How carryd looks at the device: the real /sys and /proc, or a test's stand-ins.
pub struct Probes {
    pub charging: Box<dyn Fn() -> bool + Send + Sync>,
    pub running: Box<RunningFn>,
}

impl Default for Probes {
    fn default() -> Self {
        Probes {
            charging: Box::new(gates::charging_now),
            running: Box::new(gates::running_now),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    device: Device,
    storage: Option<StorageConf>,
    moved: Option<StorageKind>,
    syncs: Vec<SyncInfo>,
    settings: Settings,
    access: Value,
    busy: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct VersionInfo {
    id: String,
    at: i64,
    device: String,
    reason: Reason,
    files: usize,
    size: u64,
}

/// A newly signed-in storage, not yet the one in use.
enum Account {
    Drive(DriveAccount),
    Nextcloud(NextcloudAccount),
}

pub struct Daemon {
    pub dirs: Dirs,
    store: Store,
    cfg: Mutex<Config>,
    storage: Mutex<Option<Arc<dyn Storage>>>,
    run_lock: Mutex<()>,
    busy: AtomicBool,
    running: Mutex<Option<String>>,
    /// The sync whose run stops after its file in progress (pauseSync, removeSync).
    pausing: Mutex<Option<String>>,
    /// Syncs automatic runs leave until Sync now (pauseSync); until carryd restarts.
    paused: Mutex<BTreeSet<String>>,
    events: Arc<dyn Events>,
    pub sched: Mutex<Option<Sender<Msg>>>,
    /// Tests use Google's flow against a local server.
    pub endpoints: Endpoints,
    pub probes: Probes,
    /// Syncs run since carryd started: the first run after a start (maybe after a crash mid-run)
    /// checks the storage before replacing a file (`Ctx::recheck`).
    ran: Mutex<BTreeSet<String>>,
}

fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .ok_or_else(|| Error::io(format!("Missing {key}.")))
}

fn no_storage() -> Error {
    Error::io("Connect a storage first.")
}

fn check_folder(folder: &str) -> Result<()> {
    let p = std::path::Path::new(folder);
    if !p.is_absolute() {
        return Err(Error::access("Pick a folder on this device."));
    }
    carry_core::scan::check_folder(p)?;
    std::fs::read_dir(p).map_err(|e| Error::local(p, &e))?;
    Ok(())
}

impl Daemon {
    pub fn new(dirs: Dirs, events: Arc<dyn Events>) -> Daemon {
        let store = Store {
            dir: dirs.data.clone(),
        };
        let mut cfg = store.load();
        if cfg.device_id.is_empty() {
            cfg.device_id = ids::random_id(8);
        }
        if cfg.device_name.trim().is_empty() {
            cfg.device_name = default_device_name();
        }
        store.save(&cfg);
        carry_core::throttle::set_limit(u64::from(cfg.settings.speed_limit) * 1024);
        let storage: Option<Arc<dyn Storage>> = match cfg.storage.as_ref().map(|s| s.kind) {
            Some(StorageKind::Drive) => match (store.drive(), google::client(&dirs.config)) {
                (Some(a), Ok(c)) => Some(Arc::new(Drive::new(c, Endpoints::default(), &a))),
                _ => None,
            },
            Some(StorageKind::Nextcloud) => store
                .nextcloud()
                .map(|a| Arc::new(Nextcloud::new(&a)) as Arc<dyn Storage>),
            None => None,
        };
        if cfg.storage.is_some() && storage.is_none() {
            // the token file is gone: same as never connected
            cfg.storage = None;
            store.save(&cfg);
        }
        Daemon {
            dirs,
            store,
            cfg: Mutex::new(cfg),
            storage: Mutex::new(storage),
            run_lock: Mutex::new(()),
            busy: AtomicBool::new(false),
            running: Mutex::new(None),
            pausing: Mutex::new(None),
            paused: Mutex::new(BTreeSet::new()),
            events,
            sched: Mutex::new(None),
            endpoints: Endpoints::default(),
            probes: Probes::default(),
            ran: Mutex::new(BTreeSet::new()),
        }
    }

    /// Tests: a storage in memory.
    #[cfg(test)]
    pub fn use_storage(&self, s: Arc<dyn Storage>, account: &str) {
        let mut c = self.cfg.lock().unwrap();
        c.storage = Some(StorageConf {
            kind: s.kind(),
            account: account.into(),
        });
        self.store.save(&c);
        *self.storage.lock().unwrap() = Some(s);
    }

    pub fn settings(&self) -> Settings {
        self.cfg.lock().unwrap().settings.clone()
    }

    /// The folders to watch (syncs set up here), and whether there's a storage at all.
    pub fn folders(&self) -> Vec<String> {
        if self.storage.lock().unwrap().is_none() {
            return Vec::new();
        }
        let c = self.cfg.lock().unwrap();
        if c.moved.is_some() {
            return Vec::new();
        }
        c.syncs.values().filter_map(|s| s.folder.clone()).collect()
    }

    fn storage(&self) -> Option<Arc<dyn Storage>> {
        self.storage.lock().unwrap().clone()
    }

    fn tell(&self, m: Msg) {
        if let Some(tx) = self.sched.lock().unwrap().as_ref() {
            let _ = tx.send(m);
        }
    }

    fn save(&self) {
        self.store.save(&self.cfg.lock().unwrap());
    }

    fn status(&self) -> Status {
        let c = self.cfg.lock().unwrap();
        let running = self.running.lock().unwrap().clone();
        let connected = c.storage.is_some() && c.moved.is_none();
        let empty = Library::default();
        let lib = c.library.as_ref().unwrap_or(&empty);
        let syncs = lib
            .syncs
            .iter()
            .map(|e| {
                let local = c.syncs.get(&e.id).cloned().unwrap_or_default();
                let locked = e.crypto.is_some() && !self.store.has_key(&e.id);
                let waiting = if locked {
                    WAIT_PASSPHRASE
                } else if !local.held.is_empty() {
                    local.held.as_str()
                } else if local.waiting {
                    WAIT_FILE
                } else {
                    ""
                };
                let state = if local.folder.is_none() || !connected {
                    "off"
                } else if running.as_deref() == Some(e.id.as_str()) {
                    "syncing"
                } else if !local.error.is_empty() && !locked {
                    "error"
                } else if !waiting.is_empty() {
                    "waiting"
                } else {
                    "ok"
                };
                SyncInfo {
                    id: e.id.clone(),
                    name: e.name.clone(),
                    preset: e.preset.clone(),
                    folder: local.folder.clone(),
                    state,
                    last_sync: local.last_sync,
                    error: local.error.clone(),
                    files: local.files,
                    size: local.size,
                    devices: lib
                        .devices
                        .iter()
                        .filter(|d| d.id != c.device_id)
                        .filter(|d| d.syncs().is_some_and(|s| s.contains(&e.id)))
                        .map(|d| d.name.clone())
                        .collect(),
                    mode: local.mode,
                    keep_deleted: local.keep_deleted,
                    skip: e.skip.clone(),
                    encrypted: e.crypto.is_some(),
                    locked,
                    waiting: if local.folder.is_some() && connected {
                        waiting.to_string()
                    } else {
                        String::new()
                    },
                }
            })
            .collect();
        let mut settings = c.settings.clone();
        if let Some(l) = &c.library {
            settings.keep_versions = l.keep_versions;
        }
        Status {
            device: Device {
                id: c.device_id.clone(),
                name: c.device_name.clone(),
                platform: "linux",
            },
            storage: c.storage.clone(),
            moved: c.moved,
            syncs,
            settings,
            access: json!({ "files": true, "notifications": true, "battery": true, "usage": true }),
            busy: self.busy.load(Ordering::SeqCst),
        }
    }

    fn status_value(&self) -> Value {
        serde_json::to_value(self.status()).expect("serializable")
    }

    pub fn emit_status(&self) {
        self.events.emit("status", self.status_value());
    }

    fn emit_progress(&self, p: Option<Progress>) {
        self.events.emit(
            "progress",
            p.map(|p| serde_json::to_value(p).expect("serializable"))
                .unwrap_or(Value::Null),
        );
    }

    /// Asks the app to open a sign-in page (carryd has no display).
    fn open(&self, url: &str) -> Result<()> {
        if !self.events.has_clients() {
            return Err(Error::cancelled("Open Carry to sign in."));
        }
        self.events.emit("open", json!({ "url": url }));
        Ok(())
    }

    /// One bridge call. `pickFolder`, `openUrl` and `installUpdate` belong to the app.
    pub fn handle(&self, method: &str, args: &Value) -> Result<Value> {
        match method {
            "status" => Ok(self.status_value()),
            "connectDrive" => {
                let a = self.sign_in(StorageKind::Drive, None)?;
                self.switch_to(a, false)
            }
            "connectNextcloud" => {
                let a = self.sign_in(StorageKind::Nextcloud, Some(arg(args, "server")?))?;
                self.switch_to(a, false)
            }
            "disconnect" => self.disconnect(),
            "moveStorage" => self.move_storage(args),
            "detect" => Ok(json!({ "items": presets::detect(&Env::from_system()) })),
            "searchPcGames" => {
                let items =
                    pcgames::search(&self.dirs.cache, &Env::from_system(), arg(args, "query")?)?;
                Ok(json!({ "items": items }))
            }
            "addSync" => self.add_sync(
                arg(args, "name")?,
                args["preset"].as_str().unwrap_or(""),
                arg(args, "folder")?,
                args["passphrase"].as_str(),
            ),
            "setSyncOptions" => self.set_sync_options(arg(args, "id")?, args),
            "setEncryption" => self.set_encryption(arg(args, "id")?, args["passphrase"].as_str()),
            "changePassphrase" => self.change_passphrase(
                arg(args, "id")?,
                arg(args, "old")?,
                arg(args, "passphrase")?,
            ),
            "unlock" => self.unlock(arg(args, "id")?, arg(args, "passphrase")?),
            "activity" => self.activity(arg(args, "id")?),
            "listFiles" => self.list_files(arg(args, "id")?, args["version"].as_str()),
            "saveFile" => self.save_file(
                arg(args, "id")?,
                arg(args, "path")?,
                args["version"].as_str(),
            ),
            "setFolder" => self.set_folder(arg(args, "id")?, arg(args, "folder")?),
            "renameSync" => self.rename_sync(arg(args, "id")?, arg(args, "name")?),
            "removeSync" => self.remove_sync(
                arg(args, "id")?,
                args["everywhere"].as_bool().unwrap_or(false),
            ),
            "syncNow" => {
                let only = args["id"].as_str().map(|id| vec![id.to_string()]);
                match self.run_ids(only.as_deref(), false) {
                    Err(e) if is_fatal(&e) || e.code == Code::Busy => Err(e),
                    _ => {
                        self.events.notify(Note::Clear);
                        Ok(self.status_value())
                    }
                }
            }
            "pauseSync" => self.pause_sync(arg(args, "id")?),
            "opened" => {
                // a device with no folder here (or in 'manual') catches up on nothing: it still needs
                // the folders list, to show what the other devices added
                let look = self.folders().is_empty() || self.settings().when == When::Manual;
                self.tell(if look {
                    Msg::Look
                } else {
                    Msg::CatchUp(Why::Opened)
                });
                Ok(json!({}))
            }
            "versions" => self.versions(arg(args, "id")?),
            "restore" => self.restore(arg(args, "id")?, arg(args, "version")?),
            "setSettings" => self.set_settings(args),
            "renameDevice" => self.rename_device(arg(args, "name")?),
            "requestAccess" => Ok(json!({})),
            _ => Err(Error::io("Carry can't do that here.")),
        }
    }

    fn sign_in(&self, kind: StorageKind, server: Option<&str>) -> Result<Account> {
        match kind {
            StorageKind::Drive => {
                let client = google::client(&self.dirs.config)?;
                let a = drive::sign_in(&client, &self.endpoints, &|u| self.open(u), &|| false)?;
                Ok(Account::Drive(a))
            }
            StorageKind::Nextcloud => {
                let server = server.ok_or_else(|| Error::io("Missing server."))?;
                let a = nextcloud::sign_in(server, &|u| self.open(u), &|| false)?;
                Ok(Account::Nextcloud(a))
            }
        }
    }

    fn build(&self, a: &Account) -> Result<(Arc<dyn Storage>, StorageConf)> {
        Ok(match a {
            Account::Drive(d) => (
                Arc::new(Drive::new(
                    google::client(&self.dirs.config)?,
                    self.endpoints.clone(),
                    d,
                )),
                StorageConf {
                    kind: StorageKind::Drive,
                    account: d.email.clone(),
                },
            ),
            Account::Nextcloud(n) => (
                Arc::new(Nextcloud::new(n)),
                StorageConf {
                    kind: StorageKind::Nextcloud,
                    account: n.label(),
                },
            ),
        })
    }

    /// Uses a newly signed-in storage. Bases stay when it's the same account again, or the library
    /// was moved there (docs/sync.md: other devices keep their bases); else they go.
    fn switch_to(&self, a: Account, moved_here: bool) -> Result<Value> {
        let (storage, conf) = self.build(&a)?;
        let (lib, _) = library::read(storage.as_ref())?;
        match &a {
            Account::Drive(d) => self.store.save_secret(StorageKind::Drive, d),
            Account::Nextcloud(n) => self.store.save_secret(StorageKind::Nextcloud, n),
        }
        .map_err(|e| Error::local(&self.dirs.data, &e))?;
        {
            let mut c = self.cfg.lock().unwrap();
            let same = c.storage.as_ref() == Some(&conf);
            if !(same || moved_here || c.moved.is_some()) {
                self.store.delete_all_bases();
            }
            if c.storage.as_ref().is_some_and(|s| s.kind != conf.kind) {
                // only one storage's token is kept
                let other = match conf.kind {
                    StorageKind::Drive => "nextcloud.json",
                    StorageKind::Nextcloud => "drive.json",
                };
                let _ = std::fs::remove_file(self.dirs.data.join(other));
            }
            c.moved = lib.moved.as_ref().map(|m| m.to);
            c.library = Some(lib);
            c.storage = Some(conf);
        }
        *self.storage.lock().unwrap() = Some(storage);
        self.save();
        self.emit_status();
        self.tell(Msg::Reconfigure);
        self.tell(Msg::Run(None));
        Ok(self.status_value())
    }

    fn disconnect(&self) -> Result<Value> {
        let _g = self.run_lock.lock().unwrap();
        self.store.delete_secrets();
        self.store.delete_all_bases();
        {
            let mut c = self.cfg.lock().unwrap();
            c.storage = None;
            c.library = None;
            c.moved = None;
        }
        *self.storage.lock().unwrap() = None;
        self.save();
        self.emit_status();
        self.tell(Msg::Reconfigure);
        Ok(self.status_value())
    }

    fn move_storage(&self, args: &Value) -> Result<Value> {
        let to = match arg(args, "to")? {
            "drive" => StorageKind::Drive,
            "nextcloud" => StorageKind::Nextcloud,
            _ => return Err(Error::io("Carry can't move there.")),
        };
        let Ok(_g) = self.run_lock.try_lock() else {
            return Err(Error::busy("Carry is busy syncing. Try again in a moment."));
        };
        let from = self.storage().ok_or_else(no_storage)?;
        let account = self.sign_in(to, args["server"].as_str())?;
        let (target, _) = self.build(&account)?;
        self.busy.store(true, Ordering::SeqCst);
        self.emit_status();
        let device = self.cfg.lock().unwrap().device_id.clone();
        let result = carry_core::moving::move_library(
            from.as_ref(),
            target.as_ref(),
            &device,
            now_ms(),
            &self.dirs.cache.join("tmp"),
            &|p| self.emit_progress(p),
        );
        self.busy.store(false, Ordering::SeqCst);
        if let Err(e) = result {
            self.emit_status();
            return Err(e);
        }
        drop(_g);
        self.switch_to(account, true)
    }

    fn add_sync(
        &self,
        name: &str,
        preset: &str,
        folder: &str,
        passphrase: Option<&str>,
    ) -> Result<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::io("Give it a name."));
        }
        check_folder(folder)?;
        let storage = self.storage().ok_or_else(no_storage)?;
        // PBKDF2 is slow on purpose: on this request's own thread, before any lock
        let key = match passphrase {
            Some(p) => {
                check_passphrase(p)?;
                let k = FolderKey::generate();
                let info = k.protect_with(p, ITERATIONS);
                Some((k, info))
            }
            None => None,
        };
        let id = ids::random_id(8);
        let lib = library::update(storage.as_ref(), |l| {
            let mut e = SyncEntry::new(&id, name, preset, now_ms());
            e.crypto = key.as_ref().map(|k| k.1.clone());
            l.syncs.push(e);
            true
        })?;
        if let Some((k, _)) = &key {
            self.store
                .save_key(&id, k)
                .map_err(|e| Error::local(&self.dirs.data, &e))?;
        }
        self.store.delete_base(&id);
        {
            let mut c = self.cfg.lock().unwrap();
            c.library = Some(lib);
            c.syncs.insert(
                id.clone(),
                LocalSync {
                    folder: Some(folder.to_string()),
                    ..Default::default()
                },
            );
        }
        self.save();
        self.emit_status();
        self.tell(Msg::Reconfigure);
        self.tell(Msg::Run(Some(id)));
        Ok(self.status_value())
    }

    fn set_folder(&self, id: &str, folder: &str) -> Result<Value> {
        check_folder(folder)?;
        {
            let mut c = self.cfg.lock().unwrap();
            let s = c.syncs.entry(id.to_string()).or_default();
            if s.folder.as_deref() != Some(folder) {
                // a new folder merged against the old base would read its missing files as
                // deletions: it starts from an empty base (docs/sync.md)
                self.store.delete_base(id);
                *s = s.moved_to(folder);
            }
        }
        self.save();
        self.emit_status();
        self.tell(Msg::Reconfigure);
        self.tell(Msg::Run(Some(id.to_string())));
        Ok(self.status_value())
    }

    fn rename_sync(&self, id: &str, name: &str) -> Result<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::io("Give it a name."));
        }
        let storage = self.storage().ok_or_else(no_storage)?;
        let lib = library::update(storage.as_ref(), |l| {
            match l.syncs.iter_mut().find(|s| s.id == id) {
                Some(s) if s.name != name => {
                    s.name = name.to_string();
                    true
                }
                _ => false,
            }
        })?;
        self.cfg.lock().unwrap().library = Some(lib);
        self.save();
        self.emit_status();
        Ok(self.status_value())
    }

    /// docs/bridge.md: its run stops after the file in progress, automatic runs leave it until
    /// Sync now.
    fn pause_sync(&self, id: &str) -> Result<Value> {
        self.pause(id);
        if let Some(l) = self.cfg.lock().unwrap().syncs.get_mut(id) {
            l.held = PAUSED.into();
        }
        self.emit_status();
        Ok(self.status_value())
    }

    fn pause(&self, id: &str) {
        self.paused.lock().unwrap().insert(id.to_string());
        if self.running.lock().unwrap().as_deref() == Some(id) {
            *self.pausing.lock().unwrap() = Some(id.to_string());
        }
    }

    fn remove_sync(&self, id: &str, everywhere: bool) -> Result<Value> {
        // its run going on stops first, so this doesn't wait for the whole folder
        self.pause(id);
        let _g = self.run_lock.lock().unwrap();
        self.paused.lock().unwrap().remove(id);
        if everywhere {
            let storage = self.storage().ok_or_else(no_storage)?;
            let lib = library::update(storage.as_ref(), |l| {
                let before = l.syncs.len();
                l.syncs.retain(|s| s.id != id);
                l.syncs.len() != before
            })?;
            storage.delete(&format!("syncs/{id}"))?;
            self.cfg.lock().unwrap().library = Some(lib);
        }
        self.cfg.lock().unwrap().syncs.remove(id);
        self.store.delete_base(id);
        if everywhere {
            self.store.delete_key(id);
        }
        self.save();
        drop(_g);
        self.emit_status();
        self.tell(Msg::Reconfigure);
        Ok(self.status_value())
    }

    /// The library's entry for a sync, as last read.
    fn entry(&self, id: &str) -> Result<SyncEntry> {
        self.cfg
            .lock()
            .unwrap()
            .library
            .as_ref()
            .and_then(|l| l.syncs.iter().find(|s| s.id == id).cloned())
            .ok_or_else(|| Error::io("This sync is gone."))
    }

    /// The key of an encrypted sync (`None` for a plain one); `locked` when it isn't known here.
    fn key_for(&self, e: &SyncEntry) -> Result<Option<FolderKey>> {
        match &e.crypto {
            None => Ok(None),
            Some(c) if c.v != 1 => Err(Error::io(UPDATE_CARRY)),
            Some(_) => self
                .store
                .key(&e.id)
                .map(Some)
                .ok_or_else(|| Error::locked("Enter the passphrase first.")),
        }
    }

    /// state.json of any sync in the library, set up here or not.
    fn read_state(&self, id: &str) -> Result<Read> {
        let storage = self.storage().ok_or_else(no_storage)?;
        let entry = self.entry(id)?;
        let key = self.key_for(&entry)?;
        let state = Layout {
            sync: id,
            key: key.as_ref(),
        }
        .read_state(storage.as_ref())?
        .map(|x| x.0)
        .unwrap_or_default();
        Ok((storage, entry, key, state))
    }

    fn device_name(&self, id: &str) -> String {
        self.cfg
            .lock()
            .unwrap()
            .library
            .as_ref()
            .and_then(|l| {
                l.devices
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.name.clone())
            })
            .unwrap_or_else(|| "Another device".into())
    }

    fn versions(&self, id: &str) -> Result<Value> {
        let (storage, _, _, state) = self.read_state(id)?;
        let devices = self
            .cfg
            .lock()
            .unwrap()
            .library
            .as_ref()
            .map(|l| l.devices.clone())
            .unwrap_or_default();
        let mut out = Vec::new();
        for v in state.versions.iter().rev() {
            let size = match v.size {
                Some(s) => s,
                // written without a size (docs/sync.md): measured on the storage
                None => storage
                    .list(&version_dir(id, &v.id))?
                    .iter()
                    .map(|x| x.1)
                    .sum(),
            };
            out.push(VersionInfo {
                id: v.id.clone(),
                at: v.at,
                device: devices
                    .iter()
                    .find(|d| d.id == v.by)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| "Another device".into()),
                reason: v.reason,
                files: v.files.len(),
                size,
            });
        }
        Ok(json!({ "versions": out }))
    }

    fn restore(&self, id: &str, version: &str) -> Result<Value> {
        let storage = self.storage().ok_or_else(no_storage)?;
        let key = self.key_for(&self.entry(id)?)?;
        {
            let _g = self.run_lock.lock().unwrap();
            self.busy.store(true, Ordering::SeqCst);
            self.emit_status();
            let (device, keep) = {
                let c = self.cfg.lock().unwrap();
                (
                    c.device_id.clone(),
                    c.library.as_ref().map(|l| l.keep_versions).unwrap_or(10),
                )
            };
            let r = carry_core::restore::restore(&carry_core::restore::Restore {
                storage: storage.as_ref(),
                sync: id,
                version,
                device: &device,
                keep_versions: keep,
                now: &now_ms,
                progress: &|p| self.emit_progress(p),
                key: key.as_ref(),
            });
            self.busy.store(false, Ordering::SeqCst);
            r?;
        }
        // then a normal run brings the restored files into the folder
        let _ = self.run_all(Some(id));
        Ok(self.status_value())
    }

    fn set_settings(&self, args: &Value) -> Result<Value> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Partial {
            when: Option<When>,
            every: Option<u32>,
            wifi_only: Option<bool>,
            keep_versions: Option<u32>,
            charging_only: Option<bool>,
            pause_while_playing: Option<bool>,
            notify_new: Option<bool>,
            speed_limit: Option<u32>,
        }
        let p: Partial = serde_json::from_value(args.clone())
            .map_err(|_| Error::io("Carry doesn't know that setting."))?;
        if let Some(k) = p.keep_versions {
            let storage = self.storage().ok_or_else(no_storage)?;
            let lib = library::update(storage.as_ref(), |l| {
                let changed = l.keep_versions != k;
                l.keep_versions = k;
                changed
            })?;
            self.cfg.lock().unwrap().library = Some(lib);
        }
        {
            let mut c = self.cfg.lock().unwrap();
            if let Some(w) = p.when {
                c.settings.when = w;
            }
            if let Some(e) = p.every {
                c.settings.every = e.clamp(5, 10_080);
            }
            if let Some(w) = p.wifi_only {
                c.settings.wifi_only = w;
            }
            if let Some(k) = p.keep_versions {
                c.settings.keep_versions = k;
            }
            if let Some(v) = p.charging_only {
                c.settings.charging_only = v;
            }
            if let Some(v) = p.pause_while_playing {
                c.settings.pause_while_playing = v;
            }
            if let Some(v) = p.notify_new {
                c.settings.notify_new = v;
            }
            if let Some(v) = p.speed_limit {
                c.settings.speed_limit = v;
                carry_core::throttle::set_limit(u64::from(v) * 1024);
            }
        }
        self.save();
        self.emit_status();
        self.tell(Msg::Reconfigure);
        Ok(self.status_value())
    }

    fn rename_device(&self, name: &str) -> Result<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::io("Give it a name."));
        }
        self.cfg.lock().unwrap().device_name = name.to_string();
        self.save();
        // carry.json gets the new name at the next run (soon)
        self.emit_status();
        self.tell(Msg::Run(None));
        Ok(self.status_value())
    }

    /// A run of every sync set up here (or one), not held back by the device settings (a setup
    /// run, a restore). Waits for a run already going on.
    pub fn run_all(&self, only: Option<&str>) -> Result<()> {
        let only = only.map(|id| vec![id.to_string()]);
        self.run_ids(only.as_deref(), false).map(|_| ())
    }

    /// A run of these syncs (`None`: all), after any run going on (one run at a time). `gated`:
    /// an automatic run, which waits for the charger or an app to close (docs/options.md §4).
    pub fn run_ids(&self, only: Option<&[String]>, gated: bool) -> Result<Report> {
        let _g = self.run_lock.lock().unwrap();
        let Some(storage) = self.storage() else {
            return Ok(Report::default());
        };
        self.busy.store(true, Ordering::SeqCst);
        self.emit_status();
        let result = self.run_locked(storage.as_ref(), only, gated);
        self.busy.store(false, Ordering::SeqCst);
        self.save();
        self.emit_status();
        result
    }

    /// The light check (docs/sync.md, "Catch-ups"): only state.json's version per sync; the syncs
    /// whose state.json changed since this device's last run.
    /// The folders list only (carry.json): what other devices added or removed shows up here.
    pub fn look(&self) -> Result<()> {
        self.run_ids(Some(&[]), false).map(|_| ())
    }

    pub fn changed_elsewhere(&self) -> Result<Vec<String>> {
        let Some(storage) = self.storage() else {
            return Ok(Vec::new());
        };
        let mine: Vec<(String, Option<String>)> = {
            let c = self.cfg.lock().unwrap();
            if c.moved.is_some() {
                return Ok(Vec::new());
            }
            c.syncs
                .iter()
                .filter(|(_, s)| s.folder.is_some())
                .map(|(id, s)| (id.clone(), s.seen.clone()))
                .collect()
        };
        let mut changed = Vec::new();
        for (id, seen) in mine {
            let now = storage.version(&carry_core::model::state_path(&id))?;
            if now.is_none() || now != seen {
                changed.push(id);
            }
        }
        Ok(changed)
    }

    /// A run of the scheduler (not Sync now): a failure other than no network, or a conflict copy
    /// kept, leaves a notification; a run that works takes the failure one away. Returns when to
    /// look again at syncs that wait for the charger or an app.
    pub fn background(&self, only: Option<&[String]>) -> Result<Option<Duration>> {
        if only.is_some_and(|o| o.is_empty()) {
            return Ok(None);
        }
        let result = self.run_ids(only, true);
        match &result {
            Err(e) if e.code == Code::Offline => {}
            Err(e) => self.events.notify(Note::Failed(e.message.clone())),
            Ok(r) => {
                match r.errors.iter().find(|(_, e)| e.code != Code::Offline) {
                    Some((_, e)) => self.events.notify(Note::Failed(e.message.clone())),
                    None if r.errors.is_empty() => self.events.notify(Note::Clear),
                    None => {}
                }
                for name in &r.conflicts {
                    self.events.notify(Note::Conflict(name.clone()));
                }
                for text in &r.new_files {
                    self.events.notify(Note::New(text.clone()));
                }
            }
        }
        result.map(|r| r.recheck)
    }

    /// Why an automatic run of this sync waits now, if it does.
    fn hold(&self, entry: &SyncEntry) -> Option<(String, Duration)> {
        let s = self.settings();
        if s.charging_only && !(self.probes.charging)() {
            return Some((WAIT_CHARGER.into(), CHARGER_EVERY));
        }
        if s.pause_while_playing
            && let Some(p) = presets::find(&entry.preset)
            && (self.probes.running)(&p.apps.linux)
        {
            return Some((format!("Waiting for {} to close.", p.name), APPS_EVERY));
        }
        None
    }

    /// The syncs held back that may go now, and when to look again at the others. Cheap: only
    /// /sys and /proc (the scheduler asks every 30 s or every minute, only while one waits).
    pub fn released(&self) -> (Vec<String>, Option<Duration>) {
        let held: Vec<SyncEntry> = {
            let c = self.cfg.lock().unwrap();
            let Some(lib) = c.library.as_ref() else {
                return (Vec::new(), None);
            };
            lib.syncs
                .iter()
                .filter(|e| c.syncs.get(&e.id).is_some_and(|l| !l.held.is_empty()))
                .filter(|e| !self.paused.lock().unwrap().contains(&e.id))
                .cloned()
                .collect()
        };
        let mut free = Vec::new();
        let mut again: Option<Duration> = None;
        let mut changed = false;
        for e in held {
            let hold = self.hold(&e);
            let mut c = self.cfg.lock().unwrap();
            let Some(l) = c.syncs.get_mut(&e.id) else {
                continue;
            };
            match hold {
                Some((why, every)) => {
                    changed |= l.held != why;
                    l.held = why;
                    again = Some(again.map_or(every, |a| a.min(every)));
                }
                None => free.push(e.id.clone()),
            }
        }
        if changed {
            self.emit_status();
        }
        (free, again)
    }

    fn run_locked(
        &self,
        storage: &dyn Storage,
        only: Option<&[String]>,
        gated: bool,
    ) -> Result<Report> {
        let now = now_ms();
        let (me, name, mine) = {
            let c = self.cfg.lock().unwrap();
            let mut mine: Vec<String> = c
                .syncs
                .iter()
                .filter(|(_, s)| s.folder.is_some())
                .map(|(id, _)| id.clone())
                .collect();
            mine.sort();
            (c.device_id.clone(), c.device_name.clone(), mine)
        };
        let lib = library::update(storage, |l| {
            if l.moved.is_some() {
                return false;
            }
            update_device(l, &me, &name, &mine, now)
        });
        let lib = match lib {
            Ok(l) => l,
            Err(e) => {
                self.mark_all(&e);
                return Err(e);
            }
        };
        let moved = lib.moved.as_ref().map(|m| m.to);
        let mut followed = Vec::new();
        {
            let mut c = self.cfg.lock().unwrap();
            c.moved = moved;
            // encryption turned on or off elsewhere: this device's folder moves to the new sync
            // (docs/options.md §7), from an empty base (the files match: nothing moves)
            for e in &lib.syncs {
                if let Some(old) = &e.replaces
                    && !c.syncs.contains_key(&e.id)
                    && let Some(l) = c.syncs.remove(old)
                {
                    if let Some(f) = &l.folder {
                        c.syncs.insert(e.id.clone(), l.moved_to(f));
                        followed.push(e.id.clone());
                    }
                    self.store.delete_base(old);
                    self.store.delete_key(old);
                }
            }
            // a sync removed everywhere by another device: forget it here too
            let known: Vec<String> = lib.syncs.iter().map(|s| s.id.clone()).collect();
            let gone: Vec<String> = c
                .syncs
                .keys()
                .filter(|id| !known.contains(id))
                .cloned()
                .collect();
            for id in gone {
                c.syncs.remove(&id);
                self.store.delete_base(&id);
                self.store.delete_key(&id);
            }
            c.library = Some(lib.clone());
        }
        if !followed.is_empty() {
            self.tell(Msg::Reconfigure);
        }
        let mut report = Report::default();
        if moved.is_some() {
            // docs/sync.md: a moved library stops syncing until the new storage is connected
            return Ok(report);
        }
        for entry in &lib.syncs {
            if only.is_some_and(|o| !o.contains(&entry.id) && !followed.contains(&entry.id)) {
                continue;
            }
            let folder = self
                .cfg
                .lock()
                .unwrap()
                .syncs
                .get(&entry.id)
                .and_then(|s| s.folder.clone());
            let Some(folder) = folder else { continue };
            let key = match self.key_for(entry) {
                Ok(k) => k,
                // locked: no run until `unlock` (the status says so)
                Err(e) if e.code == Code::Locked => continue,
                Err(e) => {
                    self.set_error(&entry.id, &e);
                    report.errors.push((entry.name.clone(), e));
                    continue;
                }
            };
            if gated && self.paused.lock().unwrap().contains(&entry.id) {
                continue;
            }
            if !gated
                && self.paused.lock().unwrap().remove(&entry.id)
                && let Some(l) = self.cfg.lock().unwrap().syncs.get_mut(&entry.id)
            {
                l.held.clear();
            }
            let hold = if gated { self.hold(entry) } else { None };
            if let Some(l) = self.cfg.lock().unwrap().syncs.get_mut(&entry.id) {
                l.held = hold.as_ref().map(|h| h.0.clone()).unwrap_or_default();
            }
            if let Some((_, every)) = hold {
                report.recheck = Some(report.recheck.map_or(every, |r| r.min(every)));
                continue;
            }
            match self.run_one(storage, entry, &folder, lib.keep_versions, key.as_ref()) {
                Ok(out) => {
                    if out.conflicts > 0 {
                        report.conflicts.push(entry.name.clone());
                    }
                    if gated && out.downloaded > 0 && self.settings().notify_new {
                        let from = (out.downloaded_from.len() == 1)
                            .then(|| out.downloaded_from.iter().next())
                            .flatten()
                            .and_then(|id| lib.devices.iter().find(|d| &d.id == id))
                            .map(|d| d.name.clone());
                        report.new_files.push(new_files_text(
                            &entry.name,
                            out.downloaded,
                            from.as_deref(),
                        ));
                    }
                }
                Err(e) if is_fatal(&e) => return Err(e),
                Err(e) if e.code == Code::Cancelled => {}
                Err(e) => report.errors.push((entry.name.clone(), e)),
            }
        }
        Ok(report)
    }

    fn set_error(&self, id: &str, e: &Error) {
        if let Some(l) = self.cfg.lock().unwrap().syncs.get_mut(id) {
            l.error = e.message.clone();
        }
    }

    fn mark_all(&self, e: &Error) {
        let mut c = self.cfg.lock().unwrap();
        for s in c.syncs.values_mut().filter(|s| s.folder.is_some()) {
            s.error = e.message.clone();
        }
    }

    /// The skip patterns of a sync: the preset's, then the person's (docs/options.md §3).
    fn skip_for(entry: &SyncEntry) -> Skip {
        let mut all = presets::find(&entry.preset)
            .map(|p| p.skip)
            .unwrap_or_default();
        all.extend(entry.skip.iter().cloned());
        Skip::new(&all)
    }

    /// One sync's run.
    fn run_one(
        &self,
        storage: &dyn Storage,
        entry: &SyncEntry,
        folder: &str,
        keep: u32,
        key: Option<&FolderKey>,
    ) -> Result<Outcome> {
        let label = format!("Syncing {}", entry.name);
        self.run_into(storage, entry, &entry.id, folder, keep, key, &label)
    }

    /// A run of `entry`'s folder into the sync `id` (itself, or the new sync of `setEncryption`).
    #[allow(clippy::too_many_arguments)]
    fn run_into(
        &self,
        storage: &dyn Storage,
        entry: &SyncEntry,
        id: &str,
        folder: &str,
        keep: u32,
        key: Option<&FolderKey>,
        label: &str,
    ) -> Result<Outcome> {
        let skip = Self::skip_for(entry);
        let fresh = id != entry.id;
        let base = if fresh {
            Default::default()
        } else {
            self.store.base(id)
        };
        let (device, local) = {
            let c = self.cfg.lock().unwrap();
            (
                c.device_id.clone(),
                c.syncs.get(&entry.id).cloned().unwrap_or_default(),
            )
        };
        // the last run failed, or this is the first since carryd started: it may have been cut
        // off between its uploads and its state.json write
        let recheck = !local.error.is_empty() || !self.ran.lock().unwrap().contains(id);
        *self.running.lock().unwrap() = Some(entry.id.clone());
        self.emit_status();
        let mut ctx = Ctx::new(storage, id, std::path::Path::new(folder), &device, &skip);
        ctx.keep_versions = keep;
        ctx.label = label;
        let progress = |p: Option<Progress>| {
            self.emit_progress(p.map(|p| Progress {
                id: Some(entry.id.clone()),
                ..p
            }))
        };
        let stop = || self.pausing.lock().unwrap().as_deref() == Some(entry.id.as_str());
        ctx.stop = &stop;
        ctx.progress = &progress;
        ctx.mode = if fresh { Mode::Both } else { local.mode };
        ctx.keep_deleted = local.keep_deleted;
        ctx.key = key;
        ctx.recheck = recheck;
        let result = carry_core::run::run(&ctx, &base);
        *self.running.lock().unwrap() = None;
        {
            let mut p = self.pausing.lock().unwrap();
            if p.as_deref() == Some(entry.id.as_str()) {
                *p = None;
            }
        }
        if result.as_ref().is_err_and(|e| e.code == Code::Cancelled) && !fresh {
            // the next run checks what this one already sent, and doesn't send it again
            self.ran.lock().unwrap().remove(id);
            if let Some(l) = self.cfg.lock().unwrap().syncs.get_mut(id) {
                l.held = PAUSED.into();
            }
            return result;
        }
        if fresh {
            return result;
        }
        self.ran.lock().unwrap().insert(id.to_string());
        let mut c = self.cfg.lock().unwrap();
        let local = c.syncs.entry(id.to_string()).or_default();
        match result {
            Ok(out) => {
                if let Err(e) = self.store.save_base(id, &out.base) {
                    eprintln!("carryd: can't save the base of {id}: {e}");
                }
                let (files, size) = out.state.totals();
                local.last_sync = now_ms();
                local.error.clear();
                local.waiting = out.waiting;
                local.files = files;
                local.size = size;
                local.seen = out.seen.clone();
                Ok(out)
            }
            Err(e) => {
                if e.code != Code::Offline {
                    eprintln!("carryd: {}: {}", entry.name, e.message);
                }
                local.error = e.message.clone();
                Err(e)
            }
        }
    }

    fn set_sync_options(&self, id: &str, args: &Value) -> Result<Value> {
        let mode = match args["mode"].as_str() {
            None => None,
            Some("both") => Some(Mode::Both),
            Some("send") => Some(Mode::Send),
            Some(_) => return Err(Error::io("Carry can't sync that way.")),
        };
        if let Some(list) = args.get("skip").filter(|v| !v.is_null()) {
            let skip: Vec<String> = serde_json::from_value::<Vec<String>>(list.clone())
                .map_err(|_| Error::io("Carry doesn't know that setting."))?
                .into_iter()
                .map(|p| p.trim().to_string())
                .filter(|p| !p.is_empty())
                .collect();
            let storage = self.storage().ok_or_else(no_storage)?;
            // shared: a conditional carry.json write
            let lib = library::update(storage.as_ref(), |l| {
                match l.syncs.iter_mut().find(|s| s.id == id) {
                    Some(s) if s.skip != skip => {
                        s.skip = skip.clone();
                        true
                    }
                    _ => false,
                }
            })?;
            self.cfg.lock().unwrap().library = Some(lib);
        }
        {
            let mut c = self.cfg.lock().unwrap();
            let l = c.syncs.entry(id.to_string()).or_default();
            if let Some(m) = mode {
                l.mode = m;
            }
            if let Some(k) = args["keepDeleted"].as_bool() {
                l.keep_deleted = k;
            }
        }
        self.save();
        self.emit_status();
        self.tell(Msg::Run(Some(id.to_string())));
        Ok(self.status_value())
    }

    fn unlock(&self, id: &str, passphrase: &str) -> Result<Value> {
        let entry = self.entry(id)?;
        let Some(info) = &entry.crypto else {
            return Err(Error::io("This folder isn't encrypted."));
        };
        // PBKDF2: on this request's thread, holding no lock
        let key = FolderKey::unlock(info, passphrase)?;
        self.store
            .save_key(id, &key)
            .map_err(|e| Error::local(&self.dirs.data, &e))?;
        self.emit_status();
        self.tell(Msg::Run(Some(id.to_string())));
        Ok(self.status_value())
    }

    fn change_passphrase(&self, id: &str, old: &str, passphrase: &str) -> Result<Value> {
        check_passphrase(passphrase)?;
        let storage = self.storage().ok_or_else(no_storage)?;
        // the newest crypto, so a change made elsewhere meanwhile is seen
        let (lib, _) = library::read(storage.as_ref())?;
        let info = lib
            .syncs
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.crypto.clone())
            .ok_or_else(|| Error::io("This folder isn't encrypted."))?;
        let key = FolderKey::unlock(&info, old)?;
        let new = key.protect_with(passphrase, ITERATIONS);
        // re-wraps K only: nothing else moves; refused if someone changed it meanwhile
        let mut stale = false;
        let lib = library::update(storage.as_ref(), |l| {
            match l.syncs.iter_mut().find(|s| s.id == id) {
                Some(s) if s.crypto.as_ref() == Some(&info) => {
                    s.crypto = Some(new.clone());
                    true
                }
                _ => {
                    stale = true;
                    false
                }
            }
        })?;
        if stale {
            return Err(Error::busy(
                "Another device changed the passphrase. Try again.",
            ));
        }
        self.store
            .save_key(id, &key)
            .map_err(|e| Error::local(&self.dirs.data, &e))?;
        self.cfg.lock().unwrap().library = Some(lib);
        self.save();
        self.emit_status();
        Ok(self.status_value())
    }

    /// Turns encryption on (a passphrase) or off (`None`): a new sync made from this device's
    /// folder replaces the old one everywhere, versions included (docs/options.md §7).
    fn set_encryption(&self, id: &str, passphrase: Option<&str>) -> Result<Value> {
        if let Some(p) = passphrase {
            check_passphrase(p)?;
        }
        // first everything the old sync holds, so the new one starts complete
        let _ = self.run_all(Some(id));
        let storage = self.storage().ok_or_else(no_storage)?;
        let entry = self.entry(id)?;
        if entry.crypto.is_some() == passphrase.is_some() {
            return Ok(self.status_value());
        }
        // the old sync must be readable here (unlocked) to be copied
        self.key_for(&entry)?;
        let local = self
            .cfg
            .lock()
            .unwrap()
            .syncs
            .get(id)
            .cloned()
            .unwrap_or_default();
        let (Some(folder), Mode::Both) = (local.folder.clone(), local.mode) else {
            return Err(Error::io("Sync both ways on this device first."));
        };
        if !local.error.is_empty() {
            return Err(Error::io(local.error));
        }
        let key = passphrase.map(|p| {
            let k = FolderKey::generate();
            let info = k.protect_with(p, ITERATIONS);
            (k, info)
        });
        let _g = self.run_lock.lock().unwrap();
        self.busy.store(true, Ordering::SeqCst);
        self.emit_status();
        let new_id = ids::random_id(8);
        let keep = self
            .cfg
            .lock()
            .unwrap()
            .library
            .as_ref()
            .map(|l| l.keep_versions)
            .unwrap_or(10);
        let label = if key.is_some() {
            "Encrypting"
        } else {
            "Decrypting"
        };
        let result = (|| {
            let out = self.run_into(
                storage.as_ref(),
                &entry,
                &new_id,
                &folder,
                keep,
                key.as_ref().map(|k| &k.0),
                label,
            )?;
            if out.waiting {
                return Err(Error::busy(
                    "A file in this folder is still being written. Try again in a moment.",
                ));
            }
            let lib = library::update(storage.as_ref(), |l| {
                let Some(i) = l.syncs.iter().position(|s| s.id == id) else {
                    return false;
                };
                let mut e = l.syncs[i].clone();
                e.id = new_id.clone();
                e.created = now_ms();
                e.crypto = key.as_ref().map(|k| k.1.clone());
                e.replaces = Some(id.to_string());
                l.syncs[i] = e;
                true
            })?;
            if !lib.syncs.iter().any(|s| s.id == new_id) {
                return Err(Error::io("This sync is gone."));
            }
            Ok((out, lib))
        })();
        let value = match result {
            Ok((out, lib)) => {
                if let Some((k, _)) = &key
                    && let Err(e) = self.store.save_key(&new_id, k)
                {
                    eprintln!("carryd: can't save a key: {e}");
                }
                if let Err(e) = self.store.save_base(&new_id, &out.base) {
                    eprintln!("carryd: can't save the base of {new_id}: {e}");
                }
                if let Err(e) = storage.delete(&format!("syncs/{id}")) {
                    // nothing lists it any more: only unused bytes stay
                    eprintln!("carryd: can't delete the old sync {id}: {}", e.message);
                }
                let mut c = self.cfg.lock().unwrap();
                let mut l = local.moved_to(&folder);
                let (files, size) = out.state.totals();
                l.last_sync = now_ms();
                l.files = files;
                l.size = size;
                l.seen = out.seen;
                c.syncs.remove(id);
                c.syncs.insert(new_id.clone(), l);
                c.library = Some(lib);
                drop(c);
                self.store.delete_base(id);
                self.store.delete_key(id);
                self.ran.lock().unwrap().insert(new_id.clone());
                Ok(())
            }
            Err(e) => {
                // half-way: the new sync goes, the old one stays as it was
                let _ = storage.delete(&format!("syncs/{new_id}"));
                Err(e)
            }
        };
        self.busy.store(false, Ordering::SeqCst);
        self.emit_progress(None);
        drop(_g);
        self.save();
        self.emit_status();
        self.tell(Msg::Reconfigure);
        value.map(|_| self.status_value())
    }

    fn activity(&self, id: &str) -> Result<Value> {
        let (_, _, _, state) = self.read_state(id)?;
        let items: Vec<ActivityItem> = state
            .activity
            .iter()
            .map(|a| ActivityItem {
                at: a.at,
                device: self.device_name(&a.device),
                up: a.up,
                down: a.down,
                removed: a.removed,
                conflicts: a.conflicts,
                paths: a.paths.clone(),
            })
            .collect();
        Ok(json!({ "items": items }))
    }

    fn list_files(&self, id: &str, version: Option<&str>) -> Result<Value> {
        let (storage, _, key, state) = self.read_state(id)?;
        let mut items: Vec<StoredFile> = match version {
            None => state
                .files
                .iter()
                .filter(|(_, e)| !e.deleted)
                .map(|(p, e)| StoredFile {
                    path: p.clone(),
                    size: e.size,
                    modified: e.modified,
                })
                .collect(),
            Some(v) => {
                let v = state
                    .versions
                    .iter()
                    .find(|x| x.id == v)
                    .ok_or_else(|| Error::io("This version is gone."))?;
                let layout = Layout {
                    sync: id,
                    key: key.as_ref(),
                };
                let sizes: std::collections::HashMap<String, u64> =
                    storage.list(&version_dir(id, &v.id))?.into_iter().collect();
                v.files
                    .iter()
                    .filter_map(|p| {
                        let size = *sizes.get(&layout.version(&v.id, p))?;
                        Some(StoredFile {
                            path: p.clone(),
                            size: if key.is_some() { plain_len(size) } else { size },
                            modified: v.at,
                        })
                    })
                    .collect()
            }
        };
        items.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
        Ok(json!({ "items": items }))
    }

    /// Writes a file of the storage (now, or in a version) to Downloads/Carry/<sync name>/<path>,
    /// replacing one saved there before.
    fn save_file(&self, id: &str, path: &str, version: Option<&str>) -> Result<Value> {
        if !safe_path(path) {
            return Err(Error::io("This file is gone."));
        }
        let (storage, entry, key, state) = self.read_state(id)?;
        let layout = Layout {
            sync: id,
            key: key.as_ref(),
        };
        let src = match version {
            None => {
                if !state.files.get(path).is_some_and(|e| !e.deleted) {
                    return Err(Error::io("This file is gone."));
                }
                layout.file(path)
            }
            Some(v) => layout.version(v, path),
        };
        // a sync's name may hold a "/": never a folder of its own
        let name: String = entry
            .name
            .chars()
            .map(|c| if c == '/' || c == '\\' { '-' } else { c })
            .collect();
        let name = if name.trim_matches('.').is_empty() {
            "Carry".to_string()
        } else {
            name
        };
        let target = self.dirs.downloads.join("Carry").join(name).join(path);
        let dir = target.parent().expect("a file has a folder").to_path_buf();
        std::fs::create_dir_all(&dir).map_err(|e| Error::local(&dir, &e))?;
        let tmp = dir.join(format!(".carry-{}.tmp", ids::random_id(8)));
        let result = (|| {
            let file = std::fs::File::create(&tmp).map_err(|e| Error::local(&tmp, &e))?;
            let mut w = std::io::BufWriter::new(file);
            match layout.download(storage.as_ref(), &src, &mut w)? {
                Got::Done => {}
                Got::Missing => return Err(Error::io("This file is gone.")),
                Got::Bad => return Err(Error::io("A file on the storage is damaged.")),
            }
            use std::io::Write;
            w.flush().map_err(|e| Error::local(&tmp, &e))?;
            std::fs::rename(&tmp, &target).map_err(|e| Error::local(&target, &e))
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result?;
        Ok(json!({ "saved": target.to_string_lossy() }))
    }
}

fn check_passphrase(p: &str) -> Result<()> {
    if p.chars().count() < PASSPHRASE_MIN {
        return Err(Error::locked("Use at least 8 characters."));
    }
    Ok(())
}

/// This device's entry in carry.json: name, platform, its syncs, `seen` at most hourly
/// (docs/sync.md). Returns whether anything changed.
fn update_device(l: &mut Library, id: &str, name: &str, syncs: &[String], now: i64) -> bool {
    let list = Value::from(syncs.to_vec());
    match l.devices.iter_mut().find(|d| d.id == id) {
        Some(d) => {
            let stale = d.name != name
                || d.platform != "linux"
                || d.syncs().as_deref() != Some(syncs)
                || now - d.seen >= SEEN_EVERY_MS;
            if stale {
                d.name = name.to_string();
                d.platform = "linux".into();
                d.seen = now;
                d.extra.insert(DEVICE_SYNCS_KEY.into(), list);
            }
            stale
        }
        None => {
            let mut extra = serde_json::Map::new();
            extra.insert(DEVICE_SYNCS_KEY.into(), list);
            l.devices.push(DeviceEntry {
                id: id.to_string(),
                name: name.to_string(),
                platform: "linux".into(),
                seen: now,
                extra,
            });
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carry_core::storage::MemStorage;

    #[derive(Default)]
    struct Seen(Mutex<Vec<(String, Value)>>);
    impl Events for Seen {
        fn emit(&self, event: &str, data: Value) {
            self.0.lock().unwrap().push((event.into(), data));
        }
        fn has_clients(&self) -> bool {
            false
        }
        fn notify(&self, note: Note) {
            self.0
                .lock()
                .unwrap()
                .push(("notify".into(), json!(format!("{note:?}"))));
        }
    }

    fn notes(e: &Seen) -> Vec<String> {
        e.0.lock()
            .unwrap()
            .iter()
            .filter(|x| x.0 == "notify")
            .map(|x| x.1.as_str().unwrap().to_string())
            .collect()
    }

    struct Dev {
        d: Daemon,
        _data: tempfile::TempDir,
        folder: tempfile::TempDir,
        events: Arc<Seen>,
    }

    fn device(s: &Arc<MemStorage>, name: &str) -> Dev {
        let data = tempfile::tempdir().unwrap();
        let events = Arc::new(Seen::default());
        let d = Daemon::new(
            Dirs {
                data: data.path().join("data"),
                cache: data.path().join("cache"),
                config: data.path().join("config"),
                socket: data.path().join("s.sock"),
                downloads: data.path().join("Downloads"),
            },
            events.clone(),
        );
        d.handle("renameDevice", &json!({ "name": name })).unwrap();
        d.use_storage(s.clone(), "bob@cloud");
        Dev {
            d,
            _data: data,
            folder: tempfile::tempdir().unwrap(),
            events,
        }
    }

    fn write(dir: &std::path::Path, p: &str, data: &[u8]) {
        let f = dir.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, data).unwrap();
        // older than the 3 s "still being written" window
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60))
            .unwrap();
    }

    #[test]
    fn defaults() {
        let dir = tempfile::tempdir().unwrap();
        let d = Daemon::new(
            Dirs {
                data: dir.path().into(),
                cache: dir.path().join("c"),
                config: dir.path().join("cfg"),
                socket: dir.path().join("s"),
                downloads: dir.path().join("dl"),
            },
            Arc::new(Seen::default()),
        );
        let s = d.handle("status", &json!({})).unwrap();
        assert_eq!(s["device"]["platform"], "linux");
        assert_eq!(s["device"]["id"].as_str().unwrap().len(), 8);
        assert!(s["storage"].is_null());
        assert!(s["moved"].is_null());
        assert_eq!(
            s["settings"],
            json!({ "when": "change", "every": 60, "wifiOnly": true, "keepVersions": 10,
                "chargingOnly": false, "pauseWhilePlaying": false, "notifyNew": false, "speedLimit": 0 })
        );
        assert_eq!(s["access"]["files"], true);
        assert_eq!(s["access"]["usage"], true);
        assert_eq!(s["busy"], false);
        let e = d.handle("connectDrive", &json!({})).unwrap_err();
        assert_eq!(e.code, Code::Io);
        assert_eq!(e.message, "Google Drive isn't set up in this build.");
        let e = d
            .handle(
                "addSync",
                &json!({ "name": "x", "preset": "", "folder": "/" }),
            )
            .unwrap_err();
        assert_eq!(e.message, "Connect a storage first.");
        let id = s["device"]["id"].clone();
        // the id stays across restarts
        let again = Daemon::new(d.dirs.clone(), Arc::new(Seen::default()));
        assert_eq!(
            again.handle("status", &json!({})).unwrap()["device"]["id"],
            id
        );
        let items = d.handle("detect", &json!({})).unwrap();
        assert!(
            items["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["preset"] == "steam")
        );
    }

    #[test]
    fn two_devices_through_carryd() {
        let s = Arc::new(MemStorage::new(StorageKind::Nextcloud));
        let a = device(&s, "Desk");
        let b = device(&s, "Steam Deck");
        write(a.folder.path(), "SNES/zelda.srm", b"one");
        let folder_a = a.folder.path().to_str().unwrap();
        let st = a
            .d
            .handle("addSync", &json!({ "name": "RetroArch saves", "preset": "retroarch-saves", "folder": folder_a }))
            .unwrap();
        let id = st["syncs"][0]["id"].as_str().unwrap().to_string();
        let st = a.d.handle("syncNow", &json!({})).unwrap();
        let sync = &st["syncs"][0];
        assert_eq!(sync["state"], "ok", "{st}");
        assert_eq!(
            (sync["files"].clone(), sync["size"].clone()),
            (json!(1), json!(3))
        );
        assert!(sync["lastSync"].as_i64().unwrap() > 0);
        assert!(
            a.events
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.0 == "status" && e.1["busy"] == true)
        );

        // b sees the sync, not set up yet; a is listed as having it
        let st = b.d.handle("syncNow", &json!({})).unwrap();
        let sync = &st["syncs"][0];
        assert_eq!(
            (sync["folder"].clone(), sync["state"].clone()),
            (Value::Null, json!("off"))
        );
        assert_eq!(sync["devices"], json!(["Desk"]));
        let folder_b = b.folder.path().to_str().unwrap();
        b.d.handle("setFolder", &json!({ "id": id, "folder": folder_b }))
            .unwrap();
        b.d.handle("syncNow", &json!({ "id": id })).unwrap();
        assert_eq!(
            std::fs::read(b.folder.path().join("SNES/zelda.srm")).unwrap(),
            b"one"
        );

        // b edits, a gets it; versions are newest first with the device's name
        write(b.folder.path(), "SNES/zelda.srm", b"two!");
        b.d.handle("syncNow", &json!({})).unwrap();
        write(b.folder.path(), "SNES/zelda.srm", b"three");
        std::fs::File::options()
            .write(true)
            .open(b.folder.path().join("SNES/zelda.srm"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(30))
            .unwrap();
        b.d.handle("syncNow", &json!({})).unwrap();
        let st = a.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(st["syncs"][0]["devices"], json!(["Steam Deck"]));
        assert_eq!(
            std::fs::read(a.folder.path().join("SNES/zelda.srm")).unwrap(),
            b"three"
        );
        let v = a.d.handle("versions", &json!({ "id": id })).unwrap();
        let list = v["versions"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        assert!(list[0]["at"].as_i64() >= list[1]["at"].as_i64());
        assert_eq!(list[0]["device"], "Steam Deck");
        assert_eq!(list[0]["reason"], "replaced");
        assert_eq!(
            (list[1]["files"].clone(), list[1]["size"].clone()),
            (json!(1), json!(3))
        );

        // restore "one" from a: both folders get it back
        let oldest = list[1]["id"].as_str().unwrap();
        a.d.handle("restore", &json!({ "id": id, "version": oldest }))
            .unwrap();
        assert_eq!(
            std::fs::read(a.folder.path().join("SNES/zelda.srm")).unwrap(),
            b"one"
        );
        assert!(
            a.events
                .0
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.0 == "progress" && e.1.is_null())
        );
        b.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(
            std::fs::read(b.folder.path().join("SNES/zelda.srm")).unwrap(),
            b"one"
        );

        // keepVersions is shared through carry.json
        a.d.handle(
            "setSettings",
            &json!({ "keepVersions": 5, "when": "manual" }),
        )
        .unwrap();
        let st = b.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(st["settings"]["keepVersions"], 5);
        assert_eq!(st["settings"]["when"], "change", "`when` is per device");

        // removed everywhere by a: gone from b at its next run, files on the storage too
        a.d.handle("removeSync", &json!({ "id": id, "everywhere": true }))
            .unwrap();
        assert!(
            s.paths()
                .iter()
                .all(|p| !p.starts_with(&format!("syncs/{id}")))
        );
        let st = b.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(st["syncs"], json!([]));
        assert!(
            b.folder.path().join("SNES/zelda.srm").exists(),
            "the folder's files stay"
        );
    }

    #[test]
    fn a_moved_library_stops_syncing() {
        let s = Arc::new(MemStorage::new(StorageKind::Nextcloud));
        let a = device(&s, "Desk");
        a.d.handle("syncNow", &json!({})).unwrap();
        library::update(s.as_ref(), |l| {
            l.moved = Some(carry_core::model::Moved {
                to: StorageKind::Drive,
                at: 1,
                by: "x".into(),
                extra: Default::default(),
            });
            true
        })
        .unwrap();
        let st = a.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(st["moved"], "drive");
        assert!(a.d.folders().is_empty());
        let st = a.d.handle("disconnect", &json!({})).unwrap();
        assert!(st["storage"].is_null() && st["moved"].is_null());
    }

    #[test]
    fn a_device_with_no_folder_sees_what_the_others_added() {
        let s = Arc::new(MemStorage::new(StorageKind::Nextcloud));
        let a = device(&s, "Desk");
        let b = device(&s, "Deck");
        b.d.handle("syncNow", &json!({})).unwrap();
        let fa = a.folder.path().to_str().unwrap();
        a.d.handle(
            "addSync",
            &json!({ "name": "Saves", "preset": "", "folder": fa }),
        )
        .unwrap();
        b.d.look().unwrap();
        let st = b.d.handle("status", &json!({})).unwrap();
        assert_eq!(st["syncs"][0]["name"], "Saves");
        assert!(st["syncs"][0]["folder"].is_null());
    }

    #[test]
    fn the_light_check_and_background_notes() {
        let s = Arc::new(MemStorage::new(StorageKind::Nextcloud));
        let a = device(&s, "Desk");
        let b = device(&s, "Deck");
        write(a.folder.path(), "a.srm", b"1");
        let fa = a.folder.path().to_str().unwrap();
        let st =
            a.d.handle(
                "addSync",
                &json!({ "name": "Saves", "preset": "", "folder": fa }),
            )
            .unwrap();
        let id = st["syncs"][0]["id"].as_str().unwrap().to_string();
        let fb = b.folder.path().to_str().unwrap();
        b.d.handle("setFolder", &json!({ "id": id, "folder": fb }))
            .unwrap();

        // a run that wrote reads the new version once: its own write isn't news
        a.d.background(None).unwrap();
        assert!(
            a.d.changed_elsewhere().unwrap().is_empty(),
            "nothing new: no run"
        );
        // b's download writes its activity entry: a sees that once
        b.d.background(None).unwrap();
        assert_eq!(a.d.changed_elsewhere().unwrap(), vec![id.clone()]);
        a.d.background(None).unwrap();
        b.d.background(None).unwrap();
        assert!(a.d.changed_elsewhere().unwrap().is_empty());
        assert!(b.d.changed_elsewhere().unwrap().is_empty());

        // b writes: a's light check sees it, and the run brings the file
        write(b.folder.path(), "b.srm", b"2");
        b.d.background(None).unwrap();
        let ids = a.d.changed_elsewhere().unwrap();
        assert_eq!(ids, vec![id.clone()]);
        a.d.background(Some(&ids)).unwrap();
        assert_eq!(std::fs::read(a.folder.path().join("b.srm")).unwrap(), b"2");
        assert!(notes(&a.events).iter().all(|n| n == "Clear"));

        // a conflict copy kept on b: a note
        write(a.folder.path(), "a.srm", b"from a, newer");
        write(b.folder.path(), "a.srm", b"from b");
        std::fs::File::options()
            .write(true)
            .open(b.folder.path().join("a.srm"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(120))
            .unwrap();
        a.d.background(None).unwrap();
        b.d.background(None).unwrap();
        assert!(
            notes(&b.events).contains(&"Conflict(\"Saves\")".to_string()),
            "{:?}",
            notes(&b.events)
        );

        // a failure that isn't the network: a note with the message
        std::fs::remove_dir_all(b.folder.path()).unwrap();
        b.d.background(None).unwrap();
        assert_eq!(
            notes(&b.events).last().unwrap(),
            "Failed(\"This folder is gone. Pick it again.\")"
        );

        // opened answers at once
        assert_eq!(a.d.handle("opened", &json!({})).unwrap(), json!({}));
    }

    fn add(d: &Dev, name: &str, preset: &str, passphrase: Option<&str>) -> String {
        let folder = d.folder.path().to_str().unwrap();
        let mut args = json!({ "name": name, "preset": preset, "folder": folder });
        if let Some(p) = passphrase {
            args["passphrase"] = json!(p);
        }
        let st = d.d.handle("addSync", &args).unwrap();
        st["syncs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["name"] == name)
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn sync_info(d: &Dev, id: &str) -> Value {
        let st = d.d.handle("status", &json!({})).unwrap();
        st["syncs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id)
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn set_up(d: &Dev, id: &str) {
        let f = d.folder.path().to_str().unwrap();
        d.d.handle("setFolder", &json!({ "id": id, "folder": f }))
            .unwrap();
    }

    #[test]
    fn options_send_only_and_shared_skip() {
        let s = Arc::new(MemStorage::new(StorageKind::Nextcloud));
        let a = device(&s, "Phone");
        let b = device(&s, "Deck");
        write(a.folder.path(), "DCIM/1.jpg", b"one");
        let id = add(&a, "Camera", "camera", None);
        a.d.handle("syncNow", &json!({})).unwrap();
        let st = a
            .d
            .handle(
                "setSyncOptions",
                &json!({ "id": id, "mode": "send", "keepDeleted": true, "skip": [" *.raw ", "", "cache/"] }),
            )
            .unwrap();
        let info = &st["syncs"][0];
        assert_eq!(
            (
                info["mode"].clone(),
                info["keepDeleted"].clone(),
                info["skip"].clone()
            ),
            (json!("send"), json!(true), json!(["*.raw", "cache/"]))
        );
        assert_eq!(
            (info["encrypted"].clone(), info["locked"].clone()),
            (json!(false), json!(false))
        );
        // skip is shared, mode is not
        b.d.handle("syncNow", &json!({})).unwrap();
        set_up(&b, &id);
        let i = sync_info(&b, &id);
        assert_eq!(
            (i["skip"].clone(), i["mode"].clone()),
            (json!(["*.raw", "cache/"]), json!("both"))
        );
        write(b.folder.path(), "from-deck.jpg", b"d");
        write(b.folder.path(), "x.raw", b"skipped");
        b.d.handle("syncNow", &json!({})).unwrap();
        a.d.handle("syncNow", &json!({})).unwrap();
        assert!(
            !a.folder.path().join("from-deck.jpg").exists(),
            "send only: nothing comes down"
        );
        std::fs::remove_file(a.folder.path().join("DCIM/1.jpg")).unwrap();
        a.d.handle("syncNow", &json!({})).unwrap();
        b.d.handle("syncNow", &json!({})).unwrap();
        assert!(
            b.folder.path().join("DCIM/1.jpg").exists(),
            "kept on the storage"
        );
        let files = b.d.handle("listFiles", &json!({ "id": id })).unwrap();
        let paths: Vec<&str> = files["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap())
            .collect();
        assert_eq!(paths, vec!["DCIM/1.jpg", "from-deck.jpg"]);
    }

    #[test]
    fn encrypted_syncs_lock_unlock_and_switch() {
        let s = Arc::new(MemStorage::new(StorageKind::Nextcloud));
        let a = device(&s, "Desk");
        let b = device(&s, "Deck");
        write(a.folder.path(), "notes/secret.md", b"top secret");
        let folder = a.folder.path().to_str().unwrap();
        let e =
            a.d.handle(
                "addSync",
                &json!({ "name": "Notes", "preset": "", "folder": folder, "passphrase": "short" }),
            )
            .unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (Code::Locked, "Use at least 8 characters.")
        );
        let id = add(&a, "Notes", "", Some("correct horse"));
        a.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(sync_info(&a, &id)["encrypted"], true);
        assert_eq!(sync_info(&a, &id)["locked"], false);
        assert_eq!(sync_info(&a, &id)["state"], "ok");
        assert!(s.paths().iter().all(|p| !p.contains("secret")));
        let key = std::fs::metadata(a.d.dirs.data.join("keys").join(&id)).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(key.permissions().mode() & 0o777, 0o600);

        // b: locked until the passphrase is given
        b.d.handle("syncNow", &json!({})).unwrap();
        set_up(&b, &id);
        b.d.handle("syncNow", &json!({})).unwrap();
        let i = sync_info(&b, &id);
        assert_eq!(
            (
                i["locked"].clone(),
                i["state"].clone(),
                i["waiting"].clone()
            ),
            (
                json!(true),
                json!("waiting"),
                json!("Waiting for the passphrase.")
            )
        );
        assert!(!b.folder.path().join("notes/secret.md").exists());
        let e = b.d.handle("activity", &json!({ "id": id })).unwrap_err();
        assert_eq!(e.code, Code::Locked);
        let e =
            b.d.handle("unlock", &json!({ "id": id, "passphrase": "wrong one" }))
                .unwrap_err();
        assert_eq!(
            (e.code, e.message.as_str()),
            (Code::Locked, "Wrong passphrase.")
        );
        b.d.handle(
            "unlock",
            &json!({ "id": id, "passphrase": "correct horse" }),
        )
        .unwrap();
        b.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(
            std::fs::read(b.folder.path().join("notes/secret.md")).unwrap(),
            b"top secret"
        );

        // a new passphrase re-wraps the key only: b keeps syncing
        let e =
            a.d.handle(
                "changePassphrase",
                &json!({ "id": id, "old": "nope nope", "passphrase": "battery staple" }),
            )
            .unwrap_err();
        assert_eq!(e.code, Code::Locked);
        a.d.handle(
            "changePassphrase",
            &json!({ "id": id, "old": "correct horse", "passphrase": "battery staple" }),
        )
        .unwrap();
        write(a.folder.path(), "notes/two.md", b"2");
        a.d.handle("syncNow", &json!({})).unwrap();
        b.d.handle("syncNow", &json!({})).unwrap();
        assert!(b.folder.path().join("notes/two.md").exists());

        // browsing and saving, decrypted on the way
        let saved =
            b.d.handle("saveFile", &json!({ "id": id, "path": "notes/secret.md" }))
                .unwrap();
        let saved = std::path::PathBuf::from(saved["saved"].as_str().unwrap());
        assert_eq!(
            saved,
            b.d.dirs.downloads.join("Carry/Notes/notes/secret.md")
        );
        assert_eq!(std::fs::read(&saved).unwrap(), b"top secret");
        let act = b.d.handle("activity", &json!({ "id": id })).unwrap();
        let items = act["items"].as_array().unwrap();
        assert_eq!(items[0]["device"], "Deck");
        assert_eq!(items[0]["down"], 1);
        assert!(items.iter().any(|x| x["device"] == "Desk" && x["up"] == 1));

        // off: a new plain sync replaces it everywhere; b follows without a passphrase
        let st =
            a.d.handle("setEncryption", &json!({ "id": id, "passphrase": null }))
                .unwrap();
        let plain = st["syncs"][0]["id"].as_str().unwrap().to_string();
        assert_ne!(plain, id);
        assert_eq!(st["syncs"].as_array().unwrap().len(), 1);
        assert_eq!(st["syncs"][0]["encrypted"], false);
        assert_eq!(
            s.read(&format!("syncs/{plain}/files/notes/secret.md"))
                .unwrap(),
            b"top secret"
        );
        assert!(
            s.paths()
                .iter()
                .all(|p| !p.starts_with(&format!("syncs/{id}")))
        );
        let st = b.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(st["syncs"][0]["id"], plain.as_str());
        assert_eq!(st["syncs"][0]["folder"], b.folder.path().to_str().unwrap());
        assert_eq!(st["syncs"][0]["state"], "ok", "{st}");
        assert!(!b.d.dirs.data.join("keys").join(&id).exists());

        // on again, from b this time: a follows and is locked
        b.d.handle("setSyncOptions", &json!({ "id": plain, "mode": "send" }))
            .unwrap();
        let e =
            b.d.handle(
                "setEncryption",
                &json!({ "id": plain, "passphrase": "new secret!" }),
            )
            .unwrap_err();
        assert_eq!(e.message, "Sync both ways on this device first.");
        b.d.handle("setSyncOptions", &json!({ "id": plain, "mode": "both" }))
            .unwrap();
        let st =
            b.d.handle(
                "setEncryption",
                &json!({ "id": plain, "passphrase": "new secret!" }),
            )
            .unwrap();
        let enc = st["syncs"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(st["syncs"][0]["encrypted"], true);
        let st = a.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(st["syncs"][0]["id"], enc.as_str());
        assert_eq!(st["syncs"][0]["locked"], true);
        a.d.handle("unlock", &json!({ "id": enc, "passphrase": "new secret!" }))
            .unwrap();
        let st = a.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(st["syncs"][0]["state"], "ok");
        assert_eq!(st["syncs"][0]["locked"], false);
    }

    #[test]
    fn device_settings_hold_automatic_runs_only() {
        let s = Arc::new(MemStorage::new(StorageKind::Nextcloud));
        let mut a = device(&s, "Desk");
        let charging = Arc::new(AtomicBool::new(false));
        let playing = Arc::new(AtomicBool::new(false));
        let (c, p) = (charging.clone(), playing.clone());
        a.d.probes = Probes {
            charging: Box::new(move || c.load(Ordering::SeqCst)),
            running: Box::new(move |names| {
                assert!(names.iter().any(|n| n == "PPSSPPSDL"));
                p.load(Ordering::SeqCst)
            }),
        };
        let b = device(&s, "Deck");
        write(a.folder.path(), "a.sav", b"1");
        let id = add(&a, "PSP", "ppsspp", None);
        let st = a
            .d
            .handle("setSettings", &json!({ "chargingOnly": true, "pauseWhilePlaying": true, "notifyNew": true, "speedLimit": 1024 }))
            .unwrap();
        // The limit itself is one global for the process (other tests run beside this one)
        assert_eq!(st["settings"]["speedLimit"], 1024);
        a.d.handle("setSettings", &json!({ "speedLimit": 0 }))
            .unwrap();
        assert_eq!(a.d.background(None).unwrap(), Some(CHARGER_EVERY));
        let i = sync_info(&a, &id);
        assert_eq!(
            (i["state"].clone(), i["waiting"].clone()),
            (json!("waiting"), json!("Waiting for the charger."))
        );
        assert!(s.paths().iter().all(|p| !p.contains("a.sav")));
        assert_eq!(a.d.released(), (vec![], Some(CHARGER_EVERY)));
        charging.store(true, Ordering::SeqCst);
        playing.store(true, Ordering::SeqCst);
        assert_eq!(a.d.released(), (vec![], Some(APPS_EVERY)));
        assert_eq!(
            sync_info(&a, &id)["waiting"],
            "Waiting for PPSSPP to close."
        );
        // Sync now doesn't wait
        a.d.handle("syncNow", &json!({})).unwrap();
        assert!(s.paths().iter().any(|p| p.ends_with("a.sav")));
        assert_eq!(sync_info(&a, &id)["waiting"], "");
        playing.store(false, Ordering::SeqCst);
        write(a.folder.path(), "b.sav", b"2");
        assert_eq!(a.d.background(None).unwrap(), None);

        // new files from one device: a quiet note naming it; none for Sync now
        b.d.handle("syncNow", &json!({})).unwrap();
        set_up(&b, &id);
        b.d.handle("syncNow", &json!({})).unwrap();
        write(b.folder.path(), "c.sav", b"3");
        write(b.folder.path(), "d.sav", b"4");
        b.d.handle("syncNow", &json!({})).unwrap();
        assert_eq!(a.d.background(None).unwrap(), None);
        assert!(
            notes(&a.events).contains(&"New(\"PSP: 2 new files from Deck.\")".to_string()),
            "{:?}",
            notes(&a.events)
        );
        assert!(notes(&b.events).iter().all(|n| !n.starts_with("New")));
        a.d.handle(
            "setSettings",
            &json!({ "chargingOnly": false, "pauseWhilePlaying": false }),
        )
        .unwrap();
    }

    #[test]
    fn versions_list_and_save() {
        let s = Arc::new(MemStorage::new(StorageKind::Nextcloud));
        let a = device(&s, "Desk");
        write(a.folder.path(), "z.srm", b"first");
        write(a.folder.path(), "a/b.srm", b"bb");
        let id = add(&a, "Saves/old", "", None);
        a.d.handle("syncNow", &json!({})).unwrap();
        write(a.folder.path(), "z.srm", b"second!");
        std::fs::File::options()
            .write(true)
            .open(a.folder.path().join("z.srm"))
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(10))
            .unwrap();
        a.d.handle("syncNow", &json!({})).unwrap();
        let v = a.d.handle("versions", &json!({ "id": id })).unwrap();
        let vid = v["versions"][0]["id"].as_str().unwrap().to_string();
        let at = v["versions"][0]["at"].clone();
        let list =
            a.d.handle("listFiles", &json!({ "id": id, "version": vid }))
                .unwrap();
        assert_eq!(
            list["items"],
            json!([{ "path": "z.srm", "size": 5, "modified": at }])
        );
        let now = a.d.handle("listFiles", &json!({ "id": id })).unwrap();
        assert_eq!(now["items"][0]["path"], "a/b.srm");
        assert_eq!(now["items"][1]["size"], 7);
        let saved =
            a.d.handle(
                "saveFile",
                &json!({ "id": id, "path": "z.srm", "version": vid }),
            )
            .unwrap();
        let p = std::path::PathBuf::from(saved["saved"].as_str().unwrap());
        assert_eq!(p, a.d.dirs.downloads.join("Carry/Saves-old/z.srm"));
        assert_eq!(std::fs::read(&p).unwrap(), b"first");
        // saved again: replaced
        a.d.handle("saveFile", &json!({ "id": id, "path": "z.srm" }))
            .unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"second!");
        let e =
            a.d.handle("saveFile", &json!({ "id": id, "path": "../x" }))
                .unwrap_err();
        assert_eq!(e.message, "This file is gone.");
    }

    #[test]
    fn device_entry_is_written_hourly() {
        let mut l = Library::default();
        assert!(update_device(&mut l, "d1", "Deck", &["s1".into()], 1000));
        assert!(!update_device(&mut l, "d1", "Deck", &["s1".into()], 2000));
        assert!(update_device(
            &mut l,
            "d1",
            "Deck",
            &["s1".into(), "s2".into()],
            3000
        ));
        assert!(update_device(
            &mut l,
            "d1",
            "Desk",
            &["s1".into(), "s2".into()],
            4000
        ));
        assert!(update_device(
            &mut l,
            "d1",
            "Desk",
            &["s1".into(), "s2".into()],
            4000 + SEEN_EVERY_MS
        ));
        assert_eq!(l.devices[0].syncs().unwrap(), vec!["s1", "s2"]);
    }
}
