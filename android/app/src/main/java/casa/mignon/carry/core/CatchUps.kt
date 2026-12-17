package casa.mignon.carry.core

import casa.mignon.carry.storage.Storage

/**
 * When a catch-up may start (docs/sync.md, "Catch-ups"): at most one a minute, because unlock,
 * network and opening Carry often come together; never beside a run: asked while one is going, it
 * is queued and starts when that run ends. Pure: the engine says when runs start and end.
 */
class CatchUpGate(private val clock: () -> Long, private val gapMs: Long = GAP_MS) {
    private var last = Long.MIN_VALUE / 2
    private var busy = false
    private var queued = false

    /** True: start a catch-up now (the caller then marks the run with [started] / [ended]). */
    @Synchronized
    fun ask(): Boolean {
        if (clock() - last < gapMs) return false
        if (busy) {
            queued = true
            return false
        }
        last = clock()
        return true
    }

    /** A run (of any kind) took the engine. */
    @Synchronized
    fun started() {
        busy = true
    }

    /** The run ended. True: a catch-up was queued meanwhile and should start now. */
    @Synchronized
    fun ended(): Boolean {
        busy = false
        if (!queued) return false
        queued = false
        last = clock()
        return true
    }

    /** The run couldn't reach the storage: it doesn't count, the network coming back may try at once. */
    @Synchronized
    fun unreachable() {
        last = Long.MIN_VALUE / 2
    }

    /** A catch-up that was allowed found the engine busy after all: it waits for the run to end. */
    @Synchronized
    fun requeue() {
        queued = true
    }

    companion object {
        const val GAP_MS = 60_000L
    }
}

/**
 * The 5-minute light check: per sync, only state.json's version is read and compared with the one
 * this device saw at its last run. Returns the syncs that need a full run.
 */
object LightCheck {
    fun changed(storage: Storage, seen: Map<String, String>): List<String> =
        seen.filter { (id, v) -> storage.version(Layout.state(id)).orEmpty() != v }.keys.toList()
}
