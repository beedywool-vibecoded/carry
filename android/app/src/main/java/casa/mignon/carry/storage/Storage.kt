package casa.mignon.carry.storage

import java.io.InputStream
import java.io.OutputStream

/** Which storage holds the library (bridge.ts `StorageKind`). */
enum class StorageKind(val id: String, val label: String) {
    DRIVE("drive", "Google Drive"),
    NEXTCLOUD("nextcloud", "Nextcloud"),
    ;

    companion object {
        fun of(id: String?): StorageKind? = entries.firstOrNull { it.id == id }
    }
}

/** Bytes to upload, opened as late as possible (and again when a request is retried). */
class Source(val size: Long, val open: () -> InputStream)

/** A file or folder on the storage. */
data class Item(val name: String, val folder: Boolean, val size: Long)

/** A small text file with the token a conditional write must present (an ETag, Drive's `version`). */
class Tagged(val text: String, val token: String)

/** The file changed (or appeared) since it was read: the conditional write was refused. */
class StaleException : Exception("stale")

/**
 * The storage as Carry needs it: files by path under `Carry/` ('/'-separated, no leading '/').
 * Every failure is a [casa.mignon.carry.core.CarryException] with a message for people, except
 * [StaleException] for a refused conditional write.
 */
interface Storage {
    val kind: StorageKind

    /** Streams the file into [out]; false when it doesn't exist. */
    fun download(path: String, out: OutputStream): Boolean

    /** Writes (or overwrites) the file, creating missing parent folders. */
    fun upload(path: String, source: Source)

    /** A small text file with its token, or null when it doesn't exist. */
    fun readText(path: String): Tagged?

    /**
     * Writes the text only if the file still has [token], or, when [token] is null, only if it
     * doesn't exist yet. Throws [StaleException] otherwise.
     */
    fun writeText(path: String, text: String, token: String?)

    /**
     * Moves a file, creating the destination's parent folders; overwrites the destination. False
     * when [from] doesn't exist (a run then carries on without versioning it).
     */
    fun move(from: String, to: String): Boolean

    /** Copies a file, creating the destination's parent folders; overwrites the destination. */
    fun copy(from: String, to: String)

    /** Removes a file or a whole folder; nothing happens when it doesn't exist. */
    fun delete(path: String)

    /** The direct children of a folder, or null when it doesn't exist. */
    fun list(path: String): List<Item>?

    /** One file or folder, or null when it doesn't exist. */
    fun stat(path: String): Item?

    /** The account as the storage names it (an e-mail, user@server). */
    fun account(): String
}

/** Every file under [path] (relative to it), depth first. */
fun Storage.walk(path: String): List<Pair<String, Item>> {
    val out = ArrayList<Pair<String, Item>>()
    fun go(dir: String, prefix: String) {
        for (item in list(dir).orEmpty()) {
            val rel = if (prefix.isEmpty()) item.name else "$prefix/${item.name}"
            val full = if (dir.isEmpty()) item.name else "$dir/${item.name}"
            if (item.folder) go(full, rel) else out += rel to item
        }
    }
    go(path, "")
    return out
}

internal fun joinPath(a: String, b: String) = if (a.isEmpty()) b else if (b.isEmpty()) a else "$a/$b"
