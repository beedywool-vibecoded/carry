//! What a storage must do for Carry, with paths relative to its `Carry/` folder
//! (`carry.json`, `syncs/<id>/…`). Google Drive and Nextcloud implement it in carry-storage;
//! [`MemStorage`] is the in-memory one for tests.

use crate::error::{Error, Result};
use crate::model::StorageKind;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Mutex;

pub trait Storage: Send + Sync {
    fn kind(&self) -> StorageKind;

    /// A small file whole (carry.json, state.json) and a tag that changes at every write
    /// (Nextcloud's ETag, Drive's `version`). `None`: the file isn't there.
    fn get(&self, path: &str) -> Result<Option<(Vec<u8>, String)>>;

    /// Only the version of a file, without its content: the first line of the tag `get` gives
    /// (Drive's `version`, Nextcloud's ETag). `None`: the file isn't there. The light check of
    /// docs/sync.md ("Catch-ups") compares it with what this device saw at its last run.
    fn version(&self, path: &str) -> Result<Option<String>>;

    /// Writes a small file only if its tag is still `expected` (`None`: only if it isn't there).
    /// `Ok(false)`: someone wrote it meanwhile, nothing was written.
    fn put_if(&self, path: &str, data: &[u8], expected: Option<&str>) -> Result<bool>;

    /// Writes a file from the disk, creating the folders it needs, replacing what was there.
    /// `mark` is kept with the file (Nextcloud's checksum, Drive's appProperties) and moves with
    /// it: [`Storage::mark`] tells later whether the file there is already this content, so a run
    /// cut off between its uploads and its state.json write doesn't upload again.
    fn upload(&self, path: &str, src: &Path, mark: Option<&str>) -> Result<()>;

    /// The `mark` the file was uploaded with. `None`: no file, or no mark.
    fn mark(&self, path: &str) -> Result<Option<String>>;

    /// Streams a file into `dst`. `Ok(false)`: the file isn't there.
    fn download(&self, path: &str, dst: &mut dyn Write) -> Result<bool>;

    /// Moves a file, creating the folders the target needs, replacing the target if any.
    /// `Ok(false)`: the file isn't there (nothing moved).
    fn rename(&self, from: &str, to: &str) -> Result<bool>;

    /// Copies a file on the storage itself (no download), replacing the target if any.
    /// `Ok(false)`: the file isn't there.
    fn copy(&self, from: &str, to: &str) -> Result<bool>;

    /// Deletes a file or a folder with everything in it. Absent is fine.
    fn delete(&self, path: &str) -> Result<()>;

    /// Every file under `dir` ("" for all of `Carry/`), recursively: (path from `Carry/`, size).
    fn list(&self, dir: &str) -> Result<Vec<(String, u64)>>;
}

/// A storage in memory, for tests. `before_put` runs before each conditional write, so a test can
/// play another device writing at the wrong moment.
pub struct MemStorage {
    kind: StorageKind,
    files: Mutex<BTreeMap<String, (Vec<u8>, u64)>>,
    counter: Mutex<u64>,
    marks: Mutex<BTreeMap<String, String>>,
    /// Uploads so far (tests count them).
    pub uploads: Mutex<usize>,
    #[allow(clippy::type_complexity)]
    pub before_put: Mutex<Option<Box<dyn FnMut(&MemStorage, &str) + Send>>>,
}

impl MemStorage {
    pub fn new(kind: StorageKind) -> Self {
        MemStorage {
            kind,
            files: Mutex::new(BTreeMap::new()),
            counter: Mutex::new(0),
            marks: Mutex::new(BTreeMap::new()),
            uploads: Mutex::new(0),
            before_put: Mutex::new(None),
        }
    }

    fn tag(&self) -> u64 {
        let mut c = self.counter.lock().unwrap();
        *c += 1;
        *c
    }

    /// Writes without any check (tests set up the storage with it).
    pub fn set(&self, path: &str, data: &[u8]) {
        self.marks.lock().unwrap().remove(path);
        let t = self.tag();
        self.files
            .lock()
            .unwrap()
            .insert(path.to_string(), (data.to_vec(), t));
    }

    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path).map(|f| f.0.clone())
    }

    pub fn paths(&self) -> Vec<String> {
        self.files.lock().unwrap().keys().cloned().collect()
    }
}

impl Storage for MemStorage {
    fn kind(&self) -> StorageKind {
        self.kind
    }

    fn get(&self, path: &str) -> Result<Option<(Vec<u8>, String)>> {
        Ok(self
            .files
            .lock()
            .unwrap()
            .get(path)
            .map(|(d, t)| (d.clone(), t.to_string())))
    }

    fn version(&self, path: &str) -> Result<Option<String>> {
        Ok(self.get(path)?.map(|(_, t)| t))
    }

    fn put_if(&self, path: &str, data: &[u8], expected: Option<&str>) -> Result<bool> {
        let hook = self.before_put.lock().unwrap().take();
        if let Some(mut f) = hook {
            f(self, path);
            *self.before_put.lock().unwrap() = Some(f);
        }
        let current = self
            .files
            .lock()
            .unwrap()
            .get(path)
            .map(|(_, t)| t.to_string());
        if current.as_deref() != expected {
            return Ok(false);
        }
        self.set(path, data);
        Ok(true)
    }

    fn upload(&self, path: &str, src: &Path, mark: Option<&str>) -> Result<()> {
        let mut data = Vec::new();
        std::fs::File::open(src)
            .and_then(|mut f| f.read_to_end(&mut data))
            .map_err(|e| Error::local(src, &e))?;
        self.set(path, &data);
        if let Some(m) = mark {
            self.marks.lock().unwrap().insert(path.into(), m.into());
        }
        *self.uploads.lock().unwrap() += 1;
        Ok(())
    }

    fn mark(&self, path: &str) -> Result<Option<String>> {
        Ok(self.marks.lock().unwrap().get(path).cloned())
    }

    fn download(&self, path: &str, dst: &mut dyn Write) -> Result<bool> {
        let Some(data) = self.read(path) else {
            return Ok(false);
        };
        dst.write_all(&data)
            .map_err(|e| Error::local(Path::new(path), &e))?;
        Ok(true)
    }

    fn rename(&self, from: &str, to: &str) -> Result<bool> {
        let mut files = self.files.lock().unwrap();
        let Some(f) = files.remove(from) else {
            return Ok(false);
        };
        files.insert(to.to_string(), f);
        let mut marks = self.marks.lock().unwrap();
        match marks.remove(from) {
            Some(m) => marks.insert(to.into(), m),
            None => marks.remove(to),
        };
        Ok(true)
    }

    fn copy(&self, from: &str, to: &str) -> Result<bool> {
        let Some(data) = self.read(from) else {
            return Ok(false);
        };
        self.set(to, &data);
        Ok(true)
    }

    fn delete(&self, path: &str) -> Result<()> {
        let prefix = format!("{path}/");
        self.files
            .lock()
            .unwrap()
            .retain(|k, _| k != path && !k.starts_with(&prefix));
        self.marks
            .lock()
            .unwrap()
            .retain(|k, _| k != path && !k.starts_with(&prefix));
        Ok(())
    }

    fn list(&self, dir: &str) -> Result<Vec<(String, u64)>> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        Ok(self
            .files
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.starts_with(&prefix))
            .map(|(k, (d, _))| (k.clone(), d.len() as u64))
            .collect())
    }
}

/// Reads a JSON file with its tag; `None` when absent.
pub fn get_json<T: serde::de::DeserializeOwned>(
    s: &dyn Storage,
    path: &str,
) -> Result<Option<(T, String)>> {
    match s.get(path)? {
        None => Ok(None),
        Some((data, tag)) => {
            let v = serde_json::from_slice(&data).map_err(|e| {
                eprintln!("carry: {path}: {e}");
                Error::io("A file on the storage is damaged.")
            })?;
            Ok(Some((v, tag)))
        }
    }
}

/// JSON as written on the storage: pretty, so a person can read it in Drive or Nextcloud.
pub fn to_json<T: serde::Serialize>(v: &T) -> Vec<u8> {
    serde_json::to_vec_pretty(v).expect("serializable")
}

/// The part of a tag that `Storage::version` gives (its first line).
pub fn tag_version(tag: &str) -> &str {
    tag.split('\n').next().unwrap_or(tag)
}
