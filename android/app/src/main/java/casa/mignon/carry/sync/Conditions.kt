package casa.mignon.carry.sync

import android.app.AppOpsManager
import android.app.usage.UsageEvents
import android.app.usage.UsageStatsManager
import android.content.Context
import android.os.BatteryManager
import android.os.Build
import android.os.Process
import casa.mignon.carry.core.AppEvent
import casa.mignon.carry.core.Playing

/** What automatic runs wait for (docs/options.md §4): the charger, a game to close. */
object Conditions {
    fun charging(context: Context): Boolean = context.getSystemService(BatteryManager::class.java).isCharging

    /** Usage access, which "Pause while playing" needs (granted in Android's settings). */
    @Suppress("DEPRECATION")
    fun usageAccess(context: Context): Boolean {
        val ops = context.getSystemService(AppOpsManager::class.java)
        val mode = if (Build.VERSION.SDK_INT >= 29) {
            ops.unsafeCheckOpNoThrow(AppOpsManager.OPSTR_GET_USAGE_STATS, Process.myUid(), context.packageName)
        } else {
            ops.checkOpNoThrow(AppOpsManager.OPSTR_GET_USAGE_STATS, Process.myUid(), context.packageName)
        }
        return mode == AppOpsManager.MODE_ALLOWED
    }

    /** Which of [apps] is open now (last 12 hours of events); empty without usage access. */
    fun openApps(context: Context, apps: Collection<String>): Set<String> {
        if (apps.isEmpty() || !usageAccess(context)) return emptySet()
        val usm = context.getSystemService(UsageStatsManager::class.java)
        val now = System.currentTimeMillis()
        val events = usm.queryEvents(now - Playing.WINDOW_MS, now) ?: return emptySet()
        val out = ArrayList<AppEvent>()
        val e = UsageEvents.Event()
        while (events.hasNextEvent()) {
            events.getNextEvent(e)
            if (e.packageName !in apps) continue
            val type = when (e.eventType) {
                UsageEvents.Event.ACTIVITY_RESUMED -> AppEvent.Type.RESUMED
                UsageEvents.Event.ACTIVITY_PAUSED -> AppEvent.Type.PAUSED
                23 /* ACTIVITY_STOPPED, API 29 */ -> AppEvent.Type.STOPPED
                else -> continue
            }
            out += AppEvent(e.packageName, e.className ?: "", type, e.timeStamp)
        }
        return Playing.open(out, apps)
    }
}
