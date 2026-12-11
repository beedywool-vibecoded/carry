// The person's skip patterns (docs/options.md §3) in plain JavaScript: the reference the Kotlin and
// Rust versions are checked against through fixtures/skip.json. Not shipped.
//   no "/"        a file name anywhere ("*.tmp")
//   ends with "/" a folder of that name anywhere, with everything in it ("cache/")
//   "/" inside    the path from the sync's root ("Backups/*.zip"); "*" never crosses "/", "**" does

function regex(glob) {
    let r = '';
    for (let i = 0; i < glob.length; i++) {
        const ch = glob[i];
        if (ch === '*' && glob[i + 1] === '*') {
            // "**/" also matches no folder at all
            if (glob[i + 2] === '/') {
                r += '(?:.*/)?';
                i += 2;
            } else {
                r += '.*';
                i += 1;
            }
        } else if (ch === '*') r += '[^/]*';
        else if (ch === '?') r += '[^/]';
        else r += ch.replace(/[.+^${}()|[\]\\]/g, '\\$&');
    }
    return new RegExp(`^${r}$`, 'u');
}

/** Whether `path` (relative, "/"-separated, a file) is skipped by one of `patterns` */
export function skipped(patterns, path) {
    const parts = path.split('/');
    const name = parts[parts.length - 1];
    const folders = parts.slice(0, -1);
    for (const raw of patterns) {
        const p = raw.trim();
        if (!p) continue;
        if (p.endsWith('/')) {
            const re = regex(p.slice(0, -1));
            if (!p.slice(0, -1).includes('/')) {
                if (folders.some((f) => re.test(f))) return true;
            } else {
                // "a/b/": that folder path from the root
                for (let i = 1; i <= folders.length; i++) if (re.test(folders.slice(0, i).join('/'))) return true;
            }
        } else if (!p.includes('/')) {
            if (regex(p).test(name)) return true;
        } else if (regex(p.replace(/^\//, '')).test(path)) return true;
    }
    return false;
}
