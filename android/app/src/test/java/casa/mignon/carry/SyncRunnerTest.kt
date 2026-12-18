package casa.mignon.carry

import casa.mignon.carry.core.Action
import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.core.Crypto
import casa.mignon.carry.core.FileEntry
import casa.mignon.carry.core.Journal
import casa.mignon.carry.core.MemoryJournal
import casa.mignon.carry.core.Mode
import casa.mignon.carry.core.SealedStorage
import casa.mignon.carry.core.SyncOptions
import casa.mignon.carry.storage.Storage
import casa.mignon.carry.core.Layout
import casa.mignon.carry.core.Library
import casa.mignon.carry.core.MoveLibrary
import casa.mignon.carry.core.Reason
import casa.mignon.carry.core.Restore
import casa.mignon.carry.core.Skip
import casa.mignon.carry.core.StateStore
import casa.mignon.carry.core.SyncRunner
import casa.mignon.carry.core.SyncState
import casa.mignon.carry.storage.StorageKind
import casa.mignon.carry.sync.FileFolder
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File

/** The run orchestration end to end: two "devices" (folders + bases) against one in-memory storage. */
class SyncRunnerTest {
    private val storage = MemoryStorage()
    private var clock = 1_765_400_000_000L
    private val id = "k3m9x2"

    private inner class Device(
        val name: String,
        val keep: Int = 10,
        var options: SyncOptions = SyncOptions(),
        val journal: Journal = MemoryJournal(),
        var store: Storage = storage,
    ) {
        val dir = tempDir()
        var base: Map<String, FileEntry> = emptyMap()
        val folder = FileFolder(dir)

        fun write(path: String, text: String, age: Long = 60_000) {
            val f = File(dir, path)
            f.parentFile.mkdirs()
            f.writeText(text)
            f.setLastModified(clock - age)
        }

        fun read(path: String) = File(dir, path).takeIf { it.exists() }?.readText()

        fun run(skip: Skip = Skip()) =
            SyncRunner(store, name, keep, { clock }, options = options, journal = journal).run(id, folder, skip, base).also { base = it.base }
    }

    private fun state() = SyncState.parse(storage.text(Layout.state(id))!!)

    @Test
    fun uploadThenDownload() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("SNES/zelda.srm", "one")
        val r = a.run()
        assertEquals(listOf(Action.UPLOAD), r.steps.map { it.action })
        assertEquals("one", storage.text(Layout.file(id, "SNES/zelda.srm")))
        assertEquals(1, state().rev)
        assertEquals("dA", state().files["SNES/zelda.srm"]!!.by)
        assertTrue(state().versions.isEmpty())

        clock += 60_000
        val rb = b.run()
        assertEquals(listOf(Action.DOWNLOAD), rb.steps.map { it.action })
        assertEquals("one", b.read("SNES/zelda.srm"))
        val f = File(b.dir, "SNES/zelda.srm")
        assertEquals(state().files["SNES/zelda.srm"]!!.modified, f.lastModified())
        // No temporary file left beside it
        assertEquals(listOf("zelda.srm"), f.parentFile.list()!!.toList())
        // Only the activity entry is written (docs/options.md §5: every run that changed something)
        assertEquals(2, state().rev)
        assertEquals(1, state().activity.first().down)

        // Nothing to do the second time, and the file isn't read again
        val again = b.run()
        assertTrue(again.steps.isEmpty())
    }

    @Test
    fun replacedFileBecomesAVersion() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("a.srm", "v1")
        a.run()
        clock += 60_000
        b.run()
        clock += 60_000
        a.write("a.srm", "v2")
        a.run()
        val s = state()
        assertEquals(1, s.versions.size)
        val v = s.versions[0]
        assertEquals(Reason.REPLACED, v.reason)
        assertEquals(listOf("a.srm"), v.files)
        assertEquals(2L, v.size)
        assertEquals("v1", storage.text(Layout.versionFile(id, v.id, "a.srm")))
        assertEquals("v2", storage.text(Layout.file(id, "a.srm")))
        clock += 60_000
        b.run()
        assertEquals("v2", b.read("a.srm"))
    }

    @Test
    fun conflictKeepsTheLoserAsAVersion() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("a.srm", "v1")
        a.run()
        clock += 60_000
        b.run()
        // Both change it; B's is newer
        clock += 60_000
        a.write("a.srm", "mine-A", age = 50_000)
        b.write("a.srm", "mine-B", age = 40_000)
        b.run()
        val r = a.run()
        assertEquals(listOf(Action.KEEP_LOCAL), r.steps.map { it.action })
        assertEquals("mine-B", a.read("a.srm"))
        val s = state()
        val conflict = s.versions.last()
        assertEquals(Reason.CONFLICT, conflict.reason)
        assertEquals("dA", conflict.by)
        assertEquals("mine-A", storage.text(Layout.versionFile(id, conflict.id, "a.srm")))
        // Nothing lost: v1 is in B's replaced version
        assertTrue(s.versions.any { it.reason == Reason.REPLACED && storage.text(Layout.versionFile(id, it.id, "a.srm")) == "v1" })
    }

    @Test
    fun removalBecomesATombstoneAndAVersion() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("a.srm", "v1")
        a.run()
        clock += 60_000
        b.run()
        File(a.dir, "a.srm").delete()
        clock += 60_000
        a.run()
        val s = state()
        assertTrue(s.files["a.srm"]!!.deleted)
        assertEquals(Reason.REMOVED, s.versions.last().reason)
        assertNull(storage.text(Layout.file(id, "a.srm")))
        clock += 60_000
        val r = b.run()
        assertEquals(listOf(Action.DELETE_LOCAL), r.steps.map { it.action })
        assertNull(b.read("a.srm"))
    }

    @Test
    fun aFileBeingWrittenWaits() {
        val a = Device("dA")
        a.write("a.srm", "v1", age = 1000)
        val r = a.run()
        assertTrue(r.waiting)
        assertFalse(r.base.containsKey("a.srm"))
        assertTrue(state().files.isEmpty())
        clock += 5000
        val r2 = a.run()
        assertEquals(listOf(Action.UPLOAD), r2.steps.map { it.action })
    }

    @Test
    fun skippedFilesStayHome() {
        val a = Device("dA")
        a.write("a.srm", "v1")
        a.write("a.srm.bak", "x")
        a.write("x.tmp", "x")
        a.run(Skip(listOf("*.bak")))
        assertEquals(setOf("a.srm"), state().files.keys)
    }

    @Test
    fun keepsOnlyKeepVersions() {
        val a = Device("dA", keep = 2)
        val b = Device("dB")
        a.write("a.srm", "v0")
        a.run()
        for (i in 1..4) {
            clock += 60_000
            a.write("a.srm", "v$i")
            a.run()
        }
        val s = state()
        assertEquals(2, s.versions.size)
        // The two newest replaced copies: v2 and v3
        assertEquals(listOf("v2", "v3"), s.versions.map { storage.text(Layout.versionFile(id, it.id, "a.srm")) })
        val dirs = storage.files.keys.filter { it.contains("/versions/") }.map { it.split('/')[3] }.toSet()
        assertEquals(s.versions.map { it.id }.toSet(), dirs)
        clock += 60_000
        b.run()
        assertEquals("v4", b.read("a.srm"))
    }

    @Test
    fun oldTombstonesExpire() {
        val a = Device("dA", keep = 1)
        a.write("gone.srm", "x")
        a.write("b.srm", "b0")
        a.run()
        clock += 60_000
        File(a.dir, "gone.srm").delete()
        a.run()
        assertTrue(state().files["gone.srm"]!!.deleted)
        // 91 days later a new version pushes the "removed" one out; the tombstone goes with it
        clock += 91L * 24 * 3600_000
        a.write("b.srm", "b1")
        a.run()
        val s = state()
        assertFalse(s.files.containsKey("gone.srm"))
        assertEquals(1, s.versions.size)
    }

    @Test
    fun aRevChangeMeanwhileStartsAgain() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("a.srm", "a")
        a.run()
        clock += 60_000
        b.run()
        // While B runs, A writes state.json once
        b.write("b.srm", "b")
        var once = true
        storage.beforeWrite = { path ->
            if (once && path == Layout.state(id)) {
                once = false
                storage.beforeWrite = null
                a.write("c.srm", "c")
                a.run()
                storage.beforeWrite = null
            }
        }
        b.run()
        val s = state()
        assertEquals(setOf("a.srm", "b.srm", "c.srm"), s.files.keys)
        // a, b's download (activity), a's c, b's retry
        assertEquals(4, s.rev)
        assertEquals("c", b.read("c.srm"))
    }

    @Test
    fun givesUpAfterThreeRevChanges() {
        val a = Device("dA")
        a.write("a.srm", "a")
        storage.put(Layout.state(id), SyncState().text())
        var n = 0
        storage.beforeWrite = { path -> if (path == Layout.state(id)) { n++; storage.put(path, SyncState(rev = n.toLong()).text()) } }
        try {
            a.run()
            fail("should give up")
        } catch (e: CarryException) {
            assertEquals("io", e.code.id)
        }
        assertEquals(3, n)
    }

    @Test
    fun aRetryNeverMovesOrUploadsTwice() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("a.srm", "v1")
        a.write("gone.srm", "g")
        a.run()
        clock += 60_000
        b.run()
        // B replaces a.srm, removes gone.srm, adds new.srm; then a state write from elsewhere
        // (rev only, no file touched) refuses B's first write
        clock += 60_000
        b.write("a.srm", "v2")
        b.write("new.srm", "n")
        File(b.dir, "gone.srm").delete()
        storage.uploads.clear()
        storage.moves.clear()
        var once = true
        storage.beforeWrite = { path ->
            if (once && path == Layout.state(id)) {
                once = false
                storage.put(path, state().with(rev = state().rev + 1).text())
            }
        }
        b.run()
        assertEquals(storage.uploads.distinct(), storage.uploads)
        assertEquals(storage.moves.distinct(), storage.moves)
        assertEquals(setOf(Layout.file(id, "a.srm"), Layout.file(id, "new.srm")), storage.uploads.toSet())
        assertEquals(setOf(Layout.file(id, "a.srm"), Layout.file(id, "gone.srm")), storage.moves.toSet())
        val s = state()
        // a's run, b's download (activity), the write from elsewhere, b's retry
        assertEquals(4, s.rev)
        // One version, holding both, listed although the retry had nothing left to move
        val v = s.versions.single()
        assertEquals(setOf("a.srm", "gone.srm"), v.files.toSet())
        assertEquals(Reason.REPLACED, v.reason)
        assertEquals("v1", storage.text(Layout.versionFile(id, v.id, "a.srm")))
        assertTrue(s.files["gone.srm"]!!.deleted)
    }

    @Test
    fun aFileAlreadyGoneFromTheStorageIsntVersioned() {
        val a = Device("dA")
        a.write("a.srm", "v1")
        a.run()
        storage.files.remove(Layout.file(id, "a.srm"))
        clock += 60_000
        a.write("a.srm", "v2")
        a.run()
        assertEquals("v2", storage.text(Layout.file(id, "a.srm")))
        assertTrue(state().versions.isEmpty())
    }

    @Test
    fun versionReasonsComeFromTheVersionedFiles() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("x.srm", "x")
        a.write("y.srm", "y")
        a.run()
        clock += 60_000
        b.run()
        // Only removals versioned (the new file versions nothing): removed
        clock += 60_000
        File(a.dir, "x.srm").delete()
        a.write("z.srm", "z")
        a.run()
        assertEquals(Reason.REMOVED, state().versions.last().reason)
        // Only conflict copies: conflict
        clock += 60_000
        a.write("y.srm", "y-A", age = 50_000)
        b.write("y.srm", "y-B", age = 40_000)
        b.run()
        a.run()
        assertEquals(Reason.CONFLICT, state().versions.last().reason)
    }

    @Test
    fun aDownloadThatDoesntMatchStartsAgainThenFails() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("a.srm", "v1")
        a.run()
        // The storage's file changes behind state.json's back
        storage.files[Layout.file(id, "a.srm")] = "tampered".toByteArray()
        clock += 60_000
        try {
            b.run()
            fail()
        } catch (e: CarryException) {
            assertEquals("A file on Nextcloud doesn't match its record. Sync again in a moment.", e.message)
        }
        assertNull(b.read("a.srm"))
        assertTrue(b.base.isEmpty())
        // Put right meanwhile (the other device's write lands): the next attempt goes through
        storage.files[Layout.file(id, "a.srm")] = "v1".toByteArray()
        var reads = 0
        val real = storage.files[Layout.file(id, "a.srm")]!!
        storage.files[Layout.file(id, "a.srm")] = "tampered".toByteArray()
        storage.beforeWrite = null
        val folder = object : casa.mignon.carry.core.Folder by b.folder {
            override fun write(path: String, modified: Long, expected: String?, body: (java.io.OutputStream) -> Unit) {
                if (++reads == 2) storage.files[Layout.file(id, "a.srm")] = real
                b.folder.write(path, modified, expected, body)
            }
        }
        SyncRunner(storage, "dB", 10, { clock }).run(id, folder, Skip(), emptyMap())
        assertEquals("v1", b.read("a.srm"))
        assertEquals(2, reads)
    }

    @Test
    fun restoreBringsAVersionBack() {
        val a = Device("dA")
        val b = Device("dB")
        a.write("a.srm", "good")
        a.run()
        clock += 60_000
        a.write("a.srm", "broken")
        a.run()
        clock += 60_000
        b.run()
        val good = state().versions.single()
        clock += 60_000
        val s = Restore(storage, "dB", 10, { clock }).restore(id, good.id)
        assertEquals("good", storage.text(Layout.file(id, "a.srm")))
        val restored = s.versions.last()
        assertEquals(Reason.RESTORED, restored.reason)
        assertEquals("broken", storage.text(Layout.versionFile(id, restored.id, "a.srm")))
        // The version restored stays
        assertNotNull(storage.text(Layout.versionFile(id, good.id, "a.srm")))
        assertEquals(clock, s.files["a.srm"]!!.modified)
        assertEquals("dB", s.files["a.srm"]!!.by)
        // A normal run then downloads it on both devices
        clock += 60_000
        b.run()
        a.run()
        assertEquals("good", b.read("a.srm"))
        assertEquals("good", a.read("a.srm"))
    }

    @Test
    fun movingCopiesEverythingCarryJsonLast() {
        val a = Device("dA")
        storage.put(Layout.LIBRARY, Library(keepVersions = 5).text())
        a.write("a.srm", "v1")
        a.run()
        clock += 60_000
        a.write("a.srm", "v2")
        a.write("dir/b.srm", "bb")
        a.run()
        val to = MemoryStorage(StorageKind.DRIVE)
        val order = ArrayList<String>()
        to.beforeWrite = { order += it }
        val moved = MoveLibrary(storage, to, "dA", File(tempDir(), "move.tmp"), { clock }).move()
        assertEquals(5, moved.keepVersions)
        for ((k, v) in storage.files) if (k != Layout.LIBRARY) assertArrayEquals(k, v, to.files[k])
        assertNull(Library.parse(to.text(Layout.LIBRARY)!!).moved)
        val old = StateStore.readLibrary(storage)!!.first
        assertEquals("drive", old.moved!!.to)
        assertEquals("dA", old.moved!!.by)
        assertEquals(listOf(Layout.LIBRARY), order)

        // Syncing goes on against the new storage with the same base
        val r = SyncRunner(to, "dA", 5, { clock }).run(id, a.folder, Skip(), a.base)
        assertTrue(r.steps.isEmpty())
    }

    @Test
    fun movingRefusesAStorageWithALibrary() {
        storage.put(Layout.LIBRARY, Library().text())
        val to = MemoryStorage(StorageKind.DRIVE)
        to.put(Layout.LIBRARY, Library().text())
        try {
            MoveLibrary(storage, to, "dA", File(tempDir(), "m.tmp")).move()
            fail()
        } catch (e: CarryException) {
            assertTrue(e.message!!.contains("already has"))
        }
    }

    @Test
    fun libraryUpdateRetriesOnAChangeMeanwhile() {
        storage.put(Layout.LIBRARY, Library().text())
        var once = true
        storage.beforeWrite = { if (once) { once = false; storage.put(Layout.LIBRARY, Library(keepVersions = 30).text()) } }
        val lib = StateStore.updateLibrary(storage) { it.withMoved(null).withSyncs(it.syncs) .let { l -> l.withDevice(casa.mignon.carry.core.LibDevice("d", "P", "android", 1)) } }
        assertEquals(30, lib.keepVersions)
        assertEquals(1, Library.parse(storage.text(Layout.LIBRARY)!!).devices.size)
    }

    // ---- 0.2: send only, activity, journal, encryption ----

    @Test
    fun sendOnlyNeverChangesThisFolder() {
        val phone = Device("dP", options = SyncOptions(Mode.SEND, keepDeleted = true))
        val pc = Device("dC")
        phone.write("DCIM/a.jpg", "a")
        phone.write("DCIM/b.jpg", "b")
        phone.run()
        clock += 60_000
        pc.run()
        // The PC adds and changes; the phone frees space
        clock += 60_000
        pc.write("from-pc.txt", "x")
        pc.write("DCIM/a.jpg", "a2")
        pc.run()
        File(phone.dir, "DCIM/b.jpg").delete()
        clock += 60_000
        val r = phone.run()
        assertEquals("nothing downloaded", null, phone.read("from-pc.txt"))
        assertEquals("a", phone.read("DCIM/a.jpg"))
        assertEquals("b stays on the storage", "b", storage.text(Layout.file(id, "DCIM/b.jpg")))
        assertTrue(r.steps.none { it.action == Action.DOWNLOAD || it.action == Action.DELETE_REMOTE })
        // Dropped steps keep their base: the next run plans and drops them again, nothing more
        clock += 60_000
        val again = phone.run()
        assertTrue(again.steps.none { it.action == Action.UPLOAD || it.action == Action.DOWNLOAD })
        assertEquals("b", storage.text(Layout.file(id, "DCIM/b.jpg")))
        // keepDeleted off: the removal follows
        phone.options = SyncOptions(Mode.SEND, keepDeleted = false)
        clock += 60_000
        phone.run()
        assertTrue(state().files["DCIM/b.jpg"]!!.deleted)
    }

    @Test
    fun sendOnlyWinsAConflict() {
        val phone = Device("dP", options = SyncOptions(Mode.SEND))
        val pc = Device("dC")
        phone.write("a.txt", "1")
        phone.run()
        clock += 60_000
        pc.run()
        clock += 60_000
        pc.write("a.txt", "pc", age = 30_000)
        pc.run()
        phone.write("a.txt", "phone", age = 10_000)
        clock += 60_000
        phone.run()
        assertEquals("phone", phone.read("a.txt"))
        assertEquals("phone", storage.text(Layout.file(id, "a.txt")))
        val v = state().versions.last()
        assertEquals("pc", storage.text(Layout.versionFile(id, v.id, "a.txt")))
    }

    @Test
    fun activityListsWhatEachRunDid() {
        val a = Device("dA")
        val b = Device("dB")
        for (n in 1..12) a.write("f$n.txt", "$n")
        a.run()
        clock += 60_000
        b.run()
        clock += 60_000
        b.run()
        val act = state().activity
        assertEquals("a run that did nothing adds nothing", 2, act.size)
        assertEquals("dB", act[0].device)
        assertEquals(12, act[0].down)
        assertEquals(12, act[1].up)
        assertEquals(10, act[1].paths.size)
        assertEquals(act[1].paths.sorted(), act[1].paths)
        // Cut at 50, newest first
        repeat(60) {
            clock += 60_000
            a.write("f1.txt", "again $it")
            a.run()
        }
        assertEquals(50, state().activity.size)
        assertEquals(clock, state().activity.first().at)
    }

    @Test
    fun aCutRunNeitherUploadsNorVersionsAgain() {
        val journal = MemoryJournal()
        val a = Device("dA")
        val b = Device("dB", journal = journal)
        a.write("big.bin", "v1")
        a.run()
        clock += 60_000
        b.run()
        clock += 60_000
        b.write("big.bin", "v2")
        b.write("new.bin", "n")
        storage.uploads.clear()
        storage.moves.clear()
        // The app is killed after the file work, before state.json is written
        storage.beforeWrite = { if (it == Layout.state(id)) throw IllegalStateException("killed") }
        try {
            b.run()
            fail("the run should have stopped")
        } catch (_: IllegalStateException) {
        }
        assertTrue(journal.kept.isNotEmpty())
        storage.beforeWrite = null
        clock += 60_000
        b.run()
        assertEquals(listOf(Layout.file(id, "big.bin"), Layout.file(id, "new.bin")), storage.uploads.sorted())
        assertEquals(listOf(Layout.file(id, "big.bin")), storage.moves)
        val v = state().versions.single()
        assertEquals(listOf("big.bin"), v.files)
        assertEquals("v1", storage.text(Layout.versionFile(id, v.id, "big.bin")))
        assertTrue("cleared once state.json is written", journal.kept.isEmpty())
    }

    @Test
    fun aPausedRunGoesOnWhereItStopped() {
        val a = Device("dA")
        for (i in 1..5) a.write("f$i.srm", "$i")
        val journal = MemoryJournal()
        var sent = 0
        val runner = SyncRunner(storage, "dA", 10, { clock }, progress = { d, _ -> sent = d }, journal = journal, stopped = { sent >= 2 })
        try {
            runner.run(id, a.folder, Skip(), a.base)
            fail("a paused run stops")
        } catch (e: CarryException) {
            assertEquals(ErrorCode.CANCELLED, e.code)
        }
        assertEquals("nothing is written to state.json yet", null, storage.files[Layout.state(id)])
        assertEquals(2, storage.uploads.size)
        val r = SyncRunner(storage, "dA", 10, { clock }, journal = journal).run(id, a.folder, Skip(), a.base)
        assertEquals(5, r.state.liveFiles().size)
        // The 2 files sent before the pause aren't sent again
        assertEquals(5, storage.uploads.size)
    }

    @Test
    fun onlyDownloadsAreAnnounced() {
        val a = Device("dA")
        val b = Device("dB")
        val told = ArrayList<Pair<Int, Int>>()
        fun run(d: Device) =
            SyncRunner(storage, d.name, 10, { clock }, downloading = { n, of -> told += n to of }).run(id, d.folder, Skip(), d.base).also { d.base = it.base }
        a.write("a.srm", "1")
        a.write("b.srm", "2")
        run(a)
        assertTrue("sending says nothing", told.isEmpty())
        clock += 60_000
        run(b)
        assertEquals(listOf(0 to 2, 1 to 2), told)
        run(b)
        assertEquals("nor does a check that finds nothing", 2, told.size)
    }

    /** Both have the old one; A's whole run happens inside b's, between its read of state.json and its file work. */
    private fun race(aAge: Long, bAge: Long, bWrites: Boolean = true): Pair<Device, Device> {
        val a = Device("dA")
        val b = Device("dB")
        a.write("g.srm", "old one")
        a.run()
        clock += 60_000
        b.run()
        clock += 600_000
        a.write("g.srm", "from A", aAge)
        if (bWrites) b.write("g.srm", "B", bAge) else File(b.dir, "g.srm").delete()
        storage.beforeMove = { a.run() }
        clock += 1000
        b.run()
        clock += 60_000
        a.run()
        b.run()
        return a to b
    }

    /** What every listed version really holds, checked against the size it says. */
    private fun versionTexts(): List<String> = state().versions.map { v ->
        val texts = v.files.map { storage.text(Layout.versionFile(id, v.id, it))!! }
        assertEquals(v.size, texts.sumOf { it.length.toLong() })
        texts.single()
    }

    @Test
    fun aRaceWonKeepsTheOtherCopyOnce() {
        val (a, b) = race(aAge = 50_000, bAge = 20_000)
        assertEquals("B", a.read("g.srm"))
        assertEquals("B", b.read("g.srm"))
        assertEquals("B", storage.text(Layout.file(id, "g.srm")))
        assertEquals(listOf("old one", "from A"), versionTexts())
    }

    @Test
    fun aRaceLostDownloadsTheOtherCopy() {
        val (a, b) = race(aAge = 20_000, bAge = 50_000)
        assertEquals("from A", a.read("g.srm"))
        assertEquals("from A", b.read("g.srm"))
        assertEquals("from A", storage.text(Layout.file(id, "g.srm")))
        assertEquals(listOf("old one", "B"), versionTexts())
    }

    @Test
    fun aDeletionRacingAnEditLoses() {
        val (a, b) = race(aAge = 20_000, bAge = 0, bWrites = false)
        assertEquals("from A", a.read("g.srm"))
        assertEquals("from A", b.read("g.srm"))
        assertEquals(listOf("old one"), versionTexts())
    }

    @Test
    fun anEncryptedSyncRunsLikeAnyOther() {
        val key = Crypto.randomBytes(32)
        val a = Device("dA", store = SealedStorage(storage, id, key))
        val b = Device("dB", store = SealedStorage(storage, id, key))
        a.write("Saves/zelda.srm", "secret save")
        a.run()
        assertFalse(storage.files.keys.any { "zelda" in it })
        assertFalse(storage.files.values.any { String(it).contains("secret") })
        clock += 60_000
        b.run()
        assertEquals("secret save", b.read("Saves/zelda.srm"))
        clock += 60_000
        b.write("Saves/zelda.srm", "newer")
        b.run()
        clock += 60_000
        a.run()
        assertEquals("newer", a.read("Saves/zelda.srm"))
        val st = SyncState.parse(SealedStorage(storage, id, key).readText(Layout.state(id))!!.text)
        val v = st.versions.single()
        val out = java.io.ByteArrayOutputStream()
        assertTrue(SealedStorage(storage, id, key).download(Layout.versionFile(id, v.id, "Saves/zelda.srm"), out))
        assertEquals("secret save", out.toString())
    }
}
