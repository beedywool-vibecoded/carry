package casa.mignon.carry.core

/** Keeping versions (docs/sync.md, "Keeping versions"). */
object Prune {
    const val TOMBSTONE_MS = 90L * 24 * 3600 * 1000

    /** The versions to drop, oldest first, so at most [keep] remain (0 keeps all). */
    fun dropped(versions: List<VersionEntry>, keep: Int): List<VersionEntry> =
        if (keep <= 0 || versions.size <= keep) emptyList() else versions.sortedBy { it.at }.take(versions.size - keep)

    /** Tombstones older than 90 days whose content is in no kept version. */
    fun expired(files: Map<String, FileEntry>, kept: List<VersionEntry>, now: Long): Set<String> {
        val inVersions = kept.flatMapTo(HashSet()) { it.files }
        return files.filter { (p, e) -> e.deleted && now - e.modified > TOMBSTONE_MS && p !in inVersions }.keys
    }
}
