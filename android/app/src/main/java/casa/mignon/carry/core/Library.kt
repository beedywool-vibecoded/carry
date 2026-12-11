package casa.mignon.carry.core

import org.json.JSONArray
import org.json.JSONObject

/**
 * carry.json's `syncs[]`. [skip], [crypto] and [replaces] are shared by every device
 * (docs/options.md §1): the person's skip patterns, the wrapped folder key of an encrypted sync,
 * and the sync this one took over when encryption was turned on or off.
 */
data class LibSync(
    val id: String,
    val name: String,
    val preset: String,
    val created: Long,
    val skip: List<String> = emptyList(),
    val crypto: CryptoInfo? = null,
    val replaces: String? = null,
) {
    var extra: JSONObject? = null

    val encrypted: Boolean get() = crypto != null

    fun toJson(): JSONObject {
        val o = copyExtra(extra, KEYS).put("id", id).put("name", name).put("preset", preset).put("created", created)
            .put("skip", JSONArray(skip)).put("crypto", crypto?.toJson() ?: JSONObject.NULL)
        if (replaces != null) o.put("replaces", replaces)
        return o
    }

    /** A changed copy that keeps the unknown keys. */
    fun with(name: String = this.name, skip: List<String> = this.skip, crypto: CryptoInfo? = this.crypto) =
        copy(name = name, skip = skip, crypto = crypto).also { it.extra = extra }

    companion object {
        private val KEYS = setOf("id", "name", "preset", "created", "skip", "crypto", "replaces")
        fun parse(o: JSONObject) = LibSync(
            o.optString("id"), o.optString("name"), o.optString("preset"), o.optLong("created"),
            o.optJSONArray("skip")?.let { a -> (0 until a.length()).map { a.optString(it) } } ?: emptyList(),
            if (o.isNull("crypto")) null else CryptoInfo.parse(o.optJSONObject("crypto")),
            o.optString("replaces").ifEmpty { null },
        ).also { it.extra = extraOf(o, KEYS) }
    }
}

/**
 * carry.json's `devices[]`. `syncs` (the ids set up on that device) is Carry Android's addition to
 * the contract: SyncInfo.devices needs it and nothing else on the storage says it.
 */
data class LibDevice(val id: String, val name: String, val platform: String, val seen: Long, val syncs: List<String> = emptyList()) {
    var extra: JSONObject? = null

    fun toJson(): JSONObject = copyExtra(extra, KEYS)
        .put("id", id).put("name", name).put("platform", platform).put("seen", seen).put("syncs", JSONArray(syncs))

    companion object {
        private val KEYS = setOf("id", "name", "platform", "seen", "syncs")
        fun parse(o: JSONObject) = LibDevice(
            o.optString("id"), o.optString("name"), o.optString("platform"), o.optLong("seen"),
            o.optJSONArray("syncs")?.let { a -> (0 until a.length()).map { a.optString(it) } } ?: emptyList(),
        ).also { it.extra = extraOf(o, KEYS) }
    }
}

data class Moved(val to: String, val at: Long, val by: String) {
    fun toJson(): JSONObject = JSONObject().put("to", to).put("at", at).put("by", by)
}

/** carry.json: the library. Unknown keys are kept as read (a newer Carry may add some). */
data class Library(
    val syncs: List<LibSync> = emptyList(),
    val devices: List<LibDevice> = emptyList(),
    val keepVersions: Int = 10,
    val moved: Moved? = null,
    val format: Int = 1,
) {
    var extra: JSONObject? = null

    fun sync(id: String) = syncs.firstOrNull { it.id == id }
    fun device(id: String) = devices.firstOrNull { it.id == id }

    fun withDevice(d: LibDevice): Library {
        val old = device(d.id)
        if (old != null) d.extra = old.extra
        val list = if (old == null) devices + d else devices.map { if (it.id == d.id) d else it }
        return copy(devices = list).also { it.extra = extra }
    }

    fun withSyncs(list: List<LibSync>) = copy(syncs = list).also { it.extra = extra }
    fun withKeep(n: Int) = copy(keepVersions = n).also { it.extra = extra }
    fun withMoved(m: Moved?) = copy(moved = m).also { it.extra = extra }

    fun toJson(): JSONObject {
        val o = copyExtra(extra, KEYS)
        o.put("format", format)
        o.put("syncs", JSONArray(syncs.map { it.toJson() }))
        o.put("devices", JSONArray(devices.map { it.toJson() }))
        o.put("keepVersions", keepVersions)
        o.put("moved", moved?.toJson() ?: JSONObject.NULL)
        return o
    }

    fun text(): String = toJson().toString(2)

    companion object {
        private val KEYS = setOf("format", "syncs", "devices", "keepVersions", "moved")

        fun parse(text: String): Library {
            val o = JSONObject(text)
            val syncs = o.optJSONArray("syncs").objects().map { LibSync.parse(it) }.filter { it.id.isNotEmpty() }
            val devices = o.optJSONArray("devices").objects().map { LibDevice.parse(it) }.filter { it.id.isNotEmpty() }
            val moved = o.optJSONObject("moved")?.let { Moved(it.optString("to"), it.optLong("at"), it.optString("by")) }
            return Library(syncs, devices, o.optInt("keepVersions", 10), moved, o.optInt("format", 1))
                .also { it.extra = extraOf(o, KEYS) }
        }
    }
}

internal fun JSONArray?.objects(): List<JSONObject> {
    this ?: return emptyList()
    return (0 until length()).mapNotNull { optJSONObject(it) }
}
