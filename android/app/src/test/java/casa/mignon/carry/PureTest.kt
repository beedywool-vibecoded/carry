package casa.mignon.carry

import casa.mignon.carry.core.ByteOrder
import casa.mignon.carry.core.Detector
import casa.mignon.carry.core.FileEntry
import casa.mignon.carry.core.Ids
import casa.mignon.carry.core.LibDevice
import casa.mignon.carry.core.Library
import casa.mignon.carry.core.Presets
import casa.mignon.carry.core.Prune
import casa.mignon.carry.core.Reason
import casa.mignon.carry.core.SafePath
import casa.mignon.carry.core.Skip
import casa.mignon.carry.core.SyncState
import casa.mignon.carry.core.TreePath
import casa.mignon.carry.core.VersionEntry
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PureTest {
    @Test
    fun globalSkips() {
        val s = Skip()
        for (p in listOf(".carry-ab12.tmp", "a/b/x.tmp", "dl.part", "SNES/.DS_Store", "Thumbs.db", "x/desktop.ini", ".nomedia")) {
            assertTrue(p, s.skips(p))
        }
        for (p in listOf("a.srm", "SNES/Chrono Trigger.srm", "tmp/a.srm", "carry-a")) assertFalse(p, s.skips(p))
    }

    @Test
    fun presetGlobs() {
        val s = Skip(listOf("*.bak", "cache/*", "logs/**", "**/shader.bin"))
        assertTrue(s.skips("deep/x.bak"))
        assertTrue(s.skips("cache/a"))
        assertFalse("* doesn't cross /", s.skips("cache/a/b"))
        assertTrue(s.skips("logs/a/b/c"))
        assertTrue(s.skips("shader.bin"))
        assertTrue(s.skips("a/b/shader.bin"))
        assertFalse(s.skips("a/cache/x"))
    }

    @Test
    fun safePaths() {
        assertTrue(SafePath.ok("a/b.srm"))
        for (p in listOf("", "/a", "a/../b", "..", "a//b", "a/./b", "a\\b")) assertFalse(p, SafePath.ok(p))
    }

    @Test
    fun ids() {
        // 1765395000000 is 2025-12-10 19:30 UTC (sync.md's example id says 2026)
        assertTrue(Ids.random().matches(Regex("[a-z0-9]{8}")))
        assertEquals("20251210T193000Z-d7f2a1", Ids.version(1765395000000, "d7f2a1"))
        assertEquals("20251210T193001Z-d7f2a1", Ids.freshVersion(1765395000000, "d7f2a1", listOf("20251210T193000Z-d7f2a1")))
    }

    @Test
    fun byteOrder() {
        assertEquals(listOf("B/x", "a", "b/x", "é", "😀"), listOf("😀", "é", "b/x", "a", "B/x").sortedWith(ByteOrder))
        // UTF-16 order puts the emoji (a surrogate pair) before U+E000; UTF-8 bytes put it after
        assertTrue(ByteOrder.compare("", "😀") < 0)
    }

    @Test
    fun libraryKeepsUnknownKeys() {
        val text = """{"format":1,"future":{"x":1},"syncs":[{"id":"k3m9x2","name":"RA","preset":"retroarch-saves","created":5,"color":"red"}],
            "devices":[{"id":"d1","name":"Deck","platform":"linux","seen":1,"gpu":"van gogh"}],"keepVersions":30,"moved":null}"""
        val lib = Library.parse(text).withDevice(LibDevice("d2", "Pixel", "android", 9, listOf("k3m9x2")))
        val back = JSONObject(lib.text())
        assertEquals(1, back.getJSONObject("future").getInt("x"))
        assertEquals("red", back.getJSONArray("syncs").getJSONObject(0).getString("color"))
        assertEquals("van gogh", back.getJSONArray("devices").getJSONObject(0).getString("gpu"))
        assertEquals(30, back.getInt("keepVersions"))
        assertTrue(back.isNull("moved"))
        assertEquals(2, back.getJSONArray("devices").length())
    }

    @Test
    fun stateKeepsUnknownKeys() {
        val text = """{"format":1,"rev":42,"z":true,"files":{"a.srm":{"hash":"aa","size":1,"modified":2,"by":"d","deleted":false,"mode":420}},
            "versions":[{"id":"v1","at":1,"by":"d","reason":"conflict","files":["a.srm"],"note":"n"}]}"""
        val s = SyncState.parse(text)
        assertEquals(42, s.rev)
        assertEquals(Reason.CONFLICT, s.versions[0].reason)
        assertNull(s.versions[0].size)
        val back = JSONObject(s.with(rev = 43).text())
        assertEquals(43, back.getInt("rev"))
        assertTrue(back.getBoolean("z"))
        assertEquals(420, back.getJSONObject("files").getJSONObject("a.srm").getInt("mode"))
        assertEquals("n", back.getJSONArray("versions").getJSONObject(0).getString("note"))
    }

    @Test
    fun pruning() {
        val vs = (1..5).map { VersionEntry("v$it", it * 1000L, "d", Reason.REPLACED, listOf("p$it")) }
        assertEquals(listOf("v1", "v2"), Prune.dropped(vs, 3).map { it.id })
        assertEquals(emptyList<VersionEntry>(), Prune.dropped(vs, 0))
        val day = 24 * 3600_000L
        val now = 200 * day
        val files = mapOf(
            "old" to FileEntry("h", 1, now - 100 * day, deleted = true),
            "kept" to FileEntry("h", 1, now - 100 * day, deleted = true),
            "young" to FileEntry("h", 1, now - 10 * day, deleted = true),
            "live" to FileEntry("h", 1, 0),
        )
        assertEquals(setOf("old"), Prune.expired(files, listOf(VersionEntry("v", 1, "d", Reason.REMOVED, listOf("kept"))), now))
    }

    @Test
    fun treePaths() {
        assertEquals("/storage/emulated/0/RetroArch/saves", TreePath.of("primary:RetroArch/saves"))
        assertEquals("/storage/emulated/0", TreePath.of("primary:"))
        assertEquals("/storage/1A2B-3C4D/Saves", TreePath.of("1A2B-3C4D:Saves"))
        assertNull(TreePath.of("home:Documents"))
        assertNull(TreePath.of("raw"))
    }

    @Test
    fun presetsDetect() {
        val presets = Presets.parse(repoFile("presets/presets.json").readText())
        assertTrue(presets.any { it.id == "retroarch-saves" })
        val sd = "/sd"
        val dirs = setOf("/sd/PSP/SAVEDATA")
        val d = Detector(sd, { it in dirs }, { false }, { it == "com.retroarch" || it == "xyz.nethersx2.android" })
        fun of(id: String) = d.detect(presets.first { it.id == id })
        assertEquals("/sd/PSP/SAVEDATA", of("ppsspp").folder)
        assertFalse(of("ppsspp").blocked)
        // RetroArch's own folder missing, its Android/data one can't be read, the app is installed
        assertEquals("/sd/Android/data/com.retroarch/files/saves", of("retroarch-saves").folder)
        assertTrue(of("retroarch-saves").blocked)
        assertEquals("/sd/Android/data/xyz.nethersx2.android/files/memcards", of("ps2-memcards").folder)
        assertNull(of("dolphin-gc").folder)
        assertFalse(of("dolphin-gc").blocked)
        assertNull(of("steam").folder)
    }
}
