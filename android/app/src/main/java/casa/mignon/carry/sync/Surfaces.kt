package casa.mignon.carry.sync

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.drawable.Icon
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import android.text.format.DateFormat
import android.text.format.DateUtils
import android.view.View
import android.widget.RemoteViews
import casa.mignon.carry.MainActivity
import casa.mignon.carry.R
import casa.mignon.carry.core.HomeLine
import org.json.JSONObject
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * The tile and the widget (docs/options.md §9): both show what the home page's line says, from
 * Engine.status(). [changed] is called on every status change, debounced: a run's many changes
 * redraw them once.
 */
object Surfaces {
    private val handler = Handler(Looper.getMainLooper())
    private const val DEBOUNCE_MS = 1500L
    const val MAX_SYNCS = 4
    private val redraw = Runnable { draw() }

    fun changed() {
        handler.removeCallbacks(redraw)
        handler.postDelayed(redraw, DEBOUNCE_MS)
    }

    private fun draw() {
        val ctx = Engine.app
        Engine.executor.execute {
            runCatching { TileService.requestListeningState(ctx, ComponentName(ctx, CarryTile::class.java)) }
            runCatching { CarryWidget.update(ctx) }
        }
    }

    /** One line per sync: its name and state, the home line of the whole. */
    data class Line(val id: String, val name: String, val text: String)

    /** "at 18:24" (the phone's 12 or 24 h), "on 17 Dec" before today: stays true between two redraws */
    private fun clock(context: Context, t: Long): String =
        if (DateUtils.isToday(t)) "at " + DateFormat.getTimeFormat(context).format(Date(t))
        else "on " + SimpleDateFormat("d MMM", Locale.ENGLISH).format(Date(t))

    private fun line(syncing: Boolean, waiting: String, error: Boolean, lastSync: Long, clock: Context?): String {
        val now = System.currentTimeMillis()
        return if (clock == null) HomeLine.of(syncing, waiting, error, lastSync, now)
        else HomeLine.of(syncing, waiting, error, lastSync, now) { clock(clock, it) }
    }

    /** With [clock], the time of the last sync is a clock time (the widget). */
    fun lines(status: JSONObject, clock: Context? = null): List<Line> {
        val syncs = status.optJSONArray("syncs") ?: return emptyList()
        return (0 until syncs.length()).map { syncs.getJSONObject(it) }
            .filter { !it.isNull("folder") }
            .map { s ->
                val st = s.optString("state")
                Line(
                    s.optString("id"), s.optString("name"),
                    line(st == "syncing", s.optString("waiting"), st == "error", s.optLong("lastSync"), clock),
                )
            }
    }

    fun home(status: JSONObject, clock: Context? = null): String {
        if (status.isNull("storage")) return "Not connected."
        val syncs = status.optJSONArray("syncs")
        val all = (0 until (syncs?.length() ?: 0)).map { syncs!!.getJSONObject(it) }.filter { !it.isNull("folder") }
        if (all.isEmpty()) return "No folders yet."
        val waiting = all.map { it.optString("waiting") }.firstOrNull { it.isNotEmpty() }.orEmpty()
        return line(
            all.any { it.optString("state") == "syncing" } || status.optBoolean("busy"),
            waiting,
            all.any { it.optString("state") == "error" },
            all.minOf { it.optLong("lastSync") },
            clock,
        )
    }

    fun syncNow(context: Context) {
        Engine.init(context)
        Engine.executor.execute {
            runCatching { Engine.syncNow(null) }.onFailure { Notifier.failed(context, Engine.asCarry(it).message ?: "") }
        }
    }

    fun open(context: Context, path: String?, code: Int): PendingIntent = PendingIntent.getActivity(
        context, code,
        Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .apply { if (path != null) putExtra(MainActivity.OPEN, path) },
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )
}

/** Quick Settings: "Carry", the home line, tap = Sync now (any network), long press opens the app. */
class CarryTile : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        Engine.init(this)
        val tile = qsTile ?: return
        Engine.executor.execute {
            val status = runCatching { Engine.status() }.getOrNull()
            val line = status?.let { Surfaces.home(it) } ?: ""
            val connected = status != null && !status.isNull("storage")
            val syncing = status?.let { s -> Surfaces.lines(s).any { it.text == "Syncing" } } ?: false
            android.os.Handler(mainLooper).post {
                tile.label = getString(R.string.tile_label)
                if (Build.VERSION.SDK_INT >= 29) tile.subtitle = line
                tile.icon = Icon.createWithResource(this, R.drawable.ic_carry_glyph)
                tile.state = when {
                    !connected -> Tile.STATE_UNAVAILABLE
                    syncing -> Tile.STATE_ACTIVE
                    else -> Tile.STATE_INACTIVE
                }
                tile.updateTile()
            }
        }
    }

    override fun onClick() {
        super.onClick()
        Surfaces.syncNow(this)
        qsTile?.let {
            it.state = Tile.STATE_ACTIVE
            if (Build.VERSION.SDK_INT >= 29) it.subtitle = "Syncing"
            it.updateTile()
        }
    }
}

/** The home screen widget: the app's name and mark, up to 4 syncs, Sync now. */
class CarryWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        Engine.init(context)
        val pending = goAsync()
        Engine.executor.execute {
            try {
                update(context)
            } finally {
                pending.finish()
            }
        }
    }

    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == SYNC_NOW) Surfaces.syncNow(context) else super.onReceive(context, intent)
    }

    companion object {
        const val SYNC_NOW = "casa.mignon.carry.SYNC_NOW"
        private val ROWS = intArrayOf(R.id.sync1, R.id.sync2, R.id.sync3, R.id.sync4)
        private val NAMES = intArrayOf(R.id.name1, R.id.name2, R.id.name3, R.id.name4)
        private val STATES = intArrayOf(R.id.state1, R.id.state2, R.id.state3, R.id.state4)

        fun update(context: Context) {
            Engine.init(context)
            val manager = AppWidgetManager.getInstance(context)
            val ids = manager.getAppWidgetIds(ComponentName(context, CarryWidget::class.java))
            if (ids.isEmpty()) return
            val status = runCatching { Engine.status() }.getOrNull() ?: return
            val v = RemoteViews(context.packageName, R.layout.widget)
            v.setTextViewText(R.id.home, Surfaces.home(status, context))
            v.setOnClickPendingIntent(R.id.header, Surfaces.open(context, null, 0))
            val now = PendingIntent.getBroadcast(
                context, 1, Intent(context, CarryWidget::class.java).setAction(SYNC_NOW),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            v.setOnClickPendingIntent(R.id.sync_now, now)
            val lines = Surfaces.lines(status, context).take(Surfaces.MAX_SYNCS)
            for (i in ROWS.indices) {
                val l = lines.getOrNull(i)
                if (l == null) {
                    v.setViewVisibility(ROWS[i], View.GONE)
                    continue
                }
                v.setViewVisibility(ROWS[i], View.VISIBLE)
                v.setTextViewText(NAMES[i], l.name)
                v.setTextViewText(STATES[i], l.text)
                v.setOnClickPendingIntent(ROWS[i], Surfaces.open(context, "/sync/${l.id}", 10 + i))
            }
            manager.updateAppWidget(ids, v)
        }
    }
}
