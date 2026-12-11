//! Where a sync's files are on the storage, and how they are read and written there: plain
//! (docs/sync.md), or encrypted (docs/options.md §7: hidden names, sealed blobs, sealed state.json).
//! Runs, restores and browsing all go through it, so the merge never sees the difference.

use crate::crypto::{FolderKey, Opener, Sealer};
use crate::error::{Error, Result};
use crate::ids::random_id;
use crate::model::{State, file_path, state_path, version_path};
use crate::storage::{Storage, to_json};
use std::fs;
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;

#[derive(Clone, Copy)]
pub struct Layout<'a> {
    pub sync: &'a str,
    pub key: Option<&'a FolderKey>,
}

/// How a download went.
#[derive(Debug, PartialEq, Eq)]
pub enum Got {
    Done,
    /// No file there.
    Missing,
    /// Encrypted and not whole, or not sealed with this key.
    Bad,
}

fn damaged() -> Error {
    Error::io("A file on the storage is damaged.")
}

impl<'a> Layout<'a> {
    pub fn plain(sync: &'a str) -> Self {
        Layout { sync, key: None }
    }

    fn name(&self, path: &str) -> String {
        match self.key {
            Some(k) => k.stored_name(path),
            None => path.to_string(),
        }
    }

    pub fn file(&self, path: &str) -> String {
        file_path(self.sync, &self.name(path))
    }

    pub fn version(&self, version: &str, path: &str) -> String {
        version_path(self.sync, version, &self.name(path))
    }

    pub fn state(&self) -> String {
        state_path(self.sync)
    }

    /// The mark an upload of content `hash` carries: the hash itself, or for an encrypted sync a
    /// keyed one (a plain hash would let the storage recognise known files).
    pub fn mark(&self, hash: &str) -> String {
        match self.key {
            Some(k) => format!("CARRY:{}", &k.stored_name(&format!("sha256:{hash}"))[3..]),
            None => format!("SHA256:{hash}"),
        }
    }

    /// state.json and its tag; `None` when the sync has none yet.
    pub fn read_state(&self, s: &dyn Storage) -> Result<Option<(State, String)>> {
        let Some((data, tag)) = s.get(&self.state())? else {
            return Ok(None);
        };
        let data = match self.key {
            Some(k) => k.open(&data).ok_or_else(|| {
                eprintln!("carry: {}: can't open state.json", self.sync);
                damaged()
            })?,
            None => data,
        };
        let st = serde_json::from_slice(&data).map_err(|e| {
            eprintln!("carry: {}: {e}", self.state());
            damaged()
        })?;
        Ok(Some((st, tag)))
    }

    /// A conditional write of state.json (see [`Storage::put_if`]).
    pub fn write_state(&self, s: &dyn Storage, st: &State, expected: Option<&str>) -> Result<bool> {
        let json = to_json(st);
        let data = match self.key {
            Some(k) => k.seal(&json),
            None => json,
        };
        s.put_if(&self.state(), &data, expected)
    }

    /// Sends a local file to `dst` (from [`Layout::file`] or [`Layout::version`]). Encrypted, it
    /// is sealed first into a temporary file beside the source (same disk, skipped by every scan),
    /// or in the system's temporary folder when the folder can't be written.
    pub fn upload(&self, s: &dyn Storage, dst: &str, src: &Path, hash: &str) -> Result<()> {
        let mark = self.mark(hash);
        let Some(k) = self.key else {
            return s.upload(dst, src, Some(&mark));
        };
        let name = format!(".carry-{}.tmp", random_id(8));
        let beside = src.parent().map(|d| d.join(&name));
        let (tmp, file) = match beside.as_ref().map(|t| (t, fs::File::create(t))) {
            Some((t, Ok(f))) => (t.clone(), f),
            _ => {
                let t = std::env::temp_dir().join(&name);
                let f = fs::File::create(&t).map_err(|e| Error::local(&t, &e))?;
                (t, f)
            }
        };
        let result = (|| {
            let mut input = BufReader::new(fs::File::open(src).map_err(|e| Error::local(src, &e))?);
            let mut sealer =
                Sealer::new(k, BufWriter::new(file)).map_err(|e| Error::local(&tmp, &e))?;
            std::io::copy(&mut input, &mut sealer).map_err(|e| Error::local(src, &e))?;
            sealer
                .finish()
                .and_then(|w| w.into_inner().map_err(|e| e.into_error()))
                .map_err(|e| Error::local(&tmp, &e))?;
            s.upload(dst, &tmp, Some(&mark))
        })();
        let _ = fs::remove_file(&tmp);
        result
    }

    /// Streams a file from the storage into `w`, opened on the way when encrypted.
    pub fn download(&self, s: &dyn Storage, src: &str, w: &mut dyn Write) -> Result<Got> {
        let Some(k) = self.key else {
            return Ok(if s.download(src, w)? {
                Got::Done
            } else {
                Got::Missing
            });
        };
        let mut opener = Opener::new(k, w);
        if !s.download(src, &mut opener)? {
            return Ok(Got::Missing);
        }
        match opener.finish() {
            Ok(Some(_)) => Ok(Got::Done),
            Ok(None) => Ok(Got::Bad),
            Err(e) => Err(Error::local(Path::new(src), &e)),
        }
    }

    /// Whether the file at `dst` already holds content `hash` (uploaded with its mark).
    pub fn holds(&self, s: &dyn Storage, dst: &str, hash: &str) -> Result<bool> {
        Ok(s.mark(dst)?.as_deref() == Some(self.mark(hash).as_str()))
    }
}
