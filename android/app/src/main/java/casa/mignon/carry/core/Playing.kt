package casa.mignon.carry.core

/** One app event from Android's usage stats, as [Playing] needs it. */
data class AppEvent(val pkg: String, val cls: String, val type: Type, val time: Long) {
    enum class Type { RESUMED, PAUSED, STOPPED }
}

/**
 * "Pause while playing" (docs/options.md §4): which of a preset's apps is open now. An app is open
 * when one of its activities was resumed in the last 12 hours and not paused or stopped since.
 * Paired per activity: moving between an app's own screens resumes the next before the last stops.
 */
object Playing {
    const val WINDOW_MS = 12 * 3600_000L

    fun open(events: List<AppEvent>, apps: Collection<String>): Set<String> {
        val resumed = HashMap<Pair<String, String>, Boolean>()
        for (e in events.sortedBy { it.time }) {
            if (e.pkg !in apps) continue
            resumed[e.pkg to e.cls] = e.type == AppEvent.Type.RESUMED
        }
        return resumed.filterValues { it }.keys.mapTo(HashSet()) { it.first }
    }
}

/** The home page's one line, also the tile's subtitle and the widget's (docs/options.md §9). */
object HomeLine {
    /** [at]: how to say the time of the last sync; the widget gives a clock time (it isn't redrawn every minute) */
    fun of(
        syncing: Boolean, waiting: String, error: Boolean, lastSync: Long, now: Long,
        at: (Long) -> String = { ago(now - it) },
    ): String = when {
        syncing -> "Syncing"
        error -> "Something needs you."
        waiting.isNotEmpty() -> waiting
        lastSync <= 0 -> "Not synced yet."
        else -> "Synced " + at(lastSync)
    }

    fun ago(ms: Long): String {
        val min = ms / 60_000
        return when {
            min < 1 -> "just now"
            min < 60 -> "$min min ago"
            min < 24 * 60 -> "${min / 60} h ago"
            else -> "${min / (24 * 60)} d ago"
        }
    }
}
