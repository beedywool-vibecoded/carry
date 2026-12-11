//! presets/presets.json, built in: where each game's saves usually are on Linux, and what to skip.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PRESETS_JSON: &str = include_str!("../../../../presets/presets.json");

#[derive(Debug, Clone, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    /// '' for game saves (format 1 has none), `files`, `marker` or `ludusavi`.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub paths: Paths,
    /// `kind: "marker"`: what a folder holds to be found, and where to look.
    #[serde(default)]
    pub marker: String,
    #[serde(default)]
    pub roots: Paths,
    /// The apps that write the folder: a sync waits while one is open (docs/options.md §4).
    #[serde(default)]
    pub apps: Paths,
    #[serde(default)]
    pub skip: Vec<String>,
}

/// A list per platform; only Linux's is read here.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Paths {
    #[serde(default)]
    pub linux: Vec<String>,
}

#[derive(Deserialize)]
struct File {
    /// 1 or 2 (format 2 adds group, apps, files and marker kinds: docs/options.md §6)
    #[serde(default)]
    format: u32,
    presets: Vec<Preset>,
}

/// Parsed on each use: small, and nothing stays in memory while the service idles.
pub fn all() -> Vec<Preset> {
    parse(PRESETS_JSON)
}

fn parse(text: &str) -> Vec<Preset> {
    let f = serde_json::from_str::<File>(text).expect("presets.json is checked by the tests");
    debug_assert!(f.format <= 2);
    f.presets
}

pub fn find(id: &str) -> Option<Preset> {
    all().into_iter().find(|p| p.id == id)
}

/// The places the placeholders stand for: `~`, `$XDG_CONFIG_HOME`, `$XDG_DATA_HOME` and the user
/// folders of ~/.config/user-dirs.dirs (`$XDG_DOCUMENTS_DIR`…).
#[derive(Debug, Clone)]
pub struct Env {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    /// `XDG_DOCUMENTS_DIR` → its folder, as user-dirs.dirs says (missing ones: English names).
    pub user_dirs: Vec<(String, PathBuf)>,
}

/// The user folders presets use, with the English name when user-dirs.dirs doesn't say.
const USER_DIRS: &[(&str, &str)] = &[
    ("XDG_DOCUMENTS_DIR", "Documents"),
    ("XDG_PICTURES_DIR", "Pictures"),
    ("XDG_DOWNLOAD_DIR", "Downloads"),
    ("XDG_MUSIC_DIR", "Music"),
];

/// Reads user-dirs.dirs (`XDG_DOCUMENTS_DIR="$HOME/Dokumente"`), only what presets use.
pub fn user_dirs(home: &Path, text: &str) -> Vec<(String, PathBuf)> {
    USER_DIRS
        .iter()
        .map(|(var, english)| {
            let found = text.lines().find_map(|l| {
                let v = l.trim().strip_prefix(var)?.trim_start().strip_prefix('=')?;
                let v = v.trim().trim_matches('"');
                let p = if let Some(r) = v.strip_prefix("$HOME") {
                    home.join(r.trim_start_matches('/'))
                } else {
                    PathBuf::from(v)
                };
                // "$HOME/" alone means the folder is disabled: no folder
                (p.is_absolute() && p != home).then_some(p)
            });
            (var.to_string(), found.unwrap_or_else(|| home.join(english)))
        })
        .collect()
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
        let config = xdg("XDG_CONFIG_HOME", ".config");
        let text = std::fs::read_to_string(config.join("user-dirs.dirs")).unwrap_or_default();
        Env {
            user_dirs: user_dirs(&home, &text),
            data: xdg("XDG_DATA_HOME", ".local/share"),
            config,
            home,
        }
    }

    /// A place for tests: everything under `home`, English user folders.
    pub fn at(home: &Path) -> Self {
        Env {
            user_dirs: user_dirs(home, ""),
            config: home.join(".config"),
            data: home.join(".local/share"),
            home: home.to_path_buf(),
        }
    }

    /// The user folder a variable names (`XDG_DOWNLOAD_DIR`).
    pub fn user_dir(&self, var: &str) -> Option<&Path> {
        self.user_dirs
            .iter()
            .find(|(v, _)| v == var)
            .map(|(_, p)| p.as_path())
    }

    pub fn expand(&self, p: &str) -> PathBuf {
        let mut roots: Vec<(&str, &Path)> = vec![
            ("$XDG_CONFIG_HOME", &self.config),
            ("$XDG_DATA_HOME", &self.data),
        ];
        let vars: Vec<(String, &Path)> = self
            .user_dirs
            .iter()
            .map(|(v, p)| (format!("${v}"), p.as_path()))
            .collect();
        roots.extend(vars.iter().map(|(v, p)| (v.as_str(), *p)));
        let (root, rest): (&Path, &str) = if p == "~" {
            (&self.home, "")
        } else if let Some(r) = p.strip_prefix("~/") {
            (&self.home, r)
        } else if let Some((root, r)) = roots.iter().find_map(|(v, root)| {
            let r = p.strip_prefix(v)?;
            (r.is_empty() || r.starts_with('/')).then_some((*root, r))
        }) {
            (root, r.trim_start_matches('/'))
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
    /// Marker presets: the other folders found, so the UI can offer them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<String>,
}

/// How deep under a root a marker is looked for, and how many folders at most (a big home must
/// not make the Add dialog wait).
const MARKER_DEPTH: usize = 3;
const MARKER_VISITS: usize = 4000;

/// The folders under `roots` (themselves included, depth ≤ 3) that hold `marker`, in the roots'
/// order then breadth first by name. Hidden folders and links aren't entered; a found folder
/// isn't searched further (a vault inside a vault is the same vault).
pub fn find_marked(roots: &[PathBuf], marker: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut visits = 0;
    for root in roots {
        let mut level = vec![root.clone()];
        for depth in 0..=MARKER_DEPTH {
            let mut next = Vec::new();
            for dir in level {
                visits += 1;
                if visits > MARKER_VISITS {
                    return found;
                }
                if dir.join(marker).exists() {
                    if !found.contains(&dir) {
                        found.push(dir);
                    }
                    continue;
                }
                if depth == MARKER_DEPTH {
                    continue;
                }
                let Ok(rd) = std::fs::read_dir(&dir) else {
                    continue;
                };
                let mut subs: Vec<PathBuf> = rd
                    .flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                    .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
                    .map(|e| e.path())
                    .collect();
                subs.sort();
                next.extend(subs);
            }
            level = next;
        }
    }
    found
}

/// Each preset with the first of its Linux folders that exists (a link to a folder counts);
/// marker presets with every folder found.
pub fn detect(env: &Env) -> Vec<Detected> {
    let text = |p: PathBuf| p.to_string_lossy().into_owned();
    all()
        .into_iter()
        .map(|p| {
            let (folder, others) = if p.kind == "marker" && !p.marker.is_empty() {
                let roots: Vec<PathBuf> = p
                    .roots
                    .linux
                    .iter()
                    .map(|r| env.expand(r))
                    .filter(|r| r.is_dir())
                    .collect();
                let mut all = find_marked(&roots, &p.marker).into_iter().map(text);
                (all.next(), all.collect())
            } else {
                let folder = p
                    .paths
                    .linux
                    .iter()
                    .map(|c| env.expand(c))
                    .find(|c| c.is_dir())
                    .map(text);
                (folder, Vec::new())
            };
            Detected {
                folder,
                others,
                preset: p.id,
                blocked: false,
            }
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
            user_dirs: user_dirs(dir.path(), ""),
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

    #[test]
    fn format_2_and_user_dirs() {
        let presets = all();
        let obsidian = presets.iter().find(|p| p.id == "obsidian").unwrap();
        assert_eq!(
            (obsidian.kind.as_str(), obsidian.marker.as_str()),
            ("marker", ".obsidian")
        );
        assert!(!obsidian.roots.linux.is_empty());
        let ppsspp = presets.iter().find(|p| p.id == "ppsspp").unwrap();
        assert!(!ppsspp.apps.linux.is_empty());
        // format 1 still reads
        let old = parse(
            r#"{"format":1,"presets":[{"id":"x","name":"X","paths":{"linux":["~/x"]},"skip":[]}]}"#,
        );
        assert_eq!((old[0].kind.as_str(), old[0].paths.linux.len()), ("", 1));

        let home = Path::new("/home/ana");
        let dirs = user_dirs(
            home,
            "# comment\nXDG_DOCUMENTS_DIR=\"$HOME/Dokumente\"\nXDG_MUSIC_DIR=\"/srv/music\"\nXDG_DOWNLOAD_DIR=\"$HOME/\"\n",
        );
        let env = Env {
            home: home.into(),
            config: home.join(".config"),
            data: home.join(".local/share"),
            user_dirs: dirs,
        };
        assert_eq!(env.expand("$XDG_DOCUMENTS_DIR"), home.join("Dokumente"));
        assert_eq!(
            env.expand("$XDG_DOCUMENTS_DIR/markor"),
            home.join("Dokumente/markor")
        );
        assert_eq!(env.expand("$XDG_MUSIC_DIR"), Path::new("/srv/music"));
        assert_eq!(
            env.expand("$XDG_PICTURES_DIR/Camera"),
            home.join("Pictures/Camera")
        );
        assert_eq!(env.expand("$XDG_DOWNLOAD_DIR"), home.join("Downloads"));
        assert_eq!(
            env.expand("$XDG_DOCUMENTS_DIRX"),
            Path::new("$XDG_DOCUMENTS_DIRX")
        );
    }

    #[test]
    fn markers_are_found_three_deep() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let mk = |p: &str| std::fs::create_dir_all(home.join(p)).unwrap();
        mk("Documents/Work vault/.obsidian");
        mk("Documents/a/b/Deep/.obsidian");
        mk("Documents/a/b/c/TooDeep/.obsidian");
        mk("Obsidian/Notes/.obsidian");
        mk("Obsidian/Notes/inner/.obsidian");
        mk(".hidden/v/.obsidian");
        mk("graph/logseq");
        std::fs::write(home.join("graph/logseq/config.edn"), "{}").unwrap();
        let env = Env::at(home);
        let found = detect(&env);
        let o = found.iter().find(|d| d.preset == "obsidian").unwrap();
        let docs = home.join("Documents");
        assert_eq!(
            o.folder.as_deref(),
            Some(docs.join("Work vault").to_str().unwrap())
        );
        assert_eq!(
            o.others,
            vec![
                docs.join("a/b/Deep").to_string_lossy().into_owned(),
                home.join("Obsidian/Notes").to_string_lossy().into_owned(),
            ]
        );
        let l = found.iter().find(|d| d.preset == "logseq").unwrap();
        assert_eq!(
            l.folder.as_deref(),
            Some(home.join("graph").to_str().unwrap())
        );
        let json =
            serde_json::to_value(found.iter().find(|d| d.preset == "ppsspp").unwrap()).unwrap();
        assert!(json.get("others").is_none());
    }
}
