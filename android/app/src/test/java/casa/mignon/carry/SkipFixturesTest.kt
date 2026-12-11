package casa.mignon.carry

import casa.mignon.carry.core.Skip
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** spec/fixtures/skip.json: the same cases as spec/skip.mjs and the Rust side. */
class SkipFixturesTest {
    @Test
    fun everyCase() {
        val cases = JSONObject(repoFile("spec/fixtures/skip.json").readText()).getJSONArray("cases")
        assert(cases.length() > 0)
        val failures = ArrayList<String>()
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i)
            val a = c.getJSONArray("patterns")
            val patterns = (0 until a.length()).map { a.getString(it) }
            val got = Skip(patterns, global = false).skips(c.getString("path"))
            if (got != c.getBoolean("skipped")) failures += "$patterns ${c.getString("path")}: want ${c.getBoolean("skipped")}"
        }
        assertEquals("", failures.joinToString("\n"))
    }

    @Test
    fun skippedFoldersArentEntered() {
        val s = Skip(listOf("cache/", "Old/Stuff/", "  "))
        assertTrue(s.skipsFolder("game/cache"))
        assertTrue(s.skipsFolder("Old/Stuff"))
        assertFalse(s.skipsFolder("Old"))
        assertFalse(s.skipsFolder("New/Old/Stuff"))
        assertFalse(s.skipsFolder("mycache"))
        assertTrue("the global ones stay", s.skips("a/b.tmp"))
    }
}
