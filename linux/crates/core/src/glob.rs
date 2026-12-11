//! Skip patterns (docs/options.md §3, reference spec/skip.mjs), for the global ones, a preset's
//! `skip` and the person's:
//! - no `/`: a file name anywhere (`*.tmp`);
//! - ending with `/`: a folder of that name anywhere, with everything in it (`cache/`); with a `/`
//!   inside as well, that folder path from the root (`Old/Stuff/`);
//! - a `/` inside: the path from the sync's root (`Backups/*.zip`, a leading `/` is the root).
//!
//! `*` never crosses a `/`, `**` does (`**/` also matches no folder), `?` is one character.

/// Never synced, on top of a preset's `skip` and the person's (docs/sync.md).
pub const GLOBAL_SKIP: &[&str] = &[
    ".carry-*",
    "*.tmp",
    "*.part",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
    ".nomedia",
];

#[derive(Debug, Clone)]
enum Pattern {
    Name(Vec<char>),
    /// a folder name anywhere
    Folder(Vec<char>),
    /// a folder path from the root
    FolderPath(Vec<char>),
    Path(Vec<char>),
}

#[derive(Debug, Clone, Default)]
pub struct Skip {
    patterns: Vec<Pattern>,
}

impl Skip {
    /// The global patterns plus `extra` (a preset's `skip`, then the person's).
    pub fn new<S: AsRef<str>>(extra: &[S]) -> Self {
        let all = GLOBAL_SKIP
            .iter()
            .copied()
            .chain(extra.iter().map(|s| s.as_ref()));
        let mut patterns = Vec::new();
        for raw in all {
            let p = raw.trim();
            if p.is_empty() {
                continue;
            }
            patterns.push(if let Some(dir) = p.strip_suffix('/') {
                if dir.contains('/') {
                    Pattern::FolderPath(dir.chars().collect())
                } else {
                    Pattern::Folder(dir.chars().collect())
                }
            } else if p.contains('/') {
                Pattern::Path(p.trim_start_matches('/').chars().collect())
            } else {
                Pattern::Name(p.chars().collect())
            });
        }
        Skip { patterns }
    }

    /// Whether everything under this folder (`/`-separated, from the root) is skipped: the scan
    /// doesn't go in. Exact: a file is skipped by a folder pattern iff one of its folders is.
    pub fn matches_dir(&self, dir: &str) -> bool {
        let name = dir.rsplit('/').next().unwrap_or(dir);
        let name: Vec<char> = name.chars().collect();
        let path: Vec<char> = dir.chars().collect();
        self.patterns.iter().any(|p| match p {
            Pattern::Folder(g) => glob_match(g, &name),
            Pattern::FolderPath(g) => glob_match(g, &path),
            _ => false,
        })
    }

    /// `path` is a file's, `/`-separated, relative to the sync's folder.
    pub fn matches(&self, path: &str) -> bool {
        let chars: Vec<char> = path.chars().collect();
        let name_at = chars.iter().rposition(|&c| c == '/').map_or(0, |i| i + 1);
        let name = &chars[name_at..];
        // every folder above the file, as a path from the root
        let folders: Vec<usize> = (0..name_at).filter(|&i| chars[i] == '/').collect();
        self.patterns.iter().any(|p| match p {
            Pattern::Name(g) => glob_match(g, name),
            Pattern::Path(g) => glob_match(g, &chars),
            Pattern::Folder(g) => {
                let mut start = 0;
                folders.iter().any(|&end| {
                    let hit = glob_match(g, &chars[start..end]);
                    start = end + 1;
                    hit
                })
            }
            Pattern::FolderPath(g) => folders.iter().any(|&end| glob_match(g, &chars[..end])),
        })
    }
}

pub fn glob_match(p: &[char], s: &[char]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some('*') if p.get(1) == Some(&'*') => {
            // `**/` also matches no folder at all ("a/**/b" matches "a/b")
            let rest = &p[2..];
            if rest.first() == Some(&'/') && glob_match(&rest[1..], s) {
                return true;
            }
            (0..=s.len()).any(|i| glob_match(rest, &s[i..]))
        }
        Some('*') => {
            let rest = &p[1..];
            for i in 0..=s.len() {
                if glob_match(rest, &s[i..]) {
                    return true;
                }
                if i < s.len() && s[i] == '/' {
                    break;
                }
            }
            false
        }
        Some('?') => !s.is_empty() && s[0] != '/' && glob_match(&p[1..], &s[1..]),
        Some(&c) => !s.is_empty() && s[0] == c && glob_match(&p[1..], &s[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Case {
        patterns: Vec<String>,
        path: String,
        skipped: bool,
    }
    #[derive(Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }

    /// Only the person's patterns, as spec/skip.mjs takes them.
    fn only(patterns: &[String]) -> Skip {
        let mut s = Skip::new(patterns);
        s.patterns.drain(..GLOBAL_SKIP.len());
        s
    }

    #[test]
    fn shared_fixtures() {
        let f: Fixture =
            serde_json::from_str(include_str!("../../../../spec/fixtures/skip.json")).unwrap();
        assert!(f.cases.len() >= 26);
        for c in &f.cases {
            let s = only(&c.patterns);
            assert_eq!(s.matches(&c.path), c.skipped, "{:?} {}", c.patterns, c.path);
            // the scan's shortcut agrees: a skipped folder above the file skips it
            let parts: Vec<&str> = c.path.split('/').collect();
            let by_dir = (1..parts.len()).any(|i| s.matches_dir(&parts[..i].join("/")));
            if by_dir {
                assert!(c.skipped, "{:?} {}", c.patterns, c.path);
            }
        }
    }

    #[test]
    fn globals_and_presets() {
        let s = Skip::new(&["cache/**", "*.bak", "a/*/c"]);
        assert!(s.matches(".carry-x1.tmp"));
        assert!(s.matches("deep/dir/.carry-abc"));
        assert!(s.matches("x/y.part"));
        assert!(s.matches("sub/.DS_Store"));
        assert!(s.matches("cache/a/b/c"));
        assert!(!s.matches("x/cache/a"));
        assert!(s.matches("q/w.bak"));
        assert!(s.matches("a/b/c"));
        assert!(!s.matches("a/b/c/d"));
        assert!(!s.matches("save.srm"));
        // a name pattern never skips a folder
        assert!(!s.matches_dir("x.bak"));
        assert!(!s.matches("x.bak/save"));
        let g = |p: &str, s: &str| {
            glob_match(
                &p.chars().collect::<Vec<_>>(),
                &s.chars().collect::<Vec<_>>(),
            )
        };
        assert!(g("a/**/b", "a/b"));
        assert!(g("a/**/b", "a/x/y/b"));
        assert!(g("?.srm", "é.srm"));
        assert!(!g("*.srm", "d/x.srm"));
    }
}
