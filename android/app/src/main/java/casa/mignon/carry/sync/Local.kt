package casa.mignon.carry.sync

import android.content.Context
import android.os.Build
import android.provider.Settings
import casa.mignon.carry.core.FileEntry
import casa.mignon.carry.core.Ids
import casa.mignon.carry.core.Library
import casa.mignon.carry.storage.NextcloudAccount
import casa.mignon.carry.storage.StorageKind
import org.json.JSONObject
import java.io.File

/** This device's own part of a sync: never on the storage. */
data class LocalSync(
    val folder: String?,
    val lastSync: Long = 0,
    val error: String = "",
    val waiting: Boolean = false,
    val files: Int = 0,
    val size: Long = 0,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("folder", folder ?: JSONObject.NULL).put("lastSync", lastSync).put("error", error)
        .put("waiting", waiting).put("files", files).put("size", size)

    companion object {
        fun parse(o: JSONObject) = LocalSync(
            if (o.isNull("folder")) null else o.optString("folder"),
            o.optLong("lastSync"), o.optString("error"), o.optBoolean("waiting"), o.optInt("files"), o.optLong("size"),
        )
    }
}

/** bridge.ts `Settings` minus keepVersions (shared, in carry.json). */
data class LocalSettings(val whenMode: String = "change", val every: Int = 60, val wifiOnly: Boolean = true)

/**
 * What Carry keeps on this phone: its id and name, the storage it uses, the settings, the last
 * library seen (so Status answers at once, offline too), each sync's folder and last result
 * (SharedPreferences `carry`), and each sync's base (a JSON file per sync in files/bases/).
 */
class Local(private val context: Context) {
    private val prefs = context.getSharedPreferences("carry", Context.MODE_PRIVATE)
    private val secrets = Secrets(context)
    private val basesDir = File(context.filesDir, "bases")

    val deviceId: String
        @Synchronized get() = prefs.getString("device.id", null) ?: Ids.random(8).also { prefs.edit().putString("device.id", it).apply() }

    var deviceName: String
        get() = prefs.getString("device.name", null) ?: defaultName()
        set(v) = prefs.edit().putString("device.name", v).apply()

    private fun defaultName(): String =
        runCatching { Settings.Global.getString(context.contentResolver, Settings.Global.DEVICE_NAME) }.getOrNull()
            ?.takeIf { it.isNotBlank() } ?: Build.MODEL

    // ---- Storage ----

    val storageKind: StorageKind? get() = StorageKind.of(prefs.getString("storage.kind", null))
    val account: String get() = prefs.getString("storage.account", "") ?: ""
    val nextcloud: NextcloudAccount?
        get() {
            val server = prefs.getString("nc.server", null) ?: return null
            val login = prefs.getString("nc.login", null) ?: return null
            val password = secrets.get("nc.password") ?: return null
            return NextcloudAccount(server, login, password)
        }

    fun setStorage(kind: StorageKind, account: String, nc: NextcloudAccount?) {
        prefs.edit()
            .putString("storage.kind", kind.id).putString("storage.account", account)
            .putString("nc.server", nc?.server).putString("nc.login", nc?.loginName)
            .apply()
        secrets.put("nc.password", nc?.appPassword)
    }

    fun forgetStorage() {
        prefs.edit().remove("storage.kind").remove("storage.account").remove("nc.server").remove("nc.login").remove("library").apply()
        secrets.put("nc.password", null)
        basesDir.deleteRecursively()
    }

    // ---- Settings ----

    var settings: LocalSettings
        get() = LocalSettings(
            prefs.getString("settings.when", "change") ?: "change",
            prefs.getInt("settings.every", 60),
            prefs.getBoolean("settings.wifiOnly", true),
        )
        set(s) = prefs.edit().putString("settings.when", s.whenMode).putInt("settings.every", s.every)
            .putBoolean("settings.wifiOnly", s.wifiOnly).apply()

    // ---- Library and syncs ----

    var library: Library?
        get() = prefs.getString("library", null)?.let { runCatching { Library.parse(it) }.getOrNull() }
        set(v) = prefs.edit().putString("library", v?.text()).apply()

    /** When this device last wrote itself into carry.json's devices (to keep that write rare) */
    var seenWritten: Long
        get() = prefs.getLong("device.seenWritten", 0)
        set(v) = prefs.edit().putLong("device.seenWritten", v).apply()

    @Synchronized
    fun syncs(): Map<String, LocalSync> {
        val o = prefs.getString("syncs", null)?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return emptyMap()
        return o.keys().asSequence().associateWith { LocalSync.parse(o.getJSONObject(it)) }
    }

    @Synchronized
    fun updateSync(id: String, change: (LocalSync) -> LocalSync?) {
        val all = syncs().toMutableMap()
        val next = change(all[id] ?: LocalSync(null))
        if (next == null) all.remove(id) else all[id] = next
        val o = JSONObject()
        for ((k, v) in all) o.put(k, v.toJson())
        prefs.edit().putString("syncs", o.toString()).commit()
    }

    // ---- Bases ----

    fun base(id: String): Map<String, FileEntry> {
        val f = File(basesDir, "$id.json")
        if (!f.exists()) return emptyMap()
        return runCatching { FileEntry.parseMap(JSONObject(f.readText())) }.getOrDefault(emptyMap())
    }

    fun setBase(id: String, base: Map<String, FileEntry>?) {
        val f = File(basesDir, "$id.json")
        if (base == null) {
            f.delete()
            return
        }
        basesDir.mkdirs()
        // Written beside, then renamed: a base cut in half would look like files removed here
        val tmp = File(basesDir, "$id.json.tmp")
        tmp.writeText(FileEntry.mapToJson(base).toString())
        tmp.renameTo(f)
    }
}
