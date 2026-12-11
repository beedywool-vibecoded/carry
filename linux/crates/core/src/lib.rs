//! Carry's sync rules (docs/sync.md), with no network and no daemon: the merge, the models of
//! `carry.json` and `state.json`, the local scan, and the runs against any [`storage::Storage`].
//! Everything here is testable with [`storage::MemStorage`].

pub mod crypto;
pub mod error;
pub mod glob;
pub mod hash;
pub mod ids;
pub mod layout;
pub mod library;
pub mod merge;
pub mod model;
pub mod moving;
pub mod presets;
pub mod restore;
pub mod run;
pub mod scan;
pub mod storage;
pub mod throttle;

pub use error::{Code, Error, Result};

/// Milliseconds since the epoch, the unit of every time in Carry's files.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
