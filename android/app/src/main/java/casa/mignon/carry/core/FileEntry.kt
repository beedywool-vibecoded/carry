package casa.mignon.carry.core

import org.json.JSONObject

/**
 * One file as state.json, the base or a folder scan describes it. `by` is empty for a local scan
 * (the device fills it in on upload). Unknown keys read from state.json ride along in [extra] so a
 * newer Carry's fields survive this device's writes; they are left out of equality on purpose.
 */
data class FileEntry(
    val hash: String,
    val size: Long,
    val modified: Long,
    val by: String = "",
    val deleted: Boolean = false,
) {
    var extra: JSONObject? = null

    val live: Boolean get() = !deleted

    fun toJson(): JSONObject {
        val o = copyExtra(extra, KEYS)
        o.put("hash", hash).put("size", size).put("modified", modified).put("by", by).put("deleted", deleted)
        return o
    }

    companion object {
        private val KEYS = setOf("hash", "size", "modified", "by", "deleted")

        fun parse(o: JSONObject): FileEntry = FileEntry(
            hash = o.optString("hash"),
            size = o.optLong("size"),
            modified = o.optLong("modified"),
            by = o.optString("by"),
            deleted = o.optBoolean("deleted", false),
        ).also { it.extra = extraOf(o, KEYS) }

        fun parseMap(o: JSONObject?): Map<String, FileEntry> {
            o ?: return emptyMap()
            val out = LinkedHashMap<String, FileEntry>()
            for (k in o.keys()) o.optJSONObject(k)?.let { out[k] = parse(it) }
            return out
        }

        fun mapToJson(files: Map<String, FileEntry>): JSONObject {
            val o = JSONObject()
            for ((k, v) in files.entries.sortedWith(compareBy(ByteOrder) { it.key })) o.put(k, v.toJson())
            return o
        }
    }
}

/** The keys of [o] not in [known], or null when there are none. */
internal fun extraOf(o: JSONObject, known: Set<String>): JSONObject? {
    var out: JSONObject? = null
    for (k in o.keys()) if (k !in known) {
        if (out == null) out = JSONObject()
        out.put(k, o.get(k))
    }
    return out
}

internal fun copyExtra(extra: JSONObject?, known: Set<String>): JSONObject {
    val o = JSONObject()
    extra?.let { e -> for (k in e.keys()) if (k !in known) o.put(k, e.get(k)) }
    return o
}

/** Paths sort by their UTF-8 bytes on every platform (Rust's and the JS reference's order). */
object ByteOrder : Comparator<String> {
    override fun compare(a: String, b: String): Int {
        val x = a.toByteArray(Charsets.UTF_8)
        val y = b.toByteArray(Charsets.UTF_8)
        val n = minOf(x.size, y.size)
        for (i in 0 until n) {
            val d = (x[i].toInt() and 0xff) - (y[i].toInt() and 0xff)
            if (d != 0) return d
        }
        return x.size - y.size
    }
}
