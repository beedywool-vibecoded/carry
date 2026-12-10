package casa.mignon.carry.sync

import android.app.Service
import android.content.Context
import android.content.Intent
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
import java.io.File
import java.nio.file.Files

/**
 * `change`: watches every sync's folder with FileObserver (one per folder inside: FileObserver isn't
 * recursive) and runs 10 s after the last change, once at start and every 6 hours. A foreground
 * service so Android keeps it; its notification is silent and minimised.
 */
class WatchService : Service() {
    private val handler = Handler(Looper.getMainLooper())
    private val observers = ArrayList<FileObserver>()
    /** A run was left for Wi-Fi ('wifiOnly' on mobile data) */
    @Volatile private var pending = false
    private var network: ConnectivityManager.NetworkCallback? = null

    private val runSoon = Runnable { run() }
    private val periodic = object : Runnable {
        override fun run() {
            this@WatchService.run()
            handler.postDelayed(this, EVERY_MS)
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        Engine.init(this)
        val cm = getSystemService(ConnectivityManager::class.java)
        network = object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(n: Network, caps: NetworkCapabilities) {
                if (pending && caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)) {
                    handler.removeCallbacks(runSoon)
                    handler.postDelayed(runSoon, 5_000)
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
        // Once at start (a little later: boot is busy), then every 6 hours
        handler.removeCallbacks(periodic)
        handler.postDelayed(periodic, START_DELAY_MS)
        return START_STICKY
    }

    override fun onDestroy() {
        handler.removeCallbacksAndMessages(null)
        unwatch()
        network?.let { runCatching { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(it) } }
        super.onDestroy()
    }

    private fun run() {
        Engine.executor.execute {
            val ran = runCatching { Engine.runBackground(checkNetwork = true) }.getOrDefault(true)
            handler.post {
                pending = !ran
                // New folders may have come with the run
                watch()
            }
        }
    }

    private fun changed(path: File, folderCreated: Boolean) {
        val at = Engine.selfWrites[path.absolutePath]
        if (at != null && System.currentTimeMillis() - at < Engine.SELF_WRITE_MS) return
        handler.post {
            if (folderCreated) watch()
            handler.removeCallbacks(runSoon)
            handler.postDelayed(runSoon, DEBOUNCE_MS)
        }
    }

    private fun watch() {
        unwatch()
        val roots = Engine.local.syncs().values.mapNotNull { it.folder }.map { File(it) }
        var count = 0
        for (root in roots) {
            val top = runCatching { root.canonicalFile }.getOrNull() ?: continue
            val stack = ArrayDeque(listOf(top))
            while (stack.isNotEmpty() && count < MAX_DIRS) {
                val dir = stack.removeLast()
                observers += observer(dir).also { it.startWatching() }
                count++
                dir.listFiles()?.forEach { f ->
                    if (f.isDirectory && !Files.isSymbolicLink(f.toPath())) stack.addLast(f)
                }
            }
        }
        if (count >= MAX_DIRS) Log.w("Carry", "Watching the first $MAX_DIRS folders only")
    }

    private fun unwatch() {
        observers.forEach { it.stopWatching() }
        observers.clear()
    }

    private fun observer(dir: File): FileObserver {
        val onEvent = { event: Int, name: String? ->
            if (name != null && !name.startsWith(".carry-")) {
                val type = event and FileObserver.ALL_EVENTS
                val f = File(dir, name)
                changed(f, type and (FileObserver.CREATE or FileObserver.MOVED_TO) != 0 && f.isDirectory)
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
        private const val EVERY_MS = 6 * 3600_000L
        private const val START_DELAY_MS = 15_000L
        private const val MAX_DIRS = 4000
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
