package casa.mignon.carry

import casa.mignon.carry.core.CatchUpGate
import casa.mignon.carry.core.Layout
import casa.mignon.carry.core.LightCheck
import casa.mignon.carry.core.Skip
import casa.mignon.carry.core.SyncRunner
import casa.mignon.carry.sync.FileFolder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

class CatchUpTest {
    private var now = 1_000_000L
    private val gate = CatchUpGate({ now })

    @Test
    fun atMostOnceAMinute() {
        assertTrue(gate.ask())
        gate.started()
        assertFalse(gate.ended())
        now += 30_000
        // Unlock and network together: one catch-up only
        assertFalse(gate.ask())
        now += 30_000
        assertTrue(gate.ask())
    }

    @Test
    fun queuedBehindARunThenStartsWhenItEnds() {
        // Someone's Sync now is going
        gate.started()
        assertFalse(gate.ask())
        assertFalse("queued, not dropped", gate.ask())
        assertTrue(gate.ended())
        // The queued one counts as the minute's catch-up
        now += 10_000
        assertFalse(gate.ask())
        gate.started()
        assertFalse("nothing queued any more", gate.ended())
    }

    @Test
    fun aRunThatReachedNothingDoesntCount() {
        var now = 1_000_000L
        val gate = CatchUpGate({ now })
        assertTrue("unlocked, Wi-Fi not back yet", gate.ask())
        gate.started()
        gate.unreachable()
        gate.ended()
        now += 5_000
        assertTrue("Wi-Fi back", gate.ask())
    }

    @Test
    fun aThrottledAskIsNotQueued() {
        assertTrue(gate.ask())
        gate.started()
        now += 1000
        assertFalse(gate.ask())
        assertFalse(gate.ended())
    }

    @Test
    fun aCatchUpThatFoundTheEngineBusyWaits() {
        assertTrue(gate.ask())
        // Between the ask and taking the engine, a run took it
        gate.started()
        gate.requeue()
        assertTrue(gate.ended())
    }

    @Test
    fun lightCheckFindsOnlyTheSyncsChangedElsewhere() {
        val storage = MemoryStorage()
        val clock = { 1_765_400_000_000L }
        fun device(dir: File, id: String) = FileFolder(dir).also {
            SyncRunner(storage, "dA", 10, clock).run(id, it, Skip(), emptyMap())
        }
        val one = tempDir().also { File(it, "a.srm").writeText("a"); File(it, "a.srm").setLastModified(1000) }
        val two = tempDir()
        device(one, "one")
        device(two, "two")
        val seen = mapOf("one" to storage.version(Layout.state("one"))!!, "two" to storage.version(Layout.state("two"))!!)
        assertEquals(emptyList<String>(), LightCheck.changed(storage, seen))
        // Another device's run writes sync two's state.json
        storage.put(Layout.state("two"), storage.text(Layout.state("two"))!!)
        assertEquals(listOf("two"), LightCheck.changed(storage, seen))
        // Never run here yet (nothing seen): checked by a full run
        val now = seen + ("two" to storage.version(Layout.state("two"))!!)
        assertEquals(listOf("three"), LightCheck.changed(storage, now + ("three" to "x")))
        // Gone from the storage and never seen: nothing to fetch
        assertEquals(emptyList<String>(), LightCheck.changed(storage, mapOf("four" to "")))
    }
}
