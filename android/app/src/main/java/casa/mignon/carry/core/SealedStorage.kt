package casa.mignon.carry.core

import casa.mignon.carry.storage.Item
import casa.mignon.carry.storage.Source
import casa.mignon.carry.storage.Storage
import casa.mignon.carry.storage.Tagged
import java.io.OutputStream

/**
 * One encrypted sync's view of the storage (docs/options.md §7): `files/<path>` and
 * `versions/<id>/<path>` live at `<h[0:2]>/<h>` (HMAC of the path), their content and state.json
 * are sealed blobs. Everything else passes through, so the runs, restores and browsing work on plain
 * paths and bytes and never know. Hashes and sizes in state.json are those of the plain files.
 */
class SealedStorage(private val inner: Storage, private val id: String, key: ByteArray) : Storage by inner {
    private val keys = Crypto.Keys(key)
    private val state = Layout.state(id)
    private val filesPrefix = Layout.sync(id) + "/files/"
    private val versionsPrefix = Layout.sync(id) + "/versions/"

    /** The stored place of a sync file's path; other paths as they are. */
    fun place(path: String): String = when {
        path.startsWith(filesPrefix) -> filesPrefix + keys.stored(path.removePrefix(filesPrefix))
        path.startsWith(versionsPrefix) -> {
            val rest = path.removePrefix(versionsPrefix)
            val v = rest.substringBefore('/', "")
            if (v.isEmpty()) path else versionsPrefix + v + "/" + keys.stored(rest.substringAfter('/'))
        }
        else -> path
    }

    /** A path's stored name under files/ or versions/<id>/ */
    fun stored(path: String) = keys.stored(path)

    private fun sealed(path: String) = path == state || path.startsWith(filesPrefix) || path.startsWith(versionsPrefix)

    override fun download(path: String, out: OutputStream): Boolean {
        if (!sealed(path)) return inner.download(path, out)
        val plain = Crypto.OpeningOutputStream(keys.content, NoClose(out))
        val found = try {
            inner.download(place(path), plain)
        } catch (e: CryptoException) {
            throw damaged(e)
        }
        if (found) try {
            plain.close()
        } catch (e: CryptoException) {
            throw damaged(e)
        }
        return found
    }

    override fun upload(path: String, source: Source) {
        if (!sealed(path)) return inner.upload(path, source)
        inner.upload(place(path), Source(Crypto.sealedSize(source.size)) { Crypto.SealingInputStream(source.open(), keys.content) })
    }

    override fun readBytes(path: String): Tagged? {
        val t = inner.readBytes(path) ?: return null
        if (path != state) return t
        return try {
            Tagged(Crypto.open(keys.content, t.bytes), t.token)
        } catch (e: CryptoException) {
            throw damaged(e)
        }
    }

    override fun writeBytes(path: String, bytes: ByteArray, token: String?) =
        inner.writeBytes(path, if (path == state) Crypto.seal(keys.content, bytes) else bytes, token)

    // Interface defaults would call inner's readBytes/writeBytes through delegation: route them here
    override fun readText(path: String): Tagged? = readBytes(path)
    override fun writeText(path: String, text: String, token: String?) = writeBytes(path, text.toByteArray(Charsets.UTF_8), token)

    override fun move(from: String, to: String) = inner.move(place(from), place(to))
    override fun copy(from: String, to: String) = inner.copy(place(from), place(to))
    override fun delete(path: String) = inner.delete(place(path))

    override fun stat(path: String): Item? {
        val i = inner.stat(place(path)) ?: return null
        return if (sealed(path) && path != state && !i.folder) i.copy(size = Crypto.plainSize(i.size)) else i
    }

    private fun damaged(e: Throwable) = CarryException(ErrorCode.IO, "A file of this folder can't be decrypted. It may be damaged.", e)

    /** The decrypting stream is closed here, not by the storage's copy (it must see the end). */
    private class NoClose(private val out: OutputStream) : OutputStream() {
        override fun write(b: Int) = out.write(b)
        override fun write(b: ByteArray, off: Int, len: Int) = out.write(b, off, len)
        override fun flush() = out.flush()
        override fun close() = out.flush()
    }
}
