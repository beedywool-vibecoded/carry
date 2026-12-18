//! Restoring a version (docs/sync.md, "Restoring a version"): the current files go into a new
//! `restored` version, the version's files are copied back to `files/` with `modified` = now.
//! The next run downloads them. The version restored is never deleted.

use crate::crypto::FolderKey;
use crate::error::{Error, Result};
use crate::hash::HashWriter;
use crate::ids::version_id;
use crate::layout::{Got, Layout};
use crate::model::{FileEntry, Reason, State, VersionEntry, safe_path};
use crate::run::{ATTEMPTS, Progress, ProgressFn, delete_versions, expire_tombstones, prune};
use crate::storage::Storage;
use std::collections::{BTreeSet, HashMap};

pub struct Restore<'a> {
    pub storage: &'a dyn Storage,
    pub sync: &'a str,
    pub version: &'a str,
    pub device: &'a str,
    pub keep_versions: u32,
    pub now: &'a (dyn Fn() -> i64 + Sync),
    pub progress: ProgressFn<'a>,
    /// Set for an encrypted sync.
    pub key: Option<&'a FolderKey>,
}

pub fn restore(r: &Restore) -> Result<State> {
    let result = restore_inner(r);
    (r.progress)(None);
    result
}

fn restore_inner(r: &Restore) -> Result<State> {
    let gone = || Error::io("This version is gone.");
    let s = r.storage;
    let layout = Layout {
        sync: r.sync,
        key: r.key,
    };
    // Work already done by an attempt whose state.json write lost: not done twice
    let mut hashes: HashMap<String, Option<(String, u64)>> = HashMap::new();
    let mut moved: BTreeSet<String> = BTreeSet::new();
    let mut copied: BTreeSet<String> = BTreeSet::new();
    let mut rid: Option<String> = None;
    for _ in 0..ATTEMPTS {
        let (state, tag) = layout.read_state(s)?.ok_or_else(gone)?;
        let v = state
            .versions
            .iter()
            .find(|v| v.id == r.version)
            .ok_or_else(gone)?
            .clone();
        let now = (r.now)();
        let rid = rid
            .get_or_insert_with(|| {
                version_id(now, r.device, |id| {
                    state.versions.iter().any(|v| v.id == id)
                })
            })
            .clone();
        let mut st = state.clone();
        let mut replaced: Vec<(String, u64)> = Vec::new();
        let mut changed = false;
        let total = v.files.len() as u64;
        for (i, p) in v.files.iter().enumerate() {
            (r.progress)(Some(Progress {
                label: "Restoring".into(),
                done: i as u64,
                total,
                id: None,
            }));
            if !safe_path(p) {
                continue;
            }
            let from = layout.version(&v.id, p);
            let found = match hashes.get(p) {
                Some(h) => h.clone(),
                None => {
                    let mut w = HashWriter::new(std::io::sink());
                    let h = if layout.download(s, &from, &mut w)? == Got::Done {
                        let (_, hash, size) = w.finish();
                        Some((hash, size))
                    } else {
                        None
                    };
                    hashes.insert(p.clone(), h.clone());
                    h
                }
            };
            let Some((hash, size)) = found else {
                continue;
            };
            let current = st.files.get(p).filter(|e| !e.deleted).cloned();
            if current.as_ref().is_some_and(|c| c.hash == hash) {
                continue;
            }
            if let Some(c) = current {
                if !moved.contains(p) && s.rename(&layout.file(p), &layout.version(&rid, p))? {
                    moved.insert(p.clone());
                }
                if moved.contains(p) {
                    replaced.push((p.clone(), c.size));
                }
            }
            if !copied.contains(p) {
                if !s.copy(&from, &layout.file(p))? {
                    continue;
                }
                copied.insert(p.clone());
            }
            let mut e = FileEntry::new(hash, size, now);
            e.by = r.device.to_string();
            st.files.insert(p.clone(), e);
            changed = true;
        }
        if !changed {
            return Ok(state);
        }
        if !replaced.is_empty() {
            st.versions.push(VersionEntry {
                id: rid.clone(),
                at: now,
                by: r.device.to_string(),
                reason: Reason::Restored,
                files: replaced.iter().map(|x| x.0.clone()).collect(),
                size: Some(replaced.iter().map(|x| x.1).sum()),
                extra: Default::default(),
            });
        }
        let dropped = prune(&mut st, r.keep_versions, Some(r.version));
        expire_tombstones(&mut st, now);
        st.rev = state.rev + 1;
        if layout.write_state(s, &st, Some(&tag))? {
            delete_versions(s, r.sync, &dropped);
            return Ok(st);
        }
    }
    Err(Error::busy(
        "Another device kept changing this sync. Try again in a moment.",
    ))
}
