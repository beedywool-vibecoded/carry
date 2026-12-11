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
data class Item(val name: String, val folder: Boolean, val size: Long, /** ETag (Nextcloud) or version (Drive) */ val tag: String = "")

/** A small file (state.json, carry.json) with the token a conditional write must present (an ETag, Drive's `version`). */
class Tagged(val bytes: ByteArray, val token: String) {
    val text: String get() = String(bytes, Charsets.UTF_8)
}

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

    /** A small file with its token, or null when it doesn't exist. */
    fun readBytes(path: String): Tagged?

    /**
     * Writes the bytes only if the file still has [token], or, when [token] is null, only if it
     * doesn't exist yet. Throws [StaleException] otherwise.
     */
    fun writeBytes(path: String, bytes: ByteArray, token: String?)

    fun readText(path: String): Tagged? = readBytes(path)

    fun writeText(path: String, text: String, token: String?) = writeBytes(path, text.toByteArray(Charsets.UTF_8), token)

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

    /**
     * A file's version without its content (Nextcloud's ETag, Drive's `version`), or null when it
     * doesn't exist: one cheap request, for the catch-ups' light check. Compared only with what
     * this same method answered earlier.
     */
    fun version(path: String): String?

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
