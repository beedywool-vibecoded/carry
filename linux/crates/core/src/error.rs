//! Errors carry a code the UI acts on and a message written for people (docs/bridge.md).

use serde::Serialize;
use std::fmt;

/// `ErrorCode` of web/src/lib/bridge.ts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Code {
    Auth,
    Offline,
    Space,
    Access,
    Busy,
    Cancelled,
    /// An encrypted sync needs its passphrase, or it was wrong (docs/options.md §7).
    Locked,
    Io,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Error {
    pub code: Code,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Error {
            code,
            message: message.into(),
        }
    }
    pub fn io(message: impl Into<String>) -> Self {
        Self::new(Code::Io, message)
    }
    pub fn access(message: impl Into<String>) -> Self {
        Self::new(Code::Access, message)
    }
    pub fn busy(message: impl Into<String>) -> Self {
        Self::new(Code::Busy, message)
    }
    pub fn locked(message: impl Into<String>) -> Self {
        Self::new(Code::Locked, message)
    }
    pub fn cancelled(message: impl Into<String>) -> Self {
        Self::new(Code::Cancelled, message)
    }
    /// A local file error, worded for people; the detail only goes to the log.
    pub fn local(what: &std::path::Path, e: &std::io::Error) -> Self {
        eprintln!("carry: {}: {e}", what.display());
        match e.kind() {
            std::io::ErrorKind::PermissionDenied => {
                Self::access("Can't read this folder. Check its permissions.")
            }
            std::io::ErrorKind::StorageFull => {
                Self::new(Code::Space, "No space left on this device.")
            }
            _ => Self::io("Can't read or write a file in this folder."),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
