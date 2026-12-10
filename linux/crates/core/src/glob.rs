//! The skip globs (docs/sync.md): `*` doesn't cross `/`, `**` does, `?` is one character; a glob
//! without `/` matches the file name anywhere.

/// Never synced, on top of a preset's `skip` (docs/sync.md).
pub const GLOBAL_SKIP: &[&str] = &[
    ".carry-*",
    "*.tmp",
    "*.part",
    ".DS_Store",
    "Thumbs.db",
    "desktop.ini",
    ".nomedia",
];

#[derive(Debug, Clone, Default)]
pub struct Skip {
    globs: Vec<String>,
}

impl Skip {
    /// The global globs plus `extra` (a preset's `skip`).
    pub fn new<S: AsRef<str>>(extra: &[S]) -> Self {
        let mut globs: Vec<String> = GLOBAL_SKIP.iter().map(|s| s.to_string()).collect();
        globs.extend(extra.iter().map(|s| s.as_ref().to_string()));
        Skip { globs }
    }

    /// A folder is skipped only by a glob with a `/` (a glob without one matches file names only,
    /// never folder names: docs/sync.md).
    pub fn matches_dir(&self, path: &str) -> bool {
        self.globs
            .iter()
            .any(|g| g.contains('/') && glob_match(g.as_bytes(), path.as_bytes()))
    }

    /// `path` is a file's, `/`-separated, relative to the sync's folder.
    pub fn matches(&self, path: &str) -> bool {
        let name = path.rsplit('/').next().unwrap_or(path);
        self.globs.iter().any(|g| {
            if g.contains('/') {
                glob_match(g.as_bytes(), path.as_bytes())
            } else {
                glob_match(g.as_bytes(), name.as_bytes())
            }
        })
    }
}

pub fn glob_match(p: &[u8], s: &[u8]) -> bool {
    match p.first() {
        None => s.is_empty(),
        Some(b'*') if p.get(1) == Some(&b'*') => {
            // `**/` also matches no folder at all ("a/**/b" matches "a/b")
            let rest = &p[2..];
            if rest.first() == Some(&b'/') && glob_match(&rest[1..], s) {
                return true;
            }
            (0..=s.len()).any(|i| glob_match(rest, &s[i..]))
        }
        Some(b'*') => {
            let rest = &p[1..];
            for i in 0..=s.len() {
                if glob_match(rest, &s[i..]) {
                    return true;
                }
                if i < s.len() && s[i] == b'/' {
                    break;
                }
            }
            false
        }
        Some(b'?') => !s.is_empty() && s[0] != b'/' && glob_match(&p[1..], &s[1..]),
        Some(&c) => !s.is_empty() && s[0] == c && glob_match(&p[1..], &s[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        let s = Skip::new(&["cache/**", "*.bak", "a/*/c"]);
        assert!(s.matches(".carry-x1.tmp"));
        assert!(s.matches("deep/dir/.carry-abc"));
        assert!(s.matches("x/y.part"));
        assert!(s.matches("Thumbs.db"));
        assert!(s.matches("sub/.DS_Store"));
        assert!(s.matches("cache/a/b/c"));
        assert!(!s.matches("x/cache/a"));
        assert!(s.matches("q/w.bak"));
        assert!(s.matches("a/b/c"));
        assert!(!s.matches("a/b/x/c"));
        assert!(!s.matches("save.srm"));
        // a name glob never skips a folder: "x.bak/save" is still synced
        let s2 = Skip::new(&["*.bak"]);
        assert!(!s2.matches_dir("x.bak"));
        assert!(!s2.matches("x.bak/save"));
        assert!(s.matches_dir("a/b/c"));
        assert!(glob_match(b"a/**/b", b"a/b"));
        assert!(glob_match(b"a/**/b", b"a/x/y/b"));
        assert!(glob_match(b"?.srm", b"x.srm"));
        assert!(!glob_match(b"*.srm", b"d/x.srm"));
    }
}
