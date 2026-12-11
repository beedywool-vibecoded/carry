package casa.mignon.carry.core

import casa.mignon.carry.storage.Storage
import casa.mignon.carry.storage.walk
import org.json.JSONObject

/** Files: what the storage holds for a sync now, or in one of its versions (docs/options.md §8). */
object Browse {
    data class Entry(val path: String, val size: Long, val modified: Long) {
        fun toJson(): JSONObject = JSONObject().put("path", path).put("size", size).put("modified", modified)
    }

    fun list(storage: Storage, id: String, version: String?): List<Entry> {
        val state = StateStore.readState(storage, id).first
        if (version == null) {
            return state.liveFiles().filterKeys { SafePath.ok(it) }.map { (p, e) -> Entry(p, e.size, e.modified) }
                .sortedWith(compareBy(ByteOrder) { it.path })
        }
        val v = state.versions.firstOrNull { it.id == version } ?: throw CarryException(ErrorCode.IO, "This version is no longer kept.")
        // Versions carry no sizes per file: one listing of the version's folder gives them
        val sealed = storage as? SealedStorage
        val sizes = storage.walk(Layout.versionDir(id, version)).associate { it.first to it.second.size }
        return v.files.filter { SafePath.ok(it) }.mapNotNull { p ->
            val size = sizes[sealed?.stored(p) ?: p] ?: return@mapNotNull null
            Entry(p, if (sealed != null) Crypto.plainSize(size) else size, v.at)
        }.sortedWith(compareBy(ByteOrder) { it.path })
    }
}
