//! Carry's storages (docs/sync.md, "On the storage"): Google Drive (REST v3, scope `drive.file`)
//! and Nextcloud (WebDAV, Login Flow v2). Blocking HTTP with ureq: carryd runs one sync at a time
//! on its own thread, so an async runtime would only add memory.

pub mod drive;
pub mod http;
pub mod nextcloud;

pub use drive::{Drive, DriveAccount, Endpoints, OAuthClient};
pub use nextcloud::{Nextcloud, NextcloudAccount};
