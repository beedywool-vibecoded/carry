package casa.mignon.carry.core

import org.json.JSONArray
import org.json.JSONObject

/**
 * One entry of presets/presets.json (format 1 or 2), as Android needs it. [kind]: "" or "files"
 * (plain paths), "marker" (folders under [roots] holding [marker]), "ludusavi" (Linux only).
 */
data class Preset(
    val id: String,
    val name: String,
    val android: List<String>,
    val skip: List<String>,
    val kind: String = "",
    val group: String = "",
    /** Android packages of the apps that write these files ("Pause while playing") */
    val apps: List<String> = emptyList(),
    val marker: String = "",
    val roots: List<String> = emptyList(),
)

/** bridge.ts `Detected` */
data class Detected(val preset: String, val folder: String?, val blocked: Boolean, val others: List<String> = emptyList()) {
    fun toJson(): JSONObject = JSONObject().put("preset", preset).put("folder", folder ?: JSONObject.NULL)
        .put("blocked", blocked).put("others", JSONArray(others))
}

object Presets {
    fun parse(text: String): List<Preset> = JSONObject(text).optJSONArray("presets").objects().map { o ->
        val paths = o.optJSONObject("paths")?.optJSONArray("android").strings()
        Preset(
            id = o.optString("id"),
            name = o.optString("name"),
            android = paths,
            skip = o.optJSONArray("skip").strings(),
            kind = o.optString("kind"),
            group = o.optString("group"),
            apps = o.optJSONObject("apps")?.optJSONArray("android").strings(),
            marker = o.optString("marker"),
            // `roots` per platform like `paths`, or one list; a marker preset without roots searches its paths
            roots = (o.optJSONObject("roots")?.optJSONArray("android") ?: o.optJSONArray("roots")).strings().ifEmpty { paths },
        )
    }

    private fun JSONArray?.strings(): List<String> = this?.let { a -> (0 until a.length()).map { a.optString(it) } } ?: emptyList()
}

/**
 * Finds a preset's folder on this phone. Paths: the first candidate that is a readable folder wins;
 * a candidate under `$SD/Android/data/` can't be read by other apps on Android 11+, so when its app is
 * installed (or the folder is seen to exist) and nothing readable was found, it is reported
 * `blocked`: the UI shows the preset's moveHint. Markers: every folder up to 3 levels under the
 * roots that holds the marker (an `.obsidian` folder, `logseq/config.edn`), the first one detected.
 */
class Detector(
    private val sd: String,
    private val readableDir: (String) -> Boolean,
    private val exists: (String) -> Boolean,
    private val installed: (String) -> Boolean,
    /** The folders directly inside one, by name; null when it can't be read */
    private val subfolders: (String) -> List<String>? = { null },
) {
    fun detect(p: Preset): Detected = if (p.kind == "marker") marker(p) else paths(p)

    private fun expand(raw: String): String? = if (raw.startsWith("\$SD")) sd + raw.removePrefix("\$SD") else null

    private fun paths(p: Preset): Detected {
        val dataDir = "$sd/Android/data/"
        var blocked: String? = null
        for (raw in p.android) {
            val path = expand(raw) ?: continue
            if (readableDir(path)) return Detected(p.id, path, false)
            if (blocked == null && path.startsWith(dataDir)) {
                val pkg = path.removePrefix(dataDir).substringBefore('/')
                if (exists(path) || installed(pkg)) blocked = path
            }
        }
        return Detected(p.id, blocked, blocked != null)
    }

    private fun marker(p: Preset): Detected {
        if (p.marker.isEmpty()) return Detected(p.id, null, false)
        val found = ArrayList<String>()
        for (raw in p.roots) {
            val root = expand(raw) ?: continue
            if (!readableDir(root)) continue
            // Breadth first: the shallowest vault comes first, names in order at each level
            var level = listOf(root)
            for (depth in 0..MAX_DEPTH) {
                val next = ArrayList<String>()
                for (dir in level) {
                    if (exists("$dir/${p.marker}")) {
                        if (dir !in found) found += dir
                        continue
                    }
                    if (depth == MAX_DEPTH) continue
                    for (name in subfolders(dir).orEmpty().sorted()) {
                        // Hidden folders and Android/data hold no notes and cost the most to walk
                        if (name.startsWith(".") || "$dir/$name" == "$sd/Android") continue
                        next += "$dir/$name"
                    }
                }
                level = next
            }
        }
        return Detected(p.id, found.firstOrNull(), false, found.drop(1))
    }

    companion object {
        const val MAX_DEPTH = 3
    }
}
