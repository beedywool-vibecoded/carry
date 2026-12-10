//! A two-device story run through any storage: the same checks for the mocks and for a real
//! Nextcloud (tests/nextcloud_e2e.rs).
#![allow(dead_code)]

use carry_core::glob::Skip;
use carry_core::model::{Files, Reason, State, state_path};
use carry_core::restore::{Restore, restore};
use carry_core::run::{Ctx, Outcome, run};
use carry_core::storage::{Storage, get_json};
use std::fs;
use std::path::PathBuf;

pub const SYNC: &str = "e2esync1";
pub const T1: i64 = 1_765_400_000_000;

pub fn now() -> i64 {
    carry_core::now_ms() + 60_000
}

pub struct Device {
    pub id: &'static str,
    pub dir: tempfile::TempDir,
    pub base: Files,
}

impl Device {
    pub fn new(id: &'static str) -> Self {
        Device {
            id,
            dir: tempfile::tempdir().unwrap(),
            base: Files::new(),
        }
    }
    pub fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }
    pub fn write(&self, p: &str, data: &[u8], modified: i64) {
        let full = self.path(p);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, data).unwrap();
        fs::File::options()
            .write(true)
            .open(&full)
            .unwrap()
            .set_modified(carry_core::scan::system_time(modified))
            .unwrap();
    }
    pub fn read(&self, p: &str) -> Option<Vec<u8>> {
        fs::read(self.path(p)).ok()
    }
    pub fn sync(&mut self, s: &dyn Storage) -> Outcome {
        let skip = Skip::new::<&str>(&[]);
        let ctx = Ctx {
            storage: s,
            sync: SYNC,
            folder: self.dir.path(),
            device: self.id,
            skip: &skip,
            keep_versions: 10,
            now: &now,
            label: "Syncing",
            progress: &|_| {},
        };
        let out = run(&ctx, &self.base).unwrap();
        self.base = out.base.clone();
        out
    }
}

pub fn state(s: &dyn Storage) -> State {
    get_json::<State>(s, &state_path(SYNC)).unwrap().unwrap().0
}

/// Two devices, each with its own folder and base, meeting on `sa` / `sb` (two clients of the
/// same storage, like two machines).
pub fn two_devices(sa: &dyn Storage, sb: &dyn Storage) {
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");

    // a sends a save with a space and a sub folder; b gets it
    a.write("SNES/Chrono Trigger.srm", b"chrono 1", T1);
    a.write("top.sav", b"top", T1);
    assert_eq!(a.sync(sa).remote_changes, 2);
    assert_eq!(b.sync(sb).local_changes, 2);
    assert_eq!(b.read("SNES/Chrono Trigger.srm").unwrap(), b"chrono 1");
    let rev = state(sb).rev;

    // nothing to do: no write
    let out = b.sync(sb);
    assert_eq!(out.local_changes + out.remote_changes, 0);
    assert_eq!(state(sa).rev, rev);

    // b edits; a gets it; the old one is a version
    b.write("SNES/Chrono Trigger.srm", b"chrono 2", T1 + 1000);
    b.sync(sb);
    a.sync(sa);
    assert_eq!(a.read("SNES/Chrono Trigger.srm").unwrap(), b"chrono 2");
    let st = state(sa);
    let v1 = st.versions.last().unwrap().clone();
    assert_eq!((v1.reason, v1.by.as_str()), (Reason::Replaced, "devb"));

    // conflict: both edit, b's is newer: a's copy is kept as a conflict version
    a.write("top.sav", b"top from a", T1 + 2000);
    b.write("top.sav", b"top from b", T1 + 3000);
    b.sync(sb);
    a.sync(sa);
    assert_eq!(a.read("top.sav").unwrap(), b"top from b");
    let st = state(sa);
    let conflict = st.versions.last().unwrap().clone();
    assert_eq!(conflict.reason, Reason::Conflict);
    let mut kept = Vec::new();
    assert!(
        sa.download(
            &carry_core::model::version_path(SYNC, &conflict.id, "top.sav"),
            &mut kept
        )
        .unwrap()
    );
    assert_eq!(kept, b"top from a");

    // a removes a file; b removes it too
    fs::remove_file(a.path("top.sav")).unwrap();
    a.sync(sa);
    b.sync(sb);
    assert!(b.read("top.sav").is_none());
    assert_eq!(state(sb).versions.last().unwrap().reason, Reason::Removed);

    // restore the first version: chrono 1 comes back on both
    let st = restore(&Restore {
        storage: sb,
        sync: SYNC,
        version: &v1.id,
        device: "devb",
        keep_versions: 10,
        now: &now,
        progress: &|_| {},
    })
    .unwrap();
    assert_eq!(st.versions.last().unwrap().reason, Reason::Restored);
    b.sync(sb);
    a.sync(sa);
    assert_eq!(a.read("SNES/Chrono Trigger.srm").unwrap(), b"chrono 1");
    assert_eq!(b.read("SNES/Chrono Trigger.srm").unwrap(), b"chrono 1");

    // the listing sees files, versions and state.json
    let listed = sa.list(&format!("syncs/{SYNC}")).unwrap();
    assert!(
        listed
            .iter()
            .any(|(p, s)| p == &format!("syncs/{SYNC}/files/SNES/Chrono Trigger.srm") && *s == 8)
    );
    assert!(listed.iter().any(|(p, _)| p.ends_with("state.json")));
    assert!(
        listed
            .iter()
            .filter(|(p, _)| p.contains("/versions/"))
            .count()
            >= 3
    );

    // a conditional write with a stale tag is refused
    let (_, tag) = sa.get(&state_path(SYNC)).unwrap().unwrap();
    let st = state(sa);
    assert!(
        sa.put_if(
            &state_path(SYNC),
            &serde_json::to_vec(&st).unwrap(),
            Some(&tag)
        )
        .unwrap()
    );
    assert!(!sb.put_if(&state_path(SYNC), b"{}", Some(&tag)).unwrap());
    assert!(!sb.put_if(&state_path(SYNC), b"{}", None).unwrap());
}
