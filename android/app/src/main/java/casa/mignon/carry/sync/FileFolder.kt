package casa.mignon.carry.sync

import casa.mignon.carry.core.CarryException
import casa.mignon.carry.core.ErrorCode
import casa.mignon.carry.core.FileEntry
import casa.mignon.carry.core.Folder
import casa.mignon.carry.core.HashMismatch
import casa.mignon.carry.core.Hex
import casa.mignon.carry.core.SafePath
import casa.mignon.carry.core.Skip
import casa.mignon.carry.storage.Source
import java.io.File
import java.io.IOException
import java.io.OutputStream
import java.nio.file.Files
import java.security.DigestOutputStream
import java.security.MessageDigest
import java.security.SecureRandom

/**
 * A sync's folder with plain java.io.File (All files access). The folder itself may be a symbolic
 * link (EmuDeck-style setups); links inside it are never followed, so a link to elsewhere can't pull
 * a whole drive into the sync.
 */
class FileFolder(
    val root: File,
    /** Told about each file Carry itself writes or removes (the watcher ignores those changes) */
    private val own: OwnWrites = OwnWrites(),
) : Folder {
    override fun scan(base: Map<String, FileEntry>, skip: Skip): Map<String, FileEntry> {
        val dir = root.canonicalFile
        if (!dir.isDirectory || !dir.canRead()) throw cantRead()
        val out = HashMap<String, FileEntry>()
        fun walk(d: File, prefix: String) {
            val children = d.listFiles() ?: throw cantRead()
            for (f in children) {
                val rel = if (prefix.isEmpty()) f.name else "$prefix/${f.name}"
                if (Files.isSymbolicLink(f.toPath())) continue
                if (f.isDirectory) {
                    if (!skip.skipsFolder(rel)) walk(f, rel)
                } else if (f.isFile && SafePath.ok(rel) && !skip.skips(rel)) {
                    val size = f.length()
                    val modified = f.lastModified()
                    val b = base[rel]
                    val hash = if (b != null && b.live && b.size == size && b.modified == modified) b.hash else hash(f)
                    out[rel] = FileEntry(hash, size, modified)
                }
            }
        }
        walk(dir, "")
        return out
    }

    override fun source(path: String): Source {
        val f = fileOf(path)
        return Source(f.length()) { f.inputStream() }
    }

    override fun write(path: String, modified: Long, expected: String?, body: (OutputStream) -> Unit) {
        val target = fileOf(path)
        val parent = target.parentFile!!
        if (!parent.isDirectory && !parent.mkdirs()) throw cantWrite()
        val tmp = File(parent, ".carry-${tmpName()}.tmp")
        own.temp(tmp)
        val md = MessageDigest.getInstance("SHA-256")
        try {
            DigestOutputStream(tmp.outputStream().buffered(), md).use { body(it) }
            if (expected != null && Hex.of(md.digest()) != expected) throw HashMismatch()
            // Dated before it takes its place: the watcher and the games only ever see it finished
            tmp.setLastModified(modified)
            own.leaves(target, Stamp.of(tmp), tmp)
            if (!tmp.renameTo(target)) {
                // Some file systems (FAT on SD cards) won't rename over an existing file
                target.delete()
                if (!tmp.renameTo(target)) throw cantWrite()
            }
        } catch (e: IOException) {
            tmp.delete()
            if (e.message?.contains("ENOSPC") == true || e.message?.contains("No space") == true) {
                throw CarryException(ErrorCode.SPACE, "No space left on this phone.", e)
            }
            throw cantWrite(e)
        } catch (e: Throwable) {
            tmp.delete()
            throw e
        }
        if (target.lastModified() != modified) target.setLastModified(modified)
    }

    override fun delete(path: String) {
        val f = fileOf(path)
        own.leaves(f, Stamp.GONE)
        if (f.exists() && !f.delete()) throw cantWrite()
        // Folders emptied by the deletion go too: empty folders are not synced, so they'd stay forever
        var d = f.parentFile
        val top = root.canonicalFile
        while (d != null && d.canonicalFile != top && (d.list()?.isEmpty() == true)) {
            d.delete()
            d = d.parentFile
        }
    }

    private fun fileOf(path: String): File {
        if (!SafePath.ok(path)) throw CarryException(ErrorCode.IO, "A file name in this sync isn't allowed here.")
        return File(root, path)
    }

    private fun cantRead() = CarryException(ErrorCode.ACCESS, "Can't read this folder. Allow file access in Settings.")
    private fun cantWrite(cause: Throwable? = null) =
        CarryException(ErrorCode.ACCESS, "Can't write in this folder. Allow file access in Settings.", cause)

    companion object {
        private val random = SecureRandom()

        private fun tmpName() = buildString { repeat(8) { append("abcdefghijklmnopqrstuvwxyz0123456789"[random.nextInt(36)]) } }

        fun hash(f: File): String {
            val md = MessageDigest.getInstance("SHA-256")
            f.inputStream().use { s ->
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val n = s.read(buf)
                    if (n < 0) break
                    md.update(buf, 0, n)
                }
            }
            return Hex.of(md.digest())
        }
    }
}
