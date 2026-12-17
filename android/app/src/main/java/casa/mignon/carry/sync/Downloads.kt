package casa.mignon.carry.sync

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock

/**
 * The "Downloading" notification: there while a run downloads files, never for a check that finds
 * nothing or for files sent. A save takes a blink to download: it stays up [MIN_MS] so it can be seen.
 */
object Downloads {
    private const val MIN_MS = 3000L
    /** Android drops updates that come faster than a few a second */
    private const val EVERY_MS = 500L
    private val handler = Handler(Looper.getMainLooper())
    private var since = 0L
    private var last = 0L
    private var name: String? = null

    @Synchronized
    fun show(context: Context, sync: String, done: Int, total: Int) {
        handler.removeCallbacksAndMessages(null)
        val now = SystemClock.elapsedRealtime()
        if (name == null) since = now
        if (name == sync && now - last < EVERY_MS) return
        name = sync
        last = now
        Notifier.downloading(context, sync, done, total)
    }

    @Synchronized
    fun done(context: Context) {
        if (name == null) return
        handler.removeCallbacksAndMessages(null)
        handler.postDelayed({ end(context) }, (since + MIN_MS - SystemClock.elapsedRealtime()).coerceAtLeast(0))
    }

    @Synchronized
    private fun end(context: Context) {
        name = null
        Notifier.downloaded(context)
    }
}
