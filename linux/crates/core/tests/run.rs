//! Runs against the in-memory storage: two devices, uploads, downloads, conflicts, deletes,
//! versions, restore, pruning, moving storage and the state.json rev retry.

use carry_core::crypto::FolderKey;
use carry_core::glob::Skip;
use carry_core::merge::Mode;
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
    mode: Mode,
    keep_deleted: bool,
    key: Option<FolderKey>,
    skip: Vec<String>,
    recheck: bool,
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
            mode: Mode::Both,
            keep_deleted: true,
            key: None,
            skip: Vec::new(),
            recheck: false,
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
        let out = self.try_sync(s, progress).unwrap();
        self.base = out.base.clone();
        out
    }
    fn try_sync(
        &mut self,
        s: &dyn Storage,
        progress: &(dyn Fn(Option<Progress>) + Sync),
    ) -> carry_core::Result<Outcome> {
        let skip = Skip::new(&self.skip);
        let mut ctx = Ctx::new(s, SYNC, self.dir.path(), self.id, &skip);
        ctx.keep_versions = self.keep;
        ctx.now = &now;
        ctx.label = "Syncing";
        ctx.progress = progress;
        ctx.mode = self.mode;
        ctx.keep_deleted = self.keep_deleted;
        ctx.key = self.key.as_ref();
        ctx.recheck = self.recheck;
        run(&ctx, &self.base)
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
    // a download only adds its activity entry (docs/options.md §5)
    let st = state(&s);
    assert_eq!(st.rev, 2);
    assert_eq!(
        (
            st.activity[0].device.as_str(),
            st.activity[0].down,
            st.activity[0].up
        ),
        ("devb", 1, 0)
    );
    assert_eq!(st.activity[1].up, 1);
    assert_eq!(st.activity[0].paths, vec!["SNES/Chrono Trigger.srm"]);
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
    assert_eq!(out.conflicts, 1);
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
        key: None,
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
            let mut ctx = Ctx::new(st, SYNC, &b_dir, "devb", &skip);
            ctx.keep_versions = 10;
            ctx.now = &now;
            ctx.label = "";
            let mut base = b_base.lock().unwrap();
            *base = run(&ctx, &base).unwrap().base;
        }
    }));
    a.write("a.srm", b"a2", T1 + 1000);
    a.sync(&s);
    *s.before_put.lock().unwrap() = None;
    let st = state(&s);
    assert_eq!(st.rev, 4, "b's download, b's write, then a's");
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
    let mut ctx = Ctx::new(&s, SYNC, a.dir.path(), "deva", &skip);
    ctx.keep_versions = 10;
    ctx.now = &now;
    ctx.label = "";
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
    let mut ctx = Ctx::new(&s, SYNC, b.dir.path(), "devb", &skip);
    ctx.keep_versions = 10;
    ctx.now = &now;
    ctx.label = "";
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
    // 0 of 12 before the first file, one per file, then None
    assert_eq!(seen.len(), 14);
    assert_eq!(seen[0].as_ref().unwrap().done, 0);
    assert_eq!(seen[12].as_ref().unwrap().done, 12);
    assert_eq!(seen[13], None);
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
    let mut ctx = Ctx::new(&s, SYNC, Path::new(&gone), "deva", &skip);
    ctx.keep_versions = 10;
    ctx.now = &now;
    ctx.label = "";
    assert_eq!(run(&ctx, &a.base).unwrap_err().code, Code::Access);
    assert!(!state(&s).files["a.srm"].deleted);
}

#[test]
fn the_light_check_sees_only_other_devices_writes() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("a.srm", b"1", T1);
    // a run that wrote reads the new version once: its own write isn't news
    let seen = a.sync(&s).seen.unwrap();
    assert_eq!(
        s.version(&state_path(SYNC)).unwrap().as_deref(),
        Some(seen.as_str())
    );
    assert_eq!(a.sync(&s).seen.as_deref(), Some(seen.as_str()));
    // b brings the file in: its activity entry is a write, so a's version is stale
    b.sync(&s);
    let after_b = s.version(&state_path(SYNC)).unwrap().unwrap();
    assert_ne!(after_b, seen);
    // a run with nothing to do writes nothing
    b.sync(&s);
    assert_eq!(s.version(&state_path(SYNC)).unwrap().unwrap(), after_b);
    assert_eq!(s.version("syncs/none/state.json").unwrap(), None);
}

fn files_of(s: &MemStorage) -> Vec<String> {
    let prefix = format!("syncs/{SYNC}/files/");
    s.paths()
        .into_iter()
        .filter_map(|p| p.strip_prefix(&prefix).map(String::from))
        .collect()
}

#[test]
fn send_only_uploads_and_never_changes_the_folder() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("both.txt", b"a0", T1);
    a.write("gone.jpg", b"photo", T1);
    a.sync(&s);
    b.sync(&s);
    a.mode = Mode::Send;

    // b changes both.txt later than a, and adds a file; a deletes a photo and edits both.txt
    b.write("both.txt", b"b1", T1 + 20_000);
    b.write("theirs.txt", b"t", T1);
    b.sync(&s);
    a.write("both.txt", b"a1", T1 + 10_000);
    fs::remove_file(a.path("gone.jpg")).unwrap();
    a.write("new.jpg", b"n", T1);
    let out = a.sync(&s);
    assert_eq!((out.local_changes, out.remote_changes), (0, 2));
    let st = state(&s);
    // this device wins; the storage's copy becomes a version
    assert_eq!(st.files["both.txt"].hash, carry_core::hash::bytes(b"a1"));
    assert_eq!(st.versions.last().unwrap().reason, Reason::Replaced);
    assert!(!st.files["gone.jpg"].deleted, "kept on the storage");
    assert!(a.read("theirs.txt").is_none(), "nothing comes down");
    assert!(files_of(&s).contains(&"gone.jpg".to_string()));

    // stable: the dropped actions come back and are dropped again, nothing is written
    let rev = st.rev;
    let out = a.sync(&s);
    assert_eq!((out.local_changes, out.remote_changes), (0, 0));
    assert_eq!(state(&s).rev, rev);

    // deletions follow when keepDeleted is off
    a.keep_deleted = false;
    a.sync(&s);
    let st = state(&s);
    assert!(st.files["gone.jpg"].deleted);
    assert_eq!(st.versions.last().unwrap().reason, Reason::Removed);
    assert!(a.read("theirs.txt").is_none());

    // b (both ways) gets everything a sent
    b.sync(&s);
    assert_eq!(b.read("both.txt").unwrap(), b"a1");
    assert_eq!(b.read("new.jpg").unwrap(), b"n");
    assert!(b.read("gone.jpg").is_none());
}

#[test]
fn a_new_skip_pattern_leaves_the_storage_alone() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.write("save.srm", b"s", T1);
    a.write("cache/x.bin", b"c", T1);
    a.sync(&s);
    a.skip = vec!["cache/".into()];
    b.skip = vec!["cache/".into()];
    a.write("cache/y.bin", b"new", T1);
    a.write("Backups/old.zip", b"z", T1);
    a.skip.push("Backups/*.zip".into());
    let out = a.sync(&s);
    assert_eq!(out.remote_changes, 0, "skipped files aren't sent");
    let st = state(&s);
    assert!(
        !st.files["cache/x.bin"].deleted,
        "not deleted, only no longer synced"
    );
    assert!(!st.files.contains_key("cache/y.bin"));
    assert!(!st.files.contains_key("Backups/old.zip"));
    b.sync(&s);
    assert_eq!(b.read("save.srm").unwrap(), b"s");
    assert!(b.read("cache/x.bin").is_none(), "b skips it too");
    // removing the file here while skipped changes nothing on the storage
    fs::remove_file(a.path("cache/x.bin")).unwrap();
    a.sync(&s);
    assert!(!state(&s).files["cache/x.bin"].deleted);
}

#[test]
fn activity_counts_each_run_newest_first() {
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    for i in 0..12 {
        a.write(&format!("f{i:02}.srm"), b"x", T1);
    }
    a.sync(&s);
    let st = state(&s);
    assert_eq!(st.activity.len(), 1);
    let e = &st.activity[0];
    assert_eq!((e.up, e.down, e.removed, e.conflicts), (12, 0, 0, 0));
    assert_eq!(e.paths.len(), 10);
    assert_eq!(e.paths[0], "f00.srm");
    assert!(e.paths.windows(2).all(|w| w[0] < w[1]));
    b.sync(&s);
    fs::remove_file(b.path("f00.srm")).unwrap();
    b.write("f01.srm", b"newer", T1 + 5000);
    b.sync(&s);
    let e = &state(&s).activity[0];
    assert_eq!(
        (e.device.as_str(), e.up, e.removed, e.paths.clone()),
        ("devb", 1, 1, vec!["f00.srm".to_string(), "f01.srm".into()])
    );
    // a conflict counts on the device that kept its copy as a version
    a.write("f02.srm", b"a-old", T1 + 1000);
    b.write("f02.srm", b"b-new", T1 + 9000);
    b.sync(&s);
    a.sync(&s);
    let e = &state(&s).activity[0];
    // f00 removed here, f01 and f02 brought in (f02 after keeping a's copy)
    assert_eq!(
        (e.device.as_str(), e.conflicts, e.down, e.removed),
        ("deva", 1, 2, 1)
    );
    // never more than 50
    for i in 0..60 {
        a.write("f05.srm", format!("{i}").as_bytes(), T1 + 10_000 + i);
        a.sync(&s);
    }
    assert_eq!(state(&s).activity.len(), 50);
}

#[test]
fn an_encrypted_sync_hides_names_and_content() {
    let s = MemStorage::new(StorageKind::Drive);
    let key = FolderKey::generate();
    let mut a = Device::new("deva");
    let mut b = Device::new("devb");
    a.key = Some(key.clone());
    b.key = Some(FolderKey::from_bytes(*key.bytes()));
    let big: Vec<u8> = (0..70_000u32).map(|i| (i % 253) as u8).collect();
    a.write("Pokemon Emerald.srm", b"secret save", T1);
    a.write("deep/big.bin", &big, T1);
    a.sync(&s);
    let files = files_of(&s);
    assert_eq!(files.len(), 2);
    assert!(files.contains(&key.stored_name("Pokemon Emerald.srm")));
    for p in s.paths() {
        let data = s.read(&p).unwrap();
        if p != "carry.json" {
            assert_eq!(&data[..4], b"CRY1", "{p} is sealed");
        }
        assert!(!p.contains("Pokemon"));
        assert!(!data.windows(6).any(|w| w == b"secret"));
    }
    // hashes and sizes in state.json are the plain file's
    let (st, _) = carry_core::layout::Layout {
        sync: SYNC,
        key: Some(&key),
    }
    .read_state(&s)
    .unwrap()
    .unwrap();
    assert_eq!(st.files["deep/big.bin"].size, 70_000);
    assert_eq!(st.files["deep/big.bin"].hash, carry_core::hash::bytes(&big));
    assert!(
        get_json::<State>(&s, &state_path(SYNC)).is_err(),
        "not readable plain"
    );

    b.sync(&s);
    assert_eq!(b.read("deep/big.bin").unwrap(), big);
    // a conflict copy and a version: sealed under the same hidden name
    a.write("Pokemon Emerald.srm", b"a's", T1 + 1000);
    b.write("Pokemon Emerald.srm", b"b's, newer", T1 + 9000);
    b.sync(&s);
    a.sync(&s);
    assert_eq!(a.read("Pokemon Emerald.srm").unwrap(), b"b's, newer");
    let st = carry_core::layout::Layout {
        sync: SYNC,
        key: Some(&key),
    }
    .read_state(&s)
    .unwrap()
    .unwrap()
    .0;
    let v = st.versions.last().unwrap();
    assert_eq!(v.reason, Reason::Conflict);
    let vp = format!(
        "syncs/{SYNC}/versions/{}/{}",
        v.id,
        key.stored_name("Pokemon Emerald.srm")
    );
    assert_eq!(key.open(&s.read(&vp).unwrap()).unwrap(), b"a's");
    // restore it, encrypted
    restore(&Restore {
        storage: &s,
        sync: SYNC,
        version: &v.id,
        device: "deva",
        keep_versions: 10,
        now: &now,
        progress: &|_| {},
        key: Some(&key),
    })
    .unwrap();
    b.sync(&s);
    assert_eq!(b.read("Pokemon Emerald.srm").unwrap(), b"a's");
    // the wrong key never writes a file
    let mut c = Device::new("devc");
    c.key = Some(FolderKey::generate());
    let skip = Skip::new::<&str>(&[]);
    let mut ctx = Ctx::new(&s, SYNC, c.dir.path(), "devc", &skip);
    ctx.key = c.key.as_ref();
    assert_eq!(run(&ctx, &c.base).unwrap_err().code, Code::Io);
    assert_eq!(fs::read_dir(c.dir.path()).unwrap().count(), 0);
}

/// Fails state.json writes while `fail` is set, like a network gone between the uploads and the
/// state.json write.
struct CutOff<'a> {
    inner: &'a MemStorage,
    fail: Mutex<bool>,
}

impl Storage for CutOff<'_> {
    fn kind(&self) -> StorageKind {
        self.inner.kind()
    }
    fn get(&self, p: &str) -> carry_core::Result<Option<(Vec<u8>, String)>> {
        self.inner.get(p)
    }
    fn version(&self, p: &str) -> carry_core::Result<Option<String>> {
        self.inner.version(p)
    }
    fn put_if(&self, p: &str, d: &[u8], e: Option<&str>) -> carry_core::Result<bool> {
        if *self.fail.lock().unwrap() {
            return Err(carry_core::Error::new(Code::Offline, "gone"));
        }
        self.inner.put_if(p, d, e)
    }
    fn upload(&self, p: &str, src: &Path, mark: Option<&str>) -> carry_core::Result<()> {
        self.inner.upload(p, src, mark)
    }
    fn mark(&self, p: &str) -> carry_core::Result<Option<String>> {
        self.inner.mark(p)
    }
    fn download(&self, p: &str, w: &mut dyn std::io::Write) -> carry_core::Result<bool> {
        self.inner.download(p, w)
    }
    fn rename(&self, a: &str, b: &str) -> carry_core::Result<bool> {
        self.inner.rename(a, b)
    }
    fn copy(&self, a: &str, b: &str) -> carry_core::Result<bool> {
        self.inner.copy(a, b)
    }
    fn delete(&self, p: &str) -> carry_core::Result<()> {
        self.inner.delete(p)
    }
    fn list(&self, d: &str) -> carry_core::Result<Vec<(String, u64)>> {
        self.inner.list(d)
    }
}

#[test]
fn a_run_cut_off_after_its_uploads_doesnt_send_them_again() {
    for encrypted in [false, true] {
        let mem = MemStorage::new(StorageKind::Nextcloud);
        let s = CutOff {
            inner: &mem,
            fail: Mutex::new(false),
        };
        let mut a = Device::new("deva");
        a.key = encrypted.then(FolderKey::generate);
        a.write("a.srm", b"v1", T1);
        a.sync(&s);
        a.write("a.srm", b"v2", T1 + 5000);
        *s.fail.lock().unwrap() = true;
        assert_eq!(a.try_sync(&s, &|_| {}).unwrap_err().code, Code::Offline);
        *s.fail.lock().unwrap() = false;
        let uploads = *mem.uploads.lock().unwrap();
        // the daemon says the last run failed: the run checks what's there first
        a.recheck = true;
        let out = a.sync(&s);
        assert_eq!(out.remote_changes, 1);
        assert_eq!(*mem.uploads.lock().unwrap(), uploads, "not sent again");
        let st = carry_core::layout::Layout {
            sync: SYNC,
            key: a.key.as_ref(),
        }
        .read_state(&mem)
        .unwrap()
        .unwrap()
        .0;
        assert_eq!(st.files["a.srm"].hash, carry_core::hash::bytes(b"v2"));
        assert!(st.versions.is_empty(), "no version of v2 over itself");
        // an ordinary edit after that still keeps the old content
        a.write("a.srm", b"v3", T1 + 9000);
        a.sync(&s);
        assert_eq!(
            *mem.uploads.lock().unwrap(),
            uploads + 1,
            "{}",
            if encrypted { "encrypted" } else { "plain" }
        );
    }
}

/// Plays another device's whole run right before this one moves a file away.
struct Between<'a> {
    inner: &'a MemStorage,
    #[allow(clippy::type_complexity)]
    then: Mutex<Option<Box<dyn FnOnce() + Send + 'a>>>,
}

impl Storage for Between<'_> {
    fn kind(&self) -> StorageKind {
        self.inner.kind()
    }
    fn get(&self, p: &str) -> carry_core::Result<Option<(Vec<u8>, String)>> {
        self.inner.get(p)
    }
    fn version(&self, p: &str) -> carry_core::Result<Option<String>> {
        self.inner.version(p)
    }
    fn put_if(&self, p: &str, d: &[u8], e: Option<&str>) -> carry_core::Result<bool> {
        self.inner.put_if(p, d, e)
    }
    fn upload(&self, p: &str, src: &Path, mark: Option<&str>) -> carry_core::Result<()> {
        self.inner.upload(p, src, mark)
    }
    fn mark(&self, p: &str) -> carry_core::Result<Option<String>> {
        self.inner.mark(p)
    }
    fn download(&self, p: &str, w: &mut dyn std::io::Write) -> carry_core::Result<bool> {
        self.inner.download(p, w)
    }
    fn rename(&self, a: &str, b: &str) -> carry_core::Result<bool> {
        let then = self.then.lock().unwrap().take();
        if let Some(f) = then {
            f();
        }
        self.inner.rename(a, b)
    }
    fn copy(&self, a: &str, b: &str) -> carry_core::Result<bool> {
        self.inner.copy(a, b)
    }
    fn delete(&self, p: &str) -> carry_core::Result<()> {
        self.inner.delete(p)
    }
    fn list(&self, d: &str) -> carry_core::Result<Vec<(String, u64)>> {
        self.inner.list(d)
    }
}

/// A's whole run happens inside B's, between its read of state.json and its file work: whoever
/// wins, both end up with the same file, and the other copy is in the versions, once.
#[test]
fn two_runs_on_the_same_file_at_the_same_moment() {
    // (A's edit, B's edit or None for a deletion, the winner, what the versions hold)
    #[allow(clippy::type_complexity)]
    let cases: [(i64, Option<i64>, &[u8], &[&[u8]]); 3] = [
        (T1 + 5000, Some(T1 + 9000), b"B", &[b"old one", b"from A"]),
        (T1 + 9000, Some(T1 + 5000), b"from A", &[b"old one", b"B"]),
        (T1 + 5000, None, b"from A", &[b"old one"]),
    ];
    for (at_a, at_b, wins, versions) in cases {
        for encrypted in [false, true] {
            let mem = MemStorage::new(StorageKind::Nextcloud);
            let mut a = Device::new("deva");
            let mut b = Device::new("devb");
            a.key = encrypted.then(FolderKey::generate);
            b.key = a.key.clone();
            a.write("g.srm", b"old one", T1);
            a.sync(&mem);
            b.sync(&mem);
            a.write("g.srm", b"from A", at_a);
            match at_b {
                Some(t) => b.write("g.srm", b"B", t),
                None => fs::remove_file(b.path("g.srm")).unwrap(),
            }
            {
                let a = &mut a;
                let s = Between {
                    inner: &mem,
                    then: Mutex::new(Some(Box::new(|| {
                        a.sync(&mem);
                    }))),
                };
                b.sync(&s);
            }
            a.sync(&mem);
            b.sync(&mem);
            assert_eq!(a.read("g.srm").unwrap(), wins);
            assert_eq!(b.read("g.srm").unwrap(), wins);
            let layout = carry_core::layout::Layout {
                sync: SYNC,
                key: a.key.as_ref(),
            };
            let st = layout.read_state(&mem).unwrap().unwrap().0;
            let held: Vec<Vec<u8>> = st
                .versions
                .iter()
                .map(|v| {
                    let mut out = Vec::new();
                    let p = layout.version(&v.id, "g.srm");
                    let got = layout.download(&mem, &p, &mut out).unwrap();
                    assert_eq!(got, carry_core::layout::Got::Done);
                    assert_eq!(v.size, Some(out.len() as u64));
                    out
                })
                .collect();
            assert_eq!(held, versions);
        }
    }
}

#[test]
fn a_paused_run_stops_and_the_next_goes_on() {
    use std::sync::atomic::{AtomicU64, Ordering};
    let s = MemStorage::new(StorageKind::Nextcloud);
    let mut a = Device::new("deva");
    for i in 0..12 {
        a.write(&format!("f{i}.srm"), format!("{i}").as_bytes(), T1);
    }
    let done = AtomicU64::new(0);
    let seen = Mutex::new(Vec::new());
    let progress = |p: Option<Progress>| {
        if let Some(p) = p {
            done.store(p.done, Ordering::SeqCst);
            seen.lock().unwrap().push((p.done, p.total));
        }
    };
    let stop = || done.load(Ordering::SeqCst) >= 3;
    let skip = Skip::new(&Vec::<String>::new());
    let mut ctx = Ctx::new(&s, SYNC, a.dir.path(), a.id, &skip);
    ctx.now = &now;
    ctx.progress = &progress;
    ctx.stop = &stop;
    let err = run(&ctx, &a.base).unwrap_err();
    assert_eq!(err.code, Code::Cancelled);
    // the first event says how many there are before any file goes
    assert_eq!(seen.lock().unwrap()[0], (0, 12));
    assert!(s.get(&state_path(SYNC)).unwrap().is_none());
    // the next run (rechecking what was sent) finishes
    a.recheck = true;
    a.sync(&s);
    assert_eq!(state(&s).files.len(), 12);
}
