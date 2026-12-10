package casa.mignon.carry.core

/**
 * The folder picker's tree document id as a real path: `primary:RetroArch/saves` is in shared
 * storage (/storage/emulated/0/…), `1A2B-3C4D:Saves` on that SD card (/storage/1A2B-3C4D/…).
 */
object TreePath {
    fun of(docId: String, primaryRoot: String = "/storage/emulated/0"): String? {
        val volume = docId.substringBefore(':', "")
        if (volume.isEmpty()) return null
        val rel = docId.substringAfter(':').trim('/')
        val root = when {
            volume == "primary" -> primaryRoot
            // Only real volume ids: "home:" (the Documents shortcut) or a provider's own ids aren't paths
            Regex("[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}|[0-9a-f]{16}").matches(volume) -> "/storage/$volume"
            else -> return null
        }
        return if (rel.isEmpty()) root else "$root/$rel"
    }
}
