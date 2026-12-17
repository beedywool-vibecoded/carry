package casa.mignon.carry

import casa.mignon.carry.core.AppEvent
import casa.mignon.carry.core.AppEvent.Type.PAUSED
import casa.mignon.carry.core.AppEvent.Type.RESUMED
import casa.mignon.carry.core.AppEvent.Type.STOPPED
import casa.mignon.carry.core.Browse
import casa.mignon.carry.core.Crypto
import casa.mignon.carry.core.Detector
import casa.mignon.carry.core.FileEntry
import casa.mignon.carry.core.HomeLine
import casa.mignon.carry.core.Layout
import casa.mignon.carry.core.LibSync
import casa.mignon.carry.core.Library
import casa.mignon.carry.core.Playing
import casa.mignon.carry.core.Presets
import casa.mignon.carry.core.SealedStorage
import casa.mignon.carry.core.SyncState
import casa.mignon.carry.core.VersionEntry
import casa.mignon.carry.core.Reason
import casa.mignon.carry.storage.LimitedStorage
import casa.mignon.carry.storage.Source
import casa.mignon.carry.storage.TokenBucket
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream

/** docs/options.md's pure parts: speed limit, playing, presets format 2, home line, browsing. */
class OptionsTest {
    @Test
    fun theSpeedLimitIsSharedAndHeld() {
        var now = 0L
        var slept = 0L
        val bucket = TokenBucket(1000, clock = { now }, sleep = { ms -> slept += ms; now += ms * 1_000_000 })
        // 5000 bytes at 1000 B/s from an empty bucket: about 5 s, whoever asks
        repeat(5) { bucket.take(1000) }
        assertTrue("slept $slept", slept in 4900..5100)
        bucket.rate = 0
        val before = slept
        bucket.take(1_000_000)
        assertEquals("no limit, no wait", before, slept)
    }

    @Test
    fun limitedStorageMetersBothWays() {
        var now = 0L
        var slept = 0L
        val bucket = TokenBucket(10_000, clock = { now }, sleep = { ms -> slept += ms; now += ms * 1_000_000 })
        val raw = MemoryStorage()
        val s = LimitedStorage(raw, bucket)
        val data = ByteArray(50_000) { it.toByte() }
        s.upload("a", Source(data.size.toLong()) { data.inputStream() })
        assertTrue(raw.files["a"]!!.contentEquals(data))
        val up = slept
        assertTrue("up $up", up in 4500..5500)
        val out = ByteArrayOutputStream()
        s.download("a", out)
        assertTrue(out.toByteArray().contentEquals(data))
        assertTrue("down ${slept - up}", slept - up in 4500..5500)
    }

    @Test
    fun anAppIsOpenUntilPausedOrStopped() {
        val g = "org.ppsspp.ppsspp"
        val e = listOf(
            AppEvent(g, "Main", RESUMED, 1),
            AppEvent(g, "Game", RESUMED, 2),
            AppEvent(g, "Main", STOPPED, 3),
            AppEvent("other.app", "X", RESUMED, 4),
        )
        assertEquals(setOf(g), Playing.open(e, listOf(g)))
        assertEquals(emptySet<String>(), Playing.open(e + AppEvent(g, "Game", PAUSED, 5), listOf(g)))
        assertEquals(emptySet<String>(), Playing.open(e, emptyList()))
    }

    @Test
    fun homeLines() {
        val now = 10_000_000L
        assertEquals("Syncing", HomeLine.of(true, "", false, 0, now))
        assertEquals("Waiting for the charger.", HomeLine.of(false, "Waiting for the charger.", false, now, now))
        assertEquals("Synced 4 min ago", HomeLine.of(false, "", false, now - 4 * 60_000, now))
        assertEquals("Synced just now", HomeLine.of(false, "", false, now - 1000, now))
        assertEquals("Not synced yet.", HomeLine.of(false, "", false, 0, now))
        assertEquals("Synced at 18:24", HomeLine.of(false, "", false, now, now) { "at 18:24" })
        assertEquals("Not synced yet.", HomeLine.of(false, "", false, 0, now) { "at 18:24" })
    }

    @Test
    fun presetsFormatTwoAndOne() {
        val two = Presets.parse(
            """{"format":2,"presets":[
              {"id":"obsidian","name":"Obsidian","group":"notes","kind":"marker","marker":".obsidian",
               "roots":{"android":["${'$'}SD/Documents","${'$'}SD"],"linux":["~"]},"apps":{"android":["md.obsidian"]},"skip":[".obsidian/workspace*.json"]},
              {"id":"photos","name":"Camera","group":"files","kind":"files","paths":{"android":["${'$'}SD/DCIM/Camera"]}}
            ]}""",
        )
        val o = two[0]
        assertEquals("marker", o.kind)
        assertEquals("notes", o.group)
        assertEquals(listOf("md.obsidian"), o.apps)
        assertEquals(listOf("\$SD/Documents", "\$SD"), o.roots)
        assertEquals(listOf("\$SD/DCIM/Camera"), two[1].android)
        // The repo's file, whichever format it is now
        val repo = Presets.parse(repoFile("presets/presets.json").readText())
        assertTrue(repo.isNotEmpty())
        assertTrue(repo.all { it.id.isNotEmpty() })
        val vault = repo.first { it.id == "obsidian" }
        assertEquals("marker", vault.kind)
        assertTrue(vault.roots.contains("\$SD/Documents"))
        assertTrue(repo.first { it.id == "ppsspp" }.apps.contains("org.ppsspp.ppsspp"))
    }

    @Test
    fun markerFinderLooksThreeLevelsDown() {
        val sd = "/sd"
        val dirs = mapOf(
            "/sd" to listOf("Documents", "Android", ".hidden"),
            "/sd/Documents" to listOf("Notes", "Work"),
            "/sd/Documents/Notes" to listOf("Inner"),
            "/sd/Documents/Work" to listOf("a"),
            "/sd/Documents/Work/a" to listOf("b"),
            "/sd/Documents/Work/a/b" to listOf("c"),
            "/sd/Android" to listOf("data"),
            "/sd/.hidden" to listOf("v"),
        )
        val markers = setOf(
            "/sd/Documents/Notes/.obsidian",
            "/sd/Documents/Notes/Inner/.obsidian",
            "/sd/Documents/Work/a/b/.obsidian",
            "/sd/Documents/Work/a/b/c/.obsidian",
            "/sd/Android/data/.obsidian",
            "/sd/.hidden/v/.obsidian",
        )
        val d = Detector(sd, { it in dirs }, { it in markers }, { false }, { dirs[it] })
        val preset = Presets.parse(
            """{"format":2,"presets":[{"id":"obsidian","name":"Obsidian","kind":"marker","marker":".obsidian","roots":["${'$'}SD"]}]}""",
        )[0]
        val r = d.detect(preset)
        assertEquals("/sd/Documents/Notes", r.folder)
        // Work/a/b is 4 levels under /sd: too deep; a vault's own subfolders aren't searched
        assertEquals(emptyList<String>(), r.others)
        val r2 = d.detect(preset.copy(roots = listOf("\$SD/Documents")))
        assertEquals("/sd/Documents/Notes", r2.folder)
        assertEquals(listOf("/sd/Documents/Work/a/b"), r2.others)
        assertEquals(listOf("/sd/Documents/Work/a/b"), r2.toJson().getJSONArray("others").let { a -> (0 until a.length()).map { a.getString(it) } })
        assertNull(d.detect(preset.copy(roots = listOf("\$SD/Missing"))).folder)
    }

    @Test
    fun librarySyncOptionsRoundTrip() {
        val (_, info) = Crypto.create("passphrase!", iter = 1000)
        val lib = Library().withSyncs(
            listOf(
                LibSync("a", "Notes", "obsidian", 1, skip = listOf("cache/"), crypto = info, replaces = "old"),
                LibSync("b", "Saves", "retroarch", 2),
            ),
        )
        val back = Library.parse(lib.text())
        assertEquals(lib.syncs, back.syncs)
        assertTrue(JSONObject(lib.text()).getJSONArray("syncs").getJSONObject(1).isNull("crypto"))
        val future = Library.parse("""{"format":1,"syncs":[{"id":"c","name":"N","preset":"","created":1,"crypto":{"v":2,"what":"new"}}]}""")
        assertTrue("a crypto this version can't read still counts as encrypted", future.syncs[0].encrypted)
        assertEquals(0, future.syncs[0].crypto!!.v)
    }

    @Test
    fun browsingNowAndInAVersion() {
        val raw = MemoryStorage()
        val key = Crypto.randomBytes(32)
        val s = SealedStorage(raw, "x", key)
        val state = SyncState(
            3,
            mapOf(
                "b.txt" to FileEntry("h1", 3, 100),
                "a/c.txt" to FileEntry("h2", 5, 200),
                "gone.txt" to FileEntry("h3", 1, 300, deleted = true),
            ),
            listOf(VersionEntry("v1", 500, "d", Reason.REPLACED, listOf("b.txt"), 2)),
        )
        s.writeText(Layout.state("x"), state.text(), null)
        s.upload(Layout.versionFile("x", "v1", "b.txt"), Source(2) { "ab".byteInputStream() })
        val now = Browse.list(s, "x", null)
        assertEquals(listOf("a/c.txt", "b.txt"), now.map { it.path })
        val v = Browse.list(s, "x", "v1").single()
        assertEquals("b.txt", v.path)
        assertEquals(2L, v.size)
        assertEquals(500L, v.modified)
    }
}
