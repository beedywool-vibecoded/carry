//! carryd's state and the bridge's methods (web/src/lib/bridge.ts, docs/bridge.md). One run at a
//! time (`run_lock`); each request runs on its own short thread, so `status` answers while a
//! `syncNow` is going on.

use crate::config::{Config, LocalSync, Settings, StorageConf, Store, When, default_device_name};
use crate::google;
use crate::paths::Dirs;
use crate::pcgames;
use carry_core::glob::Skip;
use carry_core::model::{
    DEVICE_SYNCS_KEY, DeviceEntry, Library, Reason, State, StorageKind, SyncEntry, state_path,
    version_dir,
};
use carry_core::presets::{self, Env};
use carry_core::run::{Ctx, Progress, is_fatal};
use carry_core::storage::{Storage, get_json};
use carry_core::{Code, Error, Result, ids, library, now_ms};
use carry_storage::{
    Drive, DriveAccount, Endpoints, Nextcloud, NextcloudAccount, drive, nextcloud,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// How often a device refreshes its `seen` in carry.json when nothing else changed.
const SEEN_EVERY_MS: i64 = 3_600_000;

/// What the scheduler thread is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    /// A file changed in a watched folder.
    Changed,
    /// Settings or folders changed: rebuild the watchers and timers.
    Reconfigure,
    /// Run this sync (or all) soon, in the background.
    Run(Option<String>),
}

/// Who gets events: the socket server implements it; tests collect them.
pub trait Events: Send + Sync {
    fn emit(&self, event: &str, data: Value);
    /// Whether any app is connected (to open a sign-in page).
    fn has_clients(&self) -> bool;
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
    events: Arc<dyn Events>,
    pub sched: Mutex<Option<Sender<Msg>>>,
    /// Tests use Google's flow against a local server.
    pub endpoints: Endpoints,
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
            events,
            sched: Mutex::new(None),
            endpoints: Endpoints::default(),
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
                let state = if local.folder.is_none() || !connected {
                    "off"
                } else if running.as_deref() == Some(e.id.as_str()) {
                    "syncing"
                } else if !local.error.is_empty() {
                    "error"
                } else if local.waiting {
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
            access: json!({ "files": true, "notifications": true, "battery": true }),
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
            ),
            "setFolder" => self.set_folder(arg(args, "id")?, arg(args, "folder")?),
            "renameSync" => self.rename_sync(arg(args, "id")?, arg(args, "name")?),
            "removeSync" => self.remove_sync(
                arg(args, "id")?,
                args["everywhere"].as_bool().unwrap_or(false),
            ),
            "syncNow" => {
                let only = args["id"].as_str();
                match self.run_all(only) {
                    Err(e) if is_fatal(&e) || e.code == Code::Busy => Err(e),
                    _ => Ok(self.status_value()),
                }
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

    fn add_sync(&self, name: &str, preset: &str, folder: &str) -> Result<Value> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::io("Give it a name."));
        }
        check_folder(folder)?;
        let storage = self.storage().ok_or_else(no_storage)?;
        let id = ids::random_id(8);
        let lib = library::update(storage.as_ref(), |l| {
            l.syncs.push(SyncEntry {
                id: id.clone(),
                name: name.to_string(),
                preset: preset.to_string(),
                created: now_ms(),
                extra: Default::default(),
            });
            true
        })?;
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
                *s = LocalSync {
                    folder: Some(folder.to_string()),
                    ..Default::default()
                };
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

    fn remove_sync(&self, id: &str, everywhere: bool) -> Result<Value> {
        let _g = self.run_lock.lock().unwrap();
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
        self.save();
        drop(_g);
        self.emit_status();
        self.tell(Msg::Reconfigure);
        Ok(self.status_value())
    }

    fn versions(&self, id: &str) -> Result<Value> {
        let storage = self.storage().ok_or_else(no_storage)?;
        let state = get_json::<State>(storage.as_ref(), &state_path(id))?
            .map(|x| x.0)
            .unwrap_or_default();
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

    /// A run of every sync set up here (or one). Waits for a run already going on.
    pub fn run_all(&self, only: Option<&str>) -> Result<()> {
        let _g = self.run_lock.lock().unwrap();
        let Some(storage) = self.storage() else {
            return Ok(());
        };
        self.busy.store(true, Ordering::SeqCst);
        self.emit_status();
        let result = self.run_locked(storage.as_ref(), only);
        self.busy.store(false, Ordering::SeqCst);
        self.save();
        self.emit_status();
        result
    }

    fn run_locked(&self, storage: &dyn Storage, only: Option<&str>) -> Result<()> {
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
        {
            let mut c = self.cfg.lock().unwrap();
            c.moved = moved;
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
            }
            c.library = Some(lib.clone());
        }
        if moved.is_some() {
            // docs/sync.md: a moved library stops syncing until the new storage is connected
            return Ok(());
        }
        for entry in &lib.syncs {
            if only.is_some_and(|o| o != entry.id) {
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
            if let Err(e) = self.run_one(storage, entry, &folder, lib.keep_versions)
                && is_fatal(&e)
            {
                return Err(e);
            }
        }
        Ok(())
    }

    fn mark_all(&self, e: &Error) {
        let mut c = self.cfg.lock().unwrap();
        for s in c.syncs.values_mut().filter(|s| s.folder.is_some()) {
            s.error = e.message.clone();
        }
    }

    fn run_one(
        &self,
        storage: &dyn Storage,
        entry: &SyncEntry,
        folder: &str,
        keep: u32,
    ) -> Result<()> {
        let skip = Skip::new(
            &presets::find(&entry.preset)
                .map(|p| p.skip)
                .unwrap_or_default(),
        );
        let base = self.store.base(&entry.id);
        let device = self.cfg.lock().unwrap().device_id.clone();
        *self.running.lock().unwrap() = Some(entry.id.clone());
        self.emit_status();
        let label = format!("Syncing {}", entry.name);
        let result = carry_core::run::run(
            &Ctx {
                storage,
                sync: &entry.id,
                folder: std::path::Path::new(folder),
                device: &device,
                skip: &skip,
                keep_versions: keep,
                now: &now_ms,
                label: &label,
                progress: &|p| self.emit_progress(p),
            },
            &base,
        );
        *self.running.lock().unwrap() = None;
        let mut c = self.cfg.lock().unwrap();
        let local = c.syncs.entry(entry.id.clone()).or_default();
        match result {
            Ok(out) => {
                if let Err(e) = self.store.save_base(&entry.id, &out.base) {
                    eprintln!("carryd: can't save the base of {}: {e}", entry.id);
                }
                let (files, size) = out.state.totals();
                local.last_sync = now_ms();
                local.error.clear();
                local.waiting = out.waiting;
                local.files = files;
                local.size = size;
                Ok(())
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
            json!({ "when": "change", "every": 60, "wifiOnly": true, "keepVersions": 10 })
        );
        assert_eq!(s["access"]["files"], true);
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
