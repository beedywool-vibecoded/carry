package casa.mignon.carry.core

/**
 * Which paths are never synced: the global list of docs/sync.md plus a preset's `skip`. Globs match
 * the path inside the folder; `*` doesn't cross `/`, `**` does; a glob without `/` matches the
 * file name anywhere.
 */
class Skip(extra: List<String> = emptyList()) {
    private val byName: List<Regex>
    private val byPath: List<Regex>

    init {
        val all = GLOBAL + extra.map { it.trim().trimStart('/') }.filter { it.isNotEmpty() }
        byName = all.filter { '/' !in it }.map { toRegex(it) }
        byPath = all.filter { '/' in it }.map { toRegex(it) }
    }

    fun skips(path: String): Boolean {
        val name = path.substringAfterLast('/')
        return byName.any { it.matches(name) } || byPath.any { it.matches(path) }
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
