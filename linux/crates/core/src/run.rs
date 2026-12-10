//! One run of one sync (docs/sync.md): read state.json, plan, do the file work, write state.json
//! only if nobody wrote it meanwhile (else start again, at most 3 times), then the new base.

use crate::error::{Code, Error, Result};
use crate::glob::Skip;
use crate::hash::HashWriter;
use crate::ids::{random_id, version_id};
use crate::merge::{Action, plan};
use crate::model::{
    FileEntry, Files, Reason, State, VersionEntry, file_path, safe_path, state_path, version_dir,
    version_path,
};
use crate::scan::{scan, stat, system_time};
use crate::storage::{Storage, get_json, to_json};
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
}

pub type ProgressFn<'a> = &'a (dyn Fn(Option<Progress>) + Sync);

pub struct Ctx<'a> {
    pub storage: &'a dyn Storage,
    pub sync: &'a str,
    pub folder: &'a Path,
    pub device: &'a str,
    pub skip: &'a Skip,
    pub keep_versions: u32,
    pub now: &'a (dyn Fn() -> i64 + Sync),
    /// What a long run says it does ("Syncing RetroArch saves").
    pub label: &'a str,
    pub progress: ProgressFn<'a>,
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
}

/// What an earlier attempt of the same run already did on the storage, so a retry after a
/// conflicting state.json write doesn't move or send the same file twice.
#[derive(Default)]
struct Memo {
    done: HashMap<String, (Action, Option<String>, Option<String>)>,
    /// keepLocal copies already sent: path → (remote hash then, size)
    conflicts: BTreeMap<String, (String, u64)>,
    version: Option<String>,
    mismatch: bool,
}

pub fn run(ctx: &Ctx, base: &Files) -> Result<Outcome> {
    let mut memo = Memo::default();
    let result = (|| {
        for _ in 0..ATTEMPTS {
            if let Some(out) = attempt(ctx, base, &mut memo)? {
                return Ok(out);
            }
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

fn attempt(ctx: &Ctx, base: &Files, memo: &mut Memo) -> Result<Option<Outcome>> {
    let st_path = state_path(ctx.sync);
    let local = scan(ctx.folder, ctx.skip, base)?;
    let (state, tag) = match get_json::<State>(ctx.storage, &st_path)? {
        Some((s, t)) => (s, Some(t)),
        None => (State::default(), None),
    };
    let now = (ctx.now)();
    let steps = plan(base, &local, &state.files, now);
    let vid = memo
        .version
        .get_or_insert_with(|| {
            version_id(now, ctx.device, |id| {
                state.versions.iter().any(|v| v.id == id)
            })
        })
        .clone();

    let mut st = state.clone();
    let mut versioned: Vec<(String, Reason, u64)> = Vec::new();
    let mut keep_base: BTreeSet<String> = BTreeSet::new();
    let mut waiting = false;
    let mut write_state = false;
    let (mut local_changes, mut remote_changes) = (0, 0);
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

    for step in &steps {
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
                if let Some(r) = r {
                    // the storage may have lost the file: then there's nothing to keep
                    let kept = repeat
                        || ctx
                            .storage
                            .rename(&file_path(ctx.sync, p), &version_path(ctx.sync, &vid, p))?;
                    if kept {
                        versioned.push((p.clone(), Reason::Replaced, r.size));
                    }
                }
                if !repeat {
                    ctx.storage.upload(&file_path(ctx.sync, p), &src)?;
                }
                memo.done.insert(p.clone(), key);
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
                        .rename(&file_path(ctx.sync, p), &version_path(ctx.sync, &vid, p))?;
                memo.done.insert(p.clone(), key);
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
                        ctx.storage.upload(&version_path(ctx.sync, &vid, p), &src)?;
                    }
                    memo.done.insert(p.clone(), key);
                    memo.conflicts.insert(p.clone(), (r.hash.clone(), l.size));
                    versioned.push((p.clone(), Reason::Conflict, l.size));
                    write_state = true;
                }
                match fetch(ctx, p, r, l)? {
                    Fetch::Done => local_changes += 1,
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
                }));
            }
        }
    }

    if write_state {
        let mut dropped = Vec::new();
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
            dropped = prune(&mut st, ctx.keep_versions, None);
            expire_tombstones(&mut st, now);
        }
        st.rev = state.rev + 1;
        if !ctx
            .storage
            .put_if(&st_path, &to_json(&st), tag.as_deref())?
        {
            return Ok(None);
        }
        delete_versions(ctx.storage, ctx.sync, &dropped);
    }

    Ok(Some(Outcome {
        base: new_base(&st, &local, base, &keep_base),
        state: st,
        waiting,
        local_changes,
        remote_changes,
    }))
}

/// Writes the storage's file to a temporary name beside the target, checks its hash, then renames
/// it over the target: a game never reads half a file.
fn fetch(ctx: &Ctx, p: &str, r: &FileEntry, l: Option<&FileEntry>) -> Result<Fetch> {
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
        if !ctx.storage.download(&file_path(ctx.sync, p), &mut w)? {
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
fn new_base(st: &State, local: &Files, old: &Files, keep: &BTreeSet<String>) -> Files {
    let mut base = Files::new();
    for (p, e) in &st.files {
        if e.deleted || keep.contains(p) {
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
