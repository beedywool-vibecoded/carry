package casa.mignon.carry.core

import org.json.JSONObject

/**
 * Where a run notes each storage change it made before state.json lists it (an upload, a file moved
 * into a version), one line each. A run that stops half-way (the app killed, the network gone)
 * leaves its lines; the next run of that sync reads them back, so it neither uploads the same file
 * again nor moves it into a second, identical version, and still lists the versions the cut run
 * made. Cleared once state.json is written.
 */
interface Journal {
    fun lines(): List<JSONObject>
    fun append(line: JSONObject)
    fun clear()
}

/** Nothing kept beyond the run (tests, browsing). */
class MemoryJournal : Journal {
    val kept = ArrayList<JSONObject>()
    override fun lines() = kept.toList()
    override fun append(line: JSONObject) {
        kept += line
    }

    override fun clear() = kept.clear()
}
