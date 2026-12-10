//! The folder as it is now: path → (hash, size, modified). A file's hash is only computed when its
//! size or modification time differ from the base (docs/sync.md: cheap at every run).

use crate::error::{Error, Result};
use crate::glob::Skip;
use crate::model::{FileEntry, Files};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn system_time(ms: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64)
}

/// The folder must exist: a missing folder must not read as "every file was deleted".
pub fn check_folder(root: &Path) -> Result<()> {
    match fs::metadata(root) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(Error::access("This folder is gone. Pick it again.")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(Error::access("This folder is gone. Pick it again."))
        }
        Err(e) => Err(Error::local(root, &e)),
    }
}

/// Scans `root` (a symbolic link to a folder is followed: EmuDeck's saves are links), never
/// following links inside it.
pub fn scan(root: &Path, skip: &Skip, base: &Files) -> Result<Files> {
    check_folder(root)?;
    let mut out = Files::new();
    walk(root, "", skip, base, &mut out)?;
    Ok(out)
}

fn walk(dir: &Path, rel: &str, skip: &Skip, base: &Files, out: &mut Files) -> Result<()> {
    let entries = fs::read_dir(dir).map_err(|e| Error::local(dir, &e))?;
    for entry in entries {
        let entry = entry.map_err(|e| Error::local(dir, &e))?;
        let Some(name) = entry.file_name().to_str().map(String::from) else {
            // A name that isn't UTF-8 can't be a key in state.json: left alone
            continue;
        };
        let path = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let ft = entry
            .file_type()
            .map_err(|e| Error::local(&entry.path(), &e))?;
        if ft.is_dir() {
            if !skip.matches_dir(&path) {
                walk(&entry.path(), &path, skip, base, out)?;
            }
        } else if ft.is_file() {
            if skip.matches(&path) {
                continue;
            }
            let full = entry.path();
            let meta = match entry.metadata() {
                Ok(m) => m,
                // gone between the listing and now: it'll be seen as removed next time
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(Error::local(&full, &e)),
            };
            let size = meta.len();
            let modified = mtime_ms(&meta);
            let hash = match base.get(&path) {
                Some(b) if !b.deleted && b.size == size && b.modified == modified => b.hash.clone(),
                _ => match fs::File::open(&full).and_then(crate::hash::reader) {
                    Ok((h, _)) => h,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(Error::local(&full, &e)),
                },
            };
            out.insert(path, FileEntry::new(hash, size, modified));
        }
        // symbolic links, sockets and the like inside the folder are never synced
    }
    Ok(())
}

/// The file's (size, modified) now, to see whether it changed since the scan.
pub fn stat(path: &Path) -> Option<(u64, i64)> {
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| (m.len(), mtime_ms(&m)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_and_reuses_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("SNES")).unwrap();
        fs::write(root.join("SNES/a.srm"), b"test").unwrap();
        fs::write(root.join("x.tmp"), b"skip").unwrap();
        fs::write(root.join(".carry-1.tmp"), b"skip").unwrap();
        std::os::unix::fs::symlink(root.join("SNES"), root.join("link")).unwrap();
        let files = scan(root, &Skip::new::<&str>(&[]), &Files::new()).unwrap();
        assert_eq!(files.keys().collect::<Vec<_>>(), vec!["SNES/a.srm"]);
        let e = &files["SNES/a.srm"];
        assert_eq!(
            e.hash,
            "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08"
        );
        // same size and time as the base: the base's hash is trusted
        let mut base = files.clone();
        base.get_mut("SNES/a.srm").unwrap().hash = "cached".into();
        let again = scan(root, &Skip::new::<&str>(&[]), &base).unwrap();
        assert_eq!(again["SNES/a.srm"].hash, "cached");
    }

    #[test]
    fn follows_a_linked_root() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("real")).unwrap();
        fs::write(dir.path().join("real/s"), b"1").unwrap();
        std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
        let files = scan(&dir.path().join("link"), &Skip::default(), &Files::new()).unwrap();
        assert!(files.contains_key("s"));
        assert!(scan(&dir.path().join("nope"), &Skip::default(), &Files::new()).is_err());
    }
}
