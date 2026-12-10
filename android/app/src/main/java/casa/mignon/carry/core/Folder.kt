package casa.mignon.carry.core

import casa.mignon.carry.storage.Source
import java.io.OutputStream

/** A sync's folder on this device, as the run needs it (java.io.File on Android, memory in tests). */
interface Folder {
    /**
     * Every file now (skipped ones left out). A file whose size and modification time match [base]
     * reuses the base's hash: only changed files are read.
     */
    fun scan(base: Map<String, FileEntry>, skip: Skip): Map<String, FileEntry>

    fun source(path: String): Source

    /**
     * Writes the file through a temporary name beside it, then renames it over the old one (a game
     * never reads half a file), and sets its modification time. When the content's SHA-256 isn't
     * [expected], nothing replaces the old file and [HashMismatch] is thrown.
     */
    fun write(path: String, modified: Long, expected: String?, body: (OutputStream) -> Unit)

    fun delete(path: String)
}

/** A downloaded file isn't what state.json says (the storage changed it meanwhile). */
class HashMismatch : Exception("hash mismatch")

/** Where things live under `Carry/` (docs/sync.md, "On the storage"). */
object Layout {
    const val LIBRARY = "carry.json"
    fun sync(id: String) = "syncs/$id"
    fun state(id: String) = "syncs/$id/state.json"
    fun file(id: String, path: String) = "syncs/$id/files/$path"
    fun versionDir(id: String, version: String) = "syncs/$id/versions/$version"
    fun versionFile(id: String, version: String, path: String) = "syncs/$id/versions/$version/$path"
}
