package casa.mignon.carry.sync

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.os.Build
import android.os.Environment
import android.os.PowerManager
import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.Detected
import casa.mignon.carry.core.Detector
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.core.Ids
import casa.mignon.carry.core.Layout
import casa.mignon.carry.core.LibDevice
import casa.mignon.carry.core.LibSync
import casa.mignon.carry.core.Library
import casa.mignon.carry.core.MoveLibrary
import casa.mignon.carry.core.Preset
import casa.mignon.carry.core.Presets
import casa.mignon.carry.core.Restore
import casa.mignon.carry.core.Skip
import casa.mignon.carry.core.StateStore
import casa.mignon.carry.core.SyncRunner
import casa.mignon.carry.storage.DriveStorage
import casa.mignon.carry.storage.Messages
import casa.mignon.carry.storage.NextcloudAccount
import casa.mignon.carry.storage.NextcloudStorage
import casa.mignon.carry.storage.Storage
import casa.mignon.carry.storage.StorageKind
import casa.mignon.carry.storage.TokenSource
import casa.mignon.carry.storage.walk
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock

/**
 * Carry on this phone: the one place the plugin, the watcher, the worker and the boot receiver go
 * through. One run (or move, restore, library change) at a time: [lock].
 */
object Engine {
    /** Shown on the progress event only when a run has this many files to move */
    private const val BIG_RUN = 10
    /** carry.json's `seen` is written at most this often (every device writing it each run would clash) */
    private const val SEEN_EVERY_MS = 3600_000L
    /** A change the watcher sees this soon after Carry wrote that file is Carry's own */
    const val SELF_WRITE_MS = 30_000L
    private val FATAL = setOf(ErrorCode.AUTH, ErrorCode.OFFLINE, ErrorCode.SPACE)

    lateinit var app: Context
        private set
    lateinit var local: Local
        private set
    val executor: ExecutorService = Executors.newCachedThreadPool()
    private val lock = ReentrantLock()
    @Volatile private var running: String? = null
    @Volatile private var busy = false
    private var storage: Storage? = null
    private var storageKey: String? = null
    val selfWrites = ConcurrentHashMap<String, Long>()

    interface Listener {
        fun status(status: JSONObject)
        fun progress(label: String?, done: Int, total: Int)
    }

    private val listeners = CopyOnWriteArrayList<Listener>()

    @Synchronized
    fun init(context: Context) {
        if (::app.isInitialized) return
        app = context.applicationContext
        local = Local(app)
    }

    fun listen(l: Listener) = listeners.add(l)
    fun unlisten(l: Listener) = listeners.remove(l)

    fun emitStatus() {
        if (listeners.isEmpty()) return
        val s = status()
        listeners.forEach { it.status(s) }
    }

    private fun emitProgress(label: String?, done: Int = -1, total: Int = 0) = listeners.forEach { it.progress(label, done, total) }

    private fun now() = System.currentTimeMillis()

    // ---- Presets ----

    val presets: List<Preset> by lazy {
        runCatching { Presets.parse(app.assets.open("presets.json").bufferedReader().use { it.readText() }) }.getOrDefault(emptyList())
    }

    fun detect(): List<Detected> {
        @Suppress("DEPRECATION")
        val sd = Environment.getExternalStorageDirectory().absolutePath
        val d = Detector(
            sd,
            readableDir = { p -> File(p).let { it.isDirectory && it.canRead() && it.list() != null } },
            exists = { p -> File(p).exists() },
            installed = { pkg ->
                runCatching { app.packageManager.getPackageInfo(pkg, 0); true }.getOrDefault(false)
            },
        )
        return presets.map { d.detect(it) }
    }

    // ---- Access ----

    fun filesAccess(): Boolean = if (Build.VERSION.SDK_INT >= 30) {
        Environment.isExternalStorageManager()
    } else {
        app.checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED
    }

    fun notificationsAccess(): Boolean = Build.VERSION.SDK_INT < 33 ||
        app.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    fun batteryAccess(): Boolean = app.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(app.packageName)

    /** Mobile data (or no network at all): a 'wifiOnly' background run waits. */
    fun metered(): Boolean {
        val cm = app.getSystemService(ConnectivityManager::class.java)
        return cm.activeNetwork == null || cm.isActiveNetworkMetered
    }

    // ---- Status ----

    fun status(): JSONObject {
        val lib = local.library
        val kind = local.storageKind
        val me = local.deviceId
        val syncs = JSONArray()
        val mine = local.syncs()
        for (s in lib?.syncs.orEmpty()) {
            val l = mine[s.id] ?: LocalSync(null)
            val state = when {
                running == s.id -> "syncing"
                l.folder == null -> "off"
                l.error.isNotEmpty() -> "error"
                l.waiting -> "waiting"
                else -> "ok"
            }
            val others = lib!!.devices.filter { it.id != me && s.id in it.syncs }.map { it.name }
            syncs.put(
                JSONObject()
                    .put("id", s.id).put("name", s.name).put("preset", s.preset)
                    .put("folder", l.folder ?: JSONObject.NULL).put("state", state)
                    .put("lastSync", l.lastSync).put("error", l.error)
                    .put("files", l.files).put("size", l.size)
                    .put("devices", JSONArray(others)),
            )
        }
        val st = local.settings
        return JSONObject()
            .put("device", JSONObject().put("id", me).put("name", local.deviceName).put("platform", "android"))
            .put("storage", if (kind == null) JSONObject.NULL else JSONObject().put("kind", kind.id).put("account", local.account))
            .put("moved", lib?.moved?.to?.let { StorageKind.of(it)?.id } ?: JSONObject.NULL)
            .put("syncs", syncs)
            .put(
                "settings",
                JSONObject().put("when", st.whenMode).put("every", st.every).put("wifiOnly", st.wifiOnly)
                    .put("keepVersions", lib?.keepVersions ?: 10),
            )
            .put("access", JSONObject().put("files", filesAccess()).put("notifications", notificationsAccess()).put("battery", batteryAccess()))
            .put("busy", busy)
    }

    // ---- Storage ----

    @Synchronized
    private fun storageOrNull(): Storage? {
        val kind = local.storageKind ?: return null
        val key = kind.id + "|" + local.account
        if (key == storageKey) return storage
        storage = when (kind) {
            StorageKind.DRIVE -> driveStorage(local.account)
            StorageKind.NEXTCLOUD -> local.nextcloud?.let { NextcloudStorage(it.server, it.loginName, it.appPassword) }
        }
        storageKey = key
        return storage
    }

    fun driveStorage(email: String = ""): DriveStorage = DriveStorage(TokenSource { fresh -> DriveAuth.token(app, fresh) }, email = email)

    private fun requireStorage(): Storage {
        val kind = local.storageKind ?: throw CarryException(ErrorCode.AUTH, "Connect Google Drive or Nextcloud first.")
        return storageOrNull() ?: throw CarryException(ErrorCode.AUTH, Messages.auth(kind))
    }

    /** This device as carry.json lists it, with the syncs set up here. */
    private fun me(lib: Library, extra: Set<String> = emptySet(), drop: Set<String> = emptySet()): LibDevice {
        val ids = lib.syncs.map { it.id }.toSet()
        val here = local.syncs().filterValues { it.folder != null }.keys.filter { it in ids } + extra - drop
        return LibDevice(local.deviceId, local.deviceName, "android", now(), here.distinct().sorted())
    }

    /**
     * Uses [s] from now on: carry.json made if there is none, this device in it. Bases are kept for
     * the syncs this library has (the same library, moved here by another device); the others go.
     */
    fun connect(s: Storage, account: String, nc: NextcloudAccount?): JSONObject {
        withLock {
            val lib = StateStore.updateLibrary(s) { it.withDevice(me(it)) }
            val ids = lib.syncs.map { it.id }.toSet()
            for (id in local.syncs().keys) if (id !in ids) local.setBase(id, null)
            local.setStorage(s.kind, account, nc)
            local.library = lib
            local.seenWritten = now()
            synchronized(this) { storage = s; storageKey = s.kind.id + "|" + account }
        }
        Triggers.apply(app)
        emitStatus()
        kick(null)
        return status()
    }

    fun disconnect(): JSONObject {
        withLock {
            local.forgetStorage()
            synchronized(this) { storage = null; storageKey = null }
            for (id in local.syncs().keys) local.updateSync(id) { it.copy(lastSync = 0, error = "", waiting = false) }
        }
        Triggers.apply(app)
        return status().also { emitStatus() }
    }

    fun moveStorage(to: Storage, account: String, nc: NextcloudAccount?): JSONObject {
        withLock {
            val from = requireStorage()
            if (from.kind == to.kind && account == local.account) {
                throw CarryException(ErrorCode.IO, "Carry is already on this ${to.kind.label} account.")
            }
            val moved = try {
                MoveLibrary(from, to, local.deviceId, File(app.cacheDir, "move.tmp"), progress = { d, t ->
                    emitProgress("Copying to ${to.kind.label}", d, t)
                }).move()
            } finally {
                emitProgress(null)
            }
            local.setStorage(to.kind, account, nc)
            local.library = moved
            local.seenWritten = 0
            synchronized(this) { storage = to; storageKey = to.kind.id + "|" + account }
        }
        emitStatus()
        kick(null)
        return status()
    }

    // ---- Runs ----

    /** A run now, on any network (Sync now). Rejects with the first error that stopped it. */
    fun syncNow(id: String?): JSONObject {
        withLock {
            val err = runSyncs(id)
            if (err != null) throw err
        }
        Notifier.clear(app)
        return status()
    }

    /** A run in the background after setting something up (not reported as a failure notification). */
    fun kick(id: String?) {
        executor.execute {
            if (!lock.tryLock()) return@execute
            try {
                busy = true
                emitStatus()
                runCatching { runSyncs(id) }
            } finally {
                busy = false
                lock.unlock()
                emitStatus()
            }
        }
    }

    /**
     * The watcher's or the worker's run. False when it was left for later because of 'wifiOnly'
     * (the watcher runs again once on Wi-Fi). A failure posts one notification, except being
     * offline, which fixes itself.
     */
    fun runBackground(checkNetwork: Boolean): Boolean {
        if (local.storageKind == null) return true
        if (checkNetwork && local.settings.wifiOnly && metered()) return false
        if (!lock.tryLock()) return true
        try {
            busy = true
            emitStatus()
            val err = try {
                runSyncs(null)
            } catch (e: CarryException) {
                e
            }
            when {
                err == null -> Notifier.clear(app)
                err.code != ErrorCode.OFFLINE -> Notifier.failed(app, err.message ?: "")
            }
        } finally {
            busy = false
            lock.unlock()
            emitStatus()
        }
        return true
    }

    /** Every sync with a folder here (or only [only]); returns the first error, the run goes on past folder errors. */
    private fun runSyncs(only: String?): CarryException? {
        val s = requireStorage()
        val lib = refreshLibrary(s)
        if (lib.moved != null) return null
        var first: CarryException? = null
        var fatal: CarryException? = null
        val mine = local.syncs()
        for (sync in lib.syncs) {
            if (only != null && sync.id != only) continue
            val folder = mine[sync.id]?.folder
            if (folder == null) {
                if (only == null && fatal == null) runCatching { stats(s, sync.id) }
                continue
            }
            val stopped = fatal
            if (stopped != null) {
                // The storage itself failed: the other syncs would fail the same way, slowly
                local.updateSync(sync.id) { it.copy(error = stopped.message ?: "") }
                continue
            }
            running = sync.id
            emitStatus()
            var shown = false
            try {
                if (!filesAccess()) throw CarryException(ErrorCode.ACCESS, "Can't read this folder. Allow file access in Settings.")
                val skip = Skip(presets.firstOrNull { it.id == sync.preset }?.skip.orEmpty())
                val runner = SyncRunner(s, local.deviceId, lib.keepVersions, progress = { done, total ->
                    if (total >= BIG_RUN || shown) {
                        shown = true
                        emitProgress("Syncing ${sync.name}", done, total)
                    }
                })
                val touched: (File) -> Unit = { selfWrites[it.absolutePath] = now() }
                val r = runner.run(sync.id, FileFolder(File(folder), touched), skip, local.base(sync.id))
                local.setBase(sync.id, r.base)
                val live = r.state.liveFiles()
                local.updateSync(sync.id) {
                    it.copy(lastSync = now(), error = "", waiting = r.waiting, files = live.size, size = live.values.sumOf { e -> e.size })
                }
            } catch (e: Exception) {
                val c = asCarry(e)
                local.updateSync(sync.id) { it.copy(error = c.message ?: "", waiting = false) }
                if (first == null) first = c
                if (c.code in FATAL) fatal = c
            } finally {
                running = null
                // Every run ends with progress null, even one too short to have shown any
                emitProgress(null)
            }
        }
        val cutoff = now() - SELF_WRITE_MS
        selfWrites.values.removeIf { it < cutoff }
        return first
    }

    /** Files and bytes of a sync not set up here, for its card under "On your other devices". */
    private fun stats(s: Storage, id: String) {
        val live = StateStore.readState(s, id).first.liveFiles()
        local.updateSync(id) { it.copy(files = live.size, size = live.values.sumOf { e -> e.size }) }
    }

    /**
     * Reads carry.json; writes this device into it when something about it changed, or hourly for
     * `seen`. Syncs removed everywhere by another device stop here too.
     */
    private fun refreshLibrary(s: Storage): Library {
        val read = StateStore.readLibrary(s)?.first ?: Library()
        var lib = read
        if (read.moved == null) {
            val want = me(read)
            val have = read.device(want.id)
            if (have == null || have.name != want.name || have.syncs != want.syncs || now() - local.seenWritten > SEEN_EVERY_MS) {
                lib = StateStore.updateLibrary(s) { it.withDevice(me(it)) }
                local.seenWritten = now()
            }
        }
        val ids = lib.syncs.map { it.id }.toSet()
        for (id in local.syncs().keys) if (id !in ids) {
            local.updateSync(id) { null }
            local.setBase(id, null)
        }
        local.library = lib
        return lib
    }

    // ---- Library changes ----

    fun addSync(name: String, preset: String, folder: String): JSONObject {
        val id = Ids.random(8)
        withLock {
            checkFolder(folder)
            val s = requireStorage()
            val lib = StateStore.updateLibrary(s) { l ->
                val withSync = l.withSyncs(l.syncs + LibSync(id, name.trim().ifEmpty { "Saves" }, preset, now()))
                withSync.withDevice(me(withSync, extra = setOf(id)))
            }
            local.updateSync(id) { LocalSync(folder) }
            local.library = lib
        }
        Triggers.apply(app)
        kick(id)
        return status()
    }

    fun setFolder(id: String, folder: String): JSONObject {
        withLock {
            checkFolder(folder)
            val s = requireStorage()
            // The old base described another folder: merging the new one against it would read every
            // file missing here as removed. An empty base only ever copies and keeps versions.
            local.setBase(id, null)
            local.updateSync(id) { it.copy(folder = folder, error = "", waiting = false, lastSync = 0) }
            local.library = StateStore.updateLibrary(s) { it.withDevice(me(it, extra = setOf(id))) }
        }
        Triggers.apply(app)
        kick(id)
        return status()
    }

    fun renameSync(id: String, name: String): JSONObject {
        val clean = name.trim()
        if (clean.isEmpty()) throw CarryException(ErrorCode.IO, "A sync needs a name.")
        withLock {
            local.library = StateStore.updateLibrary(requireStorage()) { l ->
                l.withSyncs(l.syncs.map { if (it.id == id) LibSync(it.id, clean, it.preset, it.created).also { n -> n.extra = it.extra } else it })
            }
        }
        return status().also { emitStatus() }
    }

    fun removeSync(id: String, everywhere: Boolean): JSONObject {
        withLock {
            val s = requireStorage()
            local.updateSync(id) { null }
            local.setBase(id, null)
            local.library = StateStore.updateLibrary(s) { l ->
                val kept = if (everywhere) l.withSyncs(l.syncs.filter { it.id != id }) else l
                kept.withDevice(me(kept, drop = setOf(id)))
            }
            if (everywhere) s.delete(Layout.sync(id))
        }
        Triggers.apply(app)
        return status().also { emitStatus() }
    }

    fun versions(id: String): JSONArray {
        val s = requireStorage()
        val state = StateStore.readState(s, id).first
        val lib = local.library
        val out = JSONArray()
        for (v in state.versions.sortedByDescending { it.at }) {
            val size = v.size ?: runCatching { s.walk(Layout.versionDir(id, v.id)).sumOf { it.second.size } }.getOrDefault(0L)
            out.put(
                JSONObject().put("id", v.id).put("at", v.at)
                    .put("device", lib?.device(v.by)?.name ?: if (v.by == local.deviceId) local.deviceName else "Another device")
                    .put("reason", v.reason.id).put("files", v.files.size).put("size", size),
            )
        }
        return out
    }

    fun restore(id: String, version: String): JSONObject {
        withLock {
            val s = requireStorage()
            val keep = local.library?.keepVersions ?: 10
            try {
                Restore(s, local.deviceId, keep, progress = { d, t -> emitProgress("Restoring", d, t) }).restore(id, version)
            } finally {
                emitProgress(null)
            }
            // "Then a normal run downloads it"
            runSyncs(id)?.let { throw it }
        }
        return status()
    }

    fun setSettings(o: JSONObject): JSONObject {
        val old = local.settings
        val whenMode = o.optString("when", old.whenMode).takeIf { it in setOf("change", "schedule", "manual") } ?: old.whenMode
        val every = if (o.has("every")) o.optInt("every", old.every).coerceAtLeast(15) else old.every
        val wifiOnly = if (o.has("wifiOnly")) o.optBoolean("wifiOnly") else old.wifiOnly
        local.settings = LocalSettings(whenMode, every, wifiOnly)
        if (o.has("keepVersions")) {
            val keep = o.optInt("keepVersions").coerceAtLeast(0)
            withLock { local.library = StateStore.updateLibrary(requireStorage()) { it.withKeep(keep) } }
        }
        Triggers.apply(app)
        return status().also { emitStatus() }
    }

    fun renameDevice(name: String): JSONObject {
        val clean = name.trim()
        if (clean.isEmpty()) throw CarryException(ErrorCode.IO, "This phone needs a name.")
        local.deviceName = clean
        if (local.storageKind != null) {
            withLock { local.library = StateStore.updateLibrary(requireStorage()) { it.withDevice(me(it)) } }
        }
        return status().also { emitStatus() }
    }

    // ---- Helpers ----

    private fun checkFolder(path: String) {
        val f = File(path)
        if (!filesAccess() || !f.isDirectory || !f.canRead() || f.list() == null) {
            throw CarryException(ErrorCode.ACCESS, "Can't read this folder. Allow file access in Settings.")
        }
    }

    /** One thing at a time; the person's own actions wait a little for a run to end. */
    private inline fun <T> withLock(body: () -> T): T {
        if (!lock.tryLock(2, TimeUnit.MINUTES)) throw CarryException(ErrorCode.BUSY, "Carry is busy syncing. Try again in a moment.")
        busy = true
        emitStatus()
        try {
            return try {
                body()
            } catch (e: Exception) {
                throw asCarry(e)
            }
        } finally {
            busy = false
            lock.unlock()
            emitStatus()
        }
    }

    fun asCarry(e: Throwable): CarryException = when (e) {
        is CarryException -> e
        is SecurityException -> CarryException(ErrorCode.ACCESS, "Can't read this folder. Allow file access in Settings.", e)
        else -> CarryException(ErrorCode.IO, "Something went wrong. Try again.", e)
    }
}
