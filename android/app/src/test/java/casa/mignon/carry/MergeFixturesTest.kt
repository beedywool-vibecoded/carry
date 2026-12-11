package casa.mignon.carry

import casa.mignon.carry.core.FileEntry
import casa.mignon.carry.core.Merge
import casa.mignon.carry.core.Mode
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Test

/** spec/fixtures/merge.json: the same cases as the JS reference and the Rust side. */
class MergeFixturesTest {
    @Test
    fun everyCase() {
        val cases = JSONObject(repoFile("spec/fixtures/merge.json").readText()).getJSONArray("cases")
        assert(cases.length() > 0)
        val failures = ArrayList<String>()
        for (i in 0 until cases.length()) {
            val c = cases.getJSONObject(i)
            val plan = Merge.plan(
                FileEntry.parseMap(c.getJSONObject("base")),
                FileEntry.parseMap(c.getJSONObject("local")),
                FileEntry.parseMap(c.getJSONObject("remote")),
                c.getLong("now"),
            )
            // docs/options.md §2: a case with a mode expects direct(plan)
            val got = Merge.direct(plan, Mode.of(c.optString("mode")), c.optBoolean("keepDeleted", true))
                .map { it.path to it.action.id }
            val e = c.getJSONArray("expect")
            val want = (0 until e.length()).map { e.getJSONObject(it).let { o -> o.getString("path") to o.getString("action") } }
            if (got != want) failures += "${c.getString("name")}: want $want, got $got"
        }
        assertEquals("", failures.joinToString("\n"))
        println("merge fixtures: ${cases.length()} cases pass")
    }

    @Test
    fun sendOnlyCasesAreThere() {
        val cases = JSONObject(repoFile("spec/fixtures/merge.json").readText()).getJSONArray("cases")
        val modes = (0 until cases.length()).map { cases.getJSONObject(it) }.filter { it.has("mode") }
        assert(modes.any { it.getString("mode") == "send" && it.getBoolean("keepDeleted") })
        assert(modes.any { it.getString("mode") == "send" && !it.getBoolean("keepDeleted") })
    }
}
