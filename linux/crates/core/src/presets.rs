//! presets/presets.json, built in: where each game's saves usually are on Linux, and what to skip.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PRESETS_JSON: &str = include_str!("../../../../presets/presets.json");

#[derive(Debug, Clone, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub paths: Paths,
    #[serde(default)]
    pub skip: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Paths {
    #[serde(default)]
    pub linux: Vec<String>,
}

#[derive(Deserialize)]
struct File {
    presets: Vec<Preset>,
}

/// Parsed on each use: small, and nothing stays in memory while the service idles.
pub fn all() -> Vec<Preset> {
    serde_json::from_str::<File>(PRESETS_JSON)
        .expect("presets.json is checked by the tests")
        .presets
}

pub fn find(id: &str) -> Option<Preset> {
    all().into_iter().find(|p| p.id == id)
}

/// The places `~`, `$XDG_CONFIG_HOME` and `$XDG_DATA_HOME` stand for.
#[derive(Debug, Clone)]
pub struct Env {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
}

impl Env {
    pub fn from_system() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        // the XDG spec: a relative value is invalid and must be ignored
        let xdg = |var: &str, default: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(default))
        };
        Env {
            config: xdg("XDG_CONFIG_HOME", ".config"),
            data: xdg("XDG_DATA_HOME", ".local/share"),
            home,
        }
    }

    pub fn expand(&self, p: &str) -> PathBuf {
        let (root, rest): (&Path, &str) = if p == "~" {
            (&self.home, "")
        } else if let Some(r) = p.strip_prefix("~/") {
            (&self.home, r)
        } else if let Some(r) = p.strip_prefix("$XDG_CONFIG_HOME") {
            (&self.config, r.trim_start_matches('/'))
        } else if let Some(r) = p.strip_prefix("$XDG_DATA_HOME") {
            (&self.data, r.trim_start_matches('/'))
        } else {
            return PathBuf::from(p);
        };
        if rest.is_empty() {
            root.to_path_buf()
        } else {
            root.join(rest)
        }
    }
}

/// `Detected` of web/src/lib/bridge.ts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Detected {
    pub preset: String,
    pub folder: Option<String>,
    pub blocked: bool,
}

/// Each preset with the first of its Linux folders that exists (a link to a folder counts).
pub fn detect(env: &Env) -> Vec<Detected> {
    all()
        .into_iter()
        .map(|p| Detected {
            folder: p
                .paths
                .linux
                .iter()
                .map(|c| env.expand(c))
                .find(|c| c.is_dir())
                .map(|c| c.to_string_lossy().into_owned()),
            preset: p.id,
            blocked: false,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_parse_and_expand() {
        let presets = all();
        assert!(presets.iter().any(|p| p.id == "retroarch-saves"));
        assert!(presets.iter().all(|p| !p.id.is_empty()));
        let dir = tempfile::tempdir().unwrap();
        let env = Env {
            home: dir.path().into(),
            config: dir.path().join("cfg"),
            data: dir.path().join("data"),
        };
        assert_eq!(env.expand("~/a b"), dir.path().join("a b"));
        assert_eq!(
            env.expand("$XDG_CONFIG_HOME/ppsspp"),
            dir.path().join("cfg/ppsspp")
        );
        assert_eq!(env.expand("$XDG_DATA_HOME/x"), dir.path().join("data/x"));
        // EmuDeck's saves are links to folders
        std::fs::create_dir_all(dir.path().join("real")).unwrap();
        std::fs::create_dir_all(dir.path().join("Emulation/saves/retroarch")).unwrap();
        std::os::unix::fs::symlink(
            dir.path().join("real"),
            dir.path().join("Emulation/saves/retroarch/saves"),
        )
        .unwrap();
        let found = detect(&env);
        let ra = found
            .iter()
            .find(|d| d.preset == "retroarch-saves")
            .unwrap();
        assert_eq!(
            ra.folder.as_deref(),
            Some(
                dir.path()
                    .join("Emulation/saves/retroarch/saves")
                    .to_str()
                    .unwrap()
            )
        );
        assert!(
            found
                .iter()
                .find(|d| d.preset == "ppsspp")
                .unwrap()
                .folder
                .is_none()
        );
    }
}
