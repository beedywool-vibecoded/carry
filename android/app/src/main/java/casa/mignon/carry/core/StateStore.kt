package casa.mignon.carry.core

import casa.mignon.carry.storage.StaleException
import casa.mignon.carry.storage.Storage

/**
 * Read-modify-write of the storage's JSON files with the conditional write of docs/sync.md: a change
 * made meanwhile by another device starts the work again from what it wrote, at most [ATTEMPTS] times.
 */
object StateStore {
    const val ATTEMPTS = 3

    fun readState(storage: Storage, id: String): Pair<SyncState, String?> {
        val t = storage.readText(Layout.state(id)) ?: return SyncState() to null
        return parse(t.text) { SyncState.parse(it) } to t.token
    }

    fun readLibrary(storage: Storage): Pair<Library, String?>? {
        val t = storage.readText(Layout.LIBRARY) ?: return null
        return parse(t.text) { Library.parse(it) } to t.token
    }

    /**
     * Applies [change] to carry.json (an empty library when there is none) and writes it if it
     * changed. Returns the library as written (or as read when nothing changed).
     */
    fun updateLibrary(storage: Storage, change: (Library) -> Library): Library {
        repeat(ATTEMPTS) {
            val read = readLibrary(storage)
            val old = read?.first ?: Library()
            val new = change(old)
            if (read != null && new.text() == old.text()) return old
            try {
                storage.writeText(Layout.LIBRARY, new.text(), read?.second)
                return new
            } catch (_: StaleException) {
                // Another device wrote it meanwhile: change its version instead
            }
        }
        throw busyElsewhere()
    }

    fun busyElsewhere() = CarryException(ErrorCode.IO, "Another device kept changing the library. Try again.")

    private fun <T> parse(text: String, f: (String) -> T): T = try {
        f(text)
    } catch (e: org.json.JSONException) {
        throw CarryException(ErrorCode.IO, "A file of the library is damaged.", e)
    }
}
