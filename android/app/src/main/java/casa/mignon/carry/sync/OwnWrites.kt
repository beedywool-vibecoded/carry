package casa.mignon.carry.sync

import java.io.File

/** A file's size and date, enough to tell Carry's own write from a change made right after it. */
data class Stamp(val size: Long, val modified: Long) {
    companion object {
        val GONE = Stamp(-1, 0)
        fun of(f: File) = if (f.exists()) Stamp(f.length(), f.lastModified()) else GONE
    }
}

/**
 * What Carry itself wrote in the synced folders, so the watcher only reacts to others' changes.
 *
 * Android may go on reporting a file under the name it had before a rename: a game's save over a
 * file Carry downloaded then shows up as a write to Carry's temporary name, sometimes only there.
 * So those names are remembered with the file they became.
 */
class OwnWrites(private val max: Int = 5000) {
    private class Recent<V>(private val max: Int) : LinkedHashMap<String, V>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, V>) = size > max
    }

    /** file → how Carry left it */
    private val left = Recent<Stamp>(max)
    /** temporary file → the file it became, null while (or if) it never did */
    private val temps = Recent<File?>(max)

    @Synchronized
    fun temp(tmp: File) {
        temps[tmp.absolutePath] = null
    }

    /** [f] is about to be [stamp], by the rename of [tmp] or a deletion. */
    @Synchronized
    fun leaves(f: File, stamp: Stamp, tmp: File? = null) {
        left[f.absolutePath] = stamp
        if (tmp != null) temps[tmp.absolutePath] = f
    }

    /** Whether an event on [f] is somebody else's change. [written]: the file was written and closed. */
    @Synchronized
    fun foreign(f: File, written: Boolean): Boolean {
        if (!isTemp(f.name)) return left[f.absolutePath] != Stamp.of(f)
        if (!written || f.exists()) return false
        // A name from before Carry last started isn't known: a run too many rather than a save missed
        if (!temps.containsKey(f.absolutePath)) return true
        val became = temps[f.absolutePath] ?: return false
        return left[became.absolutePath] != Stamp.of(became)
    }

    companion object {
        fun isTemp(name: String) = name.startsWith(".carry-")
    }
}
