package casa.mignon.carry.core

/** What one path needs in a run (docs/sync.md, "The merge"). */
enum class Action(val id: String) {
    UPLOAD("upload"),
    DOWNLOAD("download"),
    DELETE_REMOTE("deleteRemote"),
    DELETE_LOCAL("deleteLocal"),
    /** This device's copy lost a conflict: kept as a version, then the download follows */
    KEEP_LOCAL("keepLocal"),
    ADOPT("adopt"),
    /** Changed here less than [Merge.WRITING_MS] ago: maybe still being written, left for the next run */
    WAIT("wait"),
    ;

    companion object {
        fun of(id: String): Action = entries.first { it.id == id }
    }
}

data class Step(val path: String, val action: Action)

/** The three-way merge, the same as spec/merge.mjs and the Rust side: checked against spec/fixtures/merge.json. */
object Merge {
    const val WRITING_MS = 3000L

    fun plan(base: Map<String, FileEntry>, local: Map<String, FileEntry>, remote: Map<String, FileEntry>, now: Long): List<Step> {
        val paths = (base.keys + local.keys + remote.keys).toSortedSet(ByteOrder)
        val out = ArrayList<Step>()
        for (path in paths) {
            val b = base[path]?.takeIf { it.live }
            val l = local[path]?.takeIf { it.live }
            val r = remote[path]?.takeIf { it.live }
            val lc = differs(l, b)
            val rc = differs(r, b)
            val action = when {
                lc && l != null && now - l.modified < WRITING_MS -> Action.WAIT
                lc && !rc -> if (l != null) Action.UPLOAD else Action.DELETE_REMOTE
                !lc && rc -> if (r != null) Action.DOWNLOAD else Action.DELETE_LOCAL
                lc && rc -> when {
                    !differs(l, r) -> Action.ADOPT
                    r == null -> Action.UPLOAD
                    l == null -> Action.DOWNLOAD
                    // A tie goes to the storage, so every device decides the same
                    l.modified > r.modified -> Action.UPLOAD
                    else -> Action.KEEP_LOCAL
                }
                else -> null
            }
            if (action != null) out += Step(path, action)
        }
        return out
    }

    private fun differs(a: FileEntry?, b: FileEntry?) = a?.hash != b?.hash
}
