//! carry.json: read it, change it with a conditional write (two devices may add syncs at once).

use crate::error::{Error, Result};
use crate::model::{LIBRARY_PATH, Library};
use crate::storage::{Storage, get_json, to_json};

/// The library, or a new empty one when the storage has none yet, with its tag.
pub fn read(s: &dyn Storage) -> Result<(Library, Option<String>)> {
    Ok(match get_json::<Library>(s, LIBRARY_PATH)? {
        Some((lib, tag)) => (lib, Some(tag)),
        None => (Library::default(), None),
    })
}

/// Applies `change` (which says whether it changed anything) and writes the library only if
/// nobody wrote it meanwhile, else again from the new one.
pub fn update(s: &dyn Storage, mut change: impl FnMut(&mut Library) -> bool) -> Result<Library> {
    for _ in 0..crate::run::ATTEMPTS {
        let (mut lib, tag) = read(s)?;
        if !change(&mut lib) {
            return Ok(lib);
        }
        if s.put_if(LIBRARY_PATH, &to_json(&lib), tag.as_deref())? {
            return Ok(lib);
        }
    }
    Err(Error::busy(
        "Another device kept changing the library. Try again in a moment.",
    ))
}
