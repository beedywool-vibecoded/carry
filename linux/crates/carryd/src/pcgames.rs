//! `searchPcGames`: Steam and PC games from Ludusavi's manifest. The 15+ MB YAML is downloaded on
//! the first search (then weekly) into ~/.cache/carry, read line by line once into a small index
//! file (name, Steam id, install folders, save paths for Linux and Windows), and deleted. A search
//! reads the index from the disk: nothing stays in memory while carryd idles.

use carry_core::presets::Env;
use carry_core::{Code, Error, Result};
use serde::Serialize;
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/mtkennerly/ludusavi-manifest/master/data/manifest.yaml";
const INDEX: &str = "ludusavi-index.tsv";
const REFRESH: Duration = Duration::from_secs(7 * 86_400);
const MAX_RESULTS: usize = 30;
/// Names matched before resolving folders on the disk (each costs a few stats).
const MAX_CANDIDATES: usize = 300;

/// `PcGame` of web/src/lib/bridge.ts.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PcGame {
    pub name: String,
    pub folder: Option<String>,
}

/// One game of the index.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Game {
    pub name: String,
    pub steam: Option<u64>,
    pub install_dirs: Vec<String>,
    /// (platform, path): 'L' Linux, 'W' Windows (Proton), 'A' either
    pub saves: Vec<(char, String)>,
}

impl Game {
    fn to_line(&self) -> String {
        let clean = |s: &str| s.replace(['\t', '\n', '\x1f'], " ");
        format!(
            "{}\t{}\t{}\t{}\n",
            clean(&self.name),
            self.steam.map(|s| s.to_string()).unwrap_or_default(),
            self.install_dirs
                .iter()
                .map(|d| clean(d))
                .collect::<Vec<_>>()
                .join("\x1f"),
            self.saves
                .iter()
                .map(|(p, s)| format!("{p}{}", clean(s)))
                .collect::<Vec<_>>()
                .join("\x1f")
        )
    }

    fn from_line(line: &str) -> Option<Game> {
        let mut it = line.split('\t');
        let name = it.next()?.to_string();
        let steam = it.next()?.parse().ok();
        let split = |s: Option<&str>| -> Vec<String> {
            s.unwrap_or("")
                .split('\x1f')
                .filter(|x| !x.is_empty())
                .map(String::from)
                .collect()
        };
        let install_dirs = split(it.next());
        let saves = split(it.next())
            .into_iter()
            .filter_map(|s| {
                let mut c = s.chars();
                let p = c.next()?;
                Some((p, c.as_str().to_string()))
            })
            .collect();
        Some(Game {
            name,
            steam,
            install_dirs,
            saves,
        })
    }
}

/// A YAML key as Ludusavi writes it: plain, 'single' or "double" quoted, then `:`.
fn parse_key(s: &str) -> Option<String> {
    let s = s.trim_start();
    if let Some(rest) = s.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        out.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?)?);
                    }
                    other => out.push(other),
                },
                c => out.push(c),
            }
        }
        None
    } else if let Some(rest) = s.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    return Some(out);
                }
            } else {
                out.push(c);
            }
        }
        None
    } else {
        let end = s
            .find(": ")
            .or_else(|| s.strip_suffix(':').map(|x| x.len()))?;
        Some(s[..end].to_string())
    }
}

/// The value after `key: ` on a line ("os: linux" → "linux").
fn value_of<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let t = line.trim_start().trim_start_matches("- ");
    t.strip_prefix(key)?.strip_prefix(':').map(str::trim)
}

#[derive(Default)]
struct FileEntry {
    path: String,
    tags: Vec<String>,
    /// one per `when` item: its os, None = any
    oses: Vec<Option<String>>,
    section: String,
}

/// Turns the manifest into index lines, streaming: only games with saves for Linux or Windows.
pub fn build_index(manifest: impl BufRead, out: &mut impl Write) -> std::io::Result<usize> {
    let mut game: Option<Game> = None;
    let mut section = String::new();
    let mut file: Option<FileEntry> = None;
    let mut written = 0;

    fn flush_file(game: &mut Option<Game>, file: &mut Option<FileEntry>) {
        let (Some(g), Some(f)) = (game.as_mut(), file.take()) else {
            return;
        };
        if !(f.tags.is_empty() || f.tags.iter().any(|t| t == "save")) {
            return;
        }
        let any = f.oses.is_empty() || f.oses.iter().any(|o| o.is_none());
        let linux = any || f.oses.iter().any(|o| o.as_deref() == Some("linux"));
        let windows = any || f.oses.iter().any(|o| o.as_deref() == Some("windows"));
        let tag = match (any, linux, windows) {
            (true, _, _) | (_, true, true) => 'A',
            (_, true, false) => 'L',
            (_, false, true) => 'W',
            _ => return,
        };
        g.saves.push((tag, f.path));
    }

    let mut flush_game = |game: &mut Option<Game>, out: &mut dyn Write| -> std::io::Result<()> {
        if let Some(g) = game.take()
            && !g.saves.is_empty()
        {
            out.write_all(g.to_line().as_bytes())?;
            written += 1;
        }
        Ok(())
    };

    for line in manifest.lines() {
        let line = line?;
        if line.trim().is_empty() || line.starts_with("---") || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        match indent {
            0 => {
                flush_file(&mut game, &mut file);
                flush_game(&mut game, out)?;
                game = parse_key(&line).map(|name| Game {
                    name,
                    ..Default::default()
                });
                section.clear();
            }
            2 => {
                flush_file(&mut game, &mut file);
                section = parse_key(&line).unwrap_or_default();
            }
            4 => match section.as_str() {
                "files" => {
                    flush_file(&mut game, &mut file);
                    file = parse_key(&line).map(|path| FileEntry {
                        path,
                        ..Default::default()
                    });
                }
                "installDir" => {
                    if let (Some(g), Some(k)) = (game.as_mut(), parse_key(&line)) {
                        g.install_dirs.push(k);
                    }
                }
                "steam" => {
                    if let (Some(g), Some(v)) = (game.as_mut(), value_of(&line, "id")) {
                        g.steam = v.parse().ok();
                    }
                }
                _ => {}
            },
            6 if section == "files" => {
                if let Some(f) = file.as_mut() {
                    f.section = parse_key(&line).unwrap_or_default();
                }
            }
            8 | 10 if section == "files" => {
                let Some(f) = file.as_mut() else { continue };
                let item = line.trim_start().starts_with("- ");
                match f.section.as_str() {
                    "tags" if item => f.tags.push(line.trim_start()[2..].trim().to_string()),
                    "when" => {
                        if item {
                            f.oses.push(None);
                        }
                        if let Some(os) = value_of(&line, "os")
                            && let Some(last) = f.oses.last_mut()
                        {
                            *last = Some(os.to_string());
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    flush_file(&mut game, &mut file);
    flush_game(&mut game, out)?;
    Ok(written)
}

/// The index, downloaded and built when missing or a week old. An old index is used as is when
/// the network is down.
fn ensure_index(cache: &Path) -> Result<PathBuf> {
    let index = cache.join(INDEX);
    let fresh = fs::metadata(&index)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < REFRESH);
    if fresh {
        return Ok(index);
    }
    match download_index(cache, &index) {
        Ok(()) => Ok(index),
        Err(_) if index.exists() => Ok(index),
        Err(e) => Err(e),
    }
}

fn download_index(cache: &Path, index: &Path) -> Result<()> {
    let offline = || {
        Error::new(
            Code::Offline,
            "Can't download the list of PC games. Check the network.",
        )
    };
    let url = std::env::var("CARRY_LUDUSAVI_URL").unwrap_or(MANIFEST_URL.into());
    fs::create_dir_all(cache).map_err(|e| Error::local(cache, &e))?;
    let yaml = cache.join("manifest.yaml.part");
    let tmp = cache.join(format!("{INDEX}.part"));
    let result = (|| {
        let mut resp = carry_storage::http::agent()
            .get(&url)
            .call()
            .map_err(|_| offline())?;
        if !resp.status().is_success() {
            return Err(offline());
        }
        let mut f = BufWriter::new(fs::File::create(&yaml).map_err(|e| Error::local(&yaml, &e))?);
        std::io::copy(&mut resp.body_mut().as_reader(), &mut f).map_err(|_| offline())?;
        f.flush().map_err(|e| Error::local(&yaml, &e))?;
        drop(f);
        let input = BufReader::new(fs::File::open(&yaml).map_err(|e| Error::local(&yaml, &e))?);
        let mut out = BufWriter::new(fs::File::create(&tmp).map_err(|e| Error::local(&tmp, &e))?);
        let n = build_index(input, &mut out).map_err(|e| Error::local(&tmp, &e))?;
        out.flush().map_err(|e| Error::local(&tmp, &e))?;
        if n == 0 {
            return Err(Error::io("The list of PC games is empty. Try again later."));
        }
        fs::rename(&tmp, index).map_err(|e| Error::local(index, &e))
    })();
    let _ = fs::remove_file(&yaml);
    let _ = fs::remove_file(&tmp);
    result
}

pub fn search(cache: &Path, env: &Env, query: &str) -> Result<Vec<PcGame>> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let index = ensure_index(cache)?;
    let f = fs::File::open(&index).map_err(|e| Error::local(&index, &e))?;
    let mut found: Vec<Game> = Vec::new();
    for line in BufReader::new(f).lines() {
        let Ok(line) = line else { break };
        let name = line.split('\t').next().unwrap_or("");
        if name.to_lowercase().contains(&q)
            && let Some(g) = Game::from_line(&line)
        {
            found.push(g);
            if found.len() >= MAX_CANDIDATES {
                break;
            }
        }
    }
    let steam = Steam::find(env);
    let mut out: Vec<(u8, PcGame)> = found
        .into_iter()
        .map(|g| {
            let folder = resolve(&g, env, &steam).map(|p| p.to_string_lossy().into_owned());
            let lower = g.name.to_lowercase();
            let rank = if lower == q {
                0
            } else if lower.starts_with(&q) {
                1
            } else {
                2
            };
            (
                rank,
                PcGame {
                    name: g.name,
                    folder,
                },
            )
        })
        .collect();
    // the games found on this machine first, then the best name matches
    out.sort_by(|a, b| {
        (a.1.folder.is_none(), a.0, a.1.name.to_lowercase()).cmp(&(
            b.1.folder.is_none(),
            b.0,
            b.1.name.to_lowercase(),
        ))
    });
    out.truncate(MAX_RESULTS);
    Ok(out.into_iter().map(|x| x.1).collect())
}

/// Steam's libraries on this machine (native and Flatpak), from libraryfolders.vdf.
pub struct Steam {
    pub libraries: Vec<PathBuf>,
}

impl Steam {
    pub fn find(env: &Env) -> Steam {
        let roots = [
            env.data.join("Steam"),
            env.home.join(".steam/steam"),
            env.home
                .join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
        ];
        let mut libraries: Vec<PathBuf> = Vec::new();
        let mut add = |p: PathBuf| {
            let key = fs::canonicalize(&p).unwrap_or(p.clone());
            if p.join("steamapps").is_dir()
                && !libraries
                    .iter()
                    .any(|l| fs::canonicalize(l).unwrap_or(l.clone()) == key)
            {
                libraries.push(p);
            }
        };
        for root in roots {
            add(root.clone());
            if let Ok(vdf) = fs::read_to_string(root.join("steamapps/libraryfolders.vdf")) {
                for line in vdf.lines() {
                    let parts: Vec<&str> = line.split('"').collect();
                    // 	"path"		"/mnt/games/SteamLibrary"
                    if parts.len() >= 4 && parts[1] == "path" {
                        add(PathBuf::from(parts[3].replace("\\\\", "\\")));
                    }
                }
            }
        }
        Steam { libraries }
    }
}

/// The first save folder of `g` that exists here: Linux paths, then Proton's prefix.
pub fn resolve(g: &Game, env: &Env, steam: &Steam) -> Option<PathBuf> {
    let user = std::env::var("USER").unwrap_or_default();
    let bases: Vec<PathBuf> = steam
        .libraries
        .iter()
        .flat_map(|l| {
            g.install_dirs
                .iter()
                .map(move |d| l.join("steamapps/common").join(d))
        })
        .filter(|p| p.is_dir())
        .collect();
    let windows_path = |p: &str| p.contains("<win");
    let linux_only = |p: &str| p.contains("<xdg");
    for (platform, path) in &g.saves {
        let as_linux = *platform == 'L' || (*platform == 'A' && !windows_path(path));
        let as_windows = *platform == 'W' || (*platform == 'A' && !linux_only(path));
        if as_linux {
            let s = path
                .replace("<home>", &env.home.to_string_lossy())
                .replace("<xdgData>", &env.data.to_string_lossy())
                .replace("<xdgConfig>", &env.config.to_string_lossy())
                .replace("<osUserName>", &user)
                .replace("<storeUserId>", "*");
            if let Some(f) = first_folder(&s, &bases, false) {
                return Some(f);
            }
        }
        if as_windows && let Some(id) = g.steam {
            for lib in &steam.libraries {
                let c = lib.join(format!("steamapps/compatdata/{id}/pfx/drive_c"));
                if !c.is_dir() {
                    continue;
                }
                let u = c.join("users/steamuser");
                let us = |p: &str| u.join(p).to_string_lossy().into_owned();
                let s = path
                    .replace("<winAppData>", &us("AppData/Roaming"))
                    .replace("<winLocalAppDataLow>", &us("AppData/LocalLow"))
                    .replace("<winLocalAppData>", &us("AppData/Local"))
                    .replace("<winDocuments>", &us("Documents"))
                    .replace("<home>", &u.to_string_lossy())
                    .replace("<winPublic>", &c.join("users/Public").to_string_lossy())
                    .replace("<winProgramData>", &c.join("ProgramData").to_string_lossy())
                    .replace("<winDir>", &c.join("windows").to_string_lossy())
                    .replace("<osUserName>", "steamuser")
                    .replace("<storeUserId>", "*");
                if let Some(f) = first_folder(&s, &bases, true) {
                    return Some(f);
                }
            }
        }
    }
    None
}

/// Expands `<base>` / `<root>` / `<game>` and wildcards; the folder of the first match (a file
/// means its folder). Windows paths match names whatever their case.
fn first_folder(pattern: &str, bases: &[PathBuf], nocase: bool) -> Option<PathBuf> {
    let mut patterns = Vec::new();
    if pattern.contains("<base>") || pattern.contains("<root>") || pattern.contains("<game>") {
        for b in bases {
            let root = b.parent().unwrap_or(b);
            let game = b
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            patterns.push(
                pattern
                    .replace("<base>", &b.to_string_lossy())
                    .replace("<root>", &root.to_string_lossy())
                    .replace("<game>", &game),
            );
        }
    } else {
        patterns.push(pattern.to_string());
    }
    for p in patterns {
        if p.contains('<') || !p.starts_with('/') {
            continue;
        }
        if let Some(found) = expand(&p, nocase) {
            return Some(if found.is_dir() {
                found
            } else {
                found.parent()?.to_path_buf()
            });
        }
    }
    None
}

/// The first path matching `pattern` (`*`, `?`, `**` treated as `*` per folder level).
fn expand(pattern: &str, nocase: bool) -> Option<PathBuf> {
    let parts: Vec<&str> = pattern.split('/').filter(|p| !p.is_empty()).collect();
    let mut level = vec![PathBuf::from("/")];
    for (i, part) in parts.iter().enumerate() {
        let last = i + 1 == parts.len();
        let wild = part.contains(['*', '?']);
        let mut next = Vec::new();
        for dir in &level {
            if !wild && !nocase {
                let p = dir.join(part);
                if p.symlink_metadata().is_ok() || p.exists() {
                    next.push(p);
                }
            } else if !wild && dir.join(part).exists() {
                next.push(dir.join(part));
            } else if let Ok(rd) = fs::read_dir(dir) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let (a, b) = if nocase {
                        (part.to_lowercase(), name.to_lowercase())
                    } else {
                        (part.to_string(), name.clone())
                    };
                    let pat = a.replace("**", "*");
                    if carry_core::glob::glob_match(pat.as_bytes(), b.as_bytes())
                        && (last || e.path().is_dir())
                    {
                        next.push(e.path());
                    }
                }
            }
            if next.len() > 50 {
                break;
            }
        }
        if next.is_empty() {
            return None;
        }
        next.sort();
        level = next;
    }
    level.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"---
"! That Bastard":
  installDir:
    "! That Bastard": {}
  registry:
    HKEY_CURRENT_USER/SOFTWARE/x:
      tags:
        - save
  steam:
    id: 449940
Celeste:
  files:
    "<base>/Saves/*.celeste":
      tags:
        - save
      when:
        - os: windows
    "<home>/Library/Application Support/Celeste/Saves":
      tags:
        - save
      when:
        - os: mac
    "<xdgData>/Celeste/Saves/settings.celeste":
      tags:
        - config
      when:
        - os: linux
    "<xdgData>/Celeste/Saves/*.celeste":
      tags:
        - save
      when:
        - os: linux
  installDir:
    Celeste: {}
  steam:
    id: 504230
"Hollow Knight":
  files:
    "<winLocalAppDataLow>/Team Cherry/Hollow Knight/*.dat":
      tags:
        - save
      when:
        - os: windows
        - os: linux
          store: steam
    "<home>/odd":
      when:
        - store: gog
  steam:
    id: 367520
'It''s Quoted':
  files:
    <home>/q:
      tags:
        - save
"#;

    fn index() -> Vec<Game> {
        let mut out = Vec::new();
        let n = build_index(SAMPLE.as_bytes(), &mut out).unwrap();
        assert_eq!(n, 3);
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| Game::from_line(l).unwrap())
            .collect()
    }

    #[test]
    fn parses_the_manifest() {
        let games = index();
        let celeste = &games[0];
        assert_eq!(celeste.name, "Celeste");
        assert_eq!(celeste.steam, Some(504230));
        assert_eq!(celeste.install_dirs, vec!["Celeste"]);
        assert_eq!(
            celeste.saves,
            vec![
                ('W', "<base>/Saves/*.celeste".to_string()),
                ('L', "<xdgData>/Celeste/Saves/*.celeste".to_string())
            ]
        );
        assert_eq!(games[1].saves[0].0, 'A');
        assert_eq!(games[1].saves[1], ('A', "<home>/odd".to_string()));
        assert_eq!(games[2].name, "It's Quoted");
        assert_eq!(
            parse_key(r#""\"LIFE\" not found":"#).unwrap(),
            "\"LIFE\" not found"
        );
        assert_eq!(parse_key("Celeste 64:").unwrap(), "Celeste 64");
    }

    #[test]
    fn finds_linux_and_proton_saves() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let env = Env {
            home: h.into(),
            config: h.join(".config"),
            data: h.join(".local/share"),
        };
        let games = index();
        let steam = Steam::find(&env);
        assert!(resolve(&games[0], &env, &steam).is_none());

        // Celeste, native: the folder of the saves
        fs::create_dir_all(h.join(".local/share/Celeste/Saves")).unwrap();
        fs::write(h.join(".local/share/Celeste/Saves/0.celeste"), b"x").unwrap();
        assert_eq!(
            resolve(&games[0], &env, &steam).unwrap(),
            h.join(".local/share/Celeste/Saves")
        );

        // Hollow Knight under Proton, in a second Steam library, names in another case
        let lib = h.join("games/SteamLibrary");
        fs::create_dir_all(h.join(".local/share/Steam/steamapps")).unwrap();
        fs::write(
            h.join(".local/share/Steam/steamapps/libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{}\"\n\t}}\n}}\n",
                lib.display()
            ),
        )
        .unwrap();
        let save = lib.join("steamapps/compatdata/367520/pfx/drive_c/users/steamuser/AppData/LocalLow/Team Cherry/hollow knight");
        fs::create_dir_all(&save).unwrap();
        fs::write(save.join("user1.dat"), b"x").unwrap();
        let steam = Steam::find(&env);
        assert_eq!(steam.libraries.len(), 2);
        assert_eq!(resolve(&games[1], &env, &steam).unwrap(), save);
    }

    #[test]
    fn search_uses_the_cached_index() {
        let cache = tempfile::tempdir().unwrap();
        let mut f = fs::File::create(cache.path().join(INDEX)).unwrap();
        build_index(SAMPLE.as_bytes(), &mut f).unwrap();
        let home = tempfile::tempdir().unwrap();
        let env = Env {
            home: home.path().into(),
            config: home.path().join("c"),
            data: home.path().join("d"),
        };
        let r = search(cache.path(), &env, "  KNIGHT ").unwrap();
        assert_eq!(
            r,
            vec![PcGame {
                name: "Hollow Knight".into(),
                folder: None
            }]
        );
        assert!(search(cache.path(), &env, "").unwrap().is_empty());
    }
}
