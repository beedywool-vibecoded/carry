package casa.mignon.carry

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.FileEntry
import casa.mignon.carry.core.HashMismatch
import casa.mignon.carry.core.Skip
import casa.mignon.carry.sync.FileFolder
import casa.mignon.carry.sync.OwnWrites
import casa.mignon.carry.sync.Stamp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.File
import java.nio.file.Files

class FileFolderTest {
    @Test
    fun scansHashesAndSkips() {
        val dir = tempDir()
        File(dir, "a/b").mkdirs()
        File(dir, "a/b/x.srm").writeText("hello")
        File(dir, ".nomedia").writeText("")
        File(dir, "a/.carry-123.tmp").writeText("half")
        val scan = FileFolder(dir).scan(emptyMap(), Skip())
        assertEquals(setOf("a/b/x.srm"), scan.keys)
        assertEquals("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824", scan["a/b/x.srm"]!!.hash)
        assertEquals(5L, scan["a/b/x.srm"]!!.size)
    }

    @Test
    fun reusesTheBaseHashWhenSizeAndTimeMatch() {
        val dir = tempDir()
        val f = File(dir, "x.srm").apply { writeText("abc") }
        f.setLastModified(1_000_000)
        val base = mapOf("x.srm" to FileEntry("cached", 3, 1_000_000))
        assertEquals("cached", FileFolder(dir).scan(base, Skip())["x.srm"]!!.hash)
        f.setLastModified(2_000_000)
        assertFalse(FileFolder(dir).scan(base, Skip())["x.srm"]!!.hash == "cached")
    }

    @Test
    fun linksInsideAreNotFollowedButTheFolderItselfIs() {
        val real = tempDir()
        File(real, "save.srm").writeText("s")
        val elsewhere = tempDir()
        File(elsewhere, "huge.bin").writeText("no")
        Files.createSymbolicLink(File(real, "link").toPath(), elsewhere.toPath())
        val holder = tempDir()
        val linkedRoot = File(holder, "saves")
        Files.createSymbolicLink(linkedRoot.toPath(), real.toPath())
        assertEquals(setOf("save.srm"), FileFolder(linkedRoot).scan(emptyMap(), Skip()).keys)
    }

    @Test
    fun aSaveReportedUnderCarrysOldTempNameCounts() {
        val dir = tempDir()
        val own = OwnWrites()
        val f = File(dir, "a.srm").apply { writeText("downloaded") }
        val tmp = File(dir, ".carry-abcdefgh.tmp")
        own.temp(tmp)
        assertFalse("not in place yet, or never", own.foreign(tmp, true))
        own.leaves(f, Stamp.of(f), tmp)
        assertFalse("the rename's own echo", own.foreign(tmp, true))
        assertFalse(own.foreign(tmp, false))
        f.writeText("the game saved")
        assertTrue(own.foreign(tmp, true))
        assertTrue("from before Carry last started", own.foreign(File(dir, ".carry-zzzzzzzz.tmp"), true))
        own.leaves(f, Stamp.GONE)
        f.delete()
        assertFalse("Carry's own deletion", own.foreign(f, false))
    }

    @Test
    fun writesThroughATempFileAndSetsTheTime() {
        val dir = tempDir()
        val own = OwnWrites()
        val folder = FileFolder(dir, own)
        val abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        folder.write("deep/new.srm", 1_234_000, abc) { it.write("abc".toByteArray()) }
        val f = File(dir, "deep/new.srm")
        assertEquals("abc", f.readText())
        assertEquals(1_234_000L, f.lastModified())
        assertEquals(listOf("new.srm"), f.parentFile.list()!!.toList())
        assertFalse("Carry's own write", own.foreign(f, true))
        f.writeText("saved right after")
        assertTrue("a save right after it", own.foreign(f, true))
        f.writeText("abc")
        // A failed download leaves the old file as it was
        try {
            folder.write("deep/new.srm", 5, null) { it.write("x".toByteArray()); throw java.io.IOException("cut") }
            fail()
        } catch (_: CarryException) {
        }
        assertEquals("abc", f.readText())
        assertEquals(listOf("new.srm"), f.parentFile.list()!!.toList())
        // Content that isn't what state.json says never replaces the file
        try {
            folder.write("deep/new.srm", 5, abc) { it.write("other".toByteArray()) }
            fail()
        } catch (_: HashMismatch) {
        }
        assertEquals("abc", f.readText())
        assertEquals(listOf("new.srm"), f.parentFile.list()!!.toList())
    }

    @Test
    fun deletingRemovesEmptiedFolders() {
        val dir = tempDir()
        File(dir, "a/b").mkdirs()
        File(dir, "a/b/x").writeText("x")
        FileFolder(dir).delete("a/b/x")
        assertFalse(File(dir, "a").exists())
        assertTrue(dir.exists())
    }

    @Test
    fun refusesPathsOutside() {
        try {
            FileFolder(tempDir()).write("../evil", 0, null) {}
            fail()
        } catch (_: CarryException) {
        }
    }
}
