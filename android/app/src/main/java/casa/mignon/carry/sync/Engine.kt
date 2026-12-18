package casa.mignon.carry.sync

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.os.Build
import android.os.Environment
import android.os.PowerManager
import casa.mignon.carry.core.Action
import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.Crypto
import casa.mignon.carry.core.CatchUpGate
import casa.mignon.carry.core.Detected
import casa.mignon.carry.core.Detector
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.core.Ids
import casa.mignon.carry.core.Layout
import casa.mignon.carry.core.LibDevice
import casa.mignon.carry.core.LibSync
import casa.mignon.carry.core.Library
import casa.mignon.carry.core.LightCheck
import casa.mignon.carry.core.MoveLibrary
import casa.mignon.carry.core.Preset
import casa.mignon.carry.core.Presets
import casa.mignon.carry.core.Restore
import casa.mignon.carry.core.RunResult
import casa.mignon.carry.core.SealedStorage
import casa.mignon.carry.core.Skip
import casa.mignon.carry.core.StateStore
import casa.mignon.carry.core.SyncRunner
import casa.mignon.carry.storage.DriveStorage
import casa.mignon.carry.storage.LimitedStorage
import casa.mignon.carry.storage.TokenBucket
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
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.locks.ReentrantLock

/**
 * Carry on this phone: the one place the plugin, the watcher, the worker and the boot receiver go
 * through. One run (or move, restore, library change) at a time: [lock].
 */
object Engine {
    /** Shown on the progress event only when a run has this many files to move */
    private const val BIG_RUN = 10
    private const val PLAY_CHECK_S = 30L
    /** carry.json's `seen` is written at most this often (every device writing it each run would clash) */
    private const val SEEN_EVERY_MS = 3600_000L
    private const val LOOK_MS = 15_000L
    private const val PAUSED = "Paused. Tap Sync now to go on."
    /** A change the watcher sees this soon after Carry wrote that file is Carry's own */
    private val FATAL = setOf(ErrorCode.AUTH, ErrorCode.OFFLINE, ErrorCode.SPACE)

    lateinit var app: Context
        private set
    lateinit var local: Local
        private set
    val executor: ExecutorService = Executors.newCachedThreadPool()
    private val lock = ReentrantLock()
    @Volatile private var running: String? = null
    /** The sync whose run stops after its file in progress (pauseSync, removeSync) */
    @Volatile private var pausing: String? = null
    /** Syncs automatic runs skip until Sync now (pauseSync); this process only */
    private val paused: MutableSet<String> = ConcurrentHashMap.newKeySet()
    @Volatile private var busy = false
    private var storage: Storage? = null
    private var storageKey: String? = null
    /** What Carry wrote in the synced folders (the watcher reacts to everything else) */
    val ownWrites = OwnWrites()
    /** Why a sync waits now ("Waiting for the charger."), shown as SyncInfo.waiting */
    private val waits = ConcurrentHashMap<String, String>()
    /** Syncs waiting for one of their preset's apps to close → those apps */
    private val playWaits = ConcurrentHashMap<String, List<String>>()
    /** An automatic run was left for Wi-Fi ('wifiOnly' on mobile data): every folder says so */
    @Volatile private var wifiWait = false
    private val timer = Executors.newSingleThreadScheduledExecutor()
    private var playTask: ScheduledFuture<*>? = null
    /** One speed limit for every transfer together (Settings) */
    private val bucket = TokenBucket(0)

    interface Listener {
        fun status(status: JSONObject)
        /** [id]: the sync whose run this is */
        fun progress(label: String?, done: Int, total: Int, id: String?)
    }

    private val listeners = CopyOnWriteArrayList<Listener>()

    @Synchronized
    fun init(context: Context) {
        if (::app.isInitialized) return
        app = context.applicationContext
        local = Local(app)
        bucket.rate = local.settings.speedLimit * 1024L
    }

    fun listen(l: Listener) = listeners.add(l)
    fun unlisten(l: Listener) = listeners.remove(l)

    fun emitStatus() {
        // The tile and the widget follow every change, with the app open or not
        Surfaces.changed()
        if (listeners.isEmpty()) return
        val s = status()
        listeners.forEach { it.status(s) }
    }

    internal fun emitProgress(label: String?, done: Int = -1, total: Int = 0, id: String? = null) =
        listeners.forEach { it.progress(label, done, total, id) }

    internal fun now() = System.currentTimeMillis()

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
            subfolders = { p -> File(p).listFiles()?.filter { it.isDirectory }?.map { it.name } },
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
            val locked = s.encrypted && local.key(s.id) == null
            val waiting = waitingFor(s.id, l, locked)
            val state = when {
                running == s.id -> "syncing"
                l.folder == null -> "off"
                l.error.isNotEmpty() -> "error"
                waiting.isNotEmpty() -> "waiting"
                else -> "ok"
            }
            val others = lib!!.devices.filter { it.id != me && s.id in it.syncs }.map { it.name }
            syncs.put(
                JSONObject()
                    .put("id", s.id).put("name", s.name).put("preset", s.preset)
                    .put("folder", l.folder ?: JSONObject.NULL).put("state", state)
                    .put("lastSync", l.lastSync).put("error", l.error)
                    .put("files", l.files).put("size", l.size)
                    .put("devices", JSONArray(others))
                    .put("mode", l.mode.id).put("keepDeleted", l.keepDeleted).put("skip", JSONArray(s.skip))
                    .put("encrypted", s.encrypted).put("locked", locked).put("waiting", waiting),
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
                    .put("keepVersions", lib?.keepVersions ?: 10)
                    .put("chargingOnly", st.chargingOnly).put("pauseWhilePlaying", st.pauseWhilePlaying)
                    .put("notifyNew", st.notifyNew).put("speedLimit", st.speedLimit),
            )
            .put(
                "access",
                JSONObject().put("files", filesAccess()).put("notifications", notificationsAccess())
                    .put("battery", batteryAccess()).put("usage", Conditions.usageAccess(app)),
            )
            .put("busy", busy)
    }

    /** '' or why the sync waits, for people */
    private fun waitingFor(id: String, l: LocalSync, locked: Boolean): String = when {
        l.folder == null -> ""
        locked -> "Waiting for the passphrase."
        id in paused -> PAUSED
        wifiWait && local.settings.wifiOnly -> "Waiting for Wi-Fi."
        waits[id] != null -> waits[id]!!
        l.waiting -> "Waiting for a file to be written."
        else -> ""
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

    internal fun requireStorage(): Storage {
        val kind = local.storageKind ?: throw CarryException(ErrorCode.AUTH, "Connect Google Drive or Nextcloud first.")
        return storageOrNull() ?: throw CarryException(ErrorCode.AUTH, Messages.auth(kind))
    }

    /**
     * One sync's view of the storage: every transfer through the speed limit, and an encrypted sync's
     * names and content through its folder key. Rejects `locked` without the key here.
     */
    internal fun storageFor(sync: LibSync): Storage {
        val raw = LimitedStorage(requireStorage(), bucket)
        val c = sync.crypto ?: return raw
        if (c.v != 1) throw CarryException(ErrorCode.IO, "Update Carry to sync this folder.")
        val k = local.key(sync.id) ?: throw CarryException(ErrorCode.LOCKED, "Enter the passphrase to open this folder.")
        return SealedStorage(raw, sync.id, k)
    }

    internal fun syncOf(id: String): LibSync =
        local.library?.sync(id) ?: throw CarryException(ErrorCode.IO, "This folder is no longer in the library.")

    /** This device as carry.json lists it, with the syncs set up here. */
    internal fun me(lib: Library, extra: Set<String> = emptySet(), drop: Set<String> = emptySet()): LibDevice {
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
            waits.clear()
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
            val err = runSyncs(id?.let { setOf(it) }, automatic = false)
            if (err != null) throw err
        }
        Notifier.clear(app)
        return status()
    }

    /** A run in the background after setting something up (not reported as a failure notification). */
    fun kick(id: String?) {
        executor.execute {
            if (!hold()) return@execute
            try {
                runCatching { runSyncs(id?.let { setOf(it) }, automatic = false) }
            } finally {
                release()
            }
        }
    }

    /**
     * The watcher's or the worker's run, a catch-up's too. False when it was left for later because
     * of 'wifiOnly' (the watcher runs again once on Wi-Fi). A failure posts one notification, except
     * being offline, which fixes itself. When the engine is busy, another run is queued behind it.
     */
    fun runBackground(checkNetwork: Boolean, only: Set<String>? = null, catchUp: Boolean = false): Boolean {
        if (local.storageKind == null) return true
        if (checkNetwork && local.settings.wifiOnly && metered()) {
            if (!wifiWait) {
                wifiWait = true
                emitStatus()
            }
            return false
        }
        if (!hold()) {
            // A change seen while a run is going (the run may have passed that file already) gets its own
            if (catchUp || only == null) gate.requeue()
            return true
        }
        try {
            val err = try {
                runSyncs(only, automatic = true)
            } catch (e: CarryException) {
                e
            }
            when {
                err == null -> Notifier.clear(app)
                err.code == ErrorCode.OFFLINE -> gate.unreachable()
                else -> Notifier.failed(app, err.message ?: "")
            }
        } finally {
            release()
        }
        return true
    }

    // ---- Catch-ups (docs/sync.md, "When a device syncs") ----

    private val gate = CatchUpGate(System::currentTimeMillis)

    /** Catch-ups happen in 'change' and 'schedule' (the latter only when Carry is opened). */
    private fun catchingUp(): Boolean = local.storageKind != null && local.library?.moved == null &&
        local.settings.whenMode != "manual" && local.syncs().values.any { it.folder != null }

    /**
     * Carry opened, the phone unlocked, the network back, the watcher started: a normal run of every
     * sync in the background, at most once a minute, queued behind a run going on, Wi-Fi only when
     * 'wifiOnly'. Asked again within the minute, it's the light check: what another device just
     * sent still comes right away. Answers at once.
     */
    fun catchUp() {
        if (!catchingUp()) return
        if (local.settings.wifiOnly && metered()) return
        if (gate.ask()) executor.execute { runBackground(checkNetwork = true, catchUp = true) } else lightCheck()
    }

    private var looked = 0L

    /**
     * Carry opened: a catch-up. A device with no folder here (or in 'manual') catches up on nothing,
     * but it still needs the folders list, to show what the other devices added: carry.json only,
     * at most every 15 s.
     */
    fun opened() {
        if (catchingUp()) return catchUp()
        if (local.storageKind == null || now() - looked < LOOK_MS) return
        looked = now()
        executor.execute {
            if (!hold()) return@execute
            try {
                runCatching {
                    val lib = refreshLibrary(requireStorage())
                    if (lib.moved == null) {
                        for (sync in lib.syncs) if (local.syncs()[sync.id]?.folder == null) runCatching { stats(sync) }
                    }
                }
            } finally {
                release()
            }
        }
    }

    /**
     * The 5-minute light check: only state.json's version of each sync; a full run for the syncs
     * another device changed since this device's last run. Silent when it fails (offline, mostly);
     * skipped while a run is going (that run reads everything anyway).
     */
    fun lightCheck() {
        if (!catchingUp() || lock.isLocked) return
        if (local.settings.wifiOnly && metered()) return
        executor.execute {
            val changed = runCatching {
                val seen = local.syncs().filterValues { it.folder != null }.mapValues { it.value.seen }
                LightCheck.changed(requireStorage(), seen)
            }.getOrDefault(emptyList())
            if (changed.isNotEmpty()) runBackground(checkNetwork = true, only = changed.toSet())
        }
    }

    /** Takes the engine without waiting; the gate learns a run started. */
    private fun hold(): Boolean {
        if (!lock.tryLock()) return false
        gate.started()
        busy = true
        emitStatus()
        return true
    }

    /** Gives the engine back; a catch-up queued meanwhile starts now. */
    private fun release() {
        busy = false
        val queued = gate.ended()
        lock.unlock()
        emitStatus()
        if (queued) executor.execute { runBackground(checkNetwork = true, catchUp = true) }
    }

    /**
     * Every sync with a folder here (or only [only]); returns the first error, the run goes on past
     * folder errors. [automatic] runs (watcher, schedule, catch-ups) wait for the charger and for
     * games to close when the settings say so; Sync now never does.
     */
    private fun runSyncs(only: Set<String>?, automatic: Boolean): CarryException? {
        // Any run that goes ahead (Sync now included) settles what waited for Wi-Fi
        wifiWait = false
        val s = requireStorage()
        val lib = refreshLibrary(s)
        if (lib.moved != null) return null
        val settings = local.settings
        val mine = local.syncs()
        if (automatic && settings.chargingOnly && !Conditions.charging(app)) {
            for ((id, l) in mine) if (l.folder != null && (only == null || id in only)) waits[id] = "Waiting for the charger."
            return null
        }
        var first: CarryException? = null
        var fatal: CarryException? = null
        for (sync in lib.syncs) {
            if (only != null && sync.id !in only) continue
            val l = mine[sync.id]
            if (l?.folder == null) {
                if (only == null && fatal == null) runCatching { stats(sync) }
                continue
            }
            val stopped = fatal
            if (stopped != null) {
                // The storage itself failed: the other syncs would fail the same way, slowly
                local.updateSync(sync.id) { it.copy(error = stopped.message ?: "") }
                continue
            }
            waits.remove(sync.id)
            // Paused: automatic runs leave it; Sync now goes on with it
            if (automatic && sync.id in paused) continue
            paused.remove(sync.id)
            if (sync.encrypted && local.key(sync.id) == null) continue
            val preset = presets.firstOrNull { it.id == sync.preset }
            if (automatic && settings.pauseWhilePlaying && preset != null && preset.apps.isNotEmpty()) {
                if (Conditions.openApps(app, preset.apps).isNotEmpty()) {
                    waits[sync.id] = "Waiting for ${preset.name} to close."
                    playWaits[sync.id] = preset.apps
                    watchPlaying()
                    continue
                }
            }
            try {
                val r = runOne(sync, l, lib.keepVersions, null)
                if (automatic) tell(sync, r, lib)
            } catch (e: Exception) {
                val c = asCarry(e)
                if (c.code == ErrorCode.CANCELLED && sync.id in paused) continue
                local.updateSync(sync.id) { it.copy(error = c.message ?: "", waiting = false) }
                if (first == null) first = c
                if (c.code in FATAL) fatal = c
            }
        }
        return first
    }

    /**
     * One run of one sync set up here, its result kept. [label]: always show progress with it
     * ("Encrypting"); else "Syncing <name>" for a run of 10 files or more.
     */
    internal fun runOne(sync: LibSync, l: LocalSync, keepVersions: Int, label: String?): RunResult {
        running = sync.id
        emitStatus()
        var shown = false
        try {
            if (!filesAccess()) throw CarryException(ErrorCode.ACCESS, "Can't read this folder. Allow file access in Settings.")
            val preset = presets.firstOrNull { it.id == sync.preset }
            val skip = Skip(preset?.skip.orEmpty() + sync.skip)
            val st = storageFor(sync)
            val runner = SyncRunner(
                st, local.deviceId, keepVersions,
                progress = { done, total ->
                    if (label != null || total >= BIG_RUN || shown) {
                        shown = true
                        emitProgress(label ?: "Syncing ${sync.name}", done, total, sync.id)
                    }
                },
                downloading = { done, total -> Downloads.show(app, sync.name, done, total) },
                options = l.options,
                journal = local.journal(sync.id),
                stopped = { pausing == sync.id },
            )
            val r = runner.run(sync.id, FileFolder(File(l.folder!!), ownWrites), skip, local.base(sync.id))
            local.setBase(sync.id, r.base)
            val live = r.state.liveFiles()
            // What the light check compares with; unknown ("") means the next check runs it
            val seen = runCatching { st.version(Layout.state(sync.id)) }.getOrNull().orEmpty()
            local.updateSync(sync.id) {
                it.copy(
                    lastSync = now(), error = "", waiting = r.waiting, files = live.size,
                    size = live.values.sumOf { e -> e.size }, seen = seen,
                )
            }
            return r
        } finally {
            running = null
            if (pausing == sync.id) pausing = null
            Downloads.done(app)
            // Every run ends with progress null, even one too short to have shown any
            emitProgress(null)
        }
    }

    /** A background run's quiet notifications: new files (when asked for) and a lost conflict. */
    private fun tell(sync: LibSync, r: RunResult, lib: Library) {
        val down = r.steps.filter { it.action == Action.DOWNLOAD || it.action == Action.KEEP_LOCAL }
        if (local.settings.notifyNew && down.isNotEmpty()) {
            val from = down.mapNotNull { r.state.files[it.path]?.by }.toSet()
            val who = if (from.size == 1) lib.device(from.first())?.name ?: "another device" else "your other devices"
            val files = if (down.size == 1) "1 new file" else "${down.size} new files"
            Notifier.newFiles(app, sync.id, "${sync.name}: $files from $who.")
        }
        if (r.steps.any { it.action == Action.KEEP_LOCAL }) Notifier.conflict(app, sync.id, sync.name)
    }

    /** While a sync waits for a game to close: every 30 s, and a run as soon as it closed. */
    private fun watchPlaying() = synchronized(timer) {
        if (playTask != null) return@synchronized
        playTask = timer.scheduleWithFixedDelay({
            val ready = playWaits.filter { (_, apps) -> Conditions.openApps(app, apps).isEmpty() }.keys
            ready.forEach { playWaits.remove(it) }
            if (playWaits.isEmpty()) synchronized(timer) {
                playTask?.cancel(false)
                playTask = null
            }
            if (ready.isNotEmpty()) runCatching { runBackground(checkNetwork = true, only = ready.toSet()) }
        }, PLAY_CHECK_S, PLAY_CHECK_S, TimeUnit.SECONDS)
    }

    /** Files and bytes of a sync not set up here, for its card under "On your other devices". */
    private fun stats(sync: LibSync) {
        if (sync.encrypted && local.key(sync.id) == null) return
        val live = StateStore.readState(storageFor(sync), sync.id).first.liveFiles()
        local.updateSync(sync.id) { it.copy(files = live.size, size = live.values.sumOf { e -> e.size }) }
    }

    /**
     * Reads carry.json; writes this device into it when something about it changed, or hourly for
     * `seen`. Syncs removed everywhere by another device stop here too.
     */
    internal fun refreshLibrary(s: Storage): Library {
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
        val mine = local.syncs()
        for ((id, l) in mine) if (id !in ids) {
            // Encryption turned on or off elsewhere: the folder moves over to the sync that replaced
            // this one (an empty base: a first run, nothing deleted), asking for the passphrase if any
            val next = lib.syncs.firstOrNull { it.replaces == id }
            if (next != null && l.folder != null && mine[next.id]?.folder == null) {
                local.updateSync(next.id) { LocalSync(l.folder, mode = l.mode, keepDeleted = l.keepDeleted) }
                local.setBase(next.id, null)
            }
            forget(id)
        }
        local.library = lib
        return lib
    }

    /** Everything this device kept about a sync. */
    internal fun forget(id: String) {
        local.updateSync(id) { null }
        local.setBase(id, null)
        local.journal(id).clear()
        local.setKey(id, null)
        waits.remove(id)
        playWaits.remove(id)
    }

    // ---- Library changes ----

    fun addSync(name: String, preset: String, folder: String, passphrase: String?): JSONObject {
        val id = Ids.random(8)
        // PBKDF2 takes a moment: before taking the engine
        val crypto = passphrase?.let { checkPassphrase(it); Crypto.create(it) }
        withLock {
            checkFolder(folder)
            val s = requireStorage()
            val lib = StateStore.updateLibrary(s) { l ->
                val withSync = l.withSyncs(l.syncs + LibSync(id, name.trim().ifEmpty { "Saves" }, preset, now(), crypto = crypto?.second))
                withSync.withDevice(me(withSync, extra = setOf(id)))
            }
            crypto?.let { local.setKey(id, it.first) }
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
            local.journal(id).clear()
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
                l.withSyncs(l.syncs.map { if (it.id == id) it.with(name = clean) else it })
            }
        }
        return status().also { emitStatus() }
    }

    /** docs/bridge.md: its run stops after the file in progress, automatic runs leave it until Sync now. */
    fun pauseSync(id: String): JSONObject {
        paused += id
        if (running == id) pausing = id
        return status().also { emitStatus() }
    }

    fun removeSync(id: String, everywhere: Boolean): JSONObject {
        // Its run going on stops first, so this doesn't wait for the whole folder
        paused += id
        if (running == id) pausing = id
        withLock {
            val s = requireStorage()
            forget(id)
            local.library = StateStore.updateLibrary(s) { l ->
                val kept = if (everywhere) l.withSyncs(l.syncs.filter { it.id != id }) else l
                kept.withDevice(me(kept, drop = setOf(id)))
            }
            if (everywhere) s.delete(Layout.sync(id))
        }
        paused -= id
        Triggers.apply(app)
        return status().also { emitStatus() }
    }

    fun versions(id: String): JSONArray {
        val s = storageFor(syncOf(id))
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
            val s = storageFor(syncOf(id))
            val keep = local.library?.keepVersions ?: 10
            try {
                Restore(s, local.deviceId, keep, progress = { d, t -> emitProgress("Restoring", d, t) }).restore(id, version)
            } finally {
                emitProgress(null)
            }
            // "Then a normal run downloads it"
            runSyncs(setOf(id), automatic = false)?.let { throw it }
        }
        return status()
    }

    fun setSettings(o: JSONObject): JSONObject {
        val old = local.settings
        val whenMode = o.optString("when", old.whenMode).takeIf { it in setOf("change", "schedule", "manual") } ?: old.whenMode
        val every = if (o.has("every")) o.optInt("every", old.every).coerceAtLeast(15) else old.every
        fun flag(k: String, d: Boolean) = if (o.has(k)) o.optBoolean(k) else d
        val speed = if (o.has("speedLimit")) o.optInt("speedLimit").coerceAtLeast(0) else old.speedLimit
        val next = LocalSettings(
            whenMode, every, flag("wifiOnly", old.wifiOnly), flag("chargingOnly", old.chargingOnly),
            flag("pauseWhilePlaying", old.pauseWhilePlaying), flag("notifyNew", old.notifyNew), speed,
        )
        local.settings = next
        bucket.rate = speed * 1024L
        if (!next.chargingOnly) waits.values.removeIf { it == "Waiting for the charger." }
        if (!next.pauseWhilePlaying) {
            playWaits.keys.forEach { waits.remove(it) }
            playWaits.clear()
        }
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

    internal fun checkFolder(path: String) {
        val f = File(path)
        if (!filesAccess() || !f.isDirectory || !f.canRead() || f.list() == null) {
            throw CarryException(ErrorCode.ACCESS, "Can't read this folder. Allow file access in Settings.")
        }
    }

    internal fun checkPassphrase(p: String) {
        if (p.length < 8) throw CarryException(ErrorCode.LOCKED, "A passphrase needs 8 characters or more.")
    }

    /** One thing at a time; the person's own actions wait a little for a run to end. */
    /** [withLock] for the other files of the engine (EngineOptions.kt). */
    internal fun <T> locked(body: () -> T): T = withLock(body)

    private inline fun <T> withLock(body: () -> T): T {
        if (!lock.tryLock(2, TimeUnit.MINUTES)) throw CarryException(ErrorCode.BUSY, "Carry is busy syncing. Try again in a moment.")
        gate.started()
        busy = true
        emitStatus()
        try {
            return try {
                body()
            } catch (e: Exception) {
                throw asCarry(e)
            }
        } finally {
            release()
        }
    }

    fun asCarry(e: Throwable): CarryException = when (e) {
        is CarryException -> e
        is SecurityException -> CarryException(ErrorCode.ACCESS, "Can't read this folder. Allow file access in Settings.", e)
        else -> CarryException(ErrorCode.IO, "Something went wrong. Try again.", e)
    }
}
