//! carryd: Carry's background service on Linux and Steam Deck (docs/bridge.md). A systemd user
//! unit starts it at login (also in Game Mode). It owns the storage connection, the watchers and
//! the runs, and answers the app over `$XDG_RUNTIME_DIR/carry/carryd.sock`.

mod config;
mod daemon;
mod desktop;
mod gates;
mod google;
mod paths;
mod pcgames;
mod scheduler;
mod server;

use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::Arc;

fn main() {
    if std::env::args().any(|a| a == "--version") {
        println!("carryd {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let dirs = paths::Dirs::from_env();
    if let Err(e) = std::fs::create_dir_all(&dirs.data)
        .and_then(|_| std::fs::set_permissions(&dirs.data, std::fs::Permissions::from_mode(0o700)))
    {
        eprintln!("carryd: can't use {}: {e}", dirs.data.display());
        std::process::exit(1);
    }
    let listener = match bind(&dirs.socket) {
        Ok(Some(l)) => l,
        Ok(None) => {
            eprintln!("carryd is already running.");
            return;
        }
        Err(e) => {
            eprintln!("carryd: can't open {}: {e}", dirs.socket.display());
            std::process::exit(1);
        }
    };
    let clients = Arc::new(server::Clients::default());
    let daemon = Arc::new(daemon::Daemon::new(dirs, clients.clone()));
    let (tx, rx) = std::sync::mpsc::channel();
    *daemon.sched.lock().unwrap() = Some(tx.clone());
    desktop::watch_system(tx.clone());
    let d = daemon.clone();
    std::thread::Builder::new()
        .name("scheduler".into())
        .stack_size(256 * 1024)
        .spawn(move || scheduler::run(d, tx, rx))
        .expect("thread");
    server::serve(listener, daemon, clients);
}

/// The socket in a 0700 folder. `None`: another carryd answers on it already.
fn bind(path: &std::path::Path) -> std::io::Result<Option<UnixListener>> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Ok(None);
        }
        // left by a carryd that didn't exit cleanly
        std::fs::remove_file(path)?;
    }
    let l = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(Some(l))
}
