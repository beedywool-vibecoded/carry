//! Runs against the in-memory storage: two devices, uploads, downloads, conflicts, deletes,
//! versions, restore, pruning, moving storage and the state.json rev retry.

use carry_core::glob::Skip;
use carry_core::model::{Files, Reason, State, StorageKind, state_path};
use carry_core::moving::move_library;
use carry_core::restore::{Restore, restore};
use carry_core::run::{Ctx, Outcome, Progress, run};
use carry_core::storage::{MemStorage, Storage, get_json};
use carry_core::{Code, library};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const SYNC: &str = "k3m9x2";

struct Device {
    id: &'static str,
    dir: tempfile::TempDir,
    base: Files,
    keep: u32,
}

fn now() -> i64 {
    carry_core::now_ms() + 60_000
}

impl Device {
    fn new(id: &'static str) -> Self {
        Device {
            id,
            dir: tempfile::tempdir().unwrap(),
            base: Files::new(),
            keep: 10,
        }
    }
    fn path(&self, p: &str) -> PathBuf {
        self.dir.path().join(p)
    }
    /// Writes a file with a given modification time (ms), like a game would.
    fn write(&self, p: &str, data: &[u8], modified: i64) {
        let full = self.path(p);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, data).unwrap();
        let f = fs::File::options().write(true).open(&full).unwrap();
        f.set_modified(carry_core::scan::system_time(modified))
            .unwrap();
    }
    fn read(&self, p: &str) -> Option<Vec<u8>> {
        fs::read(self.path(p)).ok()
    }
    fn sync_with(
        &mut self,
        s: &dyn Storage,
        progress: &(dyn Fn(Option<Progress>) + Sync),
    ) -> Outcome {
        let skip = Skip::new::<&str>(&[]);
        let ctx = Ctx {
            storage: s,
            sync: SYNC,
            folder: self.dir.path(),
            device: self.id,
            skip: &skip,
            keep_versions: self.keep,
            now: &now,
            label: "Syncing",
            progress,
        };
        let out = run(&ctx, &self.base).unwrap();
        self.base = out.base.clone();
        out
    }
    fn sync(&mut self, s: &dyn Storage) -> Outcome {
        self.sync_with(s, &|_| {})
    }
}

fn state(s: &dyn Storage) -> State {
    get_json::<State>(s, &state_path(SYNC)).unwrap().unwrap().0
}

const T1: i64 = 1_765_400_000_000;

#[test]
fn upload_then_download_on_another_device() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("SNES/Chrono Trigger.srm", b"save1", T1);
    let out = a.sync(&s);
    assert_eq!(out.remote_changes, 1);
    let st = state(&s);
    assert_eq!(st.rev, 1);
    let e = &st.files["SNES/Chrono Trigger.srm"];
    assert_eq!(
        (e.size, e.modified, e.by.as_str(), e.deleted),
        (5, T1, "deva", false)
    );
    assert!(st.versions.is_empty(), "nothing was replaced: no version");
    assert_eq!(
        s.read("syncs/k3m9x2/files/SNES/Chrono Trigger.srm")
            .unwrap(),
        b"save1"
    );

    let out = b.sync(&s);
    assert_eq!(out.local_changes, 1);
    assert_eq!(b.read("SNES/Chrono Trigger.srm").unwrap(), b"save1");
    let meta = fs::metadata(b.path("SNES/Chrono Trigger.srm")).unwrap();
    assert_eq!(
        carry_core::scan::mtime_ms(&meta),
        T1,
        "the time is the sender's"
    );
    assert_eq!(state(&s).rev, 1, "a download writes nothing to the storage");
    // no temporary file left behind
    let names: Vec<_> = fs::read_dir(b.path("SNES")).unwrap().collect();
    assert_eq!(names.len(), 1);

    // nothing to do now, on either side
    assert_eq!(a.sync(&s).remote_changes + a.sync(&s).local_changes, 0);
    let out = b.sync(&s);
    assert_eq!(out.remote_changes + out.local_changes, 0);
}

#[test]
fn an_edit_makes_a_replaced_version_and_a_delete_a_removed_one() {
    let s = MemStorage::new(StorageKind::Drive);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("a.srm", b"one", T1);
    a.sync(&s);
    b.sync(&s);

    a.write("a.srm", b"two", T1 + 1000);
    a.sync(&s);
    let st = state(&s);
    assert_eq!(st.versions.len(), 1);
    let v = &st.versions[0];
    assert_eq!(v.reason, Reason::Replaced);
    assert_eq!(v.files, vec!["a.srm"]);
    assert_eq!(v.size, Some(3));
    assert!(v.id.ends_with("-deva"));
    assert_eq!(
        s.read(&format!("syncs/{SYNC}/versions/{}/a.srm", v.id))
            .unwrap(),
        b"one"
    );
    b.sync(&s);
    assert_eq!(b.read("a.srm").unwrap(), b"two");

    fs::remove_file(b.path("a.srm")).unwrap();
    b.sync(&s);
    let st = state(&s);
    let e = &st.files["a.srm"];
    assert!(e.deleted);
    assert_eq!(e.hash, carry_core::hash::bytes(b"two"));
    assert_eq!(e.by, "devb");
    assert_eq!(st.versions.last().unwrap().reason, Reason::Removed);
    assert!(s.read(&format!("syncs/{SYNC}/files/a.srm")).is_none());

    a.sync(&s);
    assert!(a.read("a.srm").is_none(), "removed elsewhere: removed here");
}

#[test]
fn conflict_keeps_the_loser_as_a_version() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("dir/a.srm", b"base", T1);
    a.sync(&s);
    b.sync(&s);

    // both edit; b's edit is newer
    a.write("dir/a.srm", b"from a", T1 + 1000);
    b.write("dir/a.srm", b"from b!", T1 + 2000);
    b.sync(&s);
    let out = a.sync(&s);
    assert_eq!(out.local_changes, 1);
    assert_eq!(a.read("dir/a.srm").unwrap(), b"from b!");
    let st = state(&s);
    let v = st.versions.last().unwrap();
    assert_eq!(v.reason, Reason::Conflict);
    assert_eq!(v.by, "deva");
    assert_eq!(
        s.read(&format!("syncs/{SYNC}/versions/{}/dir/a.srm", v.id))
            .unwrap(),
        b"from a"
    );

    // both edit; a's edit is newer: a uploads, b gets it with b's copy kept
    a.write("dir/a.srm", b"newer a", T1 + 9000);
    b.write("dir/a.srm", b"older b", T1 + 5000);
    a.sync(&s);
    b.sync(&s);
    assert_eq!(b.read("dir/a.srm").unwrap(), b"newer a");
    let st = state(&s);
    let v = st.versions.last().unwrap();
    assert_eq!((v.reason, v.by.as_str()), (Reason::Conflict, "devb"));
}

#[test]
fn a_fresh_file_waits() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    a.write("a.srm", b"x", now() - 1000);
    let out = a.sync(&s);
    assert!(out.waiting);
    assert!(get_json::<State>(&s, &state_path(SYNC)).unwrap().is_none());
    assert!(a.base.is_empty());
}

#[test]
fn first_run_on_a_second_device_merges() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("here.srm", b"a only", T1);
    a.write("both.srm", b"a's", T1);
    a.sync(&s);
    b.write("there.srm", b"b only", T1);
    b.write("both.srm", b"b's", T1 - 5000);
    b.sync(&s);
    assert_eq!(b.read("here.srm").unwrap(), b"a only");
    assert_eq!(b.read("both.srm").unwrap(), b"a's");
    a.sync(&s);
    assert_eq!(a.read("there.srm").unwrap(), b"b only");
    let st = state(&s);
    assert_eq!(st.versions.len(), 1);
    assert_eq!(st.versions[0].reason, Reason::Conflict);
    assert_eq!(st.versions[0].files, vec!["both.srm"]);
}

#[test]
fn restore_brings_a_version_back() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("a.srm", b"good", T1);
    a.sync(&s);
    a.write("a.srm", b"bad", T1 + 1000);
    a.sync(&s);
    b.sync(&s);
    let good = state(&s).versions[0].id.clone();

    let progress = Mutex::new(Vec::new());
    let st = restore(&Restore {
        storage: &s,
        sync: SYNC,
        version: &good,
        device: "devb",
        keep_versions: 10,
        now: &now,
        progress: &|p| progress.lock().unwrap().push(p),
    })
    .unwrap();
    assert_eq!(st.files["a.srm"].hash, carry_core::hash::bytes(b"good"));
    assert_eq!(st.files["a.srm"].by, "devb");
    let v = st.versions.last().unwrap();
    assert_eq!(v.reason, Reason::Restored);
    assert_eq!(
        s.read(&format!("syncs/{SYNC}/versions/{}/a.srm", v.id))
            .unwrap(),
        b"bad"
    );
    assert!(st.versions.iter().any(|v| v.id == good), "never deleted");
    assert_eq!(progress.lock().unwrap().last().unwrap(), &None);

    b.sync(&s);
    a.sync(&s);
    assert_eq!(a.read("a.srm").unwrap(), b"good");
    assert_eq!(b.read("a.srm").unwrap(), b"good");
}

#[test]
fn versions_are_pruned_and_old_tombstones_dropped() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    a.keep = 2;
    for i in 0..5 {
        a.write("a.srm", format!("v{i}").as_bytes(), T1 + i * 1000);
        a.sync(&s);
    }
    let st = state(&s);
    assert_eq!(st.versions.len(), 2);
    let dirs: Vec<String> = s
        .paths()
        .into_iter()
        .filter(|p| p.contains("/versions/"))
        .collect();
    assert_eq!(
        dirs.len(),
        2,
        "dropped versions' folders are deleted: {dirs:?}"
    );

    // a tombstone 91 days old whose content is in no kept version goes away at the next version
    let mut st = state(&s);
    let mut e = st.files["a.srm"].clone();
    e.deleted = true;
    e.modified = now() - 91 * 86_400_000;
    st.files.insert("gone.srm".into(), e);
    s.set(&state_path(SYNC), &serde_json::to_vec(&st).unwrap());
    a.write("a.srm", b"v9", T1 + 9000);
    a.sync(&s);
    assert!(!state(&s).files.contains_key("gone.srm"));
}

#[test]
fn a_concurrent_state_write_starts_the_run_again() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("a.srm", b"a1", T1);
    a.sync(&s);
    b.sync(&s);

    // while a runs, b's own run lands first (once)
    b.write("b.srm", b"b1", T1);
    let b_dir = b.dir.path().to_path_buf();
    let b_base = Mutex::new(b.base.clone());
    let fired = Mutex::new(false);
    *s.before_put.lock().unwrap() = Some(Box::new(move |st: &MemStorage, path: &str| {
        if path.ends_with("state.json") && !std::mem::replace(&mut *fired.lock().unwrap(), true) {
            let skip = Skip::new::<&str>(&[]);
            let ctx = Ctx {
                storage: st,
                sync: SYNC,
                folder: &b_dir,
                device: "devb",
                skip: &skip,
                keep_versions: 10,
                now: &now,
                label: "",
                progress: &|_| {},
            };
            let mut base = b_base.lock().unwrap();
            *base = run(&ctx, &base).unwrap().base;
        }
    }));
    a.write("a.srm", b"a2", T1 + 1000);
    a.sync(&s);
    *s.before_put.lock().unwrap() = None;
    let st = state(&s);
    assert_eq!(st.rev, 3, "b's write, then a's");
    assert_eq!(st.files["a.srm"].hash, carry_core::hash::bytes(b"a2"));
    assert!(st.files.contains_key("b.srm"));
    assert_eq!(
        st.versions.len(),
        1,
        "the retry didn't version a2 over itself"
    );
    assert_eq!(
        s.read(&format!(
            "syncs/{SYNC}/versions/{}/a.srm",
            st.versions[0].id
        ))
        .unwrap(),
        b"a1"
    );
    a.sync(&s);
    assert_eq!(a.read("b.srm").unwrap(), b"b1");
}

#[test]
fn a_storage_that_always_changes_gives_up() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    *s.before_put.lock().unwrap() = Some(Box::new(|st: &MemStorage, path: &str| {
        if let Some(d) = st.read(path) {
            st.set(path, &d);
        } else {
            st.set(path, b"{\"format\":1}");
        }
    }));
    a.write("a.srm", b"a", T1);
    let skip = Skip::new::<&str>(&[]);
    let ctx = Ctx {
        storage: &s,
        sync: SYNC,
        folder: a.dir.path(),
        device: "deva",
        skip: &skip,
        keep_versions: 10,
        now: &now,
        label: "",
        progress: &|_| {},
    };
    let e = run(&ctx, &a.base).unwrap_err();
    assert_eq!(e.code, Code::Busy);
    a.base.clear();
}

#[test]
fn a_mismatched_file_is_never_written() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let b = Device::new("devb");
    a.write("a.srm", b"real", T1);
    a.sync(&s);
    s.set(&format!("syncs/{SYNC}/files/a.srm"), b"tampered");
    let skip = Skip::new::<&str>(&[]);
    let ctx = Ctx {
        storage: &s,
        sync: SYNC,
        folder: b.dir.path(),
        device: "devb",
        skip: &skip,
        keep_versions: 10,
        now: &now,
        label: "",
        progress: &|_| {},
    };
    let e = run(&ctx, &Files::new()).unwrap_err();
    assert_eq!(e.code, Code::Io);
    assert!(b.read("a.srm").is_none());
    assert_eq!(
        fs::read_dir(b.dir.path()).unwrap().count(),
        0,
        "no temp file left"
    );
}

#[test]
fn many_files_report_progress() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    for i in 0..12 {
        a.write(&format!("f{i:02}"), b"x", T1);
    }
    let seen = Mutex::new(Vec::new());
    a.sync_with(&s, &|p| seen.lock().unwrap().push(p));
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 13);
    assert_eq!(seen[11].as_ref().unwrap().done, 12);
    assert_eq!(seen[12], None);
}

#[test]
fn moving_copies_everything_and_marks_the_old_library() {
    let from = MemStorage::new(StorageKind::Nextcloud);
    let to = MemStorage::new(StorageKind::Drive);
    let mut a = Device::new("deva");
    library::update(&from, |l| {
        l.keep_versions = 5;
        true
    })
    .unwrap();
    a.write("a.srm", b"one", T1);
    a.sync(&from);
    a.write("a.srm", b"two", T1 + 1000);
    a.sync(&from);
    let tmp = tempfile::tempdir().unwrap();
    let seen = Mutex::new(0);
    move_library(&from, &to, "deva", now(), tmp.path(), &|_| {
        *seen.lock().unwrap() += 1
    })
    .unwrap();
    assert!(*seen.lock().unwrap() >= 4);
    let mut want = from.paths();
    want.sort();
    let mut got = to.paths();
    got.sort();
    assert_eq!(want, got);
    for p in from.paths() {
        if p != "carry.json" {
            assert_eq!(from.read(&p), to.read(&p), "{p}");
        }
    }
    let (old, _) = library::read(&from).unwrap();
    let moved = old.moved.unwrap();
    assert_eq!((moved.to, moved.by.as_str()), (StorageKind::Drive, "deva"));
    let (new, _) = library::read(&to).unwrap();
    assert!(new.moved.is_none());
    assert_eq!(new.keep_versions, 5);

    // the same device keeps syncing on the new storage with its base
    let out = a.sync(&to);
    assert_eq!(out.local_changes + out.remote_changes, 0);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn a_missing_folder_is_an_error_not_a_mass_delete() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    a.write("a.srm", b"x", T1);
    a.sync(&s);
    let skip = Skip::new::<&str>(&[]);
    let gone = a.dir.path().join("nope");
    let ctx = Ctx {
        storage: &s,
        sync: SYNC,
        folder: Path::new(&gone),
        device: "deva",
        skip: &skip,
        keep_versions: 10,
        now: &now,
        label: "",
        progress: &|_| {},
    };
    assert_eq!(run(&ctx, &a.base).unwrap_err().code, Code::Access);
    assert!(!state(&s).files["a.srm"].deleted);
}
