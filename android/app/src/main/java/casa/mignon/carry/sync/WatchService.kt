package casa.mignon.carry.sync

import android.app.KeyguardManager
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.Build
import android.os.FileObserver
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import androidx.core.content.ContextCompat
import casa.mignon.carry.core.Skip
import java.io.File
import java.nio.file.Files
import java.util.concurrent.Executors

/**
 * `change`: watches every sync's folder with FileObserver (one per folder inside: FileObserver isn't
 * recursive) and runs 10 s after the last change. Catch-ups (docs/sync.md) bring other devices'
 * changes: at start, when the phone is unlocked, when the network comes back, and a light check
 * every 5 minutes (only state.json's version is read). A foreground service so Android keeps it;
 * its notification is silent and minimised. No wake lock: a check doze delays is caught by the
 * unlock that ends it. Folders are walked on a thread of their own (a photo tree can hold thousands);
 * past [MAX_DIRS] folders the rest isn't watched but a run every [PARTIAL_MS] still sees it.
 */
class WatchService : Service() {
    private val handler = Handler(Looper.getMainLooper())
    /** Only touched on [walker] */
    private val observers = ArrayList<FileObserver>()
    private val walker = Executors.newSingleThreadExecutor()
    /** The folders being watched, to watch again only when they change */
    @Volatile private var watched: Set<String> = emptySet()
    /** Some folders weren't watched (too many): runs on a timer cover them */
    @Volatile private var partial = false
    private var lastPartialRun = 0L
    /** A run was left for Wi-Fi ('wifiOnly' on mobile data) */
    @Volatile private var pending = false
    private var network: ConnectivityManager.NetworkCallback? = null

    private val runSoon = Runnable { run() }
    private val check = object : Runnable {
        override fun run() {
            Engine.lightCheck()
            if (folders() != watched) watch()
            val now = System.currentTimeMillis()
            if (partial && now - lastPartialRun >= PARTIAL_MS) {
                lastPartialRun = now
                run()
            }
            handler.postDelayed(this, CHECK_MS)
        }
    }

    /** ACTION_USER_PRESENT and ACTION_SCREEN_ON only reach receivers registered at runtime */
    private val unlocked = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            when (intent.action) {
                Intent.ACTION_USER_PRESENT -> Engine.catchUp()
                // Without a lock screen (many handhelds) nothing is unlocked: the screen turning on counts
                Intent.ACTION_SCREEN_ON ->
                    if (!getSystemService(KeyguardManager::class.java).isKeyguardLocked) Engine.catchUp()
                // 'chargingOnly': what waited for the charger goes now
                Intent.ACTION_POWER_CONNECTED -> if (Engine.local.settings.chargingOnly) {
                    handler.removeCallbacks(runSoon)
                    handler.postDelayed(runSoon, NETWORK_SETTLE_MS)
                }
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        Engine.init(this)
        val filter = IntentFilter(Intent.ACTION_USER_PRESENT).apply {
            addAction(Intent.ACTION_SCREEN_ON)
            addAction(Intent.ACTION_POWER_CONNECTED)
        }
        ContextCompat.registerReceiver(this, unlocked, filter, ContextCompat.RECEIVER_NOT_EXPORTED)
        val cm = getSystemService(ConnectivityManager::class.java)
        network = object : ConnectivityManager.NetworkCallback() {
            private var current: Network? = null
            private var lost = false

            override fun onAvailable(n: Network) {
                // The first call only says which network there is; a later one after a loss, or another
                // network taking over (mobile data to Wi-Fi), is the network coming back
                val back = lost || (current != null && current != n)
                current = n
                lost = false
                if (back) handler.postDelayed({ Engine.catchUp() }, NETWORK_SETTLE_MS)
            }

            override fun onLost(n: Network) {
                if (n == current) lost = true
            }

            override fun onCapabilitiesChanged(n: Network, caps: NetworkCapabilities) {
                if (pending && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)) {
                    handler.removeCallbacks(runSoon)
                    handler.postDelayed(runSoon, NETWORK_SETTLE_MS)
                }
            }
        }.also { runCatching { cm.registerDefaultNetworkCallback(it) } }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val n = Notifier.watching(this)
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(Notifier.WATCH_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        } else {
            startForeground(Notifier.WATCH_ID, n)
        }
        watch()
        // A catch-up at start (a little later: boot is busy), then the light check every 5 minutes
        handler.removeCallbacks(check)
        handler.postDelayed({ Engine.catchUp() }, START_DELAY_MS)
        handler.postDelayed(check, CHECK_MS)
        return START_STICKY
    }

    override fun onDestroy() {
        handler.removeCallbacksAndMessages(null)
        walker.execute { unwatch() }
        walker.shutdown()
        runCatching { unregisterReceiver(unlocked) }
        network?.let { runCatching { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(it) } }
        super.onDestroy()
    }

    private fun run() {
        Engine.executor.execute {
            val ran = runCatching { Engine.runBackground(checkNetwork = true) }.getOrDefault(true)
            handler.post {
                pending = !ran
                // New folders may have come with the run
                if (folders() != watched) watch()
            }
        }
    }

    private fun folders(): Set<String> = Engine.local.syncs().values.mapNotNull { it.folder }.toSet()

    private fun changed(folderCreated: Boolean) {
        handler.post {
            if (folderCreated) watch()
            handler.removeCallbacks(runSoon)
            handler.postDelayed(runSoon, DEBOUNCE_MS)
        }
    }

    private fun watch() {
        val target = folders()
        watched = target
        // Off the main thread: walking a big tree takes seconds
        if (!walker.isShutdown) walker.execute { walk(target) }
    }

    private fun walk(target: Set<String>) {
        unwatch()
        if (target != watched) return
        val lib = Engine.local.library
        val presets = Engine.presets
        var count = 0
        var cut = false
        for ((id, l) in Engine.local.syncs()) {
            val root = l.folder ?: continue
            val sync = lib?.sync(id)
            val skip = Skip(presets.firstOrNull { it.id == sync?.preset }?.skip.orEmpty() + sync?.skip.orEmpty())
            val top = runCatching { File(root).canonicalFile }.getOrNull() ?: continue
            // Breadth first: past the cap, the shallow folders (where most changes are) are watched
            val queue = ArrayDeque(listOf(top to ""))
            while (queue.isNotEmpty()) {
                if (count >= MAX_DIRS || target != watched) {
                    cut = cut || count >= MAX_DIRS
                    break
                }
                val (dir, rel) = queue.removeFirst()
                observers += observer(dir).also { it.startWatching() }
                count++
                dir.listFiles()?.forEach { f ->
                    if (!f.isDirectory || Files.isSymbolicLink(f.toPath())) return@forEach
                    val r = if (rel.isEmpty()) f.name else "$rel/${f.name}"
                    if (!skip.skipsFolder(r)) queue.addLast(f to r)
                }
            }
        }
        partial = cut
        if (cut) Log.w("Carry", "Watching the first $MAX_DIRS folders; runs every ${PARTIAL_MS / 60000} min cover the rest")
    }

    private fun unwatch() {
        observers.forEach { it.stopWatching() }
        observers.clear()
    }

    private fun observer(dir: File): FileObserver {
        val onEvent = { event: Int, name: String? ->
            if (name != null) {
                val type = event and FileObserver.ALL_EVENTS
                val f = File(dir, name)
                if (Engine.ownWrites.foreign(f, type and FileObserver.CLOSE_WRITE != 0)) {
                    changed(type and (FileObserver.CREATE or FileObserver.MOVED_TO) != 0 && f.isDirectory)
                }
            }
        }
        return if (Build.VERSION.SDK_INT >= 29) {
            object : FileObserver(dir, MASK) {
                override fun onEvent(event: Int, path: String?) = onEvent(event, path)
            }
        } else {
            @Suppress("DEPRECATION")
            object : FileObserver(dir.path, MASK) {
                override fun onEvent(event: Int, path: String?) = onEvent(event, path)
            }
        }
    }

    companion object {
        private const val DEBOUNCE_MS = 10_000L
        private const val CHECK_MS = 5 * 60_000L
        private const val NETWORK_SETTLE_MS = 5_000L
        private const val START_DELAY_MS = 15_000L
        /** Under Android's inotify watch limit (8192 on the oldest kernels), shared with other apps */
        private const val MAX_DIRS = 6000
        private const val PARTIAL_MS = 30 * 60_000L
        private const val MASK = FileObserver.CLOSE_WRITE or FileObserver.MOVED_TO or FileObserver.MOVED_FROM or
            FileObserver.DELETE or FileObserver.CREATE

        fun start(context: Context) {
            runCatching { context.startForegroundService(Intent(context, WatchService::class.java)) }
                .onFailure { Log.w("Carry", "The watcher couldn't start", it) }
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, WatchService::class.java))
        }
    }
}
