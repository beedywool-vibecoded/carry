//! The merge (docs/sync.md, "The merge"): what to do with each path, from base, local and remote.
//! Checked against spec/fixtures/merge.json, the cases shared with Android and the JS reference.

use crate::model::{FileEntry, Files};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// A file modified less than this before the run is still being written: left for the next run.
pub const WRITING_MS: i64 = 3000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Upload,
    Download,
    DeleteRemote,
    DeleteLocal,
    /// Keep this device's copy as a version (`conflict`), then download.
    KeepLocal,
    Adopt,
    Wait,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub path: String,
    pub action: Action,
}

fn live(e: Option<&FileEntry>) -> Option<&FileEntry> {
    e.filter(|e| !e.deleted)
}

fn differs(a: Option<&FileEntry>, b: Option<&FileEntry>) -> bool {
    a.map(|e| e.hash.as_str()) != b.map(|e| e.hash.as_str())
}

/// The actions other than "none", sorted by path (byte order: `BTreeSet<String>` sorts so).
pub fn plan(base: &Files, local: &Files, remote: &Files, now: i64) -> Vec<Step> {
    let paths: BTreeSet<&String> = base
        .keys()
        .chain(local.keys())
        .chain(remote.keys())
        .collect();
    let mut out = Vec::new();
    for path in paths {
        let b = live(base.get(path));
        let l = live(local.get(path));
        let r = live(remote.get(path));
        let lc = differs(l, b);
        let rc = differs(r, b);
        let action = match (lc, rc) {
            (true, _) if l.is_some_and(|l| now - l.modified < WRITING_MS) => Some(Action::Wait),
            (false, false) => None,
            (true, false) => Some(if l.is_some() {
                Action::Upload
            } else {
                Action::DeleteRemote
            }),
            (false, true) => Some(if r.is_some() {
                Action::Download
            } else {
                Action::DeleteLocal
            }),
            (true, true) => Some(match (l, r) {
                _ if !differs(l, r) => Action::Adopt,
                (Some(_), None) => Action::Upload,
                (None, Some(_)) => Action::Download,
                (Some(l), Some(r)) if l.modified > r.modified => Action::Upload,
                // a tie goes to the storage, so every device agrees
                _ => Action::KeepLocal,
            }),
        };
        if let Some(action) = action {
            out.push(Step {
                path: path.clone(),
                action,
            });
        }
    }
    out
}

/// This device's direction for a sync (docs/options.md §2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Both,
    /// A one-way source: uploads what changes here, never changes the folder from the storage.
    Send,
}

/// What a device in `send` mode keeps of a plan (spec/merge.mjs `direct`). A dropped action leaves
/// that path's base as it was, so the next run plans and drops it again: stable, nothing to keep.
pub fn direct(steps: Vec<Step>, mode: Mode, keep_deleted: bool) -> Vec<Step> {
    if mode == Mode::Both {
        return steps;
    }
    steps
        .into_iter()
        .filter_map(|s| match s.action {
            Action::Download | Action::DeleteLocal => None,
            Action::DeleteRemote if keep_deleted => None,
            Action::KeepLocal => Some(Step {
                path: s.path,
                action: Action::Upload,
            }),
            _ => Some(s),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        now: i64,
        base: Files,
        local: Files,
        remote: Files,
        expect: Vec<Step>,
        #[serde(default)]
        mode: Mode,
        #[serde(default = "yes", rename = "keepDeleted")]
        keep_deleted: bool,
    }

    fn yes() -> bool {
        true
    }

    #[derive(Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }

    #[test]
    fn shared_fixtures() {
        let text = include_str!("../../../../spec/fixtures/merge.json");
        let fixture: Fixture = serde_json::from_str(text).unwrap();
        assert!(fixture.cases.len() >= 22);
        assert!(
            fixture
                .cases
                .iter()
                .any(|c| c.mode == Mode::Send && !c.keep_deleted)
        );
        for c in fixture.cases {
            let got = direct(
                plan(&c.base, &c.local, &c.remote, c.now),
                c.mode,
                c.keep_deleted,
            );
            assert_eq!(got, c.expect, "case {:?}", c.name);
        }
    }
}
