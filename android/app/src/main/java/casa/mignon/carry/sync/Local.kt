package casa.mignon.carry.sync

import android.content.Context
import android.os.Build
import android.provider.Settings
import casa.mignon.carry.core.FileEntry
import casa.mignon.carry.core.Ids
import casa.mignon.carry.core.Journal
import casa.mignon.carry.core.Library
import casa.mignon.carry.core.Mode
import casa.mignon.carry.core.SyncOptions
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
    /** state.json's version (Storage.version) right after this device's last run: the light check's reference */
    val seen: String = "",
    /** docs/options.md §2: this device's part, never shared */
    val mode: Mode = Mode.BOTH,
    val keepDeleted: Boolean = true,
) {
    val options get() = SyncOptions(mode, keepDeleted)

    fun toJson(): JSONObject = JSONObject()
        .put("folder", folder ?: JSONObject.NULL).put("lastSync", lastSync).put("error", error)
        .put("waiting", waiting).put("files", files).put("size", size).put("seen", seen)
        .put("mode", mode.id).put("keepDeleted", keepDeleted)

    companion object {
        fun parse(o: JSONObject) = LocalSync(
            if (o.isNull("folder")) null else o.optString("folder"),
            o.optLong("lastSync"), o.optString("error"), o.optBoolean("waiting"), o.optInt("files"), o.optLong("size"), o.optString("seen"),
            Mode.of(o.optString("mode")), o.optBoolean("keepDeleted", true),
        )
    }
}

/** bridge.ts `Settings` minus keepVersions (shared, in carry.json). */
data class LocalSettings(
    val whenMode: String = "change",
    val every: Int = 60,
    val wifiOnly: Boolean = true,
    /** docs/options.md §4 */
    val chargingOnly: Boolean = false,
    val pauseWhilePlaying: Boolean = false,
    val notifyNew: Boolean = false,
    /** KB/s, 0 for none */
    val speedLimit: Int = 0,
)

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
        journalsDir.deleteRecursively()
    }

    // ---- Folder keys of encrypted syncs (wrapped by the Keystore key, like the app password) ----

    fun key(id: String): ByteArray? = secrets.get("key.$id")?.let { runCatching { java.util.Base64.getDecoder().decode(it) }.getOrNull() }

    fun setKey(id: String, k: ByteArray?) = secrets.put("key.$id", k?.let { java.util.Base64.getEncoder().encodeToString(it) })

    // ---- Run journals (core/Journal.kt): one file of JSON lines per sync ----

    private val journalsDir = File(context.filesDir, "journals")

    fun journal(id: String): Journal = object : Journal {
        private val f = File(journalsDir, "$id.jsonl")

        override fun lines(): List<JSONObject> = if (!f.exists()) emptyList() else
            f.readLines().mapNotNull { runCatching { JSONObject(it) }.getOrNull() }

        override fun append(line: JSONObject) {
            journalsDir.mkdirs()
            java.io.FileOutputStream(f, true).use { it.write((line.toString() + "\n").toByteArray()) }
        }

        override fun clear() {
            f.delete()
        }
    }

    // ---- Settings ----

    var settings: LocalSettings
        get() = LocalSettings(
            prefs.getString("settings.when", "change") ?: "change",
            prefs.getInt("settings.every", 60),
            prefs.getBoolean("settings.wifiOnly", true),
            prefs.getBoolean("settings.chargingOnly", false),
            prefs.getBoolean("settings.pauseWhilePlaying", false),
            prefs.getBoolean("settings.notifyNew", false),
            prefs.getInt("settings.speedLimit", 0),
        )
        set(s) = prefs.edit().putString("settings.when", s.whenMode).putInt("settings.every", s.every)
            .putBoolean("settings.wifiOnly", s.wifiOnly).putBoolean("settings.chargingOnly", s.chargingOnly)
            .putBoolean("settings.pauseWhilePlaying", s.pauseWhilePlaying).putBoolean("settings.notifyNew", s.notifyNew)
            .putInt("settings.speedLimit", s.speedLimit).apply()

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
