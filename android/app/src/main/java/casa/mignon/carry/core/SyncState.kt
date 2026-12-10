package casa.mignon.carry.core

import org.json.JSONArray
import org.json.JSONObject

enum class Reason(val id: String) {
    REPLACED("replaced"),
    REMOVED("removed"),
    CONFLICT("conflict"),
    RESTORED("restored"),
    ;

    companion object {
        fun of(id: String) = entries.firstOrNull { it.id == id } ?: REPLACED
    }
}

/**
 * One `versions[]` entry. `size` (bytes of its files) is Carry Android's addition: the Versions page
 * shows it and listing the storage for it would cost a request per folder. Read when present.
 */
data class VersionEntry(val id: String, val at: Long, val by: String, val reason: Reason, val files: List<String>, val size: Long? = null) {
    var extra: JSONObject? = null

    fun toJson(): JSONObject {
        val o = copyExtra(extra, KEYS)
            .put("id", id).put("at", at).put("by", by).put("reason", reason.id).put("files", JSONArray(files))
        if (size != null) o.put("size", size)
        return o
    }

    companion object {
        private val KEYS = setOf("id", "at", "by", "reason", "files", "size")
        fun parse(o: JSONObject) = VersionEntry(
            o.optString("id"), o.optLong("at"), o.optString("by"), Reason.of(o.optString("reason")),
            o.optJSONArray("files")?.let { a -> (0 until a.length()).map { a.optString(it) } } ?: emptyList(),
            if (o.has("size")) o.optLong("size") else null,
        ).also { it.extra = extraOf(o, KEYS) }
    }
}

/** syncs/<id>/state.json: the sync's manifest. */
data class SyncState(
    val rev: Long = 0,
    val files: Map<String, FileEntry> = emptyMap(),
    val versions: List<VersionEntry> = emptyList(),
    val format: Int = 1,
) {
    var extra: JSONObject? = null

    fun liveFiles(): Map<String, FileEntry> = files.filterValues { it.live }

    fun with(rev: Long = this.rev, files: Map<String, FileEntry> = this.files, versions: List<VersionEntry> = this.versions) =
        SyncState(rev, files, versions, format).also { it.extra = extra }

    fun toJson(): JSONObject = copyExtra(extra, KEYS)
        .put("format", format)
        .put("rev", rev)
        .put("files", FileEntry.mapToJson(files))
        .put("versions", JSONArray(versions.map { it.toJson() }))

    fun text(): String = toJson().toString(2)

    companion object {
        private val KEYS = setOf("format", "rev", "files", "versions")

        fun parse(text: String): SyncState {
            val o = JSONObject(text)
            return SyncState(
                o.optLong("rev"),
                FileEntry.parseMap(o.optJSONObject("files")),
                o.optJSONArray("versions").objects().map { VersionEntry.parse(it) },
                o.optInt("format", 1),
            ).also { it.extra = extraOf(o, KEYS) }
        }
    }
}
