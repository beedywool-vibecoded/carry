//! One run of one sync (docs/sync.md): read state.json, plan, do the file work, write state.json
//! only if nobody wrote it meanwhile (else start again, at most 3 times), then the new base.

use crate::crypto::FolderKey;
use crate::error::{Code, Error, Result};
use crate::glob::Skip;
use crate::hash::HashWriter;
use crate::ids::{random_id, version_id};
use crate::layout::{Got, Layout};
use crate::merge::{Action, Mode, direct, plan};
use crate::model::{
    ACTIVITY_MAX, ACTIVITY_PATHS, Activity, FileEntry, Files, Reason, State, VersionEntry,
    safe_path, version_dir,
};
use crate::scan::{scan, stat, system_time};
use crate::storage::Storage;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

pub const ATTEMPTS: usize = 3;
/// Below this many transfers a run is quick: no progress events (docs/sync.md).
pub const PROGRESS_FROM: usize = 10;
/// Tombstones older than this whose content is in no kept version are dropped.
pub const TOMBSTONE_MS: i64 = 90 * 86_400_000;

/// `Progress` of web/src/lib/bridge.ts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Progress {
    pub label: String,
    pub done: u64,
    pub total: u64,
    /// The sync whose run this is (a sync's run only; the daemon sets it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

pub type ProgressFn<'a> = &'a (dyn Fn(Option<Progress>) + Sync);

pub struct Ctx<'a> {
    pub storage: &'a dyn Storage,
    pub sync: &'a str,
    pub folder: &'a Path,
    pub device: &'a str,
    /// The global patterns, the preset's and the person's (docs/options.md §3).
    pub skip: &'a Skip,
    pub keep_versions: u32,
    pub now: &'a (dyn Fn() -> i64 + Sync),
    /// What a long run says it does ("Syncing RetroArch saves").
    pub label: &'a str,
    pub progress: ProgressFn<'a>,
    /// This device's direction (docs/options.md §2).
    pub mode: Mode,
    pub keep_deleted: bool,
    /// Set for an encrypted sync (docs/options.md §7).
    pub key: Option<&'a FolderKey>,
    /// The last run may have been cut off between its uploads and its state.json write: before
    /// replacing a file, check whether the storage already holds this very content.
    pub recheck: bool,
    /// Checked before each file: true stops the run there (`Cancelled`, "Paused."). The next run
    /// goes on with `recheck`, so what was sent isn't sent again.
    pub stop: &'a (dyn Fn() -> bool + Sync),
}

impl<'a> Ctx<'a> {
    /// A plain two-way run (the 0.1 behaviour); set the other fields after.
    pub fn new(
        storage: &'a dyn Storage,
        sync: &'a str,
        folder: &'a Path,
        device: &'a str,
        skip: &'a Skip,
    ) -> Self {
        Ctx {
            storage,
            sync,
            folder,
            device,
            skip,
            keep_versions: 10,
            now: &crate::now_ms,
            label: "Syncing",
            progress: &|_| {},
            mode: Mode::Both,
            keep_deleted: true,
            key: None,
            recheck: false,
            stop: &|| false,
        }
    }

    fn layout(&self) -> Layout<'a> {
        Layout {
            sync: self.sync,
            key: self.key,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Outcome {
    /// The base to keep for the next run.
    pub base: Files,
    /// state.json as it is on the storage now.
    pub state: State,
    /// Some files were left for the next run (still being written).
    pub waiting: bool,
    /// Files written into the folder or removed from it.
    pub local_changes: usize,
    /// Files sent to the storage or removed from it.
    pub remote_changes: usize,
    /// This device's copies kept as a `conflict` version (another device's copy won).
    pub conflicts: usize,
    /// Files written into the folder from the storage, and the devices that had sent them.
    pub downloaded: usize,
    pub downloaded_from: BTreeSet<String>,
    /// state.json's version as this run left it (`Storage::version`), when known.
    pub seen: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Change {
    Up,
    Down,
    Removed,
}

/// What an earlier attempt of the same run already did, so a retry after a conflicting state.json
/// write doesn't move or send the same file twice, and the activity entry counts it once.
#[derive(Default)]
struct Memo {
    done: HashMap<String, (Action, Option<String>, Option<String>)>,
    /// keepLocal copies already sent: path → (remote hash then, size)
    conflicts: BTreeMap<String, (String, u64)>,
    version: Option<String>,
    /// older copies set aside by `settle`, each in a version of its own
    extra: Vec<VersionEntry>,
    mismatch: bool,
    /// what happened to each path so far (the activity entry)
    changes: BTreeMap<String, Change>,
    /// downloaded path → the device that had sent it
    from: BTreeMap<String, String>,
    attempts: usize,
}

pub fn run(ctx: &Ctx, base: &Files) -> Result<Outcome> {
    let mut memo = Memo::default();
    let result = (|| {
        for _ in 0..ATTEMPTS {
            if let Some(out) = attempt(ctx, base, &mut memo)? {
                return Ok(out);
            }
            memo.attempts += 1;
        }
        Err(if memo.mismatch {
            Error::io(format!(
                "A file on {} doesn't match its record. Sync again in a moment.",
                ctx.storage.kind().label()
            ))
        } else {
            Error::busy("Another device kept changing this sync. Sync again in a moment.")
        })
    })();
    (ctx.progress)(None);
    result
}

fn live(e: Option<&FileEntry>) -> Option<&FileEntry> {
    e.filter(|e| !e.deleted)
}

enum Fetch {
    Done,
    /// The game wrote the file since the scan: left for the next run.
    LocalChanged,
    /// The storage's file isn't the one state.json describes: another device is mid-run.
    Mismatch,
}

/// The entries the skip patterns leave in: a path a new pattern skips is left alone on the
/// storage (not deleted, no longer synced).
fn unskipped(files: &Files, skip: &Skip) -> Files {
    files
        .iter()
        .filter(|(p, _)| !skip.matches(p))
        .map(|(p, e)| (p.clone(), e.clone()))
        .collect()
}

/// The hash and size of a file on the storage, `None` when it's missing or can't be opened.
fn content(ctx: &Ctx, layout: &Layout, path: &str) -> Result<Option<(String, u64)>> {
    let mut w = HashWriter::new(std::io::sink());
    Ok(match layout.download(ctx.storage, path, &mut w)? {
        Got::Done => {
            let (_, hash, size) = w.finish();
            Some((hash, size))
        }
        _ => None,
    })
}

/// Another device finished its run in the middle of this one's file work, on the same path: the
/// file this run moved into its version may be that device's new one, not the one state.json
/// described then. It goes back to files/ (over this device's copy, still in the folder), and the
/// merge starts from a storage that matches state.json again. An older copy found there instead
/// gets a version of its own, so the next attempt can't overwrite it.
fn settle(ctx: &Ctx, layout: &Layout, state: &State, vid: &str, memo: &mut Memo) -> Result<()> {
    let moved: Vec<String> = memo
        .done
        .iter()
        .filter(|(p, (action, before, _))| {
            matches!(action, Action::Upload | Action::DeleteRemote)
                && before.is_some()
                && live(state.files.get(*p)).map(|e| &e.hash) != before.as_ref()
        })
        .map(|(p, _)| p.clone())
        .collect();
    for p in moved {
        let kept = layout.version(vid, &p);
        if let Some((hash, size)) = content(ctx, layout, &kept)? {
            let r = live(state.files.get(&p)).map(|e| e.hash.as_str());
            if r == Some(hash.as_str()) {
                let file = layout.file(&p);
                if content(ctx, layout, &file)?.is_some_and(|c| c.0 == hash) {
                    ctx.storage.delete(&kept)?;
                } else {
                    ctx.storage.rename(&kept, &file)?;
                }
            } else {
                let now = (ctx.now)();
                let id = version_id(now, ctx.device, |id| {
                    id == vid
                        || state.versions.iter().any(|v| v.id == id)
                        || memo.extra.iter().any(|v| v.id == id)
                });
                if ctx.storage.rename(&kept, &layout.version(&id, &p))? {
                    memo.extra.push(VersionEntry {
                        id,
                        at: now,
                        by: ctx.device.to_string(),
                        reason: Reason::Replaced,
                        files: vec![p.clone()],
                        size: Some(size),
                        extra: Default::default(),
                    });
                }
            }
        }
        memo.done.remove(&p);
    }
    Ok(())
}

fn attempt(ctx: &Ctx, base: &Files, memo: &mut Memo) -> Result<Option<Outcome>> {
    let layout = ctx.layout();
    let st_path = layout.state();
    let base_view = unskipped(base, ctx.skip);
    let local = scan(ctx.folder, ctx.skip, &base_view)?;
    let (state, tag) = match layout.read_state(ctx.storage)? {
        Some((s, t)) => (s, Some(t)),
        None => (State::default(), None),
    };
    let now = (ctx.now)();
    let planned = plan(&base_view, &local, &unskipped(&state.files, ctx.skip), now);
    let steps = direct(planned.clone(), ctx.mode, ctx.keep_deleted);
    let vid = memo
        .version
        .get_or_insert_with(|| {
            version_id(now, ctx.device, |id| {
                state.versions.iter().any(|v| v.id == id)
            })
        })
        .clone();
    let recheck = ctx.recheck || memo.attempts > 0;
    settle(ctx, &layout, &state, &vid, memo)?;

    let mut st = state.clone();
    let mut versioned: Vec<(String, Reason, u64)> = Vec::new();
    // dropped by send only: their base stays as it was (docs/options.md §2)
    let mut keep_base: BTreeSet<String> = planned
        .iter()
        .filter(|p| !steps.iter().any(|s| s.path == p.path))
        .map(|p| p.path.clone())
        .collect();
    let mut waiting = false;
    let mut write_state = !memo.extra.is_empty();
    let (mut local_changes, mut remote_changes, mut conflicts) = (0, 0, 0);
    let total = steps
        .iter()
        .filter(|s| {
            matches!(
                s.action,
                Action::Upload | Action::Download | Action::KeepLocal
            )
        })
        .count();
    let mut done = 0;

    if total >= PROGRESS_FROM {
        (ctx.progress)(Some(Progress {
            label: ctx.label.to_string(),
            done: 0,
            total: total as u64,
            id: None,
        }));
    }
    for step in &steps {
        if matches!(
            step.action,
            Action::Upload | Action::Download | Action::KeepLocal
        ) && (ctx.stop)()
        {
            return Err(Error::cancelled("Paused."));
        }
        let p = &step.path;
        if !safe_path(p) {
            // a path that would leave the folder is never written, whoever wrote it
            keep_base.insert(p.clone());
            continue;
        }
        let l = live(local.get(p));
        let r = live(state.files.get(p));
        let key = (
            step.action,
            r.map(|e| e.hash.clone()),
            l.map(|e| e.hash.clone()),
        );
        let repeat = memo.done.get(p) == Some(&key);
        let src = ctx.folder.join(p);
        match step.action {
            Action::Wait => {
                waiting = true;
                keep_base.insert(p.clone());
            }
            Action::Adopt => {
                // a conflict copy sent by an earlier attempt still belongs in this run's version
                if let (Some((then, size)), Some(r)) = (memo.conflicts.get(p), r)
                    && *then == r.hash
                {
                    versioned.push((p.clone(), Reason::Conflict, *size));
                    write_state = true;
                }
            }
            Action::Upload => {
                let l = l.expect("upload has a local file");
                let dst = layout.file(p);
                // an earlier run cut off after this very upload: nothing to send or keep again
                let there = !repeat && recheck && layout.holds(ctx.storage, &dst, &l.hash)?;
                if let Some(r) = r
                    && !there
                {
                    // the storage may have lost the file: then there's nothing to keep
                    let kept = repeat || ctx.storage.rename(&dst, &layout.version(&vid, p))?;
                    if kept {
                        versioned.push((p.clone(), Reason::Replaced, r.size));
                    }
                }
                if !repeat && !there {
                    layout.upload(ctx.storage, &dst, &src, &l.hash)?;
                }
                memo.done.insert(p.clone(), key);
                memo.changes.insert(p.clone(), Change::Up);
                let mut e = l.clone();
                e.by = ctx.device.to_string();
                st.files.insert(p.clone(), e);
                write_state = true;
                remote_changes += 1;
            }
            Action::DeleteRemote => {
                let r = r.expect("deleteRemote has a remote file");
                let kept = repeat
                    || ctx
                        .storage
                        .rename(&layout.file(p), &layout.version(&vid, p))?;
                memo.done.insert(p.clone(), key);
                memo.changes.insert(p.clone(), Change::Removed);
                if kept {
                    versioned.push((p.clone(), Reason::Removed, r.size));
                }
                let mut e = FileEntry::new(r.hash.clone(), r.size, now);
                e.by = ctx.device.to_string();
                e.deleted = true;
                st.files.insert(p.clone(), e);
                write_state = true;
                remote_changes += 1;
            }
            Action::Download | Action::KeepLocal => {
                let r = r.expect("download has a remote file");
                if step.action == Action::KeepLocal {
                    let l = l.expect("keepLocal has a local file");
                    if !repeat {
                        layout.upload(ctx.storage, &layout.version(&vid, p), &src, &l.hash)?;
                    }
                    memo.done.insert(p.clone(), key);
                    memo.conflicts.insert(p.clone(), (r.hash.clone(), l.size));
                    versioned.push((p.clone(), Reason::Conflict, l.size));
                    write_state = true;
                    conflicts += 1;
                }
                match fetch(ctx, &layout, p, r, l)? {
                    Fetch::Done => {
                        local_changes += 1;
                        memo.changes.insert(p.clone(), Change::Down);
                        memo.from.insert(p.clone(), r.by.clone());
                    }
                    Fetch::LocalChanged => {
                        waiting = true;
                        keep_base.insert(p.clone());
                    }
                    Fetch::Mismatch => {
                        memo.mismatch = true;
                        return Ok(None);
                    }
                }
            }
            Action::DeleteLocal => {
                if stat(&src) == l.map(|l| (l.size, l.modified)) {
                    match fs::remove_file(&src) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => return Err(Error::local(&src, &e)),
                    }
                    remove_empty_parents(ctx.folder, &src);
                    memo.changes.insert(p.clone(), Change::Removed);
                    local_changes += 1;
                } else {
                    waiting = true;
                    keep_base.insert(p.clone());
                }
            }
        }
        if matches!(
            step.action,
            Action::Upload | Action::Download | Action::KeepLocal
        ) {
            done += 1;
            if total >= PROGRESS_FROM {
                (ctx.progress)(Some(Progress {
                    label: ctx.label.to_string(),
                    done,
                    total: total as u64,
                    id: None,
                }));
            }
        }
    }

    // a run that only brought files in still says so in the activity (docs/options.md §5)
    let only_activity = !write_state && !memo.changes.is_empty();
    let mut written = false;
    if write_state || only_activity {
        let mut dropped = Vec::new();
        st.versions.extend(memo.extra.iter().cloned());
        if !versioned.is_empty() {
            let all = |r: Reason| versioned.iter().all(|v| v.1 == r);
            let reason = if all(Reason::Conflict) {
                Reason::Conflict
            } else if all(Reason::Removed) {
                Reason::Removed
            } else {
                Reason::Replaced
            };
            st.versions.push(VersionEntry {
                id: vid.clone(),
                at: now,
                by: ctx.device.to_string(),
                reason,
                files: versioned.iter().map(|v| v.0.clone()).collect(),
                size: Some(versioned.iter().map(|v| v.2).sum()),
                extra: Default::default(),
            });
        }
        if !versioned.is_empty() || !memo.extra.is_empty() {
            dropped = prune(&mut st, ctx.keep_versions, None);
            expire_tombstones(&mut st, now);
        }
        if !memo.changes.is_empty() {
            st.activity
                .insert(0, activity(memo, ctx.device, now, conflicts));
            st.activity.truncate(ACTIVITY_MAX);
        }
        st.rev = state.rev + 1;
        if layout.write_state(ctx.storage, &st, tag.as_deref())? {
            written = true;
            delete_versions(ctx.storage, ctx.sync, &dropped);
        } else if write_state {
            return Ok(None);
        } else {
            // only the activity entry was to be written: the files are in place, another
            // device wrote meanwhile; the next run catches up with it
            st = state.clone();
        }
    }

    let downloaded_from: BTreeSet<String> = memo.from.values().cloned().collect();
    Ok(Some(Outcome {
        base: new_base(&st, &local, base, &keep_base, ctx.skip),
        state: st,
        waiting,
        local_changes,
        remote_changes,
        conflicts,
        downloaded: memo.from.len(),
        downloaded_from,
        seen: if written {
            // one cheap request, so the next light check doesn't take this run's own write for
            // another device's
            ctx.storage.version(&st_path).ok().flatten()
        } else if only_activity {
            None
        } else {
            tag.as_deref()
                .map(|t| crate::storage::tag_version(t).to_string())
        },
    }))
}

fn activity(memo: &Memo, device: &str, now: i64, conflicts: usize) -> Activity {
    let count = |c: Change| memo.changes.values().filter(|&&x| x == c).count() as u32;
    Activity {
        at: now,
        device: device.to_string(),
        up: count(Change::Up),
        down: count(Change::Down),
        removed: count(Change::Removed),
        conflicts: conflicts.max(memo.conflicts.len()) as u32,
        // a BTreeMap's keys: already sorted
        paths: memo.changes.keys().take(ACTIVITY_PATHS).cloned().collect(),
        extra: Default::default(),
    }
}

/// Writes the storage's file to a temporary name beside the target, checks its hash, then renames
/// it over the target: a game never reads half a file.
fn fetch(
    ctx: &Ctx,
    layout: &Layout,
    p: &str,
    r: &FileEntry,
    l: Option<&FileEntry>,
) -> Result<Fetch> {
    let target = ctx.folder.join(p);
    let before = l.map(|l| (l.size, l.modified));
    if stat(&target) != before {
        return Ok(Fetch::LocalChanged);
    }
    let dir = target.parent().unwrap_or(ctx.folder);
    fs::create_dir_all(dir).map_err(|e| Error::local(dir, &e))?;
    let tmp = dir.join(format!(".carry-{}.tmp", random_id(8)));
    let result = (|| {
        let file = fs::File::create(&tmp).map_err(|e| Error::local(&tmp, &e))?;
        let mut w = HashWriter::new(BufWriter::new(file));
        if layout.download(ctx.storage, &layout.file(p), &mut w)? != Got::Done {
            return Ok(Fetch::Mismatch);
        }
        w.flush().map_err(|e| Error::local(&tmp, &e))?;
        let (bw, hash, _) = w.finish();
        let file = bw.into_inner().map_err(|e| Error::local(&tmp, e.error()))?;
        if hash != r.hash {
            return Ok(Fetch::Mismatch);
        }
        file.set_modified(system_time(r.modified))
            .and_then(|_| file.sync_all())
            .map_err(|e| Error::local(&tmp, &e))?;
        drop(file);
        if stat(&target) != before {
            return Ok(Fetch::LocalChanged);
        }
        fs::rename(&tmp, &target).map_err(|e| Error::local(&target, &e))?;
        Ok(Fetch::Done)
    })();
    if !matches!(result, Ok(Fetch::Done)) {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn remove_empty_parents(root: &Path, file: &Path) {
    let mut dir = file.parent();
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || fs::remove_dir(d).is_err() {
            break;
        }
        dir = d.parent();
    }
}

/// The base after a run: the storage's live entries, with this device's own size and time when the
/// content is the same (so the next scan trusts the hash), except the paths left for later.
fn new_base(st: &State, local: &Files, old: &Files, keep: &BTreeSet<String>, skip: &Skip) -> Files {
    let mut base = Files::new();
    for (p, e) in &st.files {
        if e.deleted || keep.contains(p) || skip.matches(p) {
            continue;
        }
        let mut b = FileEntry::new(e.hash.clone(), e.size, e.modified);
        if let Some(l) = local.get(p).filter(|l| l.hash == e.hash) {
            b.size = l.size;
            b.modified = l.modified;
        }
        base.insert(p.clone(), b);
    }
    for p in keep {
        if let Some(b) = old.get(p) {
            base.insert(p.clone(), b.clone());
        }
    }
    base
}

/// Drops the oldest versions until at most `keep` remain (`0` keeps all); returns their ids.
/// `protect` is never dropped (the version being restored).
pub fn prune(st: &mut State, keep: u32, protect: Option<&str>) -> Vec<String> {
    let mut dropped = Vec::new();
    if keep == 0 {
        return dropped;
    }
    while st.versions.len() > keep as usize {
        match st
            .versions
            .iter()
            .position(|v| Some(v.id.as_str()) != protect)
        {
            Some(i) => dropped.push(st.versions.remove(i).id),
            None => break,
        }
    }
    dropped
}

pub fn expire_tombstones(st: &mut State, now: i64) {
    let kept: BTreeSet<String> = st
        .versions
        .iter()
        .flat_map(|v| v.files.iter().cloned())
        .collect();
    st.files
        .retain(|p, e| !(e.deleted && now - e.modified > TOMBSTONE_MS && !kept.contains(p)));
}

/// Deletes dropped versions' folders. state.json no longer lists them, so a failure only leaves
/// unused bytes behind: logged, not an error.
pub fn delete_versions(s: &dyn Storage, sync: &str, ids: &[String]) {
    for id in ids {
        if let Err(e) = s.delete(&version_dir(sync, id)) {
            eprintln!("carry: can't delete version {id}: {e}");
        }
    }
}

/// True when the error means the run can't go on for any sync (the storage is gone or refuses).
pub fn is_fatal(e: &Error) -> bool {
    matches!(e.code, Code::Auth | Code::Offline | Code::Space)
}
