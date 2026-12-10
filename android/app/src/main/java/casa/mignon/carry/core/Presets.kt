package casa.mignon.carry.core

import org.json.JSONArray
import org.json.JSONObject

/** One entry of presets/presets.json, as Android needs it. */
data class Preset(val id: String, val name: String, val android: List<String>, val skip: List<String>)

/** bridge.ts `Detected` */
data class Detected(val preset: String, val folder: String?, val blocked: Boolean) {
    fun toJson(): JSONObject = JSONObject().put("preset", preset).put("folder", folder ?: JSONObject.NULL).put("blocked", blocked)
}

object Presets {
    fun parse(text: String): List<Preset> = JSONObject(text).optJSONArray("presets").objects().map { o ->
        Preset(
            o.optString("id"),
            o.optString("name"),
            o.optJSONObject("paths")?.optJSONArray("android").strings(),
            o.optJSONArray("skip").strings(),
        )
    }

    private fun JSONArray?.strings(): List<String> = this?.let { a -> (0 until a.length()).map { a.optString(it) } } ?: emptyList()
}

/**
 * Finds a preset's folder on this phone: the first candidate that is a readable folder wins. A
 * candidate under `$SD/Android/data/` can't be read by other apps on Android 11+, so when its app is
 * installed (or the folder is seen to exist) and nothing readable was found, it is reported
 * `blocked`: the UI shows the preset's moveHint.
 */
class Detector(
    private val sd: String,
    private val readableDir: (String) -> Boolean,
    private val exists: (String) -> Boolean,
    private val installed: (String) -> Boolean,
) {
    fun detect(p: Preset): Detected {
        val dataDir = "$sd/Android/data/"
        var blocked: String? = null
        for (raw in p.android) {
            if (!raw.startsWith("\$SD")) continue
            val path = sd + raw.removePrefix("\$SD")
            if (readableDir(path)) return Detected(p.id, path, false)
            if (blocked == null && path.startsWith(dataDir)) {
                val pkg = path.removePrefix(dataDir).substringBefore('/')
                if (exists(path) || installed(pkg)) blocked = path
            }
        }
        return Detected(p.id, blocked, blocked != null)
    }
}
