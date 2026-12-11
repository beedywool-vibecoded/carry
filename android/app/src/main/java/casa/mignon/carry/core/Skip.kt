package casa.mignon.carry.core

/**
 * Which paths are never synced: the global list of docs/sync.md, the preset's `skip` and the
 * person's patterns (carry.json `syncs[].skip`, docs/options.md §3), all with the same rules
 * (spec/skip.mjs, checked against spec/fixtures/skip.json):
 * - no `/`: a file name anywhere (`*.tmp`);
 * - ending with `/`: a folder of that name anywhere, with everything in it (`cache/`); with a `/`
 *   inside too (`Old/Stuff/`), that folder path from the root;
 * - `/` inside: the path from the sync's root (`Backups/old.zip`, globs allowed).
 * `*` never crosses a `/`, `**` does.
 */
class Skip(extra: List<String> = emptyList(), global: Boolean = true) {
    private val names = ArrayList<Regex>()
    private val paths = ArrayList<Regex>()
    private val folderNames = ArrayList<Regex>()
    private val folderPaths = ArrayList<Regex>()

    init {
        for (raw in (if (global) GLOBAL else emptyList()) + extra) {
            val p = raw.trim()
            if (p.isEmpty()) continue
            when {
                p.endsWith("/") -> {
                    val f = p.dropLast(1)
                    if ('/' in f) folderPaths += toRegex(f.removePrefix("/")) else folderNames += toRegex(f)
                }
                '/' !in p -> names += toRegex(p)
                else -> paths += toRegex(p.removePrefix("/"))
            }
        }
    }

    /** Whether the file at [path] (relative, '/'-separated) is skipped. */
    fun skips(path: String): Boolean {
        val parts = path.split('/')
        val name = parts.last()
        if (names.any { it.matches(name) } || paths.any { it.matches(path) }) return true
        for (i in 0 until parts.size - 1) {
            if (folderNames.any { it.matches(parts[i]) }) return true
            if (folderPaths.isNotEmpty() && folderPaths.any { it.matches(parts.subList(0, i + 1).joinToString("/")) }) return true
        }
        return false
    }

    /** Whether everything in the folder at [dir] is skipped: a scan or the watcher needn't go in. */
    fun skipsFolder(dir: String): Boolean {
        val name = dir.substringAfterLast('/')
        return folderNames.any { it.matches(name) } || folderPaths.any { it.matches(dir) }
    }

    companion object {
        val GLOBAL = listOf(".carry-*", "*.tmp", "*.part", ".DS_Store", "Thumbs.db", "desktop.ini", ".nomedia")

        fun toRegex(glob: String): Regex {
            val sb = StringBuilder()
            var i = 0
            while (i < glob.length) {
                val c = glob[i]
                when {
                    // "**/" also matches no folder at all ("**/x" matches "x")
                    glob.startsWith("**/", i) -> { sb.append("(?:.*/)?"); i += 3; continue }
                    glob.startsWith("**", i) -> { sb.append(".*"); i += 2; continue }
                    c == '*' -> sb.append("[^/]*")
                    c == '?' -> sb.append("[^/]")
                    else -> sb.append(Regex.escape(c.toString()))
                }
                i++
            }
            return Regex(sb.toString())
        }
    }
}

/** A path from state.json or a folder is only used when it stays inside the sync's folder. */
object SafePath {
    fun ok(path: String): Boolean {
        if (path.isEmpty() || path.startsWith("/") || path.contains('\\') || path.contains('\u0000')) return false
        return path.split('/').none { it.isEmpty() || it == "." || it == ".." }
    }
}
