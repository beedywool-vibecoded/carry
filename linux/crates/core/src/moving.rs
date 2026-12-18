//! Moving the library to another storage (docs/sync.md, "Moving to another storage"): copy
//! `Carry/` as it is, carry.json last, check every file's size, then mark the old one `moved`.

use crate::error::{Error, Result};
use crate::ids::random_id;
use crate::library;
use crate::model::{LIBRARY_PATH, Library, Moved};
use crate::run::{Progress, ProgressFn};
use crate::storage::{Storage, get_json, to_json};
use std::collections::HashMap;
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

pub fn move_library(
    from: &dyn Storage,
    to: &dyn Storage,
    device: &str,
    now: i64,
    tmp_dir: &Path,
    progress: ProgressFn,
) -> Result<()> {
    let result = move_inner(from, to, device, now, tmp_dir, progress);
    progress(None);
    result
}

fn move_inner(
    from: &dyn Storage,
    to: &dyn Storage,
    device: &str,
    now: i64,
    tmp_dir: &Path,
    progress: ProgressFn,
) -> Result<()> {
    let label = format!("Copying to {}", to.kind().label());
    let (lib, _) = get_json::<Library>(from, LIBRARY_PATH)?
        .ok_or_else(|| Error::io("There's nothing to move yet."))?;
    let files: Vec<(String, u64)> = from
        .list("")?
        .into_iter()
        .filter(|(p, _)| p != LIBRARY_PATH)
        .collect();
    let total = files.len() as u64 + 1;
    fs::create_dir_all(tmp_dir).map_err(|e| Error::local(tmp_dir, &e))?;
    let mut copied: HashMap<String, u64> = HashMap::new();
    for (i, (p, _)) in files.iter().enumerate() {
        progress(Some(Progress {
            label: label.clone(),
            done: i as u64,
            total,
            id: None,
        }));
        let tmp = tmp_dir.join(format!(".carry-move-{}.tmp", random_id(8)));
        let result = (|| {
            let file = fs::File::create(&tmp).map_err(|e| Error::local(&tmp, &e))?;
            let mut w = BufWriter::new(file);
            if !from.download(p, &mut w)? {
                // deleted meanwhile (a pruned version): nothing to copy
                return Ok(None);
            }
            w.flush().map_err(|e| Error::local(&tmp, &e))?;
            drop(w);
            let size = fs::metadata(&tmp)
                .map_err(|e| Error::local(&tmp, &e))?
                .len();
            // marks don't move: they only spare re-sending after a cut-off run
            to.upload(p, &tmp, None)?;
            Ok(Some(size))
        })();
        let _ = fs::remove_file(&tmp);
        if let Some(size) = result? {
            copied.insert(p.clone(), size);
        }
    }
    let there: HashMap<String, u64> = to.list("")?.into_iter().collect();
    if copied.iter().any(|(p, size)| there.get(p) != Some(size)) {
        return Err(Error::io("A file didn't copy right. Try again."));
    }
    // carry.json last: a device that finds it on the new storage finds everything else there too
    let mut new_lib = lib;
    new_lib.moved = None;
    let existing = to.get(LIBRARY_PATH)?.map(|(_, tag)| tag);
    if !to.put_if(LIBRARY_PATH, &to_json(&new_lib), existing.as_deref())? {
        return Err(Error::busy(
            "Another device is using that storage. Try again.",
        ));
    }
    progress(Some(Progress {
        label,
        done: total,
        total,
        id: None,
    }));
    library::update(from, |l| {
        l.moved = Some(Moved {
            to: to.kind(),
            at: now,
            by: device.to_string(),
            extra: Default::default(),
        });
        true
    })?;
    Ok(())
}
