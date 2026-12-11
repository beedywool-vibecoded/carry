//! Where carryd keeps things. Everything under $HOME or $XDG_RUNTIME_DIR: Steam Deck's root is
//! read-only. `CARRY_DATA_DIR`, `CARRY_CACHE_DIR` and `CARRY_SOCKET` move them (tests, two
//! instances on one machine).

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Dirs {
    /// ~/.local/share/carry: settings, bases, sign-in tokens
    pub data: PathBuf,
    /// ~/.cache/carry: Ludusavi's list, temporary files of a move
    pub cache: PathBuf,
    /// ~/.config: where google.json may override the build's OAuth client
    pub config: PathBuf,
    pub socket: PathBuf,
    /// $XDG_DOWNLOAD_DIR: where `saveFile` writes (Downloads/Carry/<sync name>/…)
    pub downloads: PathBuf,
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn xdg(var: &str, default: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(default))
}

/// The socket both programs agree on: `$XDG_RUNTIME_DIR/carry/carryd.sock`.
pub fn socket_path() -> PathBuf {
    if let Some(s) = std::env::var_os("CARRY_SOCKET") {
        return PathBuf::from(s);
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        // without a session (rare): a per-user folder in /tmp
        .unwrap_or_else(|| std::env::temp_dir().join(format!("carry-{}", users_id())));
    runtime.join("carry").join("carryd.sock")
}

fn users_id() -> String {
    std::fs::read_to_string("/proc/self/loginuid")
        .unwrap_or_default()
        .trim()
        .to_string()
}

impl Dirs {
    pub fn from_env() -> Self {
        let env_dir = |v: &str| std::env::var_os(v).map(PathBuf::from);
        Dirs {
            data: env_dir("CARRY_DATA_DIR")
                .unwrap_or_else(|| xdg("XDG_DATA_HOME", ".local/share").join("carry")),
            cache: env_dir("CARRY_CACHE_DIR")
                .unwrap_or_else(|| xdg("XDG_CACHE_HOME", ".cache").join("carry")),
            config: xdg("XDG_CONFIG_HOME", ".config"),
            socket: socket_path(),
            downloads: carry_core::presets::Env::from_system()
                .user_dir("XDG_DOWNLOAD_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join("Downloads")),
        }
    }
}
